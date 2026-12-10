# Configuration keys

Status: draft. Source: RFC-5 section 6; the registry is `crates/podio-cli/src/settings.rs`, and a test keeps this table equal to it.

Every number the engine uses is a key with a default. A key is read from **repo config** (`.podio/config.yml`, on the repo's default branch), then **scope config** (the scope store's meta), then its **default**, where the key allows that layer (the `where` column). A value of the wrong type is not skipped: the layer that set it answers with `value: null`, `invalid: true` and its `problems`, because the engine does not fall back past a bad setting. An invalid `audit.level` reads as `full`, which is what the audit runs.

| Key | Type | Default | Where | What it sets |
|---|---|---|---|---|
| `page.merged_window` | `duration` | `24h` | `scope` | how far back the merged list reaches |
| `page.stale_after` | `duration` | `24h` | `scope` | when a quiet domain item becomes a card |
| `page.merged_reset` | `time-of-day` | `unset` | `scope` | daily reset time for the merged list; replaces the window when set |
| `page.person` | `list` | `["rulesets and branch protection","workflows that gate merges or releases","secrets and release or publish config","a record's Status moving to Accepted"]` | `scope` | what makes a card for the person |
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
| `report.freshness` | `enum` | `always` | `scope` | when a brief may be skipped: always, on-pull or max-age:<minutes> |
| `report.github` | `bool` | `false` | `scope` | whether a brief reads live PR state from GitHub by default |

## Types

- `duration`: whole seconds, or a number with `s`, `m`, `h` or `d` (`90`, `15m`, `24h`). At least 1.
- `integer`: a whole number within the key's range.
- `bool`: `true` or `false`.
- `enum`: one of the key's words. `report.freshness` takes `always`, `on-pull` or `max-age:<minutes>`.
- `list`: comma-separated text on the command line, an array in storage.
- `time-of-day`: `HH:MM`, 24 hours.
- `map`: `name=value` pairs on the command line, an object in storage.
- `text`: a non-empty string. `unset` in the default column means the key does nothing until set.

`domains.<name>.prs` stands for one key per domain.

## Writes

By default the tool guard records a write its thread's profile would refuse (`guard.would_deny`) and lets it through. Where a scope sets `writes.refuse_before: true`, the guard refuses such a write before it happens, and asks the repo's gate (`garita policy`, per path, against the default branch as last fetched) whether the write needs a person: `refuse` refuses, `ask` asks the person, `allow` lets it through. A gate that answers that it couldn't read its policy lets the write through, logged as `hook.error`; a gate podio couldn't get an answer from refuses, since the scope asked for writes to be checked. `PODIO_GARITA` names the gate binary (default `garita` on `PATH`).

## Names

`audit.level` was `audit.strategy` (RFC-6). The old name is read as an alias wherever the new one is absent, and the repo config schema accepts both; setting both to different values is an error.

## Commands

- `podio config --defaults` prints every key as JSON: its type, default, where it can be set, the effective value and the source (`repo`, `scope` or `default`).
- `podio config get <key>` prints one key the same way.
- `podio config set <key> <value>` sets a key in the scope's store, validated by its type. It is central's, and refuses a key whose `where` is `repo` (set those in `.podio/config.yml`).
- `--repo OWNER/REPO` on `get` and `--defaults` adds that repo's config as the first layer.
- `podio config` with no arguments, or with `key=value` fields, is the running engine's and is handed to it.
