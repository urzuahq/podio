---
Stable-Id: 01M9DV7E487R56N5DK0172H1MZ
Status: Draft
Date: 2026-12-09
Author: beauwilliams
---
# 2 — Batch stewards, PR coverage and measured spend

## Summary

A steward is an ordinary domain agent with a narrow job: keep its PRs rebased, green and queued. By default each domain runs one **batch steward** that is handed many PRs and retires after about 15 PRs or about 200k tokens of context. A **per-PR steward** is used only for guarded or stacked PRs. The engine records which agent covers each open PR, and any PR nobody covers shows on central's pull and on the status page. Steward spend, like all spend, is measured from transcript usage and a price table in config; estimates remain only for runs with no transcript.

## Motivation

The evidence is the study in [docs/research/steward-cost-2026-12-09](../research/steward-cost-2026-12-09/README.md): one scope's Claude Code transcripts from 2026-11-27 to 2026-12-09, Sonnet 5.5, list prices.

- **A batch steward was cheaper and faster.** One batch steward handled 13 PRs and merged all 13 at $0.34 per merged PR, median 0.2h from open to merge. Per-PR stewards in the comparable week cost $0.53 per PR with a median of 0.4h; across all 59 PRs, $1.41 per merged PR.
- **Every fresh steward pays a floor.** Its first turn carries about 65k tokens, about $0.20, before it does anything.
- **Idle per-PR stewards rewrote their cache.** Under a merge queue each wake re-wrote the prompt cache: 187k cache-write tokens per PR, against 17k for the batch steward.
- **A shared steward's context grows** about 14k tokens per PR (63k to 252k over 13 PRs), so it has to retire on a bound, and a single global steward would bloat within a day.
- **The largest cost was coverage, not tokens.** Stewards were hidden from central by design. PRs with merge conflicts had no steward and nobody saw it; central then launched duplicates. (Observed in operation; not in the data files.)
- **The hand-kept spend ledger was about 10x high**: $5 to $10 recorded per steward against a measured median of $0.94.

The study has one real batch run, a PR mix that differs between periods, and a merge queue introduced mid-period, so every threshold below is a configurable default that the rollout measures again.

## Proposal

### Configuration

Scope config, with a per-repo override in `.podio/config.yml`:

```yaml
stewards:
  pool: domain                  # domain | repo: one batch steward per pool
  max_per_pool: 1               # a second steward opens only when the first is retiring
  retire_after_prs: 15          # PRs ever assigned
  retire_context_tokens: 200000
  per_pr_for: [guarded, stacked]
coverage:
  include: agents               # agents | all: whose open PRs count
  grace: 15m                    # before an unowned PR is flagged
  stale_after: 60m              # a steward silent this long while holding PRs that need action is dead
pricing:                        # USD per million tokens, from a date; cost is computed at read time
  - {model: <id>, from: <date>, input: _, output: _, cache_read: _, cache_write_5m: _, cache_write_1h: _}
```

`guarded` is any class garita gives approvals or the scope lists under `guard`; a PR whose class is unknown may join a batch (who merges it is a separate rule). Nothing here assumes a merge queue, auto-merge or a particular reviewer.

### Stewards and assignment

Stewards are threads named `steward/<domain>-<n>`, listed under their domain (not as domains of their own) on the roster and the page.

- `podio steward assign <pr-url>... --domain D --json` routes each PR and returns `{pr, steward, action: launch|send|none, kind: batch|per_pr, reason}`. A PR in `per_pr_for` gets a fresh per-PR steward (one per stack for stacked PRs). Otherwise it goes to the pool's active batch steward, and a new one is launched only if none is active. The direct forms stay: `podio launch steward --pr <url>...` starts a batch steward, `--solo` a per-PR one, `podio steward add <steward> <pr>` hands a running steward another PR, and `podio steward list|show` read them.
- `podio steward release <pr-url> --reason merged|closed|stuck|handoff`. The engine also releases a PR when its pull sees it merged or closed.
- State v1 (MILE-2) gains `steward(thread, domain, pool, kind, status: active|retiring|retired|dead, prs_assigned, context_tokens, last_turn_at, retired_reason)` and `steward_assignment(pr, steward, assigned_at, released_at, release_reason)` with a unique index on `pr` where `released_at` is null, so a PR can't have two live stewards. Central and the page assign through the same command, which returns the existing holder instead of launching a duplicate.
- A steward watches only PRs that need action. Once a PR is queued or set to merge on green, it unwatches it, so queue churn stops waking it; a PR that leaves the queue without merging needs action again.

### Retirement and hand-off

A steward goes `retiring` at the first of `retire_after_prs` or `retire_context_tokens` (the context of its last turn, from usage, or from its own `podio steward heartbeat --context <n>` each wake so ingestion lag doesn't delay it), or when its batch is all merged or closed. A domain can also retire one by setting its thread `state=done`. A retiring steward takes no new PRs, finishes its turn, writes one hand-off entry per open PR (`{pr, head, state: red|conflict|review|green|queued, open_findings, next}`), records its lessons and settles. The engine moves its open assignments to a successor in one step. Hand-off is immediate: a large thread woken on a cold cache costs more than a fresh steward.

### Coverage

The engine lists open PRs per repo with RFC-1's batched read, filtered by `coverage.include`. A PR is **covered** when one of these holds, recorded as `cover: {kind, ref, since}`:

- `steward`: a live assignment to a steward that isn't dead;
- `card`: an open Merge or Approve card pinned at its current head;
- `merging`: queued, or set to merge on green, with no required check failing;
- `domain`: the domain claimed it for a trivial fix, `podio pr claim <url> --ttl 30m`.

Anything else is **uncovered** once `coverage.grace` has passed. `podio coverage [--domain D] --json` returns each open PR with `{pr, domain, head, conflicts, checks, cover|null, uncovered_since}` and exits 1 when any is uncovered. `podio waiting`, `podio pull` and the page show uncovered PRs per domain, above the Merge cards. The page's action sends the owning domain a request; it never launches a steward itself.

### Measured spend

- **Source.** Each harness has an adapter that reads a thread's transcript into `usage(thread, msg_id, ts, model, input, output, cache_read, cache_write_5m, cache_write_1h, pr, attribution)`: one row per distinct assistant message, synthetic messages skipped. `podio spend add <domain> --session <id|path>` ingests one session and `podio spend measure` prices sessions without recording them; the session-end hook (MILE-5) does it for launched threads. Ingesting is idempotent on `msg_id`.
- **Attribution.** Domain and steward come from the thread. A turn's PR is the one whose event woke it (`event`), else the one PR its tool calls touched (`tool`), else an even split over the steward's open PRs (`split`).
- **Pricing.** Rows store tokens; cost is computed from `pricing` at read time, so a price correction applies to history. Each report names the price table's version (its latest `from` date).
- **Reports.** `podio spend --by domain|steward|pr|model --since <t> --json`, with `per_merged_pr` and `median_open_to_merge` for stewards. Budget alerts read measured spend. Estimates (`podio spend add <domain> <dollars>`) are kept only for runs with no transcript, marked `estimate`, and never summed with measured spend.

### Failure modes

| Failure | Detection | Response |
|---|---|---|
| Steward dies | Thread gone, or no turn within `coverage.stale_after` while it holds PRs needing action | Marked `dead`; its PRs are uncovered at once and the domain is asked to reassign; the last hand-off, or one rebuilt from PR state, goes to the successor |
| Stuck PR | Two failed tries at the same failure | The steward releases it with `stuck`; it shows uncovered with that reason until the domain reassigns or claims it |
| Duplicate steward | The live-assignment index | `assign` returns `action: none` and the holder; a steward woken for a PR it no longer holds unwatches it |
| Batch too large | `retire_context_tokens` | The steward retires early and the successor takes the rest |

### Rollout

- **MILE-2:** the `steward`, `steward_assignment` and `usage` tables in state v1; `podio steward`, `podio coverage`, `podio pr claim` and `podio spend` as above; the `stewards`, `coverage` and `pricing` config. The tables are additive, so the running engine ignores them.
- **MILE-3:** a steward's retirement is a settlement carrying its hand-offs; `stuck` maps to `blocked`.
- **MILE-4:** the uncovered list and the spend view on the page.
- **MILE-5:** batch and per-PR steward templates as data, `podio launch steward --batch`, transcript adapters and the session-end ingest, and a guard profile that limits a steward to its assigned PRs.
- **MILE-6:** the shadow week compares measured spend with the running ledger.

### Where ideas came from

Two independent proposals were written from the same brief and scored blind. From the first: the assignment table with its unique live index, the single config block, the per-PR hand-off state, 5-minute and 1-hour cache writes priced separately, the attribution column, and the heartbeat for ingestion lag. From the second: the typed coverage (`steward`, `card`, `merging`, `domain`), unwatching queued PRs, `podio coverage` exiting 1, the page asking the domain rather than launching, immediate hand-off, and estimates never summed with measured spend. Left out: an idle-retire timer, a separate hand-off table, parking PRs, and more than one active steward per pool by default. The live kit's behaviour (one batch steward per domain, `steward/<domain>-<n>`, `podio steward add`, retirement at about 15 PRs or 200k, the coverage rule, `spend add --session`) is the baseline this matches.

## Alternatives

- **A per-PR steward always:** pays the floor and the cache rewrites on every PR. Kept for guarded and stacked PRs, where isolation is worth it.
- **One global steward:** passes 200k within a day and mixes domains' context and budgets.
- **The domain stewards its own PRs:** spends its planning context on rebases. Kept for trivial fixes through `pr claim`.
- **Queue and auto-update only, no steward:** assumes one setup and fixes neither failing checks nor review findings.
- **Hidden stewards with a separate coverage check:** two sources of truth, which is what produced the duplicates.

## Open questions

- Should `retire_after_prs` count PRs assigned or PRs merged? Long-stuck PRs skew the first.
- Is the even split fair for turns with no PR, or should it weight by events?
- Should `pool: repo` be the default for domains that span several repos?
- Do 15 PRs and 200k hold on a second batch run with a comparable PR mix?
- Should the engine debounce wakes per steward, or leave that to the harness?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
