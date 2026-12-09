---
Stable-Id: 01M9DFBXRGS0SQV7QPTYPJEZ3N
Status: Accepted
Date: 2026-12-09
Accepted: 2026-12-09
Author: beauwilliams
Deciders: beauwilliams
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

podio's engine is Rust, chosen by the user on 2026-12-07. It is ported in layers, and podio's `examples/` is the conformance suite every layer passes: 1, the contracts crate (merged); 2, `podio prove` and `podio verify`; 3, the state store and record CLI; 4, settle, audit and gates; 5, the status page; then the thread runtime (prompts, launch, hooks). The Rust engine reads and writes the same state store as the running Python engine, with its schema written down as a spec, so every layer is checked against the live record before anything switches. When all layers match, a scope cuts over in one coordinated change (MILE-6), and the Python engine stops.

## Consequences

- Each layer lands as its own PR with tests against `examples/`, and the Rust and Python results must agree.
- The Rust `podio` binary isn't put on anyone's PATH until the cutover, so the two never collide; until then it runs beside the Python engine in shadow, against copies of the store or read-only against the live one.
- The cutover keeps the store unchanged, so restoring the Python command undoes it.
- Where Rust is stricter than Python on malformed input, the spec is tightened rather than loosened.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
