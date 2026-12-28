---
Stable-Id: 01MAJ28XEVR5DSJQ8YHD80S9AC
Status: Planned
Phase: 17
Track: rust-port
Depends-on: MILE-31
Priority: P1
---
# 32 — The page sends notifications with your own tool

## What

A scope picks who sends its notifications: a tool, which the page runs with no agent, or a skill, which the orchestrator follows. podio decides when and what, and knows no transport.

## Why

The maintainer asked for this on 2026-12-23. A skill needs an agent, so a notification waited for the orchestrator's hourly pull and spent its context. A program run by the page costs neither and arrives at a time that can be predicted.

## Done means

- With a tool turned on, a new item is sent once, by the page, after `notify.gather`; `podio pull` announces nothing and `podio notify` queues for the page.
- Turning a tool on takes a fresh passkey step-up, and a file changed since is never run.
- A failing or changed tool is reported by `podio doctor` and on the page.
- `docs/notifications.md` says how to write and turn on a tool, and how to use a skill instead.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-23 | Initial record, at the maintainer's request. | **structural** |
> | 2026-12-28 | The guide says that up to three new items come one by one and more as one count, and that `notify.gather` is for the tool alone. | additive |
