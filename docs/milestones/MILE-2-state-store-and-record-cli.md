---
Stable-Id: 01M9DFDDZF2WWDZN2TD35EFSTM
Status: Planned
Phase: 3
Track: rust-port
Depends-on: MILE-1
Target: 2026-12-23
---
# 2 — State store and record CLI

## What

Layer 3 (ADR-2): the state store and the record commands in Rust: threads, PRs and their class, decisions, todos, risks, the deploy queue, spend, messages (send, inbox, owed, replied, resend, undelivered, delivered), the log, lessons, notes and headline, config and policy, digest, `ready`, and the relay that lets another machine's threads use the store. The store's schema is written down as a spec (state v1) and is the one the running engine uses, so both engines read and write the same store.

## Why

Every thread calls these commands all day; the status page, settle and the cutover depend on them.

## Done means

- A conformance run drives the same command sequence through the Rust and the running engine, each against a copy of a real store, and their outputs and resulting stores match.
- A thread on a second machine runs the record commands through the Rust relay.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
