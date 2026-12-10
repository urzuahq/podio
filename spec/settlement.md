# Settlement v1

Status: draft. Schema: [`schema/settlement.v1.schema.json`](../schema/settlement.v1.schema.json).

A domain hands a piece of work to a short-lived task agent. The task agent ends with exactly one settlement: a JSON object the domain can route on without reading prose or redoing the work. The same document settles work bought from an outside agent, where it also decides payment.

## Outcomes

| `outcome` | Required | Meaning | The domain's next step |
|---|---|---|---|
| `done` | `summary`, `pr`, `receipts` (at least one) | The work is finished at the exact PR head. | Verify the receipts against `pr.head` ([receipt.md](receipt.md)), then the PR flow. |
| `partial` | `summary`, `left`, `reason` | Some of the work is finished; `left` lists what isn't. | A follow-up task for `left`. |
| `blocked` | `reason`, `needs` | Nothing usable; the agent says what it would need. | A decision, an access grant, or a message to whoever owns `needs`. |

A task whose premise turns out to be wrong is `blocked` with `needs.kind: decision`.

`done` must not carry `left` or `needs`. `partial` must not carry `needs`. `blocked` must not carry `receipts` or `left`. A `partial` may carry `pr` and `receipts` for the part that is finished.

## Fields

- `settlement`: the format version, `1`.
- `task`: the id the domain gave the task.
- `agent.id`: who did the work. `agent.model` is the model, when one did. `agent.key` is the agent's public signing key (`ed25519:` and the base64url key without padding) for agents that sign their receipts.
- `at`: when the agent settled, RFC 3339.
- `summary`: what changed, in a few sentences.
- `pr.url` and `pr.head`: the pull request and its exact head commit, 40 or 64 lowercase hex characters. A settlement never names a branch alone: a branch can move after settling.
- `receipts`: receipt ids (`sha256:` and 64 hex characters) for the checks the agent ran.
- `left`: the parts not done, one item each.
- `reason`: why the agent stopped.
- `needs.kind`: `access`, `decision`, `other_domain`, `information` or `other`. `needs.detail` says exactly what.

No other fields are allowed, so a typo fails validation instead of being ignored.

## Rules

1. A settlement is a claim. `done` counts only once its receipts verify against `pr.head`, and, where the repo has CI, its required checks are green at that same head.
2. The domain may audit any `done` by re-running a receipt (see [receipt.md](receipt.md#audits)). A failed audit turns the task back into `partial`.
3. For outside agents, `done` and verified releases payment, `partial` releases part by what verifies, and `blocked` refunds.

## Settling

`podio settle <settlement.json> --pr OWNER/REPO@<sha> [--repo <checkout>] [--receipt <file>]... [--full]` checks the settlement at that exact head and prints one line, the agent CLI contract's base report (RFC-5 §4):

```json
{"status":"failed","receipt":"r_…","next_action":"podio receipt show r_…","next_action_reason":"receipt sha256:3f1c9a0e7b2d: its command exited 1","next_action_inputs":[]}
```

| `status` | When | Exit |
|---|---|---|
| `verified` | `done`, and every step below holds | 0 |
| `failed` | `done`, and a step doesn't: a receipt is missing, tampered, failed, from another repo or another tree, or the settlement names another head | 1 |
| `partial` | `partial`, passed through | 3 |
| `blocked` | `blocked`, passed through | 4 |

Without `--pr`, `podio settle FILE` keeps the running engine's form (a `settlement` event, `{task, outcome, verified, problems, audit, next}`) until that engine moves to this one. Exit 2 means the command itself was refused (an unreadable or invalid settlement, a bad `--pr`). `next_action` is `podio receipt show <id>` for every status but `verified`, where it and `next_action_reason` are null. `next_action_reason` is the first failed step on `failed`, the settlement's `reason` on `partial`, and `needs <kind>: <detail>` on `blocked`.

The steps: `pr`, when the settlement names a PR, holds when its repo and head are the `--pr` ones; one `receipt` step per cited id holds when the receipt verifies for the head ([receipt.md](receipt.md#verifying-a-receipt-against-a-pull-request)). A receipt is the `--receipt` file whose `id` is the cited id, else the one recorded in the scope (`proof.receipt`). Receipts a `partial` cites are checked the same way and recorded, but don't change its status.

## The settlement receipt

The id in the report names a settlement record, kept in the scope's store as a `settlement.record` event keyed by the id ([state.md](state.md#events)). `podio receipt show <id>` prints it; `--full` prints it instead of the one line.

- `record`: `1`. `id`: `r_` and the hex SHA-256 of the record without `id`, serialized as in [receipt.md](receipt.md#the-id).
- `task`, `outcome` (the agent's) and `status` (the report's).
- `executor`: `{id, model, trust}`; `trust` is `receipts` (RFC-4 §4).
- `repo`, `head` and `tree`: the PR head checked and its tree, null when it couldn't be read.
- `steps`: `{step, ok, problems, evidence}`, plus `receipt` on a receipt step. A receipt step's evidence is the receipt's `tree`, `command`, `exit_code`, `duration_ms` and `output_sha256`, or null when there was no receipt.
- `reason`: the report's `next_action_reason`.
- `settlement`: the settlement as given.

Settling the same settlement at the same head again gives the same id and keeps one record. Audits and cost are not on the record yet.
