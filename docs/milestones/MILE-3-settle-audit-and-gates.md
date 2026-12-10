---
Stable-Id: 01M9DFDEKG3APN6ZQY85DQDGF2
Status: Planned
Phase: 4
Track: rust-port
Depends-on: MILE-2
Target: 2026-12-10
---
# 3 — Settle, audit and gates

## What

Layer 4 (ADR-2): `podio settle`, `podio audit` (every strategy: trust, sample, adaptive, by-class, full), receipt intake, proof lookup, `podio gate run` and `podio gate status`, and taking in garita's risk report.

## Why

Completes settle-with-proof (ADR-3) in the Rust engine.

## Done means

- `podio settle` on examples/settlement/valid/done.json with matching receipts reports verified, and on a tampered receipt reports the problem and exits 1.
- `podio audit` re-runs a receipt in a fresh worktree after the repo's setup step and records the strategy it ran under.
- Gate results for a PR head match the running engine's on the same store.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Target moved by RFC-5. | **editorial** |
> | 2026-12-10 | Target moved to 2026-12-10: the port finishes today and shadow running starts tonight. | **editorial** |
