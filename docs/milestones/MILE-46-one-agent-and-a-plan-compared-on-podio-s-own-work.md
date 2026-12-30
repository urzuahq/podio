---
Stable-Id: 01MB43KFMSFF4A6QS8Z27JQS0P
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 46 — One agent and a plan, compared on podio's own work

## What

The first step of [RFC-10](../rfc/RFC-10-workflows-for-a-swarm-run-by-your-own-agents-or-a-market.md): one agent alone against one plan written by hand, on five of podio's own finished jobs, three runs of each. The jobs, the rules and the reasons for them are in [the comparison's plan](../research/swarm-comparison.md), written before the first run. No run starts before the maintainer has set the spending cap.

## Why

RFC-10 lets podio claim that a plan is better than one agent only when its own measurement shows it.

## Done means

- The briefs and hidden tests of all five jobs, the one plan, the runner and the order of the runs are committed before the first run, and each job's tests fail on its starting commit and pass on the merged one.
- Thirty runs are recorded, failed and stopped ones too, each with hidden tests passed, cost, wall time, tokens and how often a person was needed.
- The result is published in the comparison's plan with the spread between repeats, whichever way it goes, and says for each job what the rule set beforehand says.
- The spend stayed under the cap.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-30 | Initial record. | **structural** |
