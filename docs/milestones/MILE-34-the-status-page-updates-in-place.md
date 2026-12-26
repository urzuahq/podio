---
Stable-Id: 01MAK1Z7G4QHTWV5H8YAJ018C0
Status: InProgress
Phase: 17
Track: page
Depends-on: MILE-26
Priority: P1
---
# 34 — The status page updates in place

## What

The status page takes every update in place: the document is never replaced for new data, and nothing the person is doing moves or resets.

## Why

The maintainer asked for this on 2026-12-24: the page reloaded itself for every change, which is bad to use and disrupts the person. It saved what it could across the reload, but not the cursor, a selection, an armed button or a passkey prompt, so it had to wait for all of them and then flashed.

## Done means

- A changed store reaches an open page without a reload, and the cards that didn't change keep their nodes. — evidence: test:scripts/page_browser_test.mjs, test:crates/podio-cli/src/web/render.rs
- Typed text, cursor, focus, selection, the open item, open sections, scroll, a press or hold, an armed button and an open passkey prompt survive an update. — evidence: test:scripts/page_browser_test.mjs
- What a person confirms is what was shown: a press counts only when its button is the same from press-down to release, and is sent as it was at press-down; otherwise the page says so. — evidence: test:scripts/page_browser_test.mjs
- No update moves a button or row while the pointer or a finger is on or near it, or it has keyboard focus, and a hand at rest doesn't freeze the page. — evidence: test:scripts/page_browser_test.mjs
- Every change the page makes by itself goes through one gate, and a test fails when one goes around it. — evidence: test:scripts/page_browser_test.mjs
- With 270 cards the page loads, rests and updates no slower than before, and no update stops it for long, measured with scripts/page_speed.mjs. — evidence: test:scripts/page_browser_test.mjs
- New rows wait behind an `n new` button while the list is in use. — evidence: test:scripts/page_browser_test.mjs
- A restart and a short drop are silent, and only a page the server can no longer serve asks for a reload. — evidence: test:scripts/page_browser_test.mjs
- CI runs the browser test. — evidence: test:.github/workflows/browser.yml
- The person has used it and says it works.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record, at the maintainer's request. | **structural** |
> | 2026-12-26 | InProgress: #261 is merged and live. The evidence clauses are back; they were left off the new record because one can't start at Planned with evidence that resolves. GitHub runs the browser test on each pull request that changes the page's files (#277). Open: the person has used it and says it works. | **substantive** |
