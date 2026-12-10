#!/usr/bin/env python3
"""Set up what gates.json needs: a store with tracked PRs and a fake gh that answers every GitHub
read a gate makes from DEST/gh/answers.json, so both engines see the same GitHub.

  gates-fixture.py DEST                 make DEST/store.db, DEST/bin/gh and DEST/gh/answers.json
  gates-fixture.py DEST --sequence OUT  also write the sequence

Run the harness with --env PATH=DEST/bin:$PATH --env FAKE_GH_DIR=DEST/gh. The fake gh keeps no
state: a posted trigger succeeds and changes nothing GitHub answers afterwards.
"""
import base64
import json
import sqlite3
import sys
from pathlib import Path

REPO = "acme/widget"
URL = f"https://github.com/{REPO}/pull"
HEAD = "0123456789abcdef0123456789abcdef01234567"
OTHER = "f" * 40
LONG_AGO = "2026-12-01T00:00:00+00:00"
LATER = "2026-12-02T00:00:00Z"
CONFIG = """gates:
  review:
    trigger: {mode: auto, comment: "@bot review", as: user}
    result: {review_by: "bot[bot]", unavailable_text: ["Rate limit exceeded"]}
    when: {classes: [standard], code_only: true}
    unavailable: proceed
  strict:
    trigger: {mode: auto, comment: "@bot review"}
    result: {review_by: "bot[bot]"}
    when: {classes: [protected]}
    unavailable: block
  lint:
    trigger: {mode: none}
    result: {check: "lint / run"}
    timeout: 2h
  person:
    trigger: {mode: card, comment: "/review"}
    result: {review_by: alice}
    skippable: true
"""
BAD_CONFIG = "gates:\n  review:\n    trigger: {mode: sometimes}\n    result: {check: x}\n"
FAKE_GH = r'''#!/usr/bin/env python3
import json, os, sys
a = sys.argv[1:]
answers = json.load(open(os.path.join(os.environ["FAKE_GH_DIR"], "answers.json")))
def key():
    if a[:2] in (["pr", "view"], ["pr", "comment"]):
        return " ".join(a[:3])
    if a[:1] == ["api"]:
        rest = [x for x in a[1:] if x != "--paginate"]
        if rest[0] == "graphql":
            f = dict(x.split("=", 1) for x in a if "=" in x and not x.startswith("query="))
            return f"graphql {f['owner']}/{f['name']}#{f['n']}"
        return "api " + rest[0].split("?")[0]
    return " ".join(a)
got = answers.get(key())
if got is None:
    sys.stderr.write("gh: Not Found (HTTP 404)\n")
    sys.exit(1)
sys.stdout.write(got)
'''
SCHEMA = """
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS records (coll TEXT NOT NULL, key TEXT NOT NULL, pos INTEGER NOT NULL, doc TEXT NOT NULL,
                                    PRIMARY KEY (coll, key));
CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT NOT NULL, actor TEXT NOT NULL,
                                   kind TEXT NOT NULL, key TEXT, payload TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS events_kind ON events (kind, id);
"""


def lines(*docs):
    return "".join(json.dumps(d) + "\n" for d in docs)


def content(text):
    return json.dumps({"content": base64.b64encode(text.encode()).decode()})


def entry(state, triggered_at, why=None, by="me"):
    return {"head": HEAD, "state": state, "why": why, "triggered_at": triggered_at, "by": by}


def prs():
    def pr(n, klass="standard", repo=REPO, **kw):
        return {"url": f"https://github.com/{repo}/pull/{n}", "repo": repo, "number": n,
                "added": LONG_AGO, "domain": None, "class": klass, **kw}
    return [
        pr(7),
        pr(8),
        pr(9, domain="api"),
        pr(11),
        pr(12, gates={"review": entry("pending", LONG_AGO), "old": entry("clean", LONG_AGO)}),
        pr(13, gates={"review": entry("pending", LONG_AGO), "strict": entry("skipped", None, "by rule class protected", None)}),
        pr(14, domain="web"),
        pr(15, klass="protected", user_class="standard"),
        pr(1, repo="other/plain"),
        pr(1, repo="bad/config"),
    ]


def answers():
    a = {
        "api user": "me\n",
        f"api repos/{REPO}/contents/.podio/config.yml": content(CONFIG),
        "api repos/bad/config/contents/.podio/config.yml": content(BAD_CONFIG),
        f"api repos/{REPO}/commits/{HEAD}/check-runs": lines(
            {"name": "lint / run", "status": "completed", "conclusion": "failure", "started_at": "2026-12-01T00:00:00Z"},
            {"name": "lint / run", "status": "completed", "conclusion": "success", "started_at": "2026-12-01T01:00:00Z"}),
    }
    for n in (7, 8, 9, 11, 12, 13, 14, 15):
        a[f"pr view {URL}/{n}"] = json.dumps({"state": "OPEN", "headRefOid": HEAD})
        a[f"pr comment {URL}/{n}"] = f"{URL}/{n}#issuecomment-1\n"
        a[f"api repos/{REPO}/pulls/{n}/files"] = "src/main.rs\nREADME.md\n"
    a[f"pr view {URL}/11"] = json.dumps({"state": "CLOSED", "headRefOid": HEAD})
    a[f"api repos/{REPO}/pulls/8/files"] = "README.md\ndocs/guide.txt\n"
    a[f"api repos/{REPO}/pulls/7/reviews"] = lines(
        {"login": "bot[bot]", "commit_id": OTHER, "state": "COMMENTED"},
        {"login": "bot[bot]", "commit_id": HEAD, "state": "COMMENTED"})
    a[f"graphql {REPO}#7"] = lines({"resolved": False, "author": "bot"}, {"resolved": True, "author": "bot"},
                                   {"resolved": False, "author": "alice"})
    a[f"api repos/{REPO}/issues/7/comments"] = ""
    a[f"api repos/{REPO}/issues/14/comments"] = ""
    a[f"api repos/{REPO}/pulls/14/reviews"] = lines({"login": "bot[bot]", "commit_id": HEAD, "state": "APPROVED"})
    a[f"graphql {REPO}#14"] = lines({"resolved": True, "author": "bot"})
    a[f"api repos/{REPO}/pulls/12/reviews"] = ""
    a[f"graphql {REPO}#12"] = ""
    a[f"api repos/{REPO}/issues/12/comments"] = lines(
        {"login": "bot[bot]", "created_at": "2026-11-30T00:00:00Z", "body": "Rate limit exceeded long before"},
        {"login": "bot[bot]", "created_at": LATER, "body": "> [!WARNING]\n> ## Rate limit exceeded\n> wait 5 minutes"})
    a[f"api repos/{REPO}/pulls/13/reviews"] = ""
    a[f"graphql {REPO}#13"] = ""
    a[f"api repos/{REPO}/issues/13/comments"] = ""
    a[f"api repos/{REPO}/pulls/15/reviews"] = ""
    a[f"graphql {REPO}#15"] = ""
    a[f"api repos/{REPO}/issues/15/comments"] = lines(
        {"login": "bot[bot]", "created_at": "2099-01-01T00:00:00Z",
         "body": "<!-- note -->\n<b>Review skipped</b>\n\n> Draft detected. Mark it ready to review."})
    return a


def sequence():
    t = lambda n, sha=HEAD: f"{URL}/{n}@{sha}"
    steps = [
        {"argv": ["gate", "status", t(7)]},
        {"argv": ["gate", "run", t(7)]},
        {"argv": ["gate", "status", t(7, HEAD[:7])]},
        {"argv": ["gate", "run", t(7)]},
        {"argv": ["gate", "run", t(8)]},
        {"argv": ["gate", "status", t(9)], "actor": "domain/web"},
        {"argv": ["gate", "run", t(14)], "actor": "domain/web"},
        {"argv": ["gate", "run", t(10)]},
        {"argv": ["gate", "run", t(11)]},
        {"argv": ["gate", "status", t(11)]},
        {"argv": ["gate", "status", t(7, OTHER)]},
        {"argv": ["gate", "status", t(12)]},
        {"argv": ["gate", "status", t(13)]},
        {"argv": ["gate", "run", t(15)]},
        {"argv": ["gate", "status", "https://github.com/other/plain/pull/1@abcdef0"]},
        {"argv": ["gate", "status", "https://github.com/bad/config/pull/1@abcdef0"]},
        {"argv": ["gate", "status", "nope"]},
        {"argv": ["gate", "status", "https://example.com/x@abcdef0"]},
        {"argv": ["gate", "skip", t(7), "person", "--why", "not needed"]},
        {"argv": ["pr", "list"]},
        {"argv": ["log", "--kind", "gate."]},
    ]
    return {"steps": steps}


def main(dest, *rest):
    dest = Path(dest).resolve()
    for sub in ("bin", "gh"):
        (dest / sub).mkdir(parents=True, exist_ok=True)
    gh = dest / "bin/gh"
    gh.write_text(FAKE_GH)
    gh.chmod(0o755)
    (dest / "gh/answers.json").write_text(json.dumps(answers(), indent=1) + "\n")
    db = sqlite3.connect(dest / "store.db")
    db.executescript(SCHEMA)
    db.executemany("INSERT OR REPLACE INTO records (coll, key, pos, doc) VALUES ('prs', ?, ?, ?)",
                   [(p["url"], i, json.dumps(p)) for i, p in enumerate(prs())])
    db.commit()
    db.close()
    if list(rest[:1]) == ["--sequence"]:
        Path(rest[1]).write_text(json.dumps(sequence(), indent=1) + "\n")


if __name__ == "__main__":
    main(*sys.argv[1:])
