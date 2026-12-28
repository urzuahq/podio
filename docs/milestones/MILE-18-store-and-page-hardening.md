---
Stable-Id: 01MACVYXJPN7S4NT3Q00EGDV4Y
Status: Planned
Phase: 17
Track: page
Depends-on: MILE-4
Priority: P2
---
# 18 — Store and page hardening

## What

Two store-level follow-ups to the status page (MILE-4): one process per store runs the merge, deploy and queue watchers, and no command loads every event payload or grows the store by copying a whole config map per change.

## Why

Two pages on one store with different environments spent an approval on a false refusal, and full-payload reads once took a host to 14.6 GB. They were GitHub issues #161 and #158; urzuahq decision 4455 moved them into records.

## Done means

- Only one `podio serve` per store runs the merge, deploy and queue watchers (a store lease, or `--no-watchers` for secondary pages), and a config-not-found refusal names the paths it tried (was #161).
- `podio guard report` and `podio brief` (with or without `--since`) load only the events they report and only the payload fields they print, never every event's payload as the page did before #159; and `config set strategies.<x>.<y>` records the changed key, not the whole strategies map (was #158).

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-21 | Initial record: the open GitHub issues it lists move here, per urzuahq decision 4455 (podio keeps its follow-ups in records, not issues). | **structural** |
> | 2026-12-27 | `podio log` prints each event as it reads it, and `--until` ends the span. | additive |
