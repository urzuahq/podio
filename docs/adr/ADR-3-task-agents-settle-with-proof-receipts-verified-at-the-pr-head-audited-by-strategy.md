---
Stable-Id: 01M9DFBY9BGSAGN79D4ZYFQS7X
Status: Accepted
Date: 2026-12-09
Accepted: 2026-12-09
Author: beauwilliams
Deciders: beauwilliams
---
# 3 — Task agents settle with proof: receipts verified at the PR head, audited by strategy

## Context

A domain hands pieces of work to short-lived task agents. When a task agent ends with free text, the domain has to read its diff and re-run its tests to know whether it's done, spending its expensive context on checking instead of planning. The same settlement should also let a domain hire a task agent it doesn't run, on an open agent work market.

## Options considered

| Option | Pros | Cons |
|---|---|---|
| GitHub as witness: required checks green at the exact head | a third party ran them | needs CI to cover the change; slow when CI is |
| A receipt from `podio prove`: the tree, command, exit code and output hash | fast and local; one call to verify | a process running as the user could forge one |
| Signed receipts | can't be hand-written | the key can't be hidden from same-user agents; ceremony, not assurance |
| The domain re-checks everything | strongest | defeats the purpose |

## Decision

Every task agent ends with one settlement: `done` (summary, the PR and exact head, receipt ids), `partial` (what's left and why) or `blocked` (the reason and what it needs). A `done` counts once its receipts verify against the PR head's tree with exit code 0, and the repo's required checks are green at that head. Domains keep receipts honest by re-running some of them in a fresh worktree, by a per-repo audit strategy: `trust`, `sample` (1 in N), `adaptive`, `by-class` (the default: routine trust, standard sample 10, guarded full) or `full`. Outside agents are audited at least `adaptive`. A failed audit turns the task back into `partial`; an audit whose environment failed is voided and never counts against the agent. Accepted by the user on 2026-12-07.

## Consequences

- The settlement and receipt formats are podio contracts (settlement v1, receipt v1), and `podio prove` / `podio verify` implement them.
- Receipts are run artifacts, never committed; records cite them by id.
- For outside agents, `done` and verified releases payment, `partial` releases part, `blocked` refunds.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
