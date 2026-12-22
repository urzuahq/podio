---
Stable-Id: 01MAF2DJBFEJJGZYYSKFSKKTAZ
Status: InProgress
Phase: 17
Track: page
Depends-on: MILE-10, MILE-11, MILE-14
Priority: P1
---
# 20 — Status page in tabs

## What

The status page shows one tab at a time in place of one long scroll: Needs you (everything waiting on the person), Decisions, PRs, To-do, and More (settings, history, risks and work in flight). The bar sits at the bottom on a phone and at the top on a wider screen.

## Why

The person asked for it on 2026-12-22: the scrolling page doesn't work for them, and PRs, decisions and tasks should be separate queues beside the whole list. The audit in `docs/research/page-ux-audit-2026-12-18/README.md` measured the page at 14 phone screens.

## Done means

- Each card is in one queue, and the queues' counts add up to Needs you. — evidence: test:crates/podio-cli/src/web/inbox.rs
- The tab is in the URL, so Back works and a link to a PR's card opens its tab.
- The person has used the tabs on their phone and says they work.
- A button that can't be pressed says why.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-22 | Initial record, asked for by the person in podio's thread; it replaces waiting for the ui-kit review of the structure. | **structural** |
