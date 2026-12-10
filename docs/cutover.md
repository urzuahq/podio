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
| `scripts/shadow_install.sh` | Writes the wrapper files under `$HOME`. It never touches `~/.local/bin/podio` |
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
# The candidate: a release build of main.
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
- 2 are real: `owed` and `digest` (`unanswered_messages`) list different messages. The old
  engine's first item is message 160 and the candidate's is 2142. Explain or fix this before
  cutover.

Exit criteria for the shadow week:

- Every `diff` group in `top_diffs` is explained (a feature the old engine lacks) or fixed.
- No `candidate-timeout`.
- Every nightly summary is `ok`, or its `diff_places` are explained.

## 2. Cutover (MILE-6, What)

The user tags a release, and these steps run on the day:

1. Build the release binary from the tag. On every machine:
   `install -m 0755 podio ~/.local/lib/podio/podio-<tag>`.
2. Run `shadow_install.sh --candidate ~/.local/lib/podio/podio-<tag>` on every machine, so each one
   has `podio.pinned` and a `candidate` wrapper pointing at the release.
3. Stop shadowing and switch: `cp -p ~/.local/lib/podio/candidate ~/.local/bin/podio`. Calls now
   run on the Rust engine. There is no `PODIO_FALLBACK`, so nothing falls back.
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
   pin, `PODIO_FALLBACK` and `PODIO_LEGACY_REPO_CONFIG=.orch/config.yml`.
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

## 4. Rollback test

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

## 5. The page's own user (RFC-7)

RFC-7 moves `podio serve` off the agents' Unix user. This section covers part of RFC-7 §6 step 5:
the page runs as the system user `podio-page` from a root-owned binary, with its own passkey files
and its own GitHub token. podio doesn't hold root, so `podio page install|migrate|rollback --print`
print scripts and the person runs them with `sudo sh`. Without `--print` they refuse and print
nothing. Until the switch, nothing changes for the running pages: `podio serve` reads
`~/.config/podio` as before unless its unit sets `PODIO_PAGE_DIR`.

Order: install whenever you like, since it starts nothing. Migrate needs the agent-side broker
(`podio page broker <scope>`, RFC-7 §3) listening on `/run/podio/<scope>/page.sock`, and refuses
without it. The page user can't open the agents' store, so the switch also needs the `podio serve`
that reads through the broker when `PODIO_PAGE_SOCKET` is set (RFC-7 part 2). The page's approvals count as the person's only once the agents hold their own GitHub
identity (RFC-7 §6 step 4).

| Piece | What it does |
|---|---|
| `podio page install --print [<scope>...] [--origin URL] [--binary PATH]` | The one-time root setup. Scopes default to `--scope`, else every scope with a status page here. Port and origin come from each page's `.orch.json`; `--origin` overrides the origin for a single scope |
| `podio page migrate --print [<scope>...]` | Stops `orchestration-status-<scope>` (keeping its unit file), writes the cutover date, starts `podio-page@<scope>`, and prints a one-time enrollment code |
| `podio page rollback --print [<scope>...]` | Stops `podio-page@<scope>` and starts the kept `orchestration-status-<scope>` again |
| `scripts/page_user_rollback_test.sh` | Rehearses install, migrate, rollback and a second migrate in a temp root |
| `podio doctor` | Checks the page user's file modes; warns on RFC-7 §1's preconditions |

### Layout

| Path | Owner, mode | Holds |
|---|---|---|
| `/etc/sysusers.d/podio-page.conf` | root, 0644 | The `podio-page` system user |
| `/usr/local/lib/podio/podio-<sha>` | root, 0755 | The page's binary. `<sha>` is the first 12 hex digits of its SHA-256 |
| `/etc/systemd/system/podio-page@.service` | root, 0644 | The template unit |
| `/etc/podio-page/<scope>.env` | root, 0644 | `PODIO_PAGE_PORT` and `PODIO_PAGE_ORIGIN` |
| `/etc/podio-page/credentials/gh-token` | root, 0600 in a 0700 dir | The page's GitHub token, handed over by `LoadCredential=` |
| `/var/lib/podio-page` | podio-page, 0711 | `StateDirectory=`. Agents can pass through to `public/` but can't list anything |
| `/var/lib/podio-page/private` | podio-page, 0700 | Passkeys, sessions, enrollment code (`PODIO_PAGE_DIR`) |
| `/var/lib/podio-page/public` | podio-page, 0755 | Public keys, and `cutover` (written by root, 0644) |
| `/run/podio/<scope>` | agent user, group podio-page, 2750 | The broker's socket. Setgid, so the socket gets the group |

RFC-7 gives `/var/lib/podio-page` mode 0700 and `public/` 0755. With a 0700 parent, nobody else
could reach `public/`. So the parent is 0711 and the private files live in `private/`, which is
0700.

The page gets a fixed user, not `DynamicUser=`, as RFC-7 §3 says: a dynamic uid changes on every
start and moves state under `/var/lib/private`, so the broker couldn't pin the uid it accepts. The
unit sets `NoNewPrivileges`, `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp`,
`PrivateDevices`, `PrivateIPC`, an empty `CapabilityBoundingSet`,
`RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6`, `MemoryDenyWriteExecute`, `@system-service`
syscalls without `@privileged @resources`, `UMask=0077` and more. `systemd-analyze security` rates
it 1.2 ("OK"). It leaves out `ProcSubset=pid` and `PrivateUsers=`, because both would hide
tailscaled's uid in `/proc/net/tcp` from the page's peer check.

### The page's GitHub token

A fine-grained token on the person's account. It stays readable by root only, and systemd gives
it to the page as the credential `gh-token`. The page sets it as `GH_TOKEN` for every `gh` call.

- Repository access: only the repos the scope's page shows PRs for, including every repo with
  `page.merge: true`.
- Pull requests: Read and write (approve posts the review).
- Contents: Read-only. Approve reads `page.merge` from the repo config on the default branch.
  RFC-7 rules out Contents write, so accept's push moves to the broker.
- Checks: Read-only (the gate check). Actions: Read-only (the gate's artifact).
- Metadata: Read-only (always required). Nothing else.

Give the token an expiry. To rotate it, rewrite the file (`sudo install -o root -g root -m 0600
/dev/stdin /etc/podio-page/credentials/gh-token`, paste the token, then Ctrl-D) and run
`sudo systemctl restart 'podio-page@*'`.

### The switch

On each machine that runs a page, as the agent user unless `sudo` is shown:

1. Rehearse: `scripts/page_user_rollback_test.sh --candidate target/release/podio`.
2. `podio page install --print --binary target/release/podio > page-install.sh`. Check that
   `SHA256=` in the script matches `sha256sum target/release/podio` of a build you trust. The script
   refuses a binary that changed after it was printed, but it can't know whether the agents swapped
   the build before. Read the script, then run `sudo sh page-install.sh`. It asks for the token
   without echoing it.
3. Start the broker for each scope (RFC-7 §3).
4. `podio page migrate --print > page-migrate.sh`, read it, then run `sudo sh page-migrate.sh`.
   Passkeys aren't copied: the page's files are new, and with RFC-7 §2 so is its rpId. Open the
   page and enroll with the printed code (15 minutes, 5 tries). The old passkeys stay in
   `~/.config/podio` for a rollback.
5. `podio doctor`: `page_isolated` is true, and `warnings` is empty once the preconditions hold.
   These are no passwordless `sudo`, no `docker`, `lxd`, `incus-admin`, `libvirt` or `disk` group,
   and `kernel.yama.ptrace_scope` at least 1. The doctor's sudo check runs `sudo -n true`.

### Rollback

`podio page rollback --print > page-rollback.sh`, read it, then run `sudo sh page-rollback.sh`. It
stops `podio-page@<scope>` and starts `orchestration-status-<scope>` again from the unit file
migrate kept (`~/.local/bin/podio serve <scope> --port <n>`), on the same port. It deletes
nothing: the user, `/var/lib/podio-page`, `/etc/podio-page` and the binary stay for a later
switch, and `~/.config/podio` was never touched, so the old passkeys sign in again. If a unit file
is gone, it says so: run `podio status init <scope>` as the agent user. Approve then runs as the
agents' `gh` login again. If the person's token was taken off the agent user (step 4), sign the
agent user back in with `gh auth login`. Records written in between keep their envelopes, and the
old page ignores them.

### Rollback test

`scripts/page_user_rollback_test.sh --candidate BINARY` prints the three scripts from `BINARY` and
runs them as the current user with `PODIO_ROOT` set to a temp directory. Stubs act inside that root:
`systemctl` keeps `*.wants` links, `ss` reports a listener only when the test asks,
`systemd-tmpfiles` makes the `d` lines, `install` and `chown` skip ownership, `runuser` runs the
command as is, and `sudo` only logs. Nothing outside the temp directory is written. It checks the
binary hash, the modes, the refusals (no token, no broker, the old page still on the port, a binary
changed after printing), the order of stop and start, and that passkeys are not copied. It also
checks that rollback brings today's unit back byte for byte and keeps the page user's files, and
that a second switch works. With `systemd-analyze` installed, it verifies the unit and scores it.
`KEEP=1` keeps the temp root.

Run on 2026-12-10 on central's machine with a debug build of this branch:

```text
$ scripts/page_user_rollback_test.sh --candidate target/debug/podio
temp root /tmp/podio-page-rollback.XXXXXX
== 0. scripts
PASS  without --print nothing is printed
PASS  install.sh is valid sh
PASS  migrate.sh is valid sh
PASS  rollback.sh is valid sh
== 1. install
podio page install: done. Next: podio page migrate --print
PASS  the binary is in place and is the candidate
PASS  the unit template is written
PASS  the scope's port and origin are written
PASS  private is 0700, the state dir 0711, the socket dir 2750
PASS  the credentials dir is 0700
PASS  with no terminal the token is asked for, not invented
PASS  install starts nothing
PASS  a binary changed after printing is refused
PASS  systemd-analyze verify finds nothing in the unit
systemd-analyze security: exposure 1.2
PASS  exposure is 2.0 or less
== 2. migrate
PASS  migrate refuses without the token
PASS  migrate refuses without the broker socket
PASS  migrate refuses while the old page still holds the port
PASS  today's unit is disabled
PASS  the page user's unit is enabled
PASS  the old page stops before the new one starts
PASS  the cutover date is written
PASS  a one-time enrollment code is made for the new page
PASS  passkeys are not copied
PASS  the old unit and passkeys are kept as they were
== 3. rollback
PASS  the page user's unit is disabled
PASS  today's unit is enabled again
PASS  today's unit still runs ~/.local/bin/podio serve
PASS  the old unit and passkeys are byte for byte as before
PASS  the page user's files are kept for a later switch
PASS  with the old unit file gone, rollback says to run podio status init
== 4. switch again
PASS  a second switch works after a rollback
PASS  sudo was only ever the stub, asked only to list
== page user rollback test passed
```
