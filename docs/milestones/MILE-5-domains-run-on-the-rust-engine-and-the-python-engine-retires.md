---
Stable-Id: 01M9DFDP1YQ687DAZ71MQ1HPW1
Status: Planned
Phase: 6
Track: rust-port
Blocked-on: MILE-4
---
# 5 — Domains run on the Rust engine and the Python engine retires

## What

The domains run on the Rust engine, and the Python engine in the dotfiles is retired.

## Why

The point of the port (ADR-1, ADR-2): one engine, shipped as one binary, used by everyone.

## Done means

- Every live scope's domains run the Rust `podio` binary for a week with no fallback to the Python engine.
- The Python engine's command is removed from the dotfiles, and its docs point to podio.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
