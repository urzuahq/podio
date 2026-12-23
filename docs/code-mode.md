# Code mode

Code mode is how podio's agents work: an agent writes a small program that makes many tool calls, and only the program's answer comes back to it. podio's orchestration depends on it. Central and the domains use it to read many repos, pull requests, threads and machines in one step.

## Why

An agent that calls tools one at a time takes a turn for each, and every result stays in its context: whole logs, diffs and API replies. With code mode, one step can ask forty pull requests for their state, compare them, and return the three that need attention.

## The parts

| Part | What it is |
|---|---|
| `kit/cell.mjs` | Code mode itself: an MCP server that runs JavaScript programs, called cells. It is built into the podio binary |
| `podio cell` | Starts that server. Claude runs it; you don't |
| `mcp__cell__exec`, `mcp__cell__wait`, `mcp__cell__retry` | The tools an agent sees: run a cell, collect from one still running or stop it, and repeat only what failed |
| "Code mode" in `kit/common.md` | The instructions that tell every launched thread when and how to use it |
| `podio wire` | Turns it on in every Claude account on the machine |

## How it reaches a machine

1. `podio install` puts the binary on each machine, with `cell.mjs` inside. There is no separate download, and code mode is updated with podio.
2. `podio wire`, run on each machine, registers the `cell` server in every Claude account there and allows its tools, so an agent isn't asked each time. It adds podio's hooks in the same run ([setup.md](setup.md)).
3. `podio doctor` runs a cell the way Claude does, and fails when it doesn't answer or agents would see only its name. It also fails when Node.js is missing, or when an account lacks the server, its permission or a hook.

Claude Code normally shows an agent only an MCP tool's name until the agent searches for it, and agents then keep to the shell. The tools ask to be loaded from the start (`anthropic/alwaysLoad`), and the server's instructions say when to use them.

Node.js is the only thing you install yourself. A session that is already running keeps the server it started, so restart it to pick up a change.

`podio wire` covers Claude accounts. It doesn't set up Codex.

## Using it

A cell is plain JavaScript with top-level `await`. This one finds the repos with uncommitted work:

```js
const { stdout } = await tools.sh("ls -d ~/code/*/.git");
const repos = stdout.trim().split("\n").map((p) => p.replace(/\/\.git$/, ""));
const seen = await Promise.allSettled(repos.map(async (cwd) => {
  const r = await tools.sh({ command: "git status --porcelain", cwd });
  return { repo: cwd.split("/").pop(), files: r.stdout.split("\n").filter(Boolean).length };
}));
text(seen.filter((s) => s.status === "fulfilled" && s.value.files).map((s) => s.value));
```

| In a cell | What it does |
|---|---|
| `tools.sh` | Runs a shell command, here or on another machine with `hand: "<machine>"` |
| `tools.gh`, `tools.t3`, `tools.podio` | Run that CLI and return its JSON |
| `tools.read`, `tools.edit` | Reads a file; replaces exact text in one |
| `tools.agent` | Starts a headless subagent; four run at once |
| `tools.hands` | Lists the machines |
| `store`, `load` | Keep a value for a later cell |
| `text` | Returns something to the agent. Nothing else comes back |

Use a cell when a step needs several calls, a loop, a fan-out or a filter over large output. Use it ahead of a one-off Python, Node or shell script. For one small call, or a single edit, use the ordinary tool.

**Ask for things at the same time.** A loop that awaits one command after another is the slow way. Map the calls and await them together; podio runs 16 at a time.

## When a call fails

One failed call doesn't stop the others, and the work that succeeded isn't done twice. The agent asks for `retry` with the cell's id: podio runs the same program again, answers every call that worked from the record of the first run, and makes only the ones that failed.

- An agent can retry only its own cells.
- A shell command that exited with an error counts as failed.
- A call that timed out may have taken effect. It isn't made again unless the agent has checked and says so.
- It works after the session or the machine restarts, for a day. What calls returned is deleted after that.

Every cell leaves a record for 30 days: its program, the thread that ran it, and each call with its input, outcome and time. `podio cell --runs` lists the latest, and `podio cell --runs <id>` shows one in full.

## Measuring it

`podio cell --report` shows how the agents on a machine work, from Claude's transcripts and the cells' journal. `--days 30` looks further back. It prints counts, never the text of a step.

| Figure | What it tells you |
|---|---|
| `code_mode_pct_of_scripted` | Of the steps code mode is for, the share that went through it. The rest were one-off Python or Node scripts, told apart by the guard's own pattern |
| `steps` | How many of each kind: code mode, one-off scripts, other shell commands |
| `chars_sent_mean`, `chars_back_mean` | What the agent wrote, and what came back into its context, per step |
| `ms_median`, `failed_pct` | How long a step takes, and how often it fails |
| `calls_per_cell` | How many commands one step stood for |

The averages compare different jobs, so they show how agents work, not which way is better. To compare the two, give fresh agents the same job each way, as [this small trial](research/code-mode-trial.md) did.

## Limits

- A cell can do whatever the agent's own shell can. It is not a sandbox.
- The [tool guard](../spec/guard.md) checks a cell's source against the same patterns as a shell command.
- A cell refuses to run anything on a machine marked `production` from another machine.
- Every program and call is written to disk, readable only by your user, so a cell must never hold a secret. What calls return is kept for a day, so don't print or read one either.
- A call that times out may have run. It is reported as unknown, and never repeated unless the agent asks for it.

The exact contract is in [spec/exec-tool.md](../spec/exec-tool.md).
