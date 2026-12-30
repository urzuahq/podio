# One agent against a plan: what we will run, and why these jobs

Written on 2026-12-30, before any run. This is step 1 of [RFC-10](../rfc/RFC-10-workflows-for-a-swarm-run-by-your-own-agents-or-a-market.md), tracked in [MILE-46](../milestones/MILE-46-one-agent-and-a-plan-compared-on-podio-s-own-work.md). Changes to the jobs or the rules after the first run are listed at the end, with the reason.

## The question

On podio's own work, does a plan of several agents pass more hidden tests than one agent for the same money, or as many for less?

## The five jobs

| Job | Starts from | One agent, when it was built | Code and tests added |
|---|---|---|---|
| #268 Text from outside is quoted in podio's messages | `da1515c` | did well: first review clean | 277 + 221 lines |
| #269 One-line summaries say whose words they show | `4c740c9` | did well: first review clean | 300 + 96 |
| #266 A tap that fails later tells its owner and central | `b7c7a65` | first review found faults | 1,106 + 157 |
| #271 Only time without an answer ends an approval | `4d04783` | first review found faults | 664 + 530 |
| #290 A dispatch reserves its price against the budget | `db2b674` | first two reviews found faults | 801 + 603 |

## How they were chosen

By rule, not by hand:

1. Pull requests merged between 23 and 30 December 2026 that have an independent review in podio's log. One agent wrote each, so the first review says how one agent did.
2. Of those, the ones that add at least 50 lines of Rust and change the Rust integration tests, with at most 1,500 lines of both together. That leaves out records, changes to the page's script alone, and two that are too large to repeat or need a browser (#261, #262).
3. **All** that had faults in the first review: there are exactly three.
4. **Two** of the eight whose first review was clean, picked by an order nobody could steer: the lowest SHA-256 of `<commit that accepted RFC-10>:<pull request number>`, with `d035cdc3ef977078d57eb3fe09467ea81ae552e6`.

The rule was written after seeing the list of pull requests, so the limits in point 2 are a judgement. They were set before any run, and nothing about how a plan does was known.

**What this choice favours.** Three jobs of five are ones where one agent fell short, more than the share in the list (three of eleven). That leaves a plan more room to gain than it would have on an ordinary week. So the result is given per job, and the two kinds are never averaged into one number.

## How a run works

- **The same for both arms:** the model (Claude Opus 5.6, the one podio's own agents run on now), the brief, the starting commit, the machine, and a budget of $10 at list prices. A run that reaches the budget is stopped and graded as it stands.
- **Arm A, one agent alone.** It gets the brief and works until it says it is done.
- **Arm B, a plan.** A cell written by hand for each job beforehand, at most four agents at a time. The cost of all its agents counts.
- **The brief** says what must be true afterwards, in the words of the record or request that started the work. It doesn't mention the hidden tests, the faults the reviews found or how it was solved.
- **Nothing to look up.** The agent gets the files at the starting commit with no later history, no memory of earlier work, no access to podio's records and no network but the model. The model could still know a public repository from its training; these changes are days old, so that is unlikely.
- **Hidden tests** check behaviour through the command or the page's API. The merged tests are the source; those that only check wording the brief doesn't give are left out or loosened. For the three jobs with faults, each fault a review found and a program can check becomes a test. They must fail on the starting commit and pass on the merged one.
- **Order:** shuffled, so that a busy hour doesn't hit one arm. At most two runs at a time, with a pause as soon as the account reports a limit, so that they don't stop other work; a run cut off by a limit is started again from the beginning, and that is noted.
- **Repeats:** three per job and arm, thirty runs.

## The rule for the result

Per job, a plan is *better* only if its worst run passes more hidden tests than the best run of one agent for no more money, or as many for less money in every run. *Worse* is the same the other way. Everything else is *no difference shown*. Three repeats can show a large difference and not a small one. The result holds for this model and these jobs; another model needs its own runs.

Every run is published, also the stopped and failed ones, and also if one agent wins.

## What it costs

From the tokens of twenty earlier sessions in which one Opus agent worked on one podio branch (nineteen on Opus 5.5, one on 5.6), at Anthropic's list prices, which are the same for both models:

| | One run | Thirty runs |
|---|---|---|
| Middle of the twenty | about $4 | about $130 |
| Dearest quarter, which these jobs are closer to | $6.50 to $12 | $200 to $300, with the cap per run |
| Most it can be | $10 | **$300** |

These are prices per token, used as a common measure. If the runs go through a Claude plan rather than an API key, no such bill comes; they use up the plan's limits instead, which other work shares.

Nothing is known yet about what a plan costs here; the cap per run holds for it too. Writing the briefs, tests and plans comes on top, as ordinary work.

## Changes after the first run

None.
