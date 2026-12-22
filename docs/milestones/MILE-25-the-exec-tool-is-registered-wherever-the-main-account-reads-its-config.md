---
Stable-Id: 01MAFF3F5BFKQ9YWGQ3XRK69A2
Status: InProgress
Phase: 17
Track: rust-port
Priority: P1
---
# 25 — The exec tool is registered wherever the main account reads its config

## What

`podio cell --register` and `podio doctor` also cover `~/.claude/.claude.json` when it exists.

## Why

Claude reads that file instead of `~/.claude.json` when `CLAUDE_CONFIG_DIR` names `~/.claude`, as some hosts set it. podio registered the tool in the other one only, so the main account ran without it or kept an old copy, and doctor passed. An install on three machines showed it on 2026-12-22.

## Done means

- Registering writes both of the main account's files, and doctor names the one that lacks the tool. — evidence: test:crates/podio-cli/tests/machine.rs
- The fix is installed on every machine.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-22 | Initial record. | **structural** |
