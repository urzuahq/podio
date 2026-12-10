#!/usr/bin/env python3
"""Set up what cards.json needs: an empty store, bare origins for four repos and a fake gh.

  card-fixture.py DEST    make DEST/store.db, DEST/origins/acme/<repo>.git and DEST/bin/gh

The repos: acme/web turns Accept (with folder-specific field names) and Apply on, acme/off has a
config without either, acme/bare has no config, acme/bad has an invalid page.accept.from. The fake
gh answers a repo's default branch (main), its .podio/config.yml from the origin's main, and
`repo clone` by cloning the bare origin with origin still naming github.com.

Run the harness with --env PATH=DEST/bin:$PATH --env FAKE_GH_ORIGINS=DEST/origins.
"""
import os
import sqlite3
import subprocess
import sys
from pathlib import Path

FIXED = {"GIT_AUTHOR_NAME": "fixture", "GIT_AUTHOR_EMAIL": "fixture@example.com",
         "GIT_COMMITTER_NAME": "fixture", "GIT_COMMITTER_EMAIL": "fixture@example.com",
         "GIT_AUTHOR_DATE": "2026-12-01T00:00:00Z", "GIT_COMMITTER_DATE": "2026-12-01T00:00:00Z",
         "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
FAKE_GH = """#!/bin/sh
o="$FAKE_GH_ORIGINS"
case "$1 $2" in
  "repo clone")
    git clone -q "$o/$3.git" "$4" || exit 1
    git -C "$4" remote set-url origin "https://github.com/$3.git"
    git -C "$4" config "url.$o/$3.git.insteadOf" "https://github.com/$3.git"
    exit 0 ;;
esac
if [ "$1" = api ]; then
  case "$2" in
    repos/*/*/contents/.podio/config.yml)
      repo=${2#repos/}; repo=${repo%/contents/*}
      text=$(git -C "$o/$repo.git" show main:.podio/config.yml 2>/dev/null | base64 -w0) || text=
      if [ -n "$text" ]; then printf '{"content": "%s"}\\n' "$text"; exit 0; fi ;;
    repos/*/*)
      if [ "$3" = --jq ] && [ -d "$o/${2#repos/}.git" ]; then echo main; exit 0; fi ;;
  esac
fi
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
CONFIGS = {
    "web": "page:\n  apply: true\n  accept:\n    from: [Proposed, Draft]\n    decider:\n      \"\": Deciders\n      docs/rfc: Approvers\n",
    "off": "page:\n  merge: true\n",
    "bare": None,
    "bad": "page:\n  accept:\n    from: [Accepted]\n",
}


def git(cwd, *args):
    subprocess.run(["git", "-C", str(cwd), *args], check=True, capture_output=True, text=True,
                   env={**os.environ, **FIXED})


def main(dest):
    dest = Path(dest).resolve()
    (dest / "bin").mkdir(parents=True, exist_ok=True)
    gh = dest / "bin/gh"
    gh.write_text(FAKE_GH)
    gh.chmod(0o755)
    db = sqlite3.connect(dest / "store.db")
    db.executescript(SCHEMA)
    db.close()
    for name, config in CONFIGS.items():
        origin, work = dest / f"origins/acme/{name}.git", dest / f"work/{name}"
        git(dest, "init", "-q", "--bare", "-b", "main", str(origin))
        git(dest, "init", "-q", "-b", "main", str(work))
        (work / "README.md").write_text("hi\n")
        (work / "docs/rfc").mkdir(parents=True)
        (work / "docs/rfc/RFC-9-plan.md").write_text("# 9\n\n- Status: Proposed\n")
        if config:
            (work / ".podio").mkdir()
            (work / ".podio/config.yml").write_text(config)
        git(work, "add", "-A")
        git(work, "commit", "-q", "-m", "first")
        git(work, "push", "-q", str(origin), "main", "main:rfc-9")


if __name__ == "__main__":
    main(*sys.argv[1:])
