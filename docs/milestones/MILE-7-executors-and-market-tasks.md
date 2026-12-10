---
Stable-Id: 01M9E9QMS8ZZ0EV91P3HSMWKCH
Status: Planned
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
