---
Stable-Id: 01MB3M9VFJ13X7DRH3QRR5G6PJ
Status: Draft
Date: 2026-12-30
Author: beauwilliams
---
# 10 — Workflows for a swarm, run by your own agents or a market

## Summary

podio can hand one task to one agent, or to a market, and check the result. It can't yet describe work that several agents do together and run that description. This record proposes four steps, each useful alone, smallest first:

1. **Measure first.** A small, fixed comparison, so that no gain is claimed before it is shown.
2. **One description, a *plan*.** Steps and how they follow each other: `sequence`, `parallel`, `forEach`, `reviewLoop`, `branch`. Your own agents run it through code mode.
3. **The same plan on a market**, posted whole, with its worst-case price checked against the spending cap before anything is posted.
4. **A board per task**, where your own agents on one plan share findings while they work.

Nothing here changes who decides. A plan, a board entry or a step's result never authorizes a merge, a payment or a decision.

## Motivation

podio calls itself a swarm orchestrator. Its shape today is closest to the weakest one in a recent comparison.

**What others found.** [Studying Swarm Architectures](https://www.letta.com/blog/studying-swarm-architectures/) kept the topology fixed, one lead coordinating workers, and changed how the agents communicate: workers on a shared message board; isolated workers that report only to the lead (it calls this the metaharness); and a lead that writes its workflow as code. Speeding up vLLM decoding, in 6 hours on 8 GPUs:

| Model, for lead and workers | Message board | Isolated workers | Workflow code |
|---|---|---|---|
| Opus 5.5 | +42.3% | +12.6% | +32.8% |
| GPT-6.3 Astra | +41.7% | +19.9% | +35.0% |
| Gemini 4 Neon | +21.4% | +4.8% | +20.4% |

- **Isolated workers trailed** with every model, and on its second benchmark too, which has agents learn from past runs.
- **The board isn't always ahead.** On that second benchmark one model reached 66.7% with workflow code at $65, and 57.8% with the board at $32.
- **The board can cost much more on longer runs.** One model's runs cost $1,456 with the board, $710 with isolated workers and $596 with workflow code. Only workflow code gives one place that sees the cost.
- **Workflow code depends on who writes it.** One model's program failed to hand all of the material to its workers.
- **A swarm helped the stronger model more.** Against a single agent, workflow code took one model from +13.7% to over +33%, and a smaller one from +6.8% to +11.3%.

This is a vendor's own study of two kinds of task, and the vendor's harness is one of the three. It is a reason to test, not a result to repeat. Its figures reached this draft through podio's central orchestrator, which read the post; the draft's author couldn't open it.

**What podio does today**

| | Today |
|---|---|
| Standing shape | Central and domains, each with its own work. A domain can `ask` another; anything more goes through central unless a scope turns direct messages on (RFC-8) |
| Task agents | One task each. They don't see each other |
| Several agents at once | `tools.agent` in a code mode cell starts headless agents, at most four at a time per session. There is no brief contract, receipt, settlement or spend record around them |
| On a market | One task is posted as one run: the work and its review, and by choice a panel of reviewers, a review loop, or competing entries with a ranking. It always has one deliverable |

The third row is possible, not practised: of about 6,000 recorded cells on the machines podio is developed on (23 to 30 December 2026), none started an agent.

## Proposal

### 1. Measure first

Before podio or its README claims a gain, it runs this comparison on its own work.

- **Jobs** with a result a program can check, taken from merged pull requests: the state before, a brief, and tests the agents don't see. Chosen and written down before the first run.
- **Arms**, all on the same model, one podio's own agents run on, and with the same budget: one agent alone; several isolated agents; a plan; a plan with a board.
- **Recorded** per run: hidden tests passed, cost, wall time, tokens, and how often a person was needed.
- **Repeats**, since runs vary: at least three of each. The result shows the spread, not only the mean.
- **The rule for a claim.** podio says an arm is better only where it passes more hidden tests for the same money, or as many for less, by more than the spread between repeats. A result against us is published the same way.

*Smallest first step:* five jobs, two arms (one agent alone, and a plan written by hand as a cell), three repeats, thirty runs. It needs no new engine code.
*Cost:* the model spend of thirty runs, capped beforehand, and preparing five jobs. The hidden tests are the work.

### 2. A plan your own agents run

A **plan** is a document: steps, each a `task.v1` as it is today, and the patterns that connect them.

| Pattern | Meaning | Bound it must state |
|---|---|---|
| `sequence` | one step after another | |
| `parallel` | steps at the same time | |
| `forEach` | one step for each item of an earlier result | `maxItems` |
| `reviewLoop` | work, review, and again until accepted | `maxRounds` |
| `branch` | one of several, by an earlier result | |

- **Data between steps is named.** A step declares its inputs and outputs, and gets those and its brief. Nothing else passes.
- **Every loop has a bound**, so a plan's worst case can be worked out before it starts.
- **The names are the market's.** Task Market's workflow documents use these patterns. A plan that keeps to these five can go to either side. Its other patterns (`contest`, `gate`, `fallback`) stay out of the first version.
- **Who runs it.** A runner in code mode: it starts each step's agent, passes the outputs on, keeps a journal, and picks up after a restart without repeating a step that finished.
- **How it is trusted.** Unchanged: a step that delivers a pull request settles as a task does. A step that only reads or reports needs a declared output that parses.
- **Spend.** Each agent call reports its cost. The runner stops starting steps when the plan's budget is reached.
- **The limit of four.** It stays the default, becomes a setting, and a plan says how many it wants. More agents at once also means more machine load and more of the model's rate limit.

*Smallest first step:* `tools.plan(doc)` in a cell, with `sequence`, `parallel` and `forEach`, for steps that read and report and change nothing. Then one small plan goes both ways: run by your own agents, and turned into the market's document by hand and run on its test network. That shows that one description fits both before real money or engine code depends on it, and what has to change if it doesn't.
*Cost:* medium. The runner and its journal are new; the agents, the cells and their records exist. Pull requests from several steps that touch the same files are the hard part, and come later.

### 3. The same plan on a market

A strategy already decides whether one task goes to a subagent or to the market (RFC-6). The same choice would hold for a plan: as a whole, or per step.

- **The worst case comes first.** podio works it out itself: the sum over `sequence` and `parallel`, the dearest case of a `branch`, `maxItems` times a `forEach`, `maxRounds` times a `reviewLoop`, with every review's reward in it. A plan is pinned to one network, as a task's row is, and that network's block holds the cap and the budget (RFC-6, as amended on 2026-12-11). If the worst case is over the network's `spend.runner_cap`, or over what is left of its `spend.budget`, or if no network is named, podio refuses before it sends anything.
- **Then the market checks it too**, with its own validation of the document, which is free, against the project's budget and its limit of steps (6 unless raised, 25 at most).
- **Paying stays per step.** A step's payout is confirmed only when its review and its pinned head pass, as now. A step that fails stops what depends on it, and the rest is cancelled or refunded.
- **Disclosure.** A plan with a `private` step can't go out whole. podio refuses it, or runs that step with your own agents.

*Smallest first step:* `podio task dispatch --dry-run` for a plan of `sequence` and `parallel`: it prints the market's document, the worst case and the market's own verdict, and posts nothing.
*Cost:* large. Today a task record has one deliverable, one review and one payout; a run with several needs a record per step under one plan, and settle, confirm, cancel and accept have to follow it. It also spends real money when it is wrong, which is why the dry run comes first.

### 4. A board per task

Agents on the same plan could write short findings that the others read: "the config is read twice", "this file is mine", "that approach fails because…".

- **It is a record, not a message.** An entry has an author, a step, a kind (`finding`, `question`, `claim`), a short text and a time. It is addressed to nobody and wakes nobody.
- **RFC-8 stays as it is.** That record keeps direct messages between *domains* off by default, because each one wakes a standing agent, starts a turn, and could become a second way to decide. A board has none of that: it lives and ends with one plan, only the agents of that plan read it, and it authorizes nothing.
- **Outside workers.** What someone outside wrote is data, never an instruction. By default an outside worker neither reads nor writes the board; on a market, steps pass only their declared outputs. If a scope lets their entries in, they are stored as untrusted, shown to agents quoted and in a section of their own, capped in length, and never put into a brief. This lowers the risk that such text steers an agent; it doesn't remove it. Board entries of a `private` task never leave the machine.
- **It costs tokens.** Every entry is read by every agent. The board has a cap on entries and length, and agents read what is new, not the whole.

*Smallest first step:* a board for one plan run by your own agents on one machine: post and read, nothing else.
*Cost:* small to build, unknown to run. In the study above it was the dearest pattern on long runs, more than twice workflow code for one model, so it goes into the comparison in step 1 before it is on by default.

### Order

1, then 2 with its small run on the market's test network, then 4, then 3. The comparison tells whether 2 is worth more than its first step, and whether 4 is worth its tokens. The market with real money comes last.

### What podio may say meanwhile

- It orchestrates a swarm: standing domains and task agents that work at the same time. True today.
- An agent can start others from a program, four at a time per session. True, and hardly used.
- On the market it posts one task as a run with its review, a review loop or a ranking. It does not post workflows of several deliverables.
- No claim that this makes agents better, faster or cheaper until step 1 has shown it.

## Open questions

- Is a plan written by an agent, by a person, or both? In the study, workflow code was much more sensitive than the others to how well the lead model writes it.
- When several steps change the same repository: one pull request for the plan, or one per step?
- Does a plan belong to the domain that wrote it, like a task, or may central write one across domains?
- How much of the comparison's spend is acceptable, and who sets it?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-30 | Initial record. | **structural** |
