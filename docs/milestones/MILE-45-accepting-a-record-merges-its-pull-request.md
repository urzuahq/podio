---
Stable-Id: 01MB43KF5YN3SW3RFZMWDBH773
Status: Planned
Phase: 17
Track: rust-port
Priority: P2
---
# 45 — Accepting a record merges its pull request

## What

An Accept card does the whole answer in one tap: it accepts the record as the person, approves its pull request on GitHub at the commit that tap made, and merges it when the checks are green. Not started.

## Why

An acceptance from the page is a commit. Where the merge rules ask for the person's approval of an accepted record, that commit isn't one, so a required check stays red and a second card asks for the same answer again. RFC-10 was accepted on the page on 2026-12-30 and then needed a Merge card.

## Done means

- An Accept card whose record is on an open pull request says, before the tap, that it also approves and merges it.
- After one tap the record is accepted, the pull request is approved as the person at the accept commit, and it merges when its checks are green. No second card is filed.
- If the approval or the merge can't go ahead, the record stays accepted and the card says what is left and whose move it is.
- The tap approves only what the card showed. If the pull request moved after the card was made, or holds more than the record, the card says so and doesn't approve or merge.
- The approval covers the accept commit only. A later push needs its own.
- A card for a record with no open pull request works as it does today.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-30 | Initial record. | **structural** |
