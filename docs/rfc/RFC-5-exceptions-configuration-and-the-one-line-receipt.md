---
Stable-Id: 01M9G4KJ36CCKKRQQ1E7WMSH6C
Status: Accepted
Date: 2026-12-10
Accepted: 2026-12-10
Author: beauwilliams
Deciders: beauwilliams
---
# 5 — Exceptions, configuration and the one-line receipt

## Summary

The port is also a redesign. Four changes, all decided with the person on 2026-12-10:

1. **The page shows exceptions, not a queue.** A card appears only when something needs the person, and closes itself when it no longer does. Finished work is a merged list over a rolling window.
2. **Every number in the engine is configuration.** Each threshold, window, rate and timeout has a default and a config key.
3. **A domain gets back one line.** A task settles into the smallest report the org's agent CLI contract (agent-cli-kit RFC-1, its base report) allows: a verdict and a receipt id. Everything else stays behind the id.
4. **podio has three kinds of agent:** orchestrator, domain and task. Anything more specific (an agent that only looks after PRs, a domain that only writes the blog) is a domain with a configuration.

The merge decision stays where it is today: the repo's CI verdict on the exact head. podio reads that verdict and does not add a gate of its own.

## Motivation

- **The page asks for clicks it doesn't need.** On 2026-12-10 the urzuahq page showed fifteen one-click cards. All but one were PRs the owning domain could merge under a standing decision of the person's; the person couldn't tell which needed them. A queue of everything trains the person to click without reading.
- **Fixed numbers become policy nobody chose.** The Python engine hard-codes audit rates, timeouts, message lifetimes and page windows. A scope that wants a different trade-off has to change the engine.
- **Verification output costs the domain context.** Today a domain reads a settlement, its receipts and often the diff to decide whether work is done. The point of verified work (ADR-3, RFC-4) is that the domain doesn't redo it; the report should be as small as that decision.
- **Role names leak into the engine.** Earlier designs named a PR-watching agent as a fixed actor. That is one organisation's arrangement, not podio's shape, and it made the engine harder to explain.

## Proposal

### 1. Agents: orchestrator, domain, task

| Kind | Does | Lives |
|---|---|---|
| orchestrator | runs the page, routes work and decisions between domains and the person | one per scope |
| domain | owns an area: plans, dispatches tasks, reads receipts, merges or hands off its PRs | long-lived |
| task | does one task.v1 and settles | one task |

- **PRs are a domain's to manage.** Whether a domain merges its own PRs or routes them to another domain is scope configuration (`domains.<name>.prs: self | <domain>`, default `self`). The engine has no PR-specific actor.
- **Every hand-off between domains is the same ask.** Red CI going back to the domain that wrote the feature, a docs domain asking how a feature works, a review request: all are `podio send <domain> --kind ask`, answered or expired like any message.

### 2. The page shows exceptions

- **A card means the person must act.** A card is created only for an item on the scope's always-the-person list (config `page.person`; default: rulesets and branch protection, workflows that gate merges or releases, secrets and release or publish config, and a record's Status moving to Accepted). Everything else is the owning domain's to finish and close.
- **Cards re-pin and close themselves.** A card re-pins when its subject changes (a new head, a new answer) and closes when the condition that opened it is gone (merged, closed, answered, superseded).
- **Finished work is a list, not cards.** Merged PRs and closed decisions show in one list over a rolling window: `page.merged_window`, default `24h`. A scope may set a daily reset instead (`page.merged_reset: "00:00"`, default unset); when set, it replaces the window.
- **A stuck item is an exception too.** A domain item older than `page.stale_after` (default `24h`) with no progress gets a card naming the domain, not a merge button.

### 3. Merging reads the CI verdict

- The repo's CI runs its gate on every head. A green verdict on the exact head is what allows a merge; the owning domain (or auto-merge, where the repo enables it) merges, and podio records the merge and sends the domain a receipt.
- podio never re-judges a change for merging. It gates settlement and payment (a `failed` receipt or an unconfirmed payout means the task isn't done and nothing is paid), not the merge; a domain simply doesn't merge work whose receipt failed. Who must approve which paths is the repo gate's configuration (garita, run in CI), not podio's.
- The person is asked only when the gate itself requires a person (§2's list). The card names the exact repo setting or path that requires them.

### 4. The one-line receipt

`podio settle <task>` prints the agent CLI contract's base report and nothing more by default:

```json
{"status":"verified","receipt":"r_01J…","next_action":null,"next_action_reason":null,"next_action_inputs":[]}
```

```json
{"status":"failed","receipt":"r_01J…","next_action":"podio receipt show r_01J…","next_action_reason":"audit exit 1 at the PR head","next_action_inputs":[]}
```

- **Status words:** `verified`, `failed`, `partial` (some acceptance criteria verified; the receipt lists which), `blocked` (the task agent couldn't proceed; the receipt says what it needs).
- **This amends ADR-3 and RFC-4.** One word replaces the pair of the task agent's outcome (ADR-3: `done`, `partial`, `blocked`) and settle's verdict (RFC-4: `verified`, `failed`): `done` that verifies is `verified`; `done` that doesn't, including an audit mismatch that ADR-3 returned as `partial`, is `failed`, with the mismatch on the receipt; `partial` and `blocked` pass through.
- **Behind the id** (`podio receipt show <id>`): the executor and its trust rule (RFC-4 §4), the steps with their evidence, the tree and head, the command, exit code, duration and output hash for receipt-backed steps, the audit level and why, and the cost.
- **On `failed`, podio does nothing further.** The receiver decides: retry, another executor, split the task, or drop it. A retry is a new attempt of the same task id.
- **Cost:** a re-run, an audit and a retry are charged to the task's budget, recorded on the receipt.
- **`--full`** prints the whole receipt inline for a receiver that wants it.

### 5. Verification is podio's; the gate is CI's

The receipt answers "can this work be trusted without redoing it?"; the CI verdict answers "can this change merge?". They are separate questions and separate tools.

- **Audit levels stay in podio:** `trust`, `sample`, `adaptive`, `by-class` and `full` (ADR-3), chosen by `audit_level(...)` from scope and repo config and the executor's track record.
- **Track records belong to executors.** podio keeps, per executor and per kind of task, clean audits in a row, total audits and the last mismatch (`podio audit-history`). For a `review` executor (RFC-4) the record is the reviewer's. `adaptive` reads it; a mismatch resets it.
- **podio keeps the state.** The gate is stateless and runs per head; podio holds the track record, the accounting and the history.

### 6. Every number is configuration

Each default below is the running Python engine's value (the audit ones are ported in MILE-3); each key is read from repo config, then scope config, then the default.

| Key | Default | What it sets |
|---|---|---|
| `page.merged_window` | `24h` | how far back the merged list reaches |
| `page.stale_after` | `24h` | when a quiet domain item becomes a card |
| `messages.expire_after` | `24h` | when an unanswered message expires |
| `audit.strategy` | `by-class` | the audit strategy |
| `audit.classes` | routine `trust`, standard `sample`, guarded `full` | `by-class` mapping |
| `audit.sample` | `10` | 1 in N for `sample` (task receipts; RFC-4's `executors.<name>.audit.sample` is the separate reviewer audit) |
| `audit.outside` | `adaptive` | the least strategy for an executor outside the scope |
| `audit.adaptive_after` | `5` | clean audits before `adaptive` drops to sampling |
| `audit.trusted_sample` | `10` | 1 in N once trusted |
| `audit.timeout` | `3600s` | one audit run |
| `audit.git_timeout` / `fetch_timeout` / `unshallow_timeout` | `60s` / `600s` / `1200s` | git steps in an audit |
| `audit.output_tail` | `3000` | characters of output kept on a receipt |
| `writes.refuse_before` | `false` | refuse a write before it happens, per scope (opt-in) |
| `page.person` | the list in §2 | what makes a card for the person |
| `page.merged_reset` | unset | daily reset time for the merged list; replaces the window when set |
| `domains.<name>.prs` | `self` | who manages a domain's PRs |

A key with no default is a bug. `podio config --defaults` prints every key with its default and where the effective value came from.

### 7. Writes are refused only where a scope opts in

By default podio records and settles; it doesn't stop an agent mid-write. A scope that wants stricter control sets `writes.refuse_before: true`, and the tool guard then asks the repo's gate (garita's per-path policy), per path, whether the write needs a person before it happens.

### 8. Engineering

- **Lints and skills:** a strict workspace lint set (`[workspace.lints]`, inherited by every crate) and Rust skills for the agents.
- **Build cache:** a shared local compile cache on the build machines, so a branch switch doesn't rebuild the world.
- **Record and replay:** `PODIO_RECORD=<dir>` logs each invocation and a replay script runs the log against another engine, so conformance runs on real traffic, not only fixtures.

### Milestones and dates

| Milestone | Target | Change from this RFC |
|---|---|---|
| MILE-3 settle, audit and gates | 2026-12-14 | gates read the CI verdict on the head; one-line receipt; config keys §6 |
| MILE-4 status page | 2026-12-21 | exceptions only, self-closing cards, merged window |
| MILE-5 thread runtime | 2026-12-28 | three agent kinds; opt-in write refusal |
| MILE-6 cutover | 2027-01-04 | date only |
| MILE-7 executors and market tasks | 2027-01-11 | track records per executor feed `adaptive` |

## Alternatives

- **Fold audit levels into the merge gate.** One tool, but it mixes "can this merge" with "can I trust this agent's work", needs the gate to hold state, and changes how the gate is explained to everyone who already uses it.
- **Keep a fixed PR-watching actor.** Simple for one organisation, wrong for others; configuration does the same job.
- **Full receipts by default.** Easier to debug, but it spends the context the receipt exists to save. `--full` and `receipt show` keep it one call away.

## Open questions

None. Both questions were settled with the person on 2026-12-10: a model-scored check is CI's concern, not podio's; the four status words stay, fixed by podio, and strategies add their own reason codes (RFC-6).

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-10 | Initial record. | **structural** |
> | 2026-12-10 | Open questions settled (RFC-6). | **editorial** |
