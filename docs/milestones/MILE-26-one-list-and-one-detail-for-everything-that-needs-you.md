---
Stable-Id: 01MAFG55A8ATJH3VBXH1FD7074
Status: InProgress
Phase: 17
Track: page
Depends-on: MILE-20
Priority: P0
---
# 26 — One list and one detail for everything that needs you

## What

Every row in Needs you, Decisions, PRs and To-do opens its card in one detail: beside the list on a wide screen, over the whole screen on a phone. The row carries the main action itself.

## Why

The person said the page was "very non-standard" and inconsistent (urzuahq message 4537, 2026-12-22). Reproduced in a browser: with an item open, a click on another row opened and at once closed it, so it took two; and a to-do opened in place while a PR's row left for another tab.

## Done means

- One click on any row shows its own card, whatever its kind, and nothing but a link that says so leaves the page. — evidence: test:crates/podio-cli/src/web/inbox.rs, test:crates/podio-cli/src/web/queue.rs
- Each card's buttons are in the page once and act only at the pinned head. — evidence: test:crates/podio-cli/tests/serve.rs
- A row's button is the card's next step or its recommended reply, never a guess. — evidence: test:crates/podio-cli/src/web/inbox.rs
- A refresh keeps the selection and typed text, and a signed-in page refreshes by itself. — evidence: test:crates/podio-cli/src/web/inbox.rs
- The person has used it and says it works.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-22 | Initial record. The refresh was stuck for anyone signed in: a setting shown with its stored value counted as typing. | **structural** |
