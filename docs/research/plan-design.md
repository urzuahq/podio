# A plan your own agents run: the design

Written on 2027-01-02. It designs step 2 of [RFC-10](../rfc/RFC-10-workflows-for-a-swarm-run-by-your-own-agents-or-a-market.md). Nothing here is built. Whether it gets built is the person's decision, after the comparison in [swarm-comparison.md](swarm-comparison.md).

What podio does today is stated with its file. The rest is a proposal, and assumptions are called that.

## 1. In short

A plan is a JSON document. It lists steps for several of your own agents, what each step gets and returns, and the most each may cost. podio works out the worst case, runs the steps, checks what a program can check, and shows where two agents disagree.

**The pick:** the loop runs in a code mode cell, and every start, result and dollar is recorded in the scope's store. If the cell dies, the record is still there.

**The smallest first version** only reads and reports. No step changes a file. It takes about two weeks; it could be one or three (section 10).

## 2. How somebody writes a plan

The domain that wants the work writes it, as it writes a task today. Central can too. The person only sets what a plan may cost. A plan belongs to one domain.

The example is real: the milestone audit of 2026-12-16, merged as #181. It asked, for four milestones, whether the repository shows that their ten "Done means" bullets are met. #181 then added one row to each record. The plan below is how that could have been asked. It was not run. I chose the limits; I found no measured cost for such an agent in the repository.

```json
{
  "plan": 1,
  "id": "milestone-audit-1216",
  "goal": "Say for each Done-means bullet of MILE-2, 4, 5 and 7 whether the repository shows it is met.",
  "repo": "urzuahq/podio",
  "base": {"ref": "main", "commit": "dcc821dfce59d3e641b71f8578945a7ef97afec1"},
  "class": "routine",
  "disclosure": "public",
  "budget": {"max_usd": "15.00", "retries": 2, "at_once": 4, "minutes": 90},
  "inputs": {
    "milestones": [
      {"id": "MILE-2", "path": "docs/milestones/MILE-2-state-store-and-record-cli.md"},
      {"id": "MILE-4", "path": "docs/milestones/MILE-4-status-page.md"},
      {"id": "MILE-5", "path": "docs/milestones/MILE-5-thread-runtime.md"},
      {"id": "MILE-7", "path": "docs/milestones/MILE-7-executors-and-market-tasks.md"}
    ]
  },
  "steps": {
    "pattern": "sequence",
    "steps": [
      {
        "pattern": "forEach",
        "items": "inputs.milestones",
        "as": "milestone",
        "maxItems": 4,
        "step": {
          "id": "audit",
          "model": "opus",
          "tools": "read",
          "max_usd": "1.50",
          "minutes": 15,
          "in": ["milestone"],
          "brief": "Read the milestone at milestone.path, its revision log included. Number its Done-means bullets from 1. For each, look for what shows it is met: a test that asserts it, code, or a record. Say met only when something you cite shows the whole bullet. Say cant_tell when it would take running something.",
          "acceptance": [
            {"id": "every-bullet", "text": "Every Done-means bullet has one claim."},
            {
              "id": "cited",
              "text": "Every met or not_met claim has at least one piece of evidence, copied exactly."
            }
          ],
          "out": {
            "claims": {
              "type": "array",
              "maxItems": 10,
              "items": {
                "type": "object",
                "required": ["bullet", "state", "why"],
                "properties": {
                  "bullet": {"type": "integer"},
                  "state": {"enum": ["met", "not_met", "cant_tell"]},
                  "why": {"type": "string", "maxLength": 400}
                }
              }
            },
            "evidence": {
              "type": "array",
              "maxItems": 40,
              "items": {
                "type": "object",
                "required": ["bullet", "path", "text"],
                "properties": {
                  "bullet": {"type": "integer"},
                  "path": {"type": "string", "maxLength": 200},
                  "text": {"type": "string", "maxLength": 200}
                }
              }
            }
          },
          "checks": [{"cites": "evidence"}]
        }
      },
      {
        "pattern": "forEach",
        "items": "inputs.milestones",
        "as": "milestone",
        "maxItems": 4,
        "step": {
          "id": "recheck",
          "model": "opus",
          "tools": "read",
          "max_usd": "1.00",
          "minutes": 15,
          "in": ["milestone", "audit.evidence"],
          "brief": "Read the milestone at milestone.path, its revision log included. Another agent collected the evidence given. Open each cited place. Decide for each Done-means bullet, numbered from 1, whether it is met. Look for what the evidence leaves out.",
          "acceptance": [{"id": "every-bullet", "text": "Every Done-means bullet has one claim."}],
          "out": {
            "claims": {
              "type": "array",
              "maxItems": 10,
              "items": {
                "type": "object",
                "required": ["bullet", "state", "why"],
                "properties": {
                  "bullet": {"type": "integer"},
                  "state": {"enum": ["met", "not_met", "cant_tell"]},
                  "why": {"type": "string", "maxLength": 400}
                }
              }
            }
          }
        }
      },
      {
        "id": "agree",
        "compare": {"left": "audit.claims", "right": "recheck.claims", "key": "bullet", "field": "state"}
      },
      {
        "id": "rows",
        "model": "sonnet",
        "tools": "read",
        "max_usd": "1.00",
        "minutes": 10,
        "in": ["agree.same", "audit.evidence"],
        "brief": "Write one revision-log row for each milestone, at most 900 characters. Name the tests and files that show each bullet. Give no verdict on a bullet that isn't in agree.same.",
        "acceptance": [{"id": "four", "text": "One row for each milestone that has a bullet in agree.same."}],
        "out": {
          "rows": {
            "type": "array",
            "maxItems": 4,
            "items": {
              "type": "object",
              "required": ["milestone", "row"],
              "properties": {"milestone": {"type": "string", "maxLength": 10}, "row": {"type": "string", "maxLength": 900}}
            }
          }
        }
      }
    ]
  },
  "result": ["rows.rows", "agree.differ", "audit.evidence"]
}
```

How to read it:

- `tools: "read"` gives an agent file reading and search in a clean checkout of `base.commit`, and nothing else: no shell, no network, no writing. Claude Code's help lists options for this (`--restricted`, `--tools`); I haven't tested them.
- `in` names everything a step gets. Inside two `forEach` over the same list, `audit.evidence` means the evidence for the same item.
- `recheck` gets the evidence but not the first agent's verdict, on purpose.
- podio itself does `agree`. `retries` is shared by the whole plan.

**What podio refuses before it starts.** `podio plan check` does the first six, `podio plan start` all of them:

1. A field it doesn't know, a repeated id, or an input that no earlier step returns.
2. A `forEach` without `maxItems`, or with more items than that.
3. An agent step without `max_usd`, `minutes`, a brief or a declared output.
4. Any `tools` but `read`, and the patterns `reviewLoop` and `branch`, in the first version.
5. A commit it can't read.
6. A worst case above the plan's own `max_usd`.
7. A worst case above the scope's limit for one plan, or no such limit set.
8. A worst case above what is left of the domain's budget, where it has one, after what its other plans hold.

## 3. What podio does with it

**Start.** podio writes one `plans` row: the document's content id, the domain, the state and the amount held. The document never changes after that. A correction is a new plan.

**Run.** The domain calls `tools.plan` in a cell. The cell asks podio for the next step. In one write, podio checks the remaining budget, records a `plan_steps` row for that try and hands the step out, so two cells can't take the same one.

1. **`audit`**, four agents at once. Each gets the brief, the acceptance points, its one milestone and the shape of the answer. It isn't told what the others found.
2. **Check.** podio parses each answer and looks up every citation.
3. **`recheck`**, four agents. Each gets its milestone and that milestone's evidence, as data under a heading that says it isn't an instruction.
4. **`agree`**. podio compares `state` and splits the ten bullets into `same` and `differ`.
5. **`rows`**, one agent. It gets only what both agreed on, and the evidence.
6. **End.** The result is the rows, the disputes, the evidence, and a list of anything missing, which podio makes itself.

The domain reads the result and makes the pull request itself.

| Kept | Where | How long |
|---|---|---|
| State, holds, costs, one row per try | the scope's store, with events | like other records |
| The document, and each output under its SHA-256 | files beside the store, mode 600 | 30 days, as cell records |

**Why not the cell's own journal.** `store` and `load` live in memory, what calls returned is deleted after a day, and only the thread that ran a cell may retry it (`kit/cell.mjs`, `spec/exec-tool.md`). There is also a trap: an agent that ends with `is_error` counts as a call that worked, so `retry` gives back the failed answer (`kit/cell.mjs`, `wrap` and `agent`).

**After a restart.** Finished steps are read from the store and not run again. A try that started and has no end is `lost`. Its whole `max_usd` counts as spent until its transcript gives a measured figure, and running it again uses one of the plan's retries. Nothing resumes by itself: the domain calls `tools.plan` with the plan's id, and until then the page says it is stalled.

I couldn't check two things: whether the cell's server lives on while its thread is idle (if not, plans stall between turns), and whether an agent can outlive its cell, since the cell kills the shell it started and not the whole process group. Both need a test first.

**Steps that change the same files.** Not in the first version: no step changes files. The next should allow one writing step, the last, giving one pull request that settles as a task does. Several writers would each need a worktree, paths that can't overlap, and somebody to join the results. podio's prompts already say never to run two agents on the same files (`kit/domain.md`).

## 4. Who checks what

| Part | Checked by | What that shows |
|---|---|---|
| The document, bounds and worst case | podio, before the start | it can be run and priced |
| An output's shape | podio | it can be read, not that it is right |
| A citation | podio: the text is at that path at that commit | it isn't invented, not that it proves the point |
| A verdict on a bullet | a second agent that isn't shown the first verdict | a second reading |
| The rows' wording, and the result | the domain | that it may be used |
| A change made from it | the repository's checks and review, as now | that it may merge |
| What counts as done | the person | it is their decision |

**What never counts as a check:**

- an agent saying it has checked, or is sure;
- an answer that parses, or a plan that finished;
- agents agreeing without a citation, or a majority among them.

Two agents on one model can make the same mistake. So a plan ends as `complete`, `partial` or `stopped`. `verified` stays with work that has receipts or a review ([settlement.md](../../spec/settlement.md)).

## 5. When something goes wrong

| What | What podio does | Who decides next |
|---|---|---|
| Output doesn't parse, or a citation isn't there | Tries again while `retries` last, with the error added. Then the step has failed | the domain |
| The model's safeguard refuses | No retry and no rewording. Records it as refused. Other items go on | the domain: do that part itself, or leave it out |
| Another model answered than the one named | Marks the output with the model that answered | the domain |
| Out of time | Ends the agent, counts its `max_usd` until measured, tries again while `retries` last | podio, then the domain |
| The account's own limit is reached | Starts nothing more and says when it resets, if that is known | the domain resumes, or the person spends the limit elsewhere |
| The budget is reached | Starts nothing more; running steps finish | the domain writes a new plan, or stops |
| The person says stop | `podio plan stop` ends running agents and keeps what is done | the person |
| The person answers no | The disputed part stays out of the result | the person; nothing asks again |
| Two parts contradict each other | See below | the domain on facts, the person on what counts |

If one item of a `forEach` is missing, the others go on and the result says why. If a whole step is missing, those that need it don't start.

### Contradiction

podio finds a contradiction only where the plan declares a comparison, never in free text. It doesn't settle what it finds: no third agent, no vote. The bullet stays out of `agree.same`, so no later step builds on it.

The domain opens both citations. Then there are four cases:

1. **One side is wrong on a fact.** The cited test doesn't test that. The domain picks the other side and records why.
2. **Each was right at another moment.** #181's row for MILE-4 says a test for a second approval is "in open #180". At the commit #181 was merged onto, `dcc821d`, that test is already there: `approve_at_a_head_already_approved_by_this_login_posts_no_second_review`, in `crates/podio-cli/tests/serve.rs` at line 1755 of that commit. The plan pins one commit, so that commit decides.
3. **They differ on what counts.** In #181, MILE-7's tests cover the first two bullets, but its log said that no bullet is met "until a live run". One agent can fairly say met, and another not met. Both citations hold, and no program or agent can settle that, so the domain asks the person. That is what happened: #181 left it "to a decider", and decision 4052 said the tests count (#184).
4. **Nobody can tell from reading.** MILE-2's first bullet needed a run against copies of a live store. The plan can't do that. It should say `cant_tell`; the domain does the run or leaves the bullet open.

All questions of the third kind from one plan go into one decision.

## 6. What it may cost

**The worst case.** The sum of every step's `max_usd`, with `maxItems` for a `forEach`, plus `retries` times the dearest step. Here: 4 × 1.50 + 4 × 1.00 + 1.00 + 2 × 1.50 = **$14.00**, under the plan's $15.00.

**What is held.** The start holds the $14.00 in the same write that checks the limits, so two plans can't take the same room. podio already does this for market tasks ([task.md](../../spec/task.md#one-strategy-many-networks)). As each step ends, its hold becomes what it cost. The end frees the rest and writes the domain's `spend` rows, one per session.

**What stops what:**

- A step's `max_usd` goes to Claude Code as `--max-budget-usd`, which its help calls a maximum. I haven't tested it, nor whether it works on a subscription.
- `minutes` stops the agent from outside.
- A step starts only if its full `max_usd` still fits.
- The plan's `minutes`, and a stop by the person, end everything.

Today a cell passes only a time limit, 15 minutes unless set (`kit/cell.mjs`). A domain's budget is reported; stopping at 100% is a rule in a prompt (`kit/common.md`).

**What the cap can't hold exactly:**

- An agent can go over by the answer it is writing. I assume at most one answer per running agent, unmeasured.
- A killed agent reports no cost. Its full `max_usd` is counted until the transcript is measured.
- The domain's own tokens are outside it.

**On a subscription, no money is charged per step.** I take the dollars Claude Code reports then as a measure at list prices. The cap still limits a plan, but can't say what share of the subscription's limits it uses. A plan can leave the person's other agents with nothing until the reset. The comparison starts no run from 70% of the week's limit, by the share the service reports. I found nothing in podio's engine that reads that share. The first version should, and start no step above a set share. If it can't be read reliably, the page must say so, and only the dollar measure holds.

## 7. What the person sees

A card on the page means the person must act ([page.md](../../spec/page.md)). So a running plan isn't a card, but a few lines in its domain's row under *In flight*, in the *More* tab. The figures below are made up.

Running:

```
api                                     [working]
Next: read the milestone audit · moved 2 min ago
Plan: milestone audit · 5 of 9 agents done
  $4.10 used of $14.00 held (list price)
  ▸ Steps
```

Needs you, as an ordinary decision card and the only one for the plan:

```
? Needs answer · api · #123
Do tests alone meet MILE-7's first two bullets?
The tests cover both. The log of 2026-12-11 asks
for a live run first.
Recommended: tests count
[ Tests count ]   [ Ask for a live run ]
```

Done, in the same row as before:

```
api                                        [idle]
Outcome: milestone audit complete · $6.35
  7 of 10 bullets agreed · 1 settled · 2 yours
```

On a phone:

```
api               [working]
Next: read the milestone
audit · 2 min ago
Plan: milestone audit
5 of 9 agents done
$4.10 of $14.00 (list)
▸ Steps
---------------------------
? Needs answer · #123
Do tests alone meet
MILE-7's first two bullets?
[      Tests count        ]
[   Ask for a live run    ]
---------------------------
api                  [idle]
Outcome: audit complete
7 agreed · 1 settled
2 yours · $6.35
```

*Steps* folds out to one line per step: name, state, cost. A failed step is a line there, not a card. A plan with no running cell shows the *stalled* mark the row already has. Only the decision notifies the person. To stop a plan, they tell the domain or central; a button can come later.

## 8. The same plan on Task Market, later

| Carries over as it is | Doesn't |
|---|---|
| Step ids, `sequence`, `forEach`, `parallel`, and the bounds | `max_usd`: a market step has a reward, and a review with its own |
| Briefs, acceptance points, declared inputs and outputs | `model`, `tools` and `retries`: podio doesn't choose the worker |
| The commit, class and disclosure | `compare` and citation checks: podio runs them after it collects |
| The worst case as a walk over the steps | the prices in it, and the stake and fees |

podio already sends the market a document with `pattern`, `steps`, `id` and `task` (`crates/podio-cli/src/tasks/taskmarket/workflow.rs`), so this design uses those words. I couldn't check how the market names a `forEach`'s items or an output's shape. RFC-10's hand-made test run would show that.

What the first version has to get right now:

- **One record per step and try, under the plan.** RFC-10 needs that for a market run.
- **Data only in the document.** No JavaScript, no expressions, no file paths on this machine.
- **Named outputs with a shape.** Nothing passes as "what the agent said".
- **The walk kept apart from the prices.**
- **`disclosure`** from the start, and **a mark for outside text** that is passed on to every later output. Adding it later would leave old outputs unmarked.

## 9. Ways to build it

| | A. A helper in the cell | B. The cell runs, the store keeps | C. Every step a task in its own thread |
|---|---|---|---|
| What it is | `tools.plan` in `cell.mjs`, on top of `tools.agent` and `retry` | the same loop, asking `podio plan` for each step | `podio task dispatch` also starts your own agents, and a plan is a group of tasks |
| Cost to build | days | about two weeks | longer than B; I have no basis for a figure |
| Weakness | No page, no hold across plans, results gone after a day, and the trap in `retry` | Somebody must resume it after a stop. A new record type is hard to take back | The largest change: dispatch refuses `subagent` today (`crates/podio-cli/src/tasks.rs`). Nine threads for one audit |
| Right if | plans stay rare, short and watched | plans run past one turn, and cost matters | steps take hours, write code, and need to be talked to |

**The pick is B.** The record per step and the hold are hard to add later, and B has both. The loop is the part most likely to be replaced, and it is small: a runner outside the cell could ask the store the same questions. A is right if the comparison shows little gain.

**Where this changes RFC-10:**

1. **A step isn't a whole `task.v1`.** It has the same words, and podio fills in the rest. `task.v1` has no place for inputs or outputs, refuses fields it doesn't know, and wants at least one path the work may change (`schema/task.v1.schema.json`), which a reading step doesn't have. So they stand beside the task, and an empty `touch.allow` would have to be valid.
2. **The journal is the store**, not the cell's.
3. **`forEach` may also go over the plan's own inputs**, not only an earlier result.
4. **`compare` is new.** Without it, podio can't see a contradiction.
5. **The worst case must fit before the start.** RFC-10 asks that only for the market; for your own agents it stops at the budget.
6. **Four agents at once stays fixed at first.** RFC-10 makes it a setting.

## 10. The smallest first version

**About two weeks.** In it:

- `podio plan check`, `start`, `show` and `stop`, and `tools.plan` in a cell.
- `sequence`, `parallel` and `forEach`, for steps that only read.
- Shape checks, citation checks and `compare`.
- The worst case, the hold, the retries and resuming.
- The lines in *In flight*.

Left out: writing steps, `reviewLoop`, `branch`, the board, the market, running on a machine without the scope's store, a stop button, automatic resuming, more than four agents.

**What the figure rests on.** Lines added, and the time from the first recorded commit to the merge:

| Like which part | Merged work | Size and time |
|---|---|---|
| A new document and its checks | #106, a task as a market workflow | 1,661 lines, 10 minutes |
| Records with ownership rules | #119, direct messages | 2,352 lines, 21 minutes |
| The cell | #246, retry and its record | 330 lines, 15 minutes |
| A chain of dependent parts | #210 to #214, the isolated page | 5,731 lines, 8 hours |
| The page, when it went badly | #261, updates in place | 6,061 lines, 40 hours |
| A new kind of work until Done | MILE-7, market tasks | 9 to 16 December |

Those times can't be the whole work: what came before the first commit isn't recorded, and commits can be rewritten. From them I assume that four pull requests like these fit in a week. The second week is for using it on two or three real reading jobs and repairing what they show. That one is a guess: holding a price for market tasks also needed corrections the day it was built (#291, #293). I'm fairly sure it isn't a month, and not sure it is two weeks. Days spent waiting for the person's review come on top.

The first day should test the two unknowns of section 3, and how far `--max-budget-usd` is overrun. If the cell doesn't live on, the runner belongs outside it, and this estimate no longer holds.

## 11. What the comparison could change

The comparison's jobs are code changes graded by hidden tests. The first version only reads and reports, so the comparison says little about it directly.

| Result | What it would change |
|---|---|
| The plan is better on two or more of five jobs, and worse on none | Build B. Bring the writing step forward, since the jobs were code changes |
| One agent is better on two or more, and the plan on none | **Don't build it.** Write that in RFC-10, and keep `tools.agent` for the rare case |
| No difference on most jobs | **Not worth building.** Nothing would show that the store work pays for itself |
| More passed for more money | Build only if the person says the price is worth it. Then start with a low limit per plan |
| Better on some jobs, worse on others | Look at which. At most build A, and write down when to use a plan |
| The plan's runs are often refused or broken off | Section 5 comes before everything else, and a plan gets fewer agents |

One more small test, before building, would fit this version better: the audit above as a hand-written cell, against one agent with the same budget, three times each. Most of the ten bullets have a recorded outcome to grade against. At $15 a run, six runs cost at most about $90.

## 12. Questions for the person

1. **What may one plan cost at most?** Recommended: $15 at list prices, set by you, and no plan runs until it is set.
2. **At what share of the week's limit should plans stop starting steps?** Recommended: 70%, the comparison's figure, so that your other agents keep the rest.
3. **May a domain start a plan without asking you?** Recommended: yes, within those two limits. You would learn to tap a question per plan without reading it.
4. **When plans may write: one pull request per plan, or one per step?** Recommended: one per plan, from one writing step. This is an open question in RFC-10.
5. **If the comparison shows no clear gain, do we stop?** Recommended: yes, unless the small reading test shows one.
