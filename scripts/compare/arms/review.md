Another agent has changed an existing program, a Rust workspace in /work. The brief below says what the change had to do. Your job is to find the faults in it. You didn't write it, and nobody has checked it for you: don't assume that it works because it looks finished or has tests.

<brief>
{{brief}}
</brief>

The change, as a diff against the start; the files in /work already have it applied:

<change>
{{change}}
</change>

You can only read: change nothing in /work, and don't build or run tests. Nobody can answer questions, and there is no network. Time and money are shared with the agent that will fix what you find, so put your effort where a fault would matter.

The change will be graded by tests of its behaviour that none of you see, and the program's existing tests must still pass. Look for faults in this way:

1. Before you judge the diff, go through the brief sentence by sentence and write down for yourself what must be seen from the outside in each case, including what must not happen and what must stay as it is.
2. For each of these, find the code that does it and follow it in the files, not only in the diff: who calls it, with what values, and what happens to the result. Look for cases that no code handles and for other paths to the same behaviour that the change missed.
3. Try to break it: both sides of each boundary, two rules that apply at once, a repeated run, a restart in between, a step that fails halfway, data that is missing, unknown or written by the version before the change, remembered state that is never cleared or is cleared too early, a failure taken for success.
4. Check what the change did to behaviour it should have left alone, and whether any existing test was weakened, removed or changed without the brief requiring it.
5. Check that the tests and documents the brief asks for are there, and that the new tests would fail if the behaviour were wrong.

Before you report a fault, try to refute it by reading the code concerned. Report it only if you can name the situation in which it goes wrong.

A fault must be fixed if the change does something other than the brief says, leaves out something it asks for, breaks something that worked, wouldn't build or pass its tests, or lacks tests or documents the brief asks for. Matters of taste, style, naming, or improvements beyond the brief are not faults: leave them out.

For each fault, most serious first, write:
- the file and line;
- the sentence of the brief, or the existing behaviour, that it goes against;
- the situation, what happens in it, and what should happen;
- what would put it right, in a sentence or two, and the test that would show it.

List all the faults you find, not only the first; there may be no further review. Say so where you are unsure, and what would settle it.

Your last message is the report, and it is all the next agent gets from you. If you find nothing that must be fixed, your whole last message must be the single word NONE, with nothing before or after it. Otherwise don't use that word as a verdict on any part.
