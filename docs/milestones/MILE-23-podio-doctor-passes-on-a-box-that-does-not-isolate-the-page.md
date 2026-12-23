---
Stable-Id: 01MAFADJKQTZZ2QTNYZN8ZRZGX
Status: Done
Phase: 17
Track: page
Priority: P2
---
# 23 — podio doctor passes on a box that does not isolate the page

## What

On a box nobody sealed, `podio doctor` prints one note that says what isn't isolated, in place of failing the four isolated-page checks. A sealed box that lost its record, or whose record can't be read, still runs all four and fails the three that need the record.

## Why

Isolating the page is optional, and the maintainer chose not to use it (urzuahq decision 4376). Doctor then failed on every such box, which hid real failures. Shipped in podio#233.

## Done means

- Doctor notes an unsealed box and fails no check for it. — evidence: test:crates/podio-cli/tests/machine.rs
- A folder without its record is not taken for an unsealed box. — evidence: test:crates/podio-cli/src/machine/seal.rs
- The maintainer has said it is done.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-22 | Initial record, written as Done after podio#233 merged without one. | **structural** |
> | 2026-12-22 | Back to InProgress: the work is merged and installed, but Done is the maintainer's to set. | **substantive** |
> | 2026-12-22 | Done, on the maintainer's merge of the pull request that sets it. | **substantive** |
