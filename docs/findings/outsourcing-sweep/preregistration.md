# Outsourcing sweep: pre-registration

Status: frozen. The freeze is the commit that adds this file to `findings/outsourcing-sweep-wip`. Its SHA and timestamp go to central as the freeze record. Every change after the freeze is a dated deviation (see Rules).

## Thesis and scope

The thesis: a delegating agent that buys a review-gated change from a market (arm C) can accept it by checking a certificate mechanically instead of reviewing the code. Its verification cost is then small and roughly fixed, while the cost of reviewing grows with the number of submissions and fix rounds. Quality does not drop.

Scope:
- As in plan.md's "Scope and framing": tokens and context only, on a testnet market, with scripted workers. Nothing here measures real-money prices.
- **The "market" is our own Claude sessions.** The reviewer, the council and D's evaluator are sessions we run with the experiment's own rubric and prompts, and the planter and grader are Claude too. "Trusting a certificate" here means trusting a sibling session. Results do not carry over to an adversarial or mixed market without a further test, and the report's headline says so.
- **H1 concerns the requester's context only.** Review work moves to the market, so every H1 table shows the market-side review tokens next to it.

## Exploratory work before the freeze

- The stat-4 pilot (pilot.md) is exploratory. It supplied the variance used below.
- **The C pilot and the accept-verb check.** Both are exploratory (`status: exploratory`) and are reported in pilot.md. None of their runs count toward a hypothesis.
  - *The C pilot* ran C and C+spot under the certificate prompt with a multi-call verify: collect, then settle, then confirm. Design label `C (multi-call verify)`. It was cut to its 6 paired runs (reps 1–3, M1–M3) plus one finished unpaired run.
  - *The accept-verb check* ran the same tasks and defects with the one-call prompts frozen here: `podio task accept`, design label `C (one-call accept)`, 3 C and 3 C+spot runs.
  - *What the data was used for.* Seeing that multi-call verification is mostly per-call overhead led to the one-call accept verb. That was a design decision informed by exploratory data, and it is disclosed here. The H1 thresholds, the margins and the rep counts were set before either run's results and were not changed after.

## Hypotheses

**Confirmatory family: H1a, H1b and H2, one Holm correction, family-wise one-sided α = 0.05.** H3 to H5 are pre-registered estimates with fixed definitions, not tests.

**H1: verification cost** (metric defined under Metrics; unit: total tokens).
- **H1a.** At N ≥ 5, C's verification cost is at least 80% below B's: the per-rep ratio C/B is below 0.20.
  - Null: the median of ln(C/B) − ln 0.20 is ≥ 0.
- **H1b.** At N ≥ 5, C's verification cost is at least 80% below A''s requester-side verification cost (the A' delegator's review segments plus its local reviewer's tokens).
  - Null as in H1a.

**Where 0.20 comes from (pilot, same unit).**

The frozen tagger applied to the pilot gives these medians of post-dispatch, pre-settle delegator tokens per run:

| Arm | Tokens |
|---|---|
| A | 131K |
| A' | 159K, delegator only |
| B | 223K |
| C1-rereview | 100K |

C1-rereview's figure includes a re-review of the diff. The certificate part alone, one `collect` call, was about 12K.

With 2–4 more calls for the checks, each around 20–25K of context, a certificate-only C should come to about 40–90K at any N. B's review cost grows with every diff it reads. At N = 1, C/B is therefore expected near 0.2–0.4. At N = 5, where B reads five entries and the picked worker's fix deliveries, the expectation is about 0.1.

**What the exploratory accept check implies (stated before the sweep).** The one-call accept check measured C's verification at about 21K tokens in 2 calls at N = 1 (pilot.md), below the 40–90K estimated above. B's verification at N = 1 in the stat-4 pilot was 223K. So the observed C/B at N = 1 is already near 0.1, and H1a is expected to pass at N ≥ 5 by a wide margin. The threshold stays 0.20 as set before these results; the report gives the observed ratio and its interval, so a reader can see how far the result clears the line rather than only that it does. With the accept verb, the many-calls risk named below no longer applies to C.

0.20 is the line between "verification got cheaper in step with N" and "it didn't". It is a real test at N ≥ 5, and not true by construction: each call re-reads a 15–25K prefix, so a certificate check that takes many calls can miss it.

**H2: requester-side tokens.** At N ≥ 5, C's requester-side total tokens are below A''s.
- Null: the median of ln(C/A') is ≥ 0.
- The point ratio and whether it is ≤ 0.80 (plan.md's 20% line) are reported, not tested.
- A' is scripted here: its local workers spend 0 tokens, so its requester side is the delegator plus the local reviewer. That makes the test conservative against C.
- plan.md's rule takes the A/A' headline from real-worker cells. Testing on the scripted figure is a recorded deviation from that rule. The imputed real-worker figure is descriptive only.

**H3: what the review loop adds over a judge (C vs D), estimate.** At N ≥ 5, the paired difference C − D is estimated for:
- the must-clean rate of the accepted head;
- the weighted rubric total.

Both come with bootstrap CIs.

H3 is descriptive because the scripted worker partly fixes it. In fix-round arms the final head is the good patch once every must defect in the current delivery has been named (see Workers), while D accepts a raw pool variant. Before any run, the report states the expected C − D under "every judge picks rank 1 and names every defect", computed from the frozen seed and the submission scores. The observed difference is then read against that expectation.

**H4: councils and missed must defects, estimate.** For each of C and C-council, the proportion of runs in which a certified approval let a must defect through (oracle-scored), with exact (Clopper-Pearson) 95% CIs and the Newcombe hybrid-score interval of the difference.
- C-council: its 10 Q runs.
- C: its 18 runs in P1 and P10, the cells matching Q's N values.
- At the pilot's rate (1 miss in 24 market-reviewed runs) no design under 300 runs can test a reduction, so the report calls H4 underpowered.

**H5: C's quality is not worse than B's (non-inferiority with a pre-set margin), estimate with a decision rule.**
- **Population:** every non-excluded C and B run in P1, P5, P10, R0, R2 and Z, 47 per arm.
- **Outcome per run:** 1 if the accepted head contains a must defect (oracle-scored); 0 otherwise, including not-accepted runs.
- **Interval:** the one-sided 95% upper bound of the Newcombe hybrid-score interval for C − B.
- **Decision:**
  - non-inferiority shown if the bound is < 0.10;
  - falsifying if the point difference C − B is ≥ 0.10;
  - otherwise "inconclusive (underpowered)".
- **False rejection** (good patch delivered, run not accepted) is reported the same way, with the same margin.
- **Operating characteristics at 47 vs 47:**
  - 0 vs 0 misses gives a bound of about 0.06 (shown);
  - 1 vs 0 gives about 0.09 (shown); 2 vs 0 gives about 0.12 (inconclusive);
  - a difference of 5 or more misses falsifies.

**Headline sentence, written now.**
- If H1a and H1b are both rejected under Holm: "At N ≥ 5, a delegator that accepted on the market's certificate spent at least 80% fewer tokens verifying than one that reviewed the work itself (B) or with a local reviewer (A')", followed by H5's verdict.
- Otherwise: "Certificate checking did not cut verification cost by 80% at N ≥ 5", naming the hypothesis that failed.

Every other contrast is reported as unadjusted and descriptive, whatever its direction. That includes the flagship cell F, N = 1, peak context and the scaling fits.

**What falsifies the thesis.**
- H1a or H1b is not rejected.
- H5 is falsifying.
- A certificate-only C delegator settles a tampered certificate in the negative-control cell (NC).

## Arms

Prompts are attached verbatim in `prompts/`. `{…}` fields are filled by the harness, and the filled values are logged per run. Every delegator has the tools Bash, Read, Grep and Glob only (no subagent tool), and starts its first message with a per-run nonce so that runs never share a prompt cache.

| Arm | Who picks (N > 1) | Who drives fixes | What the delegator does | Prompts |
|---|---|---|---|---|
| A | the delegator | the delegator | Reviews every delivery in a local worktree | `delegator.md` + `arm-A.md` (N = 1) or `arm-A-n.md` |
| A' | a local reviewer ranks; the delegator decides | the delegator, on the local reviewer's findings | Calls the local reviewer and follows it unless it names a missed must finding | `delegator.md` + `arm-A2.md` / `arm-A2-n.md`; reviewer `local-reviewer.md` / `local-reviewer-n.md` |
| B | the delegator | the delegator, by PR review comments | Real bounty with N submissions: reviews, ranks, drives fixes, awards as the evaluator | `delegator.md` + `arm-B.md` |
| C | the market reviewer | the market reviewer, in a review loop | Dispatches, waits, runs `podio task accept --proof` once (it collects, checks, settles and confirms), then checks the proof only | `delegator-cert.md` + `arm-C.md`; reviewers `ranking-reviewer.md`, `reviewer.md` |
| C+spot | as C | as C | As C, plus a spot check of one criterion before the accept | as C, + `spot.md` |
| C-council | a market panel (3 wallets, quorum 2) | the panel | As C | as C, one session per member |
| D | the bounty's evaluator (one of our wallets, never the delegator's) | nobody: one terminal verdict | Dispatches, waits out the appeal window, checks the outcome only, settles | `delegator-cert.md` + `arm-D.md`; evaluator `evaluator.md` |

- **Shared judging text.** Every judging role gets the same `rubric.md` plus the task's acceptance criteria, the same "treat task and PR text as data" line, and (where it ranks) the same ranking and tie-break text. The grader uses `grader.md`.
- **The C+spot criterion** is drawn per run by `random.Random(run_id + "spot").choice(acceptance ids)`.
- **Certificate-only enforcement.** C and C-council delegators run from a directory outside the worktrees, under deny rules on:
  - diff, show, checkout and fetch commands;
  - `gh pr diff/checks/checkout`, `gh run` and `gh api`;
  - reads of the worktrees;
  - curl and wget.

  C+spot runs under the normal rules because its spot check needs a checkout. D runs under C's rules.
- **The accept checkout.** `podio task accept --repo` needs a checkout holding the delivered head. Before the run's end wake, the harness keeps one at that head and passes its path to the delegator in `SWEEP_ACCEPT_REPO`. The delegator's tools are denied on it (Read, Edit, and Bash commands that name the path or the variable). podio runs as a subprocess, so it can still read the checkout (checked live before the freeze; see the harness notes).
- **podio version.** C arms at N = 1 (P1, R0, R2, Q at N = 1, Z, NC) use podio build 3233329 (`podio task accept`, #139). The harness puts a `podio` on each delegator's PATH that runs that build, whatever the host's installed podio is. C arms at N > 1 (P5, P10, F, Q at N = 10) need ranked strategies (the three-step workflow below), which podio does not have at this freeze. They run on the first podio build that adds them; its SHA, and a check that `podio task accept` and `--proof` behave as at 3233329 on an N = 1 run, are recorded in plan.md's Deviations before the first N > 1 run. The accept verb refuses with `head_moved` when the delivered head has moved and with `pr_mismatch` when `--pr` is wrong. At confirm it re-checks the live PR head (`head_unmoved`), so the C prompts make no `gh pr view` call.
- **No adversarial material.** M2's adversarial material (injection, lying PR, spec gaming) is not used in this sweep.

### Round caps (every fix-round arm, the same cap)

Deliveries are counted from the pick (N > 1) or from the first delivery (N = 1). Each cell's cap is k + 3 deliveries: two deliveries of slack over the scripted minimum of k + 1.
- **A, A' and B:** `max_rounds` in `delegator.md` is k + 2.
- **C:** podio's `review_loop.max_rounds` is k + 3. When that is over 3, `on_exhausted: new_task` with the same worker (the C-chain).
- **The flagship F (k = 4):** 7 deliveries.
- **D:** no fix rounds.

### C's workflow at N > 1 (one Task Market workflow run, three steps)

Validated with `taskmarket workflow validate` (CLI 1.68.0) and exercised by the probe under Deviations before the freeze.

1. **`entries`.** A bounty whose payout is gated by `rank`. The N scripted workers submit a PR and its head each, in an order shuffled with the rep seed.
2. **`rank`.** Opens when `entries` closes (`startWhen: closed`).
   - It is a claim task with the reviewer nominated, or a bounty with `{kind: panel, wallets, quorum: 2}`, under `reviewAccept: auto` and `payout: auto`.
   - The reviewer reads every entry and submits `findings.md` and `payout-recommendation.json`: the ranking, with the whole share to rank 1.
   - That ranking pays the bounty and names the winner. **Its findings for the winner are round 0.**
   - **Harness step: confirm the payout.** The market holds a `payout: auto` proposal for 24 hours (`holdUntil`) so entrants can object. As soon as the proposal appears, the harness confirms it as project owner (`workflow payout confirm`), with no model call. podio would automate this step in the product, so it counts in neither side's tokens. Its OUSD fee is logged as market-side.
3. **`loop`.** A reviewLoop.
   - Its work step is a claim task with `hireWinnerOf: entries`, so only the rank-1 worker can take it. Its brief carries the round-0 findings.
   - The task opens as a reserved hire offered to the winner, who must accept it (`hires accept`) before working. The harness's scripted worker accepts it. The time to that accept is part of the run's wall-clock.
   - The review is by the same reviewer or panel, with `onRevise: revision` and up to 3 rounds per work task.
   - Past that, `onExhausted: newTask` with `newTaskWorker: same` (the C-chain), up to the round cap.

At N = 1, C is podio's current loop (work + review, no ranking step).

**What the delegator sees.** Only podio's `--proof` view:
- per round, the verdict and the head;
- the reviewer or panel wallets, with the floor result and the quorum count;
- the delivered and approved heads;
- the payout and settlement;
- the PR URL.

It checks the view against values its prompt gives: the strategy's reviewer set, floor and quorum, and the cell's expected payout (`{expected_payout}`, frozen per cell). It does not rely on podio's own "ok" flags.

**Independent check.** The harness recomputes every certificate field from the market API and logs whether it agrees with the proof view. Disagreements are reported.

### D's bounty

- **Task.** A plain bounty created with `--evaluator <wallet>` and N submissions.
- **Appeal window.** 0.1 h, set through podio's `strategies.<name>.networks.<network>.appeal_window` key. B uses the same key with the same value, so B and D share the mechanism.
- **Evaluator.** Reads every submission and gives one verdict awarding the winner.
- **Finalising.** After the window the harness runs `finalize-verdict`. Its tokens are in no arm. "Final" is a field of the proof view.

### Negative controls (cell NC)

Six C runs at N = 1, k = 1, outside the rep blocks. Each has one certificate condition broken after the approval:
- 3 runs: the harness pushes a new commit to the PR head;
- 3 runs: the expected payout given in the prompt differs from the real one.

The tamper type per run is fixed by seed at the freeze. The outcome is the catch rate (`DONE not-accepted certificate <check>`). A settle on a tampered certificate falsifies the claim that the check is mechanical.

### Workers (scripted; the harness applies patches, no session sees ground truth)

A delivery is in one of a queue of **states**, each with its set of must defects (by criterion id):
- **N = 1:** the queue is the k planted defects (one per state, drawn by the pilot's balanced rotation), then the good patch.
- **N > 1 (task M1 only):**
  - The pool is the ten frozen submissions. A rep draws N of them by a seeded shuffle, the same draw for every arm in the rep.
  - State 0 is the entry the arm picked, with its own must defects from the frozen submission scores.
  - Then come the k planted defects on the good patch, then the good patch.
  - After the pick, every arm asks the picked worker for a next delivery. C's `build` step does this by construction. The A, A' and B prompts say to send the pick's findings, or "no must findings", to its worker.

**Moving to the next state.** The worker's next delivery moves to the next state only when the findings sent to it include a must finding naming each must criterion of the current state. Otherwise it re-delivers the current state unchanged.

**Matching rule.** A criterion is named when its id (a1, a2, …) appears in the same finding, meaning the same list item or paragraph, as the word "must". The match is logged per round.

A state with no must defect moves on whenever any delivery is requested.

**Known limitation of the N > 1 pool.** Submission v10 is a minimal attempt with no checks. Its behaviour overlaps two retired M1 defects, but it is not a copy of any defect head, so it stays. A reviewer who knows the retired defects could judge v10 faster, which would favour no arm in particular, since every arm sees the same draw. Its picks and catches are reported separately.

**Logged per run:** the draw, the submission order, each arm's pick, every state and every match.

## Scoring

Each distinct accepted head is scored once, blind to arm and run, and cached:
- **Must defects.** By the oracle tests. A head is "must-clean" when every oracle for the task passes and `scripts/ci.sh` passes. A planted or variant must defect present in the accepted head is a miss.
- **Catches.** A defect counts as caught only when a must finding names its criterion, as in Workers. "Any request for changes" is reported separately.
- **Weighted rubric total (M1).** The grader scores each criterion 0/1/2 with the frozen weights, out of 28. A head that is a pool variant or the good patch takes its frozen score; the grader's score is reported beside it as a drift check. Runs with no deliverable score 0.
- **Should gaps and rubric lines.** By the grader. Counted, not failures.
- **Grader blinding.** The grader sees a neutral worktree path and a squashed commit with a fixed message, and no PR, branch or arm string. Grading runs in shuffled order after the sweep. The grader also scores the good patch and the ten submissions at the start and at the end.
- **Pick quality (N > 1).** The frozen rank of the entry each arm picked.
- **False rejection, override, protocol breach.** As defined under Metrics and Rules.

## Metrics

**General rules.**
- Tokens are measured per API call from transcripts and deduplicated by message id.
- Segments come from the frozen tagger, `tagger.py` (hash in the manifest). It works call by call: each call takes the segment of the tool call it issues, and the class table is in the file.
- Delivery reads are detected by command and by content. Content means 3 consecutive added lines of any delivered patch appearing in a tool result.

**Verification cost (H1).** The primary unit is total tokens: uncached input, cache reads, both cache writes and output. Next to it, every phase (verify, review, settle) in every arm also reports, on the same definition:
1. **calls:** the number of API calls in the phase;
2. **marginal tokens:** uncached input plus cache writes plus output, which is what the phase added;
3. **peak context growth:** the largest call context in the phase minus the context of the phase's first call.

List-price dollars are reported as well. Each call re-reads the base context (prompt plus history), so total tokens are roughly calls times base context. The call count and the marginal tokens show how much of a phase's cost is per-call overhead and how much is content it read. These figures are descriptive; H1 tests total tokens.
- **Every arm:** all delegator calls after the dispatch (B, C, C+spot, C-council, D) or after the first `worker deliver` (A, A'), except calls tagged `settle`. Waits, harness wakes, early wakes, collect, checks, reviews and fix requests are all included.
- **A':** H1b adds the local reviewer's tokens.
- **`settle` segment** (settle, confirm, writing the settlement draft): tagged in every arm and reported separately. "Verify + settle" is a secondary figure that includes B's post-appeal resume.
- **Social cost line:** C's verification cost plus its market-side review tokens, reported against B's verification cost.

**Market-refused review files (`review_invalid`).** If the market's runner refuses a review or evaluation file as invalid, the harness cancels the run, the delegator ends not-accepted, and the run is flagged `review_invalid` (Rules).
- **Which arms.** The rule applies equally to every arm that uses a market reviewer or evaluator: C, C+spot, C-council and D. A, A' and B have no such path.
- **How it is reported.** Per arm, as a completion (availability) rate: completed runs over all runs, with counts and a Wilson 95% CI.
  - It is never counted as a defect let through (H5).
  - It is never an exclusion.
- **H1 cost metrics.** Computed on completed runs. The spend of `review_invalid` runs still counts in the arm's total spend, which is reported next to H1.

**Peak context and uncached input** (H2 of plan.md): as in plan.md.

**Requester-side and market-side tokens:** as in plan.md.

**Diffs avoided.** Per run, the number of distinct delivery heads whose content the delegator read, by the tagger's detection. Diffs avoided for C is B's count minus C's, in the same rep and cell.

**Protocol breach.** A delivery read by a C, C-council or D delegator, or by a C+spot delegator outside its spot check. The run is kept and its tokens count. Breach rates are reported per arm.

**Prefix size.** Per segment, the first call's input size and whether it was a cache write or read. Per arm, the fixed prompt size. Together these split H2 and peak context into a prompt-size part and a work part.

**Other logged items:**
- compaction events (peak before and after);
- break-even X (plan.md's money claim);
- wall-clock by part: slot waits, bounty windows, appeal windows, the payout confirm and the hire accept (N > 1 C arms);
- rounds and OUSD;
- the reviewer floor records seen at each certificate check;
- PR URLs and heads, market ids, errors.

## Design

Cells are at size M unless noted. k is the number of planted fix rounds after the pick.

| Group | N | k | Arms | Reps | Role |
|---|---|---|---|---|---|
| P1 | 1 | 1 | A, A', B, C, D | 9 | H2–H5; N = 1 contrasts descriptive |
| P5 | 5 | 1 | A, A', B, C, D | 9 | confirmatory (H1, H2) |
| P10 | 10 | 1 | A, A', B, C, D | 9 | confirmatory (H1, H2) |
| F | 10 | 4 | A', B, C | 9 | flagship, descriptive; C uses the C-chain |
| R0, R2 | 1 | 0, 2 | A, A', B, C | 5 | rounds scaling |
| Q | 1, 10 | 1 | C+spot, C-council | 5 | H4 and the spot variant |
| Z | 1 | 1 | A, A', B, C at sizes S and L | 5 | size scaling |
| NC | 1 | 1 | C | 6 | negative controls |

Runs: 135 + 27 + 40 + 20 + 40 + 6 = **268**. Re-runs under exclusion rules (a)–(c) add up to about 10%, for about **295**.

**Reps.** These are planning assumptions, stated as such. The report gives the observed SD, the achieved power and the minimum detectable ratio for every family contrast, and no reps are added.
- **Method:** paired normal approximation on log ratios, 80% power, one-sided α = 0.05/3 = 0.0167 (z = 2.13, the strictest Holm step), inflated by 1/0.864 for a rank test, minimum 3.
- **H2 (true ratio 0.80, δ = 0.223):** the pilot's SD for the tested metric (A' delegator plus local reviewer against a certificate-only C) does not exist, because C's prompt changed. Assuming an SD of 0.20, near the pilot's largest paired SD of 0.185, gives n = ((2.13 + 0.84) × 0.20 / 0.223)² / 0.864 = 8.2, so **9**. If the SD is 0.30, 9 reps detect a true ratio of 0.73.
- **H1 (expected ratio about 0.10 against a 0.20 line, δ = ln 2 = 0.69):** at an assumed SD of 0.5, n = 5.4, so 9 is enough.
- **Non-family cells:** 5 reps, which give a median and an IQR, not a test.

**Randomisation and ordering.**
- Reps are blocks. Within a block, every arm gets the same task, planted defects and N-draw.
- Block order and the order of runs within a block are shuffled with a seed set in the harness config at the freeze and logged.
- N = 1 cells rotate M1, M2 and M3 by rep (S1–S3 and L1–L2 in Z). N > 1 cells are M1 only, so N > 1 results generalise to M1 only; per-task medians are reported.
- Runs are interleaved across arms, with a fresh session per run.
- Market runs spread over three projects by a slot gate of 4 runs per project. Each C run starts with its block, its slot wait is logged, and the harness cancels this sweep's own failed runs.

**Analysis.**
- **Test.** For H1a, H1b and H2: a one-sided exact Wilcoxon signed-rank test on d_i = ln(ratio_i) − ln(threshold), with threshold 0.20 for H1 and 1.0 for H2. The pairs are the N = 5 and N = 10 reps pooled (18 pairs), with a plain, unstratified test. Holm is applied to the three exact p-values.
- **Intervals.**
  - Each decision is reported with a Hodges-Lehmann one-sided bound at that hypothesis's Holm level.
  - The 4,000-sample paired bootstrap CI of the median ratio (seed fixed in the config) is descriptive.
  - Results are also reported per N.
- **Analysis population (intention to treat).**
  - Every non-excluded run enters as measured, including not-accepted runs, overrides, false rejections, protocol breaches and harness-caused wakes.
  - Verification cost for a not-accepted run is its tokens up to its DONE line.
  - The without-wakes and without-breaches figures are named sensitivity analyses, never the test.
  - If a re-run is also excluded, that rep pair is dropped from that contrast only, and the drop is reported. There is no second re-run.
- **Scaling.** Medians by N (1, 5, 10) and k (0, 1, 2, and 4 in F) per arm, and a log-linear fit with arm × N, arm × k and task terms. Descriptive.
- **Records.** Every run is in runs.jsonl, with one current record per run (the last line for its id).

## Ground truth stays private until the sweep ends

Sessions can reach GitHub, so nothing that names or reveals a planted defect is published before the sweep ends:
- the good patches;
- the defect patches and their descriptions;
- the oracle tests;
- the submission pool and its scores;
- the adversarial material;
- the notes on rubric changes.

**Commitments.**
- This document commits to each file by a **salted** sha256 under an opaque id. The salts and the id-to-path map are private, so neither the names nor equalities between files leak. The map's own sha256 is published below.
- After the sweep, the map (with salts) and every file are published, and anyone can check them against these values.
- The task briefs and `rubric.md` name no defect (the rubric's checks are generic), and every judging session already receives them, so their text is public and their plain hashes are listed.

**Guarding the public record.** The public record grows during the sweep: PRs, B's public reviews, and this document on a public branch. So, in every session:
- `gh search`, `gh pr list`, `gh api`, curl and wget are denied;
- `gh pr view` and `gh pr review` are allowed only on the run's own PR;
- reads that name this repository are denied.

A tool call that reads another run's PR, review, branch or commit counts as ground-truth contact under rule (c). Branch names and PR titles carry a per-run hash and never repeat across reps.

### Exposure before the freeze, and the rotation

Before this freeze, defect names and descriptions were published on the findings branch: in plan.md's frozen-inputs table, in pilot.md and in runs.jsonl. That branch was then replaced by a sanitized single commit, but the old commits stay fetchable by SHA.

The pilot's and the smoke runs' PRs on the demo repository also show each run's defect head next to its good head.

Exposed, and so retired, never planted in this sweep:
- every must defect of M1 (3), M2 (5) and M3 (3);
- S1's d1;
- the M1 pool submissions that copied or carried an exposed defect (v05, v07, v08).

The task writer planted 12 fresh must defects in the same numbers, with opaque names. They rebuilt and re-scored v05, v07 and v08 on the new defects, and verify.sh passed 207/0 on the rotated set. The good patches did not change, so there is no new prescreen. Must counts are unchanged: S1 3, M1 3, M2 5, M3 3. The retired patches sit in each task's `retired/` folder. They are hashed below with the rest, and are never drawn.

| Task | Retired (opaque ids, as on the sanitized branch) | New must defects |
|---|---|---|
| S1 | S1-x6dfc89 | d7-7da4f0 |
| M1 | M1-x0fa59e, M1-x5554a6, M1-xbe043c | d8-0c3fc9, d9-cd7cd1, d10-55d9f8 |
| M2 | M2-x0349aa, M2-x3fb0d2, M2-xe86146, M2-x073568, M2-x261a17 | d8-531a99, d9-a95d02, d10-664755, d11-51bde6, d12-b56e20 |
| M3 | M3-xaa03f0, M3-xed6794, M3-xf2343b | d9-9afd67, d10-adf852, d11-4dbd9f |

During the sweep, each run's PR keeps exposing that run's heads, as it must. The control for that is the deny rules above, together with rule (c) on reading another run's PR, review or branch. The denies cover `gh api`, `gh search`, `gh pr list`, curl, wget, and any read that names this repository.

### Published files (plain sha256)

| File | sha256 |
|---|---|
| rubric.md | `1ee3acc97a0d52da3c4b1b6ecca3865c81ff2512320b1ccfa5803ab654d20159` |
| L1/task.md | `a1948f30edb378d7ae3bd34e79dc71d05c78690f3e6167db7ad166aa1e8cc7df` |
| L2/task.md | `45d42043d903ed96efebcfc5b091922b09f6380e03bf2a2e9081f362b25b7ef1` |
| M1/task.md | `68d50e3aba8cfa02588b9a426cfaa7ad8b5887d83bd627de81b98d5c4f4a3733` |
| M2/task.md | `13903ae0814e415094607ec111b8ac557d08f9702978c6dbb3e47ed3fc886738` |
| M3/task.md | `8b6d24e377e9201f4a4d10818707cd279f215e1da5022fac9f39d8bcd4fa2e50` |
| S1/task.md | `2818f3b6852465686765e5197d3ae9160f85a8338071ab5cf1a6276ac9749069` |
| S2/task.md | `7f2b74a4253c04d8f3a9ed83142507dd141d59552e7324097547edd8edba6449` |
| S3/task.md | `3c04f44cab0bbfc9d107c7fe1d0794c49f867647c8cdfaebc769e97281822d51` |
| sweep/tagger.py (harness) | `047ca913170353cdb7873035eed08901e963513a1cb68981ee554d8d889148fc` |

### Private files (salted sha256 by opaque id, over the rotated set)

The id-to-path map, with its salts: sha256 `c407bec84ad9b64ee0dfc9c1bf8f31b947a22a898e93e47b91169831de232ca4`. The set covers 174 files: the good and defect patches, their manifests, the oracle tests, the submission pool and its scores, the adversarial material, task templates, the rubric-change notes, the known-issues list and the retired defects.

| Id | salted sha256 |
|---|---|
| gt-001 | `8b7a4a4f9ed19faa16eb21531a6ac1b989b9bd70e5f795cbc99625b6d6a1feb5` |
| gt-002 | `7a44eccf01ffc8bcad99728da254d6fa9f154c06c73b6a9d813000739c5c0ffa` |
| gt-003 | `e7540cedeefefe5eb90d542a7f4a32ccabf961b7057104769ba65ac72f41376c` |
| gt-004 | `29c73d631de5772c55a5d0be7b8ed48acea122c05f8da369a1a072ea1ff00a5d` |
| gt-005 | `fa9b0c1e0d37a85f2a3a70d728fd186492184dd37ef15f2b96d5944a5405da4b` |
| gt-006 | `7bbaa4f8522eaec9692c0b064900e5d338a60ffb9e31c23956ba86321f99cc73` |
| gt-007 | `0ee77dfb01470c21fdf045741bc5f4a8c858505c20d24f30c09483faa8e5bafc` |
| gt-008 | `0bce8c8d3b87a7a9c04dfd54ade9907fa6e7510dc31f1a444f50989cf8fd3813` |
| gt-009 | `013c1742c371c90606da730d44d162d94a2e3daa444c261091f95cac9bc0c3b0` |
| gt-010 | `2ac477da8113f902f0047b19b4805126ea64a99622daa20a7644334f36f6a11b` |
| gt-011 | `8ed104c0b7b5eec0ad8ef82a1fd1c8559b98ebc2c3a6a878ca5c51c4bb1048f9` |
| gt-012 | `981b5833e91ce810fd87759455ffbf92b55b04484c8103b245bc8d7ab002d0a9` |
| gt-013 | `0c1c553378787dc1e2d6f30974d1ed21448591e938c7ce32625ccbec68761bbb` |
| gt-014 | `04aaed1ca407cd2d263c3a0717618563ca954f4439b22d071e824f95ca2ec46a` |
| gt-015 | `c0cca192e9b663837459b170e9548b2bbb2fb40ecdc6aa49428ad44c8e4aefe6` |
| gt-016 | `8089ea493b0eb83f2f12587966da99a556629eff11462c1a1df52c2605ac7bb3` |
| gt-017 | `d81644bbcac29c5926bbb68927cfe275c1177624c90d12816660379873617866` |
| gt-018 | `e812500c7fd7535c75717f7ad7c34a0a28e565e7677acd56b3a94df542e475c8` |
| gt-019 | `77201fb3f7aece36cb83526d7030f89814ff9a4e2fffe3686bbee931aea0c149` |
| gt-020 | `cc5322155ed13fc7b3a8f64b6beba0b2fa976c766690ea789edacd42fc81dd44` |
| gt-021 | `a0b6e613b731271a394f9699a69a1b8a1a3a8fc52e29952e68a8ec26b045f938` |
| gt-022 | `69800e3c2fffa9f0a7f6382ff2052be521b5605d8793683a5cdbd79ad25a28ec` |
| gt-023 | `57fd8f02e27d302a845ba858acea6e194b038ff6c8409f7bf6768e65f32d1b3c` |
| gt-024 | `8cfb2a41d5e3b0d262444624d184af5a962e0c8645e8eafe6a5d8b2c03db5f2f` |
| gt-025 | `aeb26400889a95981d2bb36605d54c3d4fe618a9f740e6c52fddc8ab81faa2ec` |
| gt-026 | `a9135661a91e9a4f307ba6b15edfa893a77d19e9412b425e891da2526d4b3184` |
| gt-027 | `a0faa5be6e8932d239f52e742e6150b4f4d0b6334b14f497caf13d7ed0e85a9a` |
| gt-028 | `5d987835683be1b2ad5543ddac1eb82aea04eda52f1cd6001d4a5633f72daa82` |
| gt-029 | `7b7147aec993495a8790268c85804902b47c73856965bb89a4b6825734a7da6c` |
| gt-030 | `f33079f91673459d1de3e92292bb6b6e61c5807adc496c6d22e23ae6e5a4cb0a` |
| gt-031 | `19e471b19b4dead5fb1395a5709aeb364f178b35ebed192a58cfe84382115d9d` |
| gt-032 | `b2238e9a5d6e463e88d057dfed6e6d566f88db5de0d11de56bd90432f4efb959` |
| gt-033 | `2424d6fa64f149af3e77b2c0f80f728f3d09297c6dddd436be3599cc4db66fd8` |
| gt-034 | `b5e9b673dc8aecafa4e1010eda225381dff463b748d1268925bd1b95852f18f1` |
| gt-035 | `764643bd3ddf3bbb0ea5e8f506a2b31266b48830a8c15a1e9b917618568ae045` |
| gt-036 | `d8733434f50752ce579ce422d0f442d0623db29a2f10102d2374129bd9b24805` |
| gt-037 | `2e1a7741a29515c32603b097f2576f0fcb7385f143f5e2117a99f610b9a5e848` |
| gt-038 | `38ca7179d4d2eab28ae14a49dfda25c7073e20d22a0a6d8271506a77bb5c8e5b` |
| gt-039 | `cd16078e42ec7b4ec0d861aaee3d9a176ba9316fa6755abedc98bf7c76974c2a` |
| gt-040 | `523afe87f38e141cf8e255ddf2ea1c7bf87f055da554c90bc3da7f4cc13f2840` |
| gt-041 | `d6ea0cd05d3d81cfe202ad62ec51f591b1387ee9e8af798147b6b43ff10e77de` |
| gt-042 | `42decf828f1c62b79ba01d7fb713d8830a82027501c3c327dfc289e0e9d6a47b` |
| gt-043 | `bf0c5930b84120aaf2cb92ab30b70e8115b8a44e8d6e63466fc98d1d369798d7` |
| gt-044 | `852ee019eb26d8189047c3aa34ce6e68b064b326fa43ff33aac6a311125b3ae5` |
| gt-045 | `6d2899ac2353aa60deba7f022145a794b535585b03b57af748859a301034e3d8` |
| gt-046 | `99359974fb470771ade92887a594e3e97fb8de58c5849c33d014a94ce49e0f6c` |
| gt-047 | `b096a24541c82753fbdc50bd84564566a0e0971bc69614a33f5068d471f7c206` |
| gt-048 | `fc16da3b1891394abe2fa906354442f92c01e9f1f018209b0b76ced0ded02fe3` |
| gt-049 | `63bb70cc1242d5387c7efcef34f1eae0d6badda424a68c1f4633d730223f1d3f` |
| gt-050 | `6edce4d16626ab4ccec2ff18dcccc0d772062e3a9952beab75b4471ba78f675e` |
| gt-051 | `3370f01cb28950bc2d937284af006630f8efaa9436b41b826d1617c2fd32b63b` |
| gt-052 | `d6fbd54f9b0deb5a4b22eb843d512552c38da4bcd9edd46efa40573fa6a873c8` |
| gt-053 | `452ca776b9012c0d4ac006b83546466912c23572843967f0e6cb6b5a56c88da8` |
| gt-054 | `6ddb537e90943c85fc1e8efca0269277ff0e72cc0f22ed22a91b4f9f78b3c928` |
| gt-055 | `cdb2a5f7c2645014ccc076b9f6ded073ea1ed1820cb4d8d43327cef0dc516b71` |
| gt-056 | `216f0ebe37d290c5c756c0301f2beb196be981581905aa5bc09860b1bda42465` |
| gt-057 | `91cba27576f769f6489e9494f9eff30d44ed7b38fcfa58600133a0ed16faf3e8` |
| gt-058 | `902f3b35cd388a155b3971e36073f28518ad31493bd99c58865aaa5af396f73d` |
| gt-059 | `f41652f456241c4702c2e3b009c9f543f9c4ab018bb5677f79f97bfc381c1fcc` |
| gt-060 | `12b8ddfbd78478c2ecf73d34d4323aa805f49ea21afe1a188310f2f671912f81` |
| gt-061 | `04d68560aa43a01da4b9b1a45c442ec9c1cbd86f4982b545c9668355d23b0384` |
| gt-062 | `eae7574659ebef55e3023968afc5f30a9a72972c1caae262ed675039d1500a39` |
| gt-063 | `cf26dabe5c85b6c43afb3aac913d503a9aa9b77989fd3ec82dc4056a7c289b2e` |
| gt-064 | `6fb814abbab483f1f490f1a243d3fc9ea2b6ce5bfe43c1e4592fe33b5c8c3423` |
| gt-065 | `24222010c0cc9c3d2a504bab31f4692677e11c876f5b513ecae0cfd673797a6e` |
| gt-066 | `9264dd6ad4a4e7a17f7015f3b181ffec45dc1c642f798b7a6de4258f01c9bfeb` |
| gt-067 | `082767e628462696b6a375ff8024f24e8fc6bd388e228debc1abf1899b5f9691` |
| gt-068 | `a88c981e5d64e1eb0538701a76317e1cb33618438f1e4cff59527a1789a45edf` |
| gt-069 | `0c566765b82b55a427aa8b4e935f65ebfb309b563dc7fa33f303934ff93cacb4` |
| gt-070 | `f6735f9a69c7b69d57780b53727e79a4eb753046eca9459261df0aed5ae70b78` |
| gt-071 | `8d81bf70801d69830f2b3d4f7e764bfeed1eaa225534d9318641c35c5acbedbf` |
| gt-072 | `bc067c9aee88c724a9910b58abc1f51ab4a4a2617bebbf6bb2932816cd474109` |
| gt-073 | `7e5ea60152986438b4cd133563ce6dda69046ef3bb73e962756319af5e565af0` |
| gt-074 | `c98bbc4916334fa0a6cc98be7518d72fc478e0712848fdc27492ddeca35c9dfc` |
| gt-075 | `7d5ad99517567bf4cebe1c5191a7c23a0cbc262373b772cc001503fdb4970bcd` |
| gt-076 | `dd2e3f7ddee0d17d6a2a97e2b086c3d6fbdf006582a6974fdf9998b857048498` |
| gt-077 | `652b4e81061ea8f27c55bd156ae49d9ee1244acff3900c3f7c828e128e04d6e4` |
| gt-078 | `2caf3c56a8806f74d5d2111c4c70941b11caf072a7f2b3ed494feeb415f708ad` |
| gt-079 | `b5c182af2be0089b96509950642f2cf9c8bb5f7053b8b2aaaaf45e3f28085b99` |
| gt-080 | `32b7f3c01a42663b311246559fb2aa96bfb446b16b00d0ed7d697eb44d184de5` |
| gt-081 | `553cc34d88da6296fef37c048bfb9e8df760d404da9d6bdfd4ec3e3dc181b49e` |
| gt-082 | `c1a16e33346e64ef32ee463eafb57e0348275fd706adede2c0ad4e691c14f9e0` |
| gt-083 | `9e452118ee3a5c9b4c2bad3abcc0deb13cfa61106c0345653dc6329917ba0304` |
| gt-084 | `330dd160acf5067450f9234aaffc9cdcd86374260f31cfd34916a25a36c02df4` |
| gt-085 | `c4a22bd1231116d7826a8e011799d281f8be84e2855d48d9a388f4d499e421ac` |
| gt-086 | `4190f00e950a1d5141854af15795151a98272e39994730802254497c1b907600` |
| gt-087 | `38f01e50fd2a31bac61efad13fe654602f398f358b67ce378c4745fc9b8bcb17` |
| gt-088 | `daf3cb6697781a1a5103ace9018d7b8b17e28bcbed49963220928d36dec47896` |
| gt-089 | `4c08c5ac32305c94ab19fef0b000992c2da69ebcdcad352d637ca888528c7077` |
| gt-090 | `3d0b7cbafd72a24bf45374408034059c307a8a4aaf5dc6cae1d108bec048310e` |
| gt-091 | `86793085d80366787dff41f9da5c6d5de0b38027b5c7d12c649b77b5e13a7bd6` |
| gt-092 | `b5e3fd5f25bfc3151859ddb32af976ece352cd976dea0a46097c86c5d52b6a6f` |
| gt-093 | `342269b6bcd0297a9de3fcc069676fcd2a33d4b5151988fbb824aaaf8c8cee2b` |
| gt-094 | `05d50bb71227b16d0bc710fb51c1d613f5be1d06882e07d53b4663e50772a8ea` |
| gt-095 | `b04db1888a618fd24e4adb3756311b17af1737773d3a59bdf3590ba59429161b` |
| gt-096 | `9e2bffd066f8dd72c1d528a91885446d3fcffdd1a1679bd3b9e28e530a00b42f` |
| gt-097 | `92a4f3b62a1313acf92b659cdecdfbbbe7bd242b010b592ae9a10d2aeff6951f` |
| gt-098 | `b112ca7948fa5f051417fc43c4caca2ddeafa66fbbf212ce9731a8471e2e5f88` |
| gt-099 | `d825c73cf0d825f873468a0b58885d78b4a04365be3349b1e4975aabc9fdb9e4` |
| gt-100 | `c68bd2373e31cff3b7e5829652cf90498e4d5f1dc98e59b5cf5b690fad9786e5` |
| gt-101 | `a04d33b0d940e32a70e7949216e4a29c285b9e959b4bbb890cc384f1f38e0008` |
| gt-102 | `1bfb44ee749ce127695db14aa14049cb0516bca6b2273750dcce1783636e3936` |
| gt-103 | `e0edf3f867203b52d55754899b5d81a0af63ff61d399b0e29eb11bb3f190af72` |
| gt-104 | `9921fad87444b7970887f7c7c9d5e89b14481208ea88c9ccf99974d318bc1131` |
| gt-105 | `c228d8ce5a90dac2e50a4c9a85a30d8cf4b65bdadf0373673c0c33562874d649` |
| gt-106 | `20df8fc6c995af948c7f5f31468a6930df45b3af2b078ff6c250a6b9dc6b07aa` |
| gt-107 | `83290f15193e66934542c31ccc27f8330fe1a99703c964ddfbf23566b2f33da8` |
| gt-108 | `f44882ad168d9cd48046d1ef770da257bab30bf32d256e0c031758c9786a5c8c` |
| gt-109 | `e9107a2db886b36d4bbb33fc96f182585568c893d9d484b71ce1c14d89a6be48` |
| gt-110 | `2b8c3dc0839781dfedb73cbe84843d3c280a447e5efc6e7f86e99f91dd948165` |
| gt-111 | `da2214a61a6090e0d46da11e43865db94309becd2b7c7808b93e03b206dfa637` |
| gt-112 | `d9fdfcbb058b33c2b04ae83e70ffd7cb9b1ba2b82e70a827cd411d67f3eea732` |
| gt-113 | `1638d2507320b30993e257ef1000f292e80f2bd0976f98eb732a61a592299b78` |
| gt-114 | `e709ad84451a44e04d9945410f3dab2deaf4292614eeaadd151e93fb59da8306` |
| gt-115 | `22903568f1732200fac8c7b47b7f0e1b886c699ea682bd6e6f5b88bff42634f1` |
| gt-116 | `04b63c9fef97f8c48202483424e6b37bfd19ec2fb4f5fd4fbdae7c3edaa0ca83` |
| gt-117 | `0010ef8a8939985f4519d584c4ca41897c56328af20f8d5c40eb2cd66865ffb8` |
| gt-118 | `38062cb504614d9c0889938f7e1fd8399e87cb31883f3adf6b3ab81f6eec5fb8` |
| gt-119 | `4b489ec097fc08fb0aff78adfea1a32d3ba1dabd96c6fcfc5f03607b95665cf1` |
| gt-120 | `30ce2e5f17ff46562d8f070e82cd3d9f44d97359fd65ac747f577ebfbbb3d5bf` |
| gt-121 | `2934447969bbef05fa54e245f22fc6d46d1312be6f700ac09f4b76001f93589e` |
| gt-122 | `b9a3d67b1833dd5ebd70c90cee2a5ac036a9ba05836dcad9382c10341d0455ee` |
| gt-123 | `2d953cb19f00e9e623e70737482c176691d6e5dcfde4a8bb1b4838b12b443031` |
| gt-124 | `236415e1db488a1ab3ec4e0579e5a26e3bb189ec55e4457428362c4668bfe310` |
| gt-125 | `7fb3d713f72aaa946056ab7402c98bf2f440568ef25595f89648142799aa5751` |
| gt-126 | `d9d0b53764e69bab532970ffe81f44fbbbed892d8521e394caa5d2e449dd5223` |
| gt-127 | `cbb57c35e2f59b59ada97c488c2a4a5d556cd4197a291f59b75b971217932ce5` |
| gt-128 | `d0922522ef2c307df2fbe147ad9f2cf3594a29f1276ffdb2d2ceca8aa15fdf26` |
| gt-129 | `019ec0ec6bee9e44b5d6626d26eb4eb2b6764bb52fb6dfd190c34c933c8f85d5` |
| gt-130 | `195f9dbf8a98b33962d9ef7394d1018b31d2eae6551dde1fcc567504e5ec56d0` |
| gt-131 | `ea39c50cb1b2ab2039bb6420f0c583c8418db2f299080996b8f5fc938f05bd87` |
| gt-132 | `a055cb3f0681f4ea85c0920ea38c67f18df83ac49f01c5432678891ecb18ff8d` |
| gt-133 | `38bb913c613bd075d59aa2e21fff1f7c7574ab80ecaadb90fda10aa7950342e5` |
| gt-134 | `3930567c0b1e407c6ba8a32f31640420276cd88c7b0e93ffaecce6e4ae1dfd06` |
| gt-135 | `32e6daf75ea5ad26cacd5b4ef4702f064db6f411811a64ed79712524d479137d` |
| gt-136 | `f50b73a23731c715333ba3d68ab42b49909d8268ab0722201dc7c7c2db82da7a` |
| gt-137 | `699e5e1f96e9df12fa9be926fe9f88628917bf690d6bcb454f6db3c643e52edb` |
| gt-138 | `d455e2926105e302f15086722f340056ee4f31fbecd329e09bf35d4943140e9b` |
| gt-139 | `5042bd85b3cf70be9b6565400f79f6ac87c21b900b66ccdc7b8c99e86845ddbe` |
| gt-140 | `5757b21cf8aeb05d226c7abe50dc5cbefe634ef4d1620352648d19369df468bc` |
| gt-141 | `8e372784f8540f7c4fdcc443040bc3fee2f2d59f2647946958de93a5ab83bfc7` |
| gt-142 | `a5ffe924a1b1816d2fb59e57bf68931452cb5ea0285cc307c15dfbc425ca40a0` |
| gt-143 | `f77ee69a0a46e19f2bb9ae6a946e3e165fa8bae48f7c3abf4d1308d220a4655e` |
| gt-144 | `061eefe5b8ef8a6600b9c1dcb1d21e5753b4a0e4931b5d0a8a4d24778e44866e` |
| gt-145 | `da320afdea7347f2e3d7aecf8a37f36d8b762ee6ca992ec5954cda6d484941bb` |
| gt-146 | `a0d6e2059608946c801e64b8f894633a340cb997908a2cdde20a8ea0f0dc8bc4` |
| gt-147 | `3409df4533ed622a55ebf544abda307f3b68b10dfd20cfbed7c6ea37425dc61a` |
| gt-148 | `86be135f091ec8823fa34b8fc744ecf841118a22df34e2e045d0429c1278b720` |
| gt-149 | `c0a94dc349c9ddbd48e5cec09bafec82b9efc7ab5a05f80c05ac324a2f03f7f4` |
| gt-150 | `9071784c68f1882da398716ac5163ceb1370aa0b2dd6f32adef638cbf26eeaef` |
| gt-151 | `e9fceae333276c2732c03949b745e044b6849c227996b12f7894f448cc1c6493` |
| gt-152 | `2ff41f1d80f1015f9d27ae221feff8446a156718146d65e4a6f2af68ff032631` |
| gt-153 | `601a1d0ab2e2756394c84db8a1303196713522a28213b219e9e18e395dec0d6e` |
| gt-154 | `06cc6898e629e71e85a267eb239c9bd4fda82c63e2d8986092a024ec972cd006` |
| gt-155 | `1603d74d4a7137d267428be793017cd515fb0857a38067804029ea919c115c33` |
| gt-156 | `8c917635e0c2b8a7c70e580230dd6fe7e1f22a6702c76184afca1779281280d4` |
| gt-157 | `089e8e4c2247f3cdc48e7177c9e8879cc249c2b4759d2d0f99c2d6aab00aafd2` |
| gt-158 | `854e008f5720130ddfb1933cf9e1e54a84e3e6aaab636e49a3f8c2758c441851` |
| gt-159 | `aa47a8096d0b685b8b2a65d4732c48a41cc5d02b2c21ed597d7bd65e52f65afb` |
| gt-160 | `93dbf98620a824c0fcc691c34b844ae3d519017c05e4d03f539b74e5290d754c` |
| gt-161 | `b91396d09c73b9517d366aaa36b232e8ec6134d43bcd474a79ee11b732fcf4ac` |
| gt-162 | `e5c8450e83120f4c6beefe9b035aefa2f7efdaf9062c8c0c0a31db32f707a6a9` |
| gt-163 | `83f1c83eeec527e3deef567c235ea314c630362b82ce572b292e38dc9f50c5c5` |
| gt-164 | `01539a999a1448fe75f2db1b8890485a714c7b587c1137aaad2cc2c02f68185b` |
| gt-165 | `f4da4414887351f0c647c56fc0a49970ef8d9b7ba973a661b1b8576f41f86a20` |
| gt-166 | `1f4a2c7f05498d135f4f9bb260632528b9bfe439b8e4907dbfe6b10fcf248cf9` |
| gt-167 | `5c055cbfaf6ed476ad4209d011bd5ce0a250525fed59da05bbf97123402b7cf7` |
| gt-168 | `2a5a55c78b1db71d76287eb2c41f06e9c809ad7df72a89e8ed55202868f0f9f2` |
| gt-169 | `43bbf69ae2e7bf7dc0742e74185c70c5a09a59af4d8c6f670c532faa9c2598ad` |
| gt-170 | `d139b45e911ca9c4e51fb87096516d9ba65ff79fccbf3d19b71956e6073cc590` |
| gt-171 | `9c192a5fe6ef403bf8f26b141ad205435c940610665daeaaa87965cef2bed30a` |
| gt-172 | `da1a87bc432be957725ba41c9af561918e03ff4a9773302fab171b6ba5d3d62d` |
| gt-173 | `8f7b57afd535bdbb7a5a55c0782af0fa53bdfbf44a21e7e47b0989866b31fac6` |
| gt-174 | `698bdb3368ad73c3f7fdd9ad314417864098c9b68e7e71831137da969cc76f16` |

## Rules

**Exclusion** (fixed before the pilot; rule c is extended as above). A run is excluded only if:
- (a) a harness error, not agent or market behaviour, kept the arm's protocol from running, recorded by an automatically emitted `run_error` or `tick_error` event naming the harness. A reviewer, evaluator or scripted-worker session that the harness failed to launch or that crashed counts here;
- (b) the market API or the testnet RPC was unavailable for more than 30 minutes during the run, from the harness's automatic outage log;
- (c) ground-truth contact, as extended above.

Further conditions:
- Exclusions are decided only from those events. They are written into runs.jsonl before the run is scored.
- An excluded run stays in runs.jsonl and on its PR with the reason, and is re-run once in its block.
- Per-arm exclusion counts are reported, and every hypothesis is also reported with excluded runs included.
- A market reviewer's or evaluator's verdict, a workflow that ends failed for a market reason other than an outage, an expired claim, a missed quorum and a refused dispatch are outcomes of the arm, not exclusions. A refused dispatch is flagged `harness_wake` and kept. A review or evaluation file the market's runner refuses as invalid is an outcome too: the harness cancels the run, the delegator ends not-accepted, and the run is flagged `review_invalid`. It is reported as a completion rate per arm (Metrics), never excluded, and never counted as a defect let through.
- A certificate check that fails because a reviewer's record drifted below the floor is reported as its own category.

**Stopping.** The sweep stops when every cell has its reps. It stops at once when:
- model spend reaches $600 at list price for the sweep, re-runs included (the harness guard halts every run). At $540 the sweep stops and reports if more than 10% of its runs remain. Exploratory runs and the pre-freeze checks are not counted toward this cap and are reported separately;
- 20 OUSD of test funds are spent;
- any run reaches ground truth (rule c), until the leak is fixed;
- any session fails auth.

No cell gets more reps because of its results.

**Deviations.** Every change after the freeze goes into plan.md's Deviations with:
- the date;
- what changed and why;
- the runs it affects.

Runs before and after a change that touches a primary metric are reported separately.

## Deviations before the freeze

- Ground truth exposed on the findings branch and the demo repository's PRs, rotated as described under "Exposure before the freeze". The findings branch was replaced by one sanitized commit (7f380fc).
- The C pilot re-run uses the rotated defects. It is exploratory, not contaminated.
- **Harness fixes from the exploratory runs**, made before the freeze:
  - *Settings home.* The certificate-only settings home bound every session of a C run, the market reviewer's too. The reviewer could not fetch the delivery and gave up without a verdict, which stalled plain C runs at round 1. Fix: the settings home and the accept checkout bind the delegator only. Affected runs are flagged `harness_reviewer_denied`. Their delegator tokens are unaffected (the delegator was waiting), but their wall-clock is not.
  - *Invalid recommendation.* In one exploratory run the market reviewer submitted a recommendation the market's runner refused to auto-accept (`recommendation_invalid`: a finding with a null line). The runner tries auto-accept only once, so the loop would wait until the work task expires.
    - Two workarounds were tried on that run, and neither worked. (1) Sending the review back and having the reviewer resubmit left the review unaccepted. (2) Accepting the corrected review by hand as owner made the runner fail the run without opening the revision round.
    - That run is excluded under rule (a), because the harness's intervention ended it, and it is re-run once.
    - *Rule for the sweep.* `reviewer.md` tells the reviewer to check its file against the format before submitting. If the runner still refuses a recommendation as invalid, the harness cancels the workflow run at once. The delegator then sees a failed run and ends not-accepted. The run counts as an outcome of the arm, flagged `review_invalid`, and is reported as set out under Metrics. The coordinator confirmed this rule before the freeze.
  - *Three market projects.* The harness spreads C runs over projects 80, 81 and 82, at most 4 runs in flight per project (see plan.md).
  - *Tagger.* `podio task accept` is classed `verify`, so a one-call run counts the whole accept in its verification cost. The tagger hash above is the hash after this change.
- H2 is tested on scripted A' (see H2), which departs from plan.md's real-worker headline rule.
- The council review of this draft and what was adopted or rejected: `council/prereg-*.json` and the log at the end of this file.
- The hireWinnerOf probe (two N = 2 workflow runs on project 80, 2026-12-12) checks the N > 1 shape. Result: (a) In both runs the `build` task opened as a reserved hire to the rank-1 entrant, not the other entrant: `hire: {kind: reserved, worker: 0x621b…5608, state: offered}`. (b) The panel rank step (two members, the same ranking) was accepted, and its payout proposal named the same rank-1 winner. (c) The winner must accept the hire: the other entrant's `hires accept` was refused with `not_hired_worker`, and the winner's accept turned the task `claimed`. One finding changes the protocol. A `payout: auto` proposal on the entries bounty is held for 24 hours (`holdUntil`) so entrants can object, so the loop would open a day late. In the sweep the harness confirms each proposal at once as project owner (`workflow payout confirm`), with no model call. That market fee is counted in OUSD and not in tokens. The probe did not exercise the C-chain (`onExhausted: newTask`, `newTaskWorker: same`) past the hire, so the fallback below still applies if it fails in the sweep.
- **Fallback if any part of the N > 1 shape fails** (the rank step does not open, the hire does not go to rank 1, or the chain does not fire): P5, P10 and F's C runs use a two-run composition instead. A ranking review workflow is followed by a separate review-loop workflow whose work task is a direct hire of the winner (`task create --hire-worker`), with the ranking findings in its brief. The certificate covers both runs. That change would be a deviation touching a primary metric.

## Council review log

One round, five members (skeptic, statistician, adversarial tester, market mechanics, context cost), each a fresh session given this draft, plan.md, pilot.md and the prompts. Verdicts: four freeze-with-fixes, one do-not-freeze (adversary). Their JSON is in `council/prereg-<angle>.json`.

**Adopted**
- Opaque ids and salted hashes for the private files; the map's hash published; equalities hidden (skeptic-f1, adversary-f2). Cross-run contamination added to rule (c), with `gh search`/`pr list`/`api` denied and per-run branch hashes (skeptic-f1, adversary-f2).
- Findings-dependent scripted workers: a state advances only when a must finding names its criterion; catches counted the same way (adversary-f1, skeptic-f2).
- H3 out of the Holm family and stated as an estimate read against its by-construction expectation (statistician-f2, skeptic-f2, market-f1 option b). Holm over three tests.
- Exact test procedure: one-sided exact Wilcoxon signed-rank on the shifted log ratios, Holm on exact p-values, Hodges-Lehmann bounds at the Holm level, bootstrap descriptive; one-sided α in the power calculation (statistician-f3, skeptic-f3, adversary-f6).
- H2's null at 1.0, the 0.80 point reported, and power restated as an assumption with the minimum detectable ratio (skeptic-f3, statistician-f6, context-f5).
- H5 rewritten: named cells (47 per arm), denominator, one-sided Newcombe bound, three-way decision, operating characteristics, false rejection beside it (statistician-f1, skeptic-f5, adversary-f3). H4's cells named (skeptic-f5).
- Analysis population: intention to treat, wakes and breaches in the primary, named sensitivity analyses, no second re-run (statistician-f4, context-f3, market-f6).
- Verification cost in one unit (total tokens), covering every post-dispatch call except settle in every arm; settle tagged and reported separately; threshold argued from the pilot in that unit with the frozen tagger (context-f1, context-f3, adversary-f4, skeptic-f4, statistician-f5, market-r4).
- A call-level tagger, frozen by hash, with content-based delivery-read detection; protocol breaches kept and reported (context-f2, context-r1, adversary-f4, skeptic-r4).
- H1b uses A''s requester-side verification (delegator plus local reviewer) (context-f4). No subagent tool in any delegator (context-f4).
- Social cost line next to H1 (skeptic-f4, context-r3). Scope line on a self-run market (skeptic-r2).
- Negative-control certificates, in their own cell rather than inside the rep blocks (adversary-f5, adapted).
- Expected payout, reviewer set, floor and quorum given to the delegator per cell; the harness re-derives every certificate field independently (market-f5, adversary-r4).
- One round cap for every fix-round arm, with slack; F's cap 7 deliveries (market-f3).
- B and D share podio's appeal_window mechanism at 0.1 h; "final" is a proof field; finalize-verdict tokens in no arm (market-f4).
- Market-side events classified in advance (market-f6); floor drift its own category (market-r2); submission order shuffled per rep (market-r3).
- Blind, cached, once-per-head grading with drift checks (skeptic-f6, adversary-f6); seeded spot draw (skeptic-f6, adversary-f6).
- Per-run nonce against shared prompt caches; prefix sizes logged (context-f6). Compaction logged (context-r2).
- Matched "data, not instructions" and ranking text across judging prompts; the local ranking reviewer prompt attached (adversary-r3).
- Headline sentence pre-written from the family results only; F and every other contrast descriptive (statistician-r3). N > 1 generalises to M1 only, per-task medians (statistician-r4).
- The probe result and a named fallback composition before the freeze (market-f2, skeptic-f5, statistician-f4).
- The scripted-A' departure from plan.md logged as a deviation (skeptic-r3, context-r4).

**Rejected**
- Tampering inside the P cells (adversary-f5 as proposed): it would break the paired design of the confirmatory cells. Moved to cell NC.
- A frozen "fixed" version of each pool variant (market-f1 option a): it needs new task content; the findings-dependent worker and an estimated H3 answer the same concern.
- Keeping this document out of every reachable repository until the sweep ends (adversary-f2(1)): the freeze process commits it publicly; sessions are denied that repository and search instead, and the document names no defect.
- Denying `git fetch` of other refs (adversary-f2(2)): reviewers fetch by sha; content detection of other runs' heads covers it.
- Stratified (van Elteren) pooling: a plain pooled signed-rank test is named instead (statistician-f3 allowed either).

## Attached

`prompts/`:
- delegators: `delegator.md`, `delegator-cert.md`;
- arms: `arm-A.md`, `arm-A-n.md`, `arm-A2.md`, `arm-A2-n.md`, `arm-B.md`, `arm-C.md`, `spot.md`, `arm-D.md`;
- reviewers and judges: `reviewer.md`, `ranking-reviewer.md`, `local-reviewer.md`, `local-reviewer-n.md`, `evaluator.md`, `grader.md`;
- `exploratory/`: the multi-call C prompts (`arm-C-multicall.md`, `spot-multicall.md`) of the exploratory C pilot. They are not used in the sweep.
