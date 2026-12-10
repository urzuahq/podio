#!/usr/bin/env python3
"""Replay a PODIO_RECORD log through two engines and report, per recorded case, whether they agree.

  replay.py --log FILE --source STORE --a 'CMD ARGS' --b 'CMD ARGS' [--only-reads]

FILE is <PODIO_RECORD dir>/<scope>.jsonl: one JSON object per invocation, as the Rust binary writes
it (argv without global options, actor, stdin, exit, store_version_before/after, ...). STORE is a
copy of the store as it was when recording began. Each recorded case becomes a step of a
conformance sequence (scripts/conformance.py), run in log order against each engine's own copy of
STORE, with the same masking and the same store diff at the end. A case's recorded exit and engine
are shown for reference; engines are compared with each other, not with the recording.

A case is a read when the store version was recorded, and the same, before and after it; a write
when both were recorded and differ; unknown otherwise (a relayed command, or a store that couldn't
be opened). --only-reads keeps only the reads, so every read runs against STORE as it is; without it, writes run
in order and later cases see them. Both engines get the case's actor as PODIO_ACTOR.

t3, ssh and gh on PATH are fakes that log each call (tool, argv, stdin) and do nothing: t3 and ssh
succeed, gh fails with a 404. Their calls are compared per case along with exit, stdout and stderr,
so a delivery one engine makes and the other doesn't is a diff. The engines never reach a real
messenger or GitHub.

A case whose stdin was truncated in the log can't be replayed faithfully: it is listed under
"skipped", not run, and the run is not ok. The run is ok only when no case differs, no case is
skipped and the stores match. Output is one JSON object: {ok, cases, skipped, diffs}; exit 0 when
ok, 1 otherwise, 2 on a usage or setup error.
"""
import argparse
import json
import os
import shlex
import sqlite3
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import conformance  # noqa: E402

CALLS_LOG = "fake-calls.log"
FAKE = '''#!{python} -I
import json, os, sys
stdin = "" if sys.stdin.isatty() else sys.stdin.read()
with open(os.path.join(os.environ["HOME"], {log!r}), "a") as f:
    f.write(json.dumps({{"tool": os.path.basename(sys.argv[0]), "argv": sys.argv[1:], "stdin": stdin}}) + "\\n")
{tail}
'''
FAKES = {
    "t3": "",
    "ssh": "",
    "gh": 'sys.stderr.write("gh: Not Found (HTTP 404)\\n")\nsys.exit(1)',
}


def install_fakes(bin_dir):
    bin_dir.mkdir(parents=True)
    for name, tail in FAKES.items():
        path = bin_dir / name
        path.write_text(FAKE.format(python=sys.executable, log=CALLS_LOG, tail=tail))
        path.chmod(0o755)


def load_log(path):
    cases = []
    for n, line in enumerate(Path(path).read_text().splitlines(), 1):
        if not line.strip():
            continue
        try:
            entry = json.loads(line)
        except ValueError as e:
            raise ValueError(f"{path}:{n}: not JSON ({e})")
        if not isinstance(entry, dict) or not isinstance(entry.get("argv"), list) \
                or not all(isinstance(a, str) for a in entry["argv"]):
            raise ValueError(f"{path}:{n}: not a recorded case (no argv list)")
        cases.append({"line": n, "entry": entry})
    return cases


def kind(entry):
    before, after = entry.get("store_version_before"), entry.get("store_version_after")
    if before is None or after is None:
        return "unknown"
    return "read" if before == after else "write"


def to_step(entry):
    step = {"argv": entry["argv"], "stdin": entry.get("stdin") or ""}
    if entry.get("actor"):
        step["actor"] = entry["actor"]
    return step


def log_scope(cases):
    scopes = {c["entry"].get("scope") for c in cases} - {None}
    if len(scopes) != 1:
        raise ValueError(f"the log needs exactly one scope, or --scope; it has {sorted(scopes) or 'none'}")
    return scopes.pop()


def run_cases(cmd, steps, home, scope, extra, timeout, db):
    """Runs the steps one at a time, so each result carries the fake t3/ssh/gh calls that step made."""
    calls_path = home / CALLS_LOG
    results, seen = [], 0
    for step in steps:
        [result] = conformance.run_engine(cmd, [step], home, scope, extra, timeout, db)
        lines = calls_path.read_text().splitlines() if calls_path.exists() else []
        result["calls"] = [conformance.json_or_text(x, str(home)) for x in lines[seen:]]
        seen = len(lines)
        results.append(result)
    return results


def replay(cases, source, place, scope, cmds, extra, timeout):
    steps = [to_step(c["entry"]) for c in cases]
    with tempfile.TemporaryDirectory(prefix="replay-") as tmp:
        bin_dir = Path(tmp, "bin")
        install_fakes(bin_dir)
        env = dict(extra, PATH=f"{bin_dir}:{os.environ.get('PATH', '')}")
        results, stores = [], []
        for name, cmd in cmds:
            home = Path(tmp, name).resolve()
            db = conformance.place(source, place, home)
            results.append(run_cases(cmd, steps, home, scope, env, timeout, db))
            stores.append(conformance.dump(db, home))
    report, _, diffs = conformance.compare(steps, *results, *stores, fields=("exit", "stdout", "stderr", "calls"))
    return report, diffs


def build_report(cases, skipped, report, diffs):
    rows = []
    for case, row in zip(cases, report):
        e = case["entry"]
        rows.append({"case": case["line"], "argv": e["argv"], "kind": kind(e),
                     "recorded_engine": e.get("engine"), "recorded_exit": e.get("exit"),
                     "exit_a": row["exit_a"], "exit_b": row["exit_b"], "match": row["match"]})
    for d in diffs:
        where = d["where"]
        if where.startswith("step "):
            n = int(where[5:].split(":")[0])
            d["case"] = cases[n - 1]["line"]
    ok = not diffs and not skipped
    return {"ok": ok, "cases": rows, "skipped": skipped, "diffs": diffs}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--log", required=True, help="a PODIO_RECORD <scope>.jsonl file")
    ap.add_argument("--source", required=True, help="store file as it was when recording began; copied for each engine")
    ap.add_argument("--a", required=True, metavar="CMD", help="engine A command, one shell-quoted string")
    ap.add_argument("--b", required=True, metavar="CMD", help="engine B command, one shell-quoted string")
    ap.add_argument("--only-reads", action="store_true", help="skip the writes; run the reads against the source")
    ap.add_argument("--scope", help="default: the scope in the log")
    ap.add_argument("--place", help="where the copy goes under the engine's home (default .local/share/podio/SCOPE/state.db)")
    ap.add_argument("--env", action="append", default=[], metavar="KEY=VALUE", help="extra engine environment")
    ap.add_argument("--timeout", type=float, default=300, help="seconds per case")
    args = ap.parse_args(argv)
    try:
        cases = load_log(args.log)
        scope = args.scope or log_scope(cases)
        extra = dict(e.split("=", 1) for e in args.env)
        fixed = [k for k in extra if k == "HOME" or k == "PATH" or k.startswith("PODIO_")]
        if fixed:
            raise ValueError(f"--env can't set {', '.join(fixed)}: the harness sets them")
        cmds = (("a", shlex.split(args.a)), ("b", shlex.split(args.b)))
        if not all(c for _, c in cmds):
            raise ValueError("--a and --b each need a command")
        source = Path(args.source).resolve()
        if not source.is_file():
            raise ValueError("source store is not a file")
        place = args.place or f".local/share/podio/{scope}/state.db"
    except (OSError, ValueError) as e:
        print(json.dumps({"ok": False, "error": str(e)}))
        return 2
    if args.only_reads:
        cases = [c for c in cases if kind(c["entry"]) == "read"]
    skipped = [{"case": c["line"], "argv": c["entry"]["argv"], "why": "stdin was truncated in the log"}
               for c in cases if c["entry"].get("stdin_truncated")]
    runnable = [c for c in cases if not c["entry"].get("stdin_truncated")]
    try:
        report, diffs = replay(runnable, source, place, scope, cmds, extra, args.timeout)
    except (OSError, ValueError, sqlite3.Error) as e:
        print(json.dumps({"ok": False, "error": str(e)}))
        return 2
    result = build_report(runnable, skipped, report, diffs)
    print(json.dumps(result, ensure_ascii=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
