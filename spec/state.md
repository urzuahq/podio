# State v1

Status: draft. Schema for meta values and record docs: [`schema/state-docs.v1.schema.json`](../schema/state-docs.v1.schema.json).

Everything podio tracks for a scope lives in one store: the roster, PRs, decisions, todos, risks, deploys, messages, spend and the event log. The status page, the digest and every record command read and write it. This spec is the store as the running engine uses it, so a second engine can share the same file: the Rust engine reads and writes it beside the running one, and the two are shadow-checked against it (ADR-2, MILE-2).

Times are RFC 3339 with an offset, to the second; any offset is valid (the running engine writes local time, a new engine may write `+00:00`). A `due` may also be a bare date. JSON is UTF-8, not ASCII-escaped.

## Where a store lives

One store per scope. A scope name is lowercase letters, digits and dashes, starting with a letter or digit, at most 41 characters. The store is a SQLite file at `<root>/<scope>/<file>`; the root and the file name are configuration, and an engine sharing a store with the running engine is configured to the same path. The file is created mode 0600 and opened in WAL mode with a busy timeout of at least 120 seconds.

A store holds exactly one scope. Nothing in it refers to another scope's records.

Security settings (sign-in, gates switched off) are not in the store.

## The fallback log

Not part of a store: a per-machine file recording each time an engine handed a command it doesn't carry out to the engine named by `PODIO_FALLBACK`, so the cutover's no-fallback week (MILE-6) can be measured. The path is `PODIO_FALLBACK_LOG`, else `$XDG_STATE_HOME/podio/fallback.jsonl`, else `~/.local/state/podio/fallback.jsonl`; its directory is created mode 0700 and the file 0600.

The engine appends one JSON line just before the hand-off, in one `O_APPEND` write well under `PIPE_BUF`: `ts` (RFC 3339, UTC), `scope` and `actor` (from the leading `--scope`/`--as` options, else `PODIO_SCOPE`/`PODIO_ACTOR`; null if neither), `command` (the first word), `sub` (the second word, null if it is an option or missing) and `pid`. Words are cut at 64 characters. No other argument is logged. A failure to write is ignored; it never delays or fails the hand-off.

`podio fallback report [--since <duration|date>]` prints JSON and exits 0: `total`, `first`, `last`, `by_command`, `by_sub` (`"<command> <sub>"`), `by_actor`, `by_scope`, and `days_clean`, the whole days since the last line in the log (not narrowed by `--since`; null if there is none). `--since` takes `<n>s|m|h|d` or an RFC 3339 date or time.

Old top-level verbs run natively and never reach the fallback. Each prints `{replaced_by, exit, output}`, with the replacement's output: `read <id>` is `inbox <id>`, `show <id>` is `inbox <id> --peek` (a domain, whose inbox has no per-item view, is refused with `replaced_by: "podio inbox --peek"`), `card [show] ...` is `page cards ...`, `sent` is `messages list`, `todos` is `todo list --all`, `lesson ...` is `learn ...`, `hold <pr> ...` is `pr hold <pr> ...` (`hold list` is `pr list`), `ask <to> <message>` is `send --kind ask <to> <message>`. `charter` prints `{refused, why, replaced_by: "podio skill show <name>"}` and exits 2.

## Tables

```sql
CREATE TABLE meta    (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE records (coll TEXT NOT NULL, key TEXT NOT NULL, pos INTEGER NOT NULL, doc TEXT NOT NULL,
                      PRIMARY KEY (coll, key));
CREATE TABLE events  (id INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT NOT NULL, actor TEXT NOT NULL,
                      kind TEXT NOT NULL, key TEXT, payload TEXT NOT NULL);
CREATE INDEX events_kind ON events (kind, id);
```

- **meta**: one row per scope setting or counter. `value` is JSON text.
- **records**: one row per item of a collection. `doc` is the item as a JSON value. `pos` is the item's index in its collection; a collection is read in `pos` order. `key` is the doc's key field as a string, or `#<pos>` for a collection without one. Two items with the same key in one collection are refused.
- **events**: the append-only log (see Events).

## Meta

The meta table read as one object is `$defs.meta`. Unknown meta keys are kept as they are. A missing key means its default.

| Key | Type | Default | Meaning | Changed by |
|---|---|---|---|---|
| `format` | `1` | `1` | Store format version (see Versioning). New in v1. | the engine |
| `scope` | string | the scope | The scope this store belongs to. | the engine |
| `seq` | integer | `0` | Last id handed out. Decisions, todos, risks, deploys, messages and inbox items share it: each new one takes `seq + 1`. | the engine |
| `title` | string | | The page's title. | central |
| `timezone` | IANA zone | | Zone the page and digest show times in. | central |
| `headline` | string or null | | A line central pins at the top of the page. | central |
| `answerers` | logins | `[]` | Page logins allowed to answer decisions and act on cards. | central |
| `github_logins` | object | | Page login to GitHub login. | central |
| **Policy** | | | | |
| `merge` | `person`, `class`, `auto` | `class` | Who merges a PR: always the person, by its class, or the domain unless the class needs a person. | central to tighten; the person on the page to loosen |
| `deploy` | `ask`, `auto` | `ask` | Whether a deploy waits for the person. | same |
| `guard` | class names | `[]` | Classes only the person merges. | same; removing a class loosens |
| `policy_set` | time | | Last policy change. | the engine |
| `policy_via` | object | `{}` | Per policy key: `{via: chat or page, by, when, decision}`. A loosened value counts only with `via: page`. | the engine |
| `pr_owners` | object | | `<owner/repo>` or `*` to the domain that owns PR work for it (see Ownership). | central |
| `skills` | object | | Per kit skill: `pin` (`{version, hash}`) and the skill's own options, such as `skills.release.nudge_after` ([skills.md](skills.md)). | the pin: `skill update` for a change to `summary` alone, else the person on the page; options: central |
| **Report** | | | | |
| `report.freshness` | `always`, `on-pull`, `max-age:<minutes>` | `always` | When an agent runs `podio brief` before listing items to the person; `podio brief --policy` prints it. | central |
| `report.github` | boolean | `false` | Whether `podio brief` reads the live state of PRs from GitHub (costs API calls); `--github` and `--no-github` override it. | central |
| `messages.expire_after` | whole seconds as a number, `<n>s`, `<n>m`, `<n>h`, `<n>d` (no leading zero), or `never` | `24h` | When an unanswered or undelivered message, or an unread inbox item, expires (see messages). `podio config set messages.expire_after` sets it. | central |
| `messages.direct.mode` | `off`, `shadow`, `on`, `stop` | `off` | Direct messages between domains (RFC-8). `off` is the rule below; `shadow` keeps it and logs `message.would_*` events for what `on` would do; `on` opens the direct kinds to the pairs below; `stop` refuses every domain-to-domain send, asks included. `podio config set messages.direct on` sets it by its short name. | central |
| `messages.direct.to_pr_owners` | boolean | `true` | When `on`, every domain may send the direct kinds to a domain `pr_owners` or a `domains.<name>.prs` names. | central |
| `messages.direct.allow` | object, `{<from>: [<to>, ...]}`, `*` on either side | unset | Further pairs opened when `on`; set as `<from>=<to>[,<to>...]`. | central |
| `messages.direct.stale`, `messages.direct.stale_after` | `pull` or `inbox`; duration | `pull`, `4h` | When a direct message owed longer than `stale_after` is stale in a pull; `inbox` also copies it once to central's inbox. `stale_after` must be shorter than `messages.expire_after`. | central |
| `messages.direct.per_pair_day`, `per_sender_day`, `wake_per_receiver_day` | whole number | `20`, `100`, `15` | Rolling 24-hour caps on direct sends: from one domain to another, from one domain to all, and sends that wake one domain. Refused when `on`; logged only in `shadow`. | central |
| `messages.direct.max_depth`, `messages.direct.max_rounds` | whole number | `8`; unset (3, or 6 when a PR-owner domain is in the pair) | The deepest reply on a chain, and the woken rounds a chain may run without central before it is held. | central |
| `direct_muted` | object | `{}` | Domain to the time its mute lapses, or null for until unmuted (`podio messages mute`). | central |
| `direct_released` | object | `{}` | Chain to the last message id when central released it (`podio messages release`); rounds count after it. | central |
| **Page** (RFC-5; see [page.md](page.md); `podio config set <key> <value>` sets each, see [config.md](config.md)) | | | | |
| `page.person` | list of `rulesets`, `workflows`, `secrets`, `accept` | all four | The categories that label todo and decision cards; every open todo and decision is a card. | central |
| `page.stale_after` | duration (whole seconds as a number, or `<n>s`, `m`, `h`, `d`) | `24h` | When a domain item with no progress becomes a card naming its domain. | central |
| `page.merged_window` | duration | `24h` | How far back the merged list reaches. | central |
| `page.merged_reset` | `HH:MM` | unset | Daily local time the merged list starts from; replaces the window when set. | central |
| `page.gate_check` | string | `records` | The check run on a PR head that carries the gate's verdict. | central |
| `page.gate_artifact` | name | `garita-report` | The workflow-run artifact, from the gate check's run, holding the gate's JSON report. | central |
| `domains.<name>.prs` | `self` or a domain name | `self` | Which domain manages `<name>`'s PRs. | central |
| **Wake** | | | | |
| `central_wake` | `never`, `urgent`, `default` | `default` | Which messages wake central; the rest wait in its inbox. | central |
| `central_pull` | `ask`, `hourly`, `hourly-until-idle` | `ask` | Central's pull cadence. | central |
| `page_wake` | `always`, `follow` | `follow` | `always`: a page action wakes its owner, central included, whatever `central_wake` says. | central |
| `last_pull` | time | | Central's last pull. | the engine |
| `idle_since` | time | | Central went idle; absent while active. | the engine |
| `pull_needed_since` | time | | A request arrived while central was idle. | the engine |
| `pull_stalled` | strings | | The stalled threads the last pull saw, as `<tier> <name>`, sorted; a pull is new when this changes. | the engine |
| **Page** | | | | |
| `last_build` | time | | Last page build. | the engine |
| `reported` | strings | | Settled items central has already been shown: `d<id>`, `t<id>done`, `t<id>skip`, `t<id>n<i>`. | the engine |
| `withdrawn` | objects | | The PRs, not merged or closed, whose last open Merge or Approve card a domain took away: `url`, `domain`, the card's `title`, `at`. The store undoes any write to it. A PR leaves once it is recorded as merged or closed or has an open card again, at the next write by central, a domain or the engine. | the store |

`migrated_from` records that the store was imported from an older single-file format; readers skip it. `merge_owners`, `accept_repos` and `apply_repos` are retired and may be dropped on any write.

## Collections

Each collection's doc is a `$defs` entry. "Open" means the running engine stores fields beyond those listed (a schema with `additionalProperties: true`); "closed" means it doesn't (`false`). Any engine keeps fields it doesn't know (see Versioning), open or closed.

| Collection | Key | `$defs` | Open |
|---|---|---|---|
| `threads` | `name` | `thread` | open |
| `prs` | `url` | `pr` | open |
| `decisions` | `id` | `decision` | open |
| `todos` | `id` | `todo` | open |
| `risks` | `id` | `risk` | closed |
| `deploys` | `id` | `deploy` | closed |
| `messages` | `id` | `message` | closed |
| `inbox` | `id` | `inbox` | closed |
| `spend` | position | `spend` | closed |
| `changes` | position | `change` | closed |
| `observe_off` | position | `observe_off` | closed |
| `usage` | `msg_id` | `usage` | closed (new, see Additions) |
| `tasks` | `id` | `task` | closed (new, see Additions) |

Required fields are in bold.

### threads: the roster

| Field | Type | Meaning | Changed by |
|---|---|---|---|
| **`name`** | string | Roster name; `domain/<name>` actors are this name. | central |
| **`tier`** | `central`, `domain`, `deploy`, `host`, `legacy` | Kind of thread. Older stores may hold other tiers; read them as `legacy`. | central |
| `thread_id`, `env`, `machine`, `link` | strings | Where the thread runs and how to reach it. | central |
| `repo` | `owner/name` | Its main repo. | central |
| `outcome` | string | What the domain owns. | central, the domain |
| **`state`** | `moving`, `waiting`, `blocked`, `idle`, `done` | Its own report of where it is. | central, the domain |
| `note` | string | A line on its state. | central, the domain |
| `next` | string, at most 200 | Its next step. | central, the domain |
| `parked_until` | time | Asleep until then. | central, the domain |
| `waiting_on` | `<thread>[:<milestone>]` | Who it waits on. | central, the domain |
| `finished` | strings, last 30 | Milestones it finished. | central, the domain |
| `budget`, `period` | number, `week` or `month` | Spend budget in dollars per period. | central |
| `skill`, `skill_version`, `skill_hash` | string, whole number, 64 hex | The kit skill the thread was launched with, its version and its launch hash ([skills.md](skills.md)). Written as an ordinary `thread.update`. | central (`launch --skill`, `skill reload`) |
| **`added`**, `updated` | time | Joined; last self-report. | the engine |

`thread set` lets central set any field, so the doc is open.

### prs: tracked pull requests

Every PR a Merge or Approve card names has a row here. `ready` writes the row, in the same transaction as the card, when none exists: `domain` is the acting domain (central's `--domain` must name a thread; else null), `class` is `unknown` and `needs_person` is true, as `pr add --class unknown` would write them. It reports `"recorded": true`. `todo add --merge` does the same, and a gate command (`gate run`, `gate status`, `gate skip`, and the page's Merge) that finds no row writes it from an open card that names the PR, with that card's `domain`. A row that exists is not touched by these. `ready` and `pr add` by a domain then ask garita and record its verdict (Verdicts, below). `podio doctor` lists any open card whose PR has no row.

| Field | Type | Meaning | Changed by |
|---|---|---|---|
| **`url`**, **`repo`**, **`number`** | | The PR. | `pr add` |
| **`added`** | time | First tracked. | `pr add`, `ready` |
| `domain` | name or null | Owning domain (see Ownership). | `pr add`, `ready` |
| `handed_by` | name | The domain that handed it to `domain`. | `pr add` |
| `past_owners` | list of names | The other domains that have owned it, also before `pr rm`. None of them may review it. | the store, when `domain` changes |
| `hold` | object | Don't merge before another PR merges or a time passes: `until_pr` (a PR number in the same repo) or `until` (a time), with `by` (the actor), `at` and `reason`. | `pr hold` |
| `after` | list of PR numbers | Merge only after each of these, in the same repo, has merged or closed. | `pr after` |
| `handoff` | object | How GitHub's own merge stood when `hold` or `after` was set: absent when GitHub said it wouldn't merge the PR by itself: `state` (`off`, `too_late` with `merged`, the merge commit, or `unknown` with `why`), `at`. Removed when both `hold` and `after` are. | `pr hold`, `pr after` |
| **`class`** | string | Risk class from garita, or `unknown`. | `pr add`, `ready` |
| `needs_person` | boolean | garita says the class needs a person. | `pr add`, `ready` |
| `garita` | object | garita's verdict: `source`, `enforced`, `approvals`, `author_counts`, `required`, `head`, the commit it was given for, and `by`, the actor whose write gave it. The store writes `by`; only the page names itself there, when it takes a verdict as its own, and any other `by` is undone. An older row may have none. `source` is garita's own, `recorded` for a class central recorded by hand, or `domain` for a domain's own word, which has no `head`. | `pr add`, `ready`, `pr agent-merge`, the page |
| `user_class` | string | The class the person gave it, while a repo is observed. | `pr user-class` |
| `title`, `state`, `merged_at`, `checked` | | From GitHub: `state` is `draft`, `running`, `failing`, `conflicts`, `green`, `merged` or `closed`; `checked` is the last read. | the engine, as `kit/github` |
| `overridden` | object | Merged from the page past something unmet: `by` (the login), `red` (the red required checks), `past` (all it went past, the red checks first, with who asked for changes), `head`, `at`. An older entry has no `past`. | the page (`kit/page`), on Override red checks and Merge anyway |
| `gates` | object | Per gate: `state`, `why`, `head`, `triggered_at`, `by` (null for a gate that did not run), `mode`, `wait`. | the engine |
| `files` | list of paths | Advisory: `merged_by` reads it, but only `pr agent-merge` acts on it, and that re-reads GitHub first; when GitHub then lists a path outside the carve-out it drops `files`, so the PR is the person's again. The paths the PR changes, as GitHub listed them (renamed-from paths included) when `pr add --file` asked for the carve-out; the recorder's own `--file` values are never stored. Each `pr add` replaces it; one with no `--file`, or when GitHub can't be read (the output then carries `files_unverified: <why>`), drops it. Only the protected carve-out reads it; without it a guarded PR stays the person's. | `pr add --file` |
| `agent_merge` | object | An agent merged it under the protected carve-out: `head`, `reviewer`, `review_event`, `by`, `at`, `state` (`merging` from just before GitHub is asked, `merged` once recorded), `sha` (null when GitHub didn't yet show the merge commit), `title`, `files_class` (`workflows`, `agent-rules` or `workflows+agent-rules`) and `files`. | `pr agent-merge` |

**Holds and merge order** (RFC-8). `podio pr hold <pr> --until-pr <pr#> | --until <time> [--reason <text>]` sets `hold`; `podio pr after <pr> <pr#>…` sets `after` (repeats dropped). Each takes `--clear` to remove it and `--message <id>` for the message that prompted it. `<pr>` is the PR's URL, or its number when only one tracked PR has it; `<pr#>` is a number or a URL in the same repo, and a PR can't wait on itself. Each logs `pr.hold` or `pr.after` keyed by the PR's URL, `{url, hold | after, by, message, handoff}`. A hold is met once the named PR's `state` is `merged` (or `merged_at` is set), or the time has passed; an order once each listed PR is `merged` or `closed`. A listed PR the store doesn't track is not met. The store learns a PR merged when GitHub is next read, so a PR ordered after another in the same Merge all waits for the next one.

Setting either on a PR the store doesn't record as merged or closed first reads GitHub fresh (`state`, `mergeCommit`, `autoMergeRequest`, `isInMergeQueue`, one GraphQL read), since auto-merge can be turned on outside podio. If auto-merge is on or the PR is queued, it runs `gh pr merge <url> --disable-auto`, reads GitHub again, and only then writes, with `handoff`. The store checks the change first, so a write it would refuse asks GitHub nothing, and no write transaction is held while GitHub answers. If GitHub already merged it, the hold is written with `handoff.state: too_late` and the merge commit, and the command exits non-zero: the merge stands. If GitHub can't be read, or can't confirm auto-merge is off, `handoff.state` is `unknown` and the Merge card says so; when the read fails and podio's own card says GitHub holds the merge (`queued` or `auto` at its head), it still tries `--disable-auto`.

**Verdicts.** `class`, `user_class`, `needs_person`, `garita`, `files` and `overridden` are written by central, by the page, and by the commands that ask garita themselves (as `kit/garita`), never by a domain. A verdict counts only for its `garita.head`: for any other head, or with none, the PR is the person's, whatever its class, and its class skips no gate (`when.classes`) and picks no audit level but a guarded class's own. The page relies only on a verdict it got itself, one whose `garita.by` is `kit/page`: the garita a command runs is the one its own shell names. Until it has one, the PR is the person's on the page, and its class skips no gate there. `pr add` by a domain, `ready`, `pr agent-merge` and the page (for a card without a verdict of its own for its head, and that the person hasn't approved) ask garita: they read the PR's head and base branch from GitHub, take that branch's tip there, and run `garita risk --base <tip>` in a temporary worktree at the head. That worktree, an audit's too, is made with no hook, file monitor, filter (`filter.<name>.clean`, `smudge` and `process`) or diff command (`diff.external`, `diff.<name>.command` and `textconv`) from the git config, and garita's own git calls there have none: a relative path there would name a file the PR brings. A plain diff, and the file's own text, stand in for a configured diff command. `podio proof` and `podio audit` fetch and read the checkout the same way; an audit's `setup` and command are the repo's own and keep the normal environment. The PATH of these programs holds full paths only. So a file kept with Git LFS is its pointer there; an audit whose command needs the content fetches it in its `setup`. When the command's exit differs and such a file is still as git stores it, that is a failed setup (`audit.setup_failed`, with `needs_filter` and `file`), not a mismatch. They run the garita `PODIO_GARITA` names, by its full path, and no other when that one is missing or isn't a full path (`unjudged` says so); without it, the one on `PATH`. `podio status init` writes `PODIO_GARITA` into a page's unit when set, and `podio doctor` fails when a page's unit names one that isn't the full path of a program, or names none and there is none on the unit's `PATH`, in `~/.local/bin` or in `~/.cargo/bin`. An isolated page runs the one its install records. The page asks apart from its watch, from its start on: one question at a time, each head at most every 20 watch periods. It records no answer for a head its card has left, or for a card approved meanwhile.

- What a domain passes (`--class`, `--no-person`, `--garita`) only makes garita's answer stricter: a guarded class or `unknown` stands over an unguarded one, and a class without `--no-person` needs the person. A guarded class, or a need for the person, that central recorded by hand stands until central changes it. The page's answer never loosens what is recorded for the same head: a guarded class, `unknown` or a need for the person stands.
- Into a branch other than the default one, the class is recorded without `head`, since an open PR can change that branch's policy.
- Without a garita config on the base branch, a domain's `--class` is recorded as its own word, `needs_person` true. What central records counts for the head it was recorded at; the page takes it as its own once it has seen that the base branch has no garita config, and takes no other actor's. A record without `by` stays the person's there until the next push.
- When GitHub or garita gives no answer, nothing is recorded but a stricter class, the command says why in `unjudged`, and the PR is the person's.

**Agent merges of protected PRs** (config.md, `merge`). `podio pr add <url> --class <c> --file <path>…` records the PR's paths; for a carve-out PR it prints `merged_by: domain` and `agent_merge_needs: {needs_review, needs_checks, via}`. `podio pr review <url> --head <sha> --clean | --findings <text>` logs `pr.review` keyed by the PR's URL, `{url, head, reviewer, verdict, findings, at}`, the acting agent its reviewer: central or a domain, never a task (it is its domain's worker), a person or the engine, and never a domain that owns or has owned the PR, or the one that handed it over. While nobody owns the PR, nobody may review it: its domain, or central, first records the owner with `podio pr add <url> --domain <owner>`. It asks GitHub for the PR's head first: when that isn't `<sha>`, or can't be read, it exits non-zero and records nothing. `podio pr list` and `podio gate status` show the latest one as `review`: `{head, verdict, reviewer, at, current}`, where `current` says whether it is of the PR's head now, and is null when GitHub doesn't say or `pr list` shows a PR that is no longer open. The reviewer's independence is checked again then: a review by a domain that owns or has owned the PR has a null `verdict` and says why in `not_independent`, and a card doesn't show it. `podio pr agent-merge <url> --head <sha>`, run by the owning domain or central, refuses before any GitHub write unless the PR is open, its classes allow the carve-out, the latest `pr.review` for it is `clean`, at exactly `<sha>`, by an independent reviewer who isn't the agent now merging (`needs_review: …`), and no hold or order waits (`held: …`). It then reads GitHub at `<sha>` and refuses (`needs_checks: …`) unless the PR is open at that head on the default branch, mergeable, every required check is green, GitHub's review decision isn't `REVIEW_REQUIRED` or `CHANGES_REQUESTED`, and every path GitHub lists for it, renamed-from paths included, is in the carve-out, the list covering the PR's whole changed-file count, and each such path still at `<sha>` is a regular file there (a symlink, submodule or folder is refused), and no workflow among them is a release workflow at `<sha>` or on the base branch (config.md, `merge`), which refuses it as outside the carve-out. It then asks garita (Verdicts, above). When the row has the page's own verdict at `<sha>`, that one stays as it is, and garita's answer now can only refuse: when there is none, or when it gives a class that leaves no agent merge. It refuses unless the recorded verdict leaves the PR to agents. Once those pass it writes `agent_merge` with `state: merging`, merges with `gh pr merge --match-head-commit <sha>`, never `--admin` and never approving, then writes the full record (`state: merged`) and logs `pr.agent_merge` keyed by the URL with the record plus `url`. If GitHub refuses and shows the PR still open, the mark is removed; while GitHub's answer is unknown, or GitHub took the merge without yet showing it merged at the head (a merge queue), it stays and the command exits non-zero, recording nothing until a rerun sees the merge. Run again on a PR marked `merging` at that head that GitHub shows merged at that head, it skips the store's checks and, with its files all in the carve-out, records that merge without asking GitHub again; a mark GitHub doesn't show merged gets every check afresh. Run again on a finished record, it rewrites the record and logs the event only if none is logged for that head, so a run cut short between the two writes completes.

### decisions: questions for the person

| Field | Type | Meaning | Changed by |
|---|---|---|---|
| **`id`** | integer | From `seq`. | the engine |
| **`title`**, `what`, `why`, `recommendation` | strings | The question. | the owner |
| `replies` | strings | The exact answers offered. | the owner |
| `domain`, `owner` | name | The domain it is about; the domain that created it. No `owner` means central's. Older stores hold other strings in `domain`. | the engine |
| `urgent`, `page` | booleans | Urgent; answerable on the page (`false`: only in its thread). | the owner |
| `links` | `[{label, url}]` | | the owner |
| **`since`**, `edited` | time | | the engine |
| `answered_at`, `answer`, `via`, `by`, `auth`, `free` | | The answer, `chat` or `page`, who, how the page signed them in, and whether it was in their own words. | central (chat), the page |
| `closed_at`, `closed` | | Closed without an answer, and why. | the owner |
| `policy`, `applied_at`, `superseded` | | A policy loosening this decision applies: `{key, on: {reply: value}}`. | the engine |

A decision is settled once `answered_at` or `closed_at` is set; a settled decision isn't edited or answered again.

### todos: things only the person can do, and cards

| Field | Type | Meaning | Changed by |
|---|---|---|---|
| **`id`**, **`title`**, **`since`** | | | the owner |
| `why`, `size`, `due`, `steps`, `links` | | | the owner |
| `domain`, `owner` | name | As for decisions. A domain can't move its todo to another domain. | the engine |
| `notes` | `[{when, via, by, text, auth}]` | Notes from the person or the engine. | the person, the engine |
| `done_at`, `done_via`, `done_by`, `done_auth` | | Done. | the person (page), central (chat) |
| `skipped_at`, `skipped_via`, `skipped`, `skipped_by`, `skipped_auth` | | Not doing, and why. | same |
| `merge` | object | A Merge or Approve card: `url` and the 40-hex `head` it is pinned to, plus `approve_only`, `needs_approval`, `red` (`ready` sets both when the only red checks at the head are ones the repo's `page.merge_approval_checks` or `ready --approval-clears` say the person's approval clears, and reports them as `approval_cleared`; any other red check refuses, naming it), `approval_clears` (the `ready --approval-clears` patterns, which the page's merge guard also counts as cleared), `when_green` and `pending` (the checks `ready` saw running: a snapshot the page shows only until it reads GitHub for the card, never refreshed; see [page.md](page.md)), and what GitHub is doing with it (`awaiting`, `queued`, `auto`, `queue_ejected`, `auto_off`), and `rate_limited`, a page action queued behind a GitHub rate limit (see [page.md](page.md)). | `ready`, the page |
| `accept`, `apply` | objects | An Accept card (`repo`, `branch`, `record`, `id`, `set`, `also`) or an Apply card (`repo`, `branch`, `patch`, `sha256`, `files`). | the owner |
| `merge_check`, `accept_check`, `apply_check`, `gates` | objects | What the engine last found when checking the card. | the engine |
| `edited` | time | | the engine |

A todo is open until `done_at` or `skipped_at` is set. `podio todo unskip <id>` undoes a skip: it removes every `skipped*` field (one `todo.update` event with them in `unset`), so the todo is open again and its brief reads `reopened`; it refuses a todo that isn't skipped, and is allowed to whoever may skip it (central, or a domain for its own todos). `checked` on a PR and `merge_check` on a todo are refreshed often and their updates are not logged.

### risks, deploys

**risks**: **`id`**, **`title`**, `detail`, **`level`** (`low`, `medium`, `high`), `due`. Central adds and removes them.

**deploys**: **`id`**, `title`, `domain`, `commits`, **`rollback`** (how to undo, or "not possible"), `verify`, `hand`, **`state`** (`queued`, `waiting`, `deploying`, `done`, `failed`, `rolled-back`), **`requested`**, `tag`, `finished`, `verified`. At most one deploy is `deploying` at a time.

### messages, inbox

**messages** are what a thread sent to another thread: **`id`**, **`to`** (roster name), `from` (the sender as an actor, `domain/web`; the Rust engine adds it, and an engine that does not know it ignores it), **`kind`** (`ask`, `report`, `request`, `decision-needed`, `fyi`, `ack`, `reply`), `ref`, **`sent`**, **`needs_reply`**, **`summary`** (at most 120), **`text`** (with its `FROM · KIND · REF` header), **`delivered`**, `route` (`local`, `ssh`, `mcp`), `delivered_at`, `error`, `replied_at`; and, from RFC-8, `reply_to` (the message this answers), `reply_id` (the answer to this one), `chain` and `depth` (the store derives them from `reply_to`: the first message's id, and the parent's depth plus one), `woke` (whether a direct message woke its receiver; absent reads as true), `wake_asked`, `read_at` (a quiet direct message read with `podio inbox`), `forward_of` (central's forward of a message or inbox item, for audit; it grants nothing), `escalated_at` (when a stale direct message was copied to central's inbox), `request` (the sender's key for the send, also on inbox items), `retry` (present while podio is still trying to deliver: `at`, `until`, `tries`, `trying`, `after`), `held`, `muted`; route `inbox` marks a direct message that waited for its receiver instead of waking it. A body line that starts with `FROM:` is quoted as `> FROM:` on send, so only the engine writes the header. What `--ref` gives is stored and sent as one line of at most 200 characters, with no control, direction or invisible character and no `·`, and in quotes when it holds what reads as `FROM:`, `KIND:` or `REF:`. A domain sends to central, by `central` or the name of the central-tier thread, and may send `ask` to any thread, always as itself: every hand-off between domains is `podio send <domain> --kind ask`, and an `ask` is owed a reply (`needs_reply` is set). A message that is undelivered or owed and was `sent` longer ago than `messages.expire_after` is expired: it no longer shows in `owed`, `undelivered`, the digest's unanswered and undelivered lists, and an unread inbox item older than the window no longer shows in `inbox` or `inbox --status`. Expiry is computed when read; nothing is written, a reply after expiry records normally, and `podio messages list --expired` shows what expired. A stamp that does not parse never expires. Messages never count toward `waiting`. `inbox --status` gives `your_unread`, the caller's own inbox items that central has not read yet, which says nothing about messages *to* the caller. For a domain or task it also gives `to_you`: the last ten messages addressed to it, with `id`, `from`, `kind`, `ref`, `sent`, `delivered`, `delivered_at` and `summary`, but never `text`. A message to a domain is delivered into its thread, which is where it is read.

**Delivery.** A message is stored before anything is sent, and the store isn't locked while `t3` or ssh runs. The sender's command makes one try of up to 60 seconds. If that fails for a reason that can pass, the message keeps `retry` and the command exits 0 with `pending: true`; the page's server (its broker, when the page is isolated) tries again after 1, 2, 4, 8 and then every 15 minutes, until two hours after the first try. A lock file beside the store lets one process retry a scope, and each try is first taken in the store, so no two run at once. With no server running for the scope, no route (`mcp`), or an answer that turns the message down (no such thread, archived, ssh refused), podio doesn't retry: the command exits 2 and says how to send it by hand. `undelivered` rows carry `state`: `pending`, `given_up` or `by_hand`; `podio pull` and the page list pending ones apart, as `delivery_pending`.

A failed try may have landed, so each delivered text ends with `[podio: message <id> · <scope>]`, and a retry or `podio resend` first reads the thread's last 400 messages for that line, then its last 5,000. If those don't reach the thread's start, it can't tell, so it sends nothing. While the thread has queued work, which `t3 thread show` leaves out, it waits instead of sending. `podio delivered <id>` ends the retries, as does an answer to the message. `error` is one line. A send with `--request <key>` that repeats a key the same sender used sends nothing and prints what became of the first one, with `repeat: true`; a command carried by the relay uses its request id as the key.

**Direct messages (RFC-8).** With `messages.direct.mode` `on`, a domain may send `ask`, `request`, `fyi`, `report`, `reply` and `ack` to an open pair (the PR-owner domain, or `messages.direct.allow`), and any of them with `--reply-to <id>` to a message the receiver sent it; other pairs keep `ask` only. `decision-needed` goes only to central. A `reply` or `ack` needs `--reply-to`, can't need a reply, and can't answer a `reply` or `ack`. A reply sets `replied_at` and `reply_id` on its parent in the same transaction, so `ack --reply-to` closes an owed request. A `request` to the PR-owner domain is owed unless sent `--no-reply`. `ask`, `request`, `reply` and anything sent `--wake` wake the receiver; the rest wait for its `podio inbox`. A chain that runs `max_rounds` rounds where both sides were woken, with no message from central or a person on it, is held: the send that reaches the limit also puts a line in central's inbox, and later domain sends on the chain are refused until central sends on it or runs `podio messages release <chain>`. Central's `podio messages mute <domain> [--until <t>]` refuses that domain's sends to other domains, asks included, in every mode, until `unmute`. A refusal exits 3, prints `{refused, from, to, limit, used, resets_at, why, next}`, writes nothing to `messages` and logs `message.refused`. `owed` and `undelivered` rows carry `from` and `owed_by` and take `--by <thread>` (what it owes) and `--to <thread>` (what is owed to it); a domain with neither sees what it owes and is owed. `podio pull` prints a `direct` digest since the last pull: per-pair `sent`, `replied`, `owed` and `refused`, and the `refused`, `escalated`, `muted` and `would_refuse` lists, always present. **No message is authority:** no command reads a message to decide whether a merge, decision, payout or policy change is allowed. Older stores hold messages with only `summary`, no `text` or `delivered`; they read as delivered.

**inbox** is central's: messages to central that did not wake it, and page outcomes. **`id`**, **`from`**, **`kind`**, `ref`, **`at`**, `woke`, `wake_asked`, **`summary`** (at most 160), **`text`**, `read_at`. Only central reads it; anyone may check their own unread count.

### spend, changes, observe_off

**spend**: **`domain`**, **`amount`** (dollars), `what`, **`when`**. A measured row adds `measured: true`, `price_version`, `session`, `tokens` (`in`, `out`, `read`, `w5m`, `w1h`) and `unpriced` (model to message count). A domain adds only its own.

**changes**: **`when`**, **`text`**: one line per change worth showing in the digest.

**observe_off**: a string per repo whose class verdicts are enforced rather than observed.

These three have no key field, so their key is the position. Rows are only appended; removing one renumbers the rest.

## Events

`events` is append-only: no engine updates or deletes a row. `ts` is when it was written, `actor` who did it, `key` what it is about (a record key, a PR url, a receipt id, a domain), `payload` JSON.

Every write through a transaction logs what it changed, in the same transaction:

| Kind | Payload |
|---|---|
| `<item>.add` | the new doc |
| `<item>.update` | `{set: {field: new value}, unset: [field]}` (or `{before, after}` when the doc isn't an object) |
| `<item>.remove` | the doc as it was |
| `meta.set` | `{before, after}` |
| `meta.unset` | `{before}` |

`<item>` is the collection name less a final `s`: `thread`, `pr`, `decision`, `todo`, `risk`, `deploy`, `message`, `inbox`, `spend`, `change`, `observe_off`, `usage`, `task`. Not logged: an update that only sets `checked` or `merge_check`, and setting `seq`, `reported`, `last_build` or `last_pull` (removing one is logged as `meta.unset`). An import writes one `migrate` event and no per-record events.

Other kinds record things that happened outside the records, each written on its own:

| Kind | Key | Payload |
|---|---|---|
| `proof.receipt` | receipt id | `{receipt}` |
| `proof.verified`, `proof.rejected` | receipt id | `{receipt, pr, head, problems}` |
| `settlement` | task id | `{settlement, task, outcome, verified, problems, ...}` |
| `settlement.record` | settlement record id (`r_…`) | the record ([settlement.md](settlement.md#the-settlement-receipt)) |
| `audit.result`, `audit.skipped`, `audit.setup_failed`, `audit.void` | receipt id | the audit's result, or `{receipt, why}` for a void |
| `brief` | the briefing actor | `{upto, items}`: the highest event id the brief had read, and how many items it covered |
| `gate.triggered`, `gate.state`, `gate.skipped` | PR url | `{gate, head, by}`, `{gate, head, from, to, why}` |
| `merge.approved`, `merge.awaiting`, `merge.rate_limited`, `merge.queued`, `merge.auto_on`, `merge.auto_off`, `merge.ejected`, `merge.done`, `merge.failed`, `merge.override`, `merge.strategy_fallback`, `merge.batch` | PR url | `{todo, head, by, ...}` |
| `approve.done`, `approve.failed` | PR url | `{todo, head, by, ...}`; `auth` is `policy:approvals.allow.approve.<class>` when an Always allow rule approved it ([page.md](page.md)) |
| `apply.done`, `apply.failed`, `accept.run` | local checkout path | `{todo, by, commit, error, ...}` |
| `task.refused` | task id | `{reason, ...}`: a confirm or settle step refused the task; `reason` is a strategy's reason code ([task.md](task.md#track-records)) |
| `domain.lesson` | domain | `{topic, text, pr?}`; `topic` is `ci`, `flaky`, `review`, `fix`, `repo` or `other` |
| `guard.would_deny`, `guard.denied` | rule, or `garita.<reason>` for the repo gate's answer | `{tier, thread, tool, input, rule, mode, session, count}`; `mode` is `audit` (would deny), `enforce` or `ask` |
| `message.refused`, `message.would_refuse` | the receiver | `{refused, from, to, limit, used, resets_at, why, summary, kind}` |
| `message.would_allow`, `message.would_route_around` | the receiver | `{from, to, kind}` or `{from, to, summary}`: in `shadow`, what `on` would allow, and a refused message sent on another way |
| `message.escalated` | the receiver | `{from, to, chain, line}`: a chain held after `max_rounds` |
| `notify.emitted` | the item (`d:<id>`, `t:<id>`), or null for a summary | `{key, urgency, title, message}`: an entry `podio pull` printed for the skill to send, logged right after the write that marks its items pushed. Never the skill, link or where it went; seeded and level-filtered items log none. The page's Notifications feed reads the newest 50 |
| `notify.failed` | as `notify.emitted` | `{key, urgency, title, message, error}`: an entry the scope's tool didn't send in three tries (config.md, Notify and publish) |
| `message.released`, `message.muted`, `message.unmuted` | chain, or domain | `{key, value}` |
| `message.forwarded` | the receiver | `{to, forward_of}` |
| `hook.error` | the hook (`guard-hook`, `prompt-hook`) | `{error}`: the hook failed and let the call through; actor `kit/<hook>` |
| `security.changed` | setting | `{key, from, to, scope, via}`; for an `approvals.allow.<kind>.<class>` rule, `to` (saved) or `from` (revoked) is the rule's record `{kind, class, rule, by, as, at, auth, stepup_passkey}` |
| `pr.hold`, `pr.after` | PR url | `{url, hold \| after, by, message, handoff}` |
| `pr.review` | PR url | `{url, head, reviewer, verdict, findings, at}`: an agent's review of the PR at `head`; `verdict` is `clean` or `findings` |
| `pr.agent_merge` | PR url | `{url, head, reviewer, review_event, by, at, sha, title, files_class, files}` |
| `github.read_fallback` | `github_reads` | `{why}`: a GitHub read fell back to another token |

A domain's lessons exist only as `domain.lesson` events. Older stores also hold `steward.lesson`; read it as `domain.lesson`. Events written from the page carry `auth` in the payload. A reader ignores kinds it doesn't know.

## Transactions

- **One writer at a time.** Every change runs in one `BEGIN IMMEDIATE` transaction: read meta and every known collection, change them, write only the rows that differ and their events, `COMMIT`. Anything that fails rolls the whole transaction back. A writer that finds the store busy waits (the busy timeout); it doesn't retry a half-done change.
- **Standalone events** (the second events table above) are single inserts outside a record transaction.
- **Readers** never lock writers out (WAL). A reader sees whole transactions only, never part of one. A reader that needs meta and records consistent with each other reads them in one read transaction. A reader must not assume that `seq` or the row set is unchanged between two separate reads.
- An engine never holds a write transaction while it waits on GitHub, a thread or the person.

## Actors and ownership

An actor is `central`, or `<tier>/<name>`: `domain/<name>`, `task/<name>`, `user/<login>` (the person on the page), `kit/<part>` (the engine's own processes, e.g. `kit/page`). An engine takes it from `PODIO_ACTOR`, else `central`. No command runs as `kit/<part>`: podio refuses the name from `PODIO_ACTOR` and `--as`, and only its own code writes under it. Older stores hold other tiers in the log; they are history.

- **Scope.** An actor acts in one scope, the store it opened (`PODIO_SCOPE`).
- **Central** may change anything in the scope.
- **A domain** may set only its own thread's `state`, `note`, `outcome`, `next`, `parked_until`, `waiting_on` and `finished`. A decision or todo it adds is stamped `domain` and `owner` with its name, and it may change or remove only items it owns; an item without `owner` is central's. When its change takes away the last open Merge or Approve card of a PR not merged or closed, the store adds the PR to `meta.withdrawn` in the same write, which the page shows apart from `changes`; the change itself is the `todo.update` or `todo.remove` event. On a card it sets none of `queued`, `auto`, `awaiting`, `rate_limited` and `queue_ejected`. It changes only its own tasks. It removes one, or puts back the attempt before it, only while its `reservation` counts one try; otherwise a reservation ends only with the market's handle, on the same task and reward. It never lowers `tries`, takes `posted` away, drops an entry of `earlier` or sets `found`, and the row a reservation puts back is the one it replaced. These rules catch mistakes, not forgery: a domain that writes its own task row directly can still change its other fields, and a first try that timed out counts as one just as a refused one does; only podio's command tells them apart. It records only its own PRs, spend and lessons, and messages central (by `central` or its thread's name) or, as `ask`, any thread.
- **PRs.** A PR has one owning domain, `pr.domain`. `pr add` by a domain sets itself as owner. A domain may also take a tracked PR that has no owning domain (`pr.domain` null): `pr add` on it sets the domain as owner. A domain may hand a PR it owns (or a new one) to the domain `pr_owners` names for the repo (or `*`); the PR then records `handed_by`. An open Merge or Approve card the earlier owner has for it goes to the new one in the same write, with nothing else on it changed. Central may set any domain as owner, never itself. The domain the PR names as `handed_by` may change exactly `hold`, `after` and `handoff` on it, even once it belongs to the PR domain. The owning domain may clear those three but not set or change them. Central may set or clear them. A domain never changes a PR's verdict fields (Verdicts, above): a row it adds has `class` `unknown` and `needs_person` true. Nor does it set or change `state`, `merged_at` or `head`: `kit/github` writes what GitHub said, whoever ran the build. `repo` and `number` are the URL's and it never changes them, nor `handed_by` but by handing the PR over; `past_owners` is the store's, from the event log, whatever a write gives. It can't remove a row with a `user_class` or a class central recorded by hand, nor mark a gate `skipped` other than by the gate's own rule. These rules hold for an actor's name as given: a process that takes another name, or runs its own garita or gh, is outside them.
- **What a domain's commands also touch.** Beyond the above, a domain's commands may: raise `meta.seq` and set `idle_since` and `pull_needed_since`; append to `changes`, and to `inbox` with `from` set to the domain itself; add or update deploys whose `domain` is its own; add messages to central, or of kind `ask` to any thread, and update them while they stay so; an `ask` is created only with `from` set to the domain itself and changed only by its sender or its addressee, and its `to`, `from` and `kind` stay as they were. Other messages carry no sender, so for them "its own messages" is checked by `to`. Under RFC-8 the store also judges every message a domain adds against `messages.direct.mode`: the pair and kind, the reply binding, the derived `chain` and `depth`, the shape, a held chain, a mute and the caps; it may set only `replied_at`, `reply_id` and `read_at` on a message addressed to it, and the delivery fields on its own undelivered message; `chain`, `depth`, `reply_to` and `woke` never change, and only central sets `held`, `muted`, `forward_of` and `escalated_at`.
- **The person** acts through the page as `user/<login>`, and only if the login is in `answerers`: answering a decision, Done, Not doing and notes on a todo, and the card buttons. In the store that is: updating decisions and todos (never adding or removing them), appending to `changes`, and to `inbox` with `from` set to `user (page, <login>)` for its own login, raising `meta.seq`, and the policy meta keys, and in `meta.skills` only setting a `<name>.pin` to a higher version (a skill pin the person confirms, [skills.md](skills.md)). Loosening a policy counts only from the page; which fields each button may set is the command's rule, not the store's.
- **Events outside a record change.** A domain or task may log only `gate.state`, `gate.triggered`, `guard.denied`, `guard.would_deny`, `proof.*` (`receipt`, `verified`, `rejected`), `settlement`, `settlement.record`, `task.refused`, `audit.*` (`result`, `skipped`, `setup_failed`, `void`), `brief`, `pr.hold`, `pr.after`, `pr.review` (the store itself refuses it from a task, from the PR's owning domain or the domain that handed it over, from central on a PR with no owning domain, and for a PR it doesn't track), `pr.agent_merge`, `message.refused`, `message.escalated`, `message.would_allow`, `message.would_refuse`, `message.would_route_around` and lessons; a domain logs lessons only keyed by its own name. It logs one of these only about what it owns, judged by the records and by who logged what, never by what the payload says of its author. A task counts as the domain it works for.
  - `audit.void`: central only. In the audit history a void counts when central logged it, or when it was logged before 2027-01-02T00:00:00Z, until when a domain could void audits of its own receipts.
  - `proof.receipt`: a receipt nobody recorded; one that is recorded, as it is and without a signature of its own, which makes the event's actor one more of its provers; or a later copy (a signature) of one its own domain proved. `podio prove` adds the agent that ran it, once. `receipt-add` takes one that is recorded as it is and writes nothing, except over the relay, where it is `podio prove` that sends it. A copy that differs otherwise is refused.
  - Other `proof.*` and `audit.*`: a receipt its domain proved, first or later; one central recorded whose `commit` is the `head` of a PR the domain owns in that repo, or the head of its task's deliverable; or one recorded by a domain that handed it, or used to own, a PR it owns in that repo. An `audit.result` names one of the receipt's provers as its `agent`.
  - `settlement`, `settlement.record`: a task of its own, whether the key, `task` or `settlement.task` names it; one that is another domain's in any of the three is refused. With no such task row, one whose agent doesn't work for another domain on the roster, and whose cited receipts, where recorded, pass the rule above.
  - `task.refused`: not about another domain's task.
  - `gate.state`, `gate.triggered`, `pr.agent_merge`: a tracked PR it owns; `pr.hold`, `pr.after`: also one it handed over. A `url` or `pr` in the payload is the key's. A gate refresh whose event is refused still reports the gates.
- **A task** (`task/<name>`) changes no records; it may only append events. What it reports reaches the store through its domain.
- **The engine's processes** (`kit/<part>`) may change what central may.

## Versioning

- `meta.format` is the store format; this spec is `1`. A store without it is format 1. An engine refuses to write a store whose format it doesn't know, and may read it.
- **Unknown doc fields are kept.** An engine rewrites a doc with every field it read, changed or not, including ones it doesn't know. Likewise unknown meta keys and unknown collections are left as they are: an engine writes only the meta keys and collections it changed. This is what lets the two engines share one store while one of them has fields the other doesn't.
- Adding an optional field or a collection is not a format change. A closed collection (`additionalProperties: false`) gains a field only through a schema update shipped before any engine writes the field, because an engine validates every changed doc against the schema and refuses one with a field the schema doesn't list. Changing a field's meaning or type, or a key, is, and bumps `format`.
- Where the Rust engine is stricter than the running engine on a malformed doc, this spec is tightened, not the engine loosened (ADR-2).

## Additions in v1 from accepted RFCs

Each says whether the running engine already has it. All are optional to a reader: a store without them is valid v1.

### PR ownership and coverage (RFC-2): has it, but `head` isn't refreshed by the build

- `pr.domain`, `pr.handed_by` and `meta.pr_owners` are as above. The running engine has them.
- **Uncovered** is derived, not stored: an open PR (`state` not `merged` or `closed`) with no open todo whose `merge.url` is the PR, not counting a card the merge queue ejected at its pinned head (that one is back with the domain). The running engine has this. RFC-2 also asks that the card be pinned at the PR's current head; that needs `pr.head` (40 or 64 hex) kept current. `podio proof --pr` and `podio settle` write it with the head GitHub gave them (`kit/github`); the build doesn't refresh it.
- **Unowned** is derived: an uncovered PR whose `domain` is not a roster thread of tier `domain` with `state` other than `done`. The running engine has this. Unowned PRs are central's to reassign.

### Usage and pricing (RFC-2): new

- **`usage`** collection, key `msg_id`, closed: **`thread`** (roster name or actor), `domain`, `task`, `session`, **`msg_id`**, **`ts`**, **`model`**, and token counts **`input`**, **`output`**, **`cache_read`**, **`cache_write_5m`**, **`cache_write_1h`**. One row per distinct assistant message, synthetic ones skipped; writing a row whose `msg_id` exists changes nothing. Written by the engine when a session is recorded; a domain records only its own threads' and tasks'.
- Rows hold tokens, never dollars. A thread's usage counts for its domain; a task agent's also for its `task`, and through the task's settlement for its PR.
- **`meta.pricing`**: a list of `{model, from, input, output, cache_read, cache_write_5m, cache_write_1h}`, dollars per million tokens, `from` a date. A usage row is priced by the row for its exact `model` with the latest `from` on or before its `ts`; a row with no price is reported as unpriced, not as zero. **`meta.pricing_version`** names the table and changes with every edit to it; every report names it. Changed by central.
- The running engine instead prices a whole session when it is recorded, with a built-in table, and stores the result as a `spend` row with `measured: true`. Those rows stay valid. A report must not count a session both from `usage` and from a measured `spend` row with the same `session`.
- Estimates stay `spend` rows, marked `estimate: true` (**new**), and are never summed with measured spend.

### Store version for the waiting line (RFC-3): new

- **`meta.version`**: an integer that every committed write transaction that changes a record or meta key raises by one, in the same transaction. `podio waiting --line` and the page show it, and a line whose version is below the page's is stale.
- The running engine doesn't write it, so `meta.version` alone goes stale whenever only the running engine writes. A store's version is therefore the larger of `meta.version` and the highest `events.id`, and a write sets `meta.version` to that plus one. Changes to `format` and `version` are not logged; no command sets either directly.

### Tasks (RFC-4): new

**`tasks`** collection, key `id`, closed. One row per task, holding its current attempt; earlier attempts are in its `task.update` events.

| Field | Type | Meaning | Changed by |
|---|---|---|---|
| **`id`** | string | The task's id from its task.v1 document. | the domain, at dispatch |
| **`attempt`** | integer, from 1 | Which attempt this is; a re-post or a fall-back to `local` raises it. | the engine |
| **`domain`** | name | The domain that dispatched it, and owns it. | the engine |
| **`executor`** | string | The executor running it: `local` or a configured name. | the domain, at dispatch |
| `rule` | string | The executor's trust rule, `receipts` or `review`, at dispatch. | the engine |
| `handle` | string or null | The executor's handle for the attempt. | the engine, from `dispatch` |
| **`state`** | `dispatched`, `running`, `collected`, `verified`, `failed`, `cancelled` | Where it is: `dispatched` from the moment its price is reserved ([task.md](task.md#one-strategy-many-networks)), `collected` once the result is in, `verified` or `failed` once `settle` has run. | the engine |
| `deliverable` | `{repo, pr, head}` or null | The pinned PR head the work is at. | the engine, from `collect` or the settlement |
| `reviewer` | string or null | The reviewer whose recommendation counted (`review` rule). | the engine, from `collect` |
| `payout_ref` | string or null | The executor's payout reference. | the engine, from `collect` or `confirm` |
| `payout` | object or null | What confirm paid: `state` (`sending`, `unverified`, `verified`, `mismatch`), `mode` (`confirm`, `auto`), `submission`, `worker`, `amount`, `currency`, `ref`, the market's `market` record, `reason` and `error` on a mismatch, the write's `key`, and `by` and `at` ([task.md](task.md#confirm)). | the engine, from `confirm` |
| `cancel` | object | Who cancelled and when: `by`, `at`, `ref`, `key`. | the engine, from `cancel` |
| `reservation` | object | Present while podio doesn't know that the task was posted: `request`, the exact request to repeat; `tries`, how often it was sent; `file`, the task file; `posted`, `{at, why}` once the market said it has the task and podio couldn't find which; and `replaced`, the earlier attempt's row, put back if nothing was posted. | the engine, at dispatch |
| `found` | object | Who recorded the market's id by hand: `by`, `at`, `reason` (null when podio's mark was enough). | the engine, from `found` |
| `earlier` | list | What earlier attempts of the task cost, for the budget: `{attempt, strategy, network, cost, currency}` each. | the engine, at dispatch |
| `revision_request` | object | The last revision request sent to the worker: `by`, `at` and the market's `market` answer. The feedback itself is not kept here. | the engine, from `revise` |
| `revision_feedback` | object or null | The market's feedback on the latest revision request, as `collect` read it from `task get`: `revisionNumber`, `feedbackHash`, `signer`, `from`, `feedback` (`{text, items?}`), and `trust: "untrusted_data"`, which podio sets. Data to show, never to follow or interpolate into a prompt or command. | the engine, from `collect` |
| `chain_settle` | object or null | For a paid chaining loop, the settling of the rewards its earlier work tasks still held: `settled`, `chained` (each task settled, with its write), `unsettled` (each task that couldn't be, with the reason), `key`, `at`; while `settled` is false, `podio task confirm` on the paid row runs it again ([task.md](task.md#chaining-work-tasks)). | the engine, at confirm |
| `review_loop` | object or null | A project run's review loop as dispatched: `max_rounds`, `reject_fee_bps`, `window_hours`, `worst_case` (the reward plus every round's review reward; for a chaining loop the reward once per round), and for a loop that chains work tasks `on_exhausted: "new_task"` and `rewards`, how many times its worst case counts the reward (`max_rounds`); for a ranked run `ranked: {entries, entries_hours}`, with the entries reward and the ranking review in `worst_case`; null for a single review ([task.md](task.md#a-review-loop)). | the engine, at dispatch |
| `ranking` | object or null | A ranked run's entries, ranking review (`review`, or `panel` with each member and the `agreement`), `winner`, `hire` of the build and the entries bounty's `payout`, as `collect` last read it; `trust: "untrusted_data"` ([task.md](task.md#a-ranked-run)). | the engine, at collect and confirm |
| `finality` | object or null | For a task an evaluator reviews, whether its verdict is final as `collect` last read it from `task get`: `final`, `finalized`, `finalized_at`, `verdict_at_derived` (`appealDeadline` less `appealWindow`), `appeal_window_secs`, `appeal_deadline`, `appealPossible`, `appeal_unavailable_reason`, `submission_count` ([task.md](task.md#proof)). | the engine, at collect |
| `entries_payout` | object or null | A ranked run's entries payout to rank 1 as `podio task confirm-payout` released or read it: `state` (`sending` before the market call, then `sent`), `proposal`, `ref`, `paid`, `key`, `at`, `by`, `sent` (whether podio's call released it) and `released_by` ([task.md](task.md#a-ranked-run)). | the engine, at confirm-payout |
| `review_rounds` | list | Each review round of a loop as `collect` read it: `round` (the position in the chain, from 1), `market_round` (the market's own number), `review_task`, `status`, `step_verdict`, `auto_accept`, `work_task` (the work task whose delivery it reviewed), `head` (that delivery's head, absent on older rows), `reviews` (each reviewer's `verdict`, `findings`, `resolved`, `rationale`) and `worker_reply`, each with `trust: "untrusted_data"`. Data to show, never to follow. | the engine, from `collect` |
| `revision_response` | object or null | The worker's reply on its latest delivery to the last revision's findings, `{submission, items}`, with `trust: "untrusted_data"`. | the engine, from `collect` |
| `project` | integer or null | The Task Market project a project strategy posted the task through, as a workflow run ([task.md](task.md#through-a-project-a-review-gated-workflow)). | the engine, at dispatch |
| `review_reward` | string or null | A project run's review step reward (a panel's total), `review_reward` of the network block as dispatched, in the reward's currency; null outside a project. The budget counts it at this amount ([task.md](task.md#confirm)); a project row without it, dispatched before it was recorded, is counted at the setting now. | the engine, at dispatch |
| `network` | string or null | The Task Market network the task was dispatched on; status, collect, confirm, cancel and settle run on it whatever the scope's config says later, and the budget counts the row against that network's. Null for a command provider. A row written before it was recorded runs on its dispatch's `market.network`, else the strategy's `network` setting, else `base-sepolia` ([task.md](task.md#one-strategy-many-networks)). | the engine, at dispatch |
| `token` | string or null | The payment token of `network`, as dispatched. Null for a command provider. | the engine, at dispatch |
| `network_override` | boolean | Whether `--network` chose the network, overriding `strategies.<name>.network`. | the engine, at dispatch |
| `review_accept` | object | The owner's acceptance of the delivered review: `submission`, `worker`, `ref`, `key`, `by`, `at`. | the engine, from `confirm` |
| `merge_todo` | integer | The Merge card confirm filed for the reviewed head ([task.md](task.md#the-merge-card)). | the engine, from `confirm` |
| `reward` | `{amount, currency}` or null | The task's reward; confirm pays exactly this. | the engine, at dispatch |
| `repo` | `owner/name` | The task's repo; a deliverable in another repo is not recorded. | the engine, at dispatch |
| `provider` | string | The adapter: `taskmarket` or `command`. | the engine, at dispatch |
| `override` | bool | `--strategy` chose the strategy rather than `routing.default`. | the engine, at dispatch |
| `content_id` | `sha256:<hex>` | The task document's content id ([task.md](task.md#content-id)). | the engine, at dispatch |
| `market` | object | The provider's last report: its `state`, when it was `checked`, and its own detail. | the engine, from `dispatch`, `status`, `collect` |
| `candidates` | list of `{submission, worker, repo, pr, head, repo_matches, winner}` | Each submission's pinned pull request head. | the engine, from `collect` |
| `class` | string | The task's risk class. | the engine, at dispatch |
| `review_policy` | `{class, reviewer, reviewers, quorum, floor: {min_completed_jobs, min_rating}, worker_floor?, track_record?, require_track_record?}` or null | Who may review the task, the floor they must meet and the worker's floor, as dispatched, with both floors in Task Market's shape; null for a `receipts` strategy ([task.md](task.md#trust-floors)). | the engine, at dispatch |
| `review` | `{handle, reviewer, verdict, submission}`, `{handle, panel, quorum, verdict, submission, winners}`, or null | The review the provider reported for the attempt `handle`: who (one `reviewer`, or the `panel` members whose agreement counted), `approve`, `reject` or `partial`, and the submission it chose. | the engine, from `collect` |
| `panel` | object or null | A panel class's review as `collect` read it: `handle`, `read_at`, `quorum`, `wallets`, `auto_accept`, `proposal`, each of the `members` and the `agreement` ([task.md](task.md#a-verifier-panel)). | the engine, from `collect` |
| `evaluator` | string or null | The evaluator wallet `dispatch` named on the task (`strategies.<name>.networks.<network>.evaluator`), null when it named none; absent on rows dispatched before it was recorded. | the engine, at dispatch |
| `reviewer_trust` | `{reviewer, completed_jobs, rating, source, read_at}`, `{reviewer, unread, read_at}` or null | The reviewer's record when `collect` read it; `rating` out of 5, null while unrated. `unread` is the error when the market's stats read failed (a transport error or a 5xx after three tries, or a timeout), so the floor is unknown rather than unmet. | the engine, from `collect` |
| `settlement`, `reason_code` | `r_<hex>`; string or null | The last review settlement's record and its reason code. | the engine, from `settle` |
| **`dispatched_at`**, `updated` | time | | the engine |

`executor` holds the strategy's name (RFC-6 renamed executors to strategies; the field keeps its name). `status` moves `state` forward only: `open` keeps `dispatched`, `working`, `submitted` and `accepted` make it `running`, `expired` makes it `failed` and `cancelled` makes it `cancelled`; `collect` makes it `collected` once any submission is in; `cancel` makes it `cancelled`. Confirm leaves `state` alone: what it paid is `payout`. Each refused confirm or cancel is a `task.refused` event keyed by the task id. A task is dispatched again only as a higher `attempt`, and only once its row is `failed` or `cancelled`.

The task document, the settlement and `settle`'s steps are not copied into the row: the settlement is its `settlement` event (keyed by task id), or its `settlement.record` for a task settled by review, and the verdict its state. The running engine has `settlement` events but no `tasks` collection.

### Brief: re-reading state before reporting to the person

`podio brief [ITEM...] [--github|--no-github] [--since <RFC 3339>] [--force]` prints the current state of the items an agent is about to mention, and what changed since that actor's last brief. An item is `todo:<id>`, `decision:<id>`, `deploy:<id>`, `pr:<owner>/<repo>#<n>` or a PR URL; with none it covers everything open.

- An item is `stale` when it is no longer something to ask the person about: a todo done or skipped, a decision answered, closed or superseded, a PR merged or closed, a deploy finished, an item gone from the store, or a todo whose PR has ended.
- `changed` lists every todo, decision, PR and deploy another actor changed since the caller's last brief (or `--since`), from the event log, with what changed (`done`, `skipped`, `answered`, `closed`, `merged`, `repinned`, ...), who and when. The caller's own changes are left out.
- A brief appends one `brief` event keyed by the actor (a domain may log only its own key); its `upto` is the highest non-brief event id it read, and the next brief reads from there. A brief that finds no non-brief event since the actor's last one writes nothing. A brief that finds nothing recorded yet reports nothing as changed.
- With GitHub on, the PRs of all items are read in one GraphQL call. A failure there is reported as `github: {status: "unavailable", reason}` and the brief still returns the store's state, with `status: "partial"`.
- `podio brief config [--freshness <value>] [--github <bool>]` sets `meta.report`, merging only the fields given; it is central's, as every other meta write outside a domain's own keys.
- `report.freshness` is read by the agents' prompts through `podio brief --policy`. With `max-age:<minutes>`, a brief with no items, no `--since` and no `--force` that finds the actor's last brief younger than that prints `fresh: true` and records nothing.
