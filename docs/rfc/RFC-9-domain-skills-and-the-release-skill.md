---
Stable-Id: 01M9K7NSX72FB1T13Q1F33S1GX
Status: Proposed
Date: 2026-12-11
Author: beauwilliams
Deciders: beauwilliams
---
# 9 — Domain skills and the release skill

## Summary

Every scope that runs podio writes its own charter for a PR-handling domain, and the charters drift apart. This record adds **domain skills**: charters podio ships for common domain roles, chosen when a domain is launched. The first is `release`.

1. **A skill is a versioned charter, not a tier.** A domain launched with a skill is an ordinary domain: same roster, same owner rule, same guard profile. The skill supplies its prompt, the commands it expects and the config keys it reads.
2. **Launch flag.** `podio launch domain <name> --skill release` records the skill and its version on the thread. `podio status` and the page show it.
3. **Pinned per scope.** A scope pins a skill version in config. Updates are an explicit step, checked before they apply. A running domain keeps the version it started with until it is relaunched or told to reload.
4. **Scopes may supply their own skills,** from a directory in their own repo, under the same layout.
5. **The `release` skill owns release work:** keeping PRs mergeable, cards through `podio ready`, tags and publishing, and release PRs. It adds no authority. Merges stay behind the scope's merge policy and the person's cards.
6. **Migration.** A scope's existing PR domain becomes a release domain by relaunching it with the skill. Its name, PRs, records and `pr_owners` entries don't change.

This does not bring back PR stewards (below). Two scopes that run podio each have a PR-handling domain today, and both would adopt the same skill so they run one standard.

## Motivation

podio already lets a scope name a domain that owns PR work (`pr_owners`, `domains.<name>.prs`), and RFC-8 gives that domain holds, merge order and direct requests. What the domain should *do* is still written by each scope in its own vars and prompt. The charters cover the same ground (rebase a PR that fell behind, nudge a stuck author, open a Merge card with `podio ready`, tag, publish, open the release PR), and they differ in small ways that matter: when to nudge, what counts as mergeable, whether a tag needs a card. A fix to one charter doesn't reach the others, and a new scope starts from nothing.

### Why this is not the steward the kit rejected

The kit once had a PR steward as its own kind of agent, with its own tier, prompt, guard profile and launch command, one per PR or per batch. It was removed because a per-PR steward is really a task agent, and an inefficient one: it paid for a whole agent context to do a bounded job, and a PR with no steward went unseen. It didn't fit the orchestrator, domain and task architecture, and the kit left PR work to an ordinary domain a scope names.

A release domain is a different thing. It is a true domain agent. Its domain is release work, a continuing area of responsibility with its own records, lessons and roster entry, not a single PR's lifetime. It hands bounded build and fix work to task agents (RFC-4) like any domain. What is new here is only that podio ships a good charter for it. A skill adds no tier, no guard profile and no command family. Nothing in this record reverses the kit's earlier decision.

## Proposal

### 1. Skill layout

Skills live in the podio repo under `skills/<name>/`, shipped with the binary:

| File | Contents |
|---|---|
| `skill.json` | `name`, `version` (an integer, bumped on every change to any file), `summary`, `commands` (the podio commands the charter uses, so `doctor` can check they exist), `config` (the keys it reads, with the defaults it assumes), `needs` (the minimum podio version). |
| `charter.md` | The prompt: outcome, scope of authority, what needs a person, what to hand to task agents, how to report. |
| `vars.schema.json` | Optional. The launch vars the skill accepts (for example the repos it covers). |

The charter is the domain's prompt body. Scope-specific text (repo names, branch rules) comes from the scope's vars and is appended, never edited into the skill. A skill file carries no secrets and no repo names.

**Scope-supplied skills.** A scope may keep skills in `.podio/skills/<name>/` in its own repo, in the same layout. A name that exists both as a scope skill and as a shipped one is refused as ambiguous, unless the scope sets `skills.shadow_shipped: true`, in which case the scope's wins. A scope can't swap out a shipped skill by accident. A scope skill is pinned and verified the same way (§2), by the commit of the scope's own repo.

### 2. Versions, pinning and updates

- **Pin.** `skills.<name>.pin` (scope config) holds the version a scope runs. A launch with no pin uses the shipped version and records it as the pin.
- **Where updates come from.** A shipped skill's new version arrives with a new podio release. A scope skill's arrives with a new commit on the scope's repo. podio takes a scope skill only from that same repo, at a commit that descends from the pinned one; anything else is refused.
- **Taking an update.** `podio skill update <name>` shows the diff of `charter.md`, `skill.json` and `vars.schema.json` between the pin and the version it would move to. It applies only on `--accept`. A change that widens authority (a new command in `commands`, a new config key read, a changed `needs`) is marked, and central may not accept it alone: it opens a decision for the person on the page. A change that only narrows or clarifies applies on central's `--accept`.
- **Verification.** Each file's hash is recorded with the pin. `podio doctor` checks once per session that the files on disk match the pin and that every command in `commands` exists, and reports a mismatch as an error. A domain whose skill fails the check isn't woken with it.
- **A running domain.** It keeps the version it started with. A new pin takes effect when the domain is relaunched, or when central runs `podio skill reload <domain>`, which sends the domain the new charter as a `request` and records the new version when it acknowledges. `podio status` shows a domain running an older version than the pin as `stale`. A skill change is never applied to a domain mid-turn.

### 3. Launch and display

`podio launch domain <name> --skill release [--skill-version <n>]` launches the domain as today and also records `skill` and `skill_version` on the thread row, plus an event (`thread.skill`). `--skill-version` is for a scope that wants to launch below its pin while it tests an update; it is refused above the pin.

- `podio status` and the roster show `release@3` beside the domain, and `stale` when it lags the pin.
- The page's roster shows the skill and version as a label on the domain, and a stale label links to the pending update.
- The thread's tier stays `domain`. Nothing in the owner rule, the guards or the relay looks at `skill`.
- `podio launch domain` without `--skill` is unchanged.

### 4. The release skill

**Outcome.** Every open PR the domain covers is either mergeable and carded, waiting on a named thing, or closed; releases are tagged and published on the scope's schedule; release PRs are opened and kept current.

**What it may do alone**

- Rebase or merge the base into a PR branch that fell behind, when the result has no conflicts.
- Nudge the author or owning domain when a PR is idle, with `podio send` under RFC-8's rules.
- Open a Merge card with `podio ready` once the PR meets the repo's checks.
- Set merge order, and clear holds, as RFC-8 §1 allows the PR domain.
- Prepare a release: bump versions, write the changelog and open the release PR.
- Tag and publish an ordinary release, **only** where the scope's release route is `domain` and its merge policy allows the tag without a person.
- Hand build and fix work to task agents.

**What needs a person card**

- Any merge the scope's merge policy doesn't allow without one. The skill opens the Merge card; the person or the page's own class rules decide.
- A tag the config treats as a deploy, a payment or a policy change.
- Resolving a conflict that needs a judgement about intent.
- Anything that loosens a policy key.

**What it never does.** It does not merge by its own judgment, treat a message as approval (RFC-8 §3), or edit `pr_owners` or any other central-owned key.

**Relation to PR ownership.** The skill reads `pr_owners` and `domains.<name>.prs` and adds no key for them. A release domain is the domain `pr_owners` names, and other domains hand it PRs with `podio pr add --domain`. A domain whose `domains.<name>.prs` names another domain still has its PRs managed there. A scope with no PR owner can still launch the skill; it then covers only the repos in its vars.

**Relation to RFC-8.** Where `messages.direct` is on, the release domain is the receiver the default (`to_pr_owners`) opens. It sets and clears `pr.hold` and `pr.after` as RFC-8 allows the PR domain, and answers a release `request` with `--reply-to`. Nothing in the skill needs direct messaging; with it off the domain works through central as today.

**Config keys it reads:** `pr_owners`, `domains.<name>.prs`, `release`, the repo's merge and gate settings, `messages.direct`, and `skills.release.*` for its own options (`nudge_after`, default `24h`, matching `page.stale_after`).

### 5. Migration

An existing PR domain becomes a release domain without a new thread or store change.

1. Central pins the skill: `podio config set skills.release.pin 1`.
2. The domain is relaunched with `podio launch domain <name> --skill release`, reusing its name. The thread row keeps its id, records, lessons, spend and roster entry; `skill` and `skill_version` are added.
3. `pr_owners` and `domains.<name>.prs` need no change. The domain's old charter text is folded into its vars as scope text, which the skill appends after its own charter.
4. `podio doctor` lists the differences between the old charter and the skill's, so the scope sees what changed in the domain's rules before the first turn.

PRs, cards, holds, messages and events keep the domain's name throughout.

### 6. Names

Two things now carry the word release: the policy key `release` (who ships an ordinary release: `domain` or `deploy`) and the `release` skill. They answer different questions, but "release domain" next to `release: domain` is easy to misread. See the first open question.

### 7. Not in this record

- Other skills. `release` is the first; the layout and flag are written so a second can follow without a new record.
- Sharing skills between scopes beyond the scope's own repo.

## Alternatives

- **A template again.** A `templates/release.vars.json` is the old steward design under another name, and has no version, pin or check.
- **A new tier.** The reason the kit removed stewards. A skill is a property of a domain thread.
- **Charter text in each scope's vars.** What we have, and what drifts.
- **Auto-update to the newest charter.** Cheaper, but a charter that gains a command changes what a running agent may do, so a person has to see that change.

## Open questions

1. **The name collision.** The skill `release` and the route `release: domain|deploy`. Options: rename the skill (`releaser`, `ship`), or rename the route. **Recommendation:** keep the skill `release`, since that is the name the person chose and it is what the domain does, and give the route a clearer name, `ship_by`, read as an alias of `release` the way RFC-6 kept `audit.strategy` as an alias, with docs and the page showing `ship_by`. Renaming the stored key is deferred.
2. **The release skill's merge authority.** Should it ever merge on its own, for example a release PR it opened? **Recommendation:** no. It opens the Merge card, and the scope's merge policy and the person decide, as for any PR. The one thing it may do alone is tag and publish an ordinary release where the route is `domain`. A scope that wants more loosens its own policy through the page.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-11 | Initial draft. | **structural** |
