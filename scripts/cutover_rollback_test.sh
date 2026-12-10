#!/usr/bin/env bash
# Rehearses shadow install, cutover and rollback in a throwaway HOME with a throwaway store, and
# checks that rollback is "restore the old wrapper and the old config path; the store is unchanged".
#
#   scripts/cutover_rollback_test.sh --pinned WRAPPER --candidate BINARY
#
# WRAPPER is today's wrapper script (it must exec "$HOME/.local/lib/podio/<binary>"); BINARY is a
# release build of this repo. Nothing outside the temp HOME is written; gh, t3 and ssh are stubs.
set -euo pipefail

pinned="" candidate=""
while [ $# -gt 0 ]; do
  case "$1" in
    --pinned) pinned=$2; shift 2 ;;
    --candidate) candidate=$2; shift 2 ;;
    *) echo "usage: $0 --pinned WRAPPER --candidate BINARY" >&2; exit 2 ;;
  esac
done
[ -f "$pinned" ] && [ -x "$candidate" ] || { echo "usage: $0 --pinned WRAPPER --candidate BINARY" >&2; exit 2; }

real_home=$HOME
here=$(cd "$(dirname "$0")" && pwd)
pinned_bin=$(sed -n 's|^exec "\$HOME/\([^"]*\)".*|\1|p' "$pinned")
[ -n "$pinned_bin" ] || { echo "$pinned doesn't exec a binary under \$HOME" >&2; exit 2; }

T=$(mktemp -d "${TMPDIR:-/tmp}/podio-rollback.XXXXXX")
[ -n "${KEEP:-}" ] || trap 'rm -rf "$T"' EXIT
mkdir -p "$T/.local/bin" "$T/.local/lib/podio" "$T/stubs" "$T/.local/share/orchestration" "$(dirname "$T/$pinned_bin")"
cp "$real_home/$pinned_bin" "$T/$pinned_bin"
cp -p "$pinned" "$T/.local/bin/podio"
cp "$candidate" "$T/.local/lib/podio/podio-candidate"
for s in gh t3 ssh; do printf '#!/bin/sh\necho "stub $0" >&2\nexit 1\n' > "$T/stubs/$s"; chmod +x "$T/stubs/$s"; done
HOME=$T "$here/shadow_install.sh" --candidate "$T/.local/lib/podio/podio-candidate" >/dev/null
lib="$T/.local/lib/podio"

export HOME=$T PATH="$T/stubs:$T/.local/bin:$PATH" PODIO_SCOPE=rt PODIO_ACTOR=central
unset PODIO_FALLBACK PODIO_RECORD PODIO_STATE_ROOT PODIO_STATE_FILE PODIO_SHADOW_PRIMARY PODIO_KIT PODIO_CONFIG_ROOT
store="$T/.local/share/orchestration/rt/orch.db"
fails=0
check() { if [ "$2" = ok ]; then echo "PASS  $1"; else echo "FAIL  $1: $2"; fails=$((fails + 1)); fi; }
same() { if [ "$2" = "$3" ]; then echo ok; else echo "differs"; fi; }
install_as_podio() { cp -p "$1" "$T/.local/bin/podio"; }
reads() { for c in "thread list" "todo list" "decision list" "waiting --line --json"; do echo "## $c"; podio $c 2>&1 | sed -E 's/[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+(Z|[+-][0-9:]+)/<ts>/g'; done; }
dump() {
  python3 -I - "$store" <<'PY'
import hashlib, json, sqlite3, sys
db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
rows = []
for table, order in (("meta", "key"), ("records", "coll, key"), ("events", "id")):
    rows += [table] + [list(r) for r in db.execute(f"SELECT * FROM {table} ORDER BY {order}")]
print(hashlib.sha256(json.dumps(rows, sort_keys=True).encode()).hexdigest()[:16],
      db.execute("PRAGMA integrity_check").fetchone()[0],
      db.execute("SELECT count(*) FROM records").fetchone()[0], "records",
      db.execute("SELECT count(*) FROM events").fetchone()[0], "events")
PY
}
todo_titles() { podio todo list 2>/dev/null | python3 -I -c 'import json,sys; print(sorted(t["title"] for t in json.load(sys.stdin)))'; }

echo "temp HOME $T"
echo "== 0. before: today's wrapper"
podio thread add web --tier domain >/dev/null
podio todo add "First, written by the old engine" >/dev/null
podio decision add --title "Ship it?" --what x --why y --recommend yes --reply yes >/dev/null
podio note "seeded" >/dev/null
r0=$(reads)
echo "store: $(dump)"

echo "== 1. shadow mode"
install_as_podio "$lib/shadow"
night() {
  python3 -I "$lib/scripts/shadow_nightly.py" --record "$T/.local/state/podio/record" --out "$T/.local/state/podio/shadow" \
    --state-root "$T/.local/share/orchestration" --state-file orch.db --place '.local/share/orchestration/{scope}/orch.db' \
    --a "$lib/primary" --b "$lib/candidate" --scope rt
}
night >/dev/null
r1=$(reads)
check "shadow mode answers reads exactly as today's wrapper" "$(same x "$r0" "$r1")"
for _ in $(seq 100); do
  [ "$(cat "$T"/.local/state/podio/shadow/shadow-*.jsonl 2>/dev/null | wc -l)" -ge 4 ] && break
  sleep 0.1
done
podio todo add "Second, written through the shadow wrapper by the old engine" >/dev/null
summary=$(podio shadow report | python3 -I -c 'import json,sys; r=json.load(sys.stdin); print(json.dumps({k: r["commands"][k]["outcomes"] for k in sorted(r["commands"])}))')
echo "shadow report: $summary"
check "every shadowed read was logged" "$([ "$(cat "$T"/.local/state/podio/shadow/shadow-*.jsonl | wc -l)" -ge 4 ] && echo ok || echo missing)"
check "the write was recorded for the nightly replay, not shadowed" "$(grep -q '"todo","add"' "$T"/.local/state/podio/record/rt.jsonl && echo ok || echo "not in the record log")"
nightly=$(night || true)
echo "nightly replay: $(echo "$nightly" | python3 -I -c 'import json,sys; s=json.load(sys.stdin)["scopes"][0]; print(json.dumps({k: s.get(k) for k in ("cases", "kinds", "ok", "diff_places", "error")}))')"
check "the nightly replay ran the recorded day" "$(echo "$nightly" | python3 -I -c 'import json,sys; s=json.load(sys.stdin)["scopes"][0]; print("ok" if s.get("cases", 0) > 0 and "error" not in s else s)')"
echo "store: $(dump)"

echo "== 2. cutover"
install_as_podio "$lib/candidate"
repo="$T/repo"
git init -q "$repo" && git -C "$repo" config user.email t@example.invalid && git -C "$repo" config user.name t
mkdir -p "$repo/.orch" && echo "risk: {}" > "$repo/.orch/config.yml"
git -C "$repo" add -A && git -C "$repo" commit -qm "repo config"
mkdir -p "$repo/.podio" && git -C "$repo" mv .orch/config.yml .podio/config.yml && git -C "$repo" commit -qm "Move repo config to .podio/config.yml"
podio todo add "Third, written by the Rust engine after cutover" >/dev/null
check "the Rust engine reads the old engine's store" "$(todo_titles | grep -q 'Second' && echo ok || echo "old rows missing")"
after_cutover=$(dump)
echo "store: $after_cutover"

echo "== 3. rollback"
install_as_podio "$T/.local/bin/podio.pinned"
git -C "$repo" revert --no-edit HEAD >/dev/null
check "the wrapper is today's again, byte for byte" "$(cmp -s "$pinned" "$T/.local/bin/podio" && echo ok || echo differs)"
check "the old config path is back" "$([ -f "$repo/.orch/config.yml" ] && [ ! -e "$repo/.podio/config.yml" ] && echo ok || echo "not restored")"
check "rollback itself leaves the store as the cutover left it" "$(same x "$after_cutover" "$(dump)")"
titles=$(todo_titles)
echo "todo titles after rollback: $titles"
check "the old engine reads every row, including the Rust engine's" "$(echo "$titles" | grep -q 'Third' && echo "$titles" | grep -q 'First' && echo ok || echo "rows missing")"
check "store integrity after rollback" "$(dump | grep -q ' ok ' && echo ok || echo "integrity_check failed")"
podio todo add "Fourth, written by the old engine after rollback" >/dev/null
check "the old engine writes after rollback" "$(todo_titles | grep -q 'Fourth' && echo ok || echo "write failed")"
echo "store: $(dump)"
echo "== $([ $fails -eq 0 ] && echo "rollback test passed" || echo "$fails check(s) failed")"
exit $((fails > 0))
