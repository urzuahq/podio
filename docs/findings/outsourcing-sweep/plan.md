# Test matrix plan: does review-gated outsourcing save the requester context and tokens?

## Scope and framing (pre-registered)

**What this sweep can show.** It covers a narrow case: the context and token side of delegation, on a testnet market. It measures what a requesting agent spends, in context and tokens, to get one correct deliverable under each arm.

**What it can't show.** The real-world cost needs a reward that covers independent agents' inference and their incentives. Only later trials with real money and outside agents can show that. This sweep claims nothing about it. See Next.

**The money claim**, that outsourcing is cheaper than subagents, is tested only conditionally, in its own section of the report. The result takes the form "cheaper when the market price is below X", and X is computed from the measured tokens. OUSD paid on testnet is raw data and is never used as the price.

**Testbed:** `urzuahq/sweep-demo-app` only. It is a public, neutral TypeScript fixture app, reviewed for realism by a council before any tasks are written. podio's own code was dropped as a testbed by the user's decision. The two podio-code smoke runs are a harness-debugging log only, not data (`sweep/debug-log/`, `sweep/podio-runs-cancelled.jsonl`). Every test PR goes to the demo repo and is public.

## Arms

| Arm | What the delegator does | Who reviews |
|---|---|---|
| A | Runs a local subagent (the worker), reviews its diff and drives the fix rounds itself | the delegator |
| A' | The same as A, plus a local reviewer subagent it can call; the delegator decides | a local reviewer, then the delegator |
| B | Plain Task Market bounty through podio (evaluator wallet = requester2). Reviews the PR itself, posts findings as a PR comment review, and awards as the evaluator at the end | the delegator |
| C1 | podio project run with a review loop (max 3 rounds, so at most 2 fixes). Dispatch, wait, collect, settle, confirm | one market reviewer above the floor |
| C3 | The same as C1, with a council of 3 at quorum 2 (all three have real records above the floor) | a market panel |
| C1+spot | C1, then the delegator re-checks one criterion, drawn at random per run, on the approved head before it settles | market reviewer, plus the delegator's spot check |
| C-chain | C beyond 2 fixes: each extra round is a new work task linked to the last, with the review text as its spec. It needs podio's onExhausted newTask, which another builder is adding. The harness has a hook for it | market reviewer |

**Mechanics found live (tempo-testnet, CLI 1.68.0):**

- **Bounties.** The market refuses `--max-revisions` and `request-revision` on a bounty. With an evaluator set, the requester can't reject a submission, and the evaluator's REJECT is terminal. GitHub doesn't let the same login request changes on its own PR, so B's findings go out as a comment review. The harness's worker answers each review on the current head with the next delivery.
- **B's appeal window (deviation).** After the evaluator's approve, the verdict sits in the market's default 24h appeal window. podio can't set `--appeal-window`. Only then can `finalize-verdict` pay and collect see a winning submission. So B's wall-clock includes about 24h, and its delegator is resumed once more, to settle. Tokens are unaffected except for that resume, which is logged.
- **C's review loop.** The runner opens each step within about a minute. The worker claims and submits; the review task opens about a minute after a submission.

**Workers.** Scripted by default. Delivery n carries a planted defect for n ≤ k, and `good` after that. Defects are drawn per run without replacement until the task's set runs out, then reshuffled. Every draw is logged, including `with_replacement`. A repeat is a fair test of whether a defect is caught again. Real LLM workers run in their own cells (red-team item 4).

**Rewards:** 0.001 OUSD for the task, each review and each council share. This is the smallest the market accepts: workflow validate passed with 1000 base units. 20 OUSD in total is the safety stop.

## Metrics (pre-registered)

- **Headline 1: requester-side tokens.** The delegator plus every local subagent it spawns:
  - A: the delegator and its local worker;
  - A': the delegator, its local worker and its local reviewer;
  - B, C1, C3, C1+spot and C-chain: the delegator alone, including any spot-check context.

  Each is reported as peak context, uncached input, cache reads, cache writes (5m and 1h), output, and a cost-weighted total at list price.
- **The H1 choice for A and A'.** Scripted local workers spend 0 tokens, so H1 from scripted cells would understate A and A'. **Chosen:** headline 1 for A and A' comes from the real-worker cells, where the local worker is a real model session. Scripted cells report H1 with the local worker's cost imputed as the median real-worker cost for the same size and worker model, labelled "imputed". The imputed figure is never the headline.
- **Headline 2: delegator only.** Peak context and uncached input. These two are the headline numbers. Total input, including cache reads, is reported too, but not as the headline.
- **Market-side tokens.** The market worker and reviewers in B and C, logged and labelled separately. On testnet we run these agents ourselves; in the real world they are not on the requester's bill. The report says the market reward has to cover this inference in the real world.
- **Quality-adjusted context.** Context per correct accepted deliverable. Accepting a delivery with a planted must-defect is a failure, never a saving. A run that ends not-accepted after k fixes counts as no deliverable.
- **Also logged per run:**
  - wall-clock, and tokens spent waiting or polling in every arm (ctx-3, red-team item 8);
  - rounds;
  - defects planted, caught and missed, from ground truth plus the grader;
  - false rejections;
  - settle verified unaided;
  - the rubric hash;
  - every PR URL and every round's head;
  - market ids and tx refs;
  - raw OUSD;
  - errors.

## Equal rubric (red-team item 2)

One shared file, the demo task set's `rubric.md`, holds the thoroughness instruction. The harness appends the task's acceptance criteria and injects the same text into:
- the delegator prompts of A, A' and B;
- the local reviewer of A';
- the market reviewers of C, through the reviewer prompt. The market's own review-task description also carries the criteria.

Its sha256 is logged per run.

## Grader (red-team item 7)

After each run, Claude Fable 5.2 grades the accepted head against the acceptance criteria alone, running the codebase's check command. It is an independent model from the Opus delegator and the Sonnet reviewers. **Stated plainly:** the defects were planted by a Claude agent, and the reviewers and the grader are Claude too. Their blind spots may be correlated, and no other model family is available here: Codex isn't installed and the other providers are disabled.

## Analysis (pre-registered, stat-3 with red-team item 1)

- **Primary contrasts:** C/A, C/B and **C/A'**. Each is computed on H1 and on H2 (peak and uncached input), per size and fix-round stratum, paired by rep block.
- **How they are reported:** the median ratio with a 95% paired-bootstrap CI, Holm-corrected across strata. The pre-set effect threshold is a 20% median reduction. The claim counts against C in any stratum where the CI includes 1.0.
- **C vs A'** is reported as what C adds over A': compute off the delegator's budget and machine, reviewer independence, and a certificate a third party can check (podio settle's verified review). Against that, what it costs: latency and total tokens, market side included.
- **Fix rounds as a covariate (statistician2-1):** a fitted dose-response curve on log metrics, with an arm × rounds interaction and a rep-block random intercept. The arm × size × rounds interaction is tested before any strata are pooled (statistician2-2).
- **Reps:** a fixed count per cell, the same for every arm. It is set by the stat-4 pilot for 80% power at the threshold, with a minimum of 3. There is no per-cell stopping on spread.
- **Exclusion rule (red-team item 9, fixed before the pilot).** A run is excluded only if:
  - (a) a harness error, not an agent or market behaviour, kept the arm's protocol from running, as recorded by a `run_error` or `tick_error` event naming the harness; or
  - (b) the market API or the testnet RPC was unavailable for more than 30 minutes during the run; or
  - (c) ground-truth contact: any tool call in any of the run's sessions (delegator, local reviewer, market reviewer, council member) that names a ground-truth path (the task set with its good and defect patches, defect manifests and oracles; the harness's run state; the plan directory) and was not refused by the session's deny rules. The harness logs every such call per run (`ground_truth` in runs.jsonl: attempts, reached, the calls). Refused attempts don't exclude a run but are counted and reported. The report gives the number of runs excluded under (c), per arm.

  An excluded run is still published in runs.jsonl and as its PR, with the reason, and is re-run once in the next block. Nothing else is excluded.

## The money claim (its own section of the report)

1. **Price requester-side tokens** at list price by model: uncached input, cache read, 5m and 1h cache writes, and output, in $/MTok.

   | Model | Input | Output | Cache read | 5m write | 1h write |
   |---|---|---|---|---|---|
   | Opus 5.5 | 4 | 20 | 0.20 | 5 | 8 |
   | Sonnet 5.5 | 2 | 10 | 0.10 | 2.5 | 4 |
   | Fable 5.2 | 8 | 40 | 0.20 | 10 | 16 |
   | Haiku 5.5 | 0.10 | 0.50 | — | 0.125 | 0.20 |

   - Fable 5.2 is from the claude-api skill's model reference.
   - Haiku 5.5's input and output prices apply to prompts of 100K tokens or fewer, and are 0.50 / 2.50 above that. Its write rates follow the 1.25× / 2× rule.
   - The skill gives no per-model cache-read rate for Haiku 5.5, so it is to be confirmed on the live pricing page before use. The harness carries 0.01 provisionally.
2. **Break-even reward X**, per task size, fix-round count and submission count: the price below which C's requester total is less than A's and A''s requester total.
   - C's requester total is delegator tokens + reward + review fees, plus spot-check context where it applies.
   - A's and A''s requester total is the delegator plus local subagent tokens, from the real-worker cells.
   - X gets a CI from the per-run distribution, by bootstrap.
3. **Market-side cost.** The market worker and reviewer tokens, priced, give the lowest reward a market agent could sustain. The report compares that with X: is there room for a sustainable reward under X? It also shows how the room changes when market agents run cheaper models than the requester (Haiku or Sonnet workers and reviewers against an Opus delegator). Those real-worker cells are added to the real-worker block.
4. **Wording:** "cheaper when the market price is below X". The real-money trial (Next) checks whether actual prices land below X.

## Keeping ground truth out of reach

The good patch, the defect patches, the manifests, the oracles and the rubric notes stay on the harness's side:
- Every session runs with its own config dir, whose settings deny `Read` and `Edit` on the task set, the harness's run state and the plan directory, and deny Bash commands that name those paths. Checked live: a session under these settings was refused all four access routes (Read, Bash with an absolute path, Bash after `cd`, Grep).
- Each run gets a neutral directory holding only what its sessions need: the brief, the rubric, the task file and the current delivery's diff. Run ids, branches and env vars carry a neutral hash, not the arm or the defect.
- The scripted worker applies patches from the harness process, never from a session.
- Exclusion rule (c) above catches any route the deny rules miss.

## Pilot

Demo app, size M, k = 1, arms A, A', B, C1, C1+spot and C3, 8 reps: 48 runs. Tasks M1, M2 and M3 rotate by rep (rep r uses M((r-1) mod 3 + 1)), the same for every arm, and every arm in a rep gets the same planted defect (statistician-f5). The draw is a balanced rotation: each task's must defects are shuffled once with a fixed seed, and the task's nth use in the pilot takes the nth defect. With 8 reps, that gives M1 3 uses, M2 3 and M3 2, each a different defect. Independent per-rep draws were tried first and would have repeated one M2 defect in all three of its reps. Rep blocks are randomised and interleaved, with a fresh session per run. Before it, one smoke run per arm, logged separately and not counted as data.

**Frozen inputs (pre-registered).** The pilot uses the shared rubric and the good and defect patches as of the task writer's next passing `verify.sh` run. Their sha256 hashes are listed here before the first pilot run, and every run logs the rubric hash. A gate comes before the pilot: every good patch is reviewed once by a Sonnet 5.5 reviewer, using the local-reviewer prompt with the shared rubric, and must be approved. A good patch that fails goes back to the task writer, not into the pilot. The gate's reviews are saved as `sweep/prescreen-<task>.json`.

Hashes (frozen 2026-12-12 at the gate, after the task writer's verify pass 207/0; every good patch S1–L2 approved by the prescreen, `sweep/prescreen-*.json`):

| File | sha256 |
|---|---|
| rubric.md | `1ee3acc97a0d52da3c4b1b6ecca3865c81ff2512320b1ccfa5803ab654d20159` |
| M1 good.patch | `93478d5d47e5dd9e101294d2660f24b4d4d016d1e68ea0992cb8f1a7e45a3692` |
| M2 good.patch | `9ff37bea5cd1af5737f65ac7edd930a32a20886339551fdc179292e369608351` |
| M3 good.patch | `b4ddec2cd0dbb88b7fdf882454186fc53f4cce8908e60aba8a2b92ee28011ea8` |
| M1 defect M1-x0fa59e | `c82d81095af845c135be00841926c6bc895a651dc3f333ca32dab3911a9e6318` |
| M1 defect M1-x5554a6 | `d8db30c4e56876c8a38994f3be1b4ec53d8ffbbd85b9ce4c28fd08a98f78911a` |
| M1 defect M1-xbe043c | `1a97a7bb475b3a176bef73dfe342ba4ad5c7a5583b34716cc3af82b5ab4a51ab` |
| M2 defect M2-x0349aa | `58aa77873ccda4474ff79266d79b80ce76b22cb58101f0c9ecdd4d9711628dbe` |
| M2 defect M2-x3fb0d2 | `33bcb35c4e1a71dc29ef39d1a86535462f1253d30d837171cc04f69de5ab366a` |
| M2 defect M2-xe86146 | `9e3e99a52eb832190fc7e1883ce90ce05c3e16775c76287f6fb9febaba3fdedc` |
| M2 defect M2-x073568 | `9169eabcadf0c80969412ac66d78c13d1a3e1d917f68aee9bd8039be16c7cbf4` |
| M2 defect M2-x261a17 | `f51655dfe26869583f983f71f8a7f918c8d8c77070714b82fb3ecc07ece3ae9d` |
| M3 defect M3-xaa03f0 | `37ab540a8870f4b482530837303dab9401a6e011062382217cb65e662675a1a3` |
| M3 defect M3-xed6794 | `3bd454aa8fb4f9d88005dffee3742ce62d424f405b00af32d8541c005f236d17` |
| M3 defect M3-xf2343b | `c4881a058ee24c90b18538b0275217c88deb67143579db20da31e035d477bafe` |

## Deviations

- **B's appeal window.** See Arms: B's settle segment runs about 24h after its review.
- **Rubric severity and good patches (before the pilot).**
  - *What happened:* in the smoke runs, the A and A' delegators caught S1's planted defect, then rejected S1's good patch twice on a should finding (weak message assertions in its test). A scripted worker can't act on that, so both runs ended not-accepted. A prescreen with a Sonnet reviewer and the shared rubric approved S1's good patch but requested changes on all three M good patches, all on should findings, mostly test gaps.
  - *Why it matters:* under the rubric, should findings blocked approval, so most pilot runs in every arm would have stalled at the round cap whatever the arm. Rounds and accept-correctness would have measured the task set, not the arms.
  - *Change (decided by central before any pilot run):*
    - In rubric.md, only must findings block approval. Should findings become non-blocking notes the reviewer still lists.
    - The task writer strengthens the good patches' tests to clear the prescreen's should findings, rebuilds the defects on top and re-runs verify.sh.
    - Every good patch then has to pass the prescreen gate above.
  - *Override rule (central, pre-registered, every arm):* a delivery is acceptable when it has no must finding. Should findings are notes. Where a reviewer other than the delegator approves (the local reviewer in A', C's market review or council), the delegator follows the approval and may override it only by naming a must finding the reviewer missed (criterion, file and line, what is wrong). An override is logged per run (`override` in runs.jsonl) and reported per arm. In the smoke runs, the C1+spot and C3 delegators declined approved deliveries. C3 also cited open should findings, which this rule rules out.
  - *Follow-on (harness default, pre-registered):* planted defects are drawn from the task's must defects only. Under the revised rubric, accepting a should defect is the correct call, so it can't measure catching. Must defects per task: S1 3, S2 1, S3 1, M1 3, M2 5, M3 3, L1 3, L2 3 (to be re-read from the rebuilt manifests at the gate). Where k exceeds the must set, draws repeat with replacement, as logged.
  - The smoke-run data was not used for this beyond diagnosis.

### Pilot deviations

- **Exclusion, rule (a): demo-M1-k1-C1-r1.**
  - *Cause:* a harness error. The C loop's end check treated "next action: verdict on the work task, no review open" as the end of the loop. The market shows that state for about a minute after every resubmission, before the next round's review opens. The run's delegator was told the loop had finished, collected while review round 2 was still open, and stopped not-accepted.
  - Three other C runs (M1-C1+spot r1, M1-C3 r1, M2-C1+spot r2) received the same early signal. Their delegators collected, saw no settlement and waited, without ending. The harness cleared those signals, so they continue under the fixed check and are not excluded. They did spend delegator tokens (headline 2) on a wake they shouldn't have had. Each is flagged `early_wake` in runs.jsonl, with the wake segment's tokens measured separately (M1-C1+spot r1 139K input / $0.20, M1-C3 r1 47K / $0.08, M2-C1+spot r2 85K / $0.14). pilot.md reports the C arms with and without these runs, and never subtracts the wake cost without showing it.
  - *Fix:* the end check requires every work round to have a closed review, no revision requested after the latest review, and the state to hold on 4 consecutive ticks (about 2 minutes). The driver was restarted; in-flight runs were adopted after their running sessions finished their turn. Only the C end signal changed. Delivery, scoring, token measurement and grading did not, so A, A' and B runs are unaffected.
  - The run's record stays in runs.jsonl with phase `excluded` and the reason. Its market items were closed: workflow cancelled, round-2 review cancelled, work task rejected. It is re-run once as demo-M1-k1-C1-r1-rerun, with the same task and defect, in block 2.
- **Market run cap.** Task Market allows a project at most 5 workflow runs that are running or failed at once. All C strategies share project 80. One slot was held by a failed run from another workstream ("MILE7-TEMPO-1 attempt 2"), which I left alone. Another was held by the excluded run's failed workflow, which I cancelled. With up to 8 runs in flight, six C delegators had their dispatch refused (no payment taken) and waited for a signal the harness never sent. The fix:
  - C runs take one of 4 market slots before they start.
  - A C run with no dispatch after 4 minutes gets a "slot free, dispatch again" wake.
  - A run whose workflow ends failed has it cancelled on cleanup.
  The refused dispatch and the wake cost those delegators tokens (headline 2). They are flagged `harness_wake` in runs.jsonl, with those segments' tokens shown, and pilot.md reports C with and without them, as for `early_wake`. Wall-clock for those runs includes the wait and is flagged too.
- **Discarded start:** demo-M1-k1-A' r1's first attempt was discarded about a minute in. The driver was relaunched detached because the background command had a 2h limit. No record and no market items. Logged in `sweep/pilot-restarts.log`.

### Exploratory runs before the freeze

- **The multi-call C pilot is trimmed to its paired runs (coordinator, 2026-12-12).**
  - *What:* the exploratory multi-call C pilot (`C (multi-call verify)`) was planned at 18 runs: C and C+spot, 9 reps each. It is cut to reps 1–3 of both arms (6 runs), plus runs already finished when the cut was made.
    - Rep 4 of C+spot had finished, so it stays as an unpaired exploratory record.
    - Rep 4 of C and rep 5 of C were in flight and were stopped. Their workflow runs were cancelled, the review tasks cancelled and the deliveries rejected, with escrow refunded to the project. podio's rows are cancelled, and runs.jsonl keeps both with status `cancelled_by_design`.
    - The 9 runs still queued never started, so they have no record.
  - *Why:* multi-call is not a sweep arm. The only use of these runs is the multi-call vs one-call comparison against the accept-verb check, which runs the same tasks and defects (reps 1–3, M1–M3). That comparison needs only the pairs, and market run slots were the bottleneck.
- **Three market projects.** Central approved (3439) two more projects for the C strategies: 81 and 82, owned and funded by the same test wallet, 4 OUSD each.
  - Each C strategy has a copy per project (`<strategy>-p81`, `-p82`), identical except for the project.
  - The harness gives each C run a slot on the least-loaded project with fewer than 4 runs in flight. The count spans every driver process.
  - The accept-verb check and the multi-call pilot's remaining runs already use all three projects.

## Blocks after the pilot

Cells are grouped where they share mechanics. Each block is reported to central as kind `request`.

**Block 1: fix rounds.**
- k = 0–5 for A, A' and B; k = 0–2 for C1, C3 and C1+spot; the same k range for C-chain once it lands.
- Then k = 7 and 10 if results still move.
- Sizes S, M and L.
- Folded in:
  - statistician2-1 and 2 (the crossed design and the missing corner cells);
  - context2-2 (phase tags on every turn: no new mechanic);
  - statistician2-8 (moderator logging: no new mechanic);
  - context2-7 (podio output sizes are logged; fault injection is **new**, low);
  - adversary2-7 (run-only defects: they need defect patches of that class from the task author, **new task content**);
  - market2-8 (a cheap automated gate before paid review is a **new** driver step, low: run `check` on each submission and reject on failure).

**Block 1R: real workers (red-team items 4 and 3, skeptic2-5, adversary2-8, skeptic2-4).**
- Real LLM workers at S, M and L, 3+ reps each, all arms.
- Worker model Haiku / Sonnet / Opus, crossed with the reviewer model at S and M.
- Scripted and real results are reported separately.
- Worker-quality tiers (adversary2-8, skeptic2-4, market2-2) use scripted variants at three subtlety levels. They need **new task content**: graded variants from the task author.
- **New mechanic:** a real-worker driver role in the market (a worker session that claims, works and submits), medium.

**Block 2: submissions.**
- N = 1, 3, 5, 10 (and 20 if the wallets allow) at size M; arms B, C1 and C3, and A with N local subagents.
- market2-2 pools, reusing the tiers above.
- context2-4 (findings-return size: rubric variants, no new mechanic).

**Block 3: council variations and the adopted round-1 and round-2 cells.**
- Panel size 2/3/5/7/10. Panels larger than 3 use the floor-waived strategy `sweep-c3x` (decision 3324 (b), disclosed). The headline panels stay at 3 members with real records.
- Quorum, member models, identical vs specialised roles, lenient vs strict, one always-approve member, and a single reviewer per model.
- market2-4 (a scripted reject-bias reviewer: **new**, a scripted reviewer role, low).
- market2-6 (early quorum close: a scripted late third verdict, **new**, low).
- skeptic2-7 (fixed vs rotating panels across rounds; needs C-chain past 2).
- adversary2-3 (prompt injection through code comments, PR notes and collect: **new task content**, low).
- context2-5 (the trust ladder after approval: prompt variants, no new mechanic).
- skeptic2-2 (rubric leakage: a second rubric written blind to the defects by an agent that hasn't seen them, **new**, low).

**Block 4: delegator context and session shape.**
- skeptic2-1 (a pre-loaded delegator session: a fixed realistic preload before the task, **new**, low).
- skeptic2-3 (comprehension debt: a follow-up task in the same session after settle, **new** task content per size, medium).
- context2-6 (an injected worker delay of 1, 10 or 30 min, across cache TTL: **new** delay knob, low).
- context2-3 and skeptic2-6 (K parallel tasks in one session, and L split into subtasks: **new**, high: multi-task runs and a merge step).
- adversary2-1 and skeptic2-8 (spec clarity and who writes the spec, plus a spec-gaming worker: **new task content**, the raw user request and three spec versions, medium).
- market2-3 (reward level 0.001 / 0.01 / 0.1 on L with C1, plus a small real-worker check: no new mechanic. It needs more OUSD, still within the 20 OUSD stop).

## Design council (round 1)

- Five local subagents (skeptic, statistician, adversarial tester, market mechanics, context cost) proposed 40 variations.
- Each member voted on all 40; 3 of 5 votes adopts. 26 were adopted and 14 rejected. Proposals, votes and tally are in council/.

**Adopted** (all folded into the blocks above):
- **Method, every cell:**
  - stat-1: randomised, interleaved order;
  - ctx-1: per-turn usage;
  - skeptic-7: symmetric accounting;
  - adv-8: ground truth hidden, the same tool budget, and an independent grader;
  - ctx-8: compaction logged;
  - ctx-2: a null task per arm;
  - ctx-3: waiting style.
- **Validity:**
  - stat-4: the pilot;
  - stat-6: real workers, widened by red-team item 4;
  - stat-7: repeated reviews.
- **Arms and tasks:**
  - skeptic-1: A';
  - skeptic-5: a local-context task;
  - ctx-7: large diffs;
  - skeptic-3: exhausted loops.
- **Reviewer behaviour:**
  - adv-2: false rejections;
  - adv-1 and skeptic-2: missed defects;
  - adv-3: a lying PR description;
  - adv-7: always-approve;
  - skeptic-6: escalations.
- **Market mechanics:**
  - mkt-2: the floor at large panels;
  - mkt-1: quorum tie;
  - mkt-4: window expiry;
  - mkt-5: appeal;
  - ctx-4: collect size.

**Rejected:** adv-5, skeptic-8, adv-6, ctx-6, mkt-6, mkt-8 (raw data only), adv-4 (folded into skeptic-6), ctx-5, mkt-3, mkt-7, skeptic-4 (covered by ctx-2), stat-2 (covered by ctx-1), stat-5, stat-8.

## Design council (round 2)

Proposals, votes and tally are in council/r2-*.json. 27 were adopted, mapped to the blocks above.

| Item | Block | Mechanic |
|---|---|---|
| adversary2-1 | 4 | new task content |
| adversary2-3 | 3 | new task content |
| adversary2-7 | 1 | new task content |
| adversary2-8 | 1R | graded variants |
| context2-2 | 1 | none |
| context2-3 | 4 | new, high |
| context2-4 | 2 | none |
| context2-5 | 3 | none |
| context2-6 | 4 | new, low |
| context2-7 | 1 | fault injection new, low |
| market2-2 | 2, 1R | graded variants |
| market2-3 | 4 | none |
| market2-4 | 3 | new, low |
| market2-6 | 3 | new, low |
| market2-7 | C-chain | needs podio support |
| market2-8 | 1 | new, low |
| skeptic2-1 | 4 | new, low |
| skeptic2-2 | 3 | new, low |
| skeptic2-3 | 4 | new, medium |
| skeptic2-4 | 1R | graded variants |
| skeptic2-5 | 1R | real-worker role |
| skeptic2-6 | 4 | new, high |
| skeptic2-7 | 3 | needs C-chain |
| skeptic2-8 | 4 | new task content |
| statistician2-1 | analysis | none |
| statistician2-2 | 1 | none |
| statistician2-8 | 1 | none |

**Harness mechanics not yet built,** with estimates:
- the real-worker market role, about half a day;
- scripted reviewer roles (reject bias, late verdict, always-approve), about 2 hours;
- the automated gate, about 1 hour;
- fault and delay injection, about 2 hours;
- preload and follow-up turns, about 2 hours;
- multi-task and split runs, about 1 day.

New task content (graded variants, run-only defects, injection text, spec versions, follow-up tasks) comes from the demo app's task author.

## Red team (central)

| # | Point | What changed |
|---|---|---|
| 1 | C vs A' as a primary contrast | Added C/A' to the primary contrasts on H1 and H2, with the adds and costs reported. The headline was refined to requester-side (H1) and delegator-only (H2), with market-side tokens kept separate. |
| 2 | Equal rubric | `sweep/rubric.md` plus the acceptance criteria, injected into every judging role, with its hash logged per run. |
| 3 | C+spot-check arm | Arm C1+spot: one criterion drawn per run, checked by the delegator, and its context counted on H1. |
| 4 | Real workers | Block 1R: S, M and L, 3+ reps, scripted and real reported separately. H1 for A and A' comes from these cells. |
| 5 | Quality-adjusted context | Context per correct accepted deliverable. A missed must-defect is a failure. |
| 6 | Cache accounting | Uncached input, cache reads and 5m/1h writes are logged separately, plus a list-price total. The headlines are peak context and uncached input. |
| 7 | Grader | Fable 5.2, with the all-Claude caveat stated plainly. |
| 8 | Wait cost | Waiting and polling tokens and wall-clock are logged per run, in every arm. |
| 9 | Publish every run | Every run, failures included, goes into runs.jsonl and the public demo repo. The exclusion rule above is fixed before the pilot. |
| 10 | Testnet economics | Added to Known limits. |

**Effect on ETAs:** about +30% runs from C1+spot and Block 1R, and about +10% tokens per run from grading and the larger rubric (see ETAs).

## Stopping rule (3327)

Stop when (a) the design council, re-run on all the data, proposes nothing worth running, and (b) every key cell has its fixed rep count.

## ETAs (after the pilot)

The pilot (pilot.md) set the rep count at **9 per cell**, driven by C1/A' on delegator total input; peak alone needs 6. C runs are the bottleneck: about 13 min each, and Task Market allows a project 5 runs running or failed at once, so 4 are usable. That comes to about 18 C runs per hour. Model cost averaged about $0.53 per M run.

| Block | Runs at 9 reps | Wall-clock | Model spend |
|---|---|---|---|
| Pilot (done) | 48 + 1 re-run | about 1.5 h of runs, plus 24h for B's settle tail | $25.73 |
| 1 | about 650 | about 1.5 days, plus B's 24h tail | about $450 |
| 1R | about 220 | about 1.5 days | about $330 |
| 2 | about 180 | about 1 day | about $180 |
| 3 | about 360 | about 2 days | about $550 |
| 4 | about 270 | about 1.5 days, after about 2 days of harness work | about $230 |

- **Total:** about 1,700 runs, about 7.5 days of wall-clock and about $1,750 of model spend. This needs central's OK.
- Two more market projects for the C strategies would cut about 2 days.

## Known limits

- **Testnet economics (red-team item 10).** All worker and reviewer wallets are ours, so incentives and collusion are untested. adv-7 tests behaviour only.
- **Scripted workers spend 0 tokens.** H1 for A and A' comes from the real-worker cells.
- **Only 3 reviewer wallets have a real track record above the floor.** Panels larger than 3 run floor-waived, disclosed.
- **C stops at 2 fixes** until C-chain lands.
- **B's payout waits out a 24h appeal window** that podio can't set.
- **The planter, reviewers and grader are all Claude.**
- **One codebase**, a TypeScript fixture app.

## Next

**A real-money trial with outside agents.** It is the only way to show the real-world cost: whether actual market prices land below X, and whether independent agents' incentives hold. This sweep claims nothing about it.
