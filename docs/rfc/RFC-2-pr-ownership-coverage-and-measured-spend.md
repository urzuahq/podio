---
Stable-Id: 01M9DV7E487R56N5DK0172H1MZ
Status: Draft
Date: 2026-12-09
Author: beauwilliams
---
# 2 — PR ownership, coverage and measured spend

## Summary

The orchestrator is general: it runs domains toward outcomes, and code is only one kind of outcome. podio has three kinds of agent: one orchestrator (central), domain agents and task agents. There is no separate steward kind. PR work belongs to a single domain per scope, the **PR steward**, whose outcome is "every open PR in the scope reaches a Merge card, a merge or a close". Other domains open PRs and hand them to it. Every open PR without a Merge card shows under the PR steward, or as unowned when none is running. Spend is measured from transcript usage and a price table in config; estimates remain only for runs with no transcript.

## Motivation

The evidence is the study in [docs/research/steward-cost-2026-12-09](../research/steward-cost-2026-12-09/README.md): one scope's Claude Code transcripts from 2026-11-27 to 2026-12-09, Sonnet 5.5, list prices. It compared a separate PR agent per PR with one shared PR agent.

- **A separate agent per PR was the expensive option.** One shared agent handled 13 PRs at $0.34 per merged PR, median 0.2h from open to merge; per-PR agents cost $0.53 per PR with a median of 0.4h in the comparable week, and $1.41 per merged PR across all 59 PRs.
- **Every fresh agent pays a floor.** Its first turn carries about 65k tokens, about $0.20, before it does anything. Idle per-PR agents under a merge queue also rewrote their prompt cache on each wake: 187k cache-write tokens per PR, against 17k for the shared agent.
- **A long-lived PR agent grows.** The shared agent's context grew about 14k tokens per PR (63k to 252k over 13 PRs).
- **The largest cost was ownership nobody could see.** PR agents were a separate kind, kept off central's view. PRs with merge conflicts had no agent and nobody saw it; central then launched duplicates. (Observed in operation; not in the data files.)
- **The hand-kept spend ledger was about 10x high**: $5 to $10 recorded per PR agent against a measured median of $0.94.

A separate PR agent kind added a tier, a prompt, a guard profile, a launch path and a command family, and its main measured benefit, sharing one context across many PRs, is what a domain already does. The domain already holds the PRs' context and is already on the roster; giving PR work to one PR steward domain removes the floor per PR and the visibility gap together. The context growth is bounded by work that grows context going to fresh task agents (a failing check, a conflict, a review finding is a task with a brief), while the domain keeps only the PR's state.

The study has one real shared run, a PR mix that differs between periods, and a merge queue introduced mid-period; the thresholds below are configurable defaults.

## Proposal

### Agents

- **Central** plans across domains and talks to the person. Nothing in it is specific to code.
- **A domain agent** owns an outcome. What the outcome is, and the prompt template it runs with, is configuration: a product area, research, or PR stewardship.
- **A task agent** does one task in its own worktree and ends with a settlement (ADR-3).

### The PR steward domain

The **PR steward** is an ordinary domain launched from a template the scope configures (`podio launch domain pr-steward --template pr-steward`), on the roster like any other. A scope runs one, and it covers every repo the scope's orchestrator works in: when one orchestrator runs a whole organisation's repos, that organisation has one PR steward. Its job:

- take each PR it owns to a Merge card (`podio ready`), a merge when its class needs no person, or a close;
- brief task agents for failing checks, conflicts and review findings, and do trivial fixes itself (a re-run, a rebase with no conflicts);
- keep the lessons about the scope's CI, flaky tests and reviewers.

A domain that opens a PR hands it over with `podio pr add <url> --domain pr-steward` and goes back to its own outcome; the PR steward tells it when the PR merges or needs a decision only that domain can make. Because it is one long-lived agent rather than one per PR, it pays the start-up floor once and keeps one context across many PRs, which is what the study measured as cheapest; because it is a domain, it is visible on the roster and the page. Its context is bounded the same way as any domain's: fix work goes to fresh task agents, and it hands off to a successor when its context grows past the scope's limit.

A scope that runs no PR steward leaves each domain owning the PRs it opens. The engine has no steward-specific code path: the PR steward uses the same commands, records and page as any other domain, and its name and template are configuration.

### Ownership and coverage

- Each tracked PR has one owning domain (`pr.domain`). The owner is set by `podio pr add`; `podio pr add --domain <other>` moves it.
- **Uncovered** means an open PR with no open Merge or Approve card pinned at its current head. `podio pr list --uncovered --json` returns `{pr, domain, head, checks, conflicts, since}` per PR; `podio waiting`, `podio pull` and the page list them per owning domain, above the Merge cards.
- **Unowned** means the owning domain is off the roster, legacy or done. Unowned PRs show on their own and are central's to reassign.
- A PR the domain merges itself (its class needs no person) leaves the list when it merges; until then it is the domain's to move, like any other.

### Measured spend

- **Source.** A per-harness adapter reads a thread's transcript into `usage(thread, msg_id, ts, model, input, output, cache_read, cache_write_5m, cache_write_1h)`: one row per distinct assistant message, synthetic messages skipped, idempotent on `msg_id`. `podio spend add <domain> --session <id|path>` records a session; `podio spend measure --session <id|path>` prices one without recording it. In the Rust engine the session-end hook (MILE-5) records launched threads itself.
- **Attribution.** A thread's spend goes to its domain; a task agent's also goes to its task and, through the task's settlement, to its PR. That gives cost per merged PR without a PR agent.
- **Pricing.** Config, per model and token class, with a `from` date. Rows store tokens; cost is computed at read time, so a correction applies to history, and every report names the price table's version.

  ```yaml
  pricing:
    - {model: <id>, from: <date>, input: _, output: _, cache_read: _, cache_write_5m: _, cache_write_1h: _}
  ```

- **Reports.** `podio spend --by domain|task|pr|model --since <t> --json`, with `per_merged_pr`. Budget alerts read measured spend. Estimates (`podio spend add <domain> <dollars>`) are kept only for runs with no transcript, marked `estimate`, and never summed with measured spend.

### Lessons

What a domain and its task agents learn about a repo's CI, flaky tests and reviewers are the domain's lessons (`podio learn <domain>`); the domain puts the relevant ones in each fix brief.

### Rollout

- **MILE-2:** `pr.domain` ownership, `podio pr list --uncovered`, the unowned rule, the `usage` table, `spend add --session`, `spend measure`, `spend --by` and the `pricing` config in state v1.
- **MILE-3:** per-PR cost through settlements.
- **MILE-4:** the uncovered and unowned lists and the spend view on the page.
- **MILE-5:** transcript adapters and the session-end ingest; prompts for the three kinds, and the `pr-steward` domain template as data.
- **MILE-6:** the shadow week compares measured spend with the running ledger.

## Alternatives

- **A per-PR agent always:** pays the floor and the cache rewrites on every PR, and hid ownership.
- **A steward agent kind, per PR or per domain:** a fourth kind with its own tier, prompt, profile, launch path and lifecycle, for what a domain with the right outcome already does.
- **One PR agent per domain:** pays the floor once per domain and splits the scope's CI and review lessons across them.
- **Queue and auto-update only:** assumes one merge setup and fixes neither failing checks nor review findings.

## Open questions

- At what PR volume should a scope split PR work, for example one PR steward per repo?
- Should the PR steward also ship ordinary releases under the release route, or only merge?
- Should a PR that is queued, or set to merge when checks pass, count as covered without a Merge card when its class needs no person?
- When should a domain hand off for context size, and is that a general rule for every long-lived agent rather than something PR-specific?
- Do the study's numbers hold on a second measured period with a comparable PR mix?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
