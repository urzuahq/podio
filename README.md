<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/mark-dark.svg">
    <img src="assets/mark-light.svg" width="56" height="56" alt="podio">
  </picture>
</p>

# podio

**Agents do the work. A person decides, on one page, with a receipt for every check.**

The name is the conductor's podium, with the whole orchestra in view. Part of [urzuahq](https://urzuahq.github.io).

podio is an opinionated orchestrator for agents on any harness, under human governance. Its opinion is the shape of the team; who does the work, how it is trusted and how much risk to take are configuration. Code is only one kind of work it runs:

- **an orchestrator** (central) plans across domains and is the one voice the person hears;
- **domain agents** each own an outcome and its pull requests, and hand concrete work out as tasks;
- **short-lived task agents** do one task each, an outsourced subagent, and their work is verified before it counts.

The agents work in **code mode**: they write small programs that call many tools and machines at once, and only the answer comes back. podio ships it in its binary and sets it up in every Claude account ([docs/code-mode.md](docs/code-mode.md)).

How a task is done is its strategy, chosen by configuration: a subagent you control, or an outsourced agent from a market (Task Market ships with podio). Each strategy says how its work is trusted (receipts checked against the pull request head, or a review by a reviewer above a trust floor the scope sets), and nothing counts until that check passes. A status page puts in front of you only the decisions that are yours to make. It reaches you when something needs you: podio decides when and what, and calls your own notifier, either a **tool** the page runs with no agent or a **skill** your orchestrator follows ([docs/notifications.md](docs/notifications.md)). What you approve can go to GitHub as you, unlocked by your passkey ([docs/github-sign-in.md](docs/github-sign-in.md)). podio is part of the [urzua](https://github.com/urzuahq/urzua) ecosystem and uses [garita](https://github.com/urzuahq/garita) for risk classes.

Work in progress. The contracts are in Rust (`crates/podio-contracts`); the engine is being ported to Rust layer by layer.

## Contracts

Each is a written spec and a JSON Schema, versioned from the start. All are drafts.

| Contract | What it is | Spec | Schema |
|---|---|---|---|
| Settlement | The one structured result a task agent ends with: `done`, `partial` or `blocked` | [spec/settlement.md](spec/settlement.md) | [settlement.v1](schema/settlement.v1.schema.json) |
| Receipt | Proof that a command ran against an exact git tree, verifiable in one step and optionally signed | [spec/receipt.md](spec/receipt.md) | [receipt.v1](schema/receipt.v1.schema.json) |
| Repo config | `.podio/config.yml`: what the status page may do in a repo | [spec/repo-config.md](spec/repo-config.md) | [repo-config.v1](schema/repo-config.v1.schema.json) |
| Task | The work a domain hands to a task agent: brief, acceptance, checks, what it may touch | [spec/task.md](spec/task.md) | [task.v1](schema/task.v1.schema.json) |
| State | A scope's store: settings, records and the event log, shared by every engine that runs the scope | [spec/state.md](spec/state.md) | [state-docs.v1](schema/state-docs.v1.schema.json) |
| Prompts, guard and code mode | What a thread is told, what it may do, and the tool that runs its programs | [spec/prompts.md](spec/prompts.md), [spec/guard.md](spec/guard.md), [spec/exec-tool.md](spec/exec-tool.md) | |

`scripts/receipts.py` is the reference for receipt ids and signatures. `python3 scripts/validate.py` checks every example in `examples/` (valid ones must pass, invalid ones must fail). The Rust crate `crates/podio-contracts` implements the first four contracts natively and its tests pass the same examples (`cargo test`). CI runs both on each pull request. `node scripts/page_browser_test.mjs` runs the status page in a real browser while its store changes under it (Node 22+ and a Chromium, after `cargo build -p podio-cli`); CI doesn't run it yet.

`podio prove -- <cmd>` (`crates/podio-cli`, on `crates/podio-receipts`) runs a command in a git checkout and issues a receipt for it against the exact working tree, refusing when the command changes the tree; `--key` signs it. `podio verify <receipt.json> --pr OWNER/REPO@<head sha>` checks a receipt against a pull request head in a local checkout. `podio task check <file>` validates a task and prints its content id; `podio task redact <file>` prints what an executor receives. This is layer 2 of the port (MILE-1); the state store and record commands come next, then settle and audit (MILE-3), which verify a task agent's settlement end to end.

MIT licensed.
