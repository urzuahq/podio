# Tell the owner and central when a tapped card fails later

When somebody taps Merge or Approve and merge on the status page, the work often isn't finished at once. podio keeps the tap and finishes it once the checks are green, a GitHub limit lifts or the PR below it in a stack merges, or GitHub finishes it through its merge queue or auto-merge. By then the person has left the page and believes it is done.

If such a card then fails, for example because a check is still red after the approval and one re-run, in most cases nobody hears of it. The card says so, and that is found by chance, perhaps half an hour later. Change that.

## What must be true

- Whenever a merge or approval that podio or GitHub was still finishing for a tap ends without a merge, the task's owner and central are both told, in their threads, within seconds. This covers podio giving up on it, the merge queue dropping the PR, auto-merge being turned off on GitHub, and the PR's base closing unmerged.
- For central, a line in its inbox isn't enough where its thread can be messaged, also when the owner got the message.
- The message names the PR by its link and says why it failed, as the card does.
- Each failure is told once, however often podio looks at the card and however it is run.
- A card podio marks failed counts as ended, even if podio tries it again later.
- A central that owns the task itself gets one message, not two.

## What stays as it is

Apart from central always being told, the rules `spec/page.md` has for what the page sends apply here too:

- who is told when the task has no owner, or its owner can't be told;
- what goes to central's inbox when its thread can't be reached or `central_wake` is `never`.

A card that merges in the end causes no such message. Nothing changes in what is merged, or when.

Bring `spec/page.md` up to date with the new behaviour, and add tests.
