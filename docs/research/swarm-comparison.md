# One agent against a plan: what we will run, and how the jobs are drawn

Written on 2026-12-30, before any run. This is step 1 of [RFC-10](../rfc/RFC-10-workflows-for-a-swarm-run-by-your-own-agents-or-a-market.md), tracked in [MILE-46](../milestones/MILE-46-one-agent-and-a-plan-compared-on-podio-s-own-work.md). A change to the jobs or the rules after the first run is listed at the end with its reason, and runs from before it don't count together with later ones.

## The question

On podio's own work, does a plan of several agents pass more hidden tests than one agent for the same money, or as many for less?

## The five jobs, and how they are drawn

The jobs are pull requests of podio's that are merged already. A run starts from the commit before one and does its work again.

**Which can be drawn:** pull requests merged from 23 to 30 December 2026 (UTC) that

- have an independent review in podio's log. One agent wrote each, so the first review says how one agent did;
- add at least 50 lines of Rust outside the tests and change the Rust integration tests, with at most 1,500 lines of both together;
- can be tested without a browser.

| Pull request | Starts from | Rust + test lines added | First review |
|---|---|---|---|
| #266 A tap that fails later tells its owner and central | `b7c7a65` | 1,106 + 157 | faults |
| #271 Only time without an answer ends an approval | `4d04783` | 664 + 530 | faults |
| #290 A dispatch reserves its price against the budget | `db2b674` | 801 + 603 | faults |
| #292 A task the market took without an answer is found | `b2d1fb7` | 516 + 427 | faults |
| #293 A market write is repeated for 7 days | `b5269c1` | 73 + 119 | faults |
| #268 Text from outside is quoted in podio's messages | `da1515c` | 277 + 221 | clean |
| #269 One-line summaries say whose words they show | `4c740c9` | 300 + 96 | clean |
| #274 podio doctor checks which login agents push with | `8e45084` | 365 + 150 | clean |
| #276 An answer or a hold ends the note of an outage | `662b7b8` | 86 + 91 | clean |
| #282 A kept approval's pause ends when the hold did | `1e46649` | 98 + 85 | clean |
| #283 podio log prints rows as it reads them | `58f5674` | 120 + 62 | clean |
| #284 Read times strictly | `1b8bdd9` | 161 + 48 | clean |
| #285 podio install sets up a new machine | `6133377` | 155 + 324 | clean |

Left out: #261 (208 + 77) needs a browser, #262 (2,046 + 1,745) is too large to repeat, and #264, #265 and #281 have no review in the log. Fifteen earlier ones, #150 and fourteen from #237 to #260, fit the limits too and have none either: the log's first review of a podio pull request is #261's. The rest change no Rust integration tests or add fewer than 50 lines of Rust outside them.

**The draw:** three of the five with faults and two of the eight clean ones. In each group, those with the lowest SHA-256 of `<commit>:<pull request number>`. The commit is the first squash commit of #294, which merged these rules, as GitHub made and signed it: `36b921a2a7d753852ab31213ab5ee28f8b919363`. Nobody could know that hash before the merge, and no later merge or revert changes the draw.

| With faults | SHA-256 begins | |
|---|---|---|
| #266 | `7a2d246752ac57fb` | **drawn** |
| #292 | `9dc900941b798473` | **drawn** |
| #290 | `ae4e5496fd8c5b70` | **drawn** |
| #271 | `c404ed7f7f6dbd74` |  |
| #293 | `dbf0f6c4364e9b04` |  |

| Clean | SHA-256 begins | |
|---|---|---|
| #283 | `2cb942f020851bf3` | **drawn** |
| #268 | `2df6dbfad9aaa973` | **drawn** |
| #285 | `6c50efc4cef0ea50` |  |
| #276 | `b12706e809b6bc2b` |  |
| #282 | `bedeb884bedaea2b` |  |
| #284 | `d3f77220209da4f0` |  |
| #274 | `d6ea1520f157af1f` |  |
| #269 | `dbe43c16e5724bed` |  |

**The jobs are #266, #290, #292, #268 and #283.** #292 continues #290's work, so the two aren't independent of each other. The draw stands all the same.

**What this favours.** Three jobs of five are ones where one agent fell short; among the candidates it is five of thirteen. That leaves a plan more room to gain than an ordinary week would. So the result is given per job, and the two kinds are never averaged into one number.

## What both arms share

- **The model:** Claude Opus 5.6, the one podio's own agents run on now, at effort *high*, in one version of Claude Code that is noted before the first run and kept. Claude Code's own change to another model is switched off, and a run in which another model answers all the same is stopped.
- **The tools:** reading and editing files, and a shell. No agent in either arm can start another by itself.
- **The brief,** the starting commit, the machine and the limits below.
- **Nothing to look up.** The agent gets the files at the starting commit with no later history, no memory of earlier work, no access to podio's records and no network but the model. The model could still know a public repository from its training; these changes are days old, so that is unlikely.
- **Nobody answers.** An agent that asks a question gets no reply and goes on or stops. It is recorded.

**The brief** says what must be true afterwards, taken from the request that started the work. Where the record came with the pull request itself, it isn't used, since it may describe the solution. The brief doesn't mention the hidden tests, the faults the reviews found or how it was solved. A second agent, which gets the brief, the merged change and the reviews and nothing else, has to name every hint it finds in it; those come out before the brief is committed.

## The two arms

- **Arm A, one agent alone.** It gets the brief and works until it says it is done.
- **Arm B, one plan for all five jobs.** Its shape and its words are the same for every job; only the brief differs, and nobody fills in anything for a job, so the plan can't carry a hint about a solution:
  1. Two agents at the same time read and report: one, where the change belongs and what is there already; the other, what the brief asks for, case by case, and how each can go wrong.
  2. One agent gets the brief and both reports, and builds.
  3. A fresh agent gets the brief and the change, and lists faults.
  4. A new agent gets the brief, the files as they are and the list of faults, and fixes them. No agent is continued: each starts fresh. Steps 3 and 4 run at most twice.

**Who writes the words of both arms.** The plan's words and the single agent's prompt can carry general advice shaped by faults their writer knows. So the same rules hold for both. An agent writes them that gets only this section and the brief of the first practice job. After each try a new agent may change them; it gets this section, the words as they are, and that practice job with its try: the brief, the merged change, what the try did and which tests it passed. Neither gets anything of the thirteen jobs above. After the last change, the second agent that checks the briefs compares both texts with the known faults of the thirteen and names every hint, and those come out of either. This plan contains a review, and three of the jobs were drawn because a review had found faults: that is fair to test, but the result is about *this* plan, not about plans in general.

**Practice, the same for both arms.** The plan's words and the single agent's prompt may each be tried three times and changed after each trial: once on each of three practice jobs, the same three for both. A try has the limits of a run, $10 and two hours, and is graded and started again by the same rules. Every try is published, with what it cost and what was changed after it. Neither text is tried on any of the thirteen above, and both are committed before the first run.

The practice jobs are drawn as the five were, from the eighteen pull requests of that week that fit the limits but have no review in the log: #150, #237, #240, #242, #244, #245, #246, #247, #251, #252, #253, #254, #255, #256, #260, #264, #265 and #281. Those with the lowest three SHA-256 of `<commit>:<pull request number>` are taken, and tried in the order of their hashes, where the commit is the first squash commit on `main` that merges this paragraph.

**The practice jobs are #254, #251 and #242, in that order.** The commit is #297's, `4036c920700a081b74f4b7e6075123021b8f0bbc`. Their hashes begin `0fe2feb55be8f85c`, `17f72891efdb012f` and `19b18bb2525279ad`; the next is #237 with `22863dfa3ee7daf8`.

## Limits and how they are held

- **$10 for each run,** at list prices, for all its agents together. `tools.agent` can't hold that: it learns an agent's cost only when the agent ends. So a small runner, written for this and used by both arms, starts the agents, reads the tokens of every answer as it comes, adds them up over the run, and stops all of the run's agents when the sum reaches $10. Everything a stopped agent used counts, the answer in progress too. An answer in progress counts by an estimate that is meant to be high, and by the service's own count once it ends. The answers in progress at that moment can go past the limit by a little: the real sum is published, and the rule below takes it as $10.
- **32,000 tokens for each answer,** thinking included, held by Claude Code in both arms. An answer that reaches it is cut, and Claude Code lets the agent go on from there, three times in a row. At the fourth it ends the agent with an error, and that is the run's own result. Cut answers are counted and published. The runner sees hidden thinking only as the service announces it; if it ever announced none, one answer could hide $0.64 at most.
- **What a stopped agent can hide.** Claude Code shortens a long conversation with a request of its own, whose cost is in its final report only. Until then the runner counts it as if the conversation came from the cache. For an agent that was stopped after it, the result names each one with what it would have cost without the cache: one long agent has more of them than several short ones, and too low a count would favour the one agent.
- **Agents see their own budget.** Claude Code tells each agent what is left of its limit. In both arms that is what is left of the run's $10 when the agent starts.
- **Two hours for each run.** A run that reaches either limit is stopped and graded as it stands.
- **At most two runs at a time,** so that they don't stop other work.
- **No run starts from 70% of the account's five-hour limit or of its weekly one,** practice included, for the same reason. The service tells the share only with an answer, so a run finds out with its first one, is stopped there and is started again after that limit resets. What such a start cost counts in the total and not in the run; for the plan it is a little more, since two agents begin. A share that is told only after an agent's second answer stops nothing, nor does one the service doesn't name, and a run that began below 70% goes on.
- **The runner is proven first,** on a job that isn't among the thirteen: with a low limit it has to stop four agents that work at the same time, a run that takes too long and an agent that crashes, and its sum has to agree with what Claude Code reports. That an agent can't read podio's history, its store, earlier sessions or another checkout on that machine, and can't reach the network, is shown by fixed commands in its box and by tests that run the real Claude Code against a stand-in for the service. No real agent was set to look for a way out: the model's safeguard refuses that as an attack. The proof may use $10 altogether, held by the runner itself and by a limit on each agent it starts, and what it used is published. The maintainer is asked for the spending cap only after that.
- **The total is held as well.** The runner adds up everything: every run, the partial ones that are started again, the answers in progress at a stop, the proof, the practice and any other trial after it. It starts no run that could take the sum past the maintainer's cap, and stops all agents when the sum reaches it. A run that the cap stops, or that no longer starts because of it, is no result: a job without six complete runs gets no verdict and is published as that.

## How a run is graded

- **Hidden tests** check behaviour through the command or the page's API. The merged tests are the source; those that only check wording the brief doesn't give are left out or loosened. For the jobs with faults, each fault a review found and a program can check becomes a test. They must fail on the starting commit, and pass five times in a row on the merged one. Each run is graded once.
- **Existing tests count too:** the integration tests, with their files put back first as they were at the starting commit, since an agent can change or delete a test. Only those count that pass five times in a row on the starting commit and on the merged one. Each of them that fails after the run takes one off the run's number of hidden tests passed, down to zero.
- **A result that doesn't compile** has passed no test.
- **Recorded:** tests passed and broken, cost, wall time, tokens, how it ended, and any question asked.

**A run that ends otherwise.** A run is started again, from the beginning, only when the model's service, the account's own limit (the 70% rule above included) or the machine stopped it, as shown by the error itself or, for the 70%, by the share the service reported. The same holds when the runner itself has to stop a run through no doing of its agents: it can't count an answer, or an agent starts with other tools than the four. That try counts in the total at its full $10. Partial runs are published with their reason, and for each arm how many there were and what they had used: the longer a run takes, the likelier the service or the account's limit stops it. Everything else counts as the run's result, an agent that gives up or crashes by its own doing included. Nobody restarts a run because of how it was going.

**When the model's safeguard refuses.** The model has a safeguard that can withhold an answer, also in ordinary work. Claude Code then goes on once by itself, in both arms. If it is refused again, that agent has ended. That is the run's result: it is graded as it stands and published as refused, and it isn't started again, whichever arm it is in. A run stopped because another model answered counts like a refused one, at the cost that was counted, and in the total at its full $10.

**In the plan,** when one of its agents is refused, the others go on, as in real use. The next step gets what there is, and where a report is missing, a line that says so. If the builder is refused, the files are graded as it left them.

If an agent is refused for good, or another model answers, in two or more of a job's six runs, in either arm, the job gets no verdict: it shows something about the safeguard and that job, and not about one agent against a plan. Its runs are published all the same, and no other job takes its place. A plan starts more agents and so has more chances of a refusal, which makes this rule kinder to the plan than to one agent. So the refused runs are published for each arm, and for such a job also what the rule for the result would have said.

**Order:** the thirty runs are shuffled with a seed. The seed and the order it gives are both committed before the first run.

## The rule for the result

For each job, with three runs in each arm:

- **The plan is better** if every plan run passes more tests than every single-agent run, and the dearest plan run costs no more than the cheapest single-agent run. Or if all six pass the same number, at least one, and every plan run costs less than every single-agent run.
- **One agent is better:** the same with the arms exchanged.
- **More for more money** if every run of one arm passes more tests than every run of the other, and costs aren't as above. It is reported as that, and not as better.
- **No difference shown** in every other case.

**What podio may say.** Only one sentence that has both directions: "this plan was better on N of these five jobs and worse on M", with how many showed no difference, cost more for more, or got no verdict, how many runs of each arm the safeguard ended, all five jobs named and the runs linked. It says that either side was better only from two jobs on. If there were no difference at all, three runs would all beat three others by chance 1 time in 20 for a given arm and 1 in 10 for either. Over five jobs the plan would then come out better on at least one about 23% of the time, and on at least two about 2%. One job of five is reported and claims nothing. Three repeats can show a large difference and not a small one. The result holds for this model and these jobs; another model needs its own runs.

Every run is published, the stopped and failed ones too, and also if one agent wins.

## What it costs

From the tokens of twenty earlier sessions in which one Opus agent worked on one podio branch (nineteen on Opus 5.5, one on 5.6), at Anthropic's list prices, which are the same for both models:

| | One run | Thirty runs |
|---|---|---|
| Middle of the twenty | about $4 | about $130 |
| Dearest quarter, which these jobs are closer to | $6.50 to $12, stopped at $10 | $200 to $300 |
| Most it can be | $10 and the last answers in progress | the maintainer's cap |

These are prices per token, used as a common measure. If the runs go through a Claude plan rather than an API key, no such bill comes; they use up the plan's limits instead, which other work shares.

Nothing is known yet about what a plan costs here; the limit for each run holds for it too. All of it together:

| | Most likely | If every run reaches $10 |
|---|---|---|
| The runner's proofs and the measurement, as counted | $4.32 | $4.32 |
| Practice, six tries | $40 to $60 | $60 |
| The thirty runs | $200 to $300 | $300 |
| Together | about $245 to $365 | about $364 |

The first column takes a try to cost what a run does. Answers in progress at a limit and runs that are started again come on top. And since no run starts unless its full $10 still fits under the cap, a cap of just this sum could keep the last ones from starting. So the maintainer is asked for $400, with everything in it. The agents that write and check the briefs, the tests and the words of both arms aren't in this sum.

### How the estimate was set

Measured on 31 December 2026 with eleven ordinary jobs outside the comparison, 21 answers in all, for $0.58. The service estimates hidden thinking in steps and was behind the final count by 19 to 161 tokens, whether the thinking was short or long, so an allowance of 200 is added and not a factor alone. A token was 1.8 characters or more, least in mathematics; the runner takes 1.5. A tool call cost up to about 80 tokens beside its text; it takes 100. With that, every answer of these but one of three tokens was estimated 20% or more above its count, and the longest, of 6,556 tokens, by 5,632 tokens or $0.11.

The runner's proof, the same day, then showed where that isn't enough. Of the 22 answers of its four agents that ended, eight had been estimated too low, the worst at 388 for 914 tokens: when the model shows a line of its thinking, the service doesn't announce the 500 to 800 tokens behind some 200 characters. So shown thinking counts at five tokens a character. The longest hidden thinking seen was 1,429 tokens, and nothing here says how much a much longer one would hide. What bounds it is the limit on each answer.

## Before the first run

In this order:

1. The rules are merged and the five jobs drawn (done).
2. The runner is proven (done), and the last rules are merged, which draws the three practice jobs (done).
3. The maintainer sets the spending cap.
4. Each frozen by a commit: the version of Claude Code; the briefs of the practice jobs and of the five; their hidden tests, with proof that they fail before and pass after; the first words of the plan and of the single agent's prompt.
   Done on 2 January 2027: [what was frozen](#what-was-frozen).
5. The practice, three tries for each arm, with a commit for every change to those words.
6. Both texts are checked for hints and frozen by a commit, and so are the seed and the order of the thirty runs.

## What was frozen

Everything is in [scripts/compare](../../scripts/compare/README.md).

- **Claude Code 2.1.358,** as a copy whose SHA-256 is in `arms/claude.json`. No run starts with another.
- **Eight briefs.** One agent for each job wrote the brief and the hidden tests. Then a fresh agent that got the brief, the merged change and the reviews named 29 hints in seven of them, seven clear and the others slight. All were taken out or reworded but one: that the 20 minutes start again after a hold (#254), which doesn't follow from the rest of the brief and which that agent advised to keep.
- **115 hidden tests.** Each fails on the starting commit and passed five times in a row on the merged one, in the box the agents work in (`proof.json`). For #242 that took a second proof: in the first, two tests failed in one of five rounds, for a reason that wasn't kept. They then passed 36 rounds in a row. Since a run is graded once, what the tests print is kept with every run from here on.
- **The first words of both arms,** `arms/*.md`, by an agent that read the section on the two arms and the brief of #254. Asked what else it had in front of it, it named this checkout's path, one-line descriptions of its tools and skills, some of which mention podio, and a message that refused it a command. It had no commits, project notes or code. That section names the three practice jobs by number and says that reviews found faults in three jobs, and not which.

| Job | Hidden tests | Of faults that reviews found | Asked for in the brief and not tested |
|---|---|---|---|
| #254, practice | 15 | 2 | the spec |
| #251, practice | 14 | 0 | what the page shows, but for one button's words; the spec |
| #242, practice | 16 | 0 | the setup's texts and progress, the passkey list, the offer to remove an older one; the spec |
| #266 | 15 | 3 | the spec |
| #290 | 16 | 6 | the spec, the config keys' descriptions |
| #292 | 11 | 1 | what the refusal says, the spec |
| #268 | 14 | 0 | that an offered reply is marked as an agent's words; the spec |
| #283 | 14 | 1 | |

A fault that reviews found is left out where the merged change still has it, where a program can't check it from outside, or where the brief asks for nothing it breaks: saying so in the brief would have been the hint.

**Which existing tests count,** by one rule for every job, written before any list was made: a test that passes five times out of five on the start and on the merged change. One that fails at least once in those ten gets a second set, five times on each, on a quiet machine with only such tests running, and counts when all ten pass. In a grade, an existing test is broken when it fails among the others and again on its own. They always run six at a time. `lists.mjs` starts each file of the first set only while the machine's load is below 20, and each round of the second only below 10.

Three of the start's own tests don't count for #268: they want a picked reply bare in central's inbox, where its brief wants it in quotes. `job.json` names them.

What the page shows isn't tested, since the box has no browser. Some tests lean on how things are at the start: those of #266 put a kept approval in the store as it is written there, and one of #242 answers only GitHub calls made with `curl`, as the code does now. A solution that changes either would fail them, in both arms alike.

## Changes after the first run

None.
