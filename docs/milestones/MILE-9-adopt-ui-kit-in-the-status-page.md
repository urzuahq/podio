---
Stable-Id: 01M9ZS4JBX44MXP5H8R8FWX4HF
Status: Done
Phase: 10
Track: page
Depends-on: MILE-4
Blocked-on:
Target: 2027-01-08
Priority: P1
---
# 9 — Adopt ui-kit in the status page

## What

The status page pins urzuahq/ui-kit at tag v1.11.0 and takes its tokens (dark and light, the state table, type, motion) in place of the page's own ad-hoc styles, with the kit's StatusGlyph, StateLabel, Kbd, Toast and SegmentedControl in use. The page's content does not change; the restyle is the change.

## Why

One design system across the page and the kit's other surfaces, instead of styles kept by hand in podio. The kit lives in its own repo, so podio only pins a tag; a gap in the kit is fixed there, not patched here.

## Done means

- The kit is vendored at one pinned tag with a manifest of each file's sha256, and a test checks the vendored files against the manifest; a test in `crates/podio-cli/tests/serve.rs` asserts the served page names that tag. — evidence: test:crates/podio-cli/src/web/kit.rs, test:crates/podio-cli/tests/serve.rs
- A test scans `crates/podio-cli/src/web/page.css` and finds no colour, size, radius or duration literal that the kit's tokens define, in dark and light. — evidence: test:crates/podio-cli/tests/serve.rs
- A test in `crates/podio-cli/tests/serve.rs` asserts that every status the page renders carries a text label as well as its colour. — evidence: test:crates/podio-cli/tests/serve.rs
- The page parity tests in `crates/podio-cli/tests/serve.rs` pass unchanged in content. — evidence: test:crates/podio-cli/tests/serve.rs

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P1, target 2027-01-08, against ui-kit v1.4.0, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
> | 2026-12-16 | Started, per urzuahq decision 4105, whose recorded answer is "create as planned; start MILE-9 now against ui-kit v1.4.0". MILE-9 keeps `Depends-on: MILE-4`; the decision overrides waiting for MILE-4 to close. The baseline is the page tests on main, including #180's (merged as dcc821d). | **substantive** |
> | 2026-12-16 | Re-pinned to ui-kit v1.10.0, at central's request in reply to message 4174: v1.10.0 closes the kit gaps the page had worked around (tag state, Toast link and onDismiss, form controls, disclosure). | **substantive** |
> | 2026-12-16 | Re-pinned to ui-kit v1.11.0 at central's request (fyi on message 4192): it closes the remaining kit gaps (toast position, code and prose, button states, risk labels, source map). | **substantive** |
> | 2026-12-16 | Done, per urzuahq decision 4246 ("ship MILE-9 now on ui-kit v1.11.0"), with v1.11.0 merged in #193. Evidence: `manifest_hashes_match_the_vendored_files` (`web/kit.rs`), `the_page_names_the_ui_kit_tag_it_serves`, `the_page_stylesheet_hard_codes_nothing_the_kit_tokens_define` and `every_status_the_page_renders_carries_a_text_label` (`tests/serve.rs`). The page tests in `tests/serve.rs` pass on main with their content unchanged; only the kit's class names moved. | **substantive** |
