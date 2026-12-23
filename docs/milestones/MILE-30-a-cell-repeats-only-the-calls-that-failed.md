---
Stable-Id: 01MAHP714HY81BAJ29VQC3WGZ3
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 30 — A cell repeats only the calls that failed

## What

A cell leaves a record of its program and every call. `retry` runs it again and makes only the calls that failed. `podio cell --runs` shows the records.

## Why

The maintainer said on 2026-12-23 that this was half the point of code mode: when nine calls of ten work, repeat the one, and be able to trace what an agent did. Calls were journaled, but without the program or the thread that ran it, and nothing could repeat one.

## Done means

- `retry` answers the calls that worked from the record and makes only the failed ones, also from another server after a restart.
- A call that may have run is not made again unless asked.
- `podio cell --runs` lists cells with their thread and failures, and shows one in full.
- Agents on every machine have the tool.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-23 | Initial record, at the maintainer's request. | **structural** |
