---
Stable-Id: 01MAF6CQA2VDN2M09H3FJ3GDC4
Status: Planned
Phase: 17
Track: rust-port
Depends-on: MILE-19
Priority: P2
---
# 21 — An overview of podio for someone new

## What

One plain page in this repo that explains podio to someone who has never used it: the tiers and why domains exist, how a request becomes merged work, the status page and its buttons, what wakes whom, how context is kept small, receipts and settlement, policy, and which machine may touch production.

## Why

The specs and `docs/setup.md` are the reference; nothing explains the whole. The first operator's private guide did, and was removed on 2026-12-22, when the maintainer asked for podio to have its own docs.

## Done means

- The page covers each topic above and links to the spec that defines it.
- Every command and behaviour it names is true of the current build.
- It names no operator's own setup, projects or hosts.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-22 | Initial record. | **structural** |
> | 2026-12-28 | `docs/setup.md` starts at building the first copy, launches the threads in an order that works and says which folders a machine uses. | additive |
