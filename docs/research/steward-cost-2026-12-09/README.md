# Steward cost: one shared steward vs one per PR

## Question

A steward is a Claude Code session that watches a pull request until it merges: it rebases, fixes conflicts, pushes, and re-runs checks. Is it cheaper and faster to run one steward for a batch of PRs, or one steward per PR?

## Method

Source: one scope's Claude Code transcripts, 2026-11-27 to 2026-12-09, all Sonnet 5.5. Two Opus 5.5 sessions found in the same transcripts are excluded.

- **Finding sessions** (`find.py`). A session counts as a steward if one of its first 60 transcript lines is a non-meta user message that starts with, or whose first 600 characters mention, the word "steward". It takes `--roots` and `--project-filter`.
- **Cost** (`an.py`). For each session, each distinct assistant message id is counted once, using the `usage` block of the transcript. Cost is input, output, cache-read and cache-write tokens times the per-model price. Peak context is the largest input + cache read + cache write on any turn. Compactions, `git push` calls, and merge-main or rebase commands are counted from the tool calls.
- **Comparison** (`cmp.py`). Groups sessions into shared (one session handling several PRs, listed in `groups.json`) and per-PR (one session, one PR), joins them to PR outcomes in `prs.json`, and prints cost per PR and per merged PR, time from PR open to merge, token mix and context size.
- **Prices** (USD per million tokens, `P` in `an.py`), checked on 2026-12-09 against the Anthropic list prices:

| Model | Input | Output | Cache read | Cache write 5m | Cache write 1h |
|---|---|---|---|---|---|
| Sonnet 5.5 | 2 | 10 | 0.10 | 2.50 | 4 |
| Opus 5.5 | 4 | 20 | 0.20 | 5 | 8 |
| Haiku 5.5 | 0.10 | 0.50 | 0.01 | 0.125 | 0.20 |

No price needed changing. Haiku 5.5 is priced higher above 100K-token prompts; no Haiku session is in the data.

## Reproduce

```
python3 cmp.py .
```

`sessions.json` and `prs.json` are the per-session and per-PR results with session ids, PR numbers and domain names replaced by `s01..`, `pr001..` and `domain-a..`. PR titles, authors and transcript paths are dropped. `groups.json` names the shared sessions, the batch steward, and the excluded sessions. To redo the collection on your own transcripts:

```
python3 find.py --roots <dir>... --project-filter <substring> > sessions.txt
python3 an.py sessions.txt sessions.json --repo owner/name
```

## Results

| | Sessions | PRs | Merged | $ per merged PR | Median open to merge |
|---|---|---|---|---|---|
| One batch steward, 12-09 | 1 | 13 | 13 | 0.34 | 0.2 h |
| Per-PR stewards, 12-05 and 12-06 | 15 | 15 | 15 | 0.53 | 0.4 h |
| Per-PR stewards, all periods | 60 | 59 | 55 | 1.41 | 1.9 h |

- **Fixed cost per steward.** A fresh steward starts at about 65k tokens of context (median first turn 65k) and the cheapest per-PR session cost $0.19. Every extra steward pays this again.
- **Idle stewards rewrite the cache.** From 12-07 a merge queue held PRs open, and idle per-PR stewards re-wrote their cache each time they woke: 187k cache-write tokens per PR (12-07 to 12-09), against 17k for the batch steward. The collected data gives 187k for that period, not 186k.
- **A shared steward's context grows with the batch.** The batch steward went from 63k to 252k tokens over 13 PRs, about 14.5k per PR, with no compaction.
- **Coverage mattered more than the bill.** Per-PR stewards were not visible to a central view. PRs with merge conflicts had no steward, and duplicate stewards were started for the same PR. This is an observation from the operation, not something the data files record.
- **The spend ledger overstated steward cost about 10x.** The ledger recorded $5 to $10 per steward; the measured median per-PR session is $0.94. The ledger is not part of this dataset.

## Caveats

- One real batch run, 13 PRs. The comparison with per-PR stewards rests on a single batch.
- The PR mix differs between periods. 12-05 and 12-06 PRs had a median of 4 commits; the batch had 2.
- A merge queue was introduced on 12-07, which lengthens time to merge for per-PR stewards after that date and confounds the open-to-merge comparison. Only 12-05 and 12-06 are a like-for-like week.
- Time to merge is PR open to merge. `cmp.py` also prints steward start to merge (median 0.6 h for the batch).
- A steward is identified by the word in its first message. Sessions that don't use it are missed.
- Costs use list prices and the 5-minute or 1-hour cache-write split recorded in the transcripts; no discounts or batch pricing.
- `cmp.py` drops six sessions started on 12-09 at 15:xx from the per-PR groups because their PRs are still open.
