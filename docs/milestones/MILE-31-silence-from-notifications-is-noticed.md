---
Stable-Id: 01MAHZNPMG959VQQMXS8DFB0C2
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 31 — Silence from notifications is noticed

## What

A scope notifies for every new item unless it asks for less, and podio says so when items wait on the person and no notification goes out.

## Why

On 2026-12-23 the maintainer had never had a notification from this scope. The level defaulted to urgent, almost nothing is marked urgent, and nothing reported the silence. A scope that wants only urgent ones sets `notify.level` to `urgent`.

## Done means

- An unset `notify.level` reads as `default`; a level that is set, also by the legacy `notify` key, is kept.
- `podio doctor` and the page report five or more items that waited on the person in three days with no notification, and name the likely cause.
- Items settled within two hours, and merge cards that are with their domain or already approved, don't count.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-23 | Initial record. | **structural** |
