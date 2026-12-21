---
Stable-Id: 01MACVYSTHCEQJJP6K1N9K8A2Q
Status: Planned
Phase: 17
Track: rust-port
Depends-on: MILE-7
Priority: P2
---
# 16 — Market task hardening

## What

The market-task follow-ups found in live Task Market runs after MILE-7 closed: expiries, transient reads, races, rate limits, rejected verdicts and deferred creates. MILE-7's adapter (RFC-4) is the code they change.

## Why

Each one left a live run stuck, paid without an accept, or unable to cite what happened. They were GitHub issues #170, #167, #164, #146, #145 and #142; urzuahq decision 4455 moved them into records.

## Done means

- A ranked run's entries bounty gets an expiry that covers its rank window, and `podio task confirm-payout` on an expired entries bounty with a paid gate names the extend-expiry action instead of a bare `not_ready` (was #170).
- The payout read-back in `confirm` and `confirm-payout` retries a transient fetch or 5xx a bounded number of times before it reports `market_unreachable` (was #167).
- Every payout write after the claim is conditional on the row's attempt, handle and content id, and re-dispatch refuses while a payout is `sending` (was #164).
- A market 429 is reported as a structured retryable error with the window and the earliest retry time, the mock enforces the 200-uploads-a-day limit, and spec/task.md states the throughput ceiling (was #146; a 429 is already treated as unreachable).
- `podio task collect --proof` on a resolved REJECT with a null evaluator shows the verdict, the reviewer from the strategy, the submission, its PR and head, and resolved finality (was #145).
- `podio task dispatch` keeps the intent id on a 409 `intent_completion_deferred`, waits a bounded time for the record and records the task, or records it pending for `collect` to adopt; it never reports that nothing was created (was #142).

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-21 | Initial record: the open GitHub issues it lists move here, per urzuahq decision 4455 (podio keeps its follow-ups in records, not issues). | **structural** |
