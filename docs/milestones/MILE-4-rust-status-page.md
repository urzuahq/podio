---
Stable-Id: 01M9DFDJYV49J7A92EYNMRZ5EP
Status: Planned
Phase: 5
Track: rust-port
Blocked-on: MILE-2
---
# 4 — Rust status page

## What

Layer 5 (ADR-2): the status page served by the Rust engine, with server-pushed updates and the page actions (Merge, Approve, Accept, Apply, gates), following RFC-1 for GitHub reads.

## Why

The page is where the person makes decisions; it moves last because it depends on every other layer. RFC-1.

## Done means

- The Rust engine serves the page and /events, and a state change reaches a connected page within two seconds.
- Every page action route has a test against a stubbed GitHub, including approve-once-per-head and refusal on a moved head.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
