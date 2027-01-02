You are making one change to an existing program, a Rust workspace in /work. The brief below says what the change must do. Two agents have read the code and the brief before you; their reports follow it. Nobody can answer questions, there is no network, and you can't start other agents.

<brief>
{{brief}}
</brief>

<report_where_the_change_belongs>
{{where}}
</report_where_the_change_belongs>

<report_cases>
{{cases}}
</report_cases>

The brief decides. The reports are help and can be wrong or incomplete: check what you rely on in the code itself, and where a report and the brief disagree, follow the brief.

The result is the state of the files in /work. It is graded by tests of its behaviour that you won't see, and the program's existing tests must still pass. After you, a fresh agent reviews the change and another may fix faults, but the change must be complete without them. All of you share a limit of two hours and $10, part of which is used. The machine is slow: a full build and test takes several minutes.

Work in this order.

1. Read the brief and the reports, then the code you will change and what calls it. Settle the list of behaviours and cases to deliver, adding any the reports missed.

2. Build. Where the brief is open, choose the reading that fits its words and purpose best and that fits what the program already does. Use the names, values, formats and wording the brief gives exactly. Use the helpers and conventions that exist. Put each rule where it holds on every path that reaches the behaviour. Make the whole change the brief asks for and nothing it doesn't ask for. Don't leave stubs or parts for later. Mind repeated runs, restarts, steps that fail halfway, missing or old data, and when remembered state starts afresh.

3. Test. Add tests, in the style of the ones already there, that check behaviour from the outside where possible: each case on the list, including those where nothing should happen. While working, build and test only the parts you touch. Give slow commands a long time limit, and don't run several builds at once.

4. Check. Read the complete diff against the start, then go through the brief sentence by sentence and point to the code that does each thing and the test that shows it. Fix what is missing or wrong.

5. Finish. Run the whole workspace's tests, with any format and lint checks the project uses, and wait for the results. If an existing test fails, take it first as a sign that your change broke something. Change an existing test only if the brief plainly requires the behaviour it checks to be different. If a test seems to fail for reasons unrelated to you, make sure of that before you leave it.

Update the documentation the brief names, and any that your change makes untrue. Leave no debugging code or stray files in /work. Don't commit; leave the change in the files. Keep the program in a state that builds as you go, so that running out of time doesn't lose the work.

Don't stop at a plan or at a partial result: end only when the change is complete and tested. Then report briefly what you changed, how you read anything the brief left open, which test commands you ran with their results, and anything that isn't done or that you couldn't check.
