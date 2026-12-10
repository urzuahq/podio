#!/usr/bin/env python3
"""Drive one command sequence through two engines and diff their outputs and resulting stores.

  conformance.py --sequence FILE --source STORE --place REL --scope NAME --a 'CMD ARGS' --b 'CMD ARGS'

Each engine runs the whole sequence against its own fresh copy of STORE, taken read-only through SQLite's
backup API so a live store copies consistently; the engines never see its path. The copy is placed at
<temp home>/REL. REL is the store's path under the home: the engine's state root, then the scope, then
the file name. Each engine runs with HOME=<temp home>, PODIO_SCOPE=NAME, PODIO_ACTOR=central, and
PODIO_STATE_ROOT and PODIO_STATE_FILE naming the copy when REL ends in NAME/<file>, so an engine that finds its store by HOME or by
those variables reaches the copy. The environment is a whitelist (PATH, LANG, LC_ALL, TZ, CARGO_HOME,
RUSTUP_HOME) plus --env KEY=VALUE, which can't set HOME or any PODIO_ variable except PODIO_KIT (where
this engine reads the prompt templates and profiles the running engine keeps beside its code); tokens never
pass through. --a and --b are each one shell-quoted command line.

Sequence file (JSON): {"files": {"rel/path": "text"}, "steps": [{"argv": ["thread", "set", "x"], "stdin": "optional text"}, ...]}.
"files" (optional) are written into each engine's home before the first step; steps run with the home as their
working directory, so a relative path in an argument or on stdin reaches them. A step's argv is appended to the
engine command; an optional "actor" runs that step with PODIO_ACTOR set to it, and an optional "env" adds
variables under the same rule as --env. Per step: exit code, stdout (parsed when it is JSON), stderr.

Masking, applied to both sides before comparing:
  - every RFC 3339 timestamp (date, time, optional fraction, Z or offset) in any string becomes "<ts>";
    this covers stdout, stderr, meta values, record docs, event keys and event payloads
  - events.ts is not compared, since it is always a timestamp
  - each engine's temp home path becomes "<home>"
  - a dict key that masking makes equal to another gets "#1", "#2"... in the original keys' order
  - meta.version and meta.format are not compared: only one engine keeps them
A step where either engine timed out or could not start is a diff, even when both did.
Not masked: ids (compared as handed out, so both stores must start equal), date-only strings, events.id,
records.pos. JSON is compared canonically (key order ignored).

Store diff: meta by key, records by (coll, key) including pos and doc, events by id (actor, kind, key,
payload). Output is one JSON object on stdout: {ok, steps, diffs}; exit 0 when ok, 1 on any diff,
2 on a usage or setup error.
"""
import argparse
import json
import os
import re
import shlex
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

TS = re.compile(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:?\d\d)?")
PASS_ENV = ("PATH", "LANG", "LC_ALL", "TZ", "CARGO_HOME", "RUSTUP_HOME")
FAILED_RUNS = ("timeout", "spawn-error")
# Only one engine keeps these, so they differ by design (spec/state.md, Versioning).
ENGINE_META = ("version", "format")


def mask(value, home):
    if isinstance(value, str):
        return TS.sub("<ts>", value.replace(home, "<home>"))
    if isinstance(value, list):
        return [mask(v, home) for v in value]
    if isinstance(value, dict):
        out = {}
        for k in sorted(value, key=str):
            base = m = mask(k, home)
            n = 0
            while m in out:
                n += 1
                m = f"{base}#{n}"
            out[m] = mask(value[k], home)
        return out
    return value


def json_or_text(text, home):
    try:
        return mask(json.loads(text), home)
    except (TypeError, ValueError):
        return mask(text, home)


def canon(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"))


def place(source, rel, home):
    try:
        dest = inside(home, rel)
    except ValueError:
        raise ValueError("--place must be a relative path inside the engine's home") from None
    dest.parent.mkdir(parents=True, exist_ok=True)
    # The backup API takes a consistent snapshot of a store another process may be writing.
    src = sqlite3.connect(f"{source.as_uri()}?mode=ro", uri=True)
    out = sqlite3.connect(dest)
    try:
        src.backup(out)
    finally:
        out.close()
        src.close()
    os.chmod(dest, 0o600)
    return dest


def engine_env(home, scope, extra, db):
    env = {k: os.environ[k] for k in PASS_ENV if k in os.environ}
    for var, sub in (("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")):
        real = Path(os.environ.get("HOME", "")) / sub
        if var not in env and real.is_dir():
            env[var] = str(real)
    env.update(extra)
    env.update(HOME=str(home), PODIO_SCOPE=scope, PODIO_ACTOR="central")
    if db.parent.name == scope:
        env.update(PODIO_STATE_ROOT=str(db.parent.parent), PODIO_STATE_FILE=db.name)
    return env


def fixed_env(keys):
    return [k for k in keys if k == "HOME" or (k.startswith("PODIO_") and k != "PODIO_KIT")]


def inside(home, rel):
    dest = (home / rel).resolve()
    if Path(rel).is_absolute() or not dest.is_relative_to(home):
        raise ValueError(f"{rel}: a path inside the engine's home")
    return dest


def seed(home, files):
    for rel, text in files.items():
        dest = inside(home, rel)
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(text)


def run_engine(cmd, steps, home, scope, extra, timeout, db):
    env = engine_env(home, scope, extra, db)
    h = str(home)
    out = []
    for step in steps:
        step_env = {**env, **step.get("env", {})}
        if step.get("actor"):
            step_env["PODIO_ACTOR"] = step["actor"]
        try:
            p = subprocess.run(cmd + step["argv"], input=step.get("stdin", ""), capture_output=True, text=True,
                               env=step_env, cwd=home, timeout=timeout)
            code, so, se = p.returncode, p.stdout, p.stderr
        except subprocess.TimeoutExpired:
            code, so, se = "timeout", "", ""
        except OSError as e:
            code, so, se = "spawn-error", "", str(e)
        out.append({"exit": code, "stdout": json_or_text(so, h), "stderr": mask(se, h)})
    return out


def dump(db, home):
    h = str(home)
    con = sqlite3.connect(db)
    try:
        meta = {k: json_or_text(v, h) for k, v in con.execute("SELECT key, value FROM meta") if k not in ENGINE_META}
        records = {f"{c}/{k}": {"pos": p, "doc": json_or_text(d, h)}
                   for c, k, p, d in con.execute("SELECT coll, key, pos, doc FROM records")}
        events = {i: {"actor": a, "kind": kd, "key": mask(k, h), "payload": json_or_text(pl, h)}
                  for i, a, kd, k, pl in con.execute("SELECT id, actor, kind, key, payload FROM events")}
    finally:
        con.close()
    return {"meta": meta, "records": records, "events": events}


def diff_maps(where, a, b):
    out = []
    for k in sorted(set(a) | set(b), key=str):
        if k not in a:
            out.append({"where": f"{where}:{k}", "a": None, "b": b[k], "note": "only in b"})
        elif k not in b:
            out.append({"where": f"{where}:{k}", "a": a[k], "b": None, "note": "only in a"})
        elif canon(a[k]) != canon(b[k]):
            out.append({"where": f"{where}:{k}", "a": a[k], "b": b[k]})
    return out


def compare(steps, ra, rb, sa, sb, fields=("exit", "stdout", "stderr")):
    diffs, report = [], []
    for i, (step, x, y) in enumerate(zip(steps, ra, rb), 1):
        bad = [f for f in fields if canon(x[f]) != canon(y[f])]
        if not bad and x["exit"] in FAILED_RUNS:
            bad = ["exit"]
        for f in bad:
            diffs.append({"where": f"step {i}:{f}", "a": x[f], "b": y[f]})
        report.append({"step": i, "argv": step["argv"], "exit_a": x["exit"], "exit_b": y["exit"], "match": not bad})
    for table in ("meta", "records", "events"):
        diffs += diff_maps(f"store:{table}", sa[table], sb[table])
    return report, diffs


def load_sequence(path):
    doc = json.loads(Path(path).read_text())
    steps, files = doc["steps"], doc.get("files", {})
    if not isinstance(files, dict) or not all(isinstance(v, str) for v in files.values()):
        raise ValueError("files maps a relative path to its text")
    for s in steps:
        if not isinstance(s.get("argv"), list) or not all(isinstance(x, str) for x in s["argv"]):
            raise ValueError("every step needs argv: a list of strings")
        if not isinstance(s.get("actor", ""), str):
            raise ValueError("a step's actor is a string")
        env = s.get("env", {})
        if not isinstance(env, dict) or not all(isinstance(v, str) for v in env.values()):
            raise ValueError("a step's env maps names to strings")
        if fixed_env(env):
            raise ValueError(f"a step's env can't set {', '.join(fixed_env(env))}")
    return steps, files


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--sequence", required=True)
    ap.add_argument("--source", required=True, help="store file to copy for each engine")
    ap.add_argument("--place", required=True, help="where the copy goes under the engine's home")
    ap.add_argument("--scope", required=True)
    ap.add_argument("--env", action="append", default=[], metavar="KEY=VALUE", help="extra engine environment")
    ap.add_argument("--timeout", type=float, default=300, help="seconds per step")
    ap.add_argument("--a", required=True, metavar="CMD", help="engine A command, one shell-quoted string")
    ap.add_argument("--b", required=True, metavar="CMD", help="engine B command, one shell-quoted string")
    args = ap.parse_args(argv)
    try:
        steps, files = load_sequence(args.sequence)
        extra = dict(e.split("=", 1) for e in args.env)
        fixed = fixed_env(extra)
        if fixed:
            raise ValueError(f"--env can't set {', '.join(fixed)}: the harness sets them to keep each engine on its copy")
        cmds = (("a", shlex.split(args.a)), ("b", shlex.split(args.b)))
        if not all(c for _, c in cmds):
            raise ValueError("--a and --b each need a command")
        source = Path(args.source).resolve()
        if not source.is_file():
            raise ValueError("source store is not a file")
    except (OSError, ValueError, KeyError, TypeError) as e:
        print(json.dumps({"ok": False, "error": str(e)}))
        return 2
    with tempfile.TemporaryDirectory(prefix="conformance-") as tmp:
        results, stores = [], []
        for name, cmd in cmds:
            home = Path(tmp, name).resolve()
            try:
                db = place(source, args.place, home)
                seed(home, files)
            except (OSError, ValueError, sqlite3.Error) as e:
                print(json.dumps({"ok": False, "error": str(e)}))
                return 2
            results.append(run_engine(cmd, steps, home, args.scope, extra, args.timeout, db))
            stores.append(dump(db, home))
    report, diffs = compare(steps, *results, *stores)
    print(json.dumps({"ok": not diffs, "steps": report, "diffs": diffs}, ensure_ascii=False))
    return 0 if not diffs else 1


if __name__ == "__main__":
    sys.exit(main())
