---
Stable-Id: 01M9ZS56GPGX28BJN3CPR4QD0C
Status: Planned
Phase: 11
Track: page
Depends-on: MILE-9
Blocked-on:
Target: 2027-01-22
Priority: P1
---
# 10 — Inbox screen

## What

The page's main screen becomes an inbox built from the kit: a count header, fixed sections with what needs the person first and the oldest wait first, compact rows that show the literal question, a peek panel, question and approval cards, an undo bar, and the kit's keyboard map.

## Why

Answering is most of what the person does on the page; the inbox puts the waiting items first and makes each answer one or two keys.

## Done means

- A count header and fixed sections, needs-you first and oldest wait first, shown by tests.
- Question and approval cards answer with number keys and Enter, and an answer can be undone for a short window before it is written, shown by tests.
- J/K move, Space peeks, Esc undoes then closes then clears, and E clears a card, shown by tests.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P1, target 2027-01-22, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
> | 2026-12-16 | Implemented on ui-kit v1.11.0, per decision 4246 (build it now): For you is the kit's `uk-count-header` and `uk-session-list` in its fixed sections, each card in its row's peek with numbered options for the card's own guarded buttons, posted only when the kit's undo window closes; E clears a card from the view only. Spec: [page.md](../../spec/page.md) (Inbox, Answer options, Inbox keys). Tests in `crates/podio-cli/tests/serve.rs` and `src/web/inbox.rs`. Status unchanged. | **substantive** |
