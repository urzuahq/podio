# The comparison's runner

Runs the agents for [the comparison of one agent and a plan](../../docs/research/swarm-comparison.md) and holds them to its limits.

- **`runner.mjs`** starts each agent as its own Claude Code process, for both arms alike. It adds up the run's use while the agents answer, and at the run's cost or time limit, or at the cap on everything, kills all of the run's agents at once. It also stops a run whose use it can't count, or in which another model answers; Claude Code's own change to another model is switched off. An agent that the model's safeguard ends is recorded as refused. Everything an agent starts shares one process namespace that the kernel ends with the runner, so nothing goes on without a meter when the runner itself is killed.
- **`meter.mjs`** turns the stream's token counts into dollars at list prices, and keeps the ledger: each run writes a line when it starts, at its full limit, and one when it ends, at what it used. One whose runner died, or whose use couldn't be counted, stays at its limit. Partial runs and trials are in it too. No run starts whose limit could take the ledger past the cap, and only one runner at a time can have the ledger open.
- **`sandbox.mjs`** and **`tools.mjs`** make two [bubblewrap](https://github.com/containers/bubblewrap) boxes. Claude Code runs in the outer one, with the network, the login in its environment, and of the machine's files only the job, the toolchain and its own program. So a prompt that names a file of the machine, which Claude Code would read by itself, leads nowhere. An agent's only tools, `shell`, `read`, `write` and `edit`, work in the inner box, which has no network and no login either. A run is stopped if an agent starts with any other tool.
- **`proof.mjs`** shows with real agents, on a job outside the comparison and for at most $10 altogether, that the sum and the estimates are right and that a run stops when it should. It stops at the first thing that doesn't hold. No real agent was set to break out of the boxes: the first proof told one to look for a way, and the model's own safeguard refused that as an attack. So the isolation is shown by fixed commands in the box, and by tests that run the real Claude Code against a stand-in for the service.

What it can't hold exactly: the answers in progress when a limit is reached. They count, by an estimate that is meant to be too high rather than too low. The small calls that Claude Code makes for itself are in its final report only, so for an agent that is stopped they are missing.

It needs Linux, Node 24, bubblewrap, the toolchain that [rust-toolchain.toml](../../rust-toolchain.toml) pins, installed with rustup, and the crates in `~/.cargo/registry` (`cargo fetch`). `COMPARE_CLAUDE` names a command that puts the login in its environment and starts `~/.local/bin/claude`; the runner lays the outer box over that place for the command alone. The login is `CLAUDE_CODE_OAUTH_TOKEN` or `ANTHROPIC_API_KEY`; nothing else of the environment gets in. The tests skip what the machine doesn't have.

```sh
node --test scripts/compare/test/*.test.mjs   # the real Claude Code against a stand-in service: no model, no cost
```
