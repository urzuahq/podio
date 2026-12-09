---
Stable-Id: 01M9DFDD9AVJZG0J2Z0GX9PFRM
Status: Planned
Phase: 2
Track: rust-port
Blocked-on: —
---
# 1 — Rust receipts: podio prove and podio verify

## What

Layer 2 of the Rust port (ADR-2): `podio prove` issues a receipt v1 for a command run against the exact working tree, and `podio verify` checks one against a PR head. Open as podio#7.

## Why

ADR-3 settles task work with receipts, and outside agents need a tool that issues and checks them without the Python engine. The user said go on 2026-12-09.

## Done means

- `cargo test -p podio-cli` passes the prove and verify integration tests: a passing and a failing command, a refused tree change, an ignored file allowed, a different tree and a tampered receipt rejected.
- A receipt from `podio prove` has the same id as `python3 scripts/receipts.py id` computes for it (the cross-check test).

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
