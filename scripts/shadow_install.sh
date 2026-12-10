#!/usr/bin/env bash
# Writes the shadow-mode files under $HOME without activating anything (docs/cutover.md):
#
#   scripts/shadow_install.sh --candidate ~/.local/lib/podio/podio-<sha>
#
#   ~/.local/bin/podio.pinned        today's ~/.local/bin/podio, copied verbatim: the rollback target
#   ~/.local/lib/podio/primary       the same wrapper with its binary path made absolute
#   ~/.local/lib/podio/candidate     the Rust engine with no fallback: the cutover wrapper
#   ~/.local/lib/podio/shadow        the shadow wrapper: primary answers, candidate is compared
#   ~/.local/lib/podio/scripts/      replay.py, conformance.py, shadow_nightly.py for the nightly unit
#
# The engines' binary paths are absolute because the nightly replay runs each engine with a temp
# HOME. ~/.local/bin/podio is left alone; activating is `cp -p ~/.local/lib/podio/shadow ~/.local/bin/podio`.
set -euo pipefail

candidate=""
while [ $# -gt 0 ]; do
  case "$1" in
    --candidate) candidate=$2; shift 2 ;;
    *) echo "usage: $0 --candidate BINARY" >&2; exit 2 ;;
  esac
done
[ -x "$candidate" ] || { echo "usage: $0 --candidate BINARY (an installed release build)" >&2; exit 2; }
candidate=$(cd "$(dirname "$candidate")" && pwd)/$(basename "$candidate")

bin="$HOME/.local/bin"
lib="$HOME/.local/lib/podio"
here=$(cd "$(dirname "$0")" && pwd)
[ -f "$bin/podio" ] || { echo "no $bin/podio to keep as the primary" >&2; exit 2; }
if [ ! -e "$bin/podio.pinned" ]; then
  if grep -q PODIO_SHADOW_PRIMARY "$bin/podio"; then
    echo "$bin/podio is already a shadow wrapper and there is no podio.pinned" >&2; exit 2
  fi
  cp -p "$bin/podio" "$bin/podio.pinned"
fi
grep -q '^exec "\$HOME/' "$bin/podio.pinned" || { echo "$bin/podio.pinned doesn't exec \"\$HOME/...\"" >&2; exit 2; }
fallback=$(sed -n 's|^export PODIO_FALLBACK=||p' "$bin/podio.pinned")
[ -n "$fallback" ] || { echo "$bin/podio.pinned sets no PODIO_FALLBACK" >&2; exit 2; }
kit=$(dirname "$(dirname "$fallback")")

mkdir -p "$lib/scripts"
sed "s|^exec \"\$HOME/|exec \"$HOME/|" "$bin/podio.pinned" > "$lib/primary"

cat > "$lib/candidate" <<EOF
#!/bin/sh
export PODIO_STATE_ROOT="\$HOME/.local/share/orchestration" PODIO_STATE_FILE=orch.db
export PODIO_HOSTS_FILE="\$HOME/.config/orchestration/hosts.json"
export PODIO_SPOOL="\$HOME/.local/share/orchestration/spool"
export PODIO_LEGACY_REPO_CONFIG=.orch/config.yml
export PODIO_CONFIG_ROOT="\$HOME/.config/orchestration"
export PODIO_KIT="$kit"
exec "$candidate" "\$@"
EOF

cat > "$lib/shadow" <<EOF
#!/bin/sh
export PODIO_STATE_ROOT="\$HOME/.local/share/orchestration" PODIO_STATE_FILE=orch.db
export PODIO_SHADOW_PRIMARY="$lib/primary"
export PODIO_SHADOW_CANDIDATE="$lib/candidate"
export PODIO_SHADOW_DIR="\$HOME/.local/state/podio/shadow"
export PODIO_RECORD="\$HOME/.local/state/podio/record"
exec "$candidate" "\$@"
EOF

chmod 0755 "$lib/primary" "$lib/candidate" "$lib/shadow"
cp "$here/replay.py" "$here/conformance.py" "$here/shadow_nightly.py" "$lib/scripts/"
mkdir -p "$HOME/.local/state/podio/shadow" "$HOME/.local/state/podio/record"
chmod 0700 "$HOME/.local/state/podio/shadow" "$HOME/.local/state/podio/record"
for f in primary candidate shadow; do echo "==> $lib/$f"; cat "$lib/$f"; done
echo "activate: cp -p $lib/shadow $bin/podio"
