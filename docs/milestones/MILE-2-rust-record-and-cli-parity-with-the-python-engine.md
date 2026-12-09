---
Stable-Id: 01M9DFDDZF2WWDZN2TD35EFSTM
Status: Planned
Phase: 3
Track: rust-port
Blocked-on: MILE-1
---
# 2 — Rust record and CLI parity with the Python engine

## What

Layer 3 (ADR-2): the state store and the CLI commands for threads, PRs, todos, decisions, messages and the relay, in Rust, with the same results as the Python engine.

## Why

The record and CLI are what every domain calls; until they are in Rust, the engine can't move. ADR-2.

## Done means

- A conformance suite under examples/ drives the same command sequence through the Python and Rust engines and their outputs match.
- `podio thread list`, `podio todo add`, `podio decision add` and `podio pr add` from the Rust binary read and write a state store the Python engine also reads.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
