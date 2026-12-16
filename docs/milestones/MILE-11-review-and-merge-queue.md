---
Stable-Id: 01M9ZS6FN2983ZEZMA6WW66HYW
Status: Planned
Phase: 12
Track: page
Depends-on: MILE-10
Blocked-on:
Target: 2027-02-05
Priority: P2
---
# 11 — Review and merge queue

## What

One queue of finished work across agents: each card gives the verdict, risk and evidence before the diff, with a PR badge and panel built on the existing Merge cards. A diff view comes later.

## Why

Review lives per agent today; one queue with the evidence first lets the person clear finished work in one pass.

## Done means

- Finished work from every domain appears in one review queue, each card with verdict, risk and evidence, shown by tests.
- PR badges and the PR panel show the state of the Merge cards' PRs, and merging from the queue keeps the Merge card's pinned-head rule, shown by tests.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P2, target 2027-02-05, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
> | 2026-12-16 | Implemented on ui-kit v1.11.0, per decision 4246 (build it now): every Merge and gate card is also a kit review card in one review queue, with verdict, risk and evidence (the latest `pr.review`, required checks, gates) before the diff, a PR badge and a PR panel holding the card itself, so merging keeps its buttons, routes, pinned head, step-up and server guards. Spec: [page.md](../../spec/page.md) (Review queue). Tests in `crates/podio-cli/tests/serve.rs` and `src/web/queue.rs`. Status unchanged. | **substantive** |
