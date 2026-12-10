---
Stable-Id: 01M9DFDEKG3APN6ZQY85DQDGF2
Status: Done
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

- `podio settle` on examples/settlement/valid/done.json with matching receipts reports verified, and on a tampered receipt reports the problem and exits 1. — evidence: test:crates/podio-cli/tests/proof.rs
- `podio audit` re-runs a receipt in a fresh worktree after the repo's setup step and records the strategy it ran under. — evidence: test:crates/podio-cli/tests/proof.rs
- Gate results for a PR head match the running engine's on the same store. — evidence: test:crates/podio-cli/tests/gate.rs, test:examples/conformance/gates.json

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Target moved by RFC-5. | **editorial** |
> | 2026-12-10 | Target moved to 2026-12-10: the port finishes today and shadow running starts tonight. | **editorial** |
> | 2026-12-10 | All three bullets met: `settle_at_head_reports_verified_in_one_line_and_shows_the_record` and `settle_at_head_fails_a_tampered_receipt_a_missing_one_and_another_head` in `crates/podio-cli/tests/proof.rs` (#44); `audit_reruns_in_a_fresh_worktree_and_records_matches_and_mismatches`, `audit_follows_the_strategy_and_its_configured_numbers` and `audit_times_out_and_reports_a_failed_setup` (#39, #41); gate results match the running engine on all 21 steps of `examples/conformance/gates.json` (#51). | **editorial** |
