---
Stable-Id: 01M9ZS6K5194VV7BH1BKBM7Z98
Status: Planned
Phase: 16
Track: page
Depends-on: MILE-9, MILE-8
Blocked-on: an RFC for serving several scopes from one page, not yet written
Target: 2027-03-19
Priority: P3
---
# 15 — One page for several orchestrators

## What

One served page with a tab for each scope, each tab showing that scope's inbox and decisions, and a badge across tabs with the counts that need the person. An RFC settles the design first: the scope list lives in podio's own serve configuration, not a repo's; whether each tab's actions stay signed and authorised per scope, as MILE-8 isolates them; and whether one process reads every scope's store or each scope keeps its own backend.

## Why

The person runs more than one orchestrator and today opens one page for each; one page puts everything that needs them in one place.

## Done means

- One page serves several scopes as tabs, with a count badge across tabs, shown by tests.
- An action in one tab is authorised and recorded only in that tab's scope, shown by tests.
- The open questions above are settled in an RFC or ADR this record implements.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P3, target 2027-03-19, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
> | 2026-12-16 | Built ahead of MILE-8 behind the existing passkey and step-up, per decision 4246: ADR-4 (Proposed) settles the open questions; `podio serve --tab` serves several scopes as tabs with a count badge, each acting only in its own scope, shown by tests in `crates/podio-cli/tests/serve.rs`. | **structural** |
