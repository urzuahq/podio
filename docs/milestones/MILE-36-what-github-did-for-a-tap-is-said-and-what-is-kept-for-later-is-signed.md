---
Stable-Id: 01MAKV60ASNEBVCKWSNZKXVSTW
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 36 — What GitHub did for a tap is said, and what is kept for later is signed

## What

The status page says exactly how far each action got, on GitHub and in the store, and an approval it keeps for later can't be widened by an edit of the store. It builds on [MILE-35](MILE-35-actions-apply-only-to-the-card-version-shown.md).

## Why

An approval that stands on GitHub after its merge failed is something the person must know. A kept approval is acted on when nobody is watching, so what it covers has to be checked, not trusted.

## Done means

- An action that did part of its work says which part, in its answer or on its card ([page.md](../../spec/page.md), Actions).
- On a page served through the broker, a kept merge or approval is acted on only while the page's signature covers what the person gave it for. An entry kept before that asks again.
- A merge that posts its own approval reads the PR again before it merges.
- An approval whose reviews GitHub never shows is given up after three hours without an answer, and the card asks again ([MILE-37](MILE-37-a-tap-that-fails-later-tells-its-owner-and-central.md)).
- `merge.done` names the head GitHub merged and is written together with the settled task.
- A write through the broker is refused when anything its card was made from changed since it was read.
- A gate card whose reviews can't be read says why and offers no approval, and a tap GitHub's limit stops says when to tap again.
- A settings change applies only while the setting is what the page showed.
- An override's record names all it went past and who asked for changes, and a kept approval says when its card was retitled since.
- A debug build stops on any field a card gains after its id is made, however deep.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record. | **structural** |
> | 2026-12-24 | The signature covers the time of the tap; the page's own writes take turns. | additive |
> | 2026-12-24 | A malformed write or kept entry is an error, never a check passed. | additive |
> | 2026-12-24 | What a card says of an unreadable review, a setting, an override and a reworded card. | additive |
> | 2026-12-28 | GitHub's hourly limit is told from its short one by the answer's status and what is left, so a card names the right time to tap again. | additive |
