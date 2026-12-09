# Task v1

Status: draft. Schema: [`schema/task.v1.schema.json`](../schema/task.v1.schema.json).

A domain hands a piece of work to a task agent as a task: one JSON object that holds everything the agent needs and everything the domain will check it against. The same document goes to any executor, a subagent on the same machine or an agent elsewhere. The agent ends with a [settlement](settlement.md).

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

Both read stdin for `-`, print JSON on stdout and nothing on stderr.
