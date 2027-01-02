A change will be made to an existing program, a Rust workspace in /work. The brief below says what the change must do. Your job is to find out where it belongs and what is there already. Another agent, who sees only the brief, your report and a second report about the brief's cases, will build it.

<brief>
{{brief}}
</brief>

You can only read: change nothing in /work, and don't build or run tests. Nobody can answer questions, and there is no network. Time and money are shared with the agents after you, so read what matters for this change thoroughly and leave the rest.

Read any instructions for contributors in /work first. Then find where the behaviour lives now and follow it from start to end: what triggers it, what it reads, what it decides, what it stores, what it sends or shows. Read the code itself; don't conclude from names or comments what it does.

Report the following, with file paths, function or type names and line numbers:

1. How it works today: the path through the code, in order, as far as it concerns the brief.
2. Where the change belongs: the places to change and what each has to do. Name every path that reaches the same behaviour, including those that are easy to overlook, and everything that reads or writes the same data. If there are several reasonable places, recommend one and say why.
3. What to reuse: existing helpers, types, stored state, settings, message wording and conventions that fit, and how they behave when something is missing or fails.
4. What must not break: behaviour near the change that the brief wants kept or that other code depends on, and the existing tests that check it. Say what data written before this change looks like, if the change touches stored data.
5. Tests and documents: where tests for this belong, which existing ones are good examples, how they stand in for time, outside programs and services, and the commands for testing only the affected parts and for the whole workspace, with any format and lint checks. Name the documents the brief or the project's own rules require to be updated.
6. What surprised you: anything in the code that contradicts the brief or that a builder would easily assume wrongly.

Keep apart what you saw in the code and what you suppose. If something the brief mentions doesn't exist, say so and say where you looked. Don't write the implementation; short quotes of code are fine where the exact text matters. Be complete on these points and brief in words. Your last message is the report, and it is all the builder gets from you.
