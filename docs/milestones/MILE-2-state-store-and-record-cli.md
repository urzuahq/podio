---
Stable-Id: 01M9DFDDZF2WWDZN2TD35EFSTM
Status: Done
Phase: 3
Track: rust-port
Depends-on: MILE-1
Target: 2026-12-19
Priority: P0
---
# 2 — State store and record CLI

## What

Layer 3 (ADR-2): the state store and the record commands in Rust: threads, PRs and their class, decisions, todos, risks, the deploy queue, spend, messages (send, inbox, owed, replied, resend, undelivered, delivered), the log, lessons, notes and headline, config and policy, digest, `ready`, and the relay that lets another machine's threads use the store. The store's schema is written down as a spec (state v1) and is the one the running engine uses, so both engines read and write the same store.

## Why

Every thread calls these commands all day; the status page, settle and the cutover depend on them.

## Done means

- A conformance run drives the same command sequence through the Rust and the running engine, each against a copy of a real store, and their outputs and resulting stores match. — waived: scope-changed-by-decision -- per urzuahq decision 4246, the user closed MILE-2 without the re-run on 2026-12-16
- A thread on a second machine runs the record commands through the Rust relay. — evidence: test:crates/podio-cli/tests/relay.rs

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Second bullet met: a thread on devbox2 ran the record commands through the Rust relay on 2026-12-10 (`docs/cutover.md` section 4; relay #30, `crates/podio-cli/tests/relay.rs`, per-scope units #60). First bullet not yet: the harness is merged (`scripts/conformance.py` #23, `scripts/replay.py` #38, shadow mode and nightly replay #59, gates fixture #51) but the preview on a copy of the real store still shows `owed` and `digest` differing. | **editorial** |
> | 2026-12-15 | Priority P0 and Target 2026-12-19, from the roadmap review the maintainer approved (urzuahq decision 3885, 2026-12-15). | **substantive** |
> | 2026-12-16 | Audit: second bullet still met. First bullet not yet: a re-run on fresh copies of both live stores (2026-12-16) found no store differences, but six output differences on taskmarket from two changes this engine made on purpose and the conformance script does not yet declare: the waiting headline's wording (#83) and the `from` and `owed_by` keys on message rows (#119). The urzuahq half produced no output and is being re-run. | **evidence** |
> | 2026-12-16 | Done, per urzuahq decision 4246 (the user, 2026-12-16): the first bullet's conformance re-run is dropped. The second bullet stays met on `tests/relay.rs`, and the 2026-12-10 entry still points to `docs/cutover.md` section 4 for the live run. Its `record:` locator is dropped because `docs/cutover.md` isn't a record of any declared type. The six taskmarket output differences in the audit entry are deliberate changes (#83, #119) left undeclared in the conformance script. MILE-7's third bullet, deferred here, has no conformance run to cite. | **substantive** |
