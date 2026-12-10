#!/usr/bin/env python3
"""Cutover conformance: the same commands through the running (older) engine and this one, on copies of a store.

  cutover_conformance.py --source STORE --scope NAME --older 'CMD ARGS' --rust 'CMD ARGS' [--kit DIR]

STORE is snapshotted once, through SQLite's backup API, so a live store is read consistently and never
opened by an engine; every run below starts from that one snapshot. Three runs, each driven by
scripts/conformance.py (which copies the snapshot again for each engine, and diffs outputs and stores):

  reads    reads over every collection, with messages.expire_after set to "never" in both copies, so
           expiry (RFC-5), which only this engine has, cannot show. Commands the older engine lacks are
           declared "not-in-older-engine": the older engine must fail on them and this one answer.
  expiry   the reads expiry touches, with the default window. A difference is declared "expiry", and
           the declaration is tested: this engine's list must be the older engine's list minus the
           messages (or inbox items) in the snapshot older than the window.
  writes   record writes (thread, decision, todo, risk, deploy, spend, note, headline, send --print,
           replied, delivered), each engine on its own copy; outputs and the resulting stores are
           compared. t3, ssh and gh on PATH are the fakes scripts/replay.py uses, so no run delivers
           anything or reaches GitHub.

Output is one JSON object {ok, scope, reads, expiry, writes}; exit 0 when every part is ok, 1 on any
diff or unexplained expiry difference, 2 on a usage or setup error.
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
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import conformance  # noqa: E402
import replay  # noqa: E402

HERE = Path(__file__).resolve().parent
WINDOW = 24 * 3600
BOUNDARY = 900
NEVER = {"messages": {"expire_after": "never"}}

DECLARATIONS = {
    "not-in-older-engine": {
        "why": "the older engine has no such command: it exits nonzero and this engine answers",
        "fields": ["exit", "stdout", "stderr"], "exit_a": "nonzero", "exit_b": 0,
    },
    "program-name": {
        "why": "an error names the program: the older engine says \"orch:\", this one \"podio:\"; both fail",
        "fields": ["stderr"], "exit_a": "nonzero", "exit_b": "nonzero", "optional": True,
    },
    "message-from": {
        "why": "the log prints each event's payload, and a message.add payload carries `from` in this engine only",
        "fields": ["stdout"], "exit_a": 0, "exit_b": 0, "optional": True,
    },
    "expiry": {
        "why": "this engine drops messages and unread inbox items older than messages.expire_after (RFC-5, "
               "default 24h); the older engine has no expiry",
        "fields": ["stdout"], "exit_a": 0, "exit_b": 0, "optional": True,
    },
}

# Each template is a command; a step is declared when its command is in NOT_IN_OLDER.
READS = [
    "thread list", "pr list", "pr list --uncovered", "decision list", "decision list --all",
    "todo list", "todo list --all",
    "risk list", "deploy list", "deploy list --all", "log", "log --limit 20", "log --kind todo.add",
    "log --actor central", "log --domain {domain}", "log --since {since}", "log --json --limit 20",
    "digest", "digest --days 30", "gh-usage", "waiting", "owed", "undelivered", "inbox --peek",
    "inbox --status", "spend report", "spend report {domain}", "security show", "guard report",
    "placeholders central", "placeholders domain", "learn {domain}", "headline", "pull --status",
    "messages list", "messages list --expired", "config --defaults", "config get messages.expire_after",
    "page cards --no-github", "brief --policy", "audit-history", "waiting --line",
]
NOT_IN_OLDER = {
    "messages list", "messages list --expired", "config --defaults", "config get messages.expire_after",
    "page cards --no-github", "brief --policy", "audit-history", "waiting --line",
}
STORE_IGNORE = [{
    "why": "messages carry the sender as `from` in this engine only (spec/state.md, messages); the older engine "
           "ignores it",
    "coll": "messages", "kinds": ["message.add"], "fields": ["from"],
}]
EXPIRY_READS = ["owed", "undelivered", "digest", "digest --days 30", "inbox --peek", "inbox --status"]
EXPIRY_ITEMS = {"owed": ("messages", "sent"), "undelivered": ("messages", "sent"), "inbox --peek": ("inbox", "at")}


def snapshot(source, dest):
    src = sqlite3.connect(f"{source.as_uri()}?mode=ro", uri=True)
    out = sqlite3.connect(dest)
    try:
        src.backup(out)
    finally:
        out.close()
        src.close()


def facts(db):
    """Names and ids a command can take, read from the snapshot."""
    con = sqlite3.connect(db)
    try:
        def one(sql, default):
            row = con.execute(sql).fetchone()
            return row[0] if row else default
        domain = one("SELECT json_extract(doc,'$.name') FROM records WHERE coll='threads' "
                     "AND json_extract(doc,'$.tier')='domain' ORDER BY pos LIMIT 1", "none")
        since = one("SELECT id FROM events ORDER BY id DESC LIMIT 1 OFFSET 30", 0)
        items = {}
        for coll, field in {v for v in EXPIRY_ITEMS.values()}:
            items[coll] = {json.loads(d)["id"]: json.loads(d).get(field)
                           for (d,) in con.execute("SELECT doc FROM records WHERE coll=?", (coll,))}
        meta = dict(con.execute("SELECT key, value FROM meta"))
    finally:
        con.close()
    return {"domain": domain, "since": since, "items": items, "meta": meta}


def steps_of(commands, facts_, declare=None):
    steps = []
    for c in commands:
        argv = shlex.split(c.format(domain=facts_["domain"], since=facts_["since"]))
        step = {"argv": argv}
        tag = declare(c) if declare else None
        if tag:
            step["declare"] = tag
        steps.append(step)
    return steps


def write_steps(f):
    """The writes, in order. The ids they hand out come from one counter both engines start at the same value."""
    seq = json.loads(f["meta"]["seq"])
    d = f["domain"]
    dom = f"domain/{d}"

    def take():
        nonlocal seq
        seq += 1
        return str(seq)

    steps = []

    def step(argv, actor=None, fails=False):
        s = {"argv": argv, "fails": True, "declare": "program-name"} if fails else {"argv": argv}
        if actor:
            s["actor"] = actor
        steps.append(s)

    step(["thread", "add", "conf-x", "--tier", "domain"])
    step(["thread", "set", "conf-x", "note=first note", "state=waiting"])
    step(["thread", "list"])
    d1 = take()
    step(["decision", "add", "--title", "Conformance: pick one", "--what", "Which of two.",
          "--why", "Both engines must agree.", "--recommend", "A", "--reply", "A", "--reply", "B",
          "--domain", d], dom)
    d2 = take()
    step(["decision", "add", "--title", "Conformance: urgent", "--what", "Now.", "--why", "Soon.", "--recommend", "Yes", "--reply", "Yes", "--urgent", "--domain", d], dom)
    step(["decision", "set", d1, "--why", "Changed reason."], dom)
    step(["decision", "answer", d1, "A"])
    step(["decision", "close", d2, "overtaken by events"])
    step(["decision", "list", "--all"])
    t1 = take()
    step(["todo", "add", "Conformance todo", "--why", "to compare", "--domain", d, "--step", "one",
          "--step", "two", "--size", "5 min"])
    t2 = take()
    step(["todo", "add", "Conformance todo two"])
    step(["todo", "note", t1, "a note from the user"])
    step(["todo", "set", t1, "Conformance todo, renamed"])
    step(["todo", "done", t1, "done by hand"])
    step(["todo", "skip", t2, "not needed"])
    step(["todo", "list", "--all"])
    r1 = take()
    step(["risk", "add", "--title", "Conformance risk", "--detail", "a detail", "--level", "low"])
    step(["risk", "rm", r1])
    take()
    step(["deploy", "request", "--title", "Conformance deploy", "--domain", d, "--commits", "abc1234",
          "--rollback", "revert", "--verify", "smoke"], dom)
    step(["deploy", "list", "--all"])
    step(["spend", "add", d, "1.25", "--what", "conformance"])
    step(["spend", "report"])
    step(["note", "a conformance note"])
    step(["headline", "Conformance headline"])
    step(["headline", ""])
    m1 = take()
    step(["send", d, "--kind", "request", "--needs-reply", "--ref", "conf", "--print", "Is this the same?"])
    m2 = take()
    step(["send", d, "--kind", "fyi", "--print", "No reply needed."])
    take()
    step(["send", "central", "--kind", "report", "--print", "Report to central."], dom)
    step(["owed"])
    step(["replied", m1])
    step(["delivered", m2])
    step(["undelivered"])
    step(["thread", "rm", "conf-x"])
    step(["todo", "done", "999999", "no such todo"], fails=True)
    step(["decision", "answer", "999999", "no such decision"], fails=True)
    step(["decision", "add", "--title", "denied"], "task/nobody", fails=True)
    step(["waiting"])
    step(["digest"])
    steps.append({"argv": ["log", "--limit", "60"], "declare": "message-from"})
    return steps


def run_conformance(doc, snap, scope, older, rust, kit, fake_path, timeout):
    place = f".local/share/orchestration/{scope}/orch.db"
    with tempfile.TemporaryDirectory(prefix="cutover-seq-") as tmp:
        seq = Path(tmp, "sequence.json")
        seq.write_text(json.dumps(doc))
        cmd = [sys.executable, str(HERE / "conformance.py"), "--sequence", str(seq), "--source", str(snap),
               "--place", place, "--scope", scope, "--timeout", str(timeout), "--a", older, "--b", rust,
               "--env", f"PATH={fake_path}"]
        if kit:
            cmd += ["--env", f"PODIO_KIT={kit}"]
        p = subprocess.run(cmd, capture_output=True, text=True)
    try:
        return json.loads(p.stdout)
    except ValueError:
        raise ValueError(f"conformance.py failed: {p.stdout.strip() or p.stderr.strip()}") from None


def stamp(s):
    return datetime.fromisoformat(s).astimezone(timezone.utc).timestamp()


def classify(items, now):
    """ids older than the window, and ids too near its edge for two runs seconds apart to agree on."""
    old, edge = set(), set()
    for i, s in items.items():
        try:
            age = now - stamp(s)
        except (TypeError, ValueError):
            continue
        if abs(age - WINDOW) <= BOUNDARY:
            edge.add(i)
        elif age > WINDOW:
            old.add(i)
    return old, edge


def explain_list(a, b, old, edge):
    if not (isinstance(a, list) and isinstance(b, list)):
        return "output is not a list", 0
    if not all(isinstance(m, dict) and "id" in m for m in a + b):
        return "items have no id", 0
    a = [m for m in a if m["id"] not in edge]
    b = [m for m in b if m["id"] not in edge]
    expected = [m for m in a if m["id"] not in old]
    if conformance.canon(expected) != conformance.canon(b):
        return "this engine's list is not the older engine's list minus the expired ones", 0
    return None, len(a) - len(b)


def subsequence(small, big):
    it = iter(conformance.canon(x) for x in big)
    return all(conformance.canon(x) in it for x in small)


def explain_digest(a, b):
    if not (isinstance(a, dict) and isinstance(b, dict)) or set(a) != set(b):
        return "digest keys differ", 0
    lists = ("unanswered_messages", "undelivered_messages")
    rest = [k for k in a if k not in lists]
    if conformance.canon({k: a[k] for k in rest}) != conformance.canon({k: b[k] for k in rest}):
        return "digest differs outside the message lists", 0
    dropped = 0
    for k in lists:
        if not subsequence(b[k], a[k]):
            return f"{k}: this engine's list is not a subset of the older engine's, in order", 0
        dropped += len(a[k]) - len(b[k])
    return None, dropped


def explain_program_name(d):
    a, b = d["a"].get("stderr"), d["b"].get("stderr")
    if d["fields"] != ["stderr"] or d["exit_a"] != d["exit_b"]:
        return "differs beyond stderr, or the exits differ"
    if not (isinstance(a, str) and a.startswith("orch: ") and "podio: " + a[len("orch: "):] == b):
        return "the stderr is not the older engine's with its program name changed"
    return None


def explain_message_from(d):
    a, b = d["a"].get("stdout"), d["b"].get("stdout")
    if d["fields"] != ["stdout"] or not (isinstance(a, str) and isinstance(b, str)):
        return "differs beyond stdout, or the output is not text"
    la, lb = a.split("\n"), b.split("\n")
    if len(la) != len(lb):
        return "the logs have different lengths"
    for x, y in zip(la, lb):
        if x == y:
            continue
        if " message.add " not in y:
            return f"a line differs and is not a message.add: {x[:80]}"
        stripped = re.sub(r'"from": "[^"]*", ', "", y, count=1)
        # The log cuts a long payload with an ellipsis, so the cut falls at a different place once `from` is gone.
        xs, ys = x.rstrip("…"), stripped.rstrip("…")
        if not (xs.startswith(ys) or ys.startswith(xs)):
            return f"a line differs by more than `from`: {x[:80]}"
    return None


def explain(declared, facts_, now):
    """Each declared difference must be exactly what its declaration says, and nothing else."""
    out, dropped = [], {}
    for d in declared:
        if d["id"] == "message-from":
            problem = explain_message_from(d)
            out.append({"argv": d["argv"], "id": "message-from", "explained": problem is None, "problem": problem})
            continue
        if d["id"] == "program-name":
            problem = explain_program_name(d)
            out.append({"argv": d["argv"], "id": "program-name", "explained": problem is None, "problem": problem})
            continue
        if d["id"] != "expiry":
            continue
        key = " ".join(d["argv"])
        a, b = d["a"].get("stdout"), d["b"].get("stdout")
        if d["fields"] != ["stdout"]:
            problem, n = f"differs in {d['fields']}", 0
        elif d["argv"][0] == "digest":
            problem, n = explain_digest(a, b)
        elif key in EXPIRY_ITEMS:
            coll, _ = EXPIRY_ITEMS[key]
            problem, n = explain_list(a, b, *classify(facts_["items"][coll], now))
        else:
            problem, n = "no explanation is defined for this command", 0
        dropped[key] = n
        out.append({"argv": d["argv"], "id": "expiry", "explained": problem is None, "problem": problem, "dropped": n})
    return out


def brief(result, steps=None):
    rows = result.get("steps", [])
    out = {"ok": result.get("ok", False), "summary": result.get("summary"),
           "declared": [{"argv": d["argv"], "id": d["id"]} for d in result.get("declared", [])],
           "diffs": result.get("diffs", [])}
    if "error" in result:
        out["error"] = result["error"]
    if steps is not None:
        out["unexpected_exits"] = wrong_exits(result, steps)
        out["steps"] = [{"argv": r["argv"], "exit_a": r["exit_a"], "exit_b": r["exit_b"],
                         "match": r["match"], "declared": r.get("declared")} for r in rows]
    return out


def wrong_exits(result, steps):
    """Steps both engines ran the same way but not the way the sequence expects: a step that was meant to
    succeed and failed in both, or the reverse, would otherwise pass as a match."""
    bad = []
    for row, step in zip(result.get("steps", []), steps):
        if row.get("declared"):
            continue
        want_fail = step.get("fails", False)
        for side in ("exit_a", "exit_b"):
            code = row[side]
            if (isinstance(code, int) and code != 0) != want_fail or not isinstance(code, int):
                bad.append({"argv": row["argv"], "side": side, "exit": code, "expected": "failure" if want_fail else 0})
    return bad


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--source", required=True, help="store file; only read, through the backup API")
    ap.add_argument("--scope", required=True)
    ap.add_argument("--older", required=True, metavar="CMD", help="the running engine, one shell-quoted string")
    ap.add_argument("--rust", required=True, metavar="CMD", help="this engine, one shell-quoted string")
    ap.add_argument("--kit", help="the older engine's kit directory (PODIO_KIT for this engine)")
    ap.add_argument("--timeout", type=float, default=120, help="seconds per step")
    ap.add_argument("--only", choices=("reads", "expiry", "writes"), action="append", help="run only these parts")
    args = ap.parse_args(argv)
    source = Path(args.source).resolve()
    if not source.is_file():
        print(json.dumps({"ok": False, "error": "source store is not a file"}))
        return 2
    parts = args.only or ["reads", "expiry", "writes"]
    with tempfile.TemporaryDirectory(prefix="cutover-") as tmp:
        snap = Path(tmp, "snapshot.db")
        bin_dir = Path(tmp, "bin")
        try:
            snapshot(source, snap)
            replay.install_fakes(bin_dir)
            f = facts(snap)
        except (OSError, sqlite3.Error) as e:
            print(json.dumps({"ok": False, "error": str(e)}))
            return 2
        fake_path = f"{bin_dir}:{os.environ.get('PATH', '')}"
        run = lambda doc: run_conformance(doc, snap, args.scope, args.older, args.rust, args.kit, fake_path,
                                          args.timeout)
        result = {"scope": args.scope}
        try:
            if "reads" in parts:
                steps = steps_of(READS, f, lambda c: "not-in-older-engine" if c in NOT_IN_OLDER else None)
                reads = run({"meta": NEVER, "declarations": {"not-in-older-engine": DECLARATIONS["not-in-older-engine"]},
                             "steps": steps})
                result["reads"] = brief(reads, steps)
                result["reads"]["not_in_older_engine"] = sorted(NOT_IN_OLDER)
            if "expiry" in parts:
                steps = steps_of(EXPIRY_READS, f, lambda c: "expiry")
                ex = run({"declarations": {"expiry": DECLARATIONS["expiry"]}, "steps": steps})
                result["expiry"] = brief(ex, steps)
                result["expiry"]["explained"] = explain(ex.get("declared", []), f, datetime.now().timestamp())
            if "writes" in parts:
                steps = write_steps(f)
                writes = run({"meta": NEVER, "declarations": {k: DECLARATIONS[k] for k in ("program-name", "message-from")},
                              "store_ignore": STORE_IGNORE,
                              "steps": [{k: v for k, v in s.items() if k != "fails"} for s in steps]})
                result["writes"] = brief(writes, steps)
                result["writes"]["explained"] = explain(writes.get("declared", []), f, 0)
                result["writes"]["store_declared"] = writes.get("store_declared", [])
        except ValueError as e:
            print(json.dumps({"ok": False, "error": str(e)}))
            return 2
    ok = all(result[p]["ok"] and not result[p]["unexpected_exits"] and all(e["explained"] for e in result[p].get("explained", []))
             for p in parts)
    result["ok"] = ok
    print(json.dumps(result, ensure_ascii=False))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
