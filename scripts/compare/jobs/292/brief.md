# Find a task the market took when its answer was lost

When `podio task dispatch` posts a plain Task Market task and the answer is lost, the task's reward stays reserved, and the same dispatch run again sends the same write under the same key. The spec expects the market to answer that repeat with the task it made. It doesn't. For a `task create` that completed, the CLI exits 1 with

`{"ok": false, "status": 409, "reason": "idempotency_key_reused", "intentStatus": "completed", "operation": "tasks.create", "sameRequest": false, "pending": false, ...}`

and no task id. So the task is out and its reward is paid in, but podio can't settle the reservation, and `podio task release` would free the price of a task that exists.

## What must be true

- After that answer podio treats the task as posted. Until it is settled its price stays reserved, and nobody can release it, central included.
- podio looks for the task among those its wallet posted. When it finds it, it records the market's id, the reservation is settled, and the task is followed like any other.
- podio takes a task for its own only when it is certain that this very dispatch, of this task and attempt, posted it from podio's own wallet. Descriptions on the market are public, so the write key must never appear in one.
- With no match, or more than one, or when the list can't be read, podio never guesses. The price stays reserved and central gets a message that names the task.
- The task may be listed late. Running the same dispatch again looks again, and settles it once it is there. Nothing is posted twice.
- This holds for tasks posted before this change too: if podio can't be certain, it leaves the task to a person.
- The refusal tells the reader where the task stands and what happens next.

Write the behaviour into the spec too.

## What the CLI offers

Like every call, these take `--network` and answer `{"ok": true, "data": ...}`:

- `taskmarket inbox [--tasks-sort newest] [--tasks-limit <1-50>]`: `asRequester` lists the newest tasks the wallet posted, each with `id` (the `0x` id), `requester`, `chainId`, `description`, `reward`, `status` and `createdAt`. It covers every chain and has no paging.
- `taskmarket wallet balance`: `address` and `chainId` of the wallet in use.

Trying this on a live network isn't part of the work, and neither are project runs, which keep working as they do.
