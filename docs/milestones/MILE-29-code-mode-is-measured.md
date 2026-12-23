---
Stable-Id: 01MAHNCDEJVXEQQAA3ZXAB9Z68
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 29 — Code mode is measured

## What

`podio cell --report` measures how much of the agents' work goes through code mode and what a step costs there. Code mode loses the delays the first measurements found.

## Why

The maintainer asked on 2026-12-23 to log the move from one-off scripts to code mode and use it to improve. In the seven days before, agents on two machines ran 5,501 one-off scripts, and code mode went unused until the last day. A first trial of the same jobs both ways found code mode no better, and seven times slower on one: each command ran the whole `~/.bashrc` first.

## Done means

- `podio cell --report` counts steps in code mode, one-off scripts and other shell commands by day, and prints none of their text.
- A cell's commands run the shell's startup file once, and local files are read without a shell.
- The trial is repeated on the faster code mode, and its result is written down whichever way it goes.
- The report after a week of use is compared with the seven days before.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-23 | Initial record, at the maintainer's request. | **structural** |
