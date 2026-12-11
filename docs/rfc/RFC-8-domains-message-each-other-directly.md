---
Stable-Id: 01M9K9YFE51Z1Z0W7TQP2CM4CE
Status: Draft
Date: 2026-12-11
Author: beauwilliams
Deciders: beauwilliams
---
# 8 — Domains message each other directly

## Summary

Today a domain can send another domain only an `ask`. A hold, a merge order or a release request has to go through central, and central passes it on by hand. This record lets domains send each other a fixed set of kinds directly, within limits central sets and can see:

1. **Who may message whom.** A declared allowlist per scope. By default every domain may message the domain `pr_owners` names, and nothing else changes.
2. **What central sees.** A digest of direct traffic in `podio pull`, not a copy of each message. Every message stays in `messages`, so central can audit everything without being in the path.
3. **Wake and budget.** `ask` and `request` wake the receiving thread. `fyi`, `report` and `ack` go to that domain's own inbox. Per-pair and per-sender daily caps apply, and a refusal names the cap and points the sender at central.
4. **Owed.** The addressee owes the reply, as today. A direct `reply` to the message it answers marks that message replied. `owed` and `undelivered` gain the sender and addressee, and a direct ask that goes stale reaches central's inbox once.
5. **Loops.** Each message records its chain and depth. A reply can't ask for a reply. After a set number of rounds with no central or person message on the chain, the chain escalates to central and stops. Central has a scope-wide off switch and a per-domain mute.

`decision-needed` never goes directly. No message, direct or relayed, authorizes anything. Merges, approvals, decisions and money still move only through the records and the page that move them today.

## Motivation

What a domain may send today is set in two places:

- **The send path** (`crates/podio-cli/src/messages/send.rs`, `run`) refuses a domain's message to any non-central thread unless its kind is `ask`: "domains message other threads through central, or `--kind ask` another domain".
- **The store's owner rule** (`crates/podio-state/src/owner.rs`, the `Messages` arm) lets a domain add a message only if it is addressed to central, or is an `ask` whose `from` is the domain itself. After that, only the ask's sender or addressee may change it, and `to`, `from`, `text`, `summary` and `sent` can't change.

So what `--kind ask` to a domain allows today is exactly this:

- **One kind.** `request`, `fyi`, `report`, `ack`, `reply` and `decision-needed` to a domain are all refused.
- **Always owed.** `needs_reply` is forced on, so every ask shows in `owed` until someone runs `podio replied <id>`. The addressee may run it, because the owner rule lets it update an ask addressed to it.
- **No direct answer.** The addressee can't send `--kind reply` back. It can answer with another `ask`, which is owed in turn, or through central. A two-way exchange between domains is therefore a chain of asks, each one owed.
- **Always wakes.** `central_wake` and the inbox apply only when the receiver is central-tier. A send to a domain thread goes straight to `deliver`, which runs `t3 thread send`, so the receiver wakes for every ask.
- **No limits.** Nothing caps how many asks one domain sends another, and nothing follows a chain of them.
- **Central's view is partial.** `podio pull` (`pull_report` in `records/derived.rs`) counts owed messages and lists stale owed ones ("message N to X unanswered since"). It shows nothing about direct traffic that was answered.

state.md describes that rule as the hand-off ("every hand-off between domains is `podio send <domain> --kind ask`") and also lets a domain hand a PR it owns to the domain `pr_owners` names (`podio pr add --domain`). A scope that gives one domain PR hygiene and release tags (`pr_owners` `*` maps to it, an ordinary domain as RFC-2 intends) gets the PRs from the other domains this way. The messages around those PRs don't fit an ask. "Hold #41 until #39 merges", "merge #39 before #41" and "tag a release once #41 lands" are requests or notices. Most need no reply, and forcing them through `owed` just adds noise. So domains send them to central, and central passes each one on by hand. Every such message costs central a wake and a turn, and while central is busy, idle or waiting on the person, the PR domain is blocked even though both domains already know what they need.

Central also can't simply allow everything. The owner rule, the actor checks and the page's gates exist so that only the person and central decide, and a direct channel must not become a second way to decide.

## Proposal

### 1. Who may message whom

Direct sends are allowed per scope by an allowlist. Three central-owned meta keys control it:

| Key | Type | Default | Meaning |
|---|---|---|---|
| `messages.direct` | `off`, `on` | `on` | Kill switch. `off` restores exactly today's rule: domains send to central, and `ask` to any thread. |
| `messages.direct.to_pr_owners` | boolean | `true` | Every domain may message any domain named in `pr_owners` or in a `domains.<name>.prs` value. That domain may message back any domain that has a PR it owns `handed_by`, or that messaged it first. |
| `messages.direct.allow` | map, `<from>=<to>[,<to>…]`, `*` allowed on either side | empty | Further pairs. `*=*` allows every domain to message every other. |

The rule is directional. A pair the allowlist names may send the direct kinds (§2), and every other domain-to-domain send keeps today's rule: `ask` only. So nothing that works today breaks, and a scope that sets nothing gets exactly the PR-owner case.

**Recommendation: the allowlist, with the PR-owner default.** The PR-owner domain is the one case where this repo's evidence (the Motivation) shows central as the bottleneck. Every domain already hands PRs to that one destination, and `pr_owners` already declares it. Opening every pair would treat a measured problem as a general one and give each domain a fan-out the store has never had to account for. A scope that wants more names it in one config line.

### 2. Kinds: direct, and central's alone

| Kind | Directly to an allowed domain | Notes |
|---|---|---|
| `ask` | yes | Owed, as today (`needs_reply`). |
| `request` | yes | Owed only with `--needs-reply`. |
| `fyi`, `report`, `ack` | yes | Never owed, and quiet by default (§3). |
| `reply` | yes, only with `--ref <message id>` | The ref must be a direct message to the sender. Sending it marks that message replied (§4). |
| `decision-needed` | **no** | It goes to central, which raises it as a decision on the page. Refused with: "`decision-needed` goes to central: podio send central --kind decision-needed …". |

Outside the allowlist, a domain may still send `ask` to any thread, exactly as today.

**A message is never authority.** No command reads a message to decide whether something is allowed, and this record keeps it that way, stated as a rule in state.md:

- A merge needs a Merge card and the page's checks (page.md), or a class that needs no person. A message doesn't count.
- A decision is answered only by `user/<login>` on the page or by central. A domain's message saying "decided: X" changes nothing in `decisions`.
- A payout or refund is confirmed only through the task commands and their settlement checks (RFC-4, RFC-6).
- Policy loosening counts only with `via: page` (`policy_via`).

A receiving domain may *act* on a direct request within its own authority. The PR domain may hold a PR it owns, order its own merges and open a Merge card. It may not treat the request as approval for something that needs a decision, and its prompt says so. The PR domain's release tags are its own work under its outcome. A tag that the scope's config treats as a deploy or a payment still needs that path's gate, and a direct `request` to tag doesn't replace it.

### 3. Wake and budget

**Wake.** The receiving domain's own config key decides when a direct send wakes it, mirroring `central_wake`:

| `domains.<name>.wake` | Wakes on | Waits in the domain's inbox |
|---|---|---|
| `default` | `ask`, `request`, `reply`, anything sent `--wake` | `fyi`, `report`, `ack` |
| `urgent` | only `--wake` | the rest |
| `never` | nothing | everything |

This needs an inbox per domain. `inbox` gains an optional `owner` (the domain's name, absent for central). A domain reads its own with `podio inbox`, and `podio brief` shows its unread count. A domain's inbox items expire under `messages.expire_after` like central's. Messages to central are unchanged.

**Budget.** Every direct send counts against three caps, each a rolling 24 hours and each central-owned config:

| Key | Default | Counts |
|---|---|---|
| `messages.direct.per_pair_day` | `20` | Sends from one domain to another. |
| `messages.direct.per_sender_day` | `50` | One domain's direct sends to all domains. |
| `messages.direct.wake_per_sender_day` | `10` | One domain's sends that wake the receiver, whether by kind or by `--wake`. |

Sends to central and today's out-of-allowlist asks don't count. The defaults are guesses. The rollout's shadow phase (§8) measures them before enforcement.

**A refusal** exits 3 and writes nothing to `messages`. It prints JSON that names what was refused and where to go instead:

```json
{"refused": "messages.direct.per_pair_day", "from": "domain/web", "to": "prs",
 "limit": 20, "used": 20, "resets_at": "2026-12-12T09:14:00Z",
 "next": "podio send central --kind request ..."}
```

Each refusal is logged as a `message.refused` event with the same fields. `podio pull` lists refusals (§5).

### 4. Owed, replied, undelivered

- **Who owes.** The addressee (`to`) owes the reply, as today. Neither side has to be central.
- **`reply --ref <id>`.** Allowed when `<id>` is a message from the addressee of this reply to its sender, and still owed. The engine sets `replied_at` on `<id>` and `reply_id` to the reply's id, in the same transaction as the reply. A reply is never owed. `podio replied <id>` still exists for an answer given another way.
- **`podio owed`** gains `from` and `owed_by` (the `to` thread) in every row, and filters `--by <domain>` and `--to <domain>`. Run as a domain with no filter, it lists what that domain owes and what it is owed.
- **`podio undelivered`** gains `from`. A domain may `podio resend` its own undelivered direct messages. The owner rule already lets the sender change them.
- **Stale.** A direct message owed for longer than `messages.direct.stale_after` (default `4h`, shorter than the 24h expiry) is copied once to central's inbox as `kind: fyi`, `from: kit/messages`, "ask N from A to B unanswered since T". It gets `escalated_at` so it isn't copied twice. It still expires at `messages.expire_after` as today. Central sees it through `pull` and can step in. Central doesn't relay it; it reminds or reassigns.

### 5. What central sees

Every direct message is a `messages` row, as every message is today. **Central gets a digest, not a copy.** `podio pull` gains a `direct` object covering the time since `last_pull`:

```json
"direct": {
  "pairs": [{"from": "web", "to": "prs", "sent": 7, "replied": 5, "owed": 2, "refused": 0}],
  "escalated": ["chain 412 web<->prs: 3 rounds without central"],
  "refused": [],
  "stale": ["ask 418 from web to prs unanswered since 2026-12-11T08:02"]
}
```

`podio messages list --direct [--since <t>] [--chain <id>]` gives the full rows for an audit. Central doesn't need to read the traffic to stay in charge. It needs to see volume, refusals, escalations and what is going unanswered, and to be able to read any of it.

`messages.direct.central_copy: none | digest | copy` (default `digest`) lets a scope that wants every message in central's inbox have it. `copy` adds an inbox line per direct message, never woken. `none` drops the `direct` object from `pull` but keeps the rows.

### 6. Loops and spam

Two domains can reach a loop with no person or central involved. Each answers the other, each answer wakes the other, and each turn costs money. The guards:

- **Chain and depth.** A direct message sent with `--ref <message id>` (any kind) joins that message's chain: `chain` is the first message's id, `depth` is the parent's depth plus one. Without `--ref` it starts a chain at depth 0. `messages.direct.max_depth` (default `8`) refuses deeper sends with `"refused": "messages.direct.max_depth"`.
- **No reply to a reply.** A `reply` can't be sent `--needs-reply`, and a `reply` or `ack` can't take a `reply` or `ack` as its `--ref`. Acknowledging an acknowledgement is refused. The engine can't tell an agent's automatic answer from a considered one, so it refuses the shapes that only automatic answers produce.
- **Rounds without central.** A round is an `ask` or `request` and its answer. After `messages.direct.max_rounds` (default `3`) rounds on one chain with no message from central or a `user/*` actor on it, the chain escalates. The engine adds a central inbox item with the chain's summary lines, woken per `central_wake` as a `request`, and marks the chain `held`. Further direct sends on it are refused until central sends on the chain itself or runs `podio messages release <chain>`.
- **Pair rate.** The per-pair cap (§3) bounds a loop that keeps starting new chains to dodge the depth limit.
- **Kill switches.** `podio config set messages.direct off` (central) stops all direct sends at once. `podio messages mute <domain> [--until <t>]` (central) stops one domain's direct sends and restores the plain-ask rule for it. Both are logged as `config.set` and `message.muted` events and shown in `pull`.

### 7. What it trusts, said plainly

- **Actor identity is what it is today.** The sender is the engine's actor: `PODIO_ACTOR`, or, over the relay, the actor central's machine set for that host (`relay.rs`, `actor_for`). `--from` may name only the sender (`send.rs`), and the owner rule checks `from` against the actor on the write. A process running as the agents' Unix user can still set `PODIO_ACTOR` to another domain, which is the same-user weakness RFC-7 describes for the page. This record doesn't fix that and doesn't make it worse. A forged direct message can at most ask for work within the receiver's authority. It can't merge, decide or pay (§2), and the caps limit how much it can ask.
- **The header is the engine's.** The `FROM · KIND · REF` header is written by the engine, on the first line. A body line that starts with `FROM:` is escaped as `> FROM:`, so a domain can't forge a second header inside its text. The receiving prompt treats the body as data.
- **Receipts.** Each send returns `{id, to, route, chain, depth, left: {pair, sender, wake}}`. Each one is a `message.add` event in the log as today, with `chain` and `depth`. Refusals, escalations, releases and mutes are events. The digest and `messages list --direct` are built from these and nothing else.

### 8. Migration

1. **Today.** Domains in every scope, including the taskmarket scope's, keep sending holds, merge orders and release asks to central, and central relays them. Nothing changes until this ships.
2. **Shadow.** The engine ships with `messages.direct` read as `off`, but it computes the allowlist, caps, depth and rounds for every domain-to-domain and domain-to-central send, and logs `message.would_allow` or `message.would_refuse`. A week of that sets the cap defaults from real numbers. The shadow phase checks against what central actually relays: messages to central whose text central then sent on to the PR domain.
3. **Per scope.** Central turns it on with `podio config set messages.direct on`, starting with the scope where central relays the most. Domain prompts gain a short section: what you may send directly, to whom, that a message is never approval, and to reply with `--ref`.
4. **Rollback.** `messages.direct off` is today's behaviour. Direct rows stay readable, because their extra fields (`chain`, `depth`, `reply_id`, `escalated_at`, inbox `owner`) are optional, and an engine that doesn't know them ignores them.

### 9. What changes in the CLI and spec

- `podio send`: allowlisted kinds to allowlisted domains; `reply` needs `--ref`; `chain` and `depth` recorded; caps, depth, rounds and held chains refused with exit 3 and a `refused` object; `decision-needed` only to central.
- `podio inbox`: works for a domain, on its own items (`inbox.owner`).
- `podio owed`, `podio undelivered`: `from` and `owed_by` columns; `--by`, `--to`.
- `podio pull`: the `direct` object.
- `podio messages list --direct --since --chain`; `podio messages release <chain>`; `podio messages mute <domain> [--until]` and `unmute`.
- Config (config.md, state.md meta): `messages.direct`, `messages.direct.to_pr_owners`, `messages.direct.allow`, `messages.direct.per_pair_day`, `per_sender_day`, `wake_per_sender_day`, `stale_after`, `max_depth`, `max_rounds`, `central_copy`, `domains.<name>.wake`.
- state.md: the messages and inbox fields above; the owner rule for a domain gains "or a direct kind to a domain the allowlist allows it"; the rule that no command treats a message as authorization; events `message.refused`, `message.escalated`, `message.released`, `message.muted`, `message.would_allow`, `message.would_refuse`.
- owner.rs: the `Messages` arm checks the allowlist against the scope's meta, as the send path does, so a direct store write can't skip `podio send`'s checks.

## Alternatives

**Who may message whom**

- **Every domain may message every domain.** Simplest, and the allowlist can express it (`*=*`). As a default it opens n×(n−1) channels to fix a problem this repo has only seen on one, and every guard in §6 then carries the whole load.
- **Only the PR-owner case, hard-coded.** Fixes the motivating case, but builds the RFC-2-rejected "steward" concept into the engine. The allowlist keeps the PR domain an ordinary domain that config happens to name.

**What central sees**

- **A copy of every message in central's inbox.** Central keeps full sight, but every direct message costs central an inbox line to read, which is what this record is meant to remove. It is available as `central_copy: copy`.
- **Nothing.** The rows are in `messages`, but central would have to think to look. Stale asks, loops and refusals are exactly what central has to notice without looking.

**Budget**

- **Per-day spend instead of message counts.** It measures the real cost, but a message's cost is the receiver's turn. That is known only after the turn and is attributed to the receiver's domain (RFC-2). Counts are known when the message is sent, and a refusal has to happen then.
- **One per-scope cap.** One noisy pair would use up every other pair's room.

**Loops**

- **A hop count in the message text.** Agents copy text, so a count in the text can be lost or forged. `chain` and `depth` are store fields the engine sets.
- **Timeouts only.** A loop that keeps waking two threads costs money every turn until the timeout. Rounds stop it after a small, known number of turns.

**Instead of direct messaging**

- **A relay command for central (`podio relay <id> --to <domain>`).** Central stays in the path, but each relay costs one command instead of a composed message. Central still has to be awake and turn by turn, which is the bottleneck.
- **Shared records instead of messages.** For example, a hold as a field on `pr`. Holds might well deserve that later. Merge order and release requests are still conversations, and messages are where podio keeps conversations.

## Open questions

- Should a hold become a `pr` field the PR domain must clear, with the direct message as notice only, so that a hold survives the message's expiry?
- Should `request` to the PR-owner domain be owed by default, since a hold or a release ask nearly always needs an acknowledgement?
- Are 3 rounds and depth 8 right? The shadow week should show how deep real exchanges between the PR domain and the others go.
- Should a domain's mute also stop its out-of-allowlist asks, or leave the pre-existing ask rule untouched as this draft does?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-11 | Initial draft. | **structural** |
