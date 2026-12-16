---
Stable-Id: 01MA04AMK561F1HEZV4PAVF2A6
Status: Proposed
Date: 2026-12-16
Author: beauwilliams
Deciders: beauwilliams
---
# 4 — One page serves several scopes, each tab acting only in its own store

## Context

The person runs more than one orchestrator and opens one status page for each (MILE-15). One page with a tab per scope puts everything that needs them in one place. MILE-15 left three questions open: where the list of scopes lives, whether each tab's actions stay authorised per scope, and whether one process reads every store or each scope keeps its own backend. The person decided on 2026-12-16 (decision 4246) to build it before MILE-8's signed actions, behind the existing passkey and step-up.

## Options considered

| Question | Option | Pros | Cons |
|---|---|---|---|
| Where the scope list lives | `podio serve --tab <scope>`, in the machine's service command | machine-level; nothing a repo, a store or an agent writes can add a scope; no new config file | changing the list restarts the service |
| | a key in a scope's or repo's config | set with `podio config` | one scope, or a repo, would choose what the person's page reads from other scopes |
| | a key in `~/.config/podio/security.json` | machine-level | the page's own `/security/set` writes that file |
| Authorising actions | each tab authorised and recorded only in its own scope | today's checks, unchanged, per scope | needs scope-bound card ids, since ids repeat across stores |
| | one authorisation for the page, recorded where the card says | simpler | one store's record could settle another's work |
| Reading the stores | one process, one context per scope, each store opened through its own | one port, one sign-in; the per-scope code is today's | a few process-wide pieces (read token, write pacing) are shared |
| | one process per scope behind a proxy page | full isolation | a proxy, cross-port sessions and a second set of origin checks |
| | one merged store | one read | merges what must stay apart |

## Decision

- **The scope list is `podio serve`'s own configuration.** `podio serve <scope> --tab <other> [--tab …]` serves the first scope and each `--tab` scope from one process. The list is the command line of the machine's service, never a repo's or a store's config, so no agent's write changes which scopes the page shows. Without `--tab` the page is today's one-scope page, unchanged.
- **Each tab's actions are authorised and recorded only in that tab's scope.** Each scope is served by its own instance of today's server state under `/s/<scope>`: its own store context, `answerers`, `page.*` and security settings, card checks, step-up challenges and builder. Every card id a tab shows carries its scope (`<scope>~<id>`); an action naming a card of another scope, or none, is refused before anything is read, and the scope's handlers then check the card against their own store as today. A step-up is bound to the action as today and is checked only by the tab that issued it. A step-up window opened in one tab is honoured only in that tab. The root of the page serves only the shared files, the tab counts and a redirect to the first tab, and takes no action.
- **One process, one context per scope; nothing shared or merged.** Each scope keeps its own store, read and written only through its own context. The passkeys and sessions are the machine's files, as they are today for every page on the machine, so one sign-in serves every tab; the cookie, its flags and the session's rights are unchanged.

Every safety property of the one-scope page holds per tab: passkeys, step-up and its window rules, CSRF, the Host and Origin checks, card and head binding, never merging on red, and Override red checks. MILE-8's signed actions, when they land, sign each action for its own scope.

## Consequences

- `spec/page.md` (Several scopes) specifies the routes, the tab strip and badge, the scope-bound card ids and the per-tab step-up window.
- The GitHub read token is process-wide, so a page of several scopes reads on the machine's `github_reads` setting, not any one scope's override. GitHub write pacing (`page.github_write_gap`) is also one per process.
- Caches keyed by todo id (merge checks, the watch's timers) are keyed by scope as well, since ids repeat across stores.
- A session, signed in once, reaches every tab's sessionless and session-level actions. Today a session already reaches every page on the same host name, since the cookie is per host; a page on a host name of its own (RFC-7) keeps that boundary at the page.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Proposed, per decision 4246. | **structural** |
