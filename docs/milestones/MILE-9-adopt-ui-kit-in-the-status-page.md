---
Stable-Id: 01M9ZS4JBX44MXP5H8R8FWX4HF
Status: InProgress
Phase: 10
Track: page
Depends-on: MILE-4
Blocked-on:
Target: 2027-01-08
Priority: P1
---
# 9 — Adopt ui-kit in the status page

## What

The status page pins urzuahq/ui-kit at tag v1.4.0 and takes its tokens (dark and light, the state table, type, motion) in place of the page's own ad-hoc styles, with the kit's StatusGlyph, StateLabel, Kbd, Toast and SegmentedControl in use. The page's content does not change; the restyle is the change.

## Why

One design system across the page and the kit's other surfaces, instead of styles kept by hand in podio. The kit lives in its own repo, so podio only pins a tag; a gap in the kit is fixed there, not patched here.

## Done means

- The page pins one ui-kit tag in one place, and a build reports which tag it serves.
- The page's colours, type, spacing and motion come from the kit's tokens, in dark and light, and the page's own stylesheet keeps no values the kit defines.
- Every status on the page shows a text label as well as its colour.
- The page parity tests in `crates/podio-cli/tests/serve.rs` pass unchanged in content.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record, P1, target 2027-01-08, started at once against ui-kit v1.4.0, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
