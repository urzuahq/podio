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
