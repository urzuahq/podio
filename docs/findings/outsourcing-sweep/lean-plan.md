# Lean sweep plan (for the coordinator, not central)

The cells, reps and power reasoning are in preregistration.md (Design). This page covers cost, wall-clock, ETA and what would cut them.

## Runs

- **268 runs**, about 295 with re-runs, in 8 groups: P1, P5, P10, F, R0/R2, Q, Z and NC.
- **Arms:** A, A', B, C, C+spot, C-council and D.
- **Sizes:** S, M and L.
- **N:** 1, 5 and 10.
- **Planted fix rounds:** k = 0, 1, 2, and 4 in the flagship F (C via the C-chain).
- **Reps:** 9 in the confirmatory and flagship cells, 5 elsewhere, 6 negative controls.

## Model cost at list price (estimate)

Per run, from the pilot ($0.53 per M run at N = 1) scaled by the diffs each role reads:

| Runs | Per run | Subtotal |
|---|---|---|
| P1: 45 runs, N = 1 | about $0.60 | $27 |
| P5: 45 runs, N = 5 (the ranking reviewer, evaluator, B/A delegator or A' local reviewer reads 5 diffs) | about $1.70 | $77 |
| P10: 45 runs, N = 10 | about $3.20 | $144 |
| F: 27 runs (N = 10, up to 7 deliveries) | about $4.50 | $122 |
| R0/R2: 40 runs | about $0.60 | $24 |
| Q at N = 1: 10 runs | about $1.00 | $10 |
| Q at N = 10: C+spot 5 runs at about $3.50 | | $18 |
| Q at N = 10: C-council 5 runs at about $8 (3 members each reading 10 diffs) | | $40 |
| Z: 40 runs, S about $0.40, L about $1.00 | | $28 |
| NC: 6 runs | about $0.60 | $4 |
| Grading: about 60 distinct heads, Fable, cached | | about $15 |

**Total: about $510, or about $560 with re-runs.** Market-side tokens are about 40% of that.

**OUSD:** about 0.004 per N = 1 C run, up to about 0.02 per N = 10 C-chain run. About 1.5 OUSD in all, well under the 20 OUSD stop.

## Wall-clock

Where the time goes:

- **C at N > 1: about 1.5–2 h per run.**
  - The entries bounty can't close early; the rank step opens at its deadline, which is 1 h minimum (workflow durations are whole hours).
  - The ranking takes about 10 min.
  - Each loop round takes about 13 min.
  - There are 46 such runs (P5, P10, F, Q at N = 10).
- **C at N = 1: about 15–25 min per run.** There are 39 such runs, NC included.
- **Market slots are the bottleneck for C.** Each project allows 5 runs running or failed, and we use 4. With the two extra projects that leaves 12 slots, for about 46 × 1.75 + 39 × 0.35 ≈ 94 slot-hours, or **about 8 h**. On project 80 alone, about 24 h.
- **B and D are plain tasks with no project slot.** With appeal_window 0.1 h, the appeal adds about 6 min instead of 24 h, and the B appeal runs in parallel with everything else.
- **Local sessions:** about 295 runs at about 25 min median with 10 concurrent sessions is **about 12 h**. N = 10 runs are the long ones.

## ETA

- **Harness work before the sweep: about 1 day.**
  - N > 1 scripted pools;
  - findings-dependent workers;
  - the ranking reviewer and evaluator roles;
  - `worker deliver --all` and `review --all`;
  - the frozen tagger in the driver;
  - the certificate re-derivation;
  - NC tampering;
  - the `entries: N` strategies once podio has them (projects 81 and 82, the per-project C strategies and the slot gate are done);
  - the harness steps from the probe (owner payout confirm, scripted hire accept) and `review_invalid` for D's evaluator path;
  - the sweep prompts in `prompts/` adopted by the driver (arm-B, delegator and local-reviewer differ from the pilot's);
  - the appeal_window full-flow check is done (6m07s).
- **Sweep:** about 12–14 h of wall-clock with 3 projects and 10 concurrent sessions, so **within 2 days of the freeze, including the harness day.**

## What would cut it

- **A fourth and fifth project** take C's slot time from about 8 h to about 5 h, which matters once local concurrency is raised.
- **Local concurrency 10 → 16** cuts the sweep to about 8 h. The machine has the headroom; model rate limits are the open question.
- **A shorter entries window** isn't possible: whole hours, 1 h minimum. Starting every N > 1 C run first in its block hides most of it behind the A, A' and B runs.
