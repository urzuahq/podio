---
Stable-Id: 01M9G65WBSQE9EVQP9PZJPFFW6
Status: Draft
Date: 2026-12-10
Author: beauwilliams
Deciders: beauwilliams
---
# 6 — Task strategies: subagent and outsourced

## Summary

A **strategy** is how a task gets done and how its work is trusted. Every task runs under exactly one. podio ships two, both first-class:

| Strategy | Who does the work | How podio trusts it |
|---|---|---|
| `subagent` | an agent you control, on your own machines | its receipts, checked at the PR head and audited at the scope's audit level (ADR-3) |
| `outsourced` | a third party you don't control | a review by someone above the scope's trust floor, the payout that matches it and the pinned head (RFC-4 §4); podio never re-runs the work |

The `outsourced` strategy ships with Task Market (taskmarket.dev) as its provider, because it is the market podio is built alongside and the only one today. Strategies are a framework, not a fixed list: a scope can configure the two that ship, and anyone can add a strategy of their own as a program plus config.

Which strategy a task uses is configuration: a scope's rules pick one per task, and a domain may override it for a single task.

## Motivation

RFC-4 put the boundary in the right place (a domain dispatches a task; something else does it; podio decides whether it counts), but left three things loose:

- **It shipped no market.** "podio ships no market adapter and names no market" made the outsourced path an example. The person wants it first-class: podio and Task Market are built together, and the first experiments run on it.
- **"Executor" and "strategy" collided.** ADR-3 calls its audit choices strategies (trust, sample, adaptive, by-class, full), and RFC-4 called the thing that runs a task an executor. The person's word for how a task is done is strategy; the audit choices become audit levels.
- **The domain's answer varied by path.** RFC-4's settle verdict and ADR-3's outcomes used different words, and RFC-5 fixed four. A strategy needs to add detail without changing what the domain reads.

## Proposal

### 1. A strategy

A strategy is a name, a kind and its config:

```yaml
strategies:
  subagent:
    kind: subagent
  taskmarket:
    kind: outsourced
    provider: taskmarket
    trust:
      floor: {min_completed_jobs: 5, min_rating: 3}
    spend: {budget: "…", runner_cap: "…"}
```

- **`subagent`** is built in. It runs the task on the scope's own machines in whatever harness the scope launches threads with, and settles by receipts (ADR-3) at the scope's audit level.
- **`outsourced`** posts the task to a provider through the adapter protocol (RFC-4 §3: `dispatch`, `status`, `collect`, `confirm`, `cancel`, JSON in and out) and settles by review (RFC-4 §4). podio ships the Task Market provider; another provider is another adapter program named in config (`provider: command`, `command: [...]`).
- **A new strategy** is a program that speaks the same protocol, plus a `kind` that names its trust rule (`receipts` or `review`, or one a later record adds). Adding one changes config, not the engine.

### 2. Choosing a strategy per task

A task names its strategy, or the scope's rules choose one:

```yaml
strategy:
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
- A private task never goes to an `outsourced` strategy, whatever the rules say (RFC-4 §6).
- RFC-4's fallback (re-post once, then run it yourself) is the `fallback` key.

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
| outsourced | nobody claimed the task or its review | `blocked` | `unclaimed` |

Reason codes are part of the strategy's declaration, so podio rejects a code a strategy didn't declare, and `podio strategy show <name>` lists them.

### 4. Trust floor, version 1

The floor for an `outsourced` strategy reads two fields in its first version: **completed jobs** and **rating**, on the provider's own scale. A scope sets them per strategy, and optionally per risk class:

```yaml
trust:
  floor: {min_completed_jobs: 5, min_rating: 3}
  classes:
    guarded: {reviewer: panel, quorum: 2, floor: {min_completed_jobs: 25, min_rating: 4}}
```

urzuahq's first setting is five completed jobs and a rating of at least three stars. Everything else in RFC-4 §4 (reviewer kinds, payout modes, the backstop re-read) is unchanged.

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
