# The comparison's runner

Runs the agents for [the comparison of one agent and a plan](../../docs/research/swarm-comparison.md) and holds them to its limits.

- **`runner.mjs`** starts each agent as its own Claude Code process, for both arms alike. It adds up the run's use while the agents answer, and at the run's cost or time limit, or at the cap on everything, kills all of the run's agents at once. Everything an agent starts shares one process namespace that the kernel ends with the runner, so nothing goes on without a meter when the runner itself is killed.
- **`meter.mjs`** turns the stream's token counts into dollars at list prices, and keeps the ledger: each run writes a line when it starts, at its full limit, and one when it ends, at what it used. One whose runner died goes on counting at its limit. Partial runs and trials are in it too. No run starts whose limit could take the ledger past the cap.
- **`sandbox.mjs`** and **`tools.mjs`** give an agent its only tools: `shell`, `read`, `write` and `edit`. They work in a [bubblewrap](https://github.com/containers/bubblewrap) box that holds the job's files, the pinned Rust toolchain and downloaded crates, and nothing else of the machine: no home folder, no history, no other processes, no network. Claude Code itself runs outside the box with the login and has no tools of its own, so no command of an agent can see the login. A run is stopped if an agent starts with any other tool.
- **`proof.mjs`** shows all of this with real agents, on a job outside the comparison, for at most $10.

What it can't hold exactly: the answers in progress when a limit is reached. They count, by their length so far.

It needs Linux, Node 24, bubblewrap, the toolchain that [rust-toolchain.toml](../../rust-toolchain.toml) pins, installed with rustup, and the crates in `~/.cargo/registry` (`cargo fetch`). `COMPARE_CLAUDE` names the command that starts Claude Code with its login. The tests skip what the machine doesn't have.

```sh
node --test scripts/compare/test/*.test.mjs   # no model, no cost
```
