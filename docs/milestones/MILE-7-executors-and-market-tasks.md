---
Stable-Id: 01M9E9QMS8ZZ0EV91P3HSMWKCH
Status: Done
Phase: 8
Track: rust-port
Depends-on: MILE-3
Implements: RFC-4
Target: 2026-12-23
Priority: P1
---
# 7 — Executors and market tasks

## What

RFC-4's executor boundary beyond the local one: the adapter protocol (dispatch, status, collect, confirm, cancel), dispatch rules and trust floors per risk class in scope config, review-gated dispatch, the `review` trust rule in `podio settle`, payout confirmation and spending caps, and a reference adapter tested against a mock market.

## Why

A task agent is an outsourced subagent (RFC-4): domains hand tasks to whichever executor a scope configures, and work from outside agents counts only when a reviewer above the scope's trust floor accepted it.

## Done means

- A task posted through the mock market with a floor on its review step is reviewed, settled with the `review` rule and its payout confirmed, and podio merges exactly the reviewed head. — evidence: test:crates/podio-cli/tests/task_market.rs, test:crates/podio-cli/tests/serve.rs
- A reviewer below the floor, a payout that doesn't match the review and a head that moved after the review are each refused with no payout. — evidence: test:crates/podio-cli/tests/task_market.rs
- A scope with only the `local` executor behaves exactly as before. — waived: scope-changed-by-decision -- per urzuahq decision 4246, MILE-2 closed without its conformance run, which was to be this bullet's evidence

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Target moved by RFC-5. | **editorial** |
> | 2026-12-10 | Target moved to 2026-12-14: the first Task Market experiment runs 2026-12-11; the review and payout floor follow. | **editorial** |
> | 2026-12-10 | Work merged: adapter protocol with dispatch, status and collect, strategy routing, spend cap and the Task Market provider (#52; `crates/podio-cli/tests/task_market.rs`: `dispatch_status_collect_end_to_end`, `refusals_happen_before_the_market_is_called`), and a live end-to-end run on base-sepolia: task T-TM-E2E-1 was posted with a 0.01 USDC reward, the worker's entry (podio#61) was accepted with the market's own command, payout tx 0xbca5e4f1…6d6e, and podio collected and recorded it. No Done-means bullet is met: `confirm` and `cancel` still refuse, and settle has no `review` rule. | **editorial** |
> | 2026-12-10 | Live review-gated run on base-sepolia: task MILE7-LIVE-1 (TSK-G2VYV2RX, 0.008 USDC, escrow tx 0x066f915b…41f1) got a separate evaluator wallet before any entry (`task assign-evaluator`, tx 0x512341ec…9b4b; Task Market refuses the requester's own wallet, `EvaluatorCannotBeRequester`). The worker's entry (podio#82, head 79db06c7) was approved by the evaluator with the award (`task evaluate`, tx 0x563c61ab…e175), and `task finalize-verdict` paid it once the one-hour appeal window closed (payout tx 0xf6280409…e296, 0.008 to the worker, no platform fee). Balances in USDC: requester 4.720 to 4.716, worker 0.010 to 0.018, evaluator 0 to 0.002 (it was funded 0.003 through a private bounty from the requester and paid the verdict's 0.001 fee). `podio task collect` recorded the review, the payout and the pinned head, and reported `reviewer_below_floor`: the fresh evaluator has 1 completed job against the class's floor of 5. The market had already paid on the verdict, so podio's floor can't hold back a payout an evaluator drives. `dispatch` can now name the evaluator itself (`strategies.<name>.evaluator`, #86). | **editorial** |
> | 2026-12-11 | Work merged: a strategy with `strategies.<name>.project` posts each task as a Task Market workflow run on that project, its work step's payout gated by a review step that an eligible reviewer takes under the class's floor (`requireTrackRecord`), accepted by the owner and paid only on the owner's confirm. `dispatch` refuses before any write when that floor is under podio's class floor (`reviewer_below_floor`); `confirm` accepts the review only for a reviewer at the floor on its record re-read, then confirms the payout proposal only when it is exactly the reviewed submission's whole reward and GitHub still shows the reviewed head, and files the Merge card pinned to that head, one per task attempt. The payment token follows the configured network (OUSD on `tempo-testnet`). Tests in `crates/podio-cli/tests/task_market.rs`: `a_project_runs_the_task_as_a_review_gated_workflow`, `a_workflow_never_goes_out_under_the_class_floor`, `a_reviewer_below_the_floor_is_never_accepted`, `a_moved_head_blocks_the_merge_card_and_the_payout`, `a_payout_proposal_that_is_not_the_review_is_refused`. No Done-means bullet is met until a live run. | **editorial** |
> | 2026-12-15 | Priority P1 and Target 2026-12-23, from the roadmap review the maintainer approved (urzuahq decision 3885, 2026-12-15). | **substantive** |
> | 2026-12-16 | Audit, tests only. Bullet 1: `crates/podio-cli/tests/task_market.rs` `a_project_runs_the_task_as_a_review_gated_workflow` asserts the review settles, the payout is confirmed once and one Merge card is filed pinned to the reviewed head; `a_review_above_the_floor_verifies` and `accept_pays_a_review_loop_in_one_call` cover the floor and the one-call accept; `crates/podio-cli/tests/serve.rs` `approve_merge_approves_at_the_head_and_leaves_the_merge_to_the_watch` merges from such a card at exactly its head. Bullet 2: `a_reviewer_below_the_floor_is_never_accepted`, `a_payout_proposal_that_is_not_the_review_is_refused`, `accept_refuses_an_unexpected_payout_before_settling` and `a_moved_head_blocks_the_merge_card_and_the_payout`. Bullet 3: no dedicated test; the pending MILE-2 conformance run is its evidence. The outsourcing sweep's findings are not published, so they are not cited. Whether tests meet the bullets without a live run, which the 2026-12-11 entry asked for, is left to a decider. | **evidence** |
> | 2026-12-16 | Done, per urzuahq decision 4052: the first two bullets count as met on the tests in the 2026-12-16 audit entry, with no live run; the outsourcing sweep's findings stay uncited. The third bullet is deferred to MILE-2, whose conformance run is its evidence, until 2026-12-20. | **substantive** |
> | 2026-12-16 | The third bullet's waiver moves from deferred-to MILE-2 to scope changed by urzuahq decision 4246, which closed MILE-2 without the conformance run. | **substantive** |
> | 2026-12-16 | MILE-5 leaves Depends-on: urzuahq decision 4246 made it WontDo. | **substantive** |
