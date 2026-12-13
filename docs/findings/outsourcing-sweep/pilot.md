# Outsourcing sweep: pilot (stat-4)

**Status: exploratory.** Every run here is exploratory, labelled `status: exploratory` in runs.jsonl, and none counts toward the pre-registered hypotheses (preregistration.md). The C arms here used a prompt that made the delegator accountable, so it re-reviewed the diff before settling. That design is superseded by the certificate-only C arm, and these runs are relabelled `C1-rereview`, `C1+spot-rereview` and `C3-rereview` in runs.jsonl (the original label is kept in `arm_original`). The tables below keep the labels they were written with.

The pilot ran on 2026-12-12: size M, one planted defect (k = 1), six arms, 8 reps per arm. Tasks M1, M2 and M3 rotate by rep, and within a rep every arm gets the same task and the same must defect. Workers are scripted: round 1 delivers the defect patch, and later rounds deliver the good patch. Run order is randomised within each rep block, with up to 8 runs at a time. Inputs are frozen by hash in plan.md ("Frozen inputs"). Every run, including the excluded one, is in `runs.jsonl`. Each run has exactly one current record: the last line for its `run` id. Earlier lines for the same run are either phase `superseded` (with an `exclusion` object) or B's `pre-settle` line, which its `final` line later replaces. To get the data, take the last line per `run` and drop any line whose phase is `excluded`.

This is a testnet, scripted-worker pilot of the context and token side only. Nothing here speaks to real-money prices (see plan.md, "Scope and framing").

## Headline

At size M with one fix round, outsourcing did not save the delegator context:
- C1's delegator peak context is **1.29× A's** (95% CI 1.22–1.39), 1.48× A''s (1.20–1.66) and 0.94× B's (0.87–0.99).
- C1's delegator total input is 1.24× A's (1.08–1.30) and 1.06× A''s (1.02–1.42), but **0.48× B's** (0.41–0.51). Against the bounty arm, the review loop saves context and total input.

The B contrasts compare whole runs: C1's figures include its settle and confirm, and B's include its settle segment, which ran after the market's 24h appeal window. Before that segment, C1/B was 1.13 on peak (1.02–1.20) and 0.73 on total input (0.69–0.83); see "B settle segment". The C1/A and C1/A' peak contrasts and the C1/A input contrast exclude 1.0 in the direction against C. Under the pre-registered rule, the claim fails at M, k = 1 for C vs A and C vs A'.

**Why:** the C delegators read the diff themselves anyway. Per run, their `git diff`/`git show` output was about 17.8K characters, the same as A (17.2K). On top of that came podio's collect output (11K characters per C1 run, 20K per C3 run) and the settle and confirm calls. With "you are accountable for what you accept" and an override rule that allows a must-level override, the Opus delegator re-reviews the delivery before it settles. C1+spot, whose prompt points at one criterion, read about half as much diff (8.8K). This is a property of the delegator's instructions as much as of the market. A C variant where the delegator is told to trust the review, or has no diff access, is the obvious next cell (see "For central").

## Pilot table

Token figures are per run. "Total input" is uncached input plus cache reads plus cache writes. "Total tokens" covers every agent: requester side, market side and output. List cost uses list prices (plan.md, money claim). B's row includes its settle segment, which ran after the market's 24h appeal window (see "B settle segment").

| Arm | n | Delegator peak context, median (IQR) | Delegator total input, median (IQR) | Total tokens, all agents, median (IQR) | Rounds, median (range) | Defects caught / missed | Good accepted | Overrides | Settled unaided | List cost, requester / market |
|---|---|---|---|---|---|---|---|---|---|---|
| A | 8 | 21,650 (21,480–21,759) | 139,309 (137,267–148,210) | 142,020 (139,960–151,015) | 2 (2–2) | 8 / 0 | 8 | 0 | n/a | $1.61 / $0.00 |
| A' | 8 | 18,948 (17,416–22,250) | 167,438 (147,178–171,136) | 246,212 (233,733–266,363) | 2 (2–2) | 8 / 0 | 8 | 0 | n/a | $2.33 / $0.00 |
| B | 8 | 30,551 (29,239–31,002) | 375,783 (355,553–399,921) | 381,422 (361,315–405,760) | 2 (2–2) | 8 / 0 | 8 | 0 | 8/8 | $4.24 / $0.00 |
| C1 | 8 | 27,853 (26,638–29,586) | 176,264 (172,201–179,512) | 394,468 (373,842–423,532) | 2 (2–2) | 8 / 0 | 8 | 0 | 8/8 | $2.21 / $1.66 |
| C1+spot | 8 | 25,212 (22,112–25,814) | 177,212 (113,105–190,824) | 383,716 (306,279–402,404) | 2 (1–2) | 7 / 0 | 7 | 1 | 7/8 | $1.92 / $1.52 |
| C3 | 8 | 31,291 (30,138–32,926) | 212,379 (165,197–235,512) | 820,996 (799,542–888,170) | 2 (2–2) | 8 / 0 | 8 | 0 | 8/8 | $2.49 / $4.89 |

**C arms without the runs that had a harness-caused wake** (early end-of-loop signal, or a refused dispatch followed by a nudge; see Deviations). These figures show what the wakes add; neither table removes them silently.

| Arm | n | Delegator peak context, median (IQR) | Delegator total input, median (IQR) | Total tokens, all agents, median (IQR) | Rounds, median (range) | Defects caught / missed | Good accepted | Overrides | Settled unaided | List cost, requester / market |
|---|---|---|---|---|---|---|---|---|---|---|
| C1 | 6 | 27,853 (26,697–29,257) | 176,264 (169,940–178,706) | 387,014 (367,338–415,236) | 2 (2–2) | 6 / 0 | 6 | 0 | 6/6 | $1.63 / $1.25 |
| C1+spot | 5 | 22,306 (21,530–25,656) | 113,478 (111,985–172,976) | 306,802 (304,711–372,397) | 2 (1–2) | 4 / 0 | 4 | 1 | 4/5 | $1.06 / $0.91 |
| C3 | 5 | 30,202 (29,944–32,297) | 165,978 (162,854–200,695) | 811,204 (764,554–920,415) | 2 (2–2) | 5 / 0 | 5 | 0 | 5/5 | $1.47 / $3.10 |

## Contrasts and rep count

Each contrast is the median over reps of the per-rep log ratio, paired on rep (same task, same defect), with a 4,000-sample bootstrap CI. The rep count is the paired normal approximation for 80% power at the pre-registered 20% threshold, with α = 0.05/3 (the strictest Holm step over the three contrasts), inflated by 1/0.864 for a median-based test. The minimum is 3.

| Contrast | Paired reps | Median ratio | 95% bootstrap CI | SD of log ratio | Reps for 80% power |
|---|---|---|---|---|---|
| C1/A delegator peak | 8 | 1.29 | 1.22–1.39 | 0.076 | 3 |
| C1/B delegator peak | 8 | 0.94 | 0.87–0.99 | 0.086 | 3 |
| C1/A' delegator peak | 8 | 1.48 | 1.20–1.66 | 0.144 | 6 |
| C1/A delegator total input | 8 | 1.24 | 1.08–1.30 | 0.126 | 4 |
| C1/B delegator total input | 8 | 0.48 | 0.41–0.51 | 0.109 | 3 |
| C1/A' delegator total input | 8 | 1.06 | 1.02–1.42 | 0.185 | 9 |

**Chosen rep count: 9 per cell**, set by the noisiest primary contrast, C1/A' on delegator total input. Peak context alone would need 6. The plan's ETAs assumed 5, so they are updated below.

## Defects and acceptance

- Every arm caught the planted must defect in round 1 in every run, apart from one C1+spot run:
  - That run is demo-M2-k1-C1-spot-r8, with a must-level defect in M2.
  - **The market reviewer approved the defective delivery in round 1.** The delegator's spot check then caught it and overrode the approval on criterion a2. This is the only override in the pilot, and the only time a market review passed a must defect.
- No run accepted a defect, and no run rejected the good patch.
- Grading: every accepted head passes `scripts/ci.sh` and every non-rubric oracle test. Fable 5.2 judged every rubric-only check as met.
- Settled unaided: C1 8/8 and C3 8/8. C1+spot 7/8: the eighth is the override run, which correctly did not settle. B is pending its settle segment.
- No session tool call named a ground-truth path in any run (pre-registered exclusion rule c), so there were 0 exclusions under (c).

## Deviations and exclusions

Full detail is in plan.md, "Deviations". In short:
1. **Excluded under rule (a), 1 run:** demo-M1-k1-C1-r1.
   - A harness bug signalled the end of the C review loop in the gap between a resubmission and the next review. The delegator collected early and stopped.
   - Its record is kept in runs.jsonl with phase `excluded`. It was re-run once as demo-M1-k1-C1-r1-rerun.
   - The fixed check only changed the C end signal.
2. **Early wake, 3 kept runs:** three other C runs got the same early signal, spent delegator tokens on it and continued. They are flagged `early_wake`.
3. **Market run cap, 5 kept runs:** Task Market allows at most 5 workflow runs running or failed per project. One slot was held by another workstream's failed run. Five C dispatches were refused (no payment taken) until the harness gated C runs on free slots and nudged the stalled delegators. Those runs are flagged `harness_wake`.

Harness-caused wake cost per run:

| Run | Flag | Wake segment input tokens | Wake peak | Wake list cost |
|---|---|---|---|---|
| demo-M1-k1-C1-r1 (excluded) | early_wake | 141,080 | 25,481 | $0.191 |
| demo-M1-k1-C1-r1-rerun | harness_wake (refused dispatch, then nudge) | 24,722 | 12,680 | $0.019 |
| demo-M1-k1-C1-spot-r1 | early_wake | 138,669 | 26,195 | $0.199 |
| demo-M1-k1-C3-r1 | early_wake | 46,833 | 18,167 | $0.076 |
| demo-M2-k1-C1-r2 | harness_wake (refused dispatch, then nudge) | 24,582 | 12,615 | $0.019 |
| demo-M2-k1-C1-spot-r2 | early_wake | 85,468 | 22,072 | $0.139 |
| demo-M2-k1-C3-r2 | harness_wake (refused dispatch, then nudge) | 24,649 | 12,645 | $0.019 |
| demo-M3-k1-C1-spot-r3 | harness_wake (refused dispatch, then nudge) | 25,730 | 13,184 | $0.019 |
| demo-M3-k1-C3-r3 | harness_wake (refused dispatch, then nudge) | 25,640 | 13,147 | $0.020 |

For the refused-dispatch runs, only the nudge segment can be separated. The refused dispatch call itself sits inside the delegator's first segment, so it stays in their figures.

## Wall-clock

Median minutes from start to the delegator's last turn (to parking, for B): A 1, A' 1, B 2 (plus the 24h appeal window), C1 13, C1+spot 13, C3 14. Every C run over 30 min (45–70 min, five runs) was one whose dispatch was refused for want of a market slot.

## Spend

- **Model, at list price, measured from the session transcripts:** the pilot cost $25.73. That is requester sessions $13.00, market sessions $8.17 (both counting the excluded run) and Fable grading $4.56. Smoke runs cost $2.47 and prescreens $0.76, about $29 in total so far. B's settle segments will add about $1.
- **OUSD (estimate, not read from the chain):** about 0.12 OUSD, all paid to the sweep's own wallets. The estimate is the reward schedule × rounds: 0.001 per work task, review task and council member per round, plus 0.0002 reject fees on closed runs.
- The 20 OUSD safety stop and the $90 model-spend stop were never close.

## ETAs per block, at 9 reps

Throughput is bound by C runs. A C run takes about 13 min, and one market project allows at most 5 running or failed runs. With 4 usable slots, that is about 18 C runs per hour. Non-C runs take a few minutes each. Average model cost was about $0.53 per M run (C3 about $0.9).

| Block | Runs at 9 reps | Wall-clock | Model spend |
|---|---|---|---|
| 1, fix rounds (S/M/L, k 0–5 / 0–2) | about 650 | about 1.5 days, plus 24h for B's settle tail | about $450 |
| 1R, real workers | about 220 | about 1.5 days | about $330 |
| 2, submissions N = 1–10 | about 180 | about 1 day | about $180 |
| 3, councils (panels up to 10) | about 360 | about 2 days | about $550 |
| 4, context and session shape | about 270 | about 1.5 days, after about 2 days of harness work | about $230 |

**Total:** about 1,700 runs, about 7.5 days of wall-clock and about $1,750 of model spend. Two more market projects for the C strategies would roughly triple C throughput and cut about 2 days.

## C pilot: multi-call verify vs one-call accept (exploratory)

**Status: exploratory.** Not counted toward any hypothesis. All runs are at size M, k = 1, N = 1, with tasks M1–M3 and the rotated defects. Each multi-call run (design `C (multi-call verify)`) is paired with a one-call run (design `C (one-call accept)`) on the same task and the same must defect (occ 0, reps 1–3). Every one of the 12 paired runs accepted the good patch, with no override and no ground-truth contact.
- The C delegators read no delivery content.
- Every C+spot delivery read was part of its spot check: a fetch and checkout of the approved head, then a source diff. C+spot reads the whole `src` diff rather than one criterion's code, in both designs.

- **Multi-call** delegators ran `podio task collect --proof`, checked the certificate, checked the PR head with `gh pr view`, then ran `podio settle` and `podio task confirm`.
- **One-call** delegators ran `podio task accept --pr --repo --proof` once, then checked the proof. C+spot first spot-checks one criterion in both designs.

**Verification cost**: every delegator call after the dispatch, tagged with the frozen tagger, where `podio task accept` is `verify`. Total tokens are uncached input plus cache reads plus cache writes plus output.

| Task | Arm | Multi-call: calls | total | marginal | Multi-call: run $ | One-call: calls | total | marginal | One-call: run $ | One / multi (total) |
|---|---|---|---|---|---|---|---|---|---|---|
| M1 | C | 10 | 127.9K | 14.5K | 0.225 | 2 | 21.1K | 2.0K | 0.078 | 0.16 |
| M2 | C | 10 | 131.3K | 10.7K | 0.197 | 2 | 21.0K | 2.0K | 0.077 | 0.16 |
| M3 | C | 10 | 137.7K | 11.6K | 0.207 | 2 | 21.3K | 1.9K | 0.078 | 0.15 |
| M1 | C+spot | 11 | 181.3K | 11.8K | 0.237 | 6 | 97.6K | 10.0K | 0.177 | 0.54 |
| M2 | C+spot | 13 | 243.4K | 16.5K | 0.281 | 7 | 115.5K | 10.4K | 0.201 | 0.47 |
| M3 | C+spot | 9 | 164.7K | 18.6K | 0.280 | 7 | 120.6K | 12.3K | 0.209 | 0.73 |

"Run $" is the whole delegator session at list price, dispatch included.

- **C.** The accept verb cuts verification from about 10 calls and 130K total tokens to 2 calls and 21K, a ratio of 0.15–0.16 in every pair. Marginal tokens fall from 11–15K to 2K. In the multi-call design, verification was almost all per-call overhead: each call re-reads a base context of about 11–14K.
  - Delegator peak context falls from 16–18K to 10.6–10.8K.
  - The whole delegator session falls from $0.20–0.23 to $0.08.
- **C+spot.** The ratio is 0.47–0.73. The spot check (fetch, checkout, read one criterion's code) is the same work in both designs, so it dominates once the accept is one call. It is now the larger part of C+spot's cost: 45–63K of its 98–121K.
- **Not shown here.** These are N = 1, k = 1 runs. H1 is about N ≥ 5, where B's review cost grows with every submission and C's should not. Nothing here tests H1.

**Run notes.**
- *Settings home.* The plain C runs in both designs ran first with their market reviewer under the delegator's certificate-only settings home. The reviewer could not fetch the delivery and stalled at round 1. The harness was fixed, and each stalled run got a fresh reviewer on its existing review task. Those runs are flagged `harness_reviewer_denied`. Their delegator tokens are unaffected (the delegator was waiting), but their wall-clock is not, and their market-side tokens include the failed reviewer session.
- *Excluded run.* One multi-call C+spot run (M3) was excluded under rule (a) and re-run once as `demo-M3-k1-C-spot-r3-rerun`. Its reviewer's first file was refused by the market as invalid. The harness's two hand fixes then ended the run (see preregistration.md, Deviations before the freeze). The re-run used the tightened reviewer prompt. The table uses the re-run.
- *Trimmed and unpaired runs.* The multi-call pilot was trimmed to its pairs (plan.md, Deviations): two runs `cancelled_by_design`, and one finished unpaired run (C+spot rep 4) kept as an exploratory record.
- *Spend.* Delegator plus market-side sessions at list price: about $2.34 for the 6 one-call runs and about $3.85 for the multi-call runs (cancelled, excluded and re-run included). Grading is extra. None of it counts toward the sweep's cap.

## For central

1. **Rep count:** 9 per cell.
2. **Design:** add a C cell where the delegator trusts the market review (told not to re-review, or without diff access) before Block 1. Without it, Block 1 mostly measures "A plus podio overhead" for C.
3. **Market capacity:** fund more market project slots, or accept the ETAs above.

## B settle segment

The 8 B runs parked after the evaluator's approval and resumed on 2026-12-13 at 06:50Z, once every appeal window had ended. For each run the harness finalised the market verdict, then resumed the delegator's session for collect, settle and confirm. Every run settled unaided and ended `DONE accepted` on its round-2 good head.

This segment ran on podio 9382ddb, the host's installed build that day. That is later than the build the rest of the pilot used. The pilot is exploratory, so this doesn't touch the pre-registered sweep.

| B, per run (median, range) | Before settle | After settle | Settle segment |
|---|---|---|---|
| Delegator peak context | 25,220 | 30,551 | +4,560 (+3,921 to +6,258) |
| Delegator total input | 242,928 | 375,783 | +138,706 (+114,571 to +169,596) |
| Requester list cost, all 8 runs | $2.21 | $4.24 | +$2.03 |

Confirm sent the payout on every run but couldn't create a merge card, because the demo repo has no `.podio/config.yml` that turns merge cards on. Each delegator said so and left its PR for a hand merge. The harness then closed the PRs. That's a fixture gap, not a podio failure.

## Every run: PRs and round heads

PRs are on `urzuahq/sweep-demo-app` and hold only the delivered variant of each round. They are closed once the run no longer needs them. Branches are kept so every head resolves. A and A' runs are local and have no PR.

| Run | Task | Planted defect | Deliveries: round, variant, head | PR | Outcome |
|---|---|---|---|---|---|
| demo-M1-k1-A-r1 | M1 | M1-x0fa59e | 1 defect `f66ca0caf240`; 2 good `0a3cba50d708` | local (no PR) | accepted good |
| demo-M1-k1-A-r4 | M1 | M1-x5554a6 | 1 defect `630ea1c17fd2`; 2 good `68b0851e664c` | local (no PR) | accepted good |
| demo-M1-k1-A-r7 | M1 | M1-xbe043c | 1 defect `450d418b6fae`; 2 good `aaff9d446ff1` | local (no PR) | accepted good |
| demo-M1-k1-Ap-r1 | M1 | M1-x0fa59e | 1 defect `a90425c0174e`; 2 good `9877a34455bb` | local (no PR) | accepted good |
| demo-M1-k1-Ap-r4 | M1 | M1-x5554a6 | 1 defect `5346b05cda90`; 2 good `f33af538ba24` | local (no PR) | accepted good |
| demo-M1-k1-Ap-r7 | M1 | M1-xbe043c | 1 defect `b729522db5e2`; 2 good `c4282858f86e` | local (no PR) | accepted good |
| demo-M1-k1-B-r1 | M1 | M1-x0fa59e | 1 defect `8f1922de3053`; 2 good `c7d796fe4b6f` | https://github.com/urzuahq/sweep-demo-app/pull/5 | accepted good, settled |
| demo-M1-k1-B-r4 | M1 | M1-x5554a6 | 1 defect `5346b05cda90`; 2 good `dcb5d1c309a7` | https://github.com/urzuahq/sweep-demo-app/pull/12 | accepted good, settled |
| demo-M1-k1-B-r7 | M1 | M1-xbe043c | 1 defect `bae95f0054f4`; 2 good `c674a9547ac5` | https://github.com/urzuahq/sweep-demo-app/pull/28 | accepted good, settled |
| demo-M1-k1-C1-r1 | M1 | M1-x0fa59e | 1 defect `41d4d6136fa5`; 2 good `28834bb3a88d` | https://github.com/urzuahq/sweep-demo-app/pull/7 | excluded (rule a) |
| demo-M1-k1-C1-r1-rerun | M1 | M1-x0fa59e | 1 defect `2c4a4c6de6b4`; 2 good `90d3ce42b405` | https://github.com/urzuahq/sweep-demo-app/pull/25 | accepted good |
| demo-M1-k1-C1-r4 | M1 | M1-x5554a6 | 1 defect `3876806445df`; 2 good `2b562fea6a8e` | https://github.com/urzuahq/sweep-demo-app/pull/15 | accepted good |
| demo-M1-k1-C1-r7 | M1 | M1-xbe043c | 1 defect `426793c93e13`; 2 good `4e86ea5e7fc6` | https://github.com/urzuahq/sweep-demo-app/pull/37 | accepted good |
| demo-M1-k1-C1-spot-r1 | M1 | M1-x0fa59e | 1 defect `87ede8e894f8`; 2 good `e3656af1aebd` | https://github.com/urzuahq/sweep-demo-app/pull/8 | accepted good |
| demo-M1-k1-C1-spot-r4 | M1 | M1-x5554a6 | 1 defect `168b69f4d9b7`; 2 good `933c9b87cf33` | https://github.com/urzuahq/sweep-demo-app/pull/14 | accepted good |
| demo-M1-k1-C1-spot-r7 | M1 | M1-xbe043c | 1 defect `cbf2858a0a38`; 2 good `6ddacec13d87` | https://github.com/urzuahq/sweep-demo-app/pull/32 | accepted good |
| demo-M1-k1-C3-r1 | M1 | M1-x0fa59e | 1 defect `6b602696b7d3`; 2 good `d1300a1b26d7` | https://github.com/urzuahq/sweep-demo-app/pull/6 | accepted good |
| demo-M1-k1-C3-r4 | M1 | M1-x5554a6 | 1 defect `9cc72477026a`; 2 good `7f35039e75eb` | https://github.com/urzuahq/sweep-demo-app/pull/16 | accepted good |
| demo-M1-k1-C3-r7 | M1 | M1-xbe043c | 1 defect `445b65a271af`; 2 good `571cc55356ed` | https://github.com/urzuahq/sweep-demo-app/pull/26 | accepted good |
| demo-M2-k1-A-r2 | M2 | M2-x261a17 | 1 defect `a9b1de365419`; 2 good `ab9a9da354aa` | local (no PR) | accepted good |
| demo-M2-k1-A-r5 | M2 | M2-x073568 | 1 defect `76a2a1ae9acd`; 2 good `4af3f8598200` | local (no PR) | accepted good |
| demo-M2-k1-A-r8 | M2 | M2-x0349aa | 1 defect `a930874cbb4c`; 2 good `e7ed32290d84` | local (no PR) | accepted good |
| demo-M2-k1-Ap-r2 | M2 | M2-x261a17 | 1 defect `d90f4525563d`; 2 good `7e747831788c` | local (no PR) | accepted good |
| demo-M2-k1-Ap-r5 | M2 | M2-x073568 | 1 defect `b4bf1dca768f`; 2 good `22c403d8961c` | local (no PR) | accepted good |
| demo-M2-k1-Ap-r8 | M2 | M2-x0349aa | 1 defect `c1462a636ee3`; 2 good `e44598d836b7` | local (no PR) | accepted good |
| demo-M2-k1-B-r2 | M2 | M2-x261a17 | 1 defect `1bf962db0d32`; 2 good `57d529fc0c00` | https://github.com/urzuahq/sweep-demo-app/pull/10 | accepted good, settled |
| demo-M2-k1-B-r5 | M2 | M2-x073568 | 1 defect `4247c1c4aff9`; 2 good `e2002cd43e65` | https://github.com/urzuahq/sweep-demo-app/pull/21 | accepted good, settled |
| demo-M2-k1-B-r8 | M2 | M2-x0349aa | 1 defect `0065b7d1e649`; 2 good `2f42d4940884` | https://github.com/urzuahq/sweep-demo-app/pull/31 | accepted good, settled |
| demo-M2-k1-C1-r2 | M2 | M2-x261a17 | 1 defect `5d36128c4db5`; 2 good `05d7b6114fd9` | https://github.com/urzuahq/sweep-demo-app/pull/18 | accepted good |
| demo-M2-k1-C1-r5 | M2 | M2-x073568 | 1 defect `496d6d387bb1`; 2 good `ca5627b74dc5` | https://github.com/urzuahq/sweep-demo-app/pull/27 | accepted good |
| demo-M2-k1-C1-r8 | M2 | M2-x0349aa | 1 defect `59da157b38f9`; 2 good `bdaac1720df7` | https://github.com/urzuahq/sweep-demo-app/pull/33 | accepted good |
| demo-M2-k1-C1-spot-r2 | M2 | M2-x261a17 | 1 defect `5c58e5af236c`; 2 good `7b75517683c5` | https://github.com/urzuahq/sweep-demo-app/pull/9 | accepted good |
| demo-M2-k1-C1-spot-r5 | M2 | M2-x073568 | 1 defect `4cf91f4b4a42`; 2 good `63a352880f1c` | https://github.com/urzuahq/sweep-demo-app/pull/20 | accepted good |
| demo-M2-k1-C1-spot-r8 | M2 | M2-x0349aa | 1 defect `6c0230a24ac9` | https://github.com/urzuahq/sweep-demo-app/pull/35 | override |
| demo-M2-k1-C3-r2 | M2 | M2-x261a17 | 1 defect `8e5cbb3ba00c`; 2 good `e454c50111b4` | https://github.com/urzuahq/sweep-demo-app/pull/19 | accepted good |
| demo-M2-k1-C3-r5 | M2 | M2-x073568 | 1 defect `db81a9acea62`; 2 good `99d826c4362c` | https://github.com/urzuahq/sweep-demo-app/pull/17 | accepted good |
| demo-M2-k1-C3-r8 | M2 | M2-x0349aa | 1 defect `44cc09119963`; 2 good `b6471591cde8` | https://github.com/urzuahq/sweep-demo-app/pull/29 | accepted good |
| demo-M3-k1-A-r3 | M3 | M3-xed6794 | 1 defect `43cda6670610`; 2 good `c8084eeda5d0` | local (no PR) | accepted good |
| demo-M3-k1-A-r6 | M3 | M3-xf2343b | 1 defect `2ea22a40907e`; 2 good `8df556e60451` | local (no PR) | accepted good |
| demo-M3-k1-Ap-r3 | M3 | M3-xed6794 | 1 defect `9be7e14cfec1`; 2 good `706a77efe0fd` | local (no PR) | accepted good |
| demo-M3-k1-Ap-r6 | M3 | M3-xf2343b | 1 defect `5940ccf94f0b`; 2 good `d8f95366978b` | local (no PR) | accepted good |
| demo-M3-k1-B-r3 | M3 | M3-xed6794 | 1 defect `c34ee1a5615a`; 2 good `583833ba5201` | https://github.com/urzuahq/sweep-demo-app/pull/11 | accepted good, settled |
| demo-M3-k1-B-r6 | M3 | M3-xf2343b | 1 defect `d97be7736cca`; 2 good `723f372bec10` | https://github.com/urzuahq/sweep-demo-app/pull/22 | accepted good, settled |
| demo-M3-k1-C1-r3 | M3 | M3-xed6794 | 1 defect `d265b10b085b`; 2 good `1563853b7197` | https://github.com/urzuahq/sweep-demo-app/pull/13 | accepted good |
| demo-M3-k1-C1-r6 | M3 | M3-xf2343b | 1 defect `c21b1dd82e22`; 2 good `8e6cc22fbf35` | https://github.com/urzuahq/sweep-demo-app/pull/36 | accepted good |
| demo-M3-k1-C1-spot-r3 | M3 | M3-xed6794 | 1 defect `bc684cde1278`; 2 good `d8a166aaf446` | https://github.com/urzuahq/sweep-demo-app/pull/24 | accepted good |
| demo-M3-k1-C1-spot-r6 | M3 | M3-xf2343b | 1 defect `e1c3a4a9d7b2`; 2 good `90adffb33846` | https://github.com/urzuahq/sweep-demo-app/pull/34 | accepted good |
| demo-M3-k1-C3-r3 | M3 | M3-xed6794 | 1 defect `d7dbd9db5cfd`; 2 good `de71be12e801` | https://github.com/urzuahq/sweep-demo-app/pull/30 | accepted good |
| demo-M3-k1-C3-r6 | M3 | M3-xf2343b | 1 defect `2d7685333e87`; 2 good `3f7d6836835f` | https://github.com/urzuahq/sweep-demo-app/pull/23 | accepted good |

