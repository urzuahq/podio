# Configuration keys

Status: draft. Source: RFC-5 section 6; the registry is `crates/podio-cli/src/settings.rs`, and a test keeps this table equal to it.

Every number the engine uses is a key with a default. A key is read from **repo config** (`.podio/config.yml`, on the repo's default branch), then **scope config** (the scope store's meta), then its **default**, where the key allows that layer (the `where` column). A value of the wrong type is not skipped: the layer that set it answers with `value: null`, `invalid: true` and its `problems`, because the engine does not fall back past a bad setting. An invalid `audit.level` reads as `full`, which is what the audit runs.

| Key | Type | Default | Where | What it sets |
|---|---|---|---|---|
| `page.merged_window` | `duration` | `24h` | `scope` | how far back the merged list reaches |
| `page.stale_after` | `duration` | `24h` | `scope` | when a quiet domain item becomes a card |
| `page.merged_reset` | `time-of-day` | `unset` | `scope` | daily reset time for the merged list; replaces the window when set |
| `page.person` | `list` | `["rulesets","workflows","secrets","accept"]` | `scope` | which categories make a card for the person |
| `page.gate_check` | `text` | `records` | `scope` | the check run on a PR head whose output or artifact is the gate's report |
| `page.gate_artifact` | `text` | `garita-report` | `scope` | the workflow-run artifact that holds the gate's JSON report |
| `page.session_ttl` | `duration` | `12h` | `scope` | how long a passkey sign-in on the page lasts |
| `page.github_every` | `duration` | `60s` | `scope` | how often the page server re-reads GitHub for its cards |
| `page.sign` | `bool` | `false` | `scope` | whether the page signs each action, and the passkey signs answers, accepts and approvals |
| `page.verify` | `enum` | `warn` | `scope` | whether doctor reports a page record that doesn't verify, or fails on it |
| `page.verify_since` | `text` | `unset` | `scope` | the RFC 3339 time from which a page record without a signature counts as unverified |
| `page.broker_socket` | `text` | `unset` | `scope` | the page broker's Unix socket; unset is /run/podio/<scope>/page.sock |
| `page.broker_uid` | `integer` | `unset` | `scope` | the only uid the page broker takes connections from; unset is the podio-page user's |
| `messages.expire_after` | `duration` | `24h` | `scope` | when an unanswered message expires |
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
| `release` | `enum` | `deploy` | `scope` | who releases: the deploy thread or the domain; loosening it waits for the person on the page |
| `routing.default` | `text` | `subagent` | `scope` | the strategy a task dispatched without --strategy uses |
| `strategies.<name>.kind` | `enum` | `unset` | `scope` | how a strategy runs a task; subagent and outsourced are built in under their own names |
| `strategies.<name>.provider` | `enum` | `taskmarket` | `scope` | the adapter an outsourced strategy posts tasks through |
| `strategies.<name>.command` | `list` | `unset` | `scope` | the adapter program and its arguments, for provider command or kind command |
| `strategies.<name>.trust` | `enum` | `unset` | `scope` | the trust rule a kind command strategy settles by |
| `strategies.<name>.network` | `text` | `base-sepolia` | `scope` | the Task Market network the taskmarket provider posts to |
| `strategies.<name>.cli` | `list` | `["taskmarket"]` | `scope` | the Task Market CLI and any leading arguments, e.g. node,/path/to/dist/index.js |
| `strategies.<name>.duration` | `duration` | `72h` | `scope` | how long a posted task stays open when the task names no deadline |
| `strategies.<name>.timeout` | `integer` | `300` | `scope` | seconds one adapter call may run |
| `strategies.<name>.spend.runner_cap` | `amount` | `unset` | `scope` | the largest reward one dispatched task may carry; unset refuses none |
| `hosts.connect_timeout` | `duration` | `6s` | `scope` | how long ssh waits to connect to a host |
| `hosts.probe_timeout` | `duration` | `25s` | `scope` | how long one host's health probe may run |
| `hosts.disk_warn_percent` | `integer` | `10` | `scope` | a disk with less than this percent free is a warning |
| `kit.pull_timeout` | `duration` | `60s` | `scope` | how long one host's fast-forward of the kit may run |
| `status.first_port` | `integer` | `8780` | `scope` | the first local port a status page may take |
| `status.ports` | `integer` | `200` | `scope` | how many ports from status.first_port a status page may take |
| `page.changes_shown` | `integer` | `12` | `scope` | how many recent changes the status page lists |
| `page.decided_shown` | `integer` | `5` | `scope` | how many recent answers the status page lists |
| `pull.stale_after` | `duration` | `24h` | `scope` | when an open decision or unanswered message counts as stale in a pull |
| `pull.stall_after` | `duration` | `2h` | `scope` | idle, waiting or blocked this long counts as stalled |
| `pull.overdue_after` | `duration` | `2h` | `scope` | when an hourly pull that hasn't arrived is a problem on the page |
| `build.github_reserve_percent` | `integer` | `5` | `scope` | a build skips GitHub reads below this percent of the rate limit left |
| `build.github_parallel` | `integer` | `8` | `scope` | how many PRs a build reads from GitHub at once |

## Types

- `duration`: whole seconds, or a number with `s`, `m`, `h` or `d` (`90`, `15m`, `24h`), no leading zero. At least 1. `messages.expire_after` also takes `never`.
- `integer`: a whole number within the key's range.
- `bool`: `true` or `false`.
- `enum`: one of the key's words. `report.freshness` takes `always`, `on-pull` or `max-age:<minutes>`.
- `list`: comma-separated text on the command line, an array in storage, each item one of the key's words. `page.person` takes `rulesets`, `workflows`, `secrets` and `accept` (see [page.md](page.md)). `answerers` may be empty.
- `time-of-day`: `HH:MM`, 24 hours.
- `map`: `name=value` pairs on the command line, an object in storage. `github_logins` and `pr_owners` may be empty; an empty `pr_owners` clears it.
- `text`: a non-empty string. `unset` in the default column means the key does nothing until set.
- `amount`: a decimal string such as `5` or `2.50`.

`domains.<name>.prs` stands for one key per domain, `strategies.<name>.*` for one set per strategy ([task.md](task.md#strategies)), and `gates.<name>.*` for one set per gate a repo declares under `gates:` ([repo-config.md](repo-config.md#gates)). A gate's `timeout` takes only `s`, `m` or `h` (`90s`, `30m`, `2h`), as the running engine reads it.

## Writes

By default the tool guard records a write its thread's profile would refuse (`guard.would_deny`) and lets it through. Where a scope sets `writes.refuse_before: true`, the guard refuses such a write before it happens, and asks the repo's gate (`garita policy`, per path, against the default branch as last fetched) whether the write needs a person: `refuse` refuses, `ask` asks the person, `allow` lets it through. A gate that answers that it couldn't read its policy lets the write through, logged as `hook.error`; a gate podio couldn't get an answer from refuses, since the scope asked for writes to be checked. `PODIO_GARITA` names the gate binary (default `garita` on `PATH`).

## Names

The scope settings the running engine kept at the top of the store's meta (`title` to `release` in the table) keep those names and that place, so the page and the store's ownership checks read them where they always did.

`audit.level` was `audit.strategy` (RFC-6). The old name is read as an alias wherever the new one is absent, and the repo config schema accepts both; setting both to different values is an error.

## Commands

- `podio config --defaults` prints every key as JSON: its type, default, where it can be set, the effective value and the source (`repo`, `scope` or `default`).
- `podio config get <key>` prints one key the same way.
- `podio config set <key> <value>` sets a key in the scope's store, validated by its type. It is central's, and refuses a key whose `where` is `repo` (set those in `.podio/config.yml`).
- `--repo OWNER/REPO` on `get` and `--defaults` adds that repo's config as the first layer.
- `podio config key=value ...` sets each key as `set` does, in order, in one write, and prints the scope's settings and policy; `podio config` alone prints them. A field that fails stops the whole write.
- `deploy` and `release` are policy: a stricter value applies at once, a looser one becomes a decision the person confirms on the page (it needs `answerers`). `podio policy` applies confirmed decisions and reports the policy; `podio policy --confirm` asks the person to confirm loosened values set before the page could confirm them.
- `merge` and `guard` are gone: merging reads the repo's CI gate verdict on the exact PR head (RFC-5 section 3), and who must approve which paths is the gate's config. `merge_owners`, `accept_repos` and `apply_repos` are gone too.
