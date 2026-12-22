{{REPLACEMENT: the thread taking over, with its link}} takes over your work under the orchestration rules. Write a handoff in this thread, then stop. Change nothing else: no merges, no deploys, no new PRs, no messages to other threads.

The handoff covers:
- **Open work:** every PR, branch, worktree and running agent, with its state and what's left.
- **Decisions pending:** each one, who it waits on, and your recommendation.
- **Commitments:** anything you promised the user or another thread, and by when.
- **Production:** anything you changed there that isn't on `main` or isn't recorded.
- **Links:** records, dashboards, threads and docs the next thread needs.
- **Anything only you know:** quirks, half-done steps, things you would warn your replacement about.

End with one line: `HANDOFF COMPLETE` and the time. {{REPLACEMENT}} reads this thread, confirms it holds everything, and central tells the user you're ready to retire. Only the user retires a thread.

Reply to central ({{CENTRAL_LINK: central's thread link}}) when it's written.
