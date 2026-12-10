---
Stable-Id: 01M9DFDP1YQ687DAZ71MQ1HPW1
Status: Planned
Phase: 6
Track: rust-port
Depends-on: MILE-2
Target: 2026-12-10
---
# 5 — Thread runtime

## What

The parts that run the threads themselves: prompts and their placeholders (tier templates are data each scope configures), `launch`, the session-start prompt hook, the tool guard hook and its profiles, the code-mode cell, host health, `doctor`, security settings, and installing the binary on each machine.

## Why

Threads are launched and held to their profile by these; without them the cutover would leave threads on the old hooks.

## Done means

- A thread launched by the Rust `podio launch` gets its filled prompt back after compaction, and its guard refuses what its profile refuses.
- The installer puts one release binary on every machine a scope lists.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Target moved by RFC-5. | **editorial** |
> | 2026-12-10 | Target moved to 2026-12-10: the port finishes today and shadow running starts tonight. | **editorial** |
