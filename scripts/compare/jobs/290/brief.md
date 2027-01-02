# A dispatched task counts against its strategy's budget

A strategy's `spend.budget` is checked today when podio confirms a payout and, at dispatch, only for a review loop. Two ordinary tasks that don't fit the budget together are therefore both posted, and by the time the second payout is refused its reward is already locked up on the market. Close that gap in `podio task dispatch`.

## What must be true

**Every dispatch is checked.** A task goes out only if its price fits `spend.budget` beside what the strategy's tasks on that network have paid and what they may still cost. A task's price is what confirm counts for it: its reward and the rewards of its reviews. One that doesn't fit is refused like other budget refusals, with the reason `over_budget`, and nothing is posted.

**Dispatches at the same moment can't both pass.** Two dispatches from different threads must not both take the same room.

**A price is held for as long as the market may hold or pay it, and then freed.**

- It is freed when the task is cancelled, or when the market says that it expired, for example because nobody claimed it.
- It is freed when the post failed and podio can be sure that nothing was posted, for example because the market refused it.
- When podio can't tell how a post ended, the price stays held. That covers a timeout, a server error, an answer that doesn't say, and a podio that died while it was posting.

What was paid stays spent.

The Task Market CLI reports a failure as JSON with `ok: false`, an `error` and, when it has them, `status` and `pending`. A 4xx `status` such as 402 with `pending: false` means that the market refused the call.

**Running a dispatch again still works.** As `spec/task.md` says, it re-presents the same write under the same key instead of making a second one. That also holds after a post whose end podio couldn't tell, and the task is still paid for and counted only once.

**Real money needs a budget.** On a network with real money, a strategy with no budget set for that network is refused before the market is called. Test networks, such as `base-sepolia`, still need none.

Confirm keeps its own check.

Say in the spec when a price is held and when it is freed, update what the config keys' descriptions say about the budget, and add tests.
