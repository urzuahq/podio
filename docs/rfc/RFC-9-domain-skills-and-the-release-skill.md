---
Stable-Id: 01M9K7NSX72FB1T13Q1F33S1GX
Status: Accepted
Date: 2026-12-11
Author: beauwilliams
Deciders: beauwilliams
---
# 9 — Domain skills and the release skill

## Summary

Every scope that runs podio writes its own charter for a PR-handling domain, and the charters drift apart. This record adds **domain skills**: versioned charters for common domain roles, kept in the operator's kit and chosen when a domain is launched. podio ships none itself. The first is `release`.

1. **A skill is a versioned charter, not a tier.** A domain launched with a skill is an ordinary domain: same roster, same owner rule, same guard profile.
2. **Launch flag.** `podio launch domain --vars F --roster <name> --skill release`. The mark, the thread row and the page record the skill, its version and a content hash.
3. **Pinned per scope.** The pin moves only through `podio skill update`, and any change to the charter or vars schema needs the person.
4. **The release skill never merges alone.** It opens the Merge card; the scope's merge policy and the person decide.
5. **Migration** is a relaunch under the same roster name, with a one-time checklist of the old charter's rules.

## Decided

- A skill is an ordinary domain, not a tier.
- The first skill is `release`.
- This does not reverse the kit's earlier decision against per-PR stewards.
- The release skill never merges alone. It opens the Merge card, and the scope's policy and the person decide.
- **No release route in the framework.** The scope policy key `release` (`deploy|domain`) is removed: no policy key and no `podio policy` entry. Who tags and publishes isn't framework policy. It lives only in the release skill's charter: the release domain prepares, tags and publishes releases. Ordinary domains never ship a release; a scope with no release domain sends releases through central to the deploy thread, like other production work.
- **Launching a domain with the release skill is a step the person approves** (section 3).
- **Migration of the key:** none. The key is removed outright in the same change, with no deprecation period and no read path, and the rollout deletes it from every scope's stored policy.

## Motivation

podio already lets a scope name a domain that owns PR work (`pr_owners`, `domains.<name>.prs`), and RFC-8 gives that domain holds, merge order and direct requests. What the domain should *do* is still written by each scope in its own vars and prompt. The charters cover the same ground (rebase a PR that fell behind, nudge a stuck author, open a Merge card with `podio ready`, tag, publish, open the release PR), and they differ in small ways that matter: when to nudge, what counts as mergeable, whether a tag needs a card. A fix to one charter doesn't reach the others, and a new scope starts from nothing.

### Why this is not the steward the kit rejected

The kit once had a PR steward as its own kind of agent, with its own tier, prompt, guard profile and launch command, one per PR or per batch. It was removed because a per-PR steward is really a task agent, and an inefficient one: it paid for a whole agent context to do a bounded job, and a PR with no steward went unseen. It didn't fit the orchestrator, domain and task architecture, and the kit left PR work to an ordinary domain a scope names.

A release domain is a different thing. It is a true domain agent. Its domain is release work, a continuing area of responsibility with its own records, lessons and roster entry, not a single PR's lifetime. It hands bounded build and fix work to task agents (RFC-4) like any domain. What is new here is only that it runs a versioned, pinned charter. A skill is an ordinary domain, not a tier: no guard profile and no command family. Nothing in this record reverses the kit's earlier decision against per-PR stewards.

## Proposal

### 1. Where skills live

podio ships no role skills (urzuahq decision 4343): not in its repo, and not in its binary. A skill is the operator's own, kept in the operator kit at `<kit>/skills/<name>/`, and podio only names, pins and renders it. The release charter is one such skill, owned outside podio.

podio does ship the core prompts, as generic defaults built into the binary (urzuahq decision 4503): the tiers, the handoff message, `common.md` and the `code` profile. They say how podio works, which is podio's to say; a role skill says how one operator wants a job done. The operator kit (`PODIO_KIT`, else `<config root>/kit`, `paths.rs`) replaces any of them with a file of the same name, or adds to one with `<name>.local.md`. A skill missing from the kit is refused; there is no other place podio looks for one. The prompt builder appends the skill's charter to the domain tier the way it appends profiles. `skill list` and `skill show` report `source: kit`, and a launch records the kit folder its files came from. Every host that renders a skill needs it in its kit. The pin hash covers the files, so a host whose copy differs from the pin is caught by the pin flow below.

| File | Contents |
|---|---|
| `skill.json` | `name`, `version` (an integer, bumped on every change to any file), `summary`, `commands` (the podio commands the charter uses), `config` (the keys it reads, with assumed defaults). |
| `charter.md` | The prompt: outcome, authority, what needs a person, what to hand to task agents, how to report, and a "never does" section. |
| `vars.schema.json` | Optional. The launch vars the skill accepts. |

There is no `needs` field: the workspace version is fixed and builds are told apart by commit sha, so a minimum version means nothing.

Scope-specific text (repo names, branch rules) comes from the scope's vars and `common.md` and is appended, never edited into the skill. A skill file carries no secrets and no repo names.

**Order.** Core domain prompt, then the skill's charter, then the scope's vars and `common.md`. The scope's text keeps its existing rule, that it adds to the rules above and wins where they conflict, with one exception: the charter's "never does" section is not overridable, and the builder appends a line after the scope text saying so. A scope that wants different authority changes its policy keys, not its text.

**Scope-supplied skills are deferred** to a later record. A scope is a store, not a repo, so there is no natural place to read its skills from. Everything below concerns the kit's skills.

### 2. Pins, hashes and the person

- **Pin.** `skills.<name>.pin` (scope config) holds the version and content hash a scope runs. It is writable only through `podio skill update`; `config set` refuses it. A launch with no pin uses the kit's current version and records it as the pin.
- **Hash.** The hash covers `charter.md`, `skill.json`, `vars.schema.json` and the scope vars and `common.md` appended to them. It is stored as `skill_hash` on the thread row.
- **Old versions.** The kit holds only current files, so pinning copies the pinned files into a snapshot under the state root. Diffs are against that snapshot.
- **Taking an update.** `podio skill update <name>` shows the diff of the three files against the snapshot and applies only on `--accept`. Any diff to the charter or the vars schema needs the person: raising a pin goes through the existing policy-loosening path, a decision only the page answers, with passkey step-up, and it needs `answerers` (`spec/config.md`). With `answerers` unset the decision cannot be answered, so the pin stays where it is and the command says so. Central may accept alone only a change to `summary` in `skill.json`.
- **Testing a new version.** There is no `--skill-version` below the pin. `podio prompt domain --vars F --skill release` renders the prompt without launching (the existing `podio prompt`, given the flag), and the new version can be tried on a domain that is not on the roster.
- **Config.** `spec/config.md` would gain `skills.<name>.pin` (scope, set only by `skill update`) and `skills.release.nudge_after` (text, default `24h`, scope).

### 3. Launch, compaction and reload

`podio launch <tier> --vars F --project P [--roster NAME]` has no name argument and starts a new T3 thread every time; `--roster` with a name already on the roster is refused. The skill launch is `podio launch domain --vars F --roster <name> --skill release`.

The SessionStart hook re-renders the prompt from the launch mark (tier, vars path) using files on disk. So the mark carries `skill`, `skill_version` and `skill_hash` too, and the render uses exactly those: the builder recomputes the hash from the files it reads. When the kit's current skill no longer matches, it renders from the scope's verified snapshot of the launched version (a plain folder whose files hash to its name, and whose version and launch hash are the mark's), so a kit edit never breaks a running thread; only when no snapshot matches does it refuse loudly, at launch and at every render. A launch snapshots the skill's files before the thread starts. The fallback ignores the current pin: a thread keeps rendering its launched version until `podio skill reload`, until the thread stops, or until its snapshot is removed, and those are the ways to stop a bad version. The status page checks a launch against the kit folder the launch recorded. A launch recorded from a skill built into an older podio (`framework:<name>`) is refused, and central opens a new one. Without this, "keeps the version it started with" is false, because a compaction would pick up whatever is on disk.

**Reload** rewrites the mark with the new version and hash, and the next render picks it up. It is not a `request` message: any domain on an open RFC-8 pair can send a `request`, and a message is never authority (`spec/state.md`). `podio skill reload <domain>` is central's, updates `skill_hash` on the row, and takes effect at the domain's next render, never mid-turn.

**The person approves the launch.** `podio launch domain ... --skill release` doesn't start a thread at once. It opens a decision only the page answers, the same path a loosened policy takes (an answerer with a passkey session and a fresh step-up, `spec/config.md`), and the launch proceeds once the person approves. With no `answerers` set, the launch is refused. A relaunch for migration or a move to a new pin needs the same approval.

**Display.** The row records `skill`, `skill_version` and `skill_hash`, written with the existing `thread.update` event. Threads are an open collection, so there is no schema change and no `thread.skill` event. `podio thread list` and the page's roster show `release@3`, and `stale` when the row lags the pin. The tier stays `domain`; nothing in the owner rule, the guards or the relay looks at `skill`.

### 4. The release skill

**Outcome.** Every open PR the domain covers is either mergeable and carded, waiting on a named thing, or closed; releases are tagged and published on the scope's schedule; release PRs are opened and kept current.

**What it may do alone**

- Rebase or merge the base into a PR branch that fell behind, when the result has no conflicts.
- Nudge the author or owning domain when a PR is idle, with `podio send` under RFC-8's rules.
- Open a Merge card with `podio ready` once the PR meets the repo's checks.
- Clear `pr.hold` and `pr.after` on a PR it owns, once the hold is met or has lapsed or with the setter's ack. It cannot set them: the store lets only the handing domain (`handed_by`) or central set them (`owner.rs`). When it needs a hold or an order, it asks the handing domain or central.
- Prepare a release: bump versions, write the changelog and open the release PR.
- Tag and publish the scope's ordinary releases, with the repo's own release step. Anything that is a deploy goes through `deploys` records.
- Hand build and fix work to task agents.

**What needs a person card**

- Any merge. The skill opens the Merge card; the scope's merge policy and the person decide.
- A deploy, a payment or a policy change.
- Resolving a conflict that needs a judgement about intent.
- Anything that loosens a policy key.

**What it never does.** It never merges, it never treats a message as approval (RFC-8 section 3), and it never edits `pr_owners` or another central-owned key.

**Tag and publish.** This is the charter's, not a framework gate: there is no policy key for it and no podio command that checks a route. The domain uses the repo's own release step (a tag, a GitHub release, a package publish). The skill grants nothing in the store, but the domain's git and `gh` credentials can act outside podio. `podio doctor` reports which credentials the host holds; it can't stop a domain from calling `git` directly, and this record doesn't claim it does. What bounds the release domain is that the person approved launching it (section 3) and its charter's "never does" section.

**Relation to PR ownership.** The skill reads `pr_owners` and `domains.<name>.prs` and adds no key for them. A release domain is the domain `pr_owners` names, and other domains hand it PRs with `podio pr add --domain`. A scope with no PR owner can still launch the skill; it then covers only the repos in its vars.

**Relation to RFC-8.** Where `messages.direct` is on, the release domain is the receiver the default (`to_pr_owners`) opens, and it answers a release `request` with `--reply-to`. With it off the domain works through central as today.

**Config keys it reads:** `pr_owners`, `domains.<name>.prs`, the repo's merge and gate settings, `messages.direct`, and `skills.release.*`.

### 5. Verification

- **At launch and every render,** the prompt builder checks the hash (section 3). This is the enforcement.
- **`podio doctor`** is a manual machine check. It gains a check that local skill files match the pins and that every command in `commands` exists. Across hosts it runs the same check on each host through the hosts probe. The store lives on central's machine and far machines reach it through the relay, so a far host's kit is checked on that host.
- **Tests.** A cargo test fails when a skill file changes without a `version` bump. Another checks every name in `commands` against the clap command tree.

### 6. Migration

An existing PR domain becomes a release domain keeping its name.

1. Central runs `podio skill update release`, and the person answers the pin decision and approves the launch (section 3).
2. The existing domain goes idle. Its in-flight work is lost: the turn it is in, and anything it holds only in its context. Before going idle it hands over by writing its open PRs, waits and promises as records (`pr`, `todo`, `decision`) and a handoff note in its lessons.
3. Launch the new thread without `--roster`, since the name is taken: `podio launch domain --vars F --project P --skill release`.
4. `podio thread set <name> --id <new> ...` points the existing row at the new thread. The row, records, lessons, PRs and spend are keyed by name and stay.
5. Archive the old thread.
6. Central works through a one-time checklist that maps each rule in the old charter to a skill option (a `skills.release.*` key), scope text in the vars or `common.md`, or dropped. The checklist lives in the scope.

### 7. Not in this record

- Other skills. `release` is the first; the layout and flag let a second follow without a new record.
- Scope-supplied skills, and sharing skills between scopes.

## Alternatives

- **A template again.** A `templates/release.vars.json` is the old steward design under another name, with no version, pin or check.
- **A new tier.** The reason the kit removed stewards.
- **Charter text in each scope's vars.** What we have, and what drifts.
- **Auto-update to the newest charter.** A charter that gains a command changes what a running agent may do, so a person has to see it.
- **Skills built into podio.** Accepted on 2026-12-12 and reversed by urzuahq decision 4343. It saved each host a kit update, but it made one operator's way of releasing part of podio, and a change to that charter needed a podio build.

## Open questions

None.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-11 | Initial draft. | **structural** |
> | 2026-12-11 | Council review folded in: skills are kit files, the mark and render carry version and hash, pins go through the page, the PR domain only clears holds, tag and publish check the route, scope skills deferred, and the release skill never merging alone recorded as decided. | **structural** |
> | 2026-12-11 | Accepted, revised by the person's decision: the release route is removed from the framework, so no naming question and no route gate on tag and publish; release work lives in the release skill's charter, launching it needs the person's approval, and the `release` key is removed outright, deleted from each scope's stored policy at rollout. | **structural** |
> | 2026-12-12 | Framework skills ship from the podio repo, built into the binary; the kit holds only overrides (the person's request). | **structural** |
> | 2026-12-12 | A render whose skill files moved falls back to the scope's verified snapshot of the launched version, so a podio upgrade does not stop running threads. | **structural** |
> | 2026-12-22 | podio ships no role skills (urzuahq decision 4343, reversing the 2026-12-12 change): `kit/skills/` leaves the repo and the binary, skills resolve from the operator kit only, and the release charter is owned outside podio. Pins, snapshots, approvals and reload are unchanged. | **structural** |
> | 2026-12-22 | The core prompts are built into podio as generic defaults, with the kit's file first and a `.local.md` file to add to either (urzuahq decision 4503). Until now they lived only in the operator's kit. | **structural** |
