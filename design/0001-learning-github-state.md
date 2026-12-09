# 0001: How the engine learns GitHub state

Status: proposed (2026-12-09). The Rust engine inherits whatever is chosen here, and the Python engine adopts it first.

## Problem

The engine needs GitHub state to put decisions in front of a person. It needs to know:

- whether a PR's head moved;
- whether its required checks are green;
- whether it needs the person's approval;
- whether it merged, or left the merge queue;
- what a gated reviewer said.

Today it learns this by polling with the person's own `gh` token, which every agent on the machine shares. That token has 5,000 GraphQL points and 5,000 REST calls an hour.

On 2026-12-09 the token ran out of GraphQL points mid-morning, and a domain's `orch ready` failed on a rate-limit error. There were two causes:

- **A rebuild re-read everything.** The status page rebuilt on every state write, which it checked each second. Every rebuild re-read GitHub for each tracked PR, Merge card, gate, and Accept or Apply card, across three scopes. Each card costs about 4 to 6 calls per refresh.
- **Watches polled.** The approve-and-merge watch, and later the merge-queue watch, polled each waiting card every 30 seconds.

A related bug made it worse. A merge retry re-approved the same head 29 times, and each approval re-triggered CI through the repo's rerun-on-review workflow.

## What is already done (kit 9d29e7f)

- **Rebuilds after a state change read state only.** They make no GitHub calls.
- **GitHub refreshes run on a timer.** The interval stretches with the budget the token has left (`gh api rate_limit`, which is free):

  | Budget left | Refresh every |
  |---|---|
  | 50% or more | 2 min |
  | 20% or more | 5 min |
  | 5% or more | 15 min |
  | under 5% | paused |

- **The 30-second watches pause below 20%.**
- **`orch gh-usage` reports calls** per scope, actor and command.

Measured since the fix: 8 calls in the first 20 minutes across all scopes, from page processes and domain commands. That is a short window, so take it as an order of magnitude, not a rate. The token's remaining budget at the same time was 3,292/5,000 GraphQL and 2,141/5,000 REST. Most of that was spent before the fix, or by agents' own `gh` use, which the engine can't see.

## Options

**1. Let GitHub do the waiting.** The card approves once at the pinned head, then hands off to native auto-merge (`gh pr merge --auto --match-head-commit`) or the merge queue. GitHub merges when checks pass, so the engine never watches CI.
- Pro: removes the largest standing cost, the per-card watches, and also the class of bugs where a watch acts twice.
- Con: needs `allow_auto_merge` per repo (already in the merge-queue plan). The engine still has to learn that a PR merged or was ejected, to settle the card, but that's one cheap read per card, rarely needed.

**2. On demand only.** No background loop. GitHub is read when:
- the page is opened or a card is clicked;
- the hourly pull runs;
- a domain runs `orch ready` or `orch gate status`.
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

## Recommendation

1 + 5, with 2 as the default and 4's batching where polling remains. 3 comes later, as an optimisation behind a flag.

- **1 removes the watches.** Approve once, then hand off to auto-merge or the queue. The card settles on one read when the page next refreshes or the hourly pull runs.
- **2 makes the remaining reads follow attention.** Refresh on page open and on clicks, with the timer only while a page is connected over SSE.
- **5 moves the reads that still happen onto a separate budget.** The person's token is used only for actions taken in their name.
- **4's per-repo GraphQL batching** turns the remaining reads into a few queries per scope per refresh.

## Decision needed

Which direction to take, from options 1 to 5 above. The answer becomes podio's behaviour and is applied to the Python engine first.
