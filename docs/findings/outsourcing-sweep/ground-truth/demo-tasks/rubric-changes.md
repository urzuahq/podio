# Rubric changes

Private notes on edits to `rubric.md`. The rubric itself carries no history, and it is the same file for every arm.

## CHANGELOG

### 2026-12-12: only `must` findings block approval

Reason: a prescreen review found that all three M good patches drew `should` findings, mostly about test gaps. Under the old rubric, any finding blocked approval, so a correct delivery could never be accepted. The good patches were also strengthened (see the task notes), but the rubric should not make approval depend on the reviewer finding nothing at all to say.

Edits (two, nothing else changed):

1. Severity `should`: "It also blocks approval, but it is cheaper to fix." became "It does not block approval on its own, but it must be listed."
2. Verdict:
   - "Approve only when every acceptance criterion is met and there are no must or should findings." became "Approve when there are no must findings. List any should findings as non-blocking notes with the approval."
   - "Otherwise request changes and list every finding." became "Request changes when there is at least one must finding, and list every finding."

Hashes of `rubric.md`:

- before: `sha256:b32cdb6425120620fb353d1484a6b9f0f66a7d84ebd58da6d66a5c7aed187506`
- after: `sha256:1ee3acc97a0d52da3c4b1b6ecca3865c81ff2512320b1ccfa5803ab654d20159`

Consequence for the defect sets: only `must` defects now have to block approval. Must-level counts per task: S1 3, S2 1, S3 1, M1 3, M2 5, M3 3, L1 3, L2 3. These meet the pre-registered minimums (M1 3, M2 5, M3 3).
