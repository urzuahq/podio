---
Stable-Id: 01MB3MY30S772VS172845ZBGFX
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 44 — A task in flight counts against the budget

## What

`podio task dispatch` checks the strategy's `spend.budget` for every task it posts, and counts the tasks still in flight ([task.md](../../spec/task.md#one-strategy-many-networks)).

## Why

The budget was checked only for a review loop at dispatch, and for every other task when podio confirmed its payout. Two tasks of 1.5 under a budget of 2 were both posted. By the time the second was refused, its reward was locked up on the market, and a task whose review pays by itself doesn't pass through confirm at all.

## Done means

- A second task that doesn't fit beside the first is refused before anything is posted, with `over_budget`, in a dry run too.
- The price is reserved in the store write that finds room for it, before anything is posted, so of several dispatches at the same moment, from any thread or machine, no more go out than fit.
- A reservation is freed when the task is cancelled or expired, or when the dispatch surely posted nothing. When podio can't tell, it stays, and the same dispatch run again settles it.
- Where rewards are real money, a strategy without a budget is refused.
- Confirm keeps its own check of what was paid.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-30 | Initial record. | **structural** |
