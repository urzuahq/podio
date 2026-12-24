---
Stable-Id: 01MAMQ7Y16E21GF87F7X2AMQYG
Status: Planned
Phase: 17
Track: rust-port
Priority: P2
---
# 40 — A kept approval that can't be verified waits untold

## What

In isolated mode, a kept approval whose signature no longer counts is dropped, and the task's owner and central are told, as for every other end of a tap ([MILE-37](MILE-37-a-tap-that-fails-later-tells-its-owner-and-central.md)). Not started.

## Why

The watch doesn't act on such an entry and doesn't end it either, so it waits for ever and nobody hears of it. The message MILE-37 sends doesn't fit: it says the user approved the PR, and an entry that can't be verified is no evidence of that.

## Done means

- The entry is dropped, and the card asks again.
- The owner and central are told once, in words that claim nothing about the user: *an approval kept here can't be verified, so it was dropped*.
- An entry whose signature counts is left alone, and so is every entry where the page isn't isolated.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record. | **structural** |
