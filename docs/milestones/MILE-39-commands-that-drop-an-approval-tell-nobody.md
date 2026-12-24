---
Stable-Id: 01MAMNHXKM7YHCEM54HN5FYT3P
Status: Planned
Phase: 17
Track: rust-port
Priority: P2
---
# 39 — Commands that drop an approval tell nobody

## What

A command that drops an approval the person gave on the page tells the task's owner and central, as the page's own watch does ([MILE-37](MILE-37-a-tap-that-fails-later-tells-its-owner-and-central.md)). Not started.

## Why

`podio todo set --merge`, `done`, `skip` and `rm` can take away a kept approval or a queued merge. They write the task outside the page, so the message that every other end of a tap sends isn't sent, and the person goes on believing the PR will merge.

## Done means

- Each of the four commands, run on a task with a live approval or queued merge, tells the owner and central once, naming the command and who ran it.
- Whoever ran the command isn't messaged about it.
- A command that keeps the approval, or acts on a task without one, tells nobody.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record. | **structural** |
