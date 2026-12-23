---
Stable-Id: 01MAHHEKN9H6TSMTYJXXSV0FJA
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 27 — podio sets up every agent account the same way

## What

`podio wire` puts one copy of podio's setup in every Claude account on a machine: the guard hook, the hook that reloads a thread's instructions, code mode (`kit/cell.mjs`) and the permission to use it. Code mode gets a page of its own.

## Why

The maintainer asked on 2026-12-23 for this setup to belong to podio, and for code mode, which the orchestrator depends on, to be documented explicitly. Each account was set up by hand, so accounts drifted: one lacked code mode in one of its config files, and another didn't load its instructions on a fresh start. Doctor reported only the first.

## Done means

- `podio wire` gives every account the same hooks, code mode and permissions, keeps everything else in the file, and keeps the file it replaced.
- `podio doctor` fails for an account that differs.
- `docs/code-mode.md` says what code mode is, how it ships and how agents use it.
- podio refuses a command that deletes an agent account's folder or the home folder.
- Codex accounts are covered, or a record says why they aren't.
- Every machine is wired and its doctor passes.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-23 | Initial record, at the maintainer's request. | **structural** |
