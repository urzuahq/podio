---
Stable-Id: 01M9DFDD9AVJZG0J2Z0GX9PFRM
Status: Done
Phase: 2
Track: rust-port
Target: 2026-12-11
---
# 1 — Rust receipts: podio prove and podio verify

## What

Layer 2 of the Rust port (ADR-2): `podio prove` issues a receipt v1 for a command run against the exact working tree, and `podio verify` checks one against a PR head. Open as podio#7.

## Why

ADR-3 settles task work with receipts; they are the first commands the Rust engine owns.

## Done means

- `cargo test -p podio-cli` passes the prove and verify integration tests: a passing and a failing command, a refused tree change, an ignored file allowed, a different tree and a tampered receipt rejected. — evidence: test:crates/podio-cli/tests/cli.rs
- A receipt from `podio prove` has the same id as `python3 scripts/receipts.py id` computes for it (the cross-check test). — evidence: test:crates/podio-cli/tests/cli.rs

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Both bullets met: `cargo test -p podio-cli` passes the prove and verify tests in `crates/podio-cli/tests/cli.rs` (`proves_a_passing_command`, `proves_true_and_false`, `refuses_when_the_command_changes_a_tracked_file`, `allows_ignored_output`, `rejects_a_different_tree`, `rejects_a_tampered_receipt`), and `matches_the_reference_receipt_id` checks the id against `scripts/receipts.py id`; merged in #7. | **editorial** |
