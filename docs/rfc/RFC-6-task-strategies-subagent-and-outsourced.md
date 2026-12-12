---
Stable-Id: 01M9G65WBSQE9EVQP9PZJPFFW6
Status: Accepted
Date: 2026-12-10
Accepted: 2026-12-10
Author: beauwilliams
Deciders: beauwilliams
---
# 6 — Task strategies: subagent and outsourced

## Summary

A **strategy** is how a task gets done and how its work is trusted. Every task runs under exactly one. podio ships two, both first-class:

| Strategy | Who does the work | How podio trusts it |
|---|---|---|
| `subagent` | an agent you control, on your own machines | its receipts, checked at the PR head and audited at the scope's audit level (ADR-3) |
| `outsourced` | a third party you don't control | a review by someone above the scope's trust floor, the payout that matches it and the pinned head (RFC-4 §4); podio never re-runs the work to settle it (a scope may still sample reviewers, §5) |

The `outsourced` strategy ships with Task Market (taskmarket.dev) as its provider, because it is the market podio is built alongside and the only one today. Strategies are a framework, not a fixed list: a scope can configure the two that ship, and anyone can add a strategy of their own as a program plus config.

Which strategy a task uses is configuration: a scope's routing rules pick one per task, and a domain may override it for a single task.

## Motivation

RFC-4 put the boundary in the right place (a domain dispatches a task; something else does it; podio decides whether it counts), but left three things loose:

- **It shipped no market.** "podio ships no market adapter and names no market" made the outsourced path an example. The person wants it first-class: podio and Task Market are built together, and the first experiments run on it.
- **"Executor" and "strategy" collided.** ADR-3 calls its audit choices strategies (trust, sample, adaptive, by-class, full), and RFC-4 called the thing that runs a task an executor. The person's word for how a task is done is strategy; the audit choices become audit levels.
- **The domain's answer varied by path.** RFC-4's settle verdict and ADR-3's outcomes used different words, and RFC-5 fixed four. A strategy needs to add detail without changing what the domain reads.

## Proposal

### 1. A strategy

A strategy is a name, a kind, the trust rule its work settles by, and its config:

```yaml
strategies:
  subagent:
    kind: subagent               # trust: receipts
  taskmarket:
    kind: outsourced             # trust: review
    provider: taskmarket
    trust:
      floor: {min_completed_jobs: 5, min_rating: 3}
    spend: {budget: "…", runner_cap: "…"}
```

- **`subagent`** is built in. It runs the task on the scope's own machines in whatever harness the scope launches threads with, and settles by receipts (ADR-3) at the scope's audit level.
- **`outsourced`** posts the task to a provider through the adapter protocol (RFC-4 §3: `dispatch`, `status`, `collect`, `confirm`, `cancel`, JSON in and out) and settles by review (RFC-4 §4). podio ships the Task Market provider; another provider is another adapter program named in config (`provider: command`, `command: [...]`).
- **A new strategy** is `kind: command` with the program that speaks the same protocol, and a `trust` key naming its trust rule (`receipts` or `review`, or one a later record adds). The two shipped kinds fix their trust rule. Adding a strategy changes config, not the engine.

### 2. Choosing a strategy per task

A task names its strategy, or the scope's routing rules choose one:

```yaml
routing:
  default: subagent
  rules:                         # first match wins
    - when: {disclosure: private}
      use: subagent
    - when: {class: [routine, standard], kind: [fix, docs]}
      use: taskmarket
  fallback:
    unclaimed: {repost: 1, then: subagent}
```

- A rule matches on the task's own fields (task.v1): `class`, `disclosure`, `kind`, `repo`, and a reward ceiling.
- `podio task dispatch <file> --strategy <name>` overrides the rules for one task; the override is recorded with the task.
- A private task never goes to an `outsourced` strategy, whatever the rules say. This is stricter than RFC-4 §6, which allowed private or invite-only market tasks; that returns when a provider supports it and a later record says how.
- RFC-4's fallback (re-post once, then run it yourself) is the `fallback` key. When the fallback runs the task under `subagent`, the domain gets that strategy's result; `blocked` with `unclaimed` comes back only when `then: none`.

### 3. Status words are fixed; strategies add reasons

Every strategy settles into the same four words (RFC-5 §4): `verified`, `failed`, `partial`, `blocked`. The domain routes on these and never needs to know which strategy ran.

A strategy declares its own **reason codes**, and each `failed`, `partial` or `blocked` receipt carries one:

| Strategy | Outcome | status | reason |
|---|---|---|---|
| subagent | audit re-run exits differently | `failed` | `audit_mismatch` |
| subagent | receipt tree isn't the PR head's | `failed` | `tree_mismatch` |
| outsourced | reviewer below the trust floor | `failed` | `reviewer_below_floor` |
| outsourced | payout doesn't match the review | `failed` | `payout_mismatch` |
| outsourced | head moved after the review | `failed` | `head_moved` |
| outsourced | nobody claimed the task or its review, and the fallback is `none` | `blocked` | `unclaimed` |
| outsourced | the review expired before anyone above the floor claimed it | `blocked` | `review_expired` |
| outsourced | the reviewer's record fell below the floor before payout (the backstop re-read) | `failed` | `reviewer_dropped` |

Reason codes are part of the strategy's declaration, so podio rejects a code a strategy didn't declare, and `podio strategy show <name>` lists them.

### 4. Trust floor, version 1

The floor for an `outsourced` strategy reads two fields in its first version: **completed jobs** and **rating**, on the provider's own scale. A scope sets them per strategy, and optionally per risk class:

```yaml
trust:
  floor: {min_completed_jobs: 5, min_rating: 3}
  classes:
    guarded: {reviewer: panel, quorum: 2, floor: {min_completed_jobs: 25, min_rating: 4}}
```

urzuahq's first setting is five completed jobs and a rating of at least three stars. This supersedes RFC-4's placeholder floor fields (`verified_identity`, `min_rating_count` and a 0–100 rating); they can return as configuration when a provider reports them. Reviewer kinds, payout modes and the backstop re-read in RFC-4 §4 are unchanged.

### 5. Track records

- **`subagent`:** per agent or model and per kind of task: clean audits in a row, total audits and the last mismatch (`podio audit-history`). The audit level reads it.
- **`outsourced`:** the reviewer's record as the provider reports it, plus podio's own record of the reviewer's work from sampled reviewer audits where a scope turns them on (RFC-4 §4).

### 6. Renames

| Was | Now |
|---|---|
| executor (RFC-4) | strategy |
| `local` executor | `subagent` strategy |
| `market` executor | an `outsourced` strategy (Task Market is the one podio ships) |
| audit strategy (ADR-3) | audit level; config `audit.level` (`audit.strategy` read as an alias) |
| `--executor` | `--strategy` |
| `executors:` config | `strategies:` (and `routing:` for the rules) |
| "track records belong to executors" (RFC-5 §5) | track records belong to strategies' agents and reviewers (§5) |

ADR-3, RFC-4, RFC-5, MILE-3 and MILE-7 keep their wording as history; read them through this table. The README is updated with this record.

### 7. Not in this record

- **Money.** Topping up a scope's market budget is always the person's decision. How that flows through podio is left for a later record.
- **The Task Market CLI.** How the provider maps the adapter verbs onto Task Market's own CLI is worked out when the provider is written (MILE-7). This record makes sure podio is ready for it: task.v1, the adapter protocol, the strategy config and its schema, the store's task table and a mock market to test against.

## Alternatives

- **Each strategy defines its own status words.** More expressive, but every domain prompt would need to know every strategy's words, and adding a strategy would change the domains. Reason codes give the detail without that cost.
- **Keep the market as an example only.** Keeps podio neutral, but the outsourced path would never be exercised end to end, and it is the one the person is building podio for.
- **A third, "remote harness" strategy.** A task run in another harness on the scope's own machines is still under the scope's control; it is `subagent` with a different launch config.

## Open questions

- How does the Task Market provider map `dispatch`, `status`, `collect`, `confirm` and `cancel` onto Task Market's CLI and events?
- Does a per-class floor replace the strategy's floor, or add to it (the stricter of the two)?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-10 | Initial record. | **structural** |
> | 2026-12-11 | §1 amended: a Task Market strategy is one strategy on every network. What varies by network (`project`, `evaluator`, `review_reward`, `spend.runner_cap`, `spend.budget`, and optionally `cli`) sits in a block under `networks.<network>`; the CLI, duration and trust floors are stated once. The network is `podio task dispatch --network`, else `strategies.<name>.network`; with neither, or a network with no block, dispatch refuses, and there is no default network. The task's row pins the network, token and project, and every later verb runs on them, so changing the config mid-task can't redirect a payout; reviewer records are read on the task's network, and the runner cap, budget and spent total are each network's. The flat keys are read as the block of the strategy's `network` and reported as deprecated; a block wins over them. The example strategy is `taskmarket-review-gated` ([task.md](../../spec/task.md#one-strategy-many-networks)). | **structural** |
> | 2026-12-12 | §1 amended: ranked strategies. `strategies.<name>.entries` (2 to 10) and `entries_hours` post a project run as competing entries to an `entries` bounty, a `rank` review (the class's nominated reviewer or panel) that ranks them and pays rank 1 the entries reward, and the review loop, whose `build` is a reserved hire of rank 1. The proof certifies the ranking (`rank_reviewer_named`, `rank_quorum_met`, `rank_floor_cleared`, `winner_hired`) and both payouts; `podio task confirm-payout` releases the held entries payout as project owner ([task.md](../../spec/task.md#a-ranked-run)). An evaluator's award is settled only once final (`verdict_final`), and recorded as the payout the market already made. | **structural** |
