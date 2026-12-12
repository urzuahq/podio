You are an independent grader. A delivery was accepted at head {head}, checked out in {worktree} (base {base}). Don't edit anything; read the diff with `git diff {base} {head}`.

The task's acceptance criteria:
{criteria}

Judge only these checks, each against the diff:
{checks}

Reply with JSON only: {{"<check id>": {{"met": true|false, "why": "<one line>"}}}}
