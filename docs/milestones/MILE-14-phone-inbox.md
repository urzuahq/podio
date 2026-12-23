---
Stable-Id: 01M9ZS6JKGD2JV2SW4EYG5APAG
Status: Done
Phase: 15
Track: page
Depends-on: MILE-10, MILE-13
Blocked-on:
Target: 2027-03-05
Priority: P3
---
# 14 — Phone inbox

## What

The same question and approval cards laid out for a phone: larger type and touch targets, and hold-to-send for risky answers.

## Why

Most waiting items are short answers the person can give from a phone.

## Done means

- The inbox's cards render at phone width with 44pt touch targets, shown by tests. — evidence: test:crates/podio-cli/src/web/inbox.rs
- A risky answer on a phone needs a hold to send, shown by tests. — evidence: test:crates/podio-cli/src/web/inbox.rs, test:crates/podio-cli/src/web/merge_html.rs

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P3, target 2027-03-05, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
> | 2026-12-16 | Building now, per urzuahq decision 4246; Status unchanged. | **editorial** |
> | 2026-12-16 | Done, per urzuahq decision 4246 ("ship MILE-9 now on ui-kit v1.11.0, then MILE-10 to MILE-15 today, in order, each merged as it's ready"), with #203. Evidence: `the_phone_rules_give_every_interactive_inbox_element_the_touch_size`, `risky_buttons_are_marked_and_plain_ones_are_not` and `a_phone_holds_a_risky_button_after_its_two_taps_and_never_instead_of_them` (`web/inbox.rs`), and `merge_buttons_are_risky_and_gate_buttons_are_not` (`web/merge_html.rs`). CI has no browser, so the hold is checked as page text. | **substantive** |
