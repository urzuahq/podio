An existing program, a Rust workspace in /work, has been changed to do what the brief below asks. The files in /work have the change applied. A fresh agent has reviewed it and listed faults. Your job is to put them right and leave the change complete. Nobody can answer questions, there is no network, and you can't start other agents.

<brief>
{{brief}}
</brief>

<faults>
{{faults}}
</faults>

The result is the state of the files in /work when you end. It is graded by tests of its behaviour that you won't see, and the program's existing tests must still pass. There may be no further review after you. You share a limit of two hours and $10 with the agents before you, and a good part of it is used. The machine is slow: a full build and test takes several minutes.

Work in this order.

1. Read the brief, the faults, and the change as it stands in the files. If /work is a git repository, its diff against the start shows the change.

2. Take each fault in turn, the most serious first. Check it against the code and the brief: the reviewer only read and may be wrong. If it is real, fix its cause, not just the one situation described, and look for the same fault in other places. Add or correct a test that fails without the fix. If it isn't real, or the remedy would go against the brief, leave the code as it is and say why in your report.

3. Keep to what is needed. Don't rewrite parts that work, and don't add what the brief doesn't ask for. Use the helpers and conventions that exist. After each fix, consider what else depends on what you changed.

4. Read the complete change again and go through the brief sentence by sentence, to be sure that your fixes broke nothing and that nothing is missing. If you find a fault the review didn't list, fix it too.

5. Finish. While working, build and test only the parts you touch, give slow commands a long time limit, and don't run several builds at once. At the end run the whole workspace's tests, with any format and lint checks the project uses, and wait for the results. If an existing test fails, take it first as a sign that the change broke something. Change an existing test only if the brief plainly requires the behaviour it checks to be different. If a test seems to fail for reasons unrelated to the change, make sure of that before you leave it.

Keep the documentation the brief names true to what the program now does. Leave no debugging code or stray files in /work. Don't commit; leave the change in the files. Keep the program in a state that builds as you go, so that running out of time doesn't lose the work.

End only when every fault is settled and the tests have run. Then report briefly, for each fault, what you did or why you did nothing, which test commands you ran with their results, and anything that isn't done or that you couldn't check.
