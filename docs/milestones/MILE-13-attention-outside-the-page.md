---
Stable-Id: 01M9ZS6HY6S1VQJKT3V6TG0AQP
Status: Done
Phase: 14
Track: page
Depends-on: MILE-10
Blocked-on:
Target: 2027-02-19
Priority: P2
---
# 13 — Attention outside the page

## What

Counts in the tab title and a badge, a command palette with filters, and a feed of notifications sent, with pushes taken from podio's notify framework.

## Why

The person isn't always looking at the page; what needs them should reach them without a second notification system.

## Done means

- The tab title and badge show the count that needs the person, shown by tests. — evidence: test:crates/podio-cli/src/web/attention.rs
- A command palette opens with a key and filters by state, agent, machine and PR, shown by tests. — evidence: test:crates/podio-cli/src/web/attention.rs
- The notification feed lists what podio's notify framework emitted, shown by tests. — evidence: test:crates/podio-cli/tests/serve.rs, test:crates/podio-cli/tests/notify.rs

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P2, target 2027-02-19, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
> | 2026-12-16 | Built now rather than later, per urzuahq decision 4246: the tab title and badge use the inbox count header's number, the kit's command palette (Ctrl/⌘ + K) filters by state, agent, machine and PR, and a read-only feed lists the notifications the store records for podio's notify framework. | **substantive** |
> | 2026-12-16 | Done, per urzuahq decision 4246 ("ship MILE-9 now on ui-kit v1.11.0, then MILE-10 to MILE-15 today, in order, each merged as it's ready"), with #202. Evidence: `the_page_title_and_badge_use_the_count_headers_number`, `the_title_and_badge_carry_the_count`, `the_page_carries_the_palette_and_the_feed` and `a_palette_item_carries_what_the_kit_filters_on` (`web/attention.rs`); `the_notification_feed_lists_the_emitted_events_newest_first_with_times` (`tests/serve.rs`) and `a_pull_records_exactly_the_entries_it_printed` (`tests/notify.rs`). | **substantive** |
