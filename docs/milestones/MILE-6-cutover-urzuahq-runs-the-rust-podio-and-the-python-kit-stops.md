---
Stable-Id: 01M9DJX4QZXG9SY0YKPBDT59PM
Status: InProgress
Phase: 7
Track: rust-port
Depends-on: MILE-3, MILE-4
Target: 2026-12-26
Priority: P0
---
# 6 — Cutover: urzuahq runs the Rust podio and the Python kit stops

## What

One coordinated change moves a scope onto the Rust engine. urzuahq is the first scope; the steps are the same for any scope. Before it: a release binary (shared release code, tagged by the user) and a shadow week in which every read command's output is diffed against the running engine. On the day: the binary is installed on every machine, hooks point at it, the old command stops, and every repo moves its repo config from the old path to `.podio/config.yml`, with its risk-class protected list and code owners updated. Ruleset and check-name changes are the user's.

## Why

The point of the port (ADR-1, ADR-2): one engine, one binary, one name.

## Done means

- Every thread in the scope runs the Rust `podio` for a week with no fallback, and every repo keeps its config only at `.podio/config.yml`.
- Rollback is written down and tested in the shadow week: the store is unchanged, so restoring the old command and config path undoes the cutover. — evidence: test:scripts/cutover_rollback_test.sh

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Target moved by RFC-5. | **editorial** |
> | 2026-12-10 | Target moved to 2026-12-17: the port finishes today and shadow running starts tonight. | **editorial** |
> | 2026-12-10 | Cutover prepared: shadow mode, nightly write replay and a rollback rehearsal in a temp HOME (#59, `scripts/cutover_rollback_test.sh`), relay and hook rollbacks tried on devbox and devbox2 on 2026-12-10 (#60, `docs/cutover.md` sections 3 and 4). No bullet is fully met: the shadow week has not run, no thread has run a week without fallback, and this repo's config is still at `.orch/config.yml`. | **editorial** |
> | 2026-12-15 | Priority P0 and Target 2026-12-26, from the roadmap review the maintainer approved (urzuahq decision 3885, 2026-12-15). | **substantive** |
> | 2026-12-16 | Evidence. `PODIO_FALLBACK` is removed from the installed wrappers on both machines (urzuahq decision 4073, the user's call to stop waiting out the week), with no hand-off to the old engine since #179. `scripts/cutover_rollback_test.sh --pinned <the pre-removal wrapper> --candidate <podio a05c5e9>` passed on 2026-12-16: the wrapper restored byte for byte, the old config path back, the store unchanged by rollback, and the old engine reading and writing after it. This repo's config is only at `.podio/config.yml` from this change. Open: the other repos in the scope still to move their config. | **evidence** |
> | 2026-12-16 | MILE-5 leaves Depends-on: urzuahq decision 4246 made it WontDo, and its live `podio install` ran on both machines the same day as a plain task. | **substantive** |
