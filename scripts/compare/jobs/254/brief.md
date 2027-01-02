# An approved PR that is stuck gets unstuck, or its owner hears of it

A PR the person had approved sat unmerged for 50 minutes with every check green. GitHub held it as `BLOCKED`: a cancelled run of a required check sat beside a later successful run of the same check at the same head, and GitHub wanted both to pass. podio showed the card as awaiting, with nothing red, and told nobody.

podio should deal with this by itself. Both parts below apply to every approved merge card that isn't merged yet, whether podio merges it itself once it is green or has handed it to GitHub's auto-merge or merge queue.

## Re-run what blocks it

When GitHub says an approved PR is `BLOCKED` and none of its checks is still running, podio asks GitHub to re-run each run at the PR's head that ended cancelled or failed and was since replaced by a green run of the same check. It leaves the green ones alone.

It does this once per approval. If that doesn't get the PR merged, the owner hears of it as below.

## Tell the owner after 20 minutes

When an approved PR is still not merged 20 minutes after its approval, podio tells the card's owner, whatever the cause. That includes checks that are still running.

- The message goes to the owner the way the page's other messages to owners do. The person who approved has nothing left to do and isn't asked for anything.
- It names the PR, by its URL or as `owner/repo#number`, and says what the PR waits on as far as podio knows, such as the name of the check.
- It is sent once per approval, not on every pass of the watch.
- A PR that waits on purpose isn't stuck: one under a hold or an order (`podio pr hold`, `podio pr after`), or one stacked on another PR. Nobody is told about it while it waits. When the hold or the order ends, the 20 minutes start again from there.

What the watch does today stays as it is: how it merges, its re-runs of checks that are red now, its three-hour limit, and how it treats holds. Describe the new behaviour in the page's spec, and add tests.
