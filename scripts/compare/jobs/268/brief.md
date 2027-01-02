# Text from outside in podio's messages

The status page writes messages to the threads that own a task, a decision or a pull request, and adds lines to central's inbox. Threads act on a message by its `FROM:` header and by who sent it, and they trust what comes from the user. So a message must never let text that somebody else wrote pass for the user's words, and podio must not speak in the user's name when it reports something by itself.

## Text podio didn't write is data

This is text such as check names, branch names, reviewers' names, titles of pull requests, tasks and decisions, and what GitHub or `gh` answered. Wherever it appears in a message the page sends or in an inbox line it adds:

- It is on one line. Nothing in it can start a line of the message, whichever character a reader takes as a line break, and it brings no control characters.
- It is clipped to at most 200 characters.
- It stands in quotes, as data inside podio's own sentence.
- It is still there: the message goes on saying which check, branch, reviewer or title it is about, or what GitHub answered.

The same holds for a decision's offered reply that the user picks. The user chose it, but an agent wrote it, and the message should make that clear.

## The user's own words

What the user typed on the page (a note, or an answer in their own words) reaches the thread whole: not clipped, with its line breaks. But no line in it may read as a header. Every message has exactly one line that starts with `FROM:`, and that is the one podio writes at the top.

## Who a message is from

- A message about a failure or a delay that podio noticed by itself is sent from `kit/page`, not from `user/<login>`. An example is an approved pull request that still isn't merged. If central's inbox gets a line about it, that line is from `kit/page` too.
- The outcome of something the user did on the page (an answer, Done, Not doing, a note, a merge) is still sent from `user/<login>`.

Who gets a message, when it is sent and how it is retried stay as they are. Update the spec where it describes these messages, and add tests.
