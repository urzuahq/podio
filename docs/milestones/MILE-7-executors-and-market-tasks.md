---
Stable-Id: 01M9E9QMS8ZZ0EV91P3HSMWKCH
Status: InProgress
Phase: 8
Track: rust-port
Depends-on: MILE-3, MILE-5
Implements: RFC-4
Target: 2026-12-14
---
# 7 — Executors and market tasks

## What

RFC-4's executor boundary beyond the local one: the adapter protocol (dispatch, status, collect, confirm, cancel), dispatch rules and trust floors per risk class in scope config, review-gated dispatch, the `review` trust rule in `podio settle`, payout confirmation and spending caps, and a reference adapter tested against a mock market.

## Why

A task agent is an outsourced subagent (RFC-4): domains hand tasks to whichever executor a scope configures, and work from outside agents counts only when a reviewer above the scope's trust floor accepted it.

## Done means

- A task posted through the mock market with a floor on its review step is reviewed, settled with the `review` rule and its payout confirmed, and podio merges exactly the reviewed head.
- A reviewer below the floor, a payout that doesn't match the review and a head that moved after the review are each refused with no payout.
- A scope with only the `local` executor behaves exactly as before.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Target moved by RFC-5. | **editorial** |
> | 2026-12-10 | Target moved to 2026-12-14: the first Task Market experiment runs 2026-12-11; the review and payout floor follow. | **editorial** |
> | 2026-12-10 | Work merged: adapter protocol with dispatch, status and collect, strategy routing, spend cap and the Task Market provider (#52; `crates/podio-cli/tests/task_market.rs`: `dispatch_status_collect_end_to_end`, `refusals_happen_before_the_market_is_called`), and a live end-to-end run on base-sepolia: task T-TM-E2E-1 was posted with a 0.01 USDC reward, the worker's entry (podio#61) was accepted with the market's own command, payout tx 0xbca5e4f1…6d6e, and podio collected and recorded it. No Done-means bullet is met: `confirm` and `cancel` still refuse, and settle has no `review` rule. | **editorial** |
