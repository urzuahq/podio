---
Stable-Id: 01MAMSA1V9BP6S1XF3RTN0J1W0
Status: Planned
Phase: 17
Track: rust-port
Priority: P2
---
# 42 — An ask is answered and closed from another machine

## What

A domain on a machine that reaches the store through the relay can close an `ask` another domain sent it, as a domain on central's machine can. Not started.

## Why

An `ask` reaches a domain on another machine, and stays in `owed` until it is answered. What that domain can do about it depends on `messages.direct.mode`:

- **`on`:** `podio send <domain> --kind reply --reply-to <id>` works over the relay, and closes the ask in the same write.
- **`off`, the default:** a direct `reply` is refused, on any machine, so the answer goes in the other's thread, through central, or as another `ask`. The first two leave the ask open until someone runs `podio replied <id>`. The relay carries only a list of commands (`ALLOWED` in `relay.rs`), and `replied` isn't one, so a domain elsewhere can't. `--reply-to` can't go to central either, since it answers only the message's sender. `podio send <domain> --kind ask --reply-to <id>` does close it, but that answer is owed in turn.

So with direct messages off, such an ask waits for central to close it.

## Done means

- `podio replied <id>` run over the relay closes a message addressed to the domain that runs it, and nothing else.
- Over the relay it is refused for a message addressed to another domain or to central, and for a task.
- `podio send` tells the receiver of an ask how to close it from where it runs.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-24 | Initial record. | **structural** |
