---
Stable-Id: 01M9DFDP1YQ687DAZ71MQ1HPW1
Status: WontDo
Phase: 6
Track: rust-port
Depends-on: MILE-2
Target: 2026-12-23
Priority: P1
---
# 5 — Thread runtime

## What

The parts that run the threads themselves: prompts and their placeholders (tier templates are data each scope configures), `launch`, the session-start prompt hook, the tool guard hook and its profiles, the code-mode cell, host health, `doctor`, security settings, and installing the binary on each machine.

## Why

Threads are launched and held to their profile by these; without them the cutover would leave threads on the old hooks.

## Done means

- A thread launched by the Rust `podio launch` gets its filled prompt back after compaction, and its guard refuses what its profile refuses. — evidence: test:crates/podio-cli/tests/prompt.rs, test:crates/podio-cli/tests/machine.rs, test:crates/podio-cli/tests/guard.rs
- The installer puts one release binary on every machine a scope lists.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
> | 2026-12-10 | Target moved by RFC-5. | **editorial** |
> | 2026-12-10 | Target moved to 2026-12-10: the port finishes today and shadow running starts tonight. | **editorial** |
> | 2026-12-10 | First bullet met: `the_hook_reloads_the_launch_prompt_after_compaction` (`tests/prompt.rs`), `launch_starts_a_thread_with_the_filled_prompt_and_marks_it` (`tests/machine.rs`) and `an_enforced_rule_refuses_and_logs_once_per_window` (`tests/guard.rs`), from #53, #55, #56. Second bullet not met: no command installs the release binary on every machine a scope lists; `docs/cutover.md` does it by hand per machine. | **editorial** |
> | 2026-12-15 | Priority P1 and Target 2026-12-23, from the roadmap review the maintainer approved (urzuahq decision 3885, 2026-12-15). | **substantive** |
> | 2026-12-16 | Audit: second bullet met in tests (`podio install`, `crates/podio-cli/tests/install.rs`: fresh machine, upgrade with rollback, checksum mismatch, dry run, host selection), not yet live: the installer has never been run against the machines the urzuahq scope lists. A dry run, then a live run on both machines, closes it. | **evidence** |
> | 2026-12-16 | WontDo as a milestone, per urzuahq decision 4246 (the user, 2026-12-16). The live run went ahead as a plain task the same day: `podio install` (dry run, then live) put c22faa0 on both machines the urzuahq scope lists, each wrapper's exports kept and `podio --version` answering c22faa0. | **substantive** |
