---
Stable-Id: 01MAMA38WVFFEKYTWA93Q9W99Z
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 37 — A tap that fails later tells its owner and central

## What

When something the person tapped on the status page ends without a merge after they left, the task's owner and central are messaged at once ([page.md](../../spec/page.md), When a tap fails later).

## Why

The person believes a tapped card is done. An approval that failed was marked on its card and logged, and nobody was told.

## Done means

- Every end of a kept approval or merge tells the owner and central once, from the write that ends it, whichever server makes it.
- An approval undone by `podio ready` is only a line in central's inbox: the owner did it, and the card asks again.
- Whose move it is follows a cause set where the failure was found, never its words.
- An owner who can't be reached is central's to relay to, once.
- GitHub giving no answer ends no approval within three hours, and is one message for all the cards it holds up.
- A kept approval ends a day after the tap at the latest, unless a hold, an order or a base PR stops it.
- The message says what the person did, what failed, and whose move it is.
- Central's thread is messaged unless `central_wake` is `never`, since a failed tap is urgent, and a central that owns the task gets one message.
- The card stays on the person's list as failed.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record. | **structural** |
> | 2026-12-24 | Time without an answer is counted by itself; a PR GitHub won't show is an answer. | additive |
> | 2026-12-24 | An approval that is over needs a new tap, whatever it ended for. | additive |
> | 2026-12-24 | A kept approval lasts a day; the time without an answer is kept beside the watch. | additive |
> | 2026-12-24 | A hold, an order and every answer end the note of GitHub not answering. | additive |
> | 2026-12-26 | A wait on a hold, an order or a base PR doesn't count, and the day goes on after it; an hour is given once. | additive |
> | 2026-12-27 | A wait that ends while no page server runs counts until the last one did; the owner hears when podio can't tell whether a merge went through. | additive |
