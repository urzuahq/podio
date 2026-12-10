#!/usr/bin/env bash
# Rehearses RFC-7's switch of a status page to its own user, and the rollback, in a temp root.
#
#   scripts/page_user_rollback_test.sh --candidate BINARY
#
# BINARY is a build of this repo. It prints the install, migrate and rollback scripts and runs
# them with PODIO_ROOT set to a temp directory, as this user, with stub id, sudo, runuser,
# systemctl, systemd-sysusers, systemd-tmpfiles, install and chown that act inside the temp root.
# Nothing outside it is written: no sudo, no real units, no real ~/.config/podio. When
# systemd-analyze is installed, the generated unit is also verified and scored.
set -euo pipefail

candidate=""
while [ $# -gt 0 ]; do
  case "$1" in
    --candidate) candidate=$2; shift 2 ;;
    *) echo "usage: $0 --candidate BINARY" >&2; exit 2 ;;
  esac
done
[ -x "$candidate" ] || { echo "usage: $0 --candidate BINARY" >&2; exit 2; }
candidate=$(cd "$(dirname "$candidate")" && pwd)/$(basename "$candidate")

T=$(mktemp -d "${TMPDIR:-/tmp}/podio-page-rollback.XXXXXX")
[ -n "${KEEP:-}" ] || trap 'rm -rf "$T"' EXIT
R=$T/root
agent=$(id -un)
agent_home=$(getent passwd "$agent" | cut -d: -f6)
real_install=$(command -v install)
mkdir -p "$R" "$T/stubs" "$T/home" "$T/state/rt"
echo '{"scope": "rt", "port": 8123, "url": "https://devbox.example.ts.net:8443"}' > "$T/state/rt/.orch.json"

stub() { printf '#!/usr/bin/env bash\n%s\n' "$2" > "$T/stubs/$1"; chmod +x "$T/stubs/$1"; }
stub id 'case "$*" in "-u") echo 0 ;; "-u podio-page") echo 64999 ;; "-u '"$agent"'") echo 1000 ;; "-nG "*) echo "'"$agent"'" ;; "-un") echo root ;; *) exit 1 ;; esac'
stub sudo 'echo "sudo stub: $*" >> "$STUB_LOG"; exit 1'
stub ss 'cat "$STUB_SS" 2>/dev/null || true'
stub chown 'echo "chown $*" >> "$STUB_LOG"'
stub systemd-sysusers 'echo "systemd-sysusers $*" >> "$STUB_LOG"'
stub runuser 'while [ "$1" != "--" ]; do shift; done; shift; exec "$@"'
stub install 'args=(); while [ $# -gt 0 ]; do case "$1" in -o|-g) shift 2 ;; *) args+=("$1"); shift ;; esac; done; exec '"$real_install"' "${args[@]}"'
stub systemd-tmpfiles 'f=${!#}; while read -r t p m o g _; do [ "$t" = d ] || continue; mkdir -p "$PODIO_ROOT$p"; chmod "$m" "$PODIO_ROOT$p"; done < "$f"'
cat > "$T/stubs/systemctl" <<'PY'
#!/usr/bin/env python3
import os, sys
args = sys.argv[1:]
with open(os.environ["STUB_LOG"], "a") as log:
    log.write("systemctl " + " ".join(args) + "\n")
root = os.environ["PODIO_ROOT"]
if "--user" in args:
    base, target = root + os.environ["STUB_AGENT_HOME"] + "/.config/systemd/user", "default.target.wants"
    args = [a for a in args if a != "--user"]
    if args[0] == "-M":
        args = args[2:]
else:
    base, target = root + "/etc/systemd/system", "multi-user.target.wants"
verb, rest = args[0], [a for a in args[1:] if a != "--now"]
if verb == "daemon-reload":
    sys.exit(0)
for unit in rest:
    name, _, kind = unit.rpartition(".")
    template = name.split("@")[0] + "@." + kind if "@" in name else unit
    if not os.path.exists(os.path.join(base, template)):
        print(f"Unit file {unit} does not exist.", file=sys.stderr)
        sys.exit(1)
    link = os.path.join(base, target, unit)
    if verb == "enable":
        os.makedirs(os.path.dirname(link), exist_ok=True)
        if not os.path.islink(link):
            os.symlink(os.path.join(base, template), link)
    elif verb == "disable":
        if os.path.islink(link):
            os.unlink(link)
    else:
        sys.exit(f"systemctl stub: no verb {verb}")
PY
chmod +x "$T/stubs/systemctl"

fails=0
check() { if [ "$2" = ok ]; then echo "PASS  $1"; else echo "FAIL  $1: $2"; fails=$((fails + 1)); fi; }
yes_or() { if eval "$1"; then echo ok; else echo "$2"; fi; }
mode() { stat -c %a "$1"; }

old_unit_dir="$R$agent_home/.config/systemd/user"
mkdir -p "$old_unit_dir/default.target.wants" "$R$agent_home/.config/podio"
printf '[Unit]\nDescription=Orchestration status page (rt)\n\n[Service]\nExecStart=%s/.local/bin/podio serve rt --port 8123\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n' "$agent_home" > "$old_unit_dir/orchestration-status-rt.service"
ln -s "$old_unit_dir/orchestration-status-rt.service" "$old_unit_dir/default.target.wants/orchestration-status-rt.service"
echo '{"credentials": [{"id": "old"}]}' > "$R$agent_home/.config/podio/passkeys.json"
old_sum=$(cd "$R$agent_home" && sha256sum .config/systemd/user/orchestration-status-rt.service .config/podio/passkeys.json)

gen() { env -u PODIO_SCOPE -u PODIO_PAGE_DIR HOME="$T/home" PODIO_STATE_ROOT="$T/state" "$candidate" page "$@"; }
run() { env PATH="$T/stubs:$PATH" PODIO_ROOT="$R" STUB_LOG="$T/stub.log" STUB_SS="$T/ss" STUB_AGENT_HOME="$agent_home" sh "$@"; }

echo "temp root $T"
echo "== 0. scripts"
gen install --print rt > "$T/install.sh"
gen migrate --print rt > "$T/migrate.sh"
gen rollback --print rt > "$T/rollback.sh"
check "without --print nothing is printed" "$(gen install rt >/dev/null 2>&1 && echo "it ran" || echo ok)"
for f in install migrate rollback; do
  check "$f.sh is valid sh" "$(yes_or "sh -n '$T/$f.sh'" "syntax error")"
done
bin=$(sed -n 's/^BIN=//p' "$T/install.sh")

echo "== 1. install"
run "$T/install.sh" </dev/null 2> "$T/install.err" || { rc=$?; cat "$T/install.err"; check "install ran" "exit $rc"; }
check "the binary is in place and is the candidate" "$(yes_or "cmp -s '$candidate' '$R$bin'" "differs or missing")"
check "the unit template is written" "$(yes_or "[ -f '$R/etc/systemd/system/podio-page@.service' ]" missing)"
check "the scope's port and origin are written" "$(yes_or "grep -qx 'PODIO_PAGE_ORIGIN=https://devbox.example.ts.net:8443' '$R/etc/podio-page/rt.env' && grep -qx 'PODIO_PAGE_PORT=8123' '$R/etc/podio-page/rt.env'" wrong)"
check "private is 0700, the state dir 0711, the socket dir 2750" "$(yes_or "[ $(mode "$R/var/lib/podio-page/private") = 700 ] && [ $(mode "$R/var/lib/podio-page") = 711 ] && [ $(mode "$R/run/podio/rt") = 2750 ]" "$(mode "$R/var/lib/podio-page/private") $(mode "$R/var/lib/podio-page") $(mode "$R/run/podio/rt")")"
check "the credentials dir is 0700" "$(yes_or "[ $(mode "$R/etc/podio-page/credentials") = 700 ]" "$(mode "$R/etc/podio-page/credentials")")"
check "with no terminal the token is asked for, not invented" "$(yes_or "grep -q 'no token stored yet' '$T/install.err' && [ ! -e '$R/etc/podio-page/credentials/gh-token' ]" "token file written")"
check "install starts nothing" "$(yes_or "! grep -q enable '$T/stub.log'" "it enabled a unit")"
cp "$candidate" "$T/tampered" && printf x >> "$T/tampered"
sed "s|^SRC=.*|SRC='$T/tampered'|" "$T/install.sh" > "$T/install-tampered.sh"
check "a binary changed after printing is refused" "$(run "$T/install-tampered.sh" </dev/null >/dev/null 2>&1 && echo "installed it" || echo ok)"

if command -v systemd-analyze >/dev/null; then
  mkdir -p "$T/verify"
  sed "s|^ExecStart=[^ ]*|ExecStart=$candidate|" "$R/etc/systemd/system/podio-page@.service" > "$T/verify/podio-page@.service"
  out=$(cd "$T/verify" && systemd-analyze verify ./podio-page@rt.service 2>&1 | grep podio-page || true)
  check "systemd-analyze verify finds nothing in the unit" "$([ -z "$out" ] && echo ok || echo "$out")"
  cp "$T/verify/podio-page@.service" "$T/verify/podio-page@rt.service"
  score=$(cd "$T/verify" && systemd-analyze security --offline=yes ./podio-page@rt.service 2>/dev/null | sed -n 's/.*Overall exposure level for [^:]*: \([0-9.]*\).*/\1/p')
  echo "systemd-analyze security: exposure $score"
  check "exposure is 2.0 or less" "$(python3 -I -c "import sys; print('ok' if sys.argv[1] and float(sys.argv[1]) <= 2.0 else sys.argv[1] or 'no score')" "$score")"
else
  echo "SKIP  systemd-analyze is not installed"
fi

echo "== 2. migrate"
check "migrate refuses without the token" "$(run "$T/migrate.sh" >/dev/null 2>&1 && echo "it migrated" || echo ok)"
(umask 077 && echo github_pat_rehearsal > "$R/etc/podio-page/credentials/gh-token")
out=$(run "$T/migrate.sh" 2>&1 || true)
check "migrate refuses without the broker socket" "$(grep -q 'no broker for rt' <<<"$out" && echo ok || echo "it didn't stop")"
python3 -I -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$R/run/podio/rt/page.sock"
echo "LISTEN 0 128 127.0.0.1:8123 0.0.0.0:*" > "$T/ss"
out=$(run "$T/migrate.sh" 2>&1 || true)
check "migrate refuses while the old page still holds the port" "$(grep -q 'port 8123 is still in use' <<<"$out" && [ ! -L "$R/etc/systemd/system/multi-user.target.wants/podio-page@rt.service" ] && echo ok || echo "it started anyway")"
rm "$T/ss"
ln -sf "$old_unit_dir/orchestration-status-rt.service" "$old_unit_dir/default.target.wants/orchestration-status-rt.service"
: > "$T/stub.log"
run "$T/migrate.sh" > "$T/migrate.out" 2> "$T/migrate.err" || { rc=$?; cat "$T/migrate.err"; check "migrate ran" "exit $rc"; }
check "today's unit is disabled" "$(yes_or "[ ! -L '$old_unit_dir/default.target.wants/orchestration-status-rt.service' ]" "still enabled")"
check "the page user's unit is enabled" "$(yes_or "[ -L '$R/etc/systemd/system/multi-user.target.wants/podio-page@rt.service' ]" "not enabled")"
a=$(grep -n 'disable --now orchestration-status-rt' "$T/stub.log" | head -1 | cut -d: -f1)
b=$(grep -n 'enable --now podio-page@rt' "$T/stub.log" | head -1 | cut -d: -f1)
check "the old page stops before the new one starts" "$([ -n "$a" ] && [ -n "$b" ] && [ "$a" -lt "$b" ] && echo ok || echo "wrong order")"
check "the cutover date is written" "$(yes_or "grep -Eq '^[0-9]{4}-[0-9]{2}-[0-9]{2}T' '$R/var/lib/podio-page/public/cutover'" missing)"
check "a one-time enrollment code is made for the new page" "$(yes_or "grep -q '\"code\"' '$T/migrate.out' && [ -f '$R/var/lib/podio-page/private/page-enroll.json' ]" "no code")"
check "passkeys are not copied" "$(yes_or "[ ! -e '$R/var/lib/podio-page/private/passkeys.json' ]" "copied")"
check "the old unit and passkeys are kept as they were" "$([ "$(cd "$R$agent_home" && sha256sum .config/systemd/user/orchestration-status-rt.service .config/podio/passkeys.json)" = "$old_sum" ] && echo ok || echo changed)"

echo "== 3. rollback"
: > "$T/stub.log"
run "$T/rollback.sh" > /dev/null 2> "$T/rollback.err" || { rc=$?; cat "$T/rollback.err"; check "rollback ran" "exit $rc"; }
check "the page user's unit is disabled" "$(yes_or "[ ! -L '$R/etc/systemd/system/multi-user.target.wants/podio-page@rt.service' ]" "still enabled")"
check "today's unit is enabled again" "$(yes_or "[ -L '$old_unit_dir/default.target.wants/orchestration-status-rt.service' ]" "not enabled")"
check "today's unit still runs ~/.local/bin/podio serve" "$(yes_or "grep -qx 'ExecStart=$agent_home/.local/bin/podio serve rt --port 8123' '$old_unit_dir/orchestration-status-rt.service'" changed)"
check "the old unit and passkeys are byte for byte as before" "$([ "$(cd "$R$agent_home" && sha256sum .config/systemd/user/orchestration-status-rt.service .config/podio/passkeys.json)" = "$old_sum" ] && echo ok || echo changed)"
check "the page user's files are kept for a later switch" "$(yes_or "[ -f '$R/var/lib/podio-page/private/page-enroll.json' ] && [ -x '$R$bin' ] && [ -f '$R/etc/systemd/system/podio-page@.service' ]" "something was removed")"
rm "$old_unit_dir/orchestration-status-rt.service"
out=$(run "$T/rollback.sh" 2>&1 >/dev/null || true)
check "with the old unit file gone, rollback says to run podio status init" "$(grep -q 'podio status init' <<<"$out" && echo ok || echo "no hint")"
printf '[Unit]\nDescription=Orchestration status page (rt)\n\n[Service]\nExecStart=%s/.local/bin/podio serve rt --port 8123\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n' "$agent_home" > "$old_unit_dir/orchestration-status-rt.service"

echo "== 4. switch again"
run "$T/migrate.sh" > /dev/null 2> "$T/migrate2.err" || { rc=$?; cat "$T/migrate2.err"; check "second migrate ran" "exit $rc"; }
check "a second switch works after a rollback" "$(yes_or "[ -L '$R/etc/systemd/system/multi-user.target.wants/podio-page@rt.service' ] && [ ! -L '$old_unit_dir/default.target.wants/orchestration-status-rt.service' ]" "not switched")"
check "sudo was only ever the stub, asked only to list" "$(grep 'sudo stub' "$T/stub.log" | grep -qv -- '-n -l -U' && echo "sudo ran something" || echo ok)"

echo "== $([ $fails -eq 0 ] && echo "page user rollback test passed" || echo "$fails check(s) failed")"
exit $((fails > 0))
