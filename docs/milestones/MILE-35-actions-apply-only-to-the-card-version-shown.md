---
Stable-Id: 01MAK8G2DTSWDKSK733KVNFTEP
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 35 — Actions apply only to the card version shown

## What

On the status page's server, an action takes effect only on the exact version of the card the person was shown. The server decides this, not the page's script.

## Why

The person's word should cover what they read and nothing else, however fast a card is edited and whoever writes it. An id made from the card's content, compared in the write itself, holds an action to that.

## Done means

- A card's id changes with anything the card shows or asks, and holds while only checks, queues or the person's own notes move ([page.md](../../spec/page.md), Card fields).
- Every action on a card names it, and is refused without it.
- The id is compared in the write that records an answer, Done, Not doing or a note, and right before each call that changes GitHub or pushes a commit.
- Each item of Merge all and Approve all is held to its own card.
- An approval kept for later covers the PR, head and class it was given for, and an override only what its button named. No approval goes over changes requested unless its button said so.
- What GitHub did for a tap is recorded once and settles its task, whatever became of the card.
- An id from an older podio is answered as a changed card.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record. | **structural** |
