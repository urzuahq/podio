---
Stable-Id: 01M9DFBXRGS0SQV7QPTYPJEZ3N
Status: Proposed
Date: 2026-12-09
Author: beauwilliams
Deciders:
---
# 2 — The engine is written in Rust and ported in layers against the conformance examples

## Context

podio needs one engine that ships easily to other people's machines and that agents call constantly; its core job is verifying proofs (canonical JSON, Ed25519, settlement validation). The working engine today is about 5,000 lines of Python in the user's dotfiles, still changing weekly.

## Options considered

| Option | Pros | Cons |
|---|---|---|
| Rust | one static binary, instant start; strong types for a verifier; matches urzua's Rust core | slower to change while the engine still moves |
| TypeScript | easy contributions; one language with the status page | needs a runtime; weaker for a verifier |
| Python | it already exists | needs a runtime; hard to ship as one binary |

## Decision

podio's engine is Rust, chosen by the user on 2026-12-07. It is ported in layers, and podio's `examples/` is the conformance suite every layer passes: 1, the contracts crate (merged); 2, `podio prove` and `podio verify`; 3, the record and CLI; 4, audit and settle; 5, the status page. The Python engine stays the working reference until the Rust engine matches it, then the domains switch over.

## Consequences

- Each layer lands as its own PR with tests against `examples/`, and the Rust and Python results must agree.
- The Rust `podio` binary isn't put on anyone's PATH until it can replace the Python one, so the two never collide.
- Where Rust is stricter than Python on malformed input, the spec is tightened rather than loosened.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
