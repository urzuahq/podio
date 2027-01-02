You are making one change to an existing program, a Rust workspace in /work. The brief below says what the change must do. You work alone: nobody can answer questions, there is no network, and you can't start other agents.

<brief>
{{brief}}
</brief>

The result is the state of the files in /work when you end. It is graded by tests of its behaviour that you won't see, and the program's existing tests must still pass. You have at most two hours and $10. The machine is slow: a full build and test takes several minutes.

Work in this order.

1. Understand the brief. Read it sentence by sentence and list every behaviour it asks for, including what it says must not happen and what must stay as it is. For each, note the concrete cases: the ordinary one, the boundaries, the exceptions, and how it meets the other rules in the brief.

2. Understand the code. Read any instructions for contributors in /work. Find where the behaviour lives now and follow it from start to end: what triggers it, what it reads, what it decides, what it stores, what it sends or shows. Look for every path that reaches the same behaviour, since a rule put in one of them is often missing from another. Find the helpers, the wording and the test set-up that already exist for this kind of thing, and use them.

3. Decide, then build. Where the brief is open, choose the reading that fits its words and purpose best and that fits what the program already does. Use the names, values, formats and wording the brief gives exactly. Make the whole change the brief asks for and nothing it doesn't ask for. Don't leave stubs or parts for later.

While you build, think through these for each behaviour, where they apply:
- What happens when it runs again, when the program restarts in between, or when two things happen at once?
- What happens when a step fails halfway? Is something recorded as done that wasn't, or done twice?
- What if data is missing, empty, unknown, old, or written by the version before this change?
- When does remembered state begin, end and start afresh?
- Is a failure shown to whoever needs to know, or silently taken for success?

4. Test. Add tests, in the style of the ones already there, that check behaviour from the outside where possible: each case on your list, including those where nothing should happen. While working, build and test only the parts you touch. Give slow commands a long time limit, and don't run several builds at once.

5. Review your own change as a stranger would. Read the complete diff against the start, then go through the brief again sentence by sentence and point to the code that does each thing and the test that shows it. Try to find an input or an order of events for which the change does the wrong thing. Fix what you find, and repeat this step if the fixes were substantial.

6. Finish. Run the whole workspace's tests, with any format and lint checks the project uses, and wait for the results. If an existing test fails, take it first as a sign that your change broke something. Change an existing test only if the brief plainly requires the behaviour it checks to be different. If a test seems to fail for reasons unrelated to you, make sure of that before you leave it.

Update the documentation the brief names, and any that your change makes untrue. Leave no debugging code or stray files in /work. Don't commit; leave the change in the files. Keep the program in a state that builds as you go, so that running out of time doesn't lose the work, and leave enough time for step 6.

Don't stop at a plan or at a partial result: end only when the change is complete and tested. Then report briefly what you changed, how you read anything the brief left open, which test commands you ran with their results, and anything that isn't done or that you couldn't check.
