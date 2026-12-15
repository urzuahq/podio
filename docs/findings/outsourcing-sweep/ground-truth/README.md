# Sweep ground truth

These files were held back from `data/` until the sweep ended. With them, anyone can map the opaque defect ids in `data/` to the planted defects, check the pre-registration's salted commitments, and redo the defect scoring. `SHA256SUMS` gives the sha256 of each file.

## Files

- `sanitize_data.py`: the script that wrote `data/` from the private ledgers, with the checker that failed on any leak. This copy differs from the one that ran (sha256 `6a72d0925e4330b72478b1b4b3db223b353f631877e7901b04ad0adab12f41b5`) in two ways. Its two literal wallet addresses are replaced by their role labels, the same rule the data follows. And one checker pattern that named the local temp-directory user id is generalized to `claude-[0-9]+`. It imports the sweep harness, which is not published, so it documents the sanitizing rather than running on its own.
- `defect-map.json`: each planted defect by task and by the opaque id used in `data/` (`d1`, `d10`, ...). It gives the defect's name, its salted id from the pre-registration, severity, class, rubric criterion, file and lines, description, whether CI catches it, its oracle test file, and whether it was retired before the sweep.
- `defect-ids.json`: the pre-registration's salt and its map from `task/defect-name` to the salted id.
- `manifest-map.json`: the pre-registration's private-file map. Each entry gives the opaque id (`gt-001`, ...), the path, the salt, the salted sha256 and the plain sha256. Its own sha256 is the one the pre-registration published (`c407bec8…2ca4`), and each salted sha256 matches its row in the pre-registration's private-files table.
- `pick_tracking.jsonl`: the held pick log, one line per N > 1 run. It records the entry the requester picked, its slot and pool rank, the best entry drawn, whether the pick was the best and free of must-severity defects, and the final outcome. It is exploratory, post-freeze, and not an input to H1–H5.
- `submission-pool-scores.json`: the frozen scores of the M1 submission pool (`v01`–`v10`). It gives the rubric scale and weights, the acceptability rule, the ranking, and per submission its rank, acceptability, CI result, per-criterion scores, weighted total, planted defects and a one-line summary. It is byte-identical to the input that `analysis-final.json` lists.
- `frozen-totals.json`: every value that `data/` held back from `analysis-final.json` and `analysis-explore.json`, keyed by its JSON path, with the source file's sha256. The sha256 matches the `original_sha256` in `data/MANIFEST.json`. It covers the per-anchor frozen rubric totals, the scoring supplement's per-submission drift and scores, the H3 pair totals and rank-1 totals, and the grader's rubric lines per scored tree.
- `scoring-results.json`: the blind grader's output. It maps each accepted head to its tree (`head_to_tree`), and gives per tree the oracle run (CI, failing oracles) and the grader's per-check result (`met`, with its reason), plus the anchor runs and the shuffled grading order. It is byte-identical to the input that `analysis-explore.json` lists.
- `demo-tasks/`: the 174 files the pre-registration committed to, at their committed paths. They are the good and defect patches with their manifests, the oracle tests, the submission pool and its scores, the adversarial material, the task templates, the rubric changes and the known issues. The e-mail addresses in them are fixture data on the reserved `.example` and `.test` domains.
- `grades.jsonl`: the inline `grade` block that `data/` dropped from each ledger row (last line per run; the exploratory ledger is cut at 2026-12-15T02:18:23Z, the data's cutoff). It holds the graded head, CI result, failing oracles and the rubric-line checks.

## Reproducing the defect scoring from `data/`

1. For a run in `data/runs*.jsonl`, read `task`, then map each `planted[].id`, `defects_caught[]`, `defects_missed[].id` and a defect-valued `accepted_variant` through `defect-map.json[task]` to the named defect.
2. `missed_must` is true when the accepted variant is a planted defect, or a pool entry, that carries a must-severity defect. For a planted defect, take its severity from `defect-map.json`. For a pool entry `entry:vNN`, take its `defects` from `submission-pool-scores.json` and their severities from `defect-map.json`. `correct_accepted` is the accepted variant being `good`, or an entry with no defects.
3. For a run's `accepted_head`, `scoring-results.json.head_to_tree` gives the tree. `trees[tree].oracle` and `trees[tree].grader.result` give the oracle and rubric-line checks behind the analyses' must-through and scored counts. For confirmatory runs, `grades.jsonl` gives the same checks inline.
4. The H3 rubric totals and the scoring supplement's anchor scores are in `frozen-totals.json`, at the same JSON paths as in the sanitized analyses.
5. To check the commitments, take each `manifest-map.json` entry and compute sha256 of the salt's UTF-8 bytes followed by the file's bytes under `demo-tasks/`. It equals the entry's `salted_sha256` and the pre-registration's published value. `sha256` is the plain hash of the file. Run from this directory, this prints `174/174`:

   ```
   python3 -c "import json,hashlib;m=json.load(open('manifest-map.json'));print(f\"{sum(hashlib.sha256(e['salt'].encode()+open('demo-tasks/'+e['path'],'rb').read()).hexdigest()==e['salted_sha256'] for e in m)}/{len(m)}\")"
   ```

## Not released

- The review-matching judge: its cache (`judge-cache.jsonl`), its prompt and code, and the certificate-check log. It matched review findings to defects for the analyses' caught counts, and is separate from the grader released here.
- The pre-registration council log and the pre-rotation file map. They are working records of the design review, superseded by the rotated `manifest-map.json` above.

