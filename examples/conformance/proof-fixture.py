#!/usr/bin/env python3
"""Set up what proof.json needs: a store, a bare origin for acme/widget with one commit made with
fixed dates (so its sha is the same on every machine), and a fake gh whose `api` answers 404 (no
repo config, so the default audit strategy) and whose `repo clone` clones the bare origin.

  proof-fixture.py DEST                 make DEST/store.db, DEST/origin.git and DEST/bin/gh
  proof-fixture.py DEST --sequence OUT  also write the sequence (its receipt ids follow the tree)

Run the harness with --env PATH=DEST/bin:$PATH --env FAKE_GH_ORIGIN=DEST/origin.git.
"""
import hashlib
import json
import os
import sqlite3
import subprocess
import sys
from pathlib import Path

REPO = "acme/widget"
URL = f"https://github.com/{REPO}/pull/7"
FIXED = {"GIT_AUTHOR_NAME": "fixture", "GIT_AUTHOR_EMAIL": "fixture@example.com",
         "GIT_COMMITTER_NAME": "fixture", "GIT_COMMITTER_EMAIL": "fixture@example.com",
         "GIT_AUTHOR_DATE": "2026-12-01T00:00:00Z", "GIT_COMMITTER_DATE": "2026-12-01T00:00:00Z",
         "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
FAKE_GH = """#!/bin/sh
case "$1 $2" in
  "repo clone") exec git clone -q "$FAKE_GH_ORIGIN" "$4" ;;
esac
echo "gh: Not Found (HTTP 404)" >&2
exit 1
"""
SCHEMA = """
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS records (coll TEXT NOT NULL, key TEXT NOT NULL, pos INTEGER NOT NULL, doc TEXT NOT NULL,
                                    PRIMARY KEY (coll, key));
CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT NOT NULL, actor TEXT NOT NULL,
                                   kind TEXT NOT NULL, key TEXT, payload TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS events_kind ON events (kind, id);
"""


def git(cwd, *args):
    return subprocess.run(["git", "-C", str(cwd), *args], check=True, capture_output=True, text=True,
                          env={**os.environ, **FIXED}).stdout.strip()


def receipt(tree, command, exit_code, cwd=None):
    r = {"receipt": 1, "repo": REPO, "tree": tree, "command": command, "exit_code": exit_code,
         "started_at": "2026-12-01T00:00:00Z", "duration_ms": 5, "output_sha256": "0" * 64,
         "runner": {"tool": "podio", "version": "fixture"}}
    if cwd:
        r["cwd"] = cwd
    body = json.dumps(r, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
    return {"id": "sha256:" + hashlib.sha256(body).hexdigest(), **r}


def sequence(head, tree):
    ok = receipt(tree, ["test", "-e", "tracked.txt"], 0)
    lies = receipt(tree, ["sh", "-c", "exit 3"], 0)
    sub = receipt(tree, ["test", "-e", "keep.txt"], 0, cwd="sub")
    failed = receipt(tree, ["false"], 1)
    tampered = {**ok, "exit_code": 1}
    pr = f"{URL}@{head}"
    stale = f"{URL}@{'f' * 40}"

    def settlement(**kw):
        return json.dumps({"settlement": 1, "task": "t-1", "agent": {"id": "task/x"}, "at": "2026-12-01T00:00:00Z", **kw})

    done = dict(outcome="done", summary="did it", pr={"url": URL, "head": head})
    steps = [
        {"argv": ["receipt-add", "-"], "stdin": json.dumps(ok)},
        {"argv": ["receipt-add", "-"], "stdin": json.dumps(ok)},
        {"argv": ["receipt-add", "-"], "stdin": json.dumps(lies)},
        {"argv": ["receipt-add", "-"], "stdin": json.dumps(sub)},
        {"argv": ["receipt-add", "-"], "stdin": json.dumps(failed)},
        {"argv": ["receipt-add", "-"], "stdin": json.dumps(tampered)},
        {"argv": ["receipt-add", "-"], "stdin": json.dumps({"receipt": 1})},
        {"argv": ["proof", ok["id"]]},
        {"argv": ["proof", "sha256:" + "0" * 64]},
        {"argv": ["proof", "nope"]},
        {"argv": ["proof", ok["id"], "--pr", pr]},
        {"argv": ["proof", sub["id"], "--pr", pr]},
        {"argv": ["proof", failed["id"], "--pr", pr]},
        {"argv": ["proof", ok["id"], "--pr", stale]},
        {"argv": ["proof", ok["id"], "--pr", "acme/widget#7"]},
        {"argv": ["settle", "-"], "stdin": settlement(**done, receipts=[ok["id"], sub["id"], lies["id"]])},
        {"argv": ["settle", "-"], "stdin": "working...\n" + settlement(**done, receipts=[ok["id"], failed["id"]])},
        {"argv": ["settle", "-", "--outside"], "stdin": settlement(**done, receipts=[ok["id"]])},
        {"argv": ["settle", "-"], "stdin": settlement(outcome="partial", summary="half", left=["tests"], reason="time")},
        {"argv": ["settle", "-"], "stdin": settlement(outcome="blocked", reason="r", needs={"kind": "access", "detail": "a token"})},
        {"argv": ["settle", "-"], "stdin": json.dumps({"settlement": 2, "outcome": "done", "left": [], "extra": 1})},
        {"argv": ["audit", ok["id"], "--class", "routine"]},
        {"argv": ["audit", ok["id"], "--class", "guarded", "--pr", pr]},
        {"argv": ["audit", sub["id"], "--class", "guarded"]},
        {"argv": ["audit", lies["id"], "--force"]},
        {"argv": ["audit", lies["id"], "--outside"]},
        {"argv": ["audit", lies["id"], "--void", "the fresh tree lacked a tool"]},
        {"argv": ["audit", ok["id"], "--outside"]},
        {"argv": ["audit", "sha256:" + "0" * 64]},
        {"argv": ["log", "--kind", "audit."]},
    ]
    return {"steps": steps}


def main(dest, *rest):
    dest = Path(dest).resolve()
    origin, work = dest / "origin.git", dest / "work"
    (dest / "bin").mkdir(parents=True, exist_ok=True)
    gh = dest / "bin/gh"
    gh.write_text(FAKE_GH)
    gh.chmod(0o755)
    db = sqlite3.connect(dest / "store.db")
    db.executescript(SCHEMA)
    db.close()
    git(dest, "init", "-q", "--bare", "-b", "main", str(origin))
    git(dest, "init", "-q", "-b", "main", str(work))
    (work / "sub").mkdir(exist_ok=True)
    (work / "tracked.txt").write_text("one\n")
    (work / "sub/keep.txt").write_text("kept\n")
    git(work, "add", "-A")
    git(work, "commit", "-q", "-m", "first")
    head, tree = git(work, "rev-parse", "HEAD"), git(work, "rev-parse", "HEAD^{tree}")
    git(work, "push", "-q", str(origin), "main", f"main:refs/pull/7/head")
    if list(rest[:1]) == ["--sequence"]:
        Path(rest[1]).write_text(json.dumps(sequence(head, tree), indent=1) + "\n")
    print(json.dumps({"head": head, "tree": tree}))


if __name__ == "__main__":
    main(*sys.argv[1:])
