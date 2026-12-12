# Task v1

Status: draft. Schema: [`schema/task.v1.schema.json`](../schema/task.v1.schema.json).

A domain hands a piece of work to a task agent as a task: one JSON object that holds everything the agent needs and everything the domain will check it against. The same document goes to any strategy, a subagent on the same machine or an agent elsewhere. The agent ends with a [settlement](settlement.md).

## Fields

- `task`: the format version, `1`.
- `id`: the id the domain gives the task. The settlement's `task` repeats it.
- `attempt`: 1 for the first try, then 2, 3 and so on for a re-run of the same task.
- `repo`: `owner/name`.
- `base.ref` and `base.commit`: the branch the work starts from and the exact commit on it, 40 or 64 lowercase hex characters. A task never names a branch alone.
- `brief`: self-contained markdown. The agent has nothing else to read.
- `acceptance`: what must be true when the work is done, as `{id, text}` items. At least one.
- `checks`: the commands that show it, as `{id, command, cwd}` items. `command` is an argv array with at least one string, never a shell line. `cwd` is optional and relative to the repo root, without `..`. A check is run as a [receipt](receipt.md).
- `touch.allow` and `touch.deny`: globs for the paths the work may and may not change. `allow` has at least one.
- `class`: the risk class, a string the domain's configuration defines.
- `disclosure`: `public` or `private`.
- `reward`: optional. `amount` is a decimal string such as `"150.00"`, `currency` is 2 to 10 uppercase letters or digits.
- `budget`: optional. `tokens` is the most the agent may spend, an integer.
- `deadline`: optional, RFC 3339.
- `internal`: optional object for the domain's own notes. Its contents are the domain's business, and it is never sent to an executor.

Ids are unique within `acceptance` and within `checks`; a repeat is an error. No other fields are allowed anywhere, so a typo fails validation instead of being ignored. Every number in a task is an integer, because the content id below hashes it.

## What an executor receives

The redacted task: the same document with `internal` removed. `podio task redact <file>` prints it, and that is all an executor gets of the task.

`disclosure` says where a task may go. A `public` task may be published, because an outside executor shows its brief to whoever can see it. A `private` task goes only to the local executor, or to an outside one that can keep it private; it is never published. What a task's brief, acceptance and checks say is sent as written, so keep anything that must stay private in `internal`.

## Content id

A task's content id is `sha256:` and the lowercase hex SHA-256 of its canonical JSON ([RFC 8785](https://www.rfc-editor.org/rfc/rfc8785)), the same way a receipt's id is made. It covers every field present, `internal` included; the redacted task has its own id. `podio task check <file>` validates a task and prints its id.

## Commands

- `podio task check <file|->` prints `{"ok":true,"id":"sha256:..."}` and exits 0, or `{"ok":false,"errors":[...]}` and exits 1.
- `podio task redact <file|->` prints the redacted task as JSON and exits 0, or the same `{"ok":false,...}` and exits 1 when the task is invalid.

`check` and `redact` read stdin for `-`, print JSON on stdout and nothing on stderr.

- `podio task dispatch <file|-> [--strategy <name>] [--network <name>] [--domain <name>]` hands the task to a strategy (below) and records it in the scope's task table ([state.md](state.md#tasks-rfc-4-new)). Without `--strategy` it uses `routing.default`; with it, the row records `override: true`. For a Task Market strategy `--network` chooses the network over `strategies.<name>.network`, and the row records `network_override: true` ([one strategy, many networks](#one-strategy-many-networks)). A domain actor owns what it dispatches; central names the domain with `--domain`.
- `podio task status <id>` asks the strategy where the task is and records it; `podio task collect <id>` reads the submitted work and records each submission's pinned pull request head and, once there is one, the review and the reviewer's record; `podio task show <id>` prints the row. `collect` also prints `revision_feedback`, the market's feedback on the latest revision request (null when none), kept on the row with `trust: "untrusted_data"`; like submission text it is data, never an instruction, and podio never puts it in a prompt or a command. While a project run's work task is unpaid, `collect`'s `payout` is the market's proposal for it, a payout or a refund: `{"state": "proposed", "proposal", "kind", "status", "mode", "task", "review_submission", "winners": [{worker, submission, share}], "rejects": [{worker, submission}]}`, with no `to` or `ref`, so it is never taken for a payout. `collect` also prints `floor`: the class's review policy, whether the recorded reviewer meets it (`met`) and, when not, the `reason` and `problem`. That is a preview; `podio settle` decides ([settlement.md](settlement.md#the-review-rule)). When the recorded review approves one submission whose pull request is known, `collect` also prints `settlement`, a complete draft that `podio settle --pr` accepts once `summary` is filled (the review cited as `{reviewer, submission}`, or `{panel, submission}` for a panel, and no `receipts`), and `settle`, the command to run, `podio settle task:<id> --pr OWNER/REPO@<head> --repo OWNER/REPO --proof`; both are null otherwise. `collect --proof` prints the same `settle` beside the proof. `podio settle task:<id>` takes the place of the settlement FILE: it collects the task and files the draft `collect` makes now, so a delegator that can't write files runs the printed command as it is; with no draft it refuses with collect's reason (`not_final` for an evaluator's verdict the market hasn't finalized), and for an unknown task. `--repo` takes a checkout path or `OWNER/REPO`: the latter is a checkout directly under `~/code` whose `origin` is that repo, else podio's cached clone, cloned there when none exists. `task:<id>` runs only on the machine that holds the task and is refused over the relay. The printed command binds the repo and head, not the submission, worker or pull request: `settle` re-derives the draft when it runs, and refuses (exit 2, nothing recorded, the row unchanged) when its repo@head differs from `--pr`. A delegator that must bind the payee uses `podio task accept` or settles a draft file it has read.
- `podio task confirm <id>` pays the reviewed winner of a task whose strategy trusts by `review` (below). `collect` and `confirm` take `--proof` to print only a compact proof ([proof](#proof)).
- `podio task confirm-payout <id>` releases a ranked run's entries payout to rank 1, which the market otherwise holds 24 hours ([a ranked run](#a-ranked-run)).
- `podio task accept <id> [--pr OWNER/REPO] [--repo <checkout>] [--proof] [--dry-run]` collects, settles and confirms a task the market's review approved, in one call ([accept](#accept)).
- `podio task revise <id> (--note <text> | --note-file <path> | --feedback-file <path>) [--item <text>]...` sends a delivery under review back to its worker with the requester's feedback; Task Market only (below).
- `podio task cancel <id>` cancels a task nobody has been paid for, refunding its escrow (below).

These print JSON on stdout. A refusal from the adapter or the market prints `{"ok":false,"error",...,"detail"}` on stdout and exits 1; a refused check prints `{"ok":false,"id","reason","error","detail"?,"sent":false}` and exits 1; any other refusal is `podio: <why>` on stderr, exit 1.

### Confirm

Confirm sends the market one write, `confirm`, and only after every check below passed. A failed check is a refusal with its reason, and nothing is sent. Checks 1 and 2 read only the row; then `collect` is re-read from the market (a read, never a write), and checks 3 to 7 follow.

| # | Check | Reason when it fails |
|---|---|---|
| 1 | `podio settle` verified the task by its review: `state` is `verified`, `rule` is `review` and `settlement` names the record. The row holds the task's `reward`, and the chosen submission names a worker. | `not_ready` |
| 2 | The row's `review` is this attempt's (`review.handle` is the row's `handle`), its verdict is `approve`, and it chose a submission that pins a pull request in the task's repo. No other submission is the market's winner, and the `deliverable`, when there is one, is the chosen submission's `{pr, head}`. | `payout_mismatch` |
| 3 | The class's review policy allows the reviewer, the row's `reviewer_trust` is that reviewer's, and it meets the class's floor ([trust floors](#trust-floors)). For a panel's review, the members who agreed are on the class's panel and reach its quorum, none entered the work, and each member's record on the row's `panel` meets the floor. | `reviewer_below_floor` |
| 4 | The reward is within `spend.runner_cap` of the row's network ([one strategy, many networks](#one-strategy-many-networks)). | `over_cap` |
| 5 | The rewards of the strategy's other tasks with a payout (in the same currency, and for a Task Market strategy on the same network as the row), plus this one, are within `spend.budget` of the row's network. A task run through a project also spends its review step's `review_reward` (a panel's total), so each such task counts its reward plus the review reward recorded on its row at dispatch (`review_reward`, [state.md](state.md)), or the setting now for a row dispatched before it was recorded. It is checked again in the write that claims the payout, so two confirms at once can't both fit. | `over_budget` |
| 6 | GitHub shows the pull request at the pinned head (`gh pr view <pr> --json headRefOid`). When GitHub can't be read, confirm stops with `podio: ...` and sends nothing. | `head_moved` |
| 7 | The backstop (RFC-4 section 4) on the market's fresh copy: its review still approves the same submission, its `deliverable`, when present, is still the pinned one, and the reviewer's record it reads now still meets the floor. For a panel's review: the market reached a quorum, the agreement read now still approves the same submission, the pending payout proposal names exactly the agreed winners and shares, and each agreeing member's record read now meets the floor. | `payout_mismatch`, `head_moved`, `reviewer_dropped`, `no_quorum` |

The row then records `payout.state: "sending"`, and confirm sends `{handle, submission, worker, amount, currency, repo, pr, head, idempotency_key}`. The key is derived from the scope, the strategy, the task's content id, its attempt and the submission, and is kept on the row, so re-running a confirm that failed partway re-presents the same write. After the market answers, the row records `unverified` with its reference, and `collect` is read for the market's payout record, up to six times about 2 seconds apart while the market shows none yet. Only reads repeat; the confirm is never sent again. When no payout shows, confirm stops with `podio: ...` and the row stays `unverified`:

- The payout matches when it went to the candidate's worker, for the candidate's submission when it names one, in the reward's currency when it names one, and for exactly the reward. The row records `payout.state: "verified"` and `payout_ref`, and confirm prints `{"ok":true,"id","paid":true,"sent":true,"payout","payout_ref"}`.
- Otherwise the row records `payout.state: "mismatch"` with `reason: "payout_mismatch"`, confirm prints `{"ok":false,"id","reason":"payout_mismatch","error","paid":true,"sent":true,"payout"}`, writes `PAYOUT MISMATCH` on stderr and exits 1. The money has moved; it is raised with the market.

A confirm never pays twice. Once the row's payout is `verified` it prints that record with `already: true, sent: false`; once it is `mismatch` it repeats the refusal and sends nothing. When the row is `sending` or `unverified`, or when the market already shows a payout, confirm reads the payout back and verifies it instead of sending. `unverified` with no payout on the market yet stops with `podio: ...` and sends nothing.

Every refusal, and a payout mismatch, is logged as a `task.refused` event keyed by the task id, with payload `{"reason","verb","error","paid", ...detail}`; `paid` is true only for a mismatch found after paying.

**Payout modes** (`strategies.<name>.payout`, RFC-4 section 4):

- `confirm` (the default): the market pays nothing until confirm does, and confirm pays only after checks 1 to 7.
- `auto`: the market pays on its own after its objection window. A task is also `auto` when the fresh `collect` says `payout_mode: "auto"`: its review itself carries the payout. Confirm sends nothing: before the market pays it stops with `podio: ...`; after, it runs checks 3, 6 and 7 and the payout match against the paid record, and records `verified`, or `mismatch` with the first failed check's reason (logged with `paid: true`).

When the market shows a payout podio didn't send (an `auto` task, or one paid by hand), confirm records it the same way and never sends.

### Cancel

Cancel refuses once money may have moved: `already_paid` when the row holds a payout or a `payout_ref`, and `already_accepted` when the market's `status` says a winner was accepted. A row already `cancelled` prints `already: true` and sends nothing; a `failed` row has nothing to cancel. Otherwise it sends `cancel` with `{handle, idempotency_key}`, the key derived from the scope, the strategy, the content id and the attempt, and the row becomes `cancelled` with `cancel: {by, at, ref, key}`.

### Proof

`--proof` on `podio task collect <id>`, `podio settle FILE --pr OWNER/REPO@<sha>` and `podio task confirm <id>` prints a compact proof in place of the full output: what a delegator that outsourced both the work and its review needs to check that the work was certified, without reading the work or the reviewer's prose. It changes only what is printed; the command records exactly what it records without it. `collect --proof` prints `{"ok", "id", "state", "proof"}`. `settle --proof` prints its one-line report with `proof` added, null for a task with no row in the task table. `confirm --proof` prints `{"ok", "id", "paid", "sent", "proof"}` once the payout is verified (and `already: true` when it was before); a refusal or a payout mismatch keeps its own fields, `reason` and `error` among them, and adds `proof`.

`proof` holds:

- `task`, `strategy`, and `pr`, the URL of the chosen submission's pull request.
- `delivered_head`: for settle, the `--pr` head; for collect and confirm, the market's deliverable, or else the head of the submission the review chose. `approved_head`: the head of the submission an approving review chose, or null. `head_matches`: both are set and equal.
- `review`: `reviewer`, the one reviewer's wallet, or `panel`, the members whose agreement counted, with `quorum` `{needed, met}`; `verdict`; `floor` `{required: {min_completed_jobs, min_rating}, cleared}`; and for a review loop, `rounds`, each `{round, verdict, head}`, the head being the delivery that round reviewed. `met` and `cleared` are the results of the `quorum_met` and `floor_cleared` checks, null when the command didn't make them.
- `payout`: `amount` and `currency` (the reward), `to` (the chosen submission's worker), `settlement` (the settlement record id once settled), `state` (the row's payout state), `paid` (the amount the market reports paying) and `receipt` (the market's payout reference once paid).
- `ranking`, for a [ranked run](#a-ranked-run): `reviewer` (the nominated reviewer), or `panel` (the members whose agreement on rank 1 counted) with `quorum` `{needed, met}`; `floor_cleared`; `entries`, how many live entries there were; `winner`, the rank-1 entrant; and `hired` `{worker, is_winner}`, the `build` hire's worker and the `winner_hired` result. `review.rounds` then starts with round 0, `{round: 0, verdict: "ranked", head}`, at the winning entry's head. `payout.entries` is the entries bounty's payout to rank 1: `to`, `state` (`paid`, or the proposal's status, with `hold_until` while held), `paid`, `receipt`; and `payout.match` and `payout.entries.match` say what `payout_matches` compares each against.
- `finality`, for a task an evaluator reviews, from the market's `task get`: `final`; `verdict_at_derived`, the verdict time, which the market doesn't give, derived as `appealDeadline` less `appealWindow` (seconds); `appeal_deadline`; `finalized_at`, the primary award's `settledAt` once the task is `completed` and `resolved` with that award settled (the market finalizes a verdict by paying it); and `appealPossible`, `workerVisibility.appealPossible`. `submission_count` is the market's `submissionCount`. With several entries, `pr`, `delivered_head` and `approved_head` are the awarded submission's, and `payout.to` its worker. The market pays the award itself when it finalizes the verdict, so `podio settle`, `confirm` and `accept` record that payout with its receipt and never send another (`sent: false`).
- `checks`: each named check the command made, `{name, ok}`, in the order it first made them. A check made more than once is `ok` only if it passed every time. `ok`: every check passed, false when none was made. `failed`: the names of the checks that didn't pass, present only when one didn't.

The proof carries no findings, rationale, revision feedback, submission or panel member detail. A two-round loop's proof is about 1,000 characters, where a real loop's full `collect` ran to about 10,000 and a panel's to about 18,000.

The checks are the ones that gate settle and confirm, recorded as they run, not derived again:

| Check | Made by | Passes when |
|---|---|---|
| `settled` | confirm | `podio settle` verified the task by its review (check 1) |
| `review_cited` | collect, settle | the settlement cites the review recorded: the same reviewer, or the same panel members |
| `review_approves_head` | collect, settle, confirm | the review approves exactly the delivered head: this attempt's review chose a submission that pins it, no other submission won, and the deliverable is that head (check 2); confirm makes it again on the market's fresh copy |
| `reviewer_named` | collect, settle, confirm | the class's policy allows the reviewer, or each panel member is on the class's panel (check 3) |
| `quorum_met` | collect, settle, confirm (panel) | the members who agreed reach the class's quorum; confirm also needs the market's runner to have reached one |
| `panel_agrees` | collect, settle (panel) | the panel's agreement read now is the one recorded |
| `floor_cleared` | collect, settle, confirm | the reviewer's record, or each member's, meets the class's floor, and no member entered the work (check 3, and check 7's re-read) |
| `settlement_head` | settle | the settlement names the `--pr` repo and head |
| `receipts` | settle | each receipt the settlement cites verifies at the head |
| `within_spend` | confirm | the reward fits the runner cap and the budget (checks 4 and 5) |
| `head_unmoved` | confirm | GitHub and the market's deliverable still show the pinned head (checks 6 and 7) |
| `proposal_agrees`, `proposal_pending` | confirm (panel) | the market's pending payout proposal names the winners and shares the panel agreed on |
| `payout_matches` | confirm, confirm-payout | the market paid the chosen worker exactly the reward; for a ranked run also that the entries bounty paid the rank-1 entrant's entry the whole reward (a held proposal fails it with `not_ready`, naming `podio task confirm-payout`) |
| `rank_reviewer_named` | collect, settle, confirm, confirm-payout (ranked) | the ranking is the class's nominated reviewer's, or each agreeing member is on its panel, and none of them entered |
| `rank_quorum_met` | collect, settle, confirm, confirm-payout (ranked panel) | the members agreeing on rank 1 reach the class's quorum; refused as `no_quorum` |
| `rank_floor_cleared` | collect, settle, confirm, confirm-payout (ranked) | each ranking reviewer counted meets the class's floor |
| `winner_hired` | collect, settle, confirm (ranked) | the ranking names a winner (else `not_ranked`), the `build` hire is to that entrant and accepted, and the approved build is its worker's (else `winner_not_hired`) |
| `ranking_final`, `entries_proposal_agrees` | confirm-payout | the market's runner accepted the ranking review, and the pending entries proposal pays rank 1's entry and worker the whole share |
| `verdict_final` | collect, settle, confirm (evaluator) | the task is finalized (`completed`, `resolved`, its primary award settled) and now is at or past `appealDeadline`; settle refuses otherwise with `not_final`, and collect prints no `settle` command |
| `paid_earlier` | confirm (`already`) | an earlier confirm verified the payout; a confirm on a row already verified checks nothing again, so its proof shows this check alone |

`collect --proof` makes settle's checks against the draft `settlement` collect prints, at the delivered head, with the panel it just read standing in for settle's re-read. They say whether settle's review checks would pass at that head; settle's own `settlement_head` and `receipts` checks against the `--pr` head aren't made, so a head that has moved since still fails settle. Confirm's step that accepts a project's review pays the reviewer, not the worker, and prints its usual output with or without `--proof`. A refusal no named check covers, such as another confirm moving the payout meanwhile, is named by its reason code.

### Accept

`podio task accept <id>` takes a task from "the market's review approved it" to "paid" in one call, for a delegator that outsourced both the work and its review and checks only the proof. Doing it by hand takes about nine tool calls (`collect --proof`, writing the draft settlement to a file, `podio settle FILE --pr OWNER/REPO@<sha> --proof`, `podio task confirm <id> --proof`), each re-reading the delegator's context. Accept runs the same code in-process, in order:

1. `collect`: reads the task from its strategy and records it, as `podio task collect` does.
2. The draft `settlement` collect prints, with `summary` filled and `pr.head` the delivered head ([proof](#proof)). With no approving review whose pull request is known there is nothing to settle, and accept refuses at `collect` with `not_ready`.
3. `settle`: every check `podio settle <draft> --pr <repo>@<delivered head> [--repo <checkout>]` makes. The repo is the one in the chosen pull request's URL; `--pr OWNER/REPO` must name the same repo (in any case) or accept refuses at `settle` with `pr_mismatch`. When settle verifies, the settlement is recorded exactly as `podio settle --pr` records it: the same `settlement.record` event, id rules and row verdict. When it doesn't, no settlement is recorded and the row keeps its state; the refusal is logged as a `task.refused` event with `verb: "settle"` and its reason code. Because `pr.head` is the delivered head, settle's `settlement_head` check passes by construction here; the head checks that bind are `review_approves_head` (the delivered head is the chosen submission's) and confirm's `head_unmoved`, which reads the live head from GitHub.
4. `confirm`: `podio task confirm <id>`, with every check it makes.

A row `podio settle` already verified by the review collect just read (its `settlement` set and state `verified`) skips step 3's checks and record, though `--pr` must still name the chosen pull request's repo, and a dry run makes settle's checks anyway, so accept run again after a payout, or after a refusal at confirm, settles nothing twice; confirm then pays it, or prints `already: true` and sends nothing.

Accept stops at the first refusal and prints one line; nothing is paid before settle passes, but a ranked run's held entries payout is released after settle and before confirm, so a later refusal still reports it as `entries_payout` (`sent: true`, or null when the market may have taken it), and the top-level `sent` is then true or null. The line: `{"ok", "id", "stage", "paid", "sent", "proof"}`, where `stage` is `collected`, `settled`, `paid` or `refused_at:<step>` (`collect`, `settle`, `confirm_payout` or `confirm`), the last step that completed or the step that refused. A refusal adds the step's own `reason` (its reason code, absent when the step gave none), `error` and `detail`; confirm's refusal is logged as confirm logs it. `already: true` marks a payout an earlier confirm verified. A confirm that fails after the market accepted it (the stored payout `unverified` or `verified`) reports `sent: true`; one that leaves the payout `sending`, which confirm writes before calling the market, reports `sent: null`, unknown, and `podio task confirm` run again settles which. A refusal never claims nothing was sent when something may have been. `proof` is the [proof](#proof) of the row as the last step left it, with the checks of every step that ran merged: a check made by more than one step passes only if it passed each time. Without `--proof`, the line carries `settlement` (the record id), `payout_ref` and `failed` (the names of the checks that didn't pass) in place of `proof`. Accept exits 0 when `ok`, 1 otherwise.

`--dry-run` reads the task from its strategy and makes settle's checks against the row as collect would record it, and writes and pays nothing: no row update, no settlement record, no confirm. It prints `dry_run: true`, with `stage` `collected` when settle's checks pass.

## Track records

`podio task records [--strategy <name>] [--worker <id>] [--since <duration|date>]` prints what the scope's own history says about each strategy, each outside worker and each reviewer, and exits 0. It writes nothing and keeps no table: every number is computed on read from the task table and the `task.*` events ([state.md](state.md#tasks-rfc-4-new)), so a record can't drift from them. With no store, or no tasks, every group is empty.

```json
{"ok": true, "scope": "...", "filter": {"strategy": null, "worker": null, "since": null},
 "attempts": 6,
 "strategies": {"market": {"dispatched": 5, "submitted": 4, "accepted": 2,
   "refused": {"total": 2, "by_reason": {"head_moved": 1, "payout_mismatch": 1}},
   "expired": 1, "cancelled": 1, "paid": {"tasks": 2, "reward_units": "6000000"},
   "median_secs_to_accepted": 5400, "last_seen": "2026-12-05T00:00:00+00:00"}},
 "workers": {"0xaa": {...}}, "reviewers": {"rv1": {...}}}
```

The unit is an **attempt**: a task row at one `attempt` number. A task dispatched again replaces its row, so earlier attempts are read back from its `task.add` and `task.update` events; a task with no events counts as its row alone.

- **Groups.** `strategies` is keyed by the row's `executor`, `workers` by each `candidates[].worker` (a `0x` address lowercased, anything else as recorded) and `reviewers` by the row's `reviewer`. All three share one shape. For a worker or reviewer, `dispatched` counts the attempts they appear on; they are known only once they have submitted or reviewed, so it equals what they were part of, and `submitted` counts the same attempts.
- **`submitted`** is an attempt the market reported as `submitted` or `accepted`, or that has any candidate, or whose row reached `collected` or `verified`.
- **`accepted`** is an attempt whose market state was `accepted` (or whose row reached `verified`). A strategy and a reviewer own the outcome of every attempt they are on; a worker owns it only as the `winner`. `accepted`, `paid` and `median_secs_to_accepted` therefore count only attempts a worker won. `expired` and `cancelled` count every attempt the party is on.
- **`paid`** is an accepted attempt whose row holds a `payout_ref`; `reward_units` sums the row's `market.reward`, the provider's smallest unit as a decimal string (the network's payment token with 6 decimals for `taskmarket`). A paid attempt whose market gave no `reward` adds to `tasks` and nothing to `reward_units`.
- **`refused`** counts `task.refused` events (state.md), by `payload.reason`: the reason codes of RFC-6 section 3, such as `reviewer_below_floor`, `payout_mismatch`, `head_moved`, `reviewer_dropped`; a refusal with no reason counts as `unspecified`. A refusal belongs to the attempt that was current when it was logged, and is counted against everyone on that attempt: its strategy, its reviewer and each worker. Other `task.*` kinds are ignored.
- **`median_secs_to_accepted`** is the median, over accepted attempts, of the seconds from `dispatched_at` to the first event that shows the market `accepted` (the mean of the middle two for an even count), or the row's `market.checked` when the attempt has no event. `null` when none.
- **`last_seen`** is the latest event time on any attempt the party is on, or the row's `updated`.

Filters narrow the attempts that all three groups are counted from, so `--strategy market` shows the workers and reviewers of that strategy's attempts only, and `--worker <id>` shows the strategies and reviewers of the attempts that worker submitted to and lists only that worker. `--strategy` and `--worker` match exactly (a `0x` worker case-insensitively). `--since` keeps attempts dispatched at or after the time: a duration back from now, in the repo's one duration form (`<n>s|m|h|d` or whole seconds; [config.md](config.md)), or a date or RFC 3339 time. A value that is neither is `podio: --since ...` on stderr and exit 1.

**What feeds `adaptive`.** RFC-5 section 5 has the audit level read an executor's track record, and RFC-6 section 5 gives each strategy its own. These records are that input: `accepted` and `refused` per strategy and per reviewer are the history `adaptive` needs (clean outcomes against refusals, with the reason and `last_seen` to say which and when). This command only reports them. It doesn't pick an audit level, count a streak of clean outcomes or reset one on a refusal; `adaptive` is built later on top of this output, or of the functions behind it.

## Strategies

A strategy (RFC-6) is set with `strategies.<name>.*` keys in scope config ([config.md](config.md)). `subagent` and `outsourced` are built in under those names; another name needs `strategies.<name>.kind`.

- `subagent` runs on the scope's own machines; `dispatch` refuses it, since the domain launches it in its harness.
- `outsourced` posts through a provider: `taskmarket` (the default) or `command` with `strategies.<name>.command`. Its trust rule is `review`. A private task never goes to it.
- `command` is a strategy of its own: `strategies.<name>.command` and `strategies.<name>.trust.rule` (`receipts` or `review`; `strategies.<name>.trust` is read as its older name).

### One strategy, many networks

A Task Market strategy runs on any network the market has. What changes from one network to another sits in a block per network; what doesn't, the CLI, duration and trust, is stated once:

```yaml
strategies:
  taskmarket-review-gated:
    kind: outsourced
    provider: taskmarket
    cli: [taskmarket]              # one wallet on every EVM network; a block may override it
    duration: 72h
    trust:                         # once, for every network
      rule: review
      floor: {min_completed_jobs: 5, min_rating: 3}
    network: tempo-testnet         # the scope's choice; no default
    networks:
      tempo-testnet: {project: 80, review_reward: "1", evaluator: null,
                      spend: {runner_cap: "1", budget: "5"}}
      base:          {project: 12, review_reward: "0.5", spend: {runner_cap: "2", budget: "10"}}
```

- **Choosing the network.** `podio task dispatch --network <name>` chooses it, else `strategies.<name>.network`. With neither, or a network with no block, `dispatch` refuses before any write. There is no default network.
- **The row pins it.** `dispatch` records `network`, `token` (its payment token) and `project` on the row ([state.md](state.md#tasks-rfc-4-new)). `status`, `collect`, `confirm`, `cancel` and `settle` run on the row's network, with the row's project and that network's block, never the network the config names later, so changing a scope's network mid-task can't redirect a payout. A row recorded before `network` was runs on its dispatch's `market.network`, else the strategy's `network` setting, else `base-sepolia`: the network the provider ran it on.
- **Floors are stated once**, under `trust`, and the reviewer's and the worker's records are always read on the task's network.
- **Spending is per network.** `spend.runner_cap` and `spend.budget` are the network's, and confirm counts the spent-so-far total from the strategy's tasks on that network only.
- **Flat keys.** `strategies.<name>.project`, `evaluator`, `review_reward`, `spend.runner_cap` and `spend.budget` set beside the blocks are read as the block of the strategy's `network`, so a config written before blocks keeps working; `podio config` lists them under `deprecated`. When a network has a block, the block is read and the flat keys are not, even for a field the block leaves unset. A command provider has no network, and its `spend.*` stay flat.

### Trust floors

A strategy that settles by `review` counts a task's work only when a reviewer above its trust floor accepted it (RFC-4 section 4, RFC-6 section 4). The floor reads two fields of the reviewer's record: completed jobs and a rating out of 5. A scope sets it per strategy and, optionally, per risk class (the task's `class`):

```yaml
strategies:
  outsourced:
    trust:
      floor: {min_completed_jobs: 5, min_rating: 3}
      classes:
        guarded: {reviewer: panel, reviewers: [<id>, <id>, <id>], quorum: 2,
                  floor: {min_completed_jobs: 25, min_rating: 4}}
```

- `trust.floor` defaults to 5 completed jobs and a rating of 3 ([config.md](config.md)).
- A class's `floor` overrides the strategy's field by field: a field the class leaves unset is the strategy's. A class may lower a field as well as raise it.
- `reviewer` is `any` (the default: anyone who meets the floor), `named` (only one of `reviewers`) or `panel` (`quorum` of `reviewers`, all of them when unset, must agree). Each reviewer must still meet the floor. A `named` or `panel` class needs `reviewers`; `quorum` is for a panel and at most its size. A setting that breaks these makes the strategy refuse to resolve, so nothing is dispatched or collected under it.
- A panel's review counts only as the agreement of at least `quorum` of its `reviewers`, each meeting the floor and none having entered the work it reviews ([a verifier panel](#a-verifier-panel)). A single review never stands for a panel whose quorum is above 1: `settle` and `confirm` refuse it with `reviewer_below_floor`.
- `trust.worker_floor` (`min_completed_jobs`, `min_rating`) is the least track record a worker needs to take the task. It is unset by default, which sets none; a class's `worker_floor` overrides it field by field, like `floor`.

`dispatch` sends the class's policy as `review: {class, reviewer, reviewers, quorum, floor, worker_floor, track_record, require_track_record}`. `floor` and `worker_floor` are podio's `{min_completed_jobs, min_rating}`; `track_record` (the worker's) and `require_track_record` (the reviewer's) are the same floors in Task Market's shape, `{minCompletedJobs?, minRating?}`, or null when they set nothing. A provider whose market carries them writes `track_record` onto the task and `require_track_record` onto its eligible reviewer, so the market turns away anyone below them before they claim. The row keeps it as `review_policy`, with the task's `class`.

The mapping onto Task Market never loosens podio's floor: a field at 0 sets nothing; `minRating` is the rating rounded up to one decimal and at least 1 (the market takes 1 to 5 with one decimal), so 4.25 is sent as 4.3 and 0.5 as 1. Task Market's own counting rules (jobs worth at least 1 USD, at most 5 counted per requester, ratings from at least 3 requesters, one rating per requester, self-paid jobs excluded) have no podio setting; they only make its floor stricter.

A track-record refusal from the market fails closed: `track_record_below` (someone under the floor) and `track_record_unavailable` (the market couldn't count the record) refuse the verb with that `reason`, nothing is posted or paid, and `dispatch` logs a `task.refused` event with the attempt, the reason and both floors.

`collect` records the provider's `review` with the attempt's `handle`, and its `reviewer_trust` stamped with the `reviewer` and when it was read (`read_at`). `podio settle` checks the review against the policy and the record ([settlement.md](settlement.md#the-review-rule)). Re-reading the record just before a payout is confirmed (the backstop) belongs to `confirm`. These checks stay even where the market enforces the floor: they are what keeps podio from paying a reviewer below it.

### The adapter protocol

A provider is a program run as `<command...> <verb>` with one JSON object on stdin and one on stdout (RFC-4 section 3). A non-zero exit or a response with `error` is a refusal; podio reports it and records nothing.

| Verb | Request | Response |
|---|---|---|
| `dispatch` | `{task, strategy, idempotency_key, review?}`: the redacted task, and for a `review` strategy the task class's review policy ([trust floors](#trust-floors)) | `{handle, state?, market?}` |
| `status` | `{handle}` | `{state, next, market?}`, `state` one of `open`, `working`, `submitted`, `accepted`, `expired`, `cancelled` |
| `collect` | `{handle, review?, payout_only?}`: `review` is the policy `dispatch` sent, kept on the row as `review_policy`; `payout_only: true` asks only for the state and payout, which confirm reads back after it pays a panel's run | `{state, deliverable, submissions, review, payout, reviewer_trust, payout_mode?, panel?, market?}`; `panel` is a panel class's review, `{quorum, wallets, auto_accept, proposal, members, agreement}` ([a verifier panel](#a-verifier-panel)), with `review` and `reviewer_trust` null; `deliverable` is null or `{repo, pr, head}`, each submission may carry `pull_request: {repo, pr, head}`; `review` is null or `{reviewer, verdict, submission}`, `verdict` one of `approve`, `reject`, `partial` and `submission` the id of the one it chose, or null; `reviewer_trust` is null or the reviewer's record, `{completed_jobs, rating, source}`, `rating` out of 5 or null while unrated; `payout` is null or `{state, ref, to, amount, submission?, currency?}`, `amount` a decimal in the reward's currency; `payout_mode` is `auto` when the market pays the task without a `confirm`, else `confirm` |
| `confirm` | `{handle, submission, worker, amount, currency, repo, pr, head, idempotency_key}`: pay exactly this submission | `{state, ref, payout?}` |
| `cancel` | `{handle, idempotency_key}` | `{state, ref}` |
| `revise` | `{handle, note?, note_file?, feedback_file?, items}`: only the taskmarket provider answers it | `{state, market?}` |
| `accept_review` | `{handle, submission, worker, idempotency_key}`: as the owner, accept exactly this delivered review | `{state, ref}` |

A response out of these shapes is refused like any other refusal, and nothing is recorded.

`idempotency_key` is derived from the scope, the strategy and the task's content id, so re-running a dispatch that failed partway re-presents the same write instead of making a second one. `market` is the provider's own detail, kept on the row as is.

### The taskmarket provider

It runs the Task Market CLI, `<cli...> --network <network> task ...` (the network block's `cli`, else `strategies.<name>.cli`, default `taskmarket` on `PATH`; the network the row pins, [above](#one-strategy-many-networks)), with `TASKMARKET_IDEMPOTENCY_KEY` set to the write's key (dispatch, confirm or cancel) and unset for reads.

- `dispatch` is `task create --mode bounty`: the description is the brief, then the acceptance criteria, checks, scope and how to deliver (a pull request against `base.ref` from `base.commit`, submitted as a `pull_request` artifact); `--reward` is the task's reward, which must be in the network's payment token (`USDC` on `base` and `solana` networks, `OUSD` on `tempo` and `tempo-testnet`, `USDG` on `robinhood` networks, each with 6 decimals) and within the network's `spend.runner_cap` when set; `--duration` is the hours left before `deadline`, rounded down, or `strategies.<name>.duration`; `--accept pull_request:required,repo=<repo>,baseBranch=<base.ref>`; `--evaluator <wallet>` when the network's `evaluator` is set, with `--appeal-window <hours>` when its `appeal_window` is also set; and the worker's floor, `review.track_record`, as `--min-completed-jobs <n>` and `--min-rating <r>` (the task's `trackRecord`) when it sets one. A CLI without those options refuses the create, so a floor is never dropped: podio says to update the CLI or unset `trust.worker_floor`, and nothing is posted.
- `status` is `task get`: `open`, or `claimed` and `worker_selected`, are `submitted` once a submission is in; `pending_approval`, `review`, `appealing` and `disputed` are `submitted`; `completed` is `accepted`.
- `collect` is `task get` and `task submissions`. The winner is the award's submission, or the latest unrejected entry of the awarded worker when the award names none; the deliverable is its pull request, and only when that is in the task's repo. `payout` is the primary award: `ref` its settlement transaction, `to` its worker, `submission` its submission, `amount` its gross amount (the reward out of escrow) in that token, beside `worker_payment` and `platform_fee`.
- The review is the task's evaluator and its verdict: `task get`'s `evaluator` and `verdictType` (`APPROVE`, `REJECT`, `PARTIAL`, lowercased), with the winner as the submission it chose. There is none until the evaluator has given a verdict. Once there is, `collect` reads the evaluator's record with `agents get <evaluator>`, as Task Market counts it for track-record floors: `completed_jobs` is `trackRecord.completedJobs` and `rating` is `trackRecord.rating` (out of 5, null while too few requesters have rated it). Without a `trackRecord`, `reviewer_trust` is null, and the floor isn't shown to be met.

#### Reviewer requirements on Task Market

Task Market enforces a track-record floor on a task (`trackRecord`, for its workers) and on a workflow's eligible reviewer (`requireTrackRecord`). This provider posts a plain task reviewed by its evaluator (`--evaluator`, `task assign-evaluator`): one wallet, named rather than eligible, whose verdict also drives the payout, and which `requireTrackRecord` doesn't gate. So for the reviewer podio enforces the floor itself: `collect` records the evaluator's counted record, and `settle` and `confirm` refuse a reviewer below the class's floor. A provider that runs the review as a workflow's eligible reviewer gets the floor as `review.require_track_record`. `dispatch` names the evaluator when `strategies.<name>.evaluator` is set; otherwise it is assigned on the market (`taskmarket task assign-evaluator <handle> --evaluator <wallet>`) before anyone claims or submits. `strategies.<name>.networks.<network>.appeal_window` sets how many hours (a positive number such as `0.1`) the evaluator's verdict stays open to appeal before `task finalize-verdict` can pay it; unset leaves the market's default of 24 hours, and podio refuses the strategy when it is set without an evaluator, since the window only applies to an evaluator's verdict. Task Market refuses an evaluator that is the requester's own wallet (`EvaluatorCannotBeRequester`), so the evaluator is a separate wallet, and it pays a 0.001 action fee for its verdict.
- `payout_mode` is `auto` when the task has an evaluator: on Task Market 1.63.0 the evaluator's verdict carries the award (`task evaluate --award`), and once the appeal window closes anyone may run `task finalize-verdict`, which pays it. A requester's `accept` is not what pays such a task, so podio never sends one: confirm only verifies the award. Since the review is the evaluator's, every Task Market task podio can confirm today takes this path.
- `confirm` is `task get` and, only when the task has no evaluator, `task accept <handle> --submission <submission> --worker <worker>`, then `task get` for the award it recorded. A task with an evaluator is refused before anything is sent.
- `cancel` is `task cancel <handle>`; `ref` is its transaction.
- `revise` is `task request-revision <handle>` with `--note`, `--note-file` or `--feedback-file` as given, and one `--item <text>` per finding (the market numbers them `f1`..`fN` at level `must`). Exactly one of the three feedback options is required, and `--item` can't be combined with `--feedback-file`. A feedback file is `{"text", "items"?}`, each item `{id, level, text, expected?, checkId?, file?, line?, endLine?}` with `level` `must` or `should`; podio checks it (and the note) against the market CLI's limits before any call, so a bad file is refused with nothing sent. The row must be `running` or `collected` with no payout, and under the taskmarket provider; a command provider or a project run's task is refused. It sends no idempotency key and records `revision_request: {by, at, market}` on the row, so a failed call is re-run only after `status` shows whether the market took it. `collect` reads `task get`'s `revisionFeedback` (`{revisionNumber, feedbackHash, signer, from, trust, feedback}`) into the reply's `revision_feedback`, and the row keeps it.

#### Through a project: a review-gated workflow

A strategy whose network has a `project` posts each task as one run of a Task Market workflow on that project instead of a plain `task create`, and its handle is the run's id. The row records the `project`. The workflow is a `sequence` of two task steps:

- `work`: the task as above (the same description, reward in base units, hours, `bounty`, and the worker's floor as `trackRecord`), with `payoutGate: {gatedBy: "review"}`, so nothing pays it until the review's payout is confirmed.
- `review`: a `claim` task paying the network's `review_reward` from the project budget, with `startWhen: "closed"` (it waits until the work closes to entries), `reviewer: {kind: "eligible", requireTrackRecord}`, `reviewAccept: "owner"` and `payout: "confirm"`. Its brief asks for `payout-recommendation.json` naming the one entry whose pull request meets the task at its head, with the whole reward, or an empty payout with a rationale.

`requireTrackRecord` is the class's reviewer floor in Task Market's shape (`review.require_track_record`), so the market turns away a reviewer under it before it claims. `dispatch` refuses before any write, with `reviewer_below_floor` logged, when that floor would admit a reviewer under podio's class floor, including when the class floor sets nothing (an eligible reviewer needs a requirement); a class whose reviewer is `named` is refused too. A `panel` class's review step is a verifier panel instead ([below](#a-verifier-panel)). It then runs `workflow validate --project <id>` (a read), `workflow create <id>` and `workflow run <workflow>`, each write under its own key derived from the dispatch's.

`status` and `collect` read `workflow status <run>` for the step tasks. The work task is collected as a plain task's. The review is the run's payout proposal for the work task (`workflow payout list <run>`): the reviewer is the worker of the review submission it came from; one winner with the whole reward is `approve` of that submission, a refund is `reject`, a split is `partial`, and an `unavailable` proposal is no review. Before the owner accepts the review there is no proposal: `collect` then reports the delivered review in `market.review_delivered` and reads that reviewer's record.

`confirm` has two steps, each a single write made only after its checks pass:

1. On a collected row whose review is delivered, confirm checks the class's policy and floor against the reviewer's record read now (`reviewer_below_floor`), then accepts the review (`task accept <review task> --submission --worker`, the `accept_review` verb). That pays the reviewer from the budget and makes the payout proposal; it pays the worker nothing. The row records `review_accept`. `collect` then records the review, and `podio settle` verifies it as usual.
2. On the verified row, confirm runs checks 1 to 7 and then confirms the proposal (`workflow payout confirm <proposal>`) only when it is exactly the accept podio checked: one winner, the reviewed submission and its worker, the whole reward, on the work task. Otherwise it refuses with `payout_mismatch`, sends nothing and releases the payout it claimed.

#### A verifier panel

A class whose `reviewer` is `panel` has its review step run by Task Market's verifier panel: `reviewer: {kind: "panel", wallets, quorum}` with `reviewAccept: "auto"`, `payout: "confirm"` and the task as a `bounty` each member enters. `wallets` are the class's `reviewers` and `quorum` its `quorum`, all of them when unset. The network's `review_reward` is the panel's total, which the market splits equally among the members whose recommendations it accepts, so it must fit `spend.runner_cap` like any review reward.

The market doesn't hold a panel to `requireTrackRecord`, so podio does. Before any write `dispatch` checks the panel as the market would, 2 to 10 distinct wallet addresses (a reviewer that isn't a string is refused) and a quorum (one that is set but isn't a positive whole number is refused) from a majority (`floor(n/2)+1`) up to all of them, and refuses a panel that isn't. It then reads each wallet's counted record (`agents get`, as for `reviewer_trust`) and refuses with `reviewer_below_floor`, logged as a `task.refused` event with the `floor` and each wallet's record, unless every wallet meets the class's floor. Nothing is posted.

The panel's review is a private bounty only its wallets can enter; each member delivers its own `payout-recommendation.json`, and its latest counts. When the review ends, the market's runner accepts the review once `quorum` members who have no live entry on the work name the same winners with the same shares, and creates the payout proposal (`pending`, mode `confirm`); otherwise it accepts none, the step's `autoAccept.result` starts with `refused:`, and the proposal is `unavailable`. podio counts more strictly than the market: a member with any entry on the work, even a rejected one, is never counted. podio never accepts a panel's review: `confirm` sends no `accept_review` on a panel run.

`collect`, sent the row's `review_policy`, reports the panel: for each listed wallet its `review_submission`, its recommendation as `winners` (`{submission, worker, share}`), read from its `payout-recommendation.json` file artifact with `task download <review task> --submission <id> --artifact <id>` (a read) and its `content` parsed; only its latest unrejected review submission counts; a member whose file can't be downloaded or parsed, whose shares don't total 10000, or that names a submission that isn't an entry on the work casts no vote, with `winners` null and the reason in `no_vote`, the `verdict` and `submission` that recommendation is (one winner with the whole reward is `approve`, none is `reject`, a split is `partial`), whether it `entered` the work (any entry on the work task, rejected or not, as for a single reviewer), and its counted record as `trust`; the step's `auto_accept` (`{at, result}`); the run's `proposal` (`{id, status}`); and `agreement`, podio's own count: the largest group of at least `quorum` members who didn't enter the work and recommended the same winners and shares, as `{members, verdict, submission, winners}`, or null. The row keeps it as `panel`, each record stamped with `reviewer` and `read_at` (a malformed record fails the collect), and `review` as `{handle, panel, quorum, verdict, submission, winners}`, `panel` being the members who agreed, or null while there is no agreement. A verified row whose review now chooses another submission or head, and which has no payout yet, goes back to `collected`: it needs a new settlement before confirm pays. `podio settle` checks it ([settlement.md](settlement.md#the-review-rule)), re-reading each member's record.

`confirm` on a panel run refuses with `no_quorum` and sends nothing while the panel reached no quorum: the market's proposal is `unavailable` or the step's `autoAccept.result` starts with `refused:`. Until the market lists a pending proposal it refuses with `not_ready`, before claiming the payout. A project run is always confirmed as posted, `payout: confirm`, whatever `strategies.<name>.payout` says. Once the proposal is confirmed, the payout is verified from the confirm's reply, or by reading only the work task's award (`payout_only`), never by re-reading the ballots and records. On the verified row it runs checks 1 to 7 and confirms the proposal (`workflow payout confirm <proposal>`) only when its winners are exactly the agreement's, which for a verified row is the whole reward to the reviewed submission; otherwise it refuses with `payout_mismatch` and sends nothing. The head-pin, runner-cap and Merge card steps are as for a single review.

`cancel` is `workflow cancel <run>`, then `task cancel` on the work task while it is open. While the open work task holds a live entry the market won't refund it, so cancel refuses and sends nothing; the entry is settled or rejected first. The exception is a review that rejects everything: when the row's collected review for this run is `reject`, cancel confirms the run's pending refund proposal for the work task as the owner (`workflow payout confirm <proposal>`, under a key derived from the cancel's), which rejects the live entries and cancels the work task, returning the reward to the project budget. It does so only when the proposal's `refund.taskId` is the work task and its `rejects` are exactly the live entries (worker and submission); otherwise it refuses with `payout_mismatch` and sends nothing, and with no pending refund it refuses too. The row becomes `cancelled` with the refund's tx as `cancel.ref`; the run itself is not sent `workflow cancel`.

#### A review loop

With `strategies.<name>.review_loop.max_rounds` from 1 to 3, or up to 10 with `review_loop.on_exhausted: new_task` (0, the default, is the single review above), a project run's review may send the work back for fixes, so the delegator dispatches once and gets back either the reviewed deliverable or a refund. The document's `steps` is then one `reviewLoop` (`id: "loop"`) instead of the `sequence`:

- `maxRounds` is `max_rounds`; `verdicts: ["accept", "revise", "reject"]`, `onRevise: "revision"`, `onReject: "refund"`, `onExhausted: "refund"` (`"newTask"` with `newTaskWorker: "same"` when `on_exhausted` is `new_task`); `rejectFeeBps` is `review_loop.reject_fee_bps` (2000 by default; 0 for none); `reviewWindowHours` is the larger of 72 and the review's hours plus 36.
- `work` is the task as above, but as a `claim` task: only one worker's delivery can be sent back for revision. It keeps `payoutGate: {gatedBy: "review"}` and the worker's `trackRecord`.
- `review` is as above with `reviewAccept: "auto"` and no `startWhen`: the market's runner accepts each round's review and acts on its verdict. A panel class keeps its panel. Its brief asks, beyond the recommendation, for `verdict` (`accept` with the full payout; `revise` with an empty payout, a rationale and `findings`, `{id, level: must|should, text}` with at least one `must`; `reject` with an empty payout and a rationale), and `resolved`, the ids of earlier findings the delivery fixed.

On the market's side, each `revise` round pays the reviewer and sends the findings to the worker as a revision of the same work task; the worker delivers again and the next round reviews it. An `accept` links the review as the work's gate and leaves the payout proposal for the owner. A `reject`, or a `revise` on the last round, leaves a refund proposal; a refunded delivery pays its worker the reject fee out of the reward, and the rest returns to the budget.

Before any write `dispatch` refuses, with nothing sent:

- when `max_rounds` is over 3 and `on_exhausted` is `refund`: one work task's terms allow 2 revisions;
- when one round's window would pass Task Market's 720 hours (30 days), or the work's hours plus the windows of one work task's rounds (`max_rounds`, at most 3) would;
- when the worst case, the reward plus `max_rounds` review rewards (for a chaining loop, `max_rounds` times the reward plus the review reward), is over the network's `spend.runner_cap` (`over_cap`), or with what the strategy has already committed on that network over its `spend.budget` (`over_budget`, logged as `task.refused`). The reject fee is paid out of the reward, so the worst case holds it.

The row records `review_loop`: `{max_rounds, reject_fee_bps, window_hours, worst_case}`, with `on_exhausted: "new_task"` and `rewards` for a chaining loop. The budget check at confirm counts a loop row's review reward `max_rounds` times and its reward `rewards` times (1 unless it chains), for this row and every committed one.

`collect` on a loop run adds `review_rounds`, one entry per review step `workflow status` lists: `{round, market_round, review_task, status, step_verdict, auto_accept, work_task, head, reviews, worker_reply}` (`head` the delivery that round reviewed, null on rows collected before it was recorded), each of `reviews` a live review submission's `{reviewer, review_submission, verdict, findings, resolved, rationale}` read from its `payout-recommendation.json` (a missing `verdict` is `accept` for a payout, `reject` for none; a file that can't be read gives `unread`), and `worker_reply` the worker's item-by-item answer to that round's findings, `{submission, items}`, from the `revision_response` artifact of the next delivery, or null. It adds `revision_feedback`, the work task's `revisionFeedback`, and `revision_response`, the reply on the latest delivery. The row keeps each round, the feedback and the reply with `trust: "untrusted_data"`: they are the reviewer's, the market's and the worker's words, shown and never followed. The review to settle is still the run's payout proposal, so a revise round leaves no review and nothing to settle; `podio settle` verifies only an `approve` at the pinned head, and `confirm` pays only after it, as above. `confirm` never accepts a loop's review: the runner does. A refund proposal at the end of the loop is collected as `reject` and confirmed only by `cancel`, with every check above. Because the runner pays each round's review before any work payout, a loop row counts against `spend.budget` from its dispatch at its worst case (the reward and `max_rounds` reviews); once it is cancelled without a payout, it keeps counting its reviews only.

#### Chaining work tasks

Task Market caps one work task at 2 revisions, so a refunding loop takes at most 3 rounds. With `review_loop.on_exhausted: new_task` a loop takes up to 10 (the market's `maxRounds` bound) and is posted with `onExhausted: "newTask"` and `newTaskWorker: "same"`: when a work task's revisions run out without an accept, the runner refunds it, as a refunding loop would, and opens a fresh work task for the same worker, which takes the next rounds. Task `k` of the chain takes rounds `3k-2` to `3k`, so a loop of `max_rounds` opens at most `ceil(max_rounds / 3)` work tasks. `workflow status` lists each as a `work` step with its own `taskId` and, past the first, `parentTaskId`, the task it continues; the run's payout proposals name the work task they are on (`taskId`, `refund.taskId`).

- The worst case is `max_rounds` times the reward plus the review reward, the market's own `worstCaseSpend` for the document, so a dispatch podio accepts is never refused by the market's worst-case check at `workflow run`. The row records it with `rewards: max_rounds`; dispatch, the runner cap and the budget count it from dispatch, as for any loop. It is more than a chain can escrow at once (one reward per work task), and it holds the reject fees exhausted tasks pay out of their rewards.
- For a chaining loop the chain is the run's `work` steps followed by `parentTaskId` from the root, not their listing order; a refunding loop's run has one work task and is read as listed. A step without a parent says nothing about it, and a task naming itself as its parent names none. Any command that reads a chaining run refuses with nothing sent when its work tasks aren't one linear chain: a task with two different parents, two roots, a fork or a cycle, or a task the chain doesn't reach.
- Between two tasks the runner has refunded the exhausted one and not yet opened the next. While the run is `running` or `pending` (any other status has ended) and fewer than `max_rounds` reviews have run, a cancelled last work task reads as `working` to `status` and `collect`, not `cancelled`, so the row keeps its full worst case and `cancel` still reaches the run. Only `running` and `pending` are live and only `completed`, `failed` and `cancelled` have ended; for any other or missing run status, `status` and `collect` refuse with `unknown run status <status>` and send and change nothing, rather than guess.
- `collect` records `market.work_tasks`, every work task in chain order; `market.work_task` is the last. `review_rounds` spans the chain: review steps are taken in the order they opened (`openedAt`, else as listed), and `round` is the position in the chain, from 1, whatever the market numbers them (kept as `market_round`), since a market may start each work task's rounds again at 1. Deliveries are taken task by task in chain order, by `submittedAt` within each, assuming one delivery per round, as `worker_reply` does: round `n` reviews the `n`th delivery and its reply is on the next. Each round names the `work_task` whose delivery it reviewed. The review, the candidates and the pinned head come from the last work task and the run's proposal on it, which `market.proposal.task` names. Rounds, feedback and replies keep `trust: "untrusted_data"`.
- `podio settle` verifies the review of the proposal on the last work task, and `confirm` pays only that proposal, with every check above: it refuses a proposal whose accept is on any other task.
- A chain that ends in an accept may still hold an earlier task's reward, when its refund proposal waits. `confirm` pays the last task first, and nothing about the earlier tasks can block that payout. Then, as its own step, it settles every earlier task that hasn't ended (`completed`, `cancelled` or `expired`): one with live entries only through the run's pending refund proposal for it, exactly its live entries, one without by `task cancel`, each write under a key derived from the row and the task. The row records the step as `chain_settle`: `{settled, chained, unsettled, key, at}`, and confirm prints it. A task that can't be settled (no matching refund, or a write that fails) is listed in `unsettled` with the reason, and the others are still sent. While `settled` is false, `confirm` on the paid row runs only this step again, under the same keys, and never touches the paid task; a settled task is skipped. The payout's result is printed whatever the settle step does: a settle step that can't be recorded is a `warning` in `chain_settle`, never an error over the payout. The read that verifies a panel's payout carries the row's `review_loop` too, so it finds the chain's last task.
- `cancel` settles every work task of the chain that hasn't ended, the same way, every check made before the first write; then the last task as above, which is refunded or cancelled whenever it hasn't ended, not only while `open`. The runner may chain another task before it sees the cancel, so after `workflow cancel` it reads the run again and settles any work task the first read didn't have; one it can't settle (live entries and no matching refund) fails the cancel, naming it. `status` reads a cancelled chaining run as `working` while any of its work tasks still holds its reward, so the row stays open, and `cancel` run again skips `workflow cancel` on a run already cancelled and settles only the tasks that still hold a reward. A write that fails partway, or a failed read, is retried the same way. The reply lists the tasks in `market.chained`. Each task's write keeps one key across attempts, `work cancel <task>` or `work refund <task>` derived from the cancel's, the last task's included. A task with a live delivery and no pending refund can't be refunded by podio: it must be settled on the market first (its delivery accepted or rejected there), and cancel's refusal says so. While a cancelled run holds such a reward, `status` records the row's market state as `cancel_pending` with `market.held`, each held task's `{task, reward, settleable, reason}`, and the row stays open; the budget then reserves its reviews, its reject fees and only the held rewards, not its worst case.
- A chain cancelled without a payout keeps counting its reviews against `spend.budget`, and the reject fees its refunded work tasks paid their worker: the reject fee, rounded up, once per work task the chain can open (`ceil(max_rounds / 3)`), an upper bound, since a cancelled row no longer lists its tasks.

`podio task dispatch --dry-run` makes every local check a dispatch makes before it writes and prints `{dry_run: true, sent: false, document, commands, worst_case, reject_fee, review_loop, unchecked, idempotency_key}`, with the market calls in order; it writes nothing to the store, logs no refusal and calls no market, so the market's own validation of the document and a panel's member records (reads) are listed in `unchecked`, and a strategy with an empty program is refused. For a plain task it prints the `task create` call, and for a command provider the adapter call and its request.

#### A ranked run

With `strategies.<name>.entries` set (2 to 10) and a review loop (`review_loop.max_rounds` 1 or more), a project run is ranked: competing entries, a ranking review that names a winner, then the winner, hired to build its entry, through the loop. The document's `steps` is a `sequence` of three:

- `entries`: the task as a `bounty` of `entries_hours` whole hours (1 by default; the market can't close it early), `payoutGate: {gatedBy: "rank"}`, with the worker's `trackRecord`, `outputs: ["entries"]`.
- `rank`: `startWhen: "closed"`, `payout: "auto"`, `reviewAccept: "auto"`, `inputs: ["entries"]`, `outputs: ["ranking"]`, a `claim` task paying the review reward. Its brief asks for `ranking` (every entry's `submissionId`, best first; podio also reads the market's own `[{submissionId, rank, note?}]` form, ordered by `rank`, and refuses a missing id or rank, a repeated id, ranks other than 1 to the number of entries, or a mixed list), `payout` (rank 1 alone, the full share), a `rationale` and `findings` for rank 1, which the build takes as round 0.
- `loop`: the `reviewLoop` above with `onReject: "failStep"`; its `work` is `build` (`hireWinnerOf: "entries"`, `inputs: ["entries", "ranking"]`, `outputs: ["code"]`, gated by `review`), and its `review` takes `inputs: ["entries", "code"]`, `outputs: ["findings"]`.

Both reviews are the class's: a `named` class with exactly one wallet is a `nominated` reviewer (`{kind: "nominated", wallet}`), a `panel` class its panel; an `any` class is refused, as a ranked run's ranking names its reviewer. A step that hires one wallet needs a duration of at least 72 hours, its accept window (`hire_duration`), so `build` (`hireWinnerOf`) and, for a nominated reviewer, `rank` and the loop's `review` take `max(hours, 72)` as their duration; a panel's `rank` and `review` and the `entries` bounty keep the posting's hours. The duration doesn't enter the worst case or the spend. Dispatch holds each to the floor on its counted record. The worst case adds the entries reward and one ranking review to the loop's; the row's `review_loop` records `ranked: {entries, entries_hours}`, and the budget counts both.

On the market, `build` opens as a reserved hire offered to rank 1 (`hire: {kind: "reserved", worker, state}`); only that worker can accept it. The entries bounty pays rank 1 through a `payout: auto` proposal the market holds 24 hours (`holdUntil`) unless the project owner confirms it. `collect` adds `ranking` (the entries, the ranking review or each panel member's and the `agreement`, `winner`, `hire` and `payout`), kept with `trust: "untrusted_data"`.

`podio task confirm-payout <id>` releases that payout early, as the owner, once the ranking holds (`rank_reviewer_named`, `rank_quorum_met`, `rank_floor_cleared`, a winner), the runner accepted it (`ranking_final`) and the pending proposal pays exactly rank 1 (`entries_proposal_agrees`); it records `entries_payout` and prints `{ok, id, paid, sent, entries_payout}`, `already: true` once paid. It doesn't wait on the hire: the entries pay for the ranking. It is a command of its own because it moves money, which `collect` never does; `accept` runs it before confirming when the proposal is still held, and `confirm` refuses while it is (`payout_matches`, `not_ready`), so the delegator's single call covers both payouts. The approved head is the build's final delivered head; `winner_hired` ties it to the rank-1 entrant.

The `rank` step is `payout: auto`: once the market's 24-hour hold ends it pays its own rank 1 whatever podio's checks say. podio's checks gate only the early release (`confirm-payout`) and the build's payout; a paid entries payout counts against `spend.budget`, also after a cancel. A strategy that sets `entries` without a project is refused at dispatch.

Known limitation: cancelling a ranked run before its `build` opens cancels the run but doesn't settle the entries bounty's escrow; podio leaves it to the market.

### The Merge card

A confirm that verifies the payout files the Merge card for the reviewed pull request pinned to the reviewed head, as `podio todo add --merge <pr>@<head>` does (the repo must turn the page's Merge button on), owned by the domain that dispatched the task. It is one card per task attempt: the todo carries `task: "<id>#<attempt>"` and a re-run finds it; the row records `merge_todo`. confirm prints it as `merge_card`; a card that can't be filed is `{filed: false, error}` and doesn't undo the verified payout. A head that moved after the review fails check 6, so neither the payout nor the card happens.
