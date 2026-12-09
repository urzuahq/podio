---
Stable-Id: 01M9DFBX79DBWWP50D1ZFFPCMP
Status: Accepted
Date: 2026-12-09
Accepted: 2026-12-09
Author: beauwilliams
Deciders: beauwilliams
---
# 1 — podio is the urzuahq orchestrator, MIT licensed and public from its first commit

## Context

The orchestration engine (the record, the CLI, the status page, the relay, prove and audit) started in a private dotfiles repo, while already leaning on the urzuahq ecosystem: garita for risk classes and urzua's records behind the Accept button. Outsourcing work to outside agents only works if third parties can implement the settlement and receipt contracts without that private kit.

## Options considered

| Option | Pros | Cons |
|---|---|---|
| Move the whole kit into a new package now | one home | freezes a fast-moving engine; drags personal config along |
| Layered: contracts first, then the engine; personal config stays private | outsiders get stable contracts early; the engine moves once settled | two steps; contracts need versioning from the start |
| Stay private | no work | blocks outsourcing; the ecosystem depends on a private kit |

## Decision

The engine moves into the urzuahq ecosystem as **podio** (the conductor's podium, with the whole orchestra in view), layered: the contracts first, then the engine. Launch files, hosts and personal working rules stay in the user's dotfiles. podio is MIT licensed, like the rest of the ecosystem, and public from its first commit. The settlement, receipt and repo-config contracts live in podio itself; urzua keeps the authority rules the Accept button uses, and receipts stay outside records, cited by locator.

## Consequences

- Contracts are versioned from the start (settlement v1, receipt v1, repo-config v1), each with a JSON Schema and conformance examples.
- The Python engine keeps running from the dotfiles until the Rust port reaches parity; its command is already named `podio`.
- Fixed rules (Accept and Apply refusing the default branch, thresholds, models per role) become configuration as they move.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
