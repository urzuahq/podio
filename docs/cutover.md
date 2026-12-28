# Cutover runbook: shadow week, cutover, rollback

MILE-6 moves a scope from the running engine (a pinned Rust build that hands most commands to the
Python engine through `PODIO_FALLBACK`) to this repo's `podio` with no fallback. urzuahq goes
first. This page covers the three parts: a week of shadow running, the cutover itself, and a
rollback that was rehearsed.

Paths below assume today's layout on central's machine: `~/.local/bin/podio` is a wrapper that
sets `PODIO_FALLBACK`, `PODIO_STATE_ROOT`, `PODIO_STATE_FILE`, `PODIO_HOSTS_FILE`, `PODIO_SPOOL` and
`PODIO_LEGACY_REPO_CONFIG`, then runs `exec "$HOME/.local/lib/podio/podio-<old sha>" "$@"`.

## The pieces

| Piece | What it does |
|---|---|
| `podio` with `PODIO_SHADOW_PRIMARY` set | The shadow wrapper. Every call goes to the primary (today's wrapper), which owns stdout, stderr and the exit code. A read-only form is also run on the candidate in a detached process once the primary is done, and the result goes into `shadow-<day>.jsonl` as one JSON line |
| `PODIO_READ_ONLY=1` | Opens the store read-only, so any write fails. The shadow side always sets it for the candidate |
| `podio shadow report` | Sums up the shadow log: commands seen, outcomes, match rate, top diffs, nightly replays |
| `PODIO_RECORD` + `scripts/shadow_nightly.py` | Covers writes, which can't be diffed live. The primary logs every call. Each night that day's log is replayed through both engines on a snapshot of the store taken the night before |
| `scripts/systemd/podio-shadow-nightly.{service,timer}` | Runs the nightly replay at 00:10 UTC. Not installed |
| `scripts/cutover_conformance.py` | Drives reads and a sequence of record writes through the running engine and this one, each on its own copy of one snapshot of a store, with expiry neutralised, and diffs outputs and resulting stores. Differences are declared and tested, not ignored (section 4) |
| `scripts/shadow_install.sh` | Writes the wrapper files under `$HOME`. It never touches `~/.local/bin/podio` |
| `podio install` | Puts one release binary on every machine `hosts.json` lists and repoints each machine's `~/.local/bin/podio` at it. See "Installing a release binary" |
| `scripts/cutover_rollback_test.sh` | Rehearses shadow → cutover → rollback in a temp HOME with a temp store |

### What gets shadowed

Only the forms in `crates/podio-cli/src/shadow/classify.rs`, and only when stdout isn't a terminal
(an interactive call is passed straight to the primary):

`thread|pr|decision|todo|risk|deploy list`, `page cards --no-github`, `brief --policy`, `log`,
`digest`, `gh-usage`, `waiting`, `owed`, `undelivered`, `messages list`, `inbox` with `--peek` or
`--status`, `learn <domain>` (no lesson text), `spend report`, `proof <id>` (no `--pr`),
`receipt show`, `audit-history`, `guard report`, `prompt`, `placeholders`, `security show`,
`config get` and `config --defaults` (no `--repo`), `task check|redact|show`, `verify`.

Left out on purpose, although some of them sound like reads:

- `brief` records the brief.
- Bare `config` and `policy` rewrite meta.
- `inbox` without `--peek` marks messages read.
- `page cards` without `--no-github`, and anything with `--repo`, `--github` or `--pr`, calls GitHub, and each call is counted to a file.
- `hosts` and `doctor` reach other machines.
- Any form with a `-` argument reads stdin, which the primary consumes.
- Help and version text differs between the engines by design.

Anything that doesn't match a listed form exactly is treated as a write. Two tests hold this:

- A classifier test walks every subcommand in the CLI, with each of its flags and up to three
  positionals, and checks that no write form matches.
- An integration test runs every listed form under `PODIO_READ_ONLY` against a seeded store and
  checks that the store file is unchanged byte for byte.

### How the candidate runs

The candidate runs on the caller's argv, from the caller's working directory, with these settings:

- `PODIO_READ_ONLY=1` and `PODIO_VIA=local`
- no `PODIO_FALLBACK` and no `PODIO_RECORD`
- `gh`, `t3` and `ssh` on its PATH replaced by stubs that exit 97
- a time limit of `PODIO_SHADOW_TIMEOUT` seconds (default 30), after which its process group is killed

At most 32 compares wait at once. Beyond that a case is logged as `dropped`. The candidate's
failures never reach the caller.

Each logged line has an outcome:

| Outcome | Meaning |
|---|---|
| `match` | Both engines gave the same exit, stdout and stderr after masking |
| `diff` | They didn't. The line names the field (`exit`, `stdout` or `stderr`), the JSON path of the first difference and both values at that path |
| `candidate-timeout` / `candidate-error` | The candidate didn't finish within the time limit, or couldn't start |
| `raced` | The store version changed between the primary's run and the candidate's, so the outputs aren't comparable. Not counted in the match rate |
| `too-large` | The primary's output was over 8 MiB. Not compared |
| `dropped` | Too many compares were already waiting |

Masking, applied to both sides:

- JSON is parsed, so key order never counts.
- Every RFC 3339 timestamp becomes `<ts>`, in values and in keys.
- The values of elapsed-time fields become `<elapsed>`: `waiting_hours`, `age*`, `elapsed`,
  `duration`, `took`, and any field ending in `_ms` or `_secs`.
- Arrays keep their order, because the spec doesn't define any of these outputs' lists as
  unordered (`spec/state.md`: a collection is read in `pos` order).

## 1. Install shadow mode

The primary is the current pinned wrapper. The candidate is a release build of `main` that
includes this change.

```sh
# The candidate: a release build of main. The binary is copied by hand here, not with `podio install`,
# because `podio install` rewrites ~/.local/bin/podio and this step must leave it alone.
git -C ~/code/podio fetch origin && git -C ~/code/podio checkout --detach origin/main
cargo build --release --locked --manifest-path ~/code/podio/Cargo.toml
sha=$(git -C ~/code/podio rev-parse --short HEAD)
install -m 0755 ~/code/podio/target/release/podio ~/.local/lib/podio/podio-$sha

# Write the wrapper files. ~/.local/bin/podio is copied to podio.pinned and is otherwise not touched.
~/code/podio/scripts/shadow_install.sh --candidate ~/.local/lib/podio/podio-$sha

# Rehearse rollback on this machine before going live (section 4). It writes only to a temp HOME.
~/code/podio/scripts/cutover_rollback_test.sh --pinned ~/.local/bin/podio.pinned --candidate ~/.local/lib/podio/podio-$sha

# Go live: switch the wrapper.
cp -p ~/.local/lib/podio/shadow ~/.local/bin/podio
```

MILE-6's no-fallback week is measured from the fallback log; `podio fallback report` shows it
(section 2, step 8). The nightly shadow unit (`scripts/systemd/podio-shadow-nightly.*`) is not installed.

The files `shadow_install.sh` writes are shown below. `<HOME>` is your home directory, `<SHA>` the
candidate's short sha, and `<KIT>` the running engine's kit directory: two levels above the
`PODIO_FALLBACK` path in `podio.pinned`, where its tier templates, `prompt-profiles/` and
`profiles.json` live. The engines' binary paths are absolute because the nightly replay runs each
engine with a temp HOME.

`~/.local/bin/podio.pinned` is today's `~/.local/bin/podio`, copied byte for byte. It is the
rollback target.

`~/.local/lib/podio/primary` is the same wrapper with only the `exec` line made absolute:

```sh
#!/bin/sh
export PODIO_FALLBACK=<the Python engine, as in podio.pinned>
export PODIO_STATE_ROOT="$HOME/.local/share/orchestration" PODIO_STATE_FILE=orch.db
export PODIO_HOSTS_FILE="$HOME/.config/orchestration/hosts.json"
export PODIO_SPOOL="$HOME/.local/share/orchestration/spool"
export PODIO_LEGACY_REPO_CONFIG=.orch/config.yml
exec "<HOME>/.local/lib/podio/podio-86fe364" "$@"
```

`~/.local/lib/podio/candidate` is the Rust engine with no fallback. It is also the cutover wrapper:

```sh
#!/bin/sh
export PODIO_STATE_ROOT="$HOME/.local/share/orchestration" PODIO_STATE_FILE=orch.db
export PODIO_HOSTS_FILE="$HOME/.config/orchestration/hosts.json"
export PODIO_SPOOL="$HOME/.local/share/orchestration/spool"
export PODIO_LEGACY_REPO_CONFIG=.orch/config.yml
export PODIO_CONFIG_ROOT="$HOME/.config/orchestration"
export PODIO_KIT="<KIT>"
exec "<HOME>/.local/lib/podio/podio-<SHA>" "$@"
```

`~/.local/lib/podio/shadow` becomes `~/.local/bin/podio` while the shadow week runs:

```sh
#!/bin/sh
export PODIO_STATE_ROOT="$HOME/.local/share/orchestration" PODIO_STATE_FILE=orch.db
export PODIO_SHADOW_PRIMARY="<HOME>/.local/lib/podio/primary"
export PODIO_SHADOW_CANDIDATE="<HOME>/.local/lib/podio/candidate"
export PODIO_SHADOW_DIR="$HOME/.local/state/podio/shadow"
export PODIO_RECORD="$HOME/.local/state/podio/record"
exec "<HOME>/.local/lib/podio/podio-<SHA>" "$@"
```

The shadow wrapper needs `PODIO_STATE_*` itself, to read the store version before and after a
compare. The primary gets the caller's environment minus every `PODIO_SHADOW_*` variable. It sets
the same `PODIO_STATE_*` values again and records each call through `PODIO_RECORD`. The pinned
build has supported `PODIO_RECORD` since #38.

The nightly unit runs, as `%h` expands it:

```sh
python3 -I ~/.local/lib/podio/scripts/shadow_nightly.py \
  --record ~/.local/state/podio/record --out ~/.local/state/podio/shadow \
  --state-root ~/.local/share/orchestration --state-file orch.db \
  --place '.local/share/orchestration/{scope}/orch.db' \
  --a ~/.local/lib/podio/primary --b ~/.local/lib/podio/candidate --scope urzuahq
```

Each night writes `~/.local/state/podio/shadow/nightly/<scope>/<day>/{log.jsonl,report.json,summary.json}`
and appends one line per night to `nightly.jsonl`. `<day>` is the date of the snapshot the day's
log is replayed on.

### During the week

```sh
podio shadow report                       # everything so far
podio shadow report --since 2026-12-11 --top 20
```

The report is JSON:

- `total` and `commands.<form>`: `{seen, compared, match_rate, outcomes}`
- `top_diffs`: grouped by form, field and path, with a count and one example
- `nightly`: one summary per scope and night

On 2026-12-10, a preview ran 26 calls covering 26 read forms through the shadow wrapper, on a
copy of the urzuahq store in a temp HOME. 20 matched. The 6 diffs:

- 4 are forms the pinned build doesn't have, so the primary exits 1 or 2 and the candidate
  answers: `messages list`, `page cards`, `config get` and `config --defaults`. These are
  expected, and they stop being diffs at cutover.
- 2 are explained: `owed` and `digest` (`unanswered_messages`) list different messages. The old
  engine's first item is message 160 and the candidate's is 2142, because this engine expires
  messages after `messages.expire_after` (RFC-5) and the old one has no expiry. Section 4 ("Conformance
  run") shows that with the window set to `never` the two answer identically, and that with the
  default window this engine's list is the old engine's minus exactly the expired messages.

Exit criteria for the shadow week:

- Every `diff` group in `top_diffs` is explained (a feature the old engine lacks) or fixed.
- No `candidate-timeout`.
- Every nightly summary is `ok`, or its `diff_places` are explained.

## Installing a release binary

`podio install` is the one way to put a release binary on every machine a scope lists. It builds
nothing: it takes a release binary and installs it as it is.

```sh
podio install [--scope S] [--binary PATH] [--host H]... [--init] [--dry-run]
```

- `--binary` defaults to the running executable. The binary's name is `podio-<sha>`, where `<sha>`
  is the build sha in `podio --version` (`podio 0.1.0 (<sha>)`). `build.rs` takes it from
  `git rev-parse --short HEAD`, or from `PODIO_BUILD_SHA` when building without a checkout. A
  binary whose `--version` has no sha is refused.
- The machines are those in `PODIO_HOSTS_FILE` (default `~/.config/podio/hosts.json`), or this
  machine alone when there is no file. A host with `"local": true` is installed directly; any other
  goes over `ssh` and `scp`, with the ssh options the relay uses (`PODIO_RELAY_SSH` names the ssh
  program). `--host` limits the run to named machines (the host's `name` or `ssh` value). Machines
  run in parallel, and each one's timeouts are `hosts.connect_timeout` and `install.timeout`.

On each machine, in order, stopping at the first failure:

1. Reads `~/.local/bin/podio` and decides before anything is copied. It must be a podio wrapper: a
   regular file starting `#!` whose last line is `exec "$HOME/.local/lib/podio/podio-<old sha>" "$@"`
   (an absolute path in place of `$HOME` is accepted and kept). A missing file, a symlink (say, to
   another engine) or any other script is refused unless `--init` is given. The shadow wrapper is
   always refused: its candidate is set by `shadow_install.sh`.
2. Copies the binary to `~/.local/lib/podio/.podio-<sha>.part`, checks its sha256 on the machine
   against the local one, sets mode 755 and renames it to `~/.local/lib/podio/podio-<sha>`. A
   mismatch deletes the copy and fails the machine; nothing else on it has changed.
3. Backs up the wrapper to `~/.local/lib/podio/wrapper-<old sha>.sh`, then replaces
   `~/.local/bin/podio` (by rename) with the same text but a new `exec` line. Every other line,
   including the `PODIO_FALLBACK` and `PODIO_*` exports, is kept byte for byte.
4. Appends one line to `~/.local/lib/podio/ROLLBACK`: `<utc time> podio-<old> -> podio-<sha>: <command>`.
5. Runs `~/.local/bin/podio --version` and fails the machine if its answer doesn't name the sha.

`--init` is for a machine with no podio wrapper; one that is there keeps its exports, as above. On a
new machine it writes a wrapper with the `exec` line alone, so podio uses its own folders. Where
`~/.local/share/orchestration` or `~/.config/orchestration` exists, it writes the cutover wrapper
without `PODIO_KIT`, so podio goes on with the files already there. It refuses, and changes nothing,
where podio's own folders are in use as well (a store, `hosts.json`, `launch/` or `kit/` in them), where the script it would replace names a `PODIO_` variable, or
where a symlink's target is missing. Where the wrapper is lost but an earlier install kept a copy, it
refuses too and names the newest copy to put back. The cutover wrapper:

```sh
#!/bin/sh
export PODIO_STATE_ROOT="$HOME/.local/share/orchestration" PODIO_STATE_FILE=orch.db
export PODIO_HOSTS_FILE="$HOME/.config/orchestration/hosts.json"
export PODIO_SPOOL="$HOME/.local/share/orchestration/spool"
export PODIO_LEGACY_REPO_CONFIG=.orch/config.yml
export PODIO_CONFIG_ROOT="$HOME/.config/orchestration"
exec "$HOME/.local/lib/podio/podio-<sha>" "$@"
```

Add `export PODIO_KIT=<kit>` by hand if the kit isn't in `kit/` under the configuration folder. What `--init` replaces
is kept: a script is copied to `wrapper-before-<sha>.sh`, a symlink's target goes into the
rollback command.

The output is one JSON line per machine, `{"host", "ok", "sha", "previous", "rollback"}`, plus
`version` after a run, `note` where the older folders were restored without a `PODIO_KIT`, `error` on a
failure (also printed as plain text on stderr) and `plan` with `"dry_run": true` under `--dry-run`.
`previous` is the old sha (`null` when there was no podio wrapper) and `rollback` is the command
that puts the old wrapper back, the same one the machine's `ROLLBACK` file holds:

| Before | `rollback` |
|---|---|
| a podio wrapper | `cp -p ~/.local/lib/podio/wrapper-<old sha>.sh ~/.local/bin/podio` |
| a script, under `--init` | `cp -p ~/.local/lib/podio/wrapper-before-<sha>.sh ~/.local/bin/podio` |
| a symlink, under `--init` | `ln -sfn <target> ~/.local/bin/podio` |
| nothing, under `--init` | `rm ~/.local/bin/podio` |

The exit code is 1 if any machine failed. `--dry-run` reads each machine's wrapper and prints
the same lines with the steps it would take, changing nothing, so a refusal shows up there too.
`podio install` copies and rewrites; it doesn't start or stop anything, so restart relay user
services afterwards.

## 2. Cutover (MILE-6, What)

The user tags a release, and these steps run on the day:

1. Build the release binary from the tag on central. On every machine, stop shadowing:
   `cp -p ~/.local/bin/podio.pinned ~/.local/bin/podio`. `podio install` refuses a shadow wrapper.
2. From central, `podio install --binary <release> --dry-run`, then the same without `--dry-run`.
   Every machine in `hosts.json` now has `~/.local/lib/podio/podio-<tag sha>` checked against its
   sha256, and a wrapper that runs it with today's exports. The JSON for each machine says whether
   it worked and carries its rollback command. Fix any machine that failed and run again with
   `--host`.
3. On every machine, run `shadow_install.sh --candidate ~/.local/lib/podio/podio-<tag sha>`, so each
   one has the `candidate` wrapper pointing at the release, and switch:
   `cp -p ~/.local/lib/podio/candidate ~/.local/bin/podio`. Calls now run on the Rust engine.
   There is no `PODIO_FALLBACK`, so nothing falls back. The rollback in section 3 still applies:
   `podio.pinned` is today's wrapper.
4. Hooks point at it. The session-start and pre-tool hooks (`podio prompt-hook`, `podio guard-hook`)
   must call `~/.local/bin/podio`, not the Python engine. Check every harness's settings for hook
   commands that name the old engine's path, and fix them. Restart relay user services so they
   run the new binary.
5. The old command stops. Take the Python engine's entry point off PATH, so `PODIO_FALLBACK` in
   `podio.pinned` is its only remaining use.
6. Each repo in the scope moves `.orch/config.yml` to `.podio/config.yml` in one PR, with its
   risk-class protected list and code owners updated for the new path. When every repo has
   merged, drop `export PODIO_LEGACY_REPO_CONFIG=.orch/config.yml` from `~/.local/bin/podio`.
7. Ruleset and required-check name changes are the user's.
8. Done means a week in which every thread in the scope runs the Rust `podio` with no fallback,
   and every repo's config is only at `.podio/config.yml`.

The fallback week is measured from the fallback log. Every time a Rust `podio` hands a command to
`PODIO_FALLBACK` it first appends one JSON line to `$PODIO_FALLBACK_LOG`, else
`$XDG_STATE_HOME/podio/fallback.jsonl` (default `~/.local/state/podio/fallback.jsonl`; directory
0700, file 0600): `ts`, `scope`, `actor`, `command`, `sub` (the second word, unless it is an
option) and `pid`. No other argument is
logged, because arguments can carry message text. A failure to write the log is ignored. A
hand-off never waits on it.

```sh
podio fallback report                  # everything on this machine
podio fallback report --since 7d       # or a date: --since 2026-12-11
```

It prints JSON: `total`, `first` and `last` (RFC 3339), `by_command`, `by_sub`,
`by_actor`, `by_scope` (`(none)` where the variable wasn't set), and `days_clean`, the whole days
since the last hand-off in the log, whatever `--since` says (null when the log holds none). The
log is per machine, so run it on every machine in the scope; the week is done when `days_clean`
is 7 or more on all of them.

## 3. Rollback

The store's format and path don't change at cutover: both engines read and write the same
`orch.db`. Rollback therefore touches only the command and the repo config path:

1. On every machine: `cp -p ~/.local/bin/podio.pinned ~/.local/bin/podio`. This restores the old
   pin, `PODIO_FALLBACK` and `PODIO_LEGACY_REPO_CONFIG=.orch/config.yml`. Each machine's
   `~/.local/lib/podio/ROLLBACK` also holds what `podio install` changed there, with the command that undoes it.
2. Put the old engine's entry point back on PATH, if step 5 of the cutover removed it, and revert
   hook commands that step 4 changed. Restart relay user services. On urzuahq's machines that is:
   - **Hooks** (devbox and devbox2): `cp -p ~/.claude/settings.json.orch-hooks.bak ~/.claude/settings.json`
     and the same for `~/.claude-daydreams/settings.json`. The backups differ from the live files only
     in the two hook commands (`podio guard-hook` / `podio prompt-hook` back to `orch ...`).
   - **Relay** (devbox, which relays for devbox2):
     `systemctl --user disable --now podio-relay-urzuahq-devbox2 podio-relay-taskmarket-devbox2`, then
     `systemctl --user enable --now orchestration-relay-devbox2`. The Rust relay carries one scope with an
     explicit actor list per service (`podio relay install devbox2 --scope <s> --actor ...` writes
     `podio-relay-<scope>-<host>`); the Python relay carried every scope in one service. Both drive the
     same far spool, so never run them together.
3. In each repo that moved its config: `git revert` the move PR, which brings `.orch/config.yml`
   back. Leave the store alone.
4. Check: `podio thread list`, `podio todo list` and `podio waiting --line --json` answer from the
   old engine, and include the rows written after cutover.

## 4. Rollback test and conformance run

### Conformance run, on copies of the real stores (2026-12-10)

> Not accepted as evidence: MILE-2's conformance bullet was waived on 2026-12-16 (urzuahq decision 4246) while a re-run that day still showed six output differences on taskmarket and no output on urzuahq. See MILE-2's revision log.

MILE-2's last bullet: the same commands through the running engine and this one, each against a copy of
a real store, with outputs and resulting stores compared. `scripts/cutover_conformance.py` runs it:

```sh
python3 scripts/cutover_conformance.py --source <STORE COPY> --scope <scope> \
  --older 'python3 <kit>/bin/podio' --rust 'target/release/podio' --kit <kit>
```

The older engine is the Python engine itself, so a command the pinned Rust build answers natively is still
compared against Python's answer. The script snapshots `--source` once through SQLite's backup API (so a
live store is read consistently and never opened by an engine), and the harness (`scripts/conformance.py`)
copies that snapshot again for each engine under a temp HOME, so each engine reaches only its copy through
`HOME`, `PODIO_STATE_ROOT` and `PODIO_STATE_FILE`. `t3`, `ssh` and `gh` on PATH are the fakes
`scripts/replay.py` uses, so nothing is delivered. The run above used copies of the stores made through
the backup API into a scratch directory, and `PODIO_KIT` pointing at the older engine's kit.

Three runs per scope:

- **reads** (42 commands, `messages.expire_after` set to `never` in both copies): `thread|pr|decision|todo|risk|deploy list`
  and their `--all` / `--uncovered` forms, `log` (plain, `--limit`, `--kind`, `--actor`, `--domain`, `--since`, `--json`),
  `digest` (7 and 30 days), `gh-usage`, `waiting`, `owed`, `undelivered`, `inbox --peek`, `inbox --status`,
  `spend report` (all and one domain), `security show`, `guard report`, `placeholders`, `learn <domain>`, `headline`,
  `pull --status`, and the eight commands below.
- **expiry** (6 commands, the default 24h window): `owed`, `undelivered`, `digest`, `digest --days 30`, `inbox --peek`,
  `inbox --status`.
- **writes** (39 steps, each engine on its own copy, outputs then stores diffed: meta, records and events):
  `thread add|set|rm`, `decision add|set|answer|close` (as central and as a domain), `todo add|note|set|done|skip`,
  `risk add|rm`, `deploy request`, `spend add`, `note`, `headline`, `send --print` (`request` with `--needs-reply`, `fyi`, and
  a domain to central), `replied`, `delivered`, three calls that must fail (a missing todo, a missing decision, an
  actor that may not add a decision), then `waiting`, `digest` and `log --limit 60` to read the writes back.

Results:

| Run | urzuahq | taskmarket |
|---|---|---|
| reads | 34 match, 8 declared, 0 differ | 34 match, 8 declared, 0 differ |
| expiry | 3 match, 3 declared, 0 differ | 2 match, 4 declared, 0 differ |
| writes | 36 match, 3 declared, 0 differ; stores identical | 36 match, 3 declared, 0 differ; stores identical |

Every step that was meant to succeed exited 0 in both engines, and the three that were meant to fail exited
nonzero in both, so a match is never two engines failing the same way.

**Declared divergences.** The harness takes them as part of the sequence (`declarations`, `store_ignore`): a step
is declared only when it differs in exactly the listed fields with the listed exit codes, and a declared step that
differs any other way, or fails to differ, is a diff. The script then checks each one against what it claims:

| Id | Where | What | Checked by |
|---|---|---|---|
| `not-in-older-engine` | reads | `messages list`, `messages list --expired`, `config --defaults`, `config get messages.expire_after`, `page cards --no-github`, `brief --policy`, `audit-history`, `waiting --line`: the older engine exits nonzero (usage error), this one answers | the older engine must exit nonzero and this one 0 |
| `expiry` | expiry run | this engine drops messages and unread inbox items older than `messages.expire_after` (RFC-5, default 24h); the older engine has none. urzuahq: `owed` and both `digest` runs, 80 messages dropped. taskmarket: `owed` 37, `undelivered` 1, both `digest` runs 38. `inbox` matched in both: no unread inbox item was past the window | this engine's list equals the older engine's list minus the snapshot's messages older than the window (ids near the edge left out); `digest` differs only in its two message lists, which are in-order subsets. With `never`, the reads run matches |
| `program-name` | writes | an error says `orch:` in the older engine and `podio:` here; both exit 1 | the older stderr with its program name changed equals this one's |
| `message-from` | writes | `log` prints each event payload, and a `message.add` payload carries `from` here only (spec/state.md, messages) | each line is equal, or equal once `from` is removed from a `message.add` line (a long line is cut at a different place) |
| store `from` | writes | the `messages` record docs and `message.add` payloads carry `from` here only | the store diff leaves out that one field, and says how many it removed per engine |

Elapsed-time values in stdout (`waiting_hours`, `age*`, `elapsed`, `duration`, `took`, `*_ms`, `*_secs`) are masked as in the
shadow compare: before that, `owed` differed only in `waiting_hours` (6.0 against 6.1) between two runs seconds apart.

**Not a mismatch the run covers, found while writing it.** These are differences in what each engine accepts, and none
changes a record:

- `send --kind ask` is accepted here and rejected by the older engine (kinds `report`, `request`, `decision-needed`,
  `fyi`, `ack`, `reply`). `ask` is in the spec (state.md, messages), so this is `not-in-older-engine`, and it is not in
  the sequence because the older engine can't complete it.
- `decision list --domain` and `todo list --domain`: the older engine accepts the flag and ignores it (the list
  is unfiltered); this engine rejects it as an unknown argument. Left alone: matching a flag that does nothing would
  carry the older engine's quirk forward, and no script in the older engine's kit checkout passes it.
- A `user/<login>` actor that is not in `answerers` is denied here (`not in answerers`, spec/state.md, who writes what) and
  allowed by the older engine's CLI, which checks `answerers` only on the page paths. The page paths are the person's way
  in, so this is the spec, not a regression.

No Rust mismatch was found, so no Rust change came out of the run. Run it again against fresh copies on the day
of the cutover.

### Relay and hooks, on urzuahq's machines (2026-12-10)

Run on devbox with devbox2 as the far host, after the cutover of the relay and hooks:

- Relay: stopped both `podio-relay-*-devbox2` units, started `orchestration-relay-devbox2`; from devbox2,
  `PODIO_SCOPE=urzuahq PODIO_ACTOR=domain/decision-agent-kit podio thread list` answered (exit 0) through
  the Python relay. Stopped and disabled it, enabled both Rust units; the same command answered again, and
  `PODIO_SCOPE=taskmarket PODIO_ACTOR=domain/roadmap podio todo list` answered through the taskmarket unit.
- Hooks: restored `~/.claude/settings.json` from its `.orch-hooks.bak`; it held the two `orch` hook
  commands and otherwise matched the live file byte for byte; restored the forward file.

### Engine


`scripts/cutover_rollback_test.sh` runs the whole sequence in a temp HOME with a temp store. It
uses today's wrapper and binary, a release build of this branch, and stub `gh`, `t3` and `ssh`.
It writes the files with `shadow_install.sh` and runs these steps:

1. Seeds a store through today's wrapper.
2. Switches to shadow mode and checks that reads answer byte for byte as before. Checks that they
   are logged, that a write is recorded, and that the nightly replay runs the recorded day on
   both engines.
3. Cuts over, moves a repo's config, and writes through the Rust engine.
4. Rolls back: restores `podio.pinned` and reverts the config move. Checks that the wrapper is
   today's byte for byte, the old config path is back, rollback left the store untouched, the old
   engine reads every row including the Rust engine's, the store passes `PRAGMA integrity_check`,
   and the old engine can still write.

The `store:` lines are a hash of the store's logical content (meta, records, events), the
integrity check result and the row counts. `KEEP=1` keeps the temp HOME for inspection.

Run on 2026-12-10 on central's machine, with the pinned `podio-86fe364` wrapper and a release
build of this branch (temp path shortened):

```text
$ scripts/cutover_rollback_test.sh --pinned ~/.local/bin/podio --candidate target/release/podio
temp HOME /tmp/podio-rollback.JX8pVG
== 0. before: today's wrapper
store: 6cdbbc2706d3a324 ok 5 records 5 events
== 1. shadow mode
PASS  shadow mode answers reads exactly as today's wrapper
shadow report: {"decision list": {"match": 1}, "thread list": {"match": 1}, "todo list": {"match": 1}, "waiting": {"match": 1}}
PASS  every shadowed read was logged
PASS  the write was recorded for the nightly replay, not shadowed
nightly replay: {"cases": 5, "kinds": {"read": 4, "write": 1}, "ok": true, "diff_places": [], "error": null}
PASS  the nightly replay ran the recorded day
store: effd65ea035106a1 ok 6 records 6 events
== 2. cutover
PASS  the Rust engine reads the old engine's store
store: 7b8e59c8911b5e84 ok 7 records 7 events
== 3. rollback
PASS  the wrapper is today's again, byte for byte
PASS  the old config path is back
PASS  rollback itself leaves the store as the cutover left it
todo titles after rollback: ['First, written by the old engine', 'Second, written through the shadow wrapper by the old engine', 'Third, written by the Rust engine after cutover']
PASS  the old engine reads every row, including the Rust engine's
PASS  store integrity after rollback
PASS  the old engine writes after rollback
store: 48680cd568870e6c ok 8 records 8 events
== rollback test passed
```

Run it again on each machine before its cutover. Use `--pinned ~/.local/bin/podio.pinned` once
shadow mode is live there.
