---
Stable-Id: 01M9DFBWM0PC6NF4WJZK81N93K
Status: Accepted
Date: 2026-12-09
Accepted: 2026-12-09
Author: beauwilliams
Deciders: beauwilliams
---
# 1 — How the engine learns GitHub state

## Summary

How podio learns PR, check, merge and review state from GitHub without draining the person's token. Mechanisms are pluggable: auto-merge, a merge queue and a GitHub App are used when a repo or machine has them, never required. Merges complete by the strategy the repo supports (queue, auto-merge, or podio's own watch), reads come from an App token when one is configured, and reads happen on demand, with batching where polling remains.

## Motivation

The engine needs GitHub state to put decisions in front of a person. It needs to know:

- whether a PR's head moved;
- whether its required checks are green;
- whether it needs the person's approval;
- whether it merged, or left the merge queue;
- what a gated reviewer said.

Today it learns this by polling with the person's own `gh` token, which every agent on the machine shares. That token has 5,000 GraphQL points and 5,000 REST calls an hour.

On 2026-12-09 the token ran out of GraphQL points mid-morning, and a domain's `podio ready` failed on a rate-limit error. There were two causes:

- **A rebuild re-read everything.** The status page rebuilt on every state write, which it checked each second. Every rebuild re-read GitHub for each tracked PR, Merge card, gate, and Accept or Apply card, across three scopes. Each card costs about 4 to 6 calls per refresh.
- **Watches polled.** The approve-and-merge watch, and later the merge-queue watch, polled each waiting card every 30 seconds.

A related bug made it worse. A merge retry re-approved the same head 29 times, and each approval re-triggered CI through the repo's rerun-on-review workflow.

### Already done in the Python engine

- **Rebuilds after a state change read state only.** They make no GitHub calls.
- **GitHub refreshes run on a timer.** The interval stretches with the budget the token has left (`gh api rate_limit`, which is free):

  | Budget left | Refresh every |
  |---|---|
  | 50% or more | 2 min |
  | 20% or more | 5 min |
  | 5% or more | 15 min |
  | under 5% | paused |

- **The 30-second watches pause below 20%.**
- **`podio gh-usage` reports calls** per scope, actor and command.

Measured since the fix: 8 calls in the first 20 minutes across all scopes, from page processes and domain commands. That is a short window, so take it as an order of magnitude, not a rate. The token's remaining budget at the same time was 3,292/5,000 GraphQL and 2,141/5,000 REST. Most of that was spent before the fix, or by agents' own `gh` use, which the engine can't see.

## Proposal

### Options weighed

**1. Let GitHub do the waiting.** The card approves once at the pinned head, then hands off to native auto-merge (`gh pr merge --auto --match-head-commit`) or the merge queue. GitHub merges when checks pass, so the engine never watches CI.
- Pro: removes the largest standing cost, the per-card watches, and also the class of bugs where a watch acts twice.
- Con: needs `allow_auto_merge` per repo (already in the merge-queue plan). The engine still has to learn that a PR merged or was ejected, to settle the card, but that's one cheap read per card, rarely needed.

**2. On demand only.** No background loop. GitHub is read when:
- the page is opened or a card is clicked;
- the hourly pull runs;
- a domain runs `podio ready` or `podio gate status`.
- Pro: cost is proportional to attention. Nothing runs while nobody looks.
- Con: a card can show stale checks until someone opens the page. The page must say how old each card's GitHub state is, and refresh it on open.

**3. Event-driven.** GitHub tells the engine when something changed: a webhook to the page server exposed with Tailscale Funnel, or through a relay; or `gh event listen` (preview).
- Pro: no polling at all, and the freshest state.
- Con: opens an inbound path to the machine (Funnel) or depends on a preview feature. Webhook signatures and secrets have to be managed. The engine also has to recover events missed while it was down, which still needs a reconciling read.

**4. Smarter polling.** The budget-aware timer (shipped), plus one GraphQL query per repo for all its open cards, plus ETags on REST reads (a `304` doesn't count against the limit).
- Pro: no behaviour change, and a large constant-factor cut.
- Con: still polls; it only does so more cheaply.

**5. Read with the agents App's installation token.** The App gets its own rate limit, which scales with the installation. Use it for read-only polling, and keep the person's token for the writes that must be theirs: approve, merge, accept, apply.
- Pro: background reads stop competing with the person's and the agents' own work.
- Con: the engine needs the App's private key or an installation-token broker on the machine. Today the App is only reached through the agents' tool layer, so this means adding a small token minter, and its key becomes a secret the kit holds.

### Recommendation

1 + 5, with 2 as the default and 4's batching where polling remains. 3 comes later, as an optimisation behind a flag.

- **1 removes the watches.** Approve once, then hand off to auto-merge or the queue. The card settles on one read when the page next refreshes or the hourly pull runs.
- **2 makes the remaining reads follow attention.** Refresh on page open and on clicks, with the timer only while a page is connected over SSE.
- **5 moves the reads that still happen onto a separate budget.** The person's token is used only for actions taken in their name.
- **4's per-repo GraphQL batching** turns the remaining reads into a few queries per scope per refresh.

The engine assumes no particular GitHub setup. Auto-merge, a merge queue and a GitHub App are mechanisms it can use when a repo or machine has them. Their absence is a supported configuration, not an error. One team's setup is one configuration of the engine, not something baked into it.

#### How a merge completes: per-repo strategy

The strategy lives in `.podio/config.yml` as `page.merge_via`:

| Value | Meaning |
|---|---|
| `auto` | The default. Detect, then pick in this order: `queue`, `auto-merge`, `watch`. |
| `queue` | The card approves once at the pinned head and enqueues. GitHub merges, or ejects the PR. |
| `auto-merge` | The card approves once and enables native auto-merge with the head match. GitHub merges when the requirements pass. |
| `watch` | The engine's own watch-and-merge: approve once, then poll the head on the budget-aware timer and merge when green. This is for repos with neither of the above. |

Detection reads the base branch's rulesets (a `merge_queue` rule) and the repo's `allow_auto_merge`, cached like the bypass check. Any strategy falls back to `watch` if GitHub refuses it. In every strategy, the card settles on one read when the PR is seen merged.

#### Where reads come from: per-machine setting

The setting is `github_reads`:

- **`user`** (the default): reads use the person's `gh` login, under the budget guard.
- **`app`**: reads use a token printed by `github_read_token_cmd`. That's any command that prints an installation token, such as a small minter for the team's App. If the command fails, the engine falls back to `user`.

Writes in the person's name (approve, merge, accept, apply) always use the person's login.

#### When reads happen

The read cadence is a setting too. The default is on demand: page open, clicks, the hourly pull and domain commands. The budget-aware timer runs only while a page is connected. Webhooks join later, as another source behind the same interface.

## Open questions

- Whether `gh pr merge --auto` on a merge-queue branch needs the repo's `allow_auto_merge`; until verified, a refusal falls back to podio's watch.
- An auto-merge hand-off whose checks stay red has no timeout yet.
- Webhooks: when to add them as a third read source, behind a flag.

The direction was chosen by the user on 2026-12-09 (status page decision 1980: options 1 and 5, on demand by default, with batching), with the principle that our setup is one configuration, not an assumption.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
