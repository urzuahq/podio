A change will be made to an existing program, a Rust workspace in /work. The brief below says what the change must do. Your job is to work out exactly what it asks for, case by case, and how each case can go wrong. Another agent, who sees only the brief, your report and a second report about where the change belongs in the code, will build it.

<brief>
{{brief}}
</brief>

You can only read: change nothing in /work, and don't build or run tests. Nobody can answer questions, and there is no network. Time and money are shared with the agents after you. The other report covers the structure of the code, so read the code only as far as you need to settle what the brief's words mean in this program and what really happens in a case.

Go through the brief sentence by sentence. Every sentence that asks for something, forbids something, or says what stays as it is must appear in your list. For each, write:
- the requirement, in the brief's own terms, with the exact names, values, formats and wording it gives;
- the concrete cases: a starting situation, what happens, and what must be seen from the outside. Cover the ordinary case, both sides of each boundary, the exceptions, and the cases where nothing should happen;
- how an implementation could plausibly get it wrong, and a test that would show it.

Then look at how the requirements meet each other and the program's present behaviour: two rules that apply at once, one that ends while another holds, a rule that has to hold on every path and not only the obvious one.

For each behaviour ask these, and report only those that matter here:
- What happens when it runs again, when the program restarts in between, or when two things happen at once?
- What happens when a step fails halfway? Could something be recorded as done that wasn't, or be done twice?
- What if data is missing, empty, unknown, old, or written by the version before this change?
- When does remembered state begin, end and start afresh?
- Could a failure be silently taken for success?

Where the brief is open or seems to contradict itself, give the possible readings, and recommend the one that fits its words, its purpose and the program's present behaviour best. Mark it as your reading. Don't invent requirements: keep what the brief says apart from what you think is wise.

Put the cases most likely to be missed first within each part. Be complete on the cases and brief in words. Don't write the implementation. Your last message is the report, and it is all the builder gets from you.
