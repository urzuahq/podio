#!/usr/bin/env bash
# Stands in for a login wrapper that stays in between instead of handing over to Claude Code.
sleep 0.05
"$(dirname "$0")/fake-claude.mjs" "$@"
code=$?
exit $code
