# Configuration keys

Status: draft. Source: RFC-5 section 6; the registry is `crates/podio-cli/src/settings.rs`, and a test keeps this table equal to it.

Every number the engine uses is a key with a default. A key is read from **repo config** (`.podio/config.yml`, on the repo's default branch), then **scope config** (the scope store's meta), then its **default**, where the key allows that layer (the `where` column). A value of the wrong type is not skipped: the layer that set it answers with `value: null`, `invalid: true` and its `problems`, because the engine does not fall back past a bad setting. An invalid `audit.level` reads as `full`, which is what the audit runs.

| Key | Type | Default | Where | What it sets |
|---|---|---|---|---|
| `page.merged_window` | `duration` | `24h` | `scope` | how far back the merged list reaches |
| `page.stale_after` | `duration` | `24h` | `scope` | when a quiet domain item becomes a card |
| `page.merged_reset` | `time-of-day` | `unset` | `scope` | daily reset time for the merged list; replaces the window when set |
| `page.person` | `list` | `["rulesets","workflows","secrets","accept"]` | `scope` | the categories that label a todo or decision card (every open todo and decision is a card) |
| `page.gate_check` | `text` | `records` | `scope` | the check run on a PR head whose output or artifact is the gate's report |
| `page.gate_artifact` | `text` | `garita-report` | `scope` | the workflow-run artifact that holds the gate's JSON report |
| `page.session_ttl` | `duration` | `12h` | `scope` | how long a passkey sign-in on the page lasts; the server caps it at 24h |
| `page.stepup_ttl` | `duration` | `always` | `scope` | how long one passkey sign-in or step-up covers the session's later approvals, accepts and merges; always asks each time, the server caps it at 24h and the session's end |
| `page.github_every` | `duration` | `60s` | `scope` | how often the page server re-reads GitHub for its cards |
| `page.github_write_gap` | `duration` | `1s` | `scope` | the least time between two GitHub writes the page server makes; they go one at a time (other podio commands aren't paced) |
| `messages.expire_after` | `duration` | `24h` | `scope` | when an unanswered message expires |
| `messages.direct.mode` | `enum` | `off` | `scope` | direct messages between domains: off is central-only but asks, shadow logs what on would do, stop refuses every domain-to-domain send |
| `messages.direct.to_pr_owners` | `bool` | `true` | `scope` | when on, every domain may send the direct kinds to a PR-owner domain |
| `messages.direct.allow` | `map` | `unset` | `scope` | further pairs that may send the direct kinds when on, as <from>=<to>[,<to>...], * for any domain |
| `messages.direct.stale` | `enum` | `pull` | `scope` | pull lists a stale owed direct message; inbox also copies it once to central's inbox |
| `messages.direct.stale_after` | `duration` | `4h` | `scope` | how long a direct message may stay owed before it is stale; shorter than messages.expire_after |
| `messages.direct.per_pair_day` | `integer` | `20` | `scope` | direct sends from one domain to another in 24 hours |
| `messages.direct.per_sender_day` | `integer` | `100` | `scope` | direct sends from one domain to all domains in 24 hours |
| `messages.direct.wake_per_receiver_day` | `integer` | `15` | `scope` | direct sends that wake one domain in 24 hours |
| `messages.direct.max_depth` | `integer` | `8` | `scope` | the deepest reply on a direct chain |
| `messages.direct.max_rounds` | `integer` | `unset` | `scope` | woken rounds on a chain without central before it is held; unset is 3, or 6 with a PR-owner domain |
| `audit.level` | `enum` | `by-class` | `repo` | the audit level |
| `audit.classes` | `map` | `{"routine":"trust","standard":"sample","guarded":"full"}` | `repo` | the level for each PR class under by-class |
| `audit.sample` | `integer` | `10` | `repo` | 1 in N task receipts audited under sample |
| `audit.outside` | `enum` | `adaptive` | `scope` | the least level for an executor outside the scope |
| `audit.setup` | `text` | `unset` | `repo` | shell command run in the fresh audit worktree before the check |
| `audit.adaptive_after` | `integer` | `5` | `repo` | clean audits before adaptive drops to sampling |
| `audit.trusted_sample` | `integer` | `10` | `repo` | 1 in N once an agent is trusted |
| `audit.timeout` | `integer` | `3600` | `repo` | seconds the setup, and then the command, may each run |
| `audit.git_timeout` | `integer` | `60` | `repo` | seconds for git's plain reads during an audit |
| `audit.fetch_timeout` | `integer` | `600` | `repo` | seconds for a fetch or the worktree checkout |
| `audit.unshallow_timeout` | `integer` | `1200` | `repo` | seconds for unshallowing a shallow clone |
| `audit.output_tail` | `integer` | `3000` | `repo` | characters of output kept with a mismatch or a failed setup |
| `writes.refuse_before` | `bool` | `false` | `scope` | refuse a write before it happens (opt-in) |
| `domains.<name>.prs` | `text` | `self` | `scope` | who manages a domain's PRs: self, or another domain |
| `gates.<name>.timeout` | `duration` | `30m` | `repo` | how long a triggered gate waits for its result before it reads unavailable |
| `gates.<name>.unavailable` | `enum` | `proceed` | `repo` | whether an unavailable gate blocks the PR |
| `gates.<name>.wait` | `bool` | `true` | `repo` | whether the PR waits on the gate at all |
| `gates.<name>.skippable` | `bool` | `false` | `repo` | whether the person may skip the gate from the Merge card |
| `report.freshness` | `enum` | `always` | `scope` | when a brief may be skipped: always, on-pull or max-age:<minutes> |
| `report.github` | `bool` | `false` | `scope` | whether a brief reads live PR state from GitHub by default |
| `title` | `text` | `unset` | `scope` | the page title |
| `timezone` | `text` | `unset` | `scope` | the timezone the page shows times in |
| `answerers` | `list` | `unset` | `scope` | Tailscale logins that may answer on the page |
| `github_logins` | `map` | `unset` | `scope` | each answerer's GitHub login, as <tailscale login>=<github login> |
| `pr_owners` | `map` | `unset` | `scope` | a domain that owns PR work, as <owner/repo>=<domain> or *=<domain> |
| `central_wake` | `enum` | `default` | `scope` | which messages wake central |
| `central_pull` | `enum` | `ask` | `scope` | when central pulls its messages on its own |
| `page_wake` | `enum` | `follow` | `scope` | always: a page action wakes the thread that owns it; follow: central follows central_wake |
| `deploy` | `enum` | `ask` | `scope` | deploy policy; loosening it waits for the person on the page |
| `routing.default` | `text` | `subagent` | `scope` | the strategy a task dispatched without --strategy uses |
| `strategies.<name>.kind` | `enum` | `unset` | `scope` | how a strategy runs a task; subagent and outsourced are built in under their own names |
| `strategies.<name>.provider` | `enum` | `taskmarket` | `scope` | the adapter an outsourced strategy posts tasks through |
| `strategies.<name>.command` | `list` | `unset` | `scope` | the adapter program and its arguments, for provider command or kind command |
| `strategies.<name>.trust.rule` | `enum` | `unset` | `scope` | the trust rule a kind command strategy settles by |
| `strategies.<name>.trust.floor.min_completed_jobs` | `integer` | `5` | `scope` | the fewest completed jobs a reviewer needs for review-rule work to count |
| `strategies.<name>.trust.floor.min_rating` | `rating` | `3` | `scope` | the lowest rating, out of 5, a reviewer needs for review-rule work to count |
| `strategies.<name>.trust.worker_floor.min_completed_jobs` | `integer` | `unset` | `scope` | the fewest completed jobs, as Task Market counts them, a worker needs to take a task; unset sets none |
| `strategies.<name>.trust.worker_floor.min_rating` | `rating` | `unset` | `scope` | the lowest rating, out of 5, a worker needs to take a task; unset sets none |
| `strategies.<name>.trust.classes.<class>.reviewer` | `enum` | `any` | `scope` | who may review a task of this class: any reviewer above the floor, a named one, or a panel |
| `strategies.<name>.trust.classes.<class>.reviewers` | `list` | `unset` | `scope` | the reviewers a named or panel class allows, as the provider names them; a Task Market panel takes 2 to 10 distinct wallets |
| `strategies.<name>.trust.classes.<class>.quorum` | `integer` | `unset` | `scope` | how many of a panel class's reviewers must agree; unset is all of them; Task Market takes a majority up to all |
| `strategies.<name>.trust.classes.<class>.floor.min_completed_jobs` | `integer` | `unset` | `scope` | this class's completed-jobs floor; unset uses the strategy's |
| `strategies.<name>.trust.classes.<class>.floor.min_rating` | `rating` | `unset` | `scope` | this class's rating floor, out of 5; unset uses the strategy's |
| `strategies.<name>.trust.classes.<class>.worker_floor.min_completed_jobs` | `integer` | `unset` | `scope` | this class's worker completed-jobs floor; unset uses the strategy's |
| `strategies.<name>.trust.classes.<class>.worker_floor.min_rating` | `rating` | `unset` | `scope` | this class's worker rating floor, out of 5; unset uses the strategy's |
| `strategies.<name>.network` | `text` | `unset` | `scope` | the Task Market network a dispatch posts to unless --network names one; it needs a block under networks, or the flat keys; unset, dispatch refuses |
| `strategies.<name>.cli` | `list` | `["taskmarket"]` | `scope` | the Task Market CLI and any leading arguments, e.g. node,/path/to/dist/index.js |
| `strategies.<name>.networks.<network>.cli` | `list` | `unset` | `scope` | the Task Market CLI on this network; unset uses the strategy's |
| `strategies.<name>.networks.<network>.project` | `integer` | `unset` | `scope` | the Task Market project on this network the taskmarket provider posts through, as a workflow whose work step a review step gates |
| `strategies.<name>.networks.<network>.evaluator` | `address` | `unset` | `scope` | the wallet named as evaluator on each task posted on this network; its verdict reviews and pays the task |
| `strategies.<name>.networks.<network>.appeal_window` | `hours` | `unset` | `scope` | hours after the evaluator's verdict before it can be finalized and paid, for each task posted on this network; needs evaluator; unset is the market's default, 24h |
| `strategies.<name>.networks.<network>.review_reward` | `amount` | `unset` | `scope` | what the review step of a project workflow on this network pays its reviewer, from the project budget |
| `strategies.<name>.networks.<network>.spend.runner_cap` | `amount` | `unset` | `scope` | the largest reward one task dispatched on this network may carry; unset refuses none |
| `strategies.<name>.networks.<network>.spend.budget` | `amount` | `unset` | `scope` | the most this strategy's tasks on this network may cost together: a dispatch counts those in flight, a confirm the payouts; unset refuses none on a test network and every dispatch where money is real |
| `strategies.<name>.duration` | `duration` | `72h` | `scope` | how long a posted task stays open when the task names no deadline |
| `strategies.<name>.timeout` | `integer` | `300` | `scope` | seconds one adapter call may run |
| `strategies.<name>.spend.runner_cap` | `amount` | `unset` | `scope` | the largest reward one dispatched task may carry; unset refuses none; deprecated for a taskmarket strategy, read as its network's block |
| `strategies.<name>.evaluator` | `address` | `unset` | `scope` | deprecated: read as networks.<network>.evaluator for the strategy's network |
| `strategies.<name>.project` | `integer` | `unset` | `scope` | deprecated: read as networks.<network>.project for the strategy's network |
| `strategies.<name>.review_reward` | `amount` | `unset` | `scope` | deprecated: read as networks.<network>.review_reward for the strategy's network |
| `strategies.<name>.review_loop.max_rounds` | `integer` | `0` | `scope` | the most review rounds a project run's review loop takes, each fix a revision of the work task; 0 runs one review with no loop; at most 3 unless review_loop.on_exhausted is new_task |
| `strategies.<name>.review_loop.on_exhausted` | `enum` | `refund` | `scope` | what a review loop does when a work task's 2 revisions run out without an accept: refund it, or chain a fresh work task for the next rounds |
| `strategies.<name>.review_loop.reject_fee_bps` | `integer` | `2000` | `scope` | the share of the reward, in basis points, a delivery the loop rejects pays its worker |
| `strategies.<name>.entries` | `integer` | `unset` | `scope` | the competing entries a ranked project run asks for: a bounty a ranking review ranks, whose rank-1 entrant is hired to build its entry through the review loop; unset runs no ranking; needs review_loop.max_rounds of 1 or more |
| `strategies.<name>.entries_hours` | `integer` | `1` | `scope` | whole hours a ranked run's entries step stays open; the ranking review opens when it closes |
| `strategies.<name>.spend.budget` | `amount` | `unset` | `scope` | the most this strategy's tasks may cost together: a dispatch counts those in flight, a confirm the payouts; unset refuses every dispatch with a reward, except on a test network; deprecated for a taskmarket strategy, read as its network's block |
| `strategies.<name>.payout` | `enum` | `confirm` | `scope` | confirm: the market pays only when podio task confirm does; auto: the market pays on its own and confirm verifies |
| `hosts.connect_timeout` | `duration` | `6s` | `scope` | how long ssh waits to connect to a host |
| `hosts.probe_timeout` | `duration` | `25s` | `scope` | how long one host's health probe may run |
| `hosts.disk_warn_percent` | `integer` | `10` | `scope` | a disk with less than this percent free is a warning |
| `kit.pull_timeout` | `duration` | `60s` | `scope` | how long one host's fast-forward of the kit may run |
| `install.timeout` | `duration` | `120s` | `scope` | how long one step of a host's binary install (a copy or a remote script) may run |
| `status.first_port` | `integer` | `8780` | `scope` | the first local port a status page may take |
| `status.ports` | `integer` | `200` | `scope` | how many ports from status.first_port a status page may take |
| `page.changes_shown` | `integer` | `12` | `scope` | how many recent changes the status page lists |
| `page.decided_shown` | `integer` | `5` | `scope` | how many recent answers the status page lists |
| `pull.stale_after` | `duration` | `24h` | `scope` | when an open decision or unanswered message counts as stale in a pull |
| `pull.stall_after` | `duration` | `2h` | `scope` | idle, waiting or blocked this long counts as stalled |
| `pull.overdue_after` | `duration` | `2h` | `scope` | when an hourly pull that hasn't arrived is a problem on the page |
| `build.github_reserve_percent` | `integer` | `5` | `scope` | a build skips GitHub reads below this percent of the rate limit left |
| `build.github_parallel` | `integer` | `8` | `scope` | how many GitHub queries (50 PRs each) a build runs at once |
| `skills.<name>.pin` | `pin` | `unset` | `scope` | the version and files hash of the kit skill this scope runs; moved only by podio skill update |
| `skills.release.nudge_after` | `text` | `24h` | `scope` | how long a PR the release skill covers sits idle before it nudges the author |
| `notify.skill` | `text` | `unset` | `scope` | the skill folder that sends a notification; unset, podio says nothing about how |
| `notify.level` | `enum` | `default` | `scope` | which new items for the person get a notification: never, urgent ones only, or all |
| `notify.tool` | `text` | `unset` | `scope` | the program that sends a notification, run by the page with no agent; it runs only once the person turns it on there |
| `notify.gather` | `duration` | `2m` | `scope` | how long the page lets new items gather before its tool sends them; without a tool it does nothing |
| `publish.skill` | `text` | `unset` | `scope` | the skill folder that publishes anything not covered by a per-type skill |
| `publish.types.<type>.skill` | `text` | `unset` | `scope` | the skill folder that publishes this type; page and file are built in, setting a new type adds it |
| `publish.expires` | `duration` | `7d` | `scope` | how long a published path stays up unless --expires says otherwise |
| `publish.visibility` | `enum` | `private` | `scope` | who can see a published path: private is the tailnet only, public is the internet |
| `publish.public_expires` | `duration` | `24h` | `scope` | how long a public published path stays up unless --expires says otherwise; shorter than publish.expires |

`approvals.allow.<kind>.<class>` is not a key here: it is a page-set record that `podio config` and `podio security` refuse, saved and revoked only from the page ([page.md](page.md), Always allow) and kept in `~/.config/podio/security.json` per scope. The only kind is `approve`; guarded, `unknown` and `unclassified` classes are refused.

## Types

- `duration`: whole seconds, or a number with `s`, `m`, `h` or `d` (`90`, `15m`, `24h`), no leading zero. At least 1. `messages.expire_after` also takes `never`. `messages.direct.mode` is also set by its short name, `podio config set messages.direct on`; `messages.direct.stale_after` must be shorter than `messages.expire_after`, and setting either so it isn't is refused.
- `integer`: a whole number within the key's range.
- `bool`: `true` or `false`.
- `enum`: one of the key's words. `report.freshness` takes `always`, `on-pull` or `max-age:<minutes>`.
- `list`: comma-separated text on the command line, an array in storage, each item one of the key's words. `page.person` takes `rulesets`, `workflows`, `secrets` and `accept` (see [page.md](page.md)). `answerers` may be empty.
- `time-of-day`: `HH:MM`, 24 hours.
- `map`: `name=value` pairs on the command line, an object in storage. `github_logins` and `pr_owners` may be empty; an empty `pr_owners` clears it.
- `text`: a non-empty string. `unset` in the default column means the key does nothing until set.
- `amount`: a decimal string such as `5` or `2.50`.
- `hours`: a number of hours from one second up to 720 (Task Market stores whole seconds and refuses more than 720 hours), a decimal string such as `0.1` or a number such as `24`.
- `rating`: a number from 0 to 5, such as `3` or `4.5`.
- `address`: an EVM address, `0x` and 40 hex digits.
- `pin`: `{version, hash}`, a skill's whole-number version and the 64-hex files hash ([skills.md](skills.md#pins)). No command line form: `config set` and `config key=value` refuse it.

`domains.<name>.prs` stands for one key per domain, `strategies.<name>.*` for one set per strategy ([task.md](task.md#strategies)) and `strategies.<name>.trust.classes.<class>.*` for one set per risk class under it ([trust floors](task.md#trust-floors)), `gates.<name>.*` for one set per gate a repo declares under `gates:` ([repo-config.md](repo-config.md#gates)), and `skills.<name>.pin` for one pin per kit skill ([skills.md](skills.md)). A gate's `timeout` takes only `s`, `m` or `h` (`90s`, `30m`, `2h`), as the running engine reads it.

## Writes

By default the tool guard records a write its thread's profile would refuse (`guard.would_deny`) and lets it through. Where a scope sets `writes.refuse_before: true`, the guard refuses such a write before it happens, and asks the repo's gate (`garita policy`, per path, against the default branch as last fetched) whether the write needs a person: `refuse` refuses, `ask` asks the person, `allow` lets it through. A gate that answers that it couldn't read its policy lets the write through, logged as `hook.error`; a gate podio couldn't get an answer from refuses, since the scope asked for writes to be checked. It needs garita 0.6.4 or later. podio tries the gate when the setting is turned on and leaves it off if the gate can't answer, and `podio doctor` tries it again while it is on. `PODIO_GARITA` names the garita podio runs, here and for a PR's verdict, by its full path (unset: `garita` on `PATH`). Anything else is refused: here as a gate podio couldn't get an answer from, for a verdict as no answer.

## Names

The scope settings the running engine kept at the top of the store's meta (`title` to `deploy` in the table) keep those names and that place, so the page and the store's ownership checks read them where they always did.

`strategies.<name>.trust.rule` was `strategies.<name>.trust`: the floors nest under `trust` (RFC-6 section 4), so the rule moved beside them. A rule stored under the old name is read as the new one, and moves there when a key under `trust` is set.

`strategies.<name>.project`, `evaluator`, `review_reward`, `spend.runner_cap` and `spend.budget` were set once per strategy. A Task Market strategy reads them per network, from `strategies.<name>.networks.<network>.*` ([task.md](task.md#one-strategy-many-networks)); the flat keys are read as the block of the strategy's `network`, and a block for that network wins over them. `podio config` and `podio config --defaults` list the flat keys a taskmarket strategy still sets under `deprecated` (`{key, use}`), and `podio config get` marks one with `deprecated`. A command provider's `spend.*` stay flat.

`audit.level` was `audit.strategy` (RFC-6). The old name is read as an alias wherever the new one is absent, and the repo config schema accepts both; setting both to different values is an error.

## Notify and publish

podio decides when to notify and what to say, and what to publish. How it is delivered is yours, named in config; podio knows no transport. There are two ways:

- **A skill** is instructions an agent follows: the orchestrator runs it, when it next pulls. The command's output names it.
- **A tool** is a program the page runs, with no agent and no context, at a time you can predict. Only notifications take one.

A scope has one sender. With a tool turned on it is the page; without one it is the orchestrator, with the skill. Both mark what they announce in the same list, so changing over repeats nothing.

- **The tool.** `notify.tool` names the program by its absolute path. It reads one JSON object on stdin, `{scope, title, message, link, urgency}` (`link` may be null, `urgency` is `urgent` or `normal`), and exits 0 once it is sent; it has 30 seconds. Naming a tool runs nothing. The person turns it on under Security settings with their passkey, which stores `notify_tool` (`<sha256> <path>`) in `security.json`. If the file changes, the page stops running it, holds what is new and lists the problem until the person turns it on again. The page runs its own copy of the approved bytes (`~/.config/podio/tools/<sha256>`), so a tool names other files by their full path, not beside itself. The fingerprint covers that file alone, not the programs it calls.
- **When the page sends.** It looks every 15 seconds. New items gather until the oldest is `notify.gather` old (`2m`), then go out together under the rules below; one settled before that is never announced. `podio pull` then prints `notify: []`, and `podio notify` queues its message for the page (at most 50) and prints `{"queued": true, "sender": "page"}`, with `held` naming the reason while the tool can't run. A message queued for over 5 minutes is listed as a problem; it stays queued until the page sends it, or the next pull prints it once the tool is off. A tool that fails is run again on the next two looks, then `notify.failed` is logged and the page lists the problem until a later one is sent. A tool that times out or fails after it delivered may therefore repeat a message.

- `notify.skill` names the skill that sends a notification; unset, entries carry `"skill": null`. `notify.level` is `never`, `urgent` or `default` (every new item, and the default: few items are ever marked urgent, so at `urgent` a scope is silent until someone notices). A scope store written by an older engine may hold the level as a top-level `notify` value; it is read as `notify.level` when that is unset.
- **When.** `podio pull` ends with a `notify: [...]` line, a JSON array with one entry per new item on the person's "For you" list: open decisions and the person's open todos (the same list the page and `podio waiting` show; an ejected merge card is the domain's). Entry: `{skill, urgency, title, message, link, key}`: `urgency` is `urgent` for a `--urgent` decision or todo, else `normal`; `title` is `Needs you` for a decision and `For you` for a todo, prefixed `Urgent: ` when urgent; `message` is the item's title; `link` is the scope page URL when a build has recorded it; `key` is `d:<id>` or `t:<id>`. More than three entries at once become one `{... "message": "N new items need you", "key": null}`.
- **At most once.** The store's meta keeps the current list's keys as `pushed`. The first pull with no `pushed` list seeds it and notifies nothing. Each later pull marks its new items pushed in the same write that computes them, whether or not the level lets them through, so lowering the level later never announces old items. Delivery is at most once: an entry lost after that write (the process dies, or the caller doesn't run the skill) is not offered again. The item itself stays on the page and in `podio waiting`. A pull with a notify entry is not "nothing new". Each entry printed is logged as a `notify.emitted` event (state.md), in a second write right after, so a crash between the two loses the record as it loses the entry.
- `podio notify --title T [--link URL] [--urgent] "<message>"` is central's alone (a domain asks central). It prints `{"notify": {...}}` in the same shape with `key: null`, or `{"sent": false, "reason": ...}` when `notify.level` filters it. The page's policy line shows the level as `Notify`.
- `publish.skill` is the default skill for any type; `publish.types.<type>.skill` overrides it per type. `page` (an HTML file, or a folder with `index.html`) and `file` are built in; setting `publish.types.<new>.skill` adds a type.
- `podio publish <path> [--type T] [--expires <dur>] [--visibility private|public]` prints `{"publish": {"skill", "type", "path", "expires", "visibility"}}` with the absolute path; the type defaults to `page` or `file` from the path. podio only records the choice; the skill does the hosting.
- `visibility` is the flag, else `publish.visibility` (`private`: the tailnet only; `public`: the internet). `expires` is the flag, else `publish.public_expires` when the visibility is public, else `publish.expires`: a public path gets the short default so it doesn't stay on the internet by accident, and an explicit `--expires` always wins. The flag takes a whole number and `m`, `h` or `d` (`30m`, `24h`, `7d`).
- A missing path, an unknown type, no skill set or a bad `--expires` prints `{"published": false, "reason": ...}` and exits 3. A `--visibility` other than `private` or `public` is a usage error.
- **Which login agents push with.** Agents can share a git config (`GIT_CONFIG_GLOBAL`) whose credential helper answers for the identity they act as. A machine says so with `podio security set agent_git "<that file> <the helper>"`, the helper as the file names it. `podio doctor`, run where `GIT_CONFIG_GLOBAL` is that file, then fails unless the helpers git would ask for github.com are that one alone: every `credential.helper` and `credential.<url>.helper` line that covers github.com or a path under it, in all git reads there (the system config, that file, what they include, and `GIT_CONFIG_COUNT` or `GIT_CONFIG_PARAMETERS`), where an empty value starts the list again. So an empty `helper =` line first in the agents' section shuts out a system one. The report names the program of the helper it found, never its arguments, where it comes from, and the fix. A repo's own config isn't checked. No helper is run. `GIT_CONFIG` is ignored, since only `git config` obeys it and a push doesn't. Without the setting it says nothing. With another `GIT_CONFIG_GLOBAL` or none, no check fails, since a person's own config is theirs, and a line under `notes` says the agents' login wasn't checked and how to check it. Only the machine it runs on is checked. `agent_git` is machine-wide, in `~/.config/podio/security.json`, and never takes a passkey.
- `podio doctor` lists an unset `notify.skill` or `publish.skill` under `notes`.
- **Silence is said.** When at least 5 items arrived for the person in 3 days and waited 2 hours or more, the first of them over a day ago, and no `notify.emitted` in that time, `podio doctor` fails and the page lists a problem, naming the likely cause: no skill, a level of `urgent`, or a pull that isn't printing its line. `never` asks for silence and isn't reported. podio can't see whether the skill's message arrived, only that it handed one over.

## Commands

- `podio config --defaults` prints every key as JSON: its type, default, where it can be set, the effective value and the source (`repo`, `scope` or `default`).
- `podio config get <key>` prints one key the same way.
- `podio config set <key> <value>` sets a key in the scope's store, validated by its type. It is central's, and refuses a key whose `where` is `repo` (set those in `.podio/config.yml`).
- `--repo OWNER/REPO` on `get` and `--defaults` adds that repo's config as the first layer.
- `podio config key=value ...` sets each key as `set` does, in order, in one write, and prints the scope's settings and policy; `podio config` alone prints them. A field that fails stops the whole write.
- `skills.<name>.pin` is not set with `config`: `podio skill update <name> --accept` moves it, at once for a change confined to `summary`, otherwise through a decision only the page answers, the same path a loosened policy takes (it needs `answerers`; with none the pin stays and the command says so). The first launch with a skill records it when the scope has none. See [skills.md](skills.md).
- `podio config remove-strategy <name>...` removes each named strategy and every key under it (`strategies.<name>.*`) from the scope's store in one write, and logs the change. It is central's. A strategy is stored as `strategies.<name>` in the store's meta, so names are exact: there is no pattern. If any name has no stored block (a built-in `subagent` or `outsourced` that nothing overrides counts), the command is refused with exit 1, names the missing ones, and removes nothing. It also refuses to remove the strategy `routing.default` names. Repeated names count once. No other key is touched; a removed strategy reads as if it was never set. It prints `{"removed": [names]}`.
- `release` is gone: it is an unknown key, release work belongs to a release-skill domain, and a store that still holds a top-level `release` is read as before and ignores it. Central removes the stored key with `podio config unset release`, which logs the change.
- `deploy` is policy: a stricter value applies at once, a looser one becomes a decision the person confirms on the page (it needs `answerers`). Only the page answers it (one of its offered replies, from an answerer with a passkey session and a fresh passkey step-up, `spec/page.md`), and the page applies the chosen value in the same write. `podio policy` and `podio build` apply any confirmed decision not yet applied; `podio policy` reports the policy, and `podio policy --confirm` asks the person to confirm loosened values set before the page could confirm them.
- `merge` and `guard` are gone: merging reads the repo's CI gate verdict on the exact PR head (RFC-5 section 3), and who must approve which paths is the gate's config. `merge_owners`, `accept_repos` and `apply_repos` are gone too. Whatever a repo's gate requires, a PR in the `protected` or `guarded` class is the person's to merge (`merged_by: user`, and it needs a person on the page). So is a class an older store still lists under the retired `guard` key; that list only adds classes and cannot be set. One carve-out, for `protected` PRs only (any other class merges under the normal policy and `pr agent-merge` refuses it): a PR is agents' to merge (`merged_by: domain`) despite `protected` when every path it changes is a GitHub Actions workflow (under `.github/workflows/`, except a release workflow: one whose file name contains `release` or `publish`, or that runs on `release`, `create`, `workflow_call`, `workflow_run`, a `push` with `tags` or `tags-ignore`, or a `push` with no branch filter whose text tests `refs/tags` or `ref_type`, at the PR's head or base) or an agent-rules doc (a file named `AGENTS.md` or `CLAUDE.md` at any depth), no other guarded class is on it, its class isn't `unknown`, and the scope's `merge` isn't `person`. Any other path (git hooks, rulesets, `CODEOWNERS`, secrets, release config, a record whose status moves to Accepted, or anything else) keeps it the person's, and so does a PR whose file list podio doesn't hold. Releases, rulesets, branch protection, secrets and a record's move to Accepted stay the person's. Such a PR merges only through `podio pr agent-merge` (see [state.md](state.md#prs-tracked-pull-requests)), at its head, once every required check is green there and an independent agent reviewed that exact head clean; the page lists what merged this way ([page.md](page.md)). The trade-off: a PR that edits `.github/workflows/` runs its own edited workflows on its head, so it can skip or weaken the very checks it must pass; for such a PR "every required check is green" proves little, the independent review is the real guard, and what merges changes the CI that gates every later PR.
- Older top-level verbs run natively and never reach `PODIO_FALLBACK`: `podio settings get <key>` is `config get`, `podio roster` is `thread list`, `podio dispatch` is refused with exit 2 and `{refused, why, replaced_by: "podio task dispatch <file>"}`, so an old verb never posts a paid task. `podio domain [list]` and `podio domains` print the roster's domain threads. `podio where` prints `{scope, state_root, state_dir, store, store_exists, config_root, kit}` and `podio state-dir` prints `{state_dir}` (the state root without a scope). `podio strategy` lists the built-in and configured strategy names, and `podio strategy show <name>` prints `{name, kind, trust, provider, timeout_secs, block}`, or `{name, block, unresolved}` when a configured block does not resolve.
