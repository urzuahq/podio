# One agent against a plan: what we will run, and why these jobs

Written on 2026-12-30, before any run. This is step 1 of [RFC-10](../rfc/RFC-10-workflows-for-a-swarm-run-by-your-own-agents-or-a-market.md), tracked in [MILE-46](../milestones/MILE-46-one-agent-and-a-plan-compared-on-podio-s-own-work.md). A change to the jobs or the rules after the first run is listed at the end with its reason, and runs from before it don't count together with later ones.

## The question

On podio's own work, does a plan of several agents pass more hidden tests than one agent for the same money, or as many for less?

## The five jobs

| Job | Starts from | One agent, when it was built | Rust and test lines added |
|---|---|---|---|
| #268 Text from outside is quoted in podio's messages | `da1515c` | did well: first review clean | 277 + 221 |
| #269 One-line summaries say whose words they show | `4c740c9` | did well: first review clean | 300 + 96 |
| #266 A tap that fails later tells its owner and central | `b7c7a65` | first review found faults | 1,106 + 157 |
| #271 Only time without an answer ends an approval | `4d04783` | first review found faults | 664 + 530 |
| #290 A dispatch reserves its price against the budget | `db2b674` | first two reviews found faults | 801 + 603 |

## How they were chosen

By rule:

1. Pull requests merged from 23 December 2026 until 18:33 UTC on 30 December, when this rule was written, that have an independent review in podio's log. One agent wrote each, so the first review says how one agent did.
2. Of those, the ones that add at least 50 lines of Rust and change the Rust integration tests, with at most 1,500 lines of both together, and that can be tested without a browser.
3. All whose first review found faults. There are three.
4. Two of the eight whose first review was clean: those with the lowest SHA-256 of `<commit that accepted RFC-10>:<pull request number>`, with `d035cdc3ef977078d57eb3fe09467ea81ae552e6`.

Every candidate that fits points 1 and 2:

| Pull request | Rust + tests | First review | Hash |
|---|---|---|---|
| #266 | 1,106 + 157 | faults | taken |
| #271 | 664 + 530 | faults | taken |
| #290 | 801 + 603 | faults | taken |
| #269 | 300 + 96 | clean | `30d1a6af`, taken |
| #268 | 277 + 221 | clean | `606c8cad`, taken |
| #283 | 120 + 62 | clean | `7e3ffc8f` |
| #285 | 155 + 324 | clean | `83c0aa06` |
| #284 | 161 + 48 | clean | `8da95acb` |
| #276 | 86 + 91 | clean | `bfd43ba7` |
| #274 | 365 + 150 | clean | `de6455b6` |
| #282 | 98 + 85 | clean | `e2393682` |

Left out by point 2: #261 (208 + 77, faults), which needs a browser, and #262 (2,046 + 1,745, faults), which is too large to repeat. #292 and #293 would fit, both with faults, but were merged after the rule was written.

The rule was written with the list of pull requests and the hash in view, so its limits are a judgement. No result was in view, for either arm.

**What this choice favours.** Three jobs of five are ones where one agent fell short; among the candidates it is three of eleven. That leaves a plan more room to gain than an ordinary week would. So the result is given per job, and the two kinds are never averaged into one number.

## What both arms share

- **The model:** Claude Opus 5.6, the one podio's own agents run on now, at effort *high*, in one version of Claude Code that is noted before the first run and kept.
- **The tools:** reading and editing files, and a shell. No agent in either arm can start another by itself.
- **The brief,** the starting commit, the machine and the limits below.
- **Nothing to look up.** The agent gets the files at the starting commit with no later history, no memory of earlier work, no access to podio's records and no network but the model. The model could still know a public repository from its training; these changes are days old, so that is unlikely.
- **Nobody answers.** An agent that asks a question gets no reply and goes on or stops. It is recorded.

**The brief** says what must be true afterwards, taken from the request that started the work. Where the record came with the pull request itself, as for #290, it isn't used, since it may describe the solution. The brief doesn't mention the hidden tests, the faults the reviews found or how it was solved. Someone who didn't write it checks that.

## The two arms

- **Arm A, one agent alone.** It gets the brief and works until it says it is done.
- **Arm B, one plan for all five jobs.** Its shape and its words are the same for every job; only the brief differs, so it can't carry a hint about the solution:
  1. Two agents at the same time read and report: one, where the change belongs and what is there already; the other, what the brief asks for, case by case, and how each can go wrong.
  2. One agent gets the brief and both reports, and builds.
  3. A fresh agent gets the brief and the change, and lists faults.
  4. The builder fixes them. Steps 3 and 4 run at most twice.

The plan may be tried out and changed on other jobs, never on these five. It is committed before the first run.

## Limits and how they are held

- **$10 for each run,** at list prices, for all its agents together. `tools.agent` can't hold that: it learns an agent's cost only when the agent ends. So a small runner, written for this and used by both arms, starts the agents, reads the tokens of every answer as it comes, adds them up over the run, and stops all of the run's agents when the sum reaches $10. What a stopped agent used counts, up to its last complete answer. The answers in progress at that moment can go past the limit by a little: the real sum is published, and the rule below takes it as $10.
- **Two hours for each run.** A run that reaches either limit is stopped and graded as it stands.
- **At most two runs at a time,** so that they don't stop other work.
- **The runner is tried out** on another job first, and has to show there that it stops several agents at a limit.

## How a run is graded

- **Hidden tests** check behaviour through the command or the page's API. The merged tests are the source; those that only check wording the brief doesn't give are left out or loosened. For the three jobs with faults, each fault a review found and a program can check becomes a test. They must fail on the starting commit and pass on the merged one.
- **Existing tests count too.** Each existing test that passes on both the starting and the merged commit, and fails after the run, takes one off the run's number of hidden tests passed, down to zero.
- **A result that doesn't compile** has passed no test.
- **Recorded:** tests passed and broken, cost, wall time, tokens, how it ended, and any question asked.

**A run that ends otherwise.** A run is started again, from the beginning, only when the model's service, the account's own limit or the machine stopped it, as shown by the error itself. The partial run is published with that error. Everything else counts as the run's result, an agent that gives up or crashes by its own doing included. Nobody restarts a run because of how it was going.

**Order:** the thirty runs are shuffled with a seed that is committed before the first run.

## The rule for the result

For each job, with three runs in each arm:

- **The plan is better** if every plan run passes more tests than every single-agent run, and the dearest plan run costs no more than the cheapest single-agent run. Or if all six pass the same number, at least one, and every plan run costs less than every single-agent run.
- **One agent is better:** the same with the arms exchanged.
- **More for more money** if every run of one arm passes more tests than every run of the other, and costs aren't as above. It is reported as that, and not as better.
- **No difference shown** in every other case.

**What podio may say.** Only "better on N of these five jobs", with all five named and the runs linked. If there were no difference at all, three runs would all beat three others by chance once in twenty for each job, so one job in five says little. Three repeats can show a large difference and not a small one. The result holds for this model and these jobs; another model needs its own runs.

Every run is published, the stopped and failed ones too, and also if one agent wins.

## What it costs

From the tokens of twenty earlier sessions in which one Opus agent worked on one podio branch (nineteen on Opus 5.5, one on 5.6), at Anthropic's list prices, which are the same for both models:

| | One run | Thirty runs |
|---|---|---|
| Middle of the twenty | about $4 | about $130 |
| Dearest quarter, which these jobs are closer to | $6.50 to $12, stopped at $10 | $200 to $300 |
| Most it can be | $10 and the last answers in progress | about $300 |

These are prices per token, used as a common measure. If the runs go through a Claude plan rather than an API key, no such bill comes; they use up the plan's limits instead, which other work shares.

Nothing is known yet about what a plan costs here; the limit for each run holds for it too. Writing the briefs, the tests and the runner, and trying the runner and the plan out, comes on top.

## Before the first run

Committed, in this order: the briefs, the hidden tests with proof that they fail before and pass after, the plan, the runner with its trial, the version of Claude Code, and the seed. And the maintainer has set the spending cap.

## Changes after the first run

None.
