# Settlement v1

Status: draft. Schema: [`schema/settlement.v1.schema.json`](../schema/settlement.v1.schema.json).

A domain hands a piece of work to a short-lived task agent. The task agent ends with exactly one settlement: a JSON object the domain can route on without reading prose or redoing the work. The same document settles work bought from an outside agent, where it also decides payment.

## Outcomes

| `outcome` | Required | Meaning | The domain's next step |
|---|---|---|---|
| `done` | `summary`, `pr`, and `receipts` (at least one) or `review` | The work is finished at the exact PR head. | Verify the receipts against `pr.head` ([receipt.md](receipt.md)), or the review ([below](#the-review-rule)), then the PR flow. |
| `partial` | `summary`, `left`, `reason` | Some of the work is finished; `left` lists what isn't. | A follow-up task for `left`. |
| `blocked` | `reason`, `needs` | Nothing usable; the agent says what it would need. | A decision, an access grant, or a message to whoever owns `needs`. |

A task whose premise turns out to be wrong is `blocked` with `needs.kind: decision`.

`done` must not carry `left` or `needs`. `partial` must not carry `needs` or `review`. `blocked` must not carry `receipts`, `left` or `review`. A `partial` may carry `pr` and `receipts` for the part that is finished.

## Fields

- `settlement`: the format version, `1`.
- `task`: the id the domain gave the task.
- `agent.id`: who did the work. `agent.model` is the model, when one did. `agent.key` is the agent's public signing key (`ed25519:` and the base64url key without padding) for agents that sign their receipts.
- `at`: when the agent settled, RFC 3339.
- `summary`: what changed, in a few sentences.
- `pr.url` and `pr.head`: the pull request and its exact head commit, 40 or 64 lowercase hex characters. A settlement never names a branch alone: a branch can move after settling.
- `receipts`: receipt ids (`sha256:` and 64 hex characters) for the checks the agent ran.
- `left`: the parts not done, one item each.
- `reason`: why the agent stopped.
- `needs.kind`: `access`, `decision`, `other_domain`, `information` or `other`. `needs.detail` says exactly what.
- `review`: for work settled by the `review` rule, the review it rests on: who reviewed, and `submission`, the id of the submission the review chose, 1 to 200 characters, as `podio task collect` reported them. Who reviewed is exactly one of `reviewer`, the one reviewer (1 to 200 characters), or, for a panel class, `panel`, the members whose agreement counted (1 to 10 distinct names, each 1 to 200 characters, compared without case): `{"panel": ["0x..", "0x.."], "submission": "<id>"}`. A single review's `review` is unchanged.

No other fields are allowed, so a typo fails validation instead of being ignored.

## Rules

1. A settlement is a claim. `done` counts only once its receipts verify against `pr.head`, or, for work settled by review, once the review it cites holds ([below](#the-review-rule)), and, where the repo has CI, its required checks are green at that same head.
2. The domain may audit any `done` by re-running a receipt (see [receipt.md](receipt.md#audits)). A failed audit turns the task back into `partial`.
3. For outside agents, `done` and verified releases payment, `partial` releases part by what verifies, and `blocked` refunds.

## Settling

`podio settle <settlement.json|-|task:<id>> --pr OWNER/REPO@<sha> [--repo <checkout|OWNER/REPO>] [--receipt <file>]... [--full | --proof]` checks the settlement at that exact head (`task:<id>` files the draft `podio task collect <id>` makes for the task now, [task.md](task.md#proof)) and prints one line, the agent CLI contract's base report (RFC-5 §4), with `--proof` adding the compact proof of a review-settled task ([task.md](task.md#proof)):

```json
{"status":"failed","receipt":"r_…","next_action":"podio receipt show r_…","next_action_reason":"receipt sha256:3f1c9a0e7b2d: its command exited 1","next_action_inputs":[]}
```

| `status` | When | Exit |
|---|---|---|
| `verified` | `done`, and every step below holds | 0 |
| `failed` | `done`, and a step doesn't: a receipt is missing, tampered, failed, from another repo or another tree, or the settlement names another head | 1 |
| `partial` | `partial`, passed through | 3 |
| `blocked` | `blocked`, passed through | 4 |

Without `--pr`, `podio settle FILE` keeps the running engine's form (a `settlement` event, `{task, outcome, verified, problems, audit, next}`) until that engine moves to this one. Exit 2 means the command itself was refused (an unreadable or invalid settlement, a bad `--pr`). `next_action` is `podio receipt show <id>` for every status but `verified`, where it and `next_action_reason` are null. `next_action_reason` is the first failed step on `failed`, the settlement's `reason` on `partial`, and `needs <kind>: <detail>` on `blocked`.

The steps: `pr`, when the settlement names a PR, holds when its repo and head are the `--pr` ones; one `receipt` step per cited id holds when the receipt verifies for the head ([receipt.md](receipt.md#verifying-a-receipt-against-a-pull-request)). A receipt is the `--receipt` file whose `id` is the cited id, else the one recorded in the scope (`proof.receipt`). Receipts a `partial` cites are checked the same way and recorded, but don't change its status.

## The settlement receipt

The id in the report names a settlement record, kept in the scope's store as a `settlement.record` event keyed by the id ([state.md](state.md#events)). `podio receipt show <id>` prints it; `--full` prints it instead of the one line.

- `record`: `1`. `id`: `r_` and the hex SHA-256 of the record without `id`, serialized as in [receipt.md](receipt.md#the-id).
- `task`, `outcome` (the agent's) and `status` (the report's).
- `executor`: `{id, model, trust}`; `trust` is `receipts`, or `review` ([below](#the-review-rule)) (RFC-4 §4).
- `repo`, `head` and `tree`: the PR head checked and its tree, null when it couldn't be read.
- `steps`: `{step, ok, problems, evidence}`, plus `receipt` on a receipt step. A receipt step's evidence is the receipt's `tree`, `command`, `exit_code`, `duration_ms` and `output_sha256`, or null when there was no receipt.
- `reason`: the report's `next_action_reason`.
- `settlement`: the settlement as given.

Settling the same settlement at the same head again gives the same id and keeps one record. Audits and cost are not on the record yet.

`podio task accept <id>` settles a review-approved task's drafted settlement at its delivered head with these same checks, and records a verified one exactly as `podio settle --pr` does; a settlement that doesn't verify there is not recorded ([task.md](task.md#accept)).

## The review rule

A task whose row in the scope's task table ([state.md](state.md#tasks-rfc-4-new)) has `rule: review`, or a settlement that cites a `review`, settles by the review rule (RFC-4 section 4): podio checks the review, not the work. `podio settle --pr` then adds two steps after the `pr` step and any receipt steps (receipts a review settlement cites are checked as usual):

- **`review`** (check 1, the review happened): the task's row settles by review; the settlement cites a review; `podio task collect` recorded one for this attempt's handle; its verdict is `approve`; the settlement's `reviewer` and `submission` are the recorded ones (the reviewer compared without case); and the chosen submission pins a pull request at the `--pr` repo and head. Evidence: the row's `handle`, the recorded `review`, and the `chosen` candidate.
- **`reviewer_floor`** (check 2, the reviewer met the floor): the row records the task's `class`; the class lets this reviewer review it alone (`any`, one of its `named` reviewers, or a `panel` with a quorum of 1); a record of this reviewer was read; and it meets the class's floor ([task.md](task.md#trust-floors)). A record the market couldn't be reached for fails with `floor_unknown`, not `reviewer_below_floor`. Evidence: the `class`, the `policy` and the `reviewer_trust` read.

Write the settlement from the draft `podio task collect` prints as `settlement` once the review approves: it cites the review in the form below, carries no `receipts` (a review settlement needs none, and a market submission id is not a receipt), and only its `summary` is left to fill.

A panel's review ([task.md](task.md#a-verifier-panel)), recorded with `panel` in place of `reviewer`, or a settlement citing `panel`, is checked as a panel's instead:

- **`review`**: as above, except that the settlement cites `panel`, and its members are exactly the recorded ones who agreed (compared without case and order): the members who have no entry on the work, rejected or not, and recommended the same winners with the same shares, at least the class's quorum of them. Their recommendation is the review: its verdict must be `approve`, one winner with the whole reward, whose submission pins a pull request at the `--pr` repo and head. Evidence: the row's `handle`, the recorded `review`, the recorded `panel` (every member's verdict, recommendation, whether it entered the work, and record), and the `chosen` candidate.
- **`reviewer_floor`**: the row records the task's `class`, the class is a `panel`, every member who agreed is one of its `reviewers`, they are at least its quorum, none entered the work, and each meets the class's floor on its record re-read now: `podio settle` asks the provider (`collect`) for the panel again. A member under the floor, without a record, or who entered the work fails with `reviewer_below_floor`; a panel whose records can't be re-read because the market couldn't be reached, or a member whose record the market couldn't be reached for, fails with `floor_unknown`; a re-read that fails otherwise fails with `reviewer_below_floor`. A member under the floor outranks an unread one. The agreement read now must also be the recorded one (the same members, verdict, submission and winners); otherwise the step fails and the panel is collected again. Evidence: the `class`, the `policy`, and each counted member's `recorded` entry and `reread` record.

Checks 3 and 4 (the payout matches the review; the merged head is the reviewed one) run when the payout is confirmed ([task.md](task.md#confirm)): confirm sends the payout only when the market's accept is the reviewed submission's (for a panel, only when the market's proposal names exactly the winners and shares the quorum agreed on), and only while GitHub still shows the reviewed head, and then files the Merge card pinned to that head ([task.md](task.md#the-merge-card)).

On the record, `executor.trust` is `review` and `reason_code` is the code of the step that failed first, when it declares one (RFC-6 section 3), else null: `reviewer_below_floor` for a reviewer the class doesn't allow, a missing or unusable record or a record under the floor; `floor_unknown` when the record couldn't be read because the market's stats read failed (a transport error or a 5xx after three tries, or a timeout); when it is the only failing step, settle records nothing, leaves the row's state as it was, prints the report (the full record with `--full`) with `recorded: false` and exits 1, so a later collect and settle can pass with no change to the task; `evaluator_not_named` when an evaluator other than the one the strategy names gave the verdict; and `head_moved` when the review chose another head. `next_action_reason` then starts with that code instead of the step's name. Numbers that aren't whole, such as ratings, are written in the record's evidence as their decimal text (`"4.25"`), because its id hashes integers only. A receipts settlement's record has no `reason_code` and is unchanged.

A task with no row, a settlement without a `review` for a task that settles by review, or a `review` for one that settles by receipts, fails the `review` step. A domain settles only its own tasks by review (another domain's is refused, exit 2). A `verified` or `failed` review settlement moves the row's `state` to match and records its `settlement` id and `reason_code`, only while the row's attempt, handle and chosen submission are still the ones checked; otherwise `podio settle` says the attempt changed, exits 1 and leaves the row alone. A `cancelled` row stays cancelled. Without `--pr`, `podio settle` refuses a settlement that cites a review and any task that settles by review.
