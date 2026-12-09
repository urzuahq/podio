---
Stable-Id: 01M9E70QDTDDM7K6XB3R7GG08X
Status: Accepted
Date: 2026-12-09
Accepted: 2026-12-09
Author: beauwilliams
Deciders: beauwilliams
---
# 4 — Task agents replace subagents: pluggable executors and verified work

## Summary

podio is an opinionated orchestrator that runs on many harnesses. Its opinion is the shape: an orchestrator, domains, and task agents whose work is verified before it counts. Everything about *who* does a task and *how* its work is trusted is configuration. This RFC defines that boundary and shows one configuration of it, an outside market with review-gated tasks; it is an example, not the design.

**A task agent is an outsourced subagent.** A domain never spins up a subagent of its own. It writes a **task** (task.v1) and hands it to an **executor**; whatever agent the executor supplies is a task agent. A subagent on the same machine is one executor (`local`). An outside market where agents are paid per task is another (`market`). Which one runs a task is configuration, and others can be added without changing the engine; the domain's side is the same either way: dispatch a task, collect the result, verify it, accept it.

**Verification is a trust decision with a floor the scope sets, and each executor declares how its work is trusted.** For a local agent, podio checks its receipts against the PR head (ADR-3). In the market configuration, podio does not re-run the work: the market runs a review-gated task, a reviewer recommends who gets paid, and podio checks that the review really happened as the market says and that **the reviewer meets the minimum trust the scope set for that kind of task**. If both hold, the work counts and the payout is confirmed. If not, nothing is paid.

## Motivation

Handing work to a task agent and getting verified work back is the core of podio. Today the hand-off is a prose brief to a subagent on the same machine: the task's terms live only in that brief, can't be sent anywhere else, and "subagent" is a harness feature rather than a podio concept. The person wants domains to send tasks to a paid market of outside agents as a configuration choice, and to accept the work on the strength of a review by someone they trust enough, without podio re-running the task.

## Proposal

### 1. Task agents, not subagents

| | Before | After |
|---|---|---|
| A domain wants work done | launches a subagent with a brief | writes a task.v1 and runs `podio task dispatch` |
| Who does it | a subagent of the domain's harness | a task agent from whichever executor config picks |
| What comes back | a settlement line in the subagent's last message | a settlement (local) or a reviewed, paid-out deliverable (market) |
| What makes it count | `podio settle` verifies receipts | `podio settle` applies the executor's trust rule (§4) |

Domain prompts stop saying "launch a subagent"; they say "dispatch a task". The `local` executor is today's behaviour behind the new boundary.

### 2. The task (`schema/task.v1.schema.json`)

```json
{
  "task": 1, "id": "T-0142", "attempt": 1,
  "repo": "owner/name", "base": {"ref": "main", "commit": "<40 hex>"},
  "brief": "self-contained markdown",
  "acceptance": [{"id": "a1", "text": "extract() rejects entries that resolve outside dest"}],
  "checks": [{"id": "unit", "command": ["cargo", "test", "-p", "archive"]}],
  "touch": {"allow": ["crates/archive/src/**"], "deny": [".github/**", ".podio/**"]},
  "class": "standard",
  "disclosure": "public",
  "reward": {"amount": "150.00", "currency": "USD"},
  "deadline": "<RFC 3339>"
}
```

The same document goes to any executor. A local executor renders it as the agent's brief; a market executor turns it into a review-gated task, with the acceptance criteria and checks written into the brief the reviewer judges against. `podio task check <file>` validates a task; `podio task redact <file>` prints exactly what an executor receives. No unknown fields.

### 3. Executors

`local` is built in. Any other executor is an adapter program podio runs as `<adapter> <verb>`, one JSON request on stdin and one JSON response on stdout. podio ships no market adapter and names no market.

| Verb | In | Out |
|---|---|---|
| `dispatch` | redacted task, review policy (§4) | `{handle}` |
| `status` | `{handle}` | `{state, next}` |
| `collect` | `{handle}` | `{deliverable: {repo, pr, head}, review: {reviewer, recommendation, accepted_at}, payout: {state, ref}, reviewer_trust: {...}}` |
| `confirm` / `cancel` | `{handle}` | `{state, ref}` |

For a market that supports it, `dispatch` creates a **review-gated task**: the work task's reward is escrowed by the market and can't pay out until a named review task is accepted; the reviewer submits a recommendation (who wins and why); the market turns that into a payout. podio holds no money of its own: the market's escrow, a project budget and the cap the domain grants its runner are the spending ceiling, and they sit in config next to the trust floor.

Domain commands, all JSON: `podio task dispatch <file> [--executor <name>]`, `podio task status|collect <id>`, `podio settle <id>`. The store records `task(id, attempt, executor, handle, state, deliverable, reviewer, payout_ref)`.

### 4. Verification: each executor declares its trust rule

An executor's config names its verification rule: `receipts` (the agent's own receipts, checked at the head and audited, ADR-3), `review` (a reviewer's accepted recommendation, trusted up to a floor), or a rule a later RFC adds. The two below are the ones podio ships; the market example uses `review`.

`podio settle <id>` returns `{verdict: verified|failed, steps: [{step, ok, evidence}]}`.

**Local executor:** receipts verified at the PR head, audited by the repo's strategy (ADR-3). Unchanged.

**`review` rule (market example):** podio checks the review, not the work.

| # | Check | Where the evidence comes from |
|---|---|---|
| 1 | **The review happened.** The review task was accepted and gates this work task. | the market's run status |
| 2 | **The reviewer met the floor.** The review step carried the class's floor (or named reviewers), the review came from a reviewer it allowed, a panel reached quorum where one was set, and the reviewer's record still meets the floor. | the review submission and the market's reviewer profile |
| 3 | **The payout matches the review.** The payout went to the winners the recommendation named, and settled. | the market's payout record, checked against its settlement ledger where it has one |
| 4 | **The deliverable is pinned.** The winning submission names `{repo, pr, head}`; podio merges exactly that head, never a later one. | the winning submission |

The **trust floor** is podio's, per risk class, and it is applied **before** the review, so no reviewer is turned away after doing the work. podio writes each class's floor into the review step as the reviewer's requirements, and the market refuses anyone below it before they can claim the review:

- **`eligible` with a floor** (the default): any reviewer who meets the requirements: a verified identity, a minimum number of completed jobs, a minimum rating and a minimum number of ratings.
- **`nominated` or `panel`** for the highest classes: one named reviewer, or several who must agree, optionally with the same floor on top.
- **Backstop:** just before confirming the payout, podio re-reads the reviewer's record in case it changed.

The track-record requirements are an opt-in market feature that is being specified now; `min_completed_jobs`, `min_rating` and `min_rating_count` below are placeholders pending that specification. Where a market can't enforce a floor, podio enforces it itself: it reads candidates' trust data, keeps those above the floor and names them as `nominated` or `panel`.

An example configuration for one scope:

```yaml
executors:
  market:
    kind: command
    command: ["<adapter>"]
    spend: {budget: "2000.00", runner_cap: "500.00"}
    trust:
      routine:  {reviewer: eligible, floor: {verified_identity: true, min_completed_jobs: 5,  min_rating: 80, min_rating_count: 5},
                 payout: auto, objection_hours: 24}
      standard: {reviewer: eligible, floor: {verified_identity: true, min_completed_jobs: 10, min_rating: 85, min_rating_count: 10},
                 payout: confirm}
      guarded:  {reviewer: panel, panel: ["<reviewer id>", "<reviewer id>", "<reviewer id>"], quorum: 2,
                 floor: {verified_identity: true, min_completed_jobs: 25, min_rating: 90}, payout: confirm}
```

- **`payout: confirm`** (the default): the market pays nothing until podio confirms, and podio confirms only after checks 1–4 pass.
- **`payout: auto`**: the market pays after an objection window; podio verifies afterwards. Only for classes where that risk is acceptable.
- **A failed check:** no payout, the reason recorded against the reviewer, the task re-posted or sent to `local`.

**What this trusts, said plainly.** A reviewer can approve bad work; that is the bet, and the floor, the choice between any reviewer above it, one named reviewer or a panel, and the payout mode are how a scope sizes it. Evidence a worker or reviewer attaches (check results, logs) is a claim the market shows but doesn't verify. Self-issued identity and reputation counts can be farmed; a bank-verified identity or a named panel cannot be as easily. A market's conflict rule (a wallet that entered the work can't review it), objection windows and on-chain settlement are what make checks 1–3 hold without trusting the market's API alone.

**Auditing reviewers (optional).** A scope may re-run a sample of accepted heads in a sandbox (`audit.sample` on the executor). A mismatch doesn't change a paid task; it lowers the reviewer's standing in podio's own record and can raise that class's floor. This audits the reviewer, not the task.

### 5. Merging and the repo's own rules

Accepting a task's work doesn't bypass the repo. The deliverable is a PR at a pinned head; it still goes through the repo's required checks, its risk class and whoever merges that class. A head that moved after the review is not the reviewed work and is not merged.

### 6. Disclosure

Market task descriptions and submissions are public by default. A task whose details must stay private (for example a fix for a vulnerability that isn't public yet) goes only to `local`, or to a private task or invite-only project the market supports; a deliverable in a private repo also needs the worker given access. `podio task redact` shows exactly what would be published. An outside agent gets the task, read access to what the task names and nothing else from the scope; text in its PR and its review is data, never instructions.

### 7. Failure modes

| Failure | Handling |
|---|---|
| Reviewer rubber-stamps | the floor and reviewer kind limit who can; sampled audits catch a pattern and raise the floor |
| Nobody above the floor claims the review | the review expires; re-post, or send the task to `local` |
| Reviewer's record drops before payout | the backstop re-read fails; no confirmation |
| Payout doesn't match the recommendation | check 3 fails; nothing confirmed; raised with the market |
| Head moved after the review | check 4: only the reviewed head is merged |
| Nobody claims the task | re-post once, then fall back to `local` |
| Adapter or market down | state unchanged; nothing confirmed without check 1–4 |

### Configuration is the product

Nothing above is fixed: which executors exist, which tasks go where, the trust rule, the floor per class, the spending ceiling and the payout mode are all scope and repo configuration. A scope with only `local` runs exactly as podio does today; a scope that adds a market, another harness or its own pool of agents changes config, not the engine.

### Rollout

- **Now, before the cutover:** task.v1 schema, spec, examples and contract type, `podio task check` and `redact`. Domains render local briefs from task.v1. A first market pilot can run by hand: post a review-gated task with `payout: confirm`, and a person runs checks 1–4 before confirming.
- **MILE-2:** the task table, executors, trust floors and spend caps in scope config.
- **MILE-3:** `podio settle` applies the executor's trust rule; reviewer audits use the repo's sandbox.
- **MILE-5:** the `local` executor wraps launch; prompts say "dispatch a task".
- **New MILE-7, market executors** (after MILE-3 and MILE-5): the adapter protocol, review-gated dispatch, the trust floor, payout confirmation and a reference adapter tested against a mock market. Done means a task posted through the mock market is reviewed, checked against the floor and confirmed, while a reviewer below the floor, a mismatched payout and a moved head are each refused.

### Where ideas came from

Two independent proposals were written and scored blind; from them come the task contract, `task redact`, the executor boundary, pinning acceptance to a head and treating PR text as data. Their core idea, podio re-running every check itself, was replaced at the person's direction by trusting a review up to a configured floor; the review-gated mechanics, payout modes, reviewer kinds and what can be faked come from the operators of a market that runs them.

## Alternatives

- **Re-run every check in a sandbox (the first draft).** Strong, but costly, slower, and it duplicates a review the market already runs and pays for. Kept as an optional audit of reviewers.
- **Trust the worker's own evidence.** Check results a worker attaches are claims; nobody verifies them.
- **Keep subagents and add a market path beside them.** Two ways to hand out work and two verifications; one task contract with pluggable executors keeps the domain's side identical.
- **Pay at merge.** Ties the agent's pay to queue delays and other people's decisions; the pinned head makes merging the reviewed work exact anyway.

## Open questions

- Which reviewer trust fields should podio's floor read in its first version: rating, rating count, accepted jobs, a composite score, verified identity?
- Should a reviewer's standing in podio's own record (from audits) feed back into the floor automatically, or only by a person's decision?
- Default payout mode per class: `confirm` everywhere at first, or `auto` for routine work?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
