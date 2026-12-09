---
Stable-Id: 01M9DFDEKG3APN6ZQY85DQDGF2
Status: Planned
Phase: 4
Track: rust-port
Blocked-on: MILE-2
---
# 3 — Rust audit and settle

## What

Layer 4 (ADR-2): `podio audit` and `podio settle` in Rust, implementing ADR-3's audit strategies and settlement verification.

## Why

Completes settle-with-proof (ADR-3) in the Rust engine.

## Done means

- `podio settle` on examples/settlement/valid/done.json with matching receipts reports verified, and on a tampered receipt reports the problem and exits 1.
- `podio audit` re-runs a receipt in a fresh worktree and records the strategy it ran under, for each of trust, sample, adaptive, by-class and full.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
