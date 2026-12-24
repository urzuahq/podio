---
Stable-Id: 01MAJC92TNGG5JYPYASK303346
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 33 — A send survives an overloaded machine

## What

`podio send` stores the message, tries it once, and leaves the retries to the page's server. The sender is told that delivery is pending and doesn't send the message again.

## Why

On 2026-12-23, with the machine at load 59, sends timed out and podio told their senders to send by hand. One report reached its thread three times, because a send that times out may still arrive.

## Done means

- A send that fails for a passing reason is stored, exits 0 with `pending: true`, and is delivered later with nobody's help.
- A retry reads the thread for the message before it sends, and sends nothing while it can't tell; `podio delivered` and `podio resend` settle a pending message.
- The by-hand hint shows only once podio has stopped trying, or has no route.
- An error is one line, never a stack trace.
- A send whose result is lost over the relay says how to check it, and repeating it with its key sends nothing twice.
- The store isn't locked while a message is being delivered.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-23 | Initial record. | **structural** |
