---
Stable-Id: 01M9K9YFE51Z1Z0W7TQP2CM4CE
Status: Accepted
Date: 2026-12-11
Author: beauwilliams
Deciders: beauwilliams
---
# 8 — Domains message each other directly

## Summary

Today a domain can send another domain only an `ask`. A hold, a merge order or a release request has to go through central, and central passes it on by hand. This record moves holds and merge order onto the `pr` record, and lets domains send each other a fixed set of kinds directly where central turns that on:

1. **Holds and order are records.** `pr.hold` and `pr.after` say what a PR waits for. Only the domain that handed the PR, or central, sets them; the PR domain clears them. The merge path and the Merge card check them. Release asks stay messages.
2. **One switch, off by default.** Central turns direct messaging on per scope. Sends to the domain `pr_owners` names are allowed once it is on; any other pair is opened by naming it in `messages.direct.allow`.
3. **Replies are bound.** A reply needs `--reply-to <id>`, and only to a message addressed to the replier. `ack --reply-to` closes an owed request.
4. **The store enforces it.** Every guard lives in the owner rule (`owner.rs`) and in the authoritative path behind the relay, not only in `podio send`. The store derives chain and depth, counts caps, and refuses sends on held chains and from muted senders.
5. **Caps and loops.** Caps cover every domain-to-domain send, asks included. Wakes are capped per receiver. Rounds count only when both sides were woken. Central can stop every domain-to-domain send at once (`messages.direct stop`, asks included) or mute one domain, and mute stops asks too.
6. **What central sees.** A digest in `podio pull`. Refusals, escalations, mutes and would-refuse counts always appear there.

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

state.md describes that rule as the hand-off ("every hand-off between domains is `podio send <domain> --kind ask`") and also lets a domain hand a PR it owns to the domain `pr_owners` names (`podio pr add --domain`, which records `handed_by`; the owner rule's `pr` check allows exactly that move). A scope that gives one domain PR hygiene and release tags (`pr_owners` `*` maps to it, an ordinary domain as RFC-2 intends) gets the PRs from the other domains this way. The messages around those PRs don't fit an ask. "Hold #41 until #39 merges", "merge #39 before #41" and "tag a release once #41 lands" are requests or notices. Most need no reply, and forcing them through `owed` just adds noise. So domains send them to central, and central passes each one on by hand. Every such message costs central a wake and a turn, and while central is busy, idle or waiting on the person, the PR domain is blocked even though both domains already know what they need.

Two of those three aren't conversations. A hold and a merge order are facts about a PR that must outlive the message that carried them, which expires at `messages.expire_after`. Only the release ask is a conversation.

Central also can't simply allow everything. The owner rule, the actor checks and the page's gates exist so that only the person and central decide, and a direct channel must not become a second way to decide.

## Proposal

### 1. Holds and merge order are `pr` fields

Two optional fields on `pr`:

| Field | Value | Meaning |
|---|---|---|
| `hold` | `{until_pr: <pr#>}` or `{until: <time>}`, with `by` and `reason` | Don't merge before that PR merges or that time passes. |
| `after` | `[<pr#>, …]` | Merge only after each of these has merged or closed. |

- **Who sets them.** The PR's handing domain (`handed_by`) or central, with `podio pr hold <pr#> --until-pr <pr#> | --until <t>` and `podio pr after <pr#> <pr#>…`. Today the owner rule's `pr` check stops the handing domain from writing a PR once it belongs to the PR domain. It gains an exception for exactly these two fields, and only for the domain the record names as `handed_by`.
- **Who clears them.** The PR domain, once the hold has lapsed or the listed PRs have merged, with `--clear`. Central may also clear them, and the handing domain may withdraw what it set.
- **Who checks them.** The merge path refuses a PR whose `hold` or `after` is unmet, and never enables GitHub auto-merge or queues a held PR. The page's Merge card shows the hold and disables Merge until it is met. A hold stops a merge; it is never a reason to merge.
- **A hold set after the handoff.** If the PR already has GitHub auto-merge enabled or sits in a merge queue (the page's `gh pr merge --auto` handoff), setting `hold` or `after` disables auto-merge and dequeues it (`gh pr merge --disable-auto`) in the same command, and the hold is recorded only once GitHub confirms that. If GitHub merged the PR before the disable landed, the command records the hold as `too_late` with the merge commit and exits non-zero, so the setter learns the merge happened; the merge stands. If GitHub can't be reached, the hold is recorded with `handoff: unknown` and the Merge card shows it, so the person can disable auto-merge by hand.
- **Events.** `pr.hold` and `pr.after` events name the actor, and the message id when a message prompted them (§8).

Release asks stay messages, sent as a `request` to the PR domain (§3).

### 2. One switch, off by default

Two central-owned meta keys:

| Key | Type | Default | Meaning |
|---|---|---|---|
| `messages.direct` | `off`, `shadow`, `on`, `stop` | `off` | `off` is exactly today's rule: domains send to central, and `ask` to any thread. `shadow` keeps today's rule and logs what the direct rule would do (§12). `on` allows direct sends in this scope. `stop` is the emergency stop: it refuses every domain-to-domain send, asks included, until central sets another value. |
| `messages.direct.to_pr_owners` | boolean | `true` | When `messages.direct` is `on`, every domain may send the direct kinds to a domain named in `pr_owners` or a `domains.<name>.prs` value, and that domain may answer only with `--reply-to` (§4). |
| `messages.direct.allow` | list of `<from>=<to>[,<to>…]` | empty | When `messages.direct` is `on`, further pairs that may send the direct kinds, `*` on either side. The addressee answers only with `--reply-to` (§4). |

Central turns it on per scope with `podio config set messages.direct on`. A scope that sets nothing behaves as today.

Any other pair is opened by naming it in `messages.direct.allow`. A pair not named keeps today's rule: `ask` only. Every pair, the PR-owner case included, goes through the same guards (§6) and caps (§9).

**Decided: a general allowlist.** The council split on keeping `messages.direct.allow` or cutting it to the PR-owner case for a first version; the person decided to keep it, so any domain pair can be opened by config. The PR-owner case stays on by default, because it is the one this repo's evidence (the Motivation) shows central relaying by hand. Every other pair stays closed until central names it.

### 3. Kinds: direct, and central's alone

| Kind | To the PR-owner domain or an allowed pair, when on | Notes |
|---|---|---|
| `ask` | yes | Owed, as today (`needs_reply`). |
| `request` | yes | Owed by default; `--no-reply` sends it as a notice. |
| `fyi`, `report` | yes | Never owed, and quiet by default (§5). |
| `reply`, `ack` | yes, only with `--reply-to <id>` | §4. Never owed. |
| `decision-needed` | **no** | It goes to central, which raises it as a decision on the page. Refused with: "`decision-needed` goes to central: podio send central --kind decision-needed …". |

**A message is never authority.** No command reads a message to decide whether something is allowed, and this record keeps it that way, stated as a rule in state.md:

- A merge needs a Merge card and the page's checks (page.md), or a class that needs no person. A message doesn't count.
- A decision is answered only by `user/<login>` on the page or by central. A domain's message saying "decided: X" changes nothing in `decisions`.
- A payout or refund is confirmed only through the task commands and their settlement checks (RFC-4, RFC-6).
- Policy loosening counts only with `via: page` (`policy_via`).

A receiving domain may *act* on a direct request within its own authority. The PR domain may order its own merges, open a Merge card and tag its own releases. It may not treat the request as approval for something that needs a decision, and its prompt says so. A tag that the scope's config treats as a deploy or a payment still needs that path's gate, and a direct `request` to tag doesn't replace it.

### 4. Replies

- **`--reply-to <id>` is its own flag.** `--ref` stays free text and binds nothing.
- **Who may reply.** A `reply` or `ack` with `--reply-to <id>` is allowed only when `<id>` is addressed to the replier and comes from the reply's addressee. Sending first to a domain grants the sender nothing beyond the answer to that one message.
- **Forwarded messages.** When central passes a domain's message on, it sends a new message with `--forward-of <id>`, where `<id>` is the original. Only central may set `forward-of`. The new message is addressed to the receiving domain and comes from central, so that domain answers it with `--reply-to` to the forwarded message, under the rule above, and the answer goes to central. `forward-of` is a reference for audit and measurement, never a grant: it doesn't let the receiving domain answer the original sender directly.
- **Effect.** The store sets `replied_at` and `reply_id` on `<id>` in the same transaction as the reply. `ack --reply-to` closes an owed `request` the same way. A reply is never owed. `podio replied <id>` still exists for an answer given another way.

### 5. Wake and inbox

The receiving domain's own config key decides when a direct send wakes it, mirroring `central_wake`:

| `domains.<name>.wake` | Wakes on | Waits in the domain's inbox |
|---|---|---|
| `default` | `ask`, `request`, `reply`, anything sent `--wake` | `fyi`, `report`, `ack` |
| `urgent` | only `--wake` | the rest |
| `never` | nothing | everything |

This needs an inbox per domain. `inbox` gains an optional `owner` (the domain's name, absent for central). A domain reads its own with `podio inbox`, and `podio brief` shows its unread count. A domain's inbox items expire under `messages.expire_after` like central's. Messages to central are unchanged.

### 6. Where the guards live

`send.rs` checks first so a refusal is fast and clear, but the store enforces. The owner rule's `Messages` arm, and the authoritative write path that serves remote hosts behind the relay, apply every guard below on the write itself, so a direct store write or a remote host can't skip them:

- **Shape and pair.** The kind, the PR-owner rule (§2) and the `--reply-to` rule (§4).
- **Chain and depth.** The store derives `chain` and `depth` from `reply_to`. A sender can't set them.
- **Held and muted.** A send on a held chain, or from a muted sender, is refused.
- **Caps.** The store counts them on the write (§7).
- **Central's fields.** Only central sets or clears `held` and `muted`.
- **Updates.** Beyond today's ask rule, a domain may change exactly `replied_at` and `reply_id` (on a message addressed to it, through `--reply-to`) and the resend fields (on its own undelivered message). Nothing else on a sent message changes.

### 7. Caps

Every domain-to-domain send counts, asks included. Each cap is a rolling 24 hours and central-owned:

| Key | Default | Counts |
|---|---|---|
| `messages.direct.per_pair_day` | `20` | Sends from one domain to another. |
| `messages.direct.per_sender_day` | `100` | One domain's sends to all domains. Loose on purpose: the receiver's cap is what protects the receiver. |
| `messages.direct.wake_per_receiver_day` | `15` | Sends that wake one receiver, by kind or by `--wake`. The receiver pays for each turn (RFC-2), so the cap is the receiver's. |

Sends to central don't count. The defaults are guesses. In `shadow`, caps only log `message.would_refuse`. They refuse only once a scope is `on`.

**A refusal** exits 3 and writes nothing to `messages`. It prints JSON that names what was refused and where to go instead:

```json
{"refused": "messages.direct.per_pair_day", "from": "domain/web", "to": "prs",
 "limit": 20, "used": 20, "resets_at": "2026-12-12T09:14:00Z",
 "next": "podio send central --kind request ..."}
```

Each refusal is logged as a `message.refused` event with the same fields.

### 8. Owed, undelivered, provenance

- **Who owes.** The addressee (`to`) owes the reply, as today. Neither side has to be central. A `request` to the PR-owner domain is owed unless sent `--no-reply`.
- **`podio owed`** gains `from` and `owed_by` (the `to` thread) in every row, and filters `--by <domain>` and `--to <domain>`. Run as a domain with no filter, it lists what that domain owes and what it is owed.
- **`podio undelivered`** gains `from`. A domain may `podio resend` its own undelivered direct messages.
- **Provenance.** When the PR domain acts on a message (sets or clears a hold, reorders, merges, tags), it passes `--message <id>`, and the event records that id. An audit can go from any of those actions to the message that prompted it.

**Stale direct asks: decided, both, by scope config.** The council split on relying on `pull` or copying a stale ask to central; the person decided to support both:

| Key | Type | Default | Meaning |
|---|---|---|---|
| `messages.direct.stale` | `pull`, `inbox` | `pull` | `pull`: a direct message owed longer than the window is listed in `podio pull`'s stale-owed list (`owed_all` in `messages/ledger.rs`), and nothing is copied. `inbox`: it is also copied once to central's inbox as `kind: fyi`. |
| `messages.direct.stale_after` | duration | `4h` | How long a direct message may stay owed before it counts as stale, for either mode. It must be shorter than `messages.expire_after`: setting either so that `stale_after` is not shorter is refused, because the stale list is built from unexpired messages (`messages/ledger.rs`, `records/derived.rs`), so a message would expire before it could go stale. |

With `inbox`, the copy is written by an engine path, `kit/messages`, run from `pull` or the deliver loop, because under the fixed inbox rule (§11) a domain can't add an item attributed to anyone else. It records `escalated_at` on the original message so the copy is made once.

### 9. Loops and spam

Two domains can reach a loop with no person or central involved. Each answers the other, each answer wakes the other, and each turn costs money. The guards:

- **Shape.** A reply can't be sent needing a reply, and a `reply` or `ack` can't take a `reply` or `ack` as its `--reply-to`. Acknowledging an acknowledgement is refused. The engine can't tell an agent's automatic answer from a considered one, so it refuses the shapes that only automatic answers produce.
- **Chain and depth.** `chain` is the first message's id and `depth` the parent's depth plus one, both derived by the store (§6). `messages.direct.max_depth` (default `8`) refuses deeper sends.
- **Rounds without central.** A round is a send and its answer where both sides were woken. A quiet `fyi` or `ack` doesn't count. After `messages.direct.max_rounds` rounds on one chain with no message from central or a `user/*` actor, the chain escalates to central's inbox and is marked `held`. Further sends on it are refused until central sends on the chain or runs `podio messages release <chain>`. The default is `3`, and `6` for pairs that include the PR-owner domain until the shadow phase shows how long their exchanges run.
- **Pair rate.** The per-pair cap (§7) bounds a loop that keeps starting new chains.
- **Kill switches.** `podio config set messages.direct stop` (central) stops every domain-to-domain send at once, asks included; `off` only returns to today's rule, which still allows asks. `podio messages mute <domain> [--until <t>]` (central) stops that domain's domain-to-domain sends, asks included. Both are events.

### 10. What central sees

Every direct message is a `messages` row, as every message is today. **Central gets a digest, never a copy.** `podio pull` gains a `direct` object covering the time since `last_pull`:

```json
"direct": {
  "pairs": [{"from": "web", "to": "prs", "sent": 7, "replied": 5, "owed": 2, "refused": 0}],
  "refused": [],
  "escalated": ["chain 412 web<->prs: 3 woken rounds without central"],
  "muted": [],
  "would_refuse": {"messages.direct.per_pair_day": 0, "messages.direct.max_rounds": 1}
}
```

Refusals, escalations, mutes and would-refuse counts always appear, empty or not, and no config hides them, so nothing can hide abuse from central. `podio messages list --direct [--since <t>] [--chain <id>]` gives the full rows for an audit.

### 11. What it trusts, said plainly

- **Actor identity is what it is today.** The sender is the engine's actor: `PODIO_ACTOR`, or, over the relay, the actor central's machine set for that host (`relay.rs`, `actor_for`). `--from` may name only the sender (`send.rs`), and the owner rule checks `from` against the actor on the write. A process running as the agents' Unix user can still set `PODIO_ACTOR` to another domain, which is the same-user weakness RFC-7 describes for the page. This record doesn't fix that and doesn't make it worse. A forged direct message can at most ask for work within the receiver's authority. It can't merge, decide or pay (§3), and the caps limit how much it can ask.
- **The header is the engine's.** The `FROM · KIND · REF` header is written by the engine, on the first line. A body line that starts with `FROM:` must be escaped as `> FROM:` so a domain can't forge a second header inside its text. This is new work: today `strip` in `send.rs` only trims whitespace and control characters. The receiving prompt treats the body as data.
- **The inbox rule.** Today the owner rule lets a domain add any `inbox` item. It should let a domain add only items addressed to central with `from` set to itself, and only engine paths should write `kit/*`. That is being fixed separately as a bug, and this record depends on it.
- **Receipts.** Each send returns `{id, to, route, chain, depth, left: {pair, sender, wake}}`. Each one is a `message.add` event as today, with `chain`, `depth` and `reply_to`. Refusals, escalations, releases and mutes are events. The digest and `messages list --direct` are built from these and nothing else.

### 12. Migration

1. **Today.** Domains keep sending holds, merge orders and release asks to central, and central relays them. Nothing changes until this ships.
2. **Holds and order.** `pr.hold` and `pr.after` ship first, with the merge path and Merge card checks. They need no switch: they replace the hold and order messages outright.
3. **Shadow.** Central sets `messages.direct shadow`. The store computes the pair rule, caps, depth and rounds for every domain-to-domain and domain-to-central send and logs `message.would_allow` or `message.would_refuse`. It also logs attempted routes around a refusal: a domain refused and then sending the same request through central or another domain. Central's relays carry `--forward-of <original>` during this phase so they can be measured. A week of that sets the cap and round defaults from real numbers.
4. **Per scope.** Central sets `messages.direct on`, starting with the scope where central relays the most. Domain prompts gain a short section: what you may send directly, to whom, that a message is never approval, and to answer with `--reply-to`.
5. **Rollback.** `messages.direct off` is today's behaviour. Direct rows stay readable, because their extra fields (`chain`, `depth`, `reply_to`, `reply_id`, inbox `owner`) are optional, and an engine that doesn't know them ignores them. `pr.hold` and `pr.after` don't depend on the switch and stay.

### 13. What changes in the CLI and spec

- `podio pr hold`, `podio pr after`: set and clear. The merge path and the Merge card check them.
- `podio send`: direct kinds to the PR-owner domain when on; `--reply-to` for `reply` and `ack`; `--forward-of` for central; `--no-reply` for `request`; refusals exit 3 with a `refused` object; `decision-needed` only to central.
- `--message <id>` on the PR domain's hold, order, merge and tag commands.
- `podio inbox`: works for a domain, on its own items (`inbox.owner`).
- `podio owed`, `podio undelivered`: `from` and `owed_by` columns; `--by`, `--to`.
- `podio pull`: the `direct` object.
- `podio messages list --direct --since --chain`; `podio messages release <chain>`; `podio messages mute <domain> [--until]` and `unmute`.
- Config (config.md, state.md meta): `messages.direct`, `messages.direct.to_pr_owners`, `per_pair_day`, `per_sender_day`, `wake_per_receiver_day`, `max_depth`, `max_rounds`, `domains.<name>.wake`.
- state.md: the `pr` and messages fields above; the rule that no command treats a message as authorization; events `pr.hold`, `pr.after`, `message.refused`, `message.escalated`, `message.released`, `message.muted`, `message.would_allow`, `message.would_refuse`.
- owner.rs and the relay's authoritative path: the guards in §6, and the `pr` exception for `hold` and `after` (§1).

Two items sit outside this record's own changes:

- **New work:** the `FROM:` body escaping (§11). Today `strip` in `send.rs` only trims whitespace and control characters.
- **A bug fixed separately:** the inbox owner rule (§11). A domain may add inbox items only addressed to central with `from` set to itself, and only engine paths write `kit/*`.

## Council review

A three-member council reviewed the first draft, one member per lens: **security**, **operations** and **simplicity**. All three said accept with changes. This revision adopts the majority positions:

- Holds and merge order are `pr` fields, not messages (3/3). Release asks stay messages.
- One switch, off by default, turned on per scope by central (3/3 against the draft's default on).
- No reverse grant. Replies go only through `--reply-to`, to a message addressed to the replier (2/3).
- Every guard is enforced in the store and behind the relay, not only in `send.rs` (2/3).
- Caps cover asks, wakes are capped per receiver, sender caps are loose, and caps only log in shadow (2/3).
- `ack --reply-to` closes an owed request, and a request to the PR-owner domain is owed by default (2/3).
- Rounds count only when both sides were woken, with a higher limit for PR-owner pairs (2/3).
- A digest only, with refusals, escalations, mutes and would-refuse counts always shown (2/3).
- The shadow phase stays and also measures routes around refusals and central's relays (2/3).
- Actions the PR domain takes on a message record its id.

Two points split the council, and the person decided both: a general allowlist (§2), and stale direct asks handled by scope config, listed in `pull` or also copied to central's inbox (§8).

## Alternatives

**Holds and order**

- **Holds and order as messages** (the first draft). A message expires and binds nothing, so a hold could lapse unnoticed and the merge path couldn't check it.

**Who may message whom**

- **Every domain may message every domain.** It opens n×(n−1) channels to fix a problem this repo has only seen on one, and every guard in §9 then carries the whole load.
- **On by default.** A scope should get a new channel between agents only when central chooses it.
- **A reply grant for whoever messaged first.** Any domain could open a channel to the PR domain by sending first. `--reply-to` binds an answer to one message.

**Where the guards live**

- **In `send.rs` only.** A direct store write or a remote host skips them. The owner rule is where podio enforces who may write what.

**What central sees**

- **A copy of every message in central's inbox, or a `central_copy` mode.** Central keeps full sight, but every direct message costs central an inbox line, which is what this record is meant to remove. A mode that drops the digest would let abuse hide.

**Budget**

- **Per-day spend instead of message counts.** It measures the real cost, but a message's cost is the receiver's turn. That is known only after the turn and is attributed to the receiver's domain (RFC-2). Counts are known when the message is sent, and a refusal has to happen then.
- **Wake caps per sender.** Many senders could each stay under their cap and still wake one receiver all day. The receiver pays, so the cap is the receiver's.
- **One per-scope cap.** One noisy pair would use up every other pair's room.

**Loops**

- **A hop count in the message text.** Agents copy text, so a count in the text can be lost or forged. `chain` and `depth` are store fields the store derives.
- **Timeouts only.** A loop that keeps waking two threads costs money every turn until the timeout. Rounds stop it after a small, known number of turns.

**Instead of direct messaging**

- **A relay command for central (`podio relay <id> --to <domain>`).** Central stays in the path, but each relay costs one command instead of a composed message. Central still has to be awake and turn by turn, which is the bottleneck.

## Open questions

- Are depth 8 and rounds 3 (6 for PR-owner pairs) right? The shadow week should show how deep real exchanges between the PR domain and the others go.
- Should a `hold` until a time lapse on its own, or wait for the PR domain to clear it?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-11 | Initial draft. | **structural** |
> | 2026-12-11 | Council review: holds and order on `pr`, off by default, `--reply-to`, guards in the store, receiver wake caps, digest only, two splits recorded. | **structural** |
> | 2026-12-11 | The person decided the allowlist split: a general `messages.direct.allow`, any pair openable by config. | **structural** |
> | 2026-12-11 | The person decided the stale-asks split: both, by `messages.direct.stale` (`pull` or `inbox`) with a configurable `stale_after`. | **structural** |
> | 2026-12-11 | Accepted by the person. | **status** |
> | 2026-12-11 | Review fixes: a hold set after a GitHub auto-merge handoff disables it first (§1); `messages.direct stop` blocks asks too; `stale_after` must be shorter than `messages.expire_after`; central forwards with `--forward-of`. | **clarifying** |
