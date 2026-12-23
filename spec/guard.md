# Tool guard v1

Status: draft. Source: RFC-9, MILE-5, MILE-19. Code: `crates/podio-cli/src/guard.rs` and `guard/`. Default profiles: `kit/profiles.json`.

Every thread runs with full access, so most of its limits are rules in its prompt. A profile makes the important ones the harness's. `podio guard-hook` is a Claude `PreToolUse` hook: it finds the thread's launch mark, resolves its profile and refuses a tool call outside it. A session with no mark gets no decision, and an error in the hook lets the call through.

## Resolution

Most general first; a later layer replaces a field:

1. `profiles.json` in the kit, else the built-in one: `"*"`, then the tier;
2. the scope's `profiles.json`, beside its vars files: `"*"`, the tier, then the vars file's name (`api` for `api.json`);
3. a `PROFILE` object in the thread's vars file.

`deny_bash` and `deny_shell` merge by rule name, and `null` removes a rule. A list holding `"..."` splices in the list it inherits.

| Field | Meaning | Built-in default |
|---|---|---|
| `mode` | `audit` allows the call and logs what it would refuse; `enforce` refuses it | `audit` |
| `write_roots` | where Edit, Write and NotebookEdit may write. A plain path covers all below it; a glob's `*` crosses `/` | the temp folders and Claude's memory and plans; a domain adds its checkout and worktrees, central and deploy their scope's folders, the host agent the home folder |
| `deny_bash` | named patterns; a Bash command or `exec` cell that matches one is refused | `ssh-production` (off for deploy), `orch-db-write`, `force-push-main`, `gh-admin-merge`, `orch-config` (off for central) |
| `deny_shell` | named patterns, as `deny_bash`, for Bash commands only: work that belongs in [code mode](../docs/code-mode.md) | `one-off-script`: Python or Node code given inline, on stdin or from a temp folder |
| `enforce` | rules refused even in `audit`, by the name the report gives them, such as `deny_shell.one-off-script` | none |
| `deny_tools` | tool names, globs allowed | none |

Placeholders: `{project}` (the folder recorded with the mark), `{project_name}`, `{worktrees}`, `{launch}` (the vars file's folder), `{data}` (the scope's state folder), `{home}`, `{tmp}`, `{scope}`, `{kit}`, and `{production_hosts}` in a pattern.

## Audit, then enforce

In `audit` a call goes ahead and the scope's record gets a `guard.would_deny` event, at most once per rule every ten minutes per session. `podio guard report` counts them by thread and rule. Once a report shows only calls you want refused, set `"mode": "enforce"` for that thread or tier. podio never moves a thread to `enforce` itself.

## What it doesn't do

It stops mistakes, not an attacker: Bash can still write any file, and a pattern misses a command spelled another way. It holds Claude threads with a mark, and the subagents they start in their own session.
