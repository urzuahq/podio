---
Stable-Id: 01MB3MY30S772VS172845ZBGFX
Status: InProgress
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
- The price is reserved in the store write that finds room for it, before anything is posted, so of several dispatches at the same moment, from any thread, no more go out than fit. Only the machine with the scope's store can dispatch.
- A reservation is freed when the task is cancelled or expired, or when its only try surely posted nothing. The store holds a domain to that. When podio can't tell, it stays, and the same dispatch run again sends the exact first request to settle it. Nothing ends one on the word that nothing was posted. A task the market took without an answer is found among the wallet's own, or central records its id once podio has checked it.
- A new attempt is refused while the market may still pay the old one, a failed task can be cancelled, and what earlier attempts cost still counts.
- Where rewards are real money, or podio can't tell (an adapter names no network), a strategy without a budget is refused.
- An older podio refuses to dispatch a task whose price is reserved. It can't settle the reservation or count its price, so nobody goes back to one while `podio task records` lists any under `reserved`.
- Confirm keeps its own check of what was paid.

Before the first dispatch with real money:

- A write is repeated only within 7 days of its first try, or a shorter time if the market names one, and only looked for after that.
- This version is installed on every machine that runs podio.
- On the test network, with the installed podio, a plain task and a project run whose answers were lost each settle to the one task or run the market made. Done on 2026-12-30 with 75dfa99 on tempo-testnet: a plain task, and a run whose `workflow create` and one whose `workflow run` answer was lost.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-30 | Initial record. | **structural** |
