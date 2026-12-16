---
Stable-Id: 01M9DJX4QZXG9SY0YKPBDT59PM
Status: Done
Phase: 7
Track: rust-port
Depends-on: MILE-3, MILE-4, MILE-5
Target: 2026-12-26
Priority: P0
---
# 6 — Cutover: urzuahq runs the Rust podio and the Python kit stops

## What

One coordinated change moves a scope onto the Rust engine. urzuahq is the first scope; the steps are the same for any scope. Before it: a release binary (shared release code, tagged by the user) and a shadow week in which every read command's output is diffed against the running engine. On the day: the binary is installed on every machine, hooks point at it, the old command stops, and every repo moves its repo config from the old path to `.podio/config.yml`, with its risk-class protected list and code owners updated. Ruleset and check-name changes are the user's.

## Why

The point of the port (ADR-1, ADR-2): one engine, one binary, one name.

## Done means

- Every thread in the scope runs the Rust `podio` for a week with no fallback, and every repo keeps its config only at `.podio/config.yml`. — waived: scope-changed-by-decision -- urzuahq decision 4073: the fallback was removed on 2026-12-16 with no hand-off since #179, short of a full week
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
> | 2026-12-16 | Done, per urzuahq decision 4073: `PODIO_FALLBACK` is removed from the installed wrappers on both machines, with no hand-off to the old engine since #179 was installed. The decision waives the full week without fallback and the further rollback drill; rollback stays a one-line restore of the wrapper. | **substantive** |
