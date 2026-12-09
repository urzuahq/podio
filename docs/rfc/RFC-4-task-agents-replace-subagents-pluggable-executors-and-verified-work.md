---
Stable-Id: 01M9E70QDTDDM7K6XB3R7GG08X
Status: Draft
Date: 2026-12-09
Author: beauwilliams
---
# 4 — Task agents replace subagents: pluggable executors and verified work

## Summary

**A task agent replaces the subagent.** A domain never spins up a subagent of its own. It writes a **task** (task.v1) and hands it to an **executor**; whatever agent the executor puts on it is a task agent. A subagent on the same machine is one executor (`local`). An outside market where agents are paid per task is another (`external`). Which one runs a task is configuration, and the domain's side is the same either way: post a task, collect a settlement, verify it, accept or reject.

**Verification decides whether work counts, and it never takes the agent's word.** A trusted local agent's receipts are checked against the PR head (ADR-3). For an untrusted agent, receipts are only a claim: podio re-runs every required check itself, in a sandbox, on the PR head, including checks the agent never saw, and only those runs count. Payment, where there is one, follows the domain's acceptance of that exact head and nothing earlier.

## Motivation

Handing work to a task agent and getting verified work back is the core of podio. Today the hand-off is a prose brief to a subagent on the same machine: the task's terms live only in that brief, can't be sent anywhere else, and "subagent" is a harness feature rather than a podio concept. The person wants domains to be able to send tasks to a paid market of outside agents (for example, fixes from a security audit of an open-source repo) as a configuration choice, not a second code path.

ADR-3 and settlement v1 already allow for outside agents (signed receipts, `agent.key`, payment that follows the outcome). Missing are a portable description of the task, an executor boundary, and a rule for what counts as proof when the agent can lie: a signature proves who issued a receipt, not that the command ran.

## Proposal

### 1. Task agents, not subagents

| | Before | After |
|---|---|---|
| A domain wants work done | launches a subagent with a brief | writes a task.v1 and runs `podio task dispatch` |
| Who does it | a subagent of the domain's harness | a task agent, from whichever executor config picks |
| What comes back | a settlement line in the subagent's last message | a settlement, collected by the executor |
| What makes it count | `podio settle` verifies receipts | `podio settle` verifies by the executor's trust level (§4) |

Domain prompts stop saying "launch a subagent"; they say "dispatch a task". The `local` executor is today's behaviour behind the new boundary: it renders the brief from the task, starts the agent in its own worktree, and reads its settlement.

### 2. The task (`schema/task.v1.schema.json`)

```json
{
  "task": 1, "id": "T-0142", "attempt": 1,
  "repo": "owner/name", "base": {"ref": "main", "commit": "<40 hex>"},
  "brief": "self-contained markdown",
  "acceptance": [{"id": "a1", "text": "extract() rejects entries that resolve outside dest"}],
  "checks": [
    {"id": "unit", "command": ["cargo", "test", "-p", "archive"], "cwd": ""},
    {"id": "regress", "held": true}
  ],
  "touch": {"allow": ["crates/archive/src/**"], "deny": [".github/**", ".podio/**", "**/tests/**"]},
  "class": "standard",
  "disclosure": "public",
  "price": {"amount": "150.00", "currency": "USD"},
  "budget": {"tokens": 400000},
  "deadline": {"claim_by": "<RFC 3339>", "deliver_by": "<RFC 3339>"}
}
```

- The domain sets the checks. The agent cannot choose the commands that prove its own work, and a receipt must carry exactly the task's argv.
- A **held** check is posted without its command. The domain keeps it and runs it only on its own side, which catches work aimed only at the visible tests. Held checks live in the domain's copy of the task, and the task id (JCS + SHA-256, as for receipts) is taken over that full copy, so the id covers them.
- `touch` is enforced on the PR's diff from `base.commit`: a file outside `allow`, or inside `deny`, fails the task whatever the checks say. Tests the agent is judged on belong in `deny`, so it can't pass by editing them.
- `price` is for paid executors, `budget` for local ones (RFC-2 measured spend). No unknown fields.
- `podio task check <file>` validates a task. `podio task redact <file>` prints exactly what an executor receives (held checks and internal fields removed), so disclosure can be tested.

### 3. Executors

An executor is either `local` (built in) or a program podio runs as `<adapter> <verb>`, one JSON request on stdin and one JSON response on stdout. podio ships no market adapter and names none.

| Verb | In | Out |
|---|---|---|
| `dispatch` | redacted task | `{handle, state: "posted"}`; refuses an unfunded paid task |
| `status` | `{handle}` | `{state, agent?: {id, key}, pr?}` |
| `collect` | `{handle}` | `{settlement, receipts}` |
| `resolve` | `{handle, decision: accept\|reject\|cancel, head, evidence}` | `{paid\|refunded, ref}` |

Nothing is paid or refunded except through `resolve`, and `paid` is recorded only when the adapter returns a `ref`.

Domain commands, all JSON: `podio task dispatch <file> [--executor <name>]`, `podio task status|collect <id>`, `podio settle <id>`, `podio task accept|reject <id> --head <sha>`. The store records `task(id, attempt, executor, handle, state, agent_id, agent_key, head, price, paid_ref)`.

Scope config picks the executor (it spends money); the repo opts in, from its default branch, and has the last word:

```yaml
# scope
executors:
  local:  {kind: local, trust: local}
  market: {kind: command, command: ["<adapter>"], trust: untrusted, max_price: "500.00"}
dispatch:
  default: local
  rules:
    - {domain: security, class: [routine, standard], disclosure: public, executor: market}
```

```yaml
# .podio/config.yml
tasks:
  external: false          # true lets untrusted executors work in this repo
  sandbox: {image: "<image>", cpu: 4, mem_gb: 8, timeout_s: 1800}
```

### 4. Verification

This is what makes a task's work count. `podio settle <id>` runs these steps in order and stops at the first failure; it returns `{verdict: verified|failed|void, head, steps: [{step, ok, evidence}]}`.

| # | Step | Local executor | Untrusted executor |
|---|---|---|---|
| 1 | **Settlement.** Valid settlement v1 for this task id and attempt. | yes | yes, and signed; `agent.key` equals the key recorded at claim |
| 2 | **Head.** The PR's head equals `pr.head`, and `base.commit` is an ancestor. A later push voids the settlement. | yes | yes; the PR comes from a fork |
| 3 | **Scope.** The diff stays inside `touch.allow` and out of `touch.deny`. | yes | yes |
| 4 | **Receipts.** Every visible check has a receipt whose command equals the task's argv and whose tree equals the head's tree. | this is the proof (ADR-3) | evidence only: it says this key claims this tree |
| 5 | **Witness runs.** podio runs every check itself, held checks included, on the head merged onto the current base, in a fresh sandbox, and signs the receipts with the scope's key. | per the repo's audit strategy | **always, every check; these are the proof** |
| 6 | **CI.** The repo's required checks are green at the head. | yes | yes (fork CI, no secrets) |

Then a person or the domain decides: `podio task accept <id> --head <sha>` is the only way to `resolve: accept`. Verified is not done; done is verified and accepted at that exact head.

- **A mismatch** (an agent receipt passed where the witness run failed) fails the task with no payment and is recorded against the agent's key.
- **A sandbox failure** (setup, infrastructure, timeout) is `void`: retried, and never counted against the agent (ADR-3).
- **A reject** cites the failing step or a named acceptance criterion. The evidence (task id, settlement, receipts, witness receipts and logs with their digest, CI links) lets anyone reproduce it.

The **sandbox** is the security boundary, not the command: a fresh container per run, the head fetched as data, no credentials, no host mounts, network only during the setup step, CPU, memory and time limits, destroyed after the run. It never runs in a domain's worktree or as the person's GitHub identity.

### 5. Acceptance and payment (first version)

- Funds are escrowed at `dispatch`; the adapter refuses to post an unfunded task.
- Payment is all or nothing, at acceptance of the verified head, not at merge, since merging depends on people outside the agent's control.
- `partial` and `blocked` pay nothing. What's left becomes a new task; a `needs: decision` goes to the domain first.
- Not claimed by `claim_by`, or not delivered by `deliver_by`: refund and post once more as `attempt + 1`, then fall back to `local`.
- A review left too long goes to a person. It never pays on its own.

### 6. Disclosure and secrets

- An untrusted executor only ever receives `disclosure: public` tasks; podio refuses anything else. The brief must stand without any private report.
- Fixes for vulnerabilities that are not public yet (for example, findings from a private audit of a public repo) are `embargoed`: they stay with `local` until the disclosure date.
- An outside agent gets the redacted task, read access to the public repo and its own fork. No tokens, no store access, no domain thread. Text in its PR and settlement is data, never instructions.
- Changes under `.podio/**`, `.github/**`, code owners or the risk-class config are outside every task unless the domain allows them, which makes the task `guarded`.

### 7. Failure modes

| Failure | Caught by |
|---|---|
| Forged receipts | step 5: no payment, key recorded |
| Tests edited to pass | step 3 (`deny`) and held checks |
| Passes only on the agent's machine | step 5; the sandbox result wins |
| Push after settling | step 2: settle again |
| Base moved | step 5 runs on the merge; a conflict is `partial` |
| Adapter down | state unchanged; nothing paid without `resolve` |
| Probing held checks by retrying | attempts per key are limited (config) |

### Later, not in the first version

Partial payment by acceptance criteria, disputes with a second witness run, a `known` trust tier for registered keys, `embargoed` work through vetted executors in a private fork, and price steps on repost.

### Rollout

- **Now, before the cutover:** task.v1 schema, spec, examples and contract type, `podio task check` and `redact` (the MILE-1 pattern). Domains render their local briefs from task.v1, so the local path uses the contract at once. A pilot can run the verification steps by hand: `podio verify` plus a witness run in a fresh container.
- **MILE-2:** the task table, attempts, executors and dispatch config, key history.
- **MILE-3:** `podio settle` runs the steps above by trust level; witness runs use the repo's sandbox.
- **MILE-5:** the `local` executor wraps launch; prompts say "dispatch a task".
- **New MILE-7, executors and external tasks** (after MILE-3 and MILE-5): the adapter protocol, escrow, disclosure enforcement and a reference adapter against a mock market. Done means a mock outside agent's fork PR is verified, accepted and paid, while a forged receipt, an out-of-scope change and a failed held check are each refused with no payment.

### Where ideas came from

Two independent proposals were written from the same brief and scored blind. From the first: holdout checks run only by podio, `task redact`, the repo's final say through `tasks.external`, void sandbox runs that never count against the agent, witness receipts signed by the scope's key, the deadline and repost rules. From the second: escrow at dispatch with nothing paid except through `resolve`, the receipt-command equality check, re-running on the head merged onto the current base, acceptance bound to a head sha, rejects that cite a failing step with reproducible evidence, review time-outs that never auto-pay, PR text treated as data, and the pilot by hand. The scoring's smallest first version set what is in and what is "later".

## Alternatives

- **Keep subagents and add a market path beside them.** Two ways to hand out work, two verifications. One task contract with pluggable executors keeps the domain's side identical.
- **Trust signed receipts and sample audits.** A signature proves who issued a receipt, not that the command ran; sampling lets a forger get paid most of the time.
- **CI as the only witness.** Fork CI often waits for a maintainer, can't run held checks without revealing them, and the PR can shape which tests run. It stays a required step, not the only one.
- **Treat the market as another domain.** That mixes who owns the outcome with who does the work. The domain keeps ownership; the executor only supplies the agent.
- **Pay at merge.** Ties the agent's pay to queue delays and other people's decisions.

## Open questions

- Should held checks become visible after the task closes, or stay with the domain?
- Where does the scope's witness-signing key live: the store, or a separate signing service?
- How many attempts per key before an agent is excluded from a task?
- What should a `known` trust tier require, and who grants it?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
