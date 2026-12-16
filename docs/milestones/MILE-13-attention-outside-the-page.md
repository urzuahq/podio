---
Stable-Id: 01M9ZS6HY6S1VQJKT3V6TG0AQP
Status: Planned
Phase: 14
Track: page
Depends-on: MILE-10
Blocked-on:
Target: 2027-02-19
Priority: P2
---
# 13 — Attention outside the page

## What

Counts in the tab title and a badge, a command palette with filters, and a feed of notifications sent, with pushes taken from podio's notify framework.

## Why

The person isn't always looking at the page; what needs them should reach them without a second notification system.

## Done means

- The tab title and badge show the count that needs the person, shown by tests.
- A command palette opens with a key and filters by state, agent, machine and PR, shown by tests.
- The notification feed lists what podio's notify framework emitted, shown by tests.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P2, target 2027-02-19, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
> | 2026-12-16 | Built now rather than later, per urzuahq decision 4246: the tab title and badge use the inbox count header's number, the kit's command palette (Ctrl/⌘ + K) filters by state, agent, machine and PR, and a read-only feed lists the notifications the store records for podio's notify framework. | **substantive** |
