---
Stable-Id: 01MAMQM54Q4XXJEH2GDGFM2DPS
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 41 — podio doctor checks which login agents push with

## What

`podio doctor` fails when the git config agents share would push to github.com with a login other than their own ([config.md](../../spec/config.md), Which login agents push with).

## Why

A tool that sets up git for the person can replace the agents' credential helper. Their commits, PRs and merges still show the agents' identity, so nothing but the pushes tells, and nobody looks at those.

## Done means

- The helpers git would ask for github.com are the expected one alone, or the check fails and names the file, the helper it found and the fix.
- One machine-wide setting, `agent_git`, names the file and the helper. Without it the check says nothing; in a shell that doesn't use that file, a note says it wasn't checked, and how to.
- No helper is run, and no helper's arguments are printed.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record. | **structural** |
> | 2026-12-24 | A note where the login wasn't checked; `GIT_CONFIG` is ignored. | additive |
