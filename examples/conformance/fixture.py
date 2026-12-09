#!/usr/bin/env python3
"""Copy a store and add what the message sequences need: roster threads with routes, inbox items,
undelivered and owed messages, open decisions and cards, PRs, and spend inside the current week.

  fixture.py SOURCE DEST [never|urgent|default]

The optional third argument sets how central is woken.
"""
import datetime
import json
import shutil
import sqlite3
import sys


def put(db, coll, items, start=0):
    for pos, doc in enumerate(items, start):
        key = str(doc["id"] if "id" in doc else doc.get("name") or doc.get("url") or f"#{pos}")
        if coll in ("spend", "changes"):
            key = f"#{pos}"
        db.execute("INSERT OR REPLACE INTO records VALUES (?, ?, ?, ?)",
                   (coll, key, pos, json.dumps(doc, ensure_ascii=False)))


def count(db, coll):
    return db.execute("SELECT COUNT(*) FROM records WHERE coll = ?", (coll,)).fetchone()[0]


def main(source, dest, wake=None):
    shutil.copyfile(source, dest)
    db = sqlite3.connect(dest, isolation_level=None)
    now = datetime.datetime.now().astimezone().replace(microsecond=0)
    ago = lambda **kw: (now - datetime.timedelta(**kw)).isoformat()
    t = lambda doc: {"tier": "domain", "state": "moving", "added": ago(days=30), **doc}
    put(db, "threads", [
        t({"name": "Docs", "thread_id": "t-docs", "budget": 25.0, "period": "month"}),
        t({"name": "api", "budget": 10.0}),
        t({"name": "Flaky", "thread_id": "t-fail"}),
        t({"name": "Remote", "thread_id": "t-remote", "env": "env-remote"}),
        t({"name": "Far", "thread_id": "t-far", "env": "env-far", "machine": "far-box"}),
        {"name": "Boss", "tier": "central", "thread_id": "t-boss", "state": "moving", "added": ago(days=30)},
    ], count(db, "threads"))
    put(db, "inbox", [
        {"id": 9, "from": "domain/billing", "kind": "request", "ref": "pr-4", "at": ago(hours=30), "woke": False,
         "summary": "Can you look at the invoice rounding?", "text": "Can you look at the invoice rounding?\nSecond line."},
        {"id": 10, "from": "domain/search", "kind": "fyi", "ref": None, "at": ago(hours=2), "woke": False,
         "wake_asked": True, "summary": "Evals done", "text": "Evals done"},
        {"id": 11, "from": "central", "kind": "ack", "ref": "x", "at": ago(hours=50), "woke": False,
         "summary": "old, read", "text": "old, read", "read_at": ago(hours=40)},
        {"id": 12, "from": "domain/billing", "kind": "report", "ref": "it's", "at": ago(hours=1), "woke": False,
         "summary": "mine", "text": "mine"},
    ])
    put(db, "messages", [
        {"id": 13, "to": "Docs", "kind": "request", "ref": "style guide", "sent": ago(hours=30), "needs_reply": True,
         "summary": "Draft the style guide", "text": "FROM: central · KIND: request · REF: style guide\n\nDraft the style guide\n",
         "delivered": True, "route": "local", "delivered_at": ago(hours=30)},
        {"id": 14, "to": "Remote", "kind": "fyi", "ref": None, "sent": ago(hours=5), "needs_reply": False,
         "summary": "heads up", "text": "FROM: central · KIND: fyi · REF: -\n\nheads up\n",
         "delivered": False, "route": "mcp", "error": "no ssh route to environment env-remote"},
        {"id": 15, "to": "Flaky", "kind": "request", "ref": "r", "sent": ago(hours=3), "needs_reply": True,
         "summary": "undelivered and owed", "text": "FROM: central · KIND: request · REF: r\n\nundelivered and owed\n",
         "delivered": False, "route": "local", "error": "boom"},
        {"id": 16, "to": "Docs", "kind": "ack", "ref": None, "sent": ago(hours=2), "needs_reply": True,
         "summary": "answered", "text": "FROM: central · KIND: ack · REF: -\n\nanswered\n",
         "delivered": True, "route": "local", "delivered_at": ago(hours=2), "replied_at": ago(hours=1)},
        {"id": 17, "to": "Billing", "kind": "report", "ref": None, "sent": ago(hours=1), "needs_reply": False,
         "summary": "old format, no text"},
    ], count(db, "messages"))
    put(db, "decisions", [
        {"id": 18, "title": "Ship the thing?", "replies": ["yes", "no"], "domain": "Billing", "urgent": True,
         "since": ago(hours=6), "links": [{"label": "PR", "url": "https://github.com/o/r/pull/4"}]},
        {"id": 19, "title": "Pick a name", "since": ago(hours=9), "page": False},
        {"id": 20, "title": "Settled", "since": ago(hours=9), "answered_at": ago(hours=1), "answer": "x", "via": "chat"},
    ], count(db, "decisions"))
    put(db, "todos", [
        {"id": 21, "title": "Merge o/r#4", "since": ago(hours=4), "urgent": True,
         "merge": {"url": "https://github.com/o/r/pull/4", "head": "a" * 40}},
        {"id": 22, "title": "Rotate the key", "since": ago(hours=8)},
        {"id": 23, "title": "Ejected", "since": ago(hours=8),
         "merge": {"url": "https://github.com/o/r/pull/5", "head": "b" * 40, "queue_ejected": {"head": "b" * 40}}},
        {"id": 24, "title": "Done", "since": ago(hours=8), "done_at": ago(hours=1)},
    ], count(db, "todos"))
    put(db, "prs", [
        {"url": "https://github.com/o/r/pull/4", "repo": "o/r", "number": 4, "added": ago(days=1), "domain": "Billing",
         "class": "unknown", "state": "green"},
        {"url": "https://github.com/o/r/pull/5", "repo": "o/r", "number": 5, "added": ago(days=1), "domain": "Billing",
         "class": "unknown", "state": "running"},
        {"url": "https://github.com/o/r/pull/6", "repo": "o/r", "number": 6, "added": ago(days=1), "domain": "Gone",
         "class": "unknown", "state": "running"},
        {"url": "https://github.com/o/r/pull/7", "repo": "o/r", "number": 7, "added": ago(days=1), "domain": "Billing",
         "class": "unknown", "state": "merged"},
    ], count(db, "prs"))
    put(db, "spend", [
        {"domain": "Docs", "amount": 3.3, "what": "a", "when": ago(minutes=5)},
        {"domain": "Docs", "amount": 0.1, "what": "b", "when": ago(minutes=4)},
        {"domain": "Docs", "amount": 0.2, "what": "c", "when": ago(minutes=3)},
        {"domain": "Billing", "amount": 7, "what": "int", "when": ago(minutes=2)},
        {"domain": "Billing", "amount": 1, "what": "old", "when": ago(days=60)},
    ], count(db, "spend"))
    metas = [("seq", 24), ("last_pull", ago(hours=3)), ("central_pull", "hourly"), ("idle_since", ago(hours=2))]
    if wake:
        metas.append(("central_wake", wake))
    for k, v in metas:
        db.execute("INSERT OR REPLACE INTO meta VALUES (?, ?)", (k, json.dumps(v)))
    db.close()


if __name__ == "__main__":
    main(*sys.argv[1:4])
