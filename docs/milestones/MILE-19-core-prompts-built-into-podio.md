---
Stable-Id: 01MAEZ9XBRSX4FHRKX29KCPS81
Status: Done
Phase: 17
Track: rust-port
Implements: RFC-9
Priority: P0
---
# 19 — Core prompts built into podio

## What

The core prompts (the central, domain, deploy and host tiers, the handoff message, the common rules and the `code` profile) ship in podio as generic defaults. An operator's kit still replaces any of them, or adds to one with a `.local.md` file, and a scope's own files work as before. RFC-9 section 1 says how they resolve.

## Why

podio is for anyone, and an install without its first operator's private kit got no core prompts. The maintainer asked for the move ahead of other new work (urzuahq decision 4503, 2026-12-22).

## Done means

- With no kit, every tier renders from the built-in text; a kit file replaces it, a `.local.md` file adds to it, and a kit file that can't be read is an error. — evidence: test:crates/podio-cli/tests/prompt.rs
- The built-in text names no operator's own paths, hosts or helpers. — evidence: test:crates/podio-cli/tests/prompt.rs
- The operator's copies are gone from the kit on every machine, and each running thread's prompt differs from before only as listed. — waived: process-outcome -- compared on 2026-12-22 after the operator's copies were deleted: all 23 launch files on one machine and both on the second render with nothing unfilled, and the deploy thread's on the third; the one change is the dropped sentence about the old engine's alias
- The guard's default profiles and the exec tool are built in, and podio registers the tool. — evidence: test:crates/podio-cli/tests/machine.rs
- The status page links no template from the kit, and the old one is deleted. — waived: process-outcome -- podio#229 dropped the link; the template was deleted from the operator's kit
- A scope whose repos don't run garita gets prompts that don't assume it. — evidence: test:crates/podio-cli/tests/prompt.rs
- The old Python engine, its aliases and its docs are deleted, once nothing on any machine uses them. — waived: process-outcome -- deleted from the operator's kit on all three machines on 2026-12-22, after a check on each

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-22 | Initial record, per urzuahq decision 4503. | **structural** |
> | 2026-12-22 | Widened by urzuahq decision 4529: the guard defaults and the exec tool move in, garita becomes an optional profile, and the old template and the Python engine go. | **structural** |
> | 2026-12-22 | Every item is met; Done waits on the maintainer. The old engine, its alias and its docs are gone from all three machines; the tool and hooks run from podio on each, and the deploy thread's prompt rendered on the Mac matches the one rendered before the move. Registering the tool there showed that rewriting a settings file could change a long number's last digit; podio#234 keeps them exact. — evidence: test:crates/podio-cli/tests/machine.rs | **substantive** |
> | 2026-12-22 | Done, on the maintainer's merge of the pull request that sets it. Items 3, 5 and 7 are waived as process outcomes: they happened on the machines and in the operator's kit, so no test here can show them, and each says what was done. | **substantive** |
