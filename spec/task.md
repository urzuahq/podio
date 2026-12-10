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

- `podio task dispatch <file|-> [--strategy <name>] [--domain <name>]` hands the task to a strategy (below) and records it in the scope's task table ([state.md](state.md#tasks-rfc-4-new)). Without `--strategy` it uses `routing.default`; with it, the row records `override: true`. A domain actor owns what it dispatches; central names the domain with `--domain`.
- `podio task status <id>` asks the strategy where the task is and records it; `podio task collect <id>` reads the submitted work and records each submission's pinned pull request head; `podio task show <id>` prints the row.
- `podio task confirm <id>` and `podio task cancel <id>` refuse for now and send nothing: confirming pays a worker, and podio confirms only after the review checks of RFC-4 section 4 (MILE-7).

These print JSON on stdout. A refusal from the adapter or the market prints `{"ok":false,"error",...,"detail"}` on stdout and exits 1; any other refusal is `podio: <why>` on stderr, exit 1.

## Strategies

A strategy (RFC-6) is set with `strategies.<name>.*` keys in scope config ([config.md](config.md)). `subagent` and `outsourced` are built in under those names; another name needs `strategies.<name>.kind`.

- `subagent` runs on the scope's own machines; `dispatch` refuses it, since the domain launches it in its harness.
- `outsourced` posts through a provider: `taskmarket` (the default) or `command` with `strategies.<name>.command`. Its trust rule is `review`. A private task never goes to it.
- `command` is a strategy of its own: `strategies.<name>.command` and `strategies.<name>.trust` (`receipts` or `review`).

### The adapter protocol

A provider is a program run as `<command...> <verb>` with one JSON object on stdin and one on stdout (RFC-4 section 3). A non-zero exit or a response with `error` is a refusal; podio reports it and records nothing.

| Verb | Request | Response |
|---|---|---|
| `dispatch` | `{task, strategy, idempotency_key}`: the redacted task | `{handle, state?, market?}` |
| `status` | `{handle}` | `{state, next, market?}`, `state` one of `open`, `working`, `submitted`, `accepted`, `expired`, `cancelled` |
| `collect` | `{handle}` | `{state, deliverable, submissions, review, payout, reviewer_trust, market?}`; `deliverable` is null or `{repo, pr, head}`, each submission may carry `pull_request: {repo, pr, head}` |
| `confirm`, `cancel` | `{handle}` | `{state, ref}` |

`idempotency_key` is derived from the scope, the strategy and the task's content id, so re-running a dispatch that failed partway re-presents the same write instead of making a second one. `market` is the provider's own detail, kept on the row as is.

### The taskmarket provider

It runs the Task Market CLI, `<strategies.<name>.cli...> --network <strategies.<name>.network> task ...` (default `taskmarket` on `PATH`, network `base-sepolia`), with `TASKMARKET_IDEMPOTENCY_KEY` set to the dispatch's key.

- `dispatch` is `task create --mode bounty`: the description is the brief, then the acceptance criteria, checks, scope and how to deliver (a pull request against `base.ref` from `base.commit`, submitted as a `pull_request` artifact); `--reward` is the task's reward, which must be in `USDC` and within `strategies.<name>.spend.runner_cap` when set; `--duration` is the hours left before `deadline`, rounded down, or `strategies.<name>.duration`; `--accept pull_request:required,repo=<repo>,baseBranch=<base.ref>`.
- `status` is `task get`: `open`, or `claimed` and `worker_selected`, are `submitted` once a submission is in; `pending_approval`, `review`, `appealing` and `disputed` are `submitted`; `completed` is `accepted`.
- `collect` is `task get` and `task submissions`. The winner is the award's submission, or the latest unrejected entry of the awarded worker when the award names none; the deliverable is its pull request, and only when that is in the task's repo.
