---
Stable-Id: 01M9DFDJYV49J7A92EYNMRZ5EP
Status: Done
Phase: 5
Track: rust-port
Depends-on: MILE-2
Target: 2026-12-19
Priority: P0
---
# 4 — Status page

## What

Layer 5 (ADR-2): the status page served by the Rust engine: build, serve, the scheduled pull, the waiting list, sign-in, server-pushed updates, and the page actions (Merge, Approve, Accept, Apply, answers to decisions and todos), reading GitHub as RFC-1 sets out.

## Why

The page is where the person decides; it depends on every layer before it. RFC-1.

## Done means

- The Rust page runs beside the running one on another port against the live store and shows the same cards. — waived: scope-changed-by-decision -- per urzuahq decision 4246, the user dropped the live card-by-card comparison on 2026-12-16
- Every page action has a test against a stubbed GitHub, including approve-once-per-head and refusal on a moved head. — evidence: test:crates/podio-cli/tests/serve.rs
- A state change reaches a connected page within two seconds. — waived: scope-changed-by-decision -- per urzuahq decision 4246, the user dropped the two-second bound left to #180 on 2026-12-16

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Target moved by RFC-5. | **editorial** |
> | 2026-12-10 | Target moved to 2026-12-11: the port finishes today and shadow running starts tonight. | **editorial** |
> | 2026-12-10 | Work merged: page cards (#48, `crates/podio-cli/tests/cards.rs`, `page.rs`), `podio build` and `podio pull` (#57, `crates/podio-cli/tests/build.rs`) and `status` (#56). No Done-means bullet is met: the Rust page server, sign-in, server-pushed updates and the page actions are in open #54. | **editorial** |
> | 2026-12-15 | Priority P0 and Target 2026-12-19, from the roadmap review the maintainer approved (urzuahq decision 3885, 2026-12-15). | **substantive** |
> | 2026-12-16 | Audit: second bullet met by `crates/podio-cli/tests/serve.rs` (`approve_reviews_the_exact_head_of_a_gate_card_and_never_merges`, `accept_refuses_a_branch_that_moved_since_the_card_and_pushes_nothing`, `apply_refuses_no_session_another_patch_a_changed_card_and_a_moved_head`, `approve_merge_approves_at_the_head_and_leaves_the_merge_to_the_watch`); a second approval at an already approved head and the two-second bound on the stream test are in open #180. First bullet not yet: no card-by-card comparison of the two pages on a live snapshot is recorded. | **evidence** |
> | 2026-12-16 | Done, per urzuahq decision 4246 (the user, 2026-12-16): the second bullet is met as in the audit entry; the card-by-card live comparison and the two test gaps left to #180 are dropped. | **substantive** |
