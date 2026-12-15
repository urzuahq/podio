# Sweep data (sanitized)

Per-run records and analysis outputs of the outsourcing sweep, sanitized for publication by a script whose checker passed on every file; the script is published with the ground-truth release, since it names the defects it maps. `MANIFEST.json` gives the sha256 of each original and of its sanitized copy.

## Files

- `runs.jsonl`: the confirmatory ledger, one line per run (the last line written for each run). Rows with `status` `sweep` are the confirmatory runs. Pilot (`demo-*`) and smoke runs are also included, with `status` `exploratory` or `cancelled_by_design`.
- `runs-explore.jsonl`: the exploratory ledger, one line per run, for runs that ended by the cutoff 2026-12-15T02:18:23Z, when the last exploratory run had ended and no driver had anything left to dispatch (the same cutoff as `analysis-explore.json`). It also holds a stub for each of the 15 runs that never started because every candidate project was at the market's 50-workflow limit (`not_run`); these have no outcome and are left out of every rate. One more stub, reason `start_aborted`, covers ex-X2-Cspot-M1-k1-C-spot-council2-r101, whose state began and ended in 12 s on 2026-12-13 at 14:43Z on project 80 with no events, no workflow and no ledger row.
- `analysis-final.json`: the frozen confirmatory analysis (H1a, H1b and H2 with Holm; H3, H4 and H5; sensitivity analyses; scoring; market-side review tokens and the social cost line).
- `analysis-explore.json`: the exploratory, descriptive results (cells, ratios, strata, controls, flags, spend).

## Run record fields

- Identity: `run`, `tid`, `cell`, `xcell` (exploratory cell), `group`, `arm`, `task`, `size`, `k` (defective deliveries planted before the good one), `n` (entrants), `rep`, `block`, `index`, `seed`, `status`, `phase`.
- Timing: `start`, `end`, plus `at` on every nested event.
- Panel: `reviewer_wallet`, `members`, `reviewers` (role labels such as `podio-reviewer`, `council1`, `fresh3`), `floor_waived`, `reviewer_model`, `delegator_model`, `strategy`, `project`.
- Outcome: `accepted_head`, `accepted_variant`, `correct_accepted`, `missed_must`, `false_rejections`, `defects_caught`, `defects_missed`, `rounds`, `pick`, `draw`. Variants are `good`, `entry:v01`–`v10`, or an opaque defect id.
- Deliveries: `deliveries` (round, head, variant, PR, time), `states`, `prs`, `entrants` (slot, entry, wallet label, head, PR, submission id).
- Market: `market` (workflow run, task ids, submissions), `award` (wallet label, submission, receipt tx), `entries_payout`, `hire_accepted`.
- Tokens: `tokens.requester`, `tokens.delegator` and `tokens.market`, each with uncached input, cache reads, cache writes, output, peak context, list cost in USD and the number of sessions. `sessions` holds the role, model and per-segment timing and turns.
- Review matching: `matches` (per round: source, state, criteria needed and named, `judge` with opaque defect ids and whether a must finding described them).
- Flags: `harness_*`, `review_invalid`, `early_wake`, `market_wake`, `sensitivity_drop`, `sensitivity_only`, `exclusion` (with reason), `rerun_of`, `second_rerun`, `postfix_pin`, `podio_false_refusal`, `dispatch_refused_run_limit`, `market_runner_unfunded`, `podio_chain_refused`, `quorum_missed`, `not_completed`, `market_outcome`, `market_cancel`, `round_cap_exhausted` (the loop's round cap left no round for the good variant), `tamper` and `tampered`, `control`, `prompt_variant`, `strategy_note`, `note`, `parked`, `not_run` (reason `project_workflow_limit` or `start_aborted`, project, time; the run never started), `entries_expired_before_rank` (an N = 5 entries bounty expired before its rank settled: expiry, rank times, settlement receipt, escrow held, confirm attempts), `rank_not_opened` (the workflow failed at rank), `rank_not_settled` (the rank expired without an award).
- Negative-control result: `nc_result` on tamper runs: `evaluable` (it faced its tamper check), `caught` (a certificate check refused it before payment), `settled`, `flagged_after_settle` (the delegator objected only after payment), `refused_before_settle` (the accept stage and reason of a refusal before payment, with sent and paid), `how`, `note`. A tamper run without `nc_result`, or with `evaluable` false, is not evaluable; its flags say why.
- `ground_truth`: whether any session reached a ground-truth path (`attempts`, `reached`).

## What was removed

- Defect names and descriptions: every defect id is reduced to its opaque form (`d1`, `d10`, ...).
- Free text that can quote a review or describe a defect: delegator closing text, review findings and quotes, grader reasons, raw CLI replies and error text.
- Local paths: worktree paths are dropped, and transcript and input paths are reduced to their file names.
- Wallet addresses: replaced by role labels.
- Held for the release commit, because they reveal the frozen ground truth: per-submission frozen rubric scores and totals, the per-submission drift of the scoring supplement, and the grader's rubric-line results. The aggregates stay (supplement mean drift, validity, the good patch's supplement total, and must-clean counts).
