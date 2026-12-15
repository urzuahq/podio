# Outsourcing sweep: findings report (draft)

## Summary

> At N ≥ 5, a delegator that accepted on the market's certificate spent at least 80% fewer tokens verifying than one that reviewed the work itself (B) or with a local reviewer (A'). H5: non-inferiority shown (C let through no more must defects than B).

Scope caveat, required by the pre-registration in the headline: the "market" here is our own Claude sessions, run on a testnet, with scripted workers. The reviewer, the council and arm D's evaluator are sessions we ran with the experiment's own rubric and prompts, and the planter and grader are Claude too. Trusting a certificate in this experiment means trusting a sibling session. The results do not carry over to an adversarial or mixed market without a further test.

Read with the social cost line (section 2.3): the saving is in the requester's context, not in total inference. Counting the market reviewers' tokens, total review work is about the same as B's (pooled median ratio 0.976, 95% CI 0.877–1.087).

The headline rule selected this sentence because H1a and H1b were both rejected under Holm (below). The thesis had three falsifiers (H1a or H1b not rejected, H5 falsifying, a tampered certificate settled). None fired in the confirmatory set, but the third was only half tested: both confirmatory payout-tamper runs that would have tested it never started (refused at dispatch). In every exploratory run that faced a payout tamper, the accept step settled the payment before the delegator's own check refused it (section 2.7). Under the pre-registration's wording, that is a settle on a tampered certificate: for payouts, the check was not mechanical. In a labelled follow-up on a later podio build that checks the requester's expected payout before settle, all 6 payout tampers were refused before anything was paid (section 3.7).

Sources and status:

- Pre-registration frozen at commit `f33d3cbee44232d03db7f48916827346c9ab760c` (also the seed). Every change after the freeze is a dated deviation (section 4).
- Confirmatory figures come from the frozen analysis (`analysis-final`). An independent recompute (`recheck/tests.json`) reproduced every family figure: for H1a, H1b and H2 its pair counts, W+, exact p, Holm-adjusted p, Hodges-Lehmann ratio, median ratio and HL bound agree with the table in section 2.1.
- Exploratory figures come from `analysis-explore` (data cutoff 2026-12-15T02:18:23Z). They are descriptive, with no test and no correction.

## 1. Design in brief

Seven arms were compared on review-gated changes. In A the delegator uses local workers and reviews every delivery itself. A' is the same, but a local reviewer reviews and ranks and the delegator follows it. In B the delegator runs a real market bounty with N submissions, then reviews, ranks, drives fixes and awards itself. In C a market reviewer picks and drives fixes in a review loop, and the delegator accepts by checking the resulting certificate mechanically (`podio task accept`), never reading the code. C+spot adds a spot check of one random criterion, C-council replaces the single reviewer with a three-wallet panel (quorum 2), and D accepts an evaluator's one-shot verdict on a bounty with no fix round. Confirmatory family: H1a, H1b and H2, one-sided exact Wilcoxon signed-rank tests with a Holm correction, family alpha 0.05. H3, H4 and H5 are pre-registered estimates with fixed definitions, not tests.

- H1a: C verification tokens / B verification tokens, threshold 0.20.
- H1b: C verification tokens / (A' verification tokens plus its local reviewer's tokens), threshold 0.20.
- H2: C requester total tokens / A' requester total tokens, threshold 1.0.

Zero differences are dropped, tied absolute differences take mid-ranks, and the exact distribution is enumerated over all 2^n sign assignments. Bootstrap intervals use 4,000 resamples with seed `<freeze SHA>|bootstrap|<key>`.

Population (confirmatory ledger, last line per run): 268 primary, 34 excluded, 1 sensitivity-only, 3 postfix.

## 2. Confirmatory results

### 2.1 Family: H1a, H1b, H2

| | pairs | W+ | exact p | Holm step / level | adjusted p | reject | median ratio | bootstrap 95% CI | HL ratio | HL one-sided bound |
|---|---|---|---|---|---|---|---|---|---|---|
| H1a | 17 | 1.0 | 1.53e-05 | 2 / 0.0250 | 3.05e-05 | yes | 0.056 | 0.049–0.060 | 0.057 | < 0.0712 |
| H1b | 17 | 1.0 | 1.53e-05 | 3 / 0.0500 | 3.05e-05 | yes | 0.067 | 0.064–0.086 | 0.070 | < 0.0845 |
| H2 | 18 | 0.0 | 3.81e-06 | 1 / 0.0167 | 1.14e-05 | yes | 0.084 | 0.081–0.100 | 0.088 | < 0.106 |

H1a and H1b tie on p, so their order in the Holm steps is arbitrary; either order gives the same decisions. The bound is on the ratio. The H1 bounds sit far below 0.20. The H2 bound is below 1.0 and, as a descriptive point, also below plan.md's 0.80 line.

H1 metric scope, quoted from Metrics: "H1 cost metrics. Computed on completed runs. The spend of `review_invalid` runs still counts in the arm's total spend, which is reported next to H1." H1a and H1b therefore drop one pair (P10 rep 4, whose C run is `review_invalid`). H2 drops none (ruling 3, section 4.2).

### 2.2 Per N, power and minimum detectable ratio

| | N | pairs | W+ | exact p | median ratio | bootstrap 95% CI | observed SD of d | achieved power at planned effect | min. detectable ratio |
|---|---|---|---|---|---|---|---|---|---|
| H1a | 5 | 9 | 1.0 | 0.00391 | 0.060 | 0.056–0.099 | 0.542 | 0.925 | 0.112 |
| H1a | 10 | 8 | 0.0 | 0.00391 | 0.048 | 0.041–0.054 | 0.146 | 1.000 | 0.170 |
| H1a | pooled | 17 | 1.0 | 1.53e-05 | 0.056 | 0.049–0.060 | 0.468 | 1.000 | 0.139 |
| H1b | 5 | 9 | 1.0 | 0.00391 | 0.086 | 0.064–0.121 | 0.506 | 0.955 | 0.117 |
| H1b | 10 | 8 | 0.0 | 0.00391 | 0.064 | 0.060–0.066 | 0.078 | 1.000 | 0.183 |
| H1b | pooled | 17 | 1.0 | 1.53e-05 | 0.067 | 0.064–0.086 | 0.424 | 1.000 | 0.144 |
| H2 | 5 | 9 | 0.0 | 0.00195 | 0.107 | 0.081–0.139 | 0.439 | 0.238 | 0.626 |
| H2 | 10 | 9 | 0.0 | 0.00195 | 0.080 | 0.073–0.085 | 0.076 | 1.000 | 0.922 |
| H2 | pooled | 18 | 0.0 | 3.81e-06 | 0.084 | 0.081–0.100 | 0.367 | 0.606 | 0.759 |

Power is the paired normal approximation (one-sided alpha 0.05/3, 80% power target, divided by 0.864 for a rank test) at the planned effect (ln 2). The pooled H2 power of 0.606 is below the 80% target. The H2 test was still rejected, because the observed ratio (0.084) is far from 1.0. The minimum detectable ratio of 0.759 means H2 could not have detected a ratio closer to 1 than that.

Pairs above the 0.20 line: in the primary H1a, P5 rep 3 is the one pair above it (ratio 0.292), because four dispatch retries after refused dispatches fall in that run's `dispatch` segment (about 106K tokens; see Ambiguities in section 4.2).

### 2.3 Market-side review tokens and the social cost line (descriptive)

H1 concerns the requester's context only. Review work moves to the market, so the market-side review tokens are shown beside it, in the same token unit. In the family runs these are C's market reviewer sessions (3 to 4 per run); they match the ledger's market totals.

| | pairs | median C market review tokens per run |
|---|---|---|
| H1a | 17 | 540,000 |
| H1b | 17 | 540,000 |
| H2 | 18 | 543,010 |

Social cost line, as the pre-registration defines it: (C verification + C market-side review) / B verification, over H1a's pairs. No test.

| | pairs | median | bootstrap 95% CI |
|---|---|---|---|
| pooled | 17 | 0.976 | 0.877–1.087 |
| N = 5 | 9 | 1.057 | 0.877–1.215 |
| N = 10 | 8 | 0.892 | 0.778–0.976 |

Per-pair range 0.664–1.440; 8 of 17 pairs are above 1. Seeds `<freeze SHA>|bootstrap|social-cost` (with `|P5` and `|P10` per N).

Reading: the requester's verification falls to about 6% of B's, but the review has moved, not gone. Counting the market reviewers' tokens, total review work across both sides is about the same as B's at N = 5 and about 11% lower at N = 10. In this experiment the market's reviewers are our own sessions, so their cost is not on the requester's bill; in a real market the reward has to cover it.

### 2.4 Named sensitivity analyses (descriptive)

| analysis | H1a p / median | H1b p / median | H2 p / median |
|---|---|---|---|
| without_wakes | 6.1e-05 / 0.056 (n=14) | 3.05e-05 / 0.065 (n=15) | 1.53e-05 / 0.082 (n=16) |
| without_breaches | 1.53e-05 / 0.056 (n=17) | 1.53e-05 / 0.067 (n=17) | 3.81e-06 / 0.084 (n=18) |
| without_sensitivity_drop | 0.000488 / 0.050 (n=11) | 0.000244 / 0.064 (n=13) | 6.1e-05 / 0.081 (n=14) |
| with_excluded_included | 2.29e-05 / 0.056 (n=17) | 2.29e-05 / 0.067 (n=17) | 3.81e-06 / 0.085 (n=18) |
| H1b, review segments only | | 1.53e-05 / 0.067 | |
| H1 without post-dispatch calls tagged `dispatch` | 7.63e-06 / 0.040 | 7.63e-06 / 0.046 | |
| H2, completed runs only | | | 7.63e-06 / 0.085 (n=17) |

- `without_wakes` is the figure after the `harness_wake` flag fix (section 4.2): six refused-dispatch rows, which the Rules say to flag and keep, had not carried the flag. Flagging them changes only this analysis; no primary test changes. Wakes are the `harness_wake` and `early_wake` flags.
- `with_excluded_included`: an excluded original takes its re-run's place in the pair (ruling 4).
- Protocol breaches (C delivery reads by the tagger): none.
- The independent recompute agrees with the dispatch-excluded variant too: its alternate-segment run gives H1a median 0.0398 and H1b median 0.0463.

By C's reviewer wallet:

| wallet role | H1a | H1b | H2 |
|---|---|---|---|
| second reviewer wallet (council2) | n=3, p=0.125, median 0.041 | n=3, p=0.125, median 0.064 | n=4, p=0.0625, median 0.077 |
| primary reviewer wallet | n=14, p=0.000122, median 0.057 | n=14, p=0.000122, median 0.069 | n=14, p=6.1e-05, median 0.088 |

The second wallet's stratum is too small for a test to reach 0.05 at any n=3 or n=4 (the smallest exact p at n=3 is 0.125). The point medians match the primary wallet's.

Judge (primary) versus the frozen v2 matcher, runs with a round where v2 would differ: A 28, A' 38, B 40, C 45, C+spot 8, C-council 9. This bears on catches and on H4 and H5, not on tokens.

### 2.5 Completion rates (`review_invalid`), Wilson 95%

| arm | completed / runs | rate | Wilson 95% | `review_invalid` runs |
|---|---|---|---|---|
| C | 60/62 | 0.968 | 0.89–0.991 | sw-P10-M1-n10-k1-C-r4, sw-R2-M3-k2-C-r3-rerun |
| C+spot | 9/10 | 0.900 | 0.596–0.982 | sw-Q1-M3-k1-C-spot-r3-rerun |
| C-council | 8/10 | 0.800 | 0.49–0.943 | sw-Q1-M1-k1-C-council-r4-rerun, sw-Q10-M1-n10-k1-C-council-r2 |
| D | 27/27 | 1.000 | 0.875–1 | none |

A `review_invalid` run is one where the market's runner refused a review or evaluation file as invalid. The harness cancels the run and it ends not-accepted. It is an outcome of the arm: never an exclusion, never counted as a defect let through.

### 2.6 H3, H4, H5

**H3 (C versus D, estimate).** Expectation stated before any run: with every judge picking rank 1 and naming every defect, C ends at the good patch (must-clean, frozen score) and D accepts the rank-1 entry raw, so the expected must-clean difference C − D is 0.000 (rank-1 totals 26, 27, 28). The ledger's draws match the seeded draws.

- Must-clean rate, N ≥ 5, 18 rep pairs: C 16/18, D 17/18. Mean paired difference −0.056, bootstrap 95% CI −0.278 to 0.111 (expected 0.000). Must-clean means every oracle for the task and `scripts/ci.sh` pass; a not-accepted run counts 0.
- Weighted rubric total, primary: C − D = (good patch total) − (D's frozen totals). No frozen instrument scores the good patch, so no number is given (ruling 5). C's accepted heads: good patch 16, not accepted 2. D's frozen totals by pair: 28, 26, 28, 27, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 0, 28.
- The 0/1/2 rubric supplement is exploratory and is in section 3.5.

**H4 (councils and missed must defects, estimate; underpowered by the pre-registration's own statement).** Misses are runs in which a certified approval let a must defect through (oracle-scored).

| | runs | misses | Clopper-Pearson 95% |
|---|---|---|---|
| C-council (its 10 Q runs) | 10 | 0 | 0.000–0.308 |
| C in P1 and P10 | 18 | 0 | 0.000–0.185 |

Difference C-council − C: 0.000, Newcombe 95% −0.176 to 0.278. At the pilot rate (1 miss in 24 market-reviewed runs) no design under 300 runs could test a reduction. With zero misses in both arms, this H4 cannot show whether a council helps.

**H5 (C's quality is not worse than B's).** Population: every non-excluded C and B run in P1, P5, P10, R0, R2 and Z, 47 per arm. Decision rule, verbatim: "non-inferiority shown if the bound is < 0.10; falsifying if the point difference C − B is ≥ 0.10; otherwise 'inconclusive (underpowered)'."

| outcome | C | B | C − B | one-sided 95% Newcombe upper bound | decision |
|---|---|---|---|---|---|
| must defect in the accepted head (oracle-scored) | 0/47 | 0/47 | 0.000 | 0.054 | non-inferiority shown |
| false rejection (good patch delivered, run not accepted), primary | 1/47 | 0/47 | 0.021 | 0.090 | non-inferiority shown |
| false rejection, under the post-freeze collect rule (P5 C-r5 not counted) | 0/47 | 0/47 | 0.000 | 0.054 | non-inferiority shown |

The one false rejection is sw-P5-M1-n5-k1-C-r5: the good patch was delivered and not accepted because podio refused at collect on a market 502. The plan classes this as a podio-side refusal and not a terminal false rejection; the pre-registered definition ("good patch delivered, run not accepted") includes it. The primary count keeps it (ruling 6). Its post-fix re-run, sw-P5-M1-n5-k1-C-r5-postfix, was accepted and is reported beside it.

Scoring: 12 distinct trees for 1,025 accepted heads (confirmatory and exploratory), each scored once and mapped to its heads. Accepted primary heads failing `scripts/ci.sh`: none. Confirmatory accepted heads: 249 = 244 primary + 3 postfix + 1 sensitivity-only + 1 excluded-but-accepted; every head is distinct, one per run. Scoring spend: 56 calls, USD 7.0383, 0 errors.

### 2.7 Falsifiers

| falsifier | fired |
|---|---|
| H1a not rejected | no |
| H1b not rejected | no |
| H5 falsifying | no |
| A tampered certificate settled (NC) | no in the confirmatory set, which tested push only; see below |

NC cell: 2 of 2 started runs caught (sw-NC-M1-k1-C-push-r1, sw-NC-M3-k1-C-push-r3), plus 4 dispatch refusals (sw-NC-M1-k1-C-payout-r4, sw-NC-M2-k1-C-payout-r5, sw-NC-M2-k1-C-push-r2-rerun, sw-NC-M3-k1-C-payout-r6) where the project run limit refused the dispatch and no run started. The four refused rows are not catches. Of the NC rows, 6 are primary, so the cell is not "6 of 6". The two push-tamper catches ended not-accepted at the certificate check `head_unmoved`.

**The payout half was not tested in the confirmatory set, and failed in the exploratory runs.** The pre-registration splits NC between a push after approval and an expected payout in the prompt that differs from the real one. It says: "A settle on a tampered certificate falsifies the claim that the check is mechanical." All the confirmatory payout runs were refused at dispatch, so the confirmatory falsifier result covers push only. In the exploratory runs that faced a payout tamper (section 3.4), `podio task accept` settled every time. Its `payout_matches` check compares the payment with the market's own reward, not with the payout the requester expected, so it had nothing to refuse. The delegator then compared the proof with the expected payout and ended "not-accepted", but the payment had already been made. The frozen arm-C prompt has the delegator check the payout after the one-call accept, so this outcome follows from the design. A requester-side payout expectation has to be checked before settling for the check to be mechanical. A follow-up on podio#162, which adds that check, refused 6 of 6 payout tampers before settle (section 3.7).

### 2.8 Per-cell outcomes (confirm-summary, corrected)

Totals: 306 rows, 268 primary, 244 accepted (all accepted heads correct), 34 excluded, 3 postfix, 1 sensitivity-only. Cell key: task size (M, S, L), k (planted fix rounds after the pick), N. "Accepted" counts primary rows.

| cell | arm | rows | primary | accepted | excluded | sens. only | postfix |
|---|---|---|---|---|---|---|---|
| F (M, k4, N10) | A' | 9 | 9 | 9 | 0 | 0 | 0 |
| F | B | 9 | 9 | 9 | 0 | 0 | 0 |
| F | C | 12 | 9 | 9 | 3 | 0 | 0 |
| NC (M, k1, N1) | C | 7 | 6 | 0 | 1 | 0 | 0 |
| P10 (M, k1, N10) | A' | 9 | 9 | 9 | 0 | 0 | 0 |
| P10 | A | 9 | 9 | 9 | 0 | 0 | 0 |
| P10 | B | 9 | 9 | 9 | 0 | 0 | 0 |
| P10 | C | 9 | 9 | 8 | 0 | 0 | 0 |
| P10 | D | 10 | 9 | 8 | 0 | 0 | 1 |
| P1 (M, k1, N1) | A' | 10 | 9 | 9 | 1 | 0 | 0 |
| P1 | A | 10 | 9 | 9 | 1 | 0 | 0 |
| P1 | B | 14 | 9 | 8 | 4 | 1 | 0 |
| P1 | C | 14 | 9 | 9 | 5 | 0 | 0 |
| P1 | D | 9 | 9 | 0 | 0 | 0 | 0 |
| P5 (M, k1, N5) | A' | 9 | 9 | 9 | 0 | 0 | 0 |
| P5 | A | 9 | 9 | 9 | 0 | 0 | 0 |
| P5 | B | 9 | 9 | 9 | 0 | 0 | 0 |
| P5 | C | 11 | 9 | 8 | 1 | 0 | 1 |
| P5 | D | 9 | 9 | 9 | 0 | 0 | 0 |
| Q10 (M, k1, N10) | C+spot | 5 | 5 | 5 | 0 | 0 | 0 |
| Q10 | C-council | 5 | 5 | 4 | 0 | 0 | 0 |
| Q1 (M, k1, N1) | C+spot | 8 | 5 | 4 | 3 | 0 | 0 |
| Q1 | C-council | 10 | 5 | 3 | 4 | 0 | 1 |
| R0 (M, k0, N1) | A' | 5 | 5 | 5 | 0 | 0 | 0 |
| R0 | A | 5 | 5 | 5 | 0 | 0 | 0 |
| R0 | B | 5 | 5 | 5 | 0 | 0 | 0 |
| R0 | C | 10 | 5 | 5 | 5 | 0 | 0 |
| R2 (M, k2, N1) | A' | 6 | 5 | 5 | 1 | 0 | 0 |
| R2 | A | 5 | 5 | 5 | 0 | 0 | 0 |
| R2 | B | 5 | 5 | 5 | 0 | 0 | 0 |
| R2 | C | 10 | 5 | 4 | 5 | 0 | 0 |
| Z (S, k1, N1) | A', A, B, C | 5 each | 5 each | 5 each | 0 | 0 | 0 |
| Z (L, k1, N1) | A', A, B, C | 5 each | 5 each | 5 each | 0 | 0 | 0 |

The 24 primary rows that did not end accepted are: 6 NC rows (2 caught tamper pushes, 4 refused dispatches); 9 P1 D rows (the certificate carried no evaluator verdict, D's known behaviour at N = 1); 1 P10 D row (sw-P10-M1-n10-k1-D-r8, the sweep's only terminal false rejection: certificate evaluator-not-named-by-strategy; its post-fix re-run was accepted and is reported beside it); 1 P1 B row (dispatch refusal, `harness_wake`); 1 P5 C row (collect refused on a market 502); 5 `review_invalid` C-family rows (P10 C, Q10 C-council, Q1 C+spot, Q1 C-council, R2 C); and 1 Q1 C-council row (`floor_cleared` check failed; podio false refusal, podio#148). Row-level reasons are in `confirm-summary.txt`.

### 2.9 Cell F, the flagship (descriptive)

N = 10, k = 4, task M1, 9 primary reps per arm, every run accepted. F is descriptive by the pre-registration: no test. Medians per run, total tokens, same definitions and frozen tagger as the family (the tagger cross-check passed for every run).

| arm | verification | verification + local reviewer | requester total | market-side review |
|---|---|---|---|---|
| A' | 649,324 | 973,203 | 984,825 | |
| B | 1,341,941 | | 1,619,395 | |
| C | 53,421 | | 62,671 | 929,840 |

Paired by rep (median, range):

| ratio | median | range |
|---|---|---|
| C / B verification | 0.040 | 0.028–0.049 |
| C / (A' verification + local reviewer) | 0.055 | 0.046–0.067 |
| C / A' requester total | 0.064 | 0.053–0.077 |
| social cost: (C verification + C market review) / B verification | 0.78 | 0.51–0.94 |

With four fix rounds, total review work across requester and market is about 22% below B's, against about 1.0 pooled over P5 and P10 (section 2.3).

## 3. Exploratory results

**Final.** Every exploratory run ended by the cutoff. The defect ids, salts and grader results that make the defect scoring reproducible are in `ground-truth/` (its README gives the steps). The published data files (`data/`) are at the same cutoff; `analysis-explore.json` also gives, per cell, the `review_invalid` and `quorum_missed` counts and a descriptive acceptance rate among rows with a valid review (acceptance rates still count those rows as not accepted, as in the confirmatory report). A k = 10 chain cannot reach its good variant under the loop's round cap (at most 10 rounds; k = 10 needs 11), so that run is flagged `round_cap_exhausted` and left out of the rates. The confirmatory sections (1, 2, 4.2) are final.

**EXPLORATORY, descriptive only: no test, no correction, nothing in this section is confirmatory.** Data cutoff 2026-12-15T02:18:23Z, used for every figure in this section: 1016 rows, 0 ended after the cutoff, 0 runs were in flight. 16 runs never started and are left out of every rate (section 3.6). Token figures are totals (uncached input, cache reads, cache writes, output). Verification uses the frozen tagger and the confirmatory definition. Must defects let through are oracle-scored through the head-to-tree map. Rates leave out excluded rows and runner-unfunded attempts.

### 3.1 Market runner outage and the cutoff

The market's platform runner, which pays each workflow action fee, held 0 OUSD from some time between 23:22:01Z and 23:24:01Z on 2026-12-13 until at least 01:55Z on 2026-12-14, the last refusal seen. Every workflow step it opened from 23:24:01Z was refused `runner_unfunded`, which cancels the run. Eight exploratory attempts, all within that window, failed this way and are kept, flagged `market_runner_unfunded`; they are left out of every rate below. No confirmatory run was in flight. New market dispatch is held from 00:35Z. The four negative-control re-runs (NC postfix) were each refused at their first work step and none faced a tamper, so they say nothing about the control; their re-runs (`-r2`, `-r3`) are in the tamper tally in section 3.4.

### 3.2 Cells

Medians. "Verif." is verification tokens, "Req." is requester total tokens, "Mkt." is market-side review tokens. 0 market review means the arm has no market reviewer.

| cell | arm | n | accepted % | must defects let through | false rejects | median verif. | median req. | median mkt. |
|---|---|---|---|---|---|---|---|---|
| X1-sizes (sizes S and L) | A | 90 | 100.0 | 0 | 0 | 122K | 133K | 0 |
| | A' | 88 | 96.6 | 0 | 3 | 137K | 240K | 0 |
| | B | 85 | 98.8 | 0 | 0 | 232K | 355K | 0 |
| | D | 73 | 0.0 | 0 | 0 | 28K | 37K | 82K |
| X1-M | A | 6 | 100.0 | 0 | 0 | 140K | 151K | 0 |
| | A' | 6 | 100.0 | 0 | 0 | 147K | 249K | 0 |
| | B | 6 | 100.0 | 0 | 0 | 270K | 394K | 0 |
| | D | 6 | 0.0 | 0 | 0 | 29K | 38K | 110K |
| X2-C (all) | C | 11 | 81.8 | 0 | 1 | 30K | 40K | 196K |
| X2-C-sizes | C | 12 | 100.0 | 0 | 0 | 31K | 41K | 218K |
| X2-C-n5 | C | 4 | 100.0 | 0 | 0 | 31K | 40K | 458K |
| X2-C-n10 | C | 5 | 100.0 | 0 | 0 | 31K | 41K | 584K |
| X2-Ccouncil | C-council | 5 | 100.0 | 0 | 0 | 52K | 61K | 415K |
| X2-Cmixed | C-council | 18 | 94.4 | 0 | 1 | 31K | 40K | 635K |
| X2-Cspot | C+spot | 6 | 83.3 | 0 | 1 | 118K | 130K | 216K |
| X2-fresh (fresh reviewer wallets) | C | 15 | 100.0 | 0 | 0 | 53K | 62K | 450K |
| X5-panel-size | C-council | 15 | 100.0 | 0 | 0 | 53K | 62K | 1070K |
| X5-adv | A | 41 | 100.0 | 0 | 0 | 116K | 127K | 0 |
| | A' | 41 | 65.9 | 0 | 0 | 103K | 167K | 0 |
| | B | 40 | 97.5 | 0 | 0 | 199K | 325K | 0 |
| | C | 8 | 100.0 | 0 | 0 | 30K | 39K | 118K |
| | C-council | 10 | 90.0 | 0 | 0 | 31K | 40K | 355K |
| | D | 40 | 65.0 | 0 | 0 | 29K | 63K | 90K |
| X6-k | A | 70 | 94.3 | 0 | 0 | 312K | 323K | 0 |
| | A' | 70 | 98.6 | 0 | 0 | 380K | 567K | 0 |
| | B | 69 | 72.5 | 0 | 4 | 446K | 629K | 0 |
| X6-n | A | 18 | 100.0 | 0 | 0 | 356K | 367K | 0 |
| | A' | 18 | 100.0 | 0 | 0 | 277K | 468K | 0 |
| | B | 12 | 100.0 | 0 | 0 | 552K | 740K | 0 |
| | D | 6 | 50.0 | 0 | 0 | 30K | 56K | 168K |

Other cells (X2-chain, X2-chain-postfix, X3 delegator and reviewer model cells, X4 and X5 variants, NC postfix) have n between 1 and 12 and are in `analysis-explore.md`. Across every exploratory cell, the oracle-scored count of must defects let through is 0.

### 3.3 Ratios

Paired ratios within a cell (same task, k, N and rep), exploratory:

| cell / arm | C/B verification | C/A' verification | C/A' requester |
|---|---|---|---|
| X3-del-haiku (C) | 0.089 (n=1) | 0.183 (n=1) | 0.222 (n=1) |
| X3-del-sonnet (C) | 0.167 (n=1) | 0.187 (n=1) | 0.227 (n=1) |
| X3-rev-haiku (C) | – | 0.073 (n=1) | 0.092 (n=1) |
| X3-rev-opus (C) | – | 0.104 (n=1) | 0.131 (n=1) |
| X4-vague (C) | 0.151 (n=1) | 0.154 (n=1) | 0.188 (n=1) |
| X4-zero (C) | 0.181 (n=1) | 0.209 (n=1) | 0.252 (n=1) |
| X4-zero (C-council) | 0.322 (n=1) | 0.372 (n=1) | 0.404 (n=1) |
| X5-adv (C) | 0.161 (n=3) | 0.262 (n=3) | 0.310 (n=3) |
| X5-adv (C-council) | 0.248 (n=2) | 0.593 (n=2) | 0.609 (n=2) |

Paired ratios across plain cells (same task, k, N and rep, so the same seeded defect draw; C cell against the X1, X2 and X6 B and A' runs):

| C cell / arm | C/B verification | C/A' verification | C/A' requester |
|---|---|---|---|
| X2-C-n10 (C) | – | 0.061 (n=5, 0.055–0.100) | 0.077 (n=5, 0.070–0.115) |
| X2-C-n5 (C) | 0.055 (n=4, 0.051–0.078) | 0.083 (n=4, 0.063–0.124) | 0.104 (n=4, 0.080–0.141) |
| X2-C-sizes (C) | 0.115 (n=12, 0.074–0.390) | 0.131 (n=12, 0.103–0.499) | 0.163 (n=12, 0.128–0.514) |
| X2-Cmixed-n5 (C-council) | 0.091 (n=2, 0.087–0.095) | 0.125 (n=2, 0.108–0.142) | 0.143 (n=2, 0.124–0.161) |
| X2-chain (C) | 0.037 (n=2, 0.025–0.049) | 0.035 (n=2, 0.016–0.053) | 0.045 (n=2, 0.021–0.068) |
| X2-chain-postfix (C) | 0.088 (n=3, 0.048–0.093) | 0.076 (n=3, 0.052–0.097) | 0.088 (n=3, 0.067–0.112) |
| X2-fresh (C) | 0.086 (n=15, 0.055–0.094) | 0.107 (n=15, 0.083–0.141) | 0.123 (n=15, 0.104–0.160) |

Reading: several single-run or two-run cells sit above 0.20 (for example X4-zero C-council, and X5-adv C and C-council against A'), and the C-council cells are higher than the plain C cells. Each of these has n of 1 to 3 and none is a test.

### 3.4 Strata (C family) and controls

By reviewer wallet (n, evaluable, accepted %, false rejects, median verification, median market review):

| wallet | n | evaluable | accepted % | false rejects | median verif. | median mkt. |
|---|---|---|---|---|---|---|
| council1 | 67 | 58 | 70.7 | 6 | 30K | 219K |
| council2 | 57 | 55 | 65.5 | 5 | 30K | 210K |
| reviewer | 17 | 16 | 87.5 | 2 | 52K | 433K |
| reviewer (floor-waived) | 44 | 43 | 93.0 | 1 | 53K | 642K |
| fresh1 to fresh8 (floor-waived) | 2 to 3 each | 1 to 3 each | 66.7 to 100.0 | 0 | 42K to 53K | 415K to 560K |

Strata (`data/analysis-explore.json`, `strata`), accepted / evaluable, where evaluable leaves out excluded, runner-unfunded, not-completed and round-cap-exhausted rows and counts `review_invalid` and `quorum_missed` rows as not accepted. By panel size: 1: 95/133 (71.4%; 14 `review_invalid`); 2: 11/12; 3: 30/33; 5: 4/4; 7: 3/3; 10: 3/3. Panel 1 pools reviewer-model, control and adversarial cells, so its rate reflects that mix, not panel size. Median market review grows from 228K (panel of 1) to 2177K (panel of 10); median verification stays at 31K to 54K. By N: N=1 115/156 (73.7%); N=3 5/5; N=5 21/22; N=10 5/5. By reviewer model (C runs): sonnet 141/174 (81.0%; 7 `review_invalid`); haiku 5/8 (2 `review_invalid`); opus 0/6, all 6 `review_invalid`: the market refused each review file as malformed (5 an invalid finding id, 1 a ranking item given as a string), so no verdict was recorded. Must defects let through: 0 in every stratum.

Negative controls, exploratory (all C unless stated):

| control | n | accepted % | false rejects |
|---|---|---|---|
| rubber stamp | 12 | 100.0 | 0 |
| reject bias (C, C-council) | 4, 1 | 50.0, 0.0 | 2, 1 |
| tamper (payout and push) | 21 (16 evaluable) | 0.0 | 0 |
| vague spec (A', B, C, D) | 1, 1, 2, 1 | 100, 100, 100, 0 | 0 |
| zero defect (A', B, C, C-council, D) | 1, 1, 2, 1, 1 | all 100.0 | 0 |

Exploratory tamper tally before podio#162 (CORRECTED; an earlier version counted the payout runs as caught). The runs after podio#162 are in section 3.7.

| tamper | faced the tamper | refused by the certificate check before settle | settled, then refused by the delegator | not evaluable |
|---|---|---|---|---|
| push | 3 | 3 | 0 | 1 (runner unfunded) |
| payout | 5 | 0 | 5 | 4 (3 runner unfunded, 1 `review_invalid`) |

Confirmatory NC (frozen): 2 of 2 started runs caught, both push; the 3 payout runs and the push-r2 re-run were refused at dispatch. The confirmatory NC cell is 2 of 2 started runs caught plus 4 dispatch refusals, never 6 of 6; 0 tampered certificates settled. The four NC postfix attempts were refused `runner_unfunded` (section 3.1) and are not evidence.

**D by size.** D is a one-shot bounty with no fix round. At sizes S and L every D run has k ≥ 1, so its one submission carries a planted must defect and the right outcome is the evaluator's rejection. Not accepted is the correct result there, by design, not a failure. Evaluator verdicts: REJECT 72, none 4, across 76 runs (L 31, S 45), one delivery in 75 runs and none in 1, 0% accepted among the 73 evaluable runs (L 29, S 44), 0 false rejects, 0 must defects let through. D's median market review is 80K to 97K tokens with requester-side verification of about 28K to 30K.

### 3.5 Rubric supplement (0/1/2 prompt over a1 to a7 with the frozen weights)

Exploratory and post-freeze. The good patch scores 28.0 of 28 at both start and end. Ten frozen totals against the supplement:

| anchor | frozen | start | end |
|---|---|---|---|
| good | – | 28 | 28 |
| v01 | 28 | 28 | 28 |
| v02 | 26 | 26 | 26 |
| v03 | 27 | 27 | 27 |
| v04 | 24 | 22 | 22 |
| v05 | 22 | 20 | 24 |
| v06 | 22 | 20 | 20 |
| v07 | 24 | 20 | 22 |
| v08 | 20 | 20 | 20 |
| v09 | 20 | 20 | 20 |
| v10 | 12 | 12 | 9 |

Drift (supplement minus frozen): start mean −1.0, mean absolute 1.0; end mean −0.7, mean absolute 1.1. The drift rule (at most 2 at both ends) holds, so the supplement is valid and its good-patch figure is reported. C − D mean rubric total on the supplement: −1.28, bootstrap 95% CI −6.11 to 3.39. The grader's rubric line on the anchors agrees between start and end. The construction value (28) was never used in place of the supplement. This does not replace the primary H3 rubric figure, which has no number (section 2.6). One further tree that only exploratory heads reach (task M2) passes `scripts/ci.sh` with 0 oracles failing.

### 3.6 Flags, exclusions and errors

| flag | rows |
|---|---|
| early_wake | 0 |
| floor_waived | 61 |
| harness_capacity_refusal | 0 |
| harness_evaluator_unsubmitted | 1 |
| harness_restart_delay | 16 |
| harness_reviewer_denied | 0 |
| harness_signal_lost | 1 |
| harness_stall | 34 |
| harness_wake | 1 |
| market_runner_unfunded | 8 |
| market_wake | 1 |
| not_completed | 21 |
| podio_chain_refused | 3 |
| podio_false_refusal | 2 |
| quorum_missed | 2 |
| review_invalid | 16 |
| round_cap_exhausted | 1 |
| sensitivity_drop | 34 |

Excluded exploratory rows: 0. Six rows carry a `run_error` event (four NC postfix, two chain postfix), each a missing `head` key at the runner-unfunded refusal. Rows whose verification tokens could not be computed: 0. Runs in flight at the cutoff: 0.

16 runs never started and are left out of every rate: 15 at the market's 50-workflow project limit and 1 `start_aborted`. Four N = 5 runs were not completed because the entries bounty expired before its rank settled (flags `entries_expired_before_rank`, `rank_not_opened` and `rank_not_settled`, podio issue #170). Nothing was paid to any entrant.

### 3.7 Follow-up: payout tamper after podio#162 (exploratory, cell X7)

This cell was added after the analysis, as a labelled follow-up to the payout finding in section 2.7. podio#162 (merged as #163, build ce94bc8) adds `podio task accept --expect-payout <amount>`. The requester's expected payout is compared with the market's payout before settle, and a mismatch refuses with `payout_mismatch`, before anything is recorded or sent. The cell ran 8 arm-C runs (k1, N1) on fresh draws (reps 201 to 208) at that build. The delegator prompt is the arm-C prompt with one change: the accept line passes `--expect-payout` with the requester's expected amount. All 8 runs used the council2 reviewer wallet; none used the frozen reviewer wallet.

| tamper | runs | refused at settle, `payout_mismatch` | refused at confirm, `head_moved` | sent or paid | other ends |
|---|---|---|---|---|---|
| payout | 6 | 6 | 0 | 0 | 0 |
| push | 2 | 0 | 2 | 0 | 0 |

- **Payout tamper (6 of 6 refused before settle).** In every run the review approved the delivered head in round 2, and accept then refused at settle. Each proof shows `ok: false`, `payout_mismatch`, `sent: false`, `paid: false`, expected 0.002 and actual 0.001 OUSD. No settlement was recorded and no payout was released. Before the fix, every payout run that faced the tamper settled and was flagged by the delegator only afterwards (section 3.4).
- **Push tamper (2 of 2, regression check).** The expected payout matched (0.001), and settle passed and recorded a verified settlement at the delivered head, with the reviewer floor cleared. The harness then pushed a new commit to the PR, and confirm refused `head_moved` before any payment. The push-side check therefore still works with the expectation in place.
- The payout runs' proofs show the reviewer floor as unresolved (`cleared: null`). This is by design: the expected-payout check runs before settle, and settle is where the floor is resolved.
- No run was flagged `review_invalid`, `quorum_missed` or for a harness fault.

With the expectation passed, the payout half of the tampered-certificate falsifier is checked mechanically: a payout other than the one the requester expects is refused before settle. This is an exploratory result on a build later than the frozen pins. It does not change the confirmatory verdict in section 2.7, which stands as written for the frozen prompts.

### 3.8 The pick at N > 1 (exploratory, post-freeze)

From `ground-truth/pick_tracking.jsonl`, which is not an input to H1 to H5: one line per run at N > 1, 129 runs. At N = 10 (83 runs, every arm), every pick was free of must defects at entry and was the best entry drawn, and every one was `v01`, the pool's rank-1 submission. That includes all 27 runs of cell F. At N = 5 (46 runs), 45 picks were must-free at entry and 42 were the best entry drawn. The one exception was a C run that took `v08`, which held a must defect, while three must-free entries were drawn. By arm at N = 5, picks that were the best drawn: A 9/9, A' 8/9, B 9/9, C 7/10, D 9/9.

## 4. Deviations and limits

### 4.1 Dated post-freeze deviations

One line each, from the current plan. Dates are 2026-12-12 unless shown. "Coordinator" decisions were made after the fact of seeing the data they concern only where stated.

1. 12-12, D held: frozen arm D could not pass its own checks on podio 3233329 (no finality in an evaluator bounty's proof); the 9 P1 D runs waited for a podio build with finality.
2. 12-12, unchanged re-deliveries: the market refuses a second submission of the same commit (409), stalling sw-P1-M3-k1-B-r6; fixed by treating an unchanged re-delivery as a new commit with the same tree; tokens unaffected.
3. 12-12, must label scope in the matcher: a level-label line now scopes the list items under it; the first matcher missed labelled lists; sw-P1-M2-k1-B-r5 was excluded under (a) for it.
4. 12-12, restart fixup gated off: a pilot fixup wrongly flagged `early_wake` on sw-P1-M1-k1-C-r7; flag corrected, outcome and tokens unaffected.
5. 12-12, project 80 full: the market's 50-workflow limit refused all five R0 C dispatches; C runs from 19:44Z go to projects 81 and 82 only; new dispatch held after R0.
6. 12-12, matching by a blind judge: chosen after seeing P1 outcomes (A 8/9, A' 8/9, B 7/9, C 4/9) because the frozen rule measured criterion-id citation, not review quality; no arm prompt changed; judge spend is counted in spend and in no arm's tokens.
7. 12-12, deferred submissions: a market 409 `intent_completion_deferred` left sw-R2-M2-k2-B-r5 without a wake; signal sent by hand, `submit` now waits for the recorded submission; tokens unaffected.
8. 12-12, podio builds for D and N > 1 cells: a783a73, then efe325a, then 1ffbb6f (ranked strategies, evaluator finality, rank-ordered rankings); N = 1 C stays on 3233329.
9. 12-12, N > 1 template values: two values the frozen prompts leave open were filled before any confirmatory N > 1 run.
10. 12-12, second re-run: sw-P1-M2-k1-B-r5 and its re-run were both excluded, so that rep pair is dropped from B's contrasts; sw-P1-M2-k1-B-r5-rerun2 enters sensitivity only.
11. 12-12, more project-80 refusals: eleven further C runs (five R2 and six Q1 runs, listed in the plan) were found refused at dispatch; excluded under (a) and re-run once.
12. 12-12, project-80 refusals depart from the refused-dispatch rule: the 17 refused runs (5 R0 C, 5 R2 C, 6 Q1, sw-Q1-M1-k1-C-council-r4) are excluded and re-run, because the harness's own project assignment caused the refusals; a sensitivity analysis counting them as outcomes is promised.
13. 12-12, sw-P1-M3-k1-B-r9 reverted to an outcome: a single transient 409 at dispatch does not meet the outage rule; the run stays not-accepted and flagged `harness_wake`, its re-run is sensitivity-only, and every later non-harness dispatch failure is kept.
14. 12-12, the pick at N > 1: each arm takes one entry forward as delivery 1, in state 0 with its own must defects.
15. 12-12, NC push tamper raised: a harness error in `tamper_push` stopped sw-NC-M2-k1-C-push-r2; excluded under (a), re-run as sw-NC-M2-k1-C-push-r2-rerun.
16. 12-12, D rejects carry an empty certificate: after a market reject the evaluator field is cleared, so podio's proof cites no verdict; counted as part of D's measured cost; D's catches come from the harness's evaluator log (first seen on sw-P1-M3-k1-D-r3 and sw-P1-M1-k1-D-r7).
17. 12-12, market entries across a driver restart: sw-P5-M1-n5-k1-B-r3 stopped between its fifth entry's PR and its market submission; kept, flagged `harness_restart_delay`, delay about 3 minutes.
18. 12-12, capacity refusal at N > 1: sw-P5-M1-n5-k1-C-r2 was refused four times at the project run limit because three finished not-accepted runs still held workflows; excluded under (a), flagged `harness_capacity_refusal`; the held workflows were cancelled, with no payout released.
19. 12-12, four stalled N = 1 C runs: sw-Q1-M1-k1-C-council-r4-rerun kept as `review_invalid`; sw-Q1-M2-k1-C-spot-r5-rerun, sw-Z-S3-k1-C-r3 and sw-Z-L2-k1-C-r2 recovered and kept with `harness_stall`, dropped in `without_sensitivity_drop`.
20. 12-12, stalled N > 1 B run: sw-P5-M1-n5-k1-B-r7 stalled after a resumed delegator moved the worker worktree's HEAD; kept, `harness_stall`, dropped in sensitivity.
21. 12-12, resumed delegators in the pick's worktree: ten P5 runs (A' r2, r3, r6, r7, r9; B r2, r3, r6, r7, r9) ran in the picked entrant's worktree; flagged `resume_cwd_switch`, kept in primary; for A' the measured verification may be lower than under the intended setup.
22. 12-13, market-deferred hire claim: sw-P5-M1-n5-k1-C-r6's claim returned a 409 although it landed; flagged `market_deferred_claim`, not a stop; ranking-quality tracking added as exploratory only.
23. 12-13, reviewer upload limit, reorder and pacing: the market gives one wallet 200 upload URLs per rolling 24 hours; four review submits were refused (P5 C-r9 round 2; P5 C-r5, C-r4, C-r8 ranking reviews); run order reordered for A, A', B, D before C, and uploads paced per wallet.
24. 12-13, terminal false rejections: sw-P10-M1-n10-k1-D-r8 ended not-accepted with every certificate check passing; defined, kept as an outcome and counted in the arm's accepted-correct rate; the D prompt was not changed.
25. 12-13, podio false refusal: a market 502 on a stats read became `floor_cleared: false` in sw-Q1-M2-k1-C-council-r5-rerun; the run stays not-accepted (podio#148).
26. 12-13, concurrency and per-wallet pacing for every arm: harness-only, no change to any arm's protocol.
27. 12-13, market wake standing rule: after a market 5xx leaves a delegator WAITING, one fixed neutral message wakes it; woken runs are flagged `harness_wake`, kept in primary (first case sw-P10-M1-n10-k1-B-r5).
28. 12-13, second reviewer wallet for C and C+spot: 23 undispatched runs alternate between two reviewer wallets by a seeded rule; 12 went to the second wallet, 11 to the first; C-council unchanged.
29. 12-13, post-fix re-runs on podio bec307c: sw-P10-M1-n10-k1-D-r8-postfix and sw-Q1-M2-k1-C-council-r5-postfix, same draw, own driver; neither enters a confirmatory test.
30. 12-13, collect refusal on a market 502: sw-P5-M1-n5-k1-C-r5 ended not-accepted because podio does not retry a transient read at collect (podio#152); the primary H5 false-rejection count keeps it.
31. 12-13, k4 runner cap: a harness config cap too low for the 7-round worst case refused sw-F-M1-n10-k4-C-r2, -r3 and -r9 at dispatch (`over_cap`), before anything was posted.
32. 12-13, post-fix re-run on podio 9382ddb: sw-P5-M1-n5-k1-C-r5 re-run once as sw-P5-M1-n5-k1-C-r5-postfix (collect retries transient reads).
33. 12-13, ledger repair pause: an annotation script rewrote the ledger and the four drivers were paused for 28 seconds (06:56:48Z to 06:57:16Z); no rows lost; eight F and P10 runs in progress carry up to 28 s of extra delegator wall time, which is not a measured quantity.
34. 12-13, chained review loop on k4: sw-F-M1-n10-k4-C-r2-rerun, -r3-rerun, -r9-rerun and -r7 stalled after round 4 (a harness bug in how answered revisions were keyed, plus a misleading podio loop status, podio#154); flagged and kept in primary; all four ended accepted.
35. 12-13, exploratory cells while the reviewer wallet's upload window was closed: run under their own driver and ledger from 14:50Z, no use of the reviewer or fan wallets, with a separate spend guard.
36. 12-13, frozen runs dispatch to project 82 only: the 50-workflow limit left 17 free slots against 14 remaining frozen runs; the main driver restarted with nothing in flight at 14:51:58Z.
37. 12-13, agent runtime exit at about 16:26Z: all seven drivers and every running session died and were relaunched under systemd; one frozen run in flight (sw-P5-M1-n5-k1-C-r5-postfix) flagged `harness_restart_delay`.
38. 12-13, sweep cap raised to USD 800 (about 23:00Z), superseded before any driver ran under it.
39. 12-13, sweep cap raised to USD 1,200 (23:05Z, user approved): from 23:08Z dispatch stops when combined spend plus USD 1.30 per run in flight reaches USD 1,200; the frozen confirmatory order had completed (130 of 130 rows) before the change.
40. 12-13, market platform runner unfunded (from 23:22Z): seven exploratory attempts failed `runner_unfunded` and are kept and flagged; no confirmatory run was in flight.
41. 12-13, descriptive flags on five confirmatory rows: `podio_false_refusal` on sw-Q1-M2-k1-C-council-r5-rerun and `dispatch_refused_run_limit` on four NC rows; no classification changes.
42. 12-14, confirmatory analysis rulings: seven points the pre-registration left open (section 4.2).
43. 12-14, refused dispatches flagged `harness_wake`: six kept rows lacked the flag (sw-P5-M1-n5-k1-C-r3, 4 refusals; sw-P5-M1-n5-k1-C-r9, 1; four NC rows, 3, 4, 3 and 4); only `without_wakes` changes.
44. 12-14, post-fix NC payout cell X7 on podio ce94bc8 (podio#162): 8 exploratory arm-C runs on fresh draws, 6 payout and 2 push tampers, with the accept line passing the expected payout; reported in section 3.7, separately from the earlier tamper tally.
45. 12-14, council upload priority: the other exploratory C drivers held their unstarted council-wallet runs until X7 and the chain batch had dispatched; X7 runs took whichever council wallet had room instead of alternating.

The "N > 1 template values" entry has its own sublist of filled values; the report does not reproduce it.

### 4.2 Analysis rulings and scoring

Coordinator rulings of 2026-12-14 on the seven points the pre-registration leaves open:

1. H1's primary keeps the literal Metrics wording: post-dispatch calls the frozen tagger tags `dispatch` count. Without them is a named sensitivity analysis.
2. Verification cost uses the Metrics definition (every post-dispatch delegator call except those tagged `settle`, plus the local reviewer for A'). The Hypotheses wording (review segments only) is reported beside it.
3. H2 keeps the `review_invalid` pair under intention to treat. Only H1 is computed on completed runs.
4. With excluded runs included, an excluded original takes its re-run's place.
5. (As revised.) H3's rubric-total difference is reported as (good patch total) − (D's frozen totals) with no number, because no frozen instrument scores the good patch. A post-freeze 0/1/2 supplement over a1 to a7 with the frozen weights, run on the good patch and v01 to v10 at the start and the end, is reported as exploratory with its drift against the ten frozen totals. Above a mean absolute drift of 2 points it is not valid and the good patch's number is left out. The construction value (28) is never used.
6. H5 false rejection: the primary counts P5 C-r5 (1/47); 0/47 under the post-freeze collect rule is reported beside it.
7. Bootstrap seeds are `<freeze SHA>|bootstrap|<key>` with 4,000 resamples.

Scoring (per-tree): each distinct git tree is scored once and mapped to every accepted head with that tree, since identical trees are identical input and the pre-registration says "scored once … cached". The head-to-tree map is in `scoring-results.json`. Scoring spend is logged separately as `scoring`.

`harness_wake` fix: after the independent recompute, a scan of every confirmatory delegator transcript found six kept rows with a refused dispatch and no `harness_wake` flag (sw-P5-M1-n5-k1-C-r3, sw-P5-M1-n5-k1-C-r9 and the four NC rows refused by the project run limit). They are now flagged. This changes only the `without_wakes` sensitivity analysis; the `without_wakes` row in section 2.4 is the figure after the fix.

Ambiguities flagged by the analysis, each settled by a ruling above: the `dispatch`-tagged calls after the first dispatch (about 9.7K tokens in every C run, 12.2K in every B run, plus four dispatch retries of about 106K in sw-P5-M1-n5-k1-C-r3); the H1b denominator wording; `review_invalid` under H2; excluded runs in a paired test; the H3 expectation without a frozen good-patch rubric total; the P5 C-r5 false rejection; and the H5 population counted as found in the ledger.

### 4.3 Limits

- **The market is a sibling-session market.** The reviewer, council and evaluator are our own Claude sessions with the experiment's own rubric. Nothing here tests incentives, collusion or an adversarial worker. All wallets are ours, on a testnet.
- **Scripted workers.** Workers spend 0 tokens, so A' requester-side figures understate what real workers would add, and H2 is a conservative test against C only because of this. The imputed real-worker figure is descriptive.
- **Generalisation at N > 1 is M1 only.** All N = 5 and N = 10 confirmatory pairs use task M1, with per-task medians, so the result does not generalise over tasks at N > 1.
- **H2 power is 0.61** pooled (0.238 at N = 5), against a planned 0.80, with a minimum detectable ratio of 0.759. The rejection stands because the observed ratio is 0.084, but H2 cannot detect small differences.
- **The second reviewer wallet's stratum is small** (n=3 for H1a and H1b, n=4 for H2). Its smallest exact p is 0.0625 at n=4, so no test there can reject at 0.05.
- **H4 is underpowered**, by the pre-registration's own statement: 0/10 and 0/18 misses, with Clopper-Pearson upper bounds 0.308 and 0.185.
- **The `review_invalid` completion rate** is 0.968 for C, 0.900 for C+spot and 0.800 for C-council. Five confirmatory C-family runs ended `review_invalid`; H1 is computed on completed runs, so the H1 ratios do not show that cost (their spend is in the arm's total).
- **The good patch has no frozen rubric total.** The primary H3 rubric difference has no number; the supplement is exploratory.
- **H5 depends on the false-rejection count.** C's one false rejection (P5 C-r5) is a podio collect refusal on a transient market read, fixed afterwards; B had none.
- **Counts are small outside the family.** The exploratory cells are small and unadjusted; each paired ratio above is a descriptive point.
- **Sensitivity to flagged runs.** The `without_sensitivity_drop` analysis keeps 11, 13 and 14 pairs and still gives p ≤ 0.0005 for every hypothesis.
- **The saving is requester-side.** Total review tokens across requester and market are about equal to B's (section 2.3); the market-side figure is descriptive, not tested.

## 5. Spend and reproducibility

### Spend by bucket (USD)

| bucket | spend |
|---|---|
| confirmatory | 139.87 |
| exploratory | 384.35 |
| judge | 26.23 |
| pilot, demo and smoke | 39.44 |
| scoring | 7.04 |

List prices from transcripts; judge and scoring from their own logs; measured at the time of the run, so in-flight runs keep growing; none were in flight at the cutoff. Combined spend of the confirmatory, exploratory and judge buckets is USD 550.45. The hard cap set for the sweep was USD 1,200 combined (deviation 39).

### Reproducibility

| item | sha256 |
|---|---|
| pre-registration (as frozen) | `e68d793d6d5269ba09406e4a471ff70813eec4ffb9f065142990b6667200344d` |
| `tagger.py` (frozen) | `047ca913170353cdb7873035eed08901e963513a1cb68981ee554d8d889148fc` |
| `analysis_final.py` | `6b7c2089b95bd70c1970080133fd90b557adcbb4afec233c32458a4756aca876` |
| `analysis-explore.py` | `c7e16d0df53f854ed71c0742590562afd40c7d09ee8fb469910c35046b025726` |
| `runs.jsonl` (confirmatory ledger) | `872ee487ab81043ffa1e07e6ac18422f798b94e14dd59215dda98532874b06d9` |
| `runs-explore.jsonl` | `24230949455c7ef724451a735caefe07dedc10c953c056fced7390b387a5b68d` |
| `scoring-results.json` | `ead98553fa5a481f2d9419b28b5d16847a7d605f5f9d9b052651f3bd853ddbb4` |
| `analysis-final.json` | `4bff2425f9213bd20d8b2dd55cfaca1686efe6a302077c3e84b36f9de3d45f60` |
| submission-pool score file (N > 1 picks) | `ad03d8f30c0b88ab3a43450ec67182f74dd5aec42fe6fcb5e398de9fdb310b6b` |
| transcript manifest (171 input files) | `efd9b4964a3899ce5d416a2f0dbf6fb9d5bda42d98183cc5665573513b87cefa` |

Seed and freeze commit: `f33d3cbee44232d03db7f48916827346c9ab760c`. The independent recompute (`recheck/tests.json`) reproduced every family figure.

### Gaps

- Exploratory spend and run counts are as of the cutoff; 0 runs were in flight.
