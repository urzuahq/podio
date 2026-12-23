# The exec tool v1

The contract behind code mode; [docs/code-mode.md](../docs/code-mode.md) explains what it is for and how it ships.

Status: draft. Source: MILE-19, MILE-27. Code: `crates/podio-cli/src/machine/cell.rs`; the server itself is `kit/cell.mjs`, built into the binary.

`podio cell` is an MCP server, named `cell`, with three tools: `exec` runs a JavaScript cell, `wait` collects from one still running or stops it, and `retry` repeats the failed calls of a finished one. Inside a cell, `tools.sh`, `tools.gh`, `tools.t3`, `tools.podio`, `tools.read`, `tools.edit` and `tools.agent` are functions, and `hand: "<machine>"` runs a call on another machine from the hosts file over SSH. Only what the cell passes to `text(...)` returns to the model. It needs Node.js: the one on `PATH`, else the newest nvm installed.

- The tools carry `_meta: {"anthropic/alwaysLoad": true}`, so Claude Code loads them at session start rather than by name only. It cuts an upfront description and a server's instructions at 4,096 characters, and a test holds both under that.
- `tools.edit` writes nothing unless each `old` text occurs exactly once and the file is still what it read. The new file replaces the old one whole, so a dropped connection leaves the old one.
- At most 16 commands run at once; more wait their turn. A cell returns after 60 seconds if it is still running, and `wait` collects the rest.
- Bash runs the whole `~/.bashrc` before a command when its input is a socket, as it is here. The server lets it once, keeps the `PATH` it sets, and skips it after that. A file on this machine is read without a shell.
- `podio cell --report [--days N]` counts steps by day from the transcripts of every Claude account on the machine: code mode, one-off scripts and other shell commands.
- **Records.** `<state root>/exec/runs/<day>/<server>-<cell>.jsonl` (mode 600) gets a line when the cell starts (`run`, `thread`, `cwd`, `title`, `started`, `retry_of`, `source`), one as each call starts (`n`, `tool`, `input`), one as it ends (`outcome`, `ms`, `error`), and one when the cell ends. A call that started and has no end is `unknown`. What calls returned goes to `….results.jsonl` beside it, up to 32 MB a cell, deleted after a day; the records go after 30.
- **`retry {cell_id, unknown_too?}`** runs a finished cell's source again, for the thread that ran it and no other: the guard checked it for that one. Each call is matched by its tool, its exact input and its place among equal calls. One that worked is answered with what it returned and isn't made. One that failed or exited non-zero is made. One that is `unknown`, or worked but has no result left, is refused with `outcome: "unknown"` unless `unknown_too` is true.
- Every call is journaled before and after, in `<state root>/exec/journal.jsonl`.
- A call that times out or loses its connection reports an unknown outcome and is never repeated by itself, only by a `retry` with `unknown_too`.
- A machine marked `production` in the hosts file is refused from any other machine.
- A cell is as trusted as the thread's own shell. Its clean scope isn't a security boundary.

`podio wire` sets up a machine's Claude accounts: this registration, the permission to call both tools, and podio's hooks. `podio cell --register` does the registration alone. It adds the server to each of the user's Claude accounts (`~/.claude.json`, `~/.claude/.claude.json` when it exists, which Claude reads instead when `CLAUDE_CONFIG_DIR` names `~/.claude`, and `.claude.json` in each `~/.claude-*` folder that isn't a backup), as `~/.local/bin/podio cell`, so `podio install` updates it with everything else. It replaces an earlier registration of `cell`, keeps every other key and the file's mode, keeps a copy from before its first change beside the file as `<name>.before-podio` (credentials included, with the same mode), and prints what it changed; `--dry-run` writes nothing. A session that is running keeps the server it started. `podio doctor` checks the registration.
