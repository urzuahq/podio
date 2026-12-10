---
Stable-Id: 01M9DWN7SWZAWEP01070QXFB19
Status: Accepted
Date: 2026-12-09
Accepted: 2026-12-09
Author: beauwilliams
Deciders: beauwilliams
---
# 3 — The waiting line comes from the host, not the agent

## Summary

Central's line telling the person how many things wait on them ("N things need you") is produced by the host, from the record, at the moment it is shown, and never typed by the agent. The agent's context carries none of it. Issue #13.

## Motivation

Central is told to end each message with the output of `podio waiting`. In practice it re-quotes the last output from memory: in one scope it reported 17 things for over an hour while the page showed 16, through several cards that were clicked, ejected or retired. Re-running the command every turn costs a tool call and its output in context, so the model treats the line as boilerplate and copies it forward. When the chat and the page disagree, the person stops trusting the chat.

Any fix that relies on the agent's discipline fails the same way. The count is data the engine already has; the agent adds nothing by relaying it.

## Proposal

### One source

`podio waiting --line --json` returns `{count, urgent: [{id, title}], version, at}`: the number of open decisions, todos and cards for the person, the ones marked urgent (at most three), the page's state version and when it was read. It reads the store only; no GitHub call, no build. `--line` without `--json` prints one line, e.g. `3 need you (1 urgent: Merge podio#9) · v1842`. The line also says how many of those are cards on the page and how many are listed under their domains; see `spec/page.md`.

### Shown by the host, outside the model's context

Where the line appears, in order of preference:

1. **A display surface the harness offers that is not part of the transcript**, such as a status line, a thread badge or a pinned header, refreshed from `podio waiting --line` on each turn end or state change. Costs no model tokens at all.
2. **Appended to the rendered message by the host** after the model's turn ends (a response hook or the app's message renderer), not written back into the conversation history. Also no model tokens.
3. **Fallback, where a harness can only add text to the conversation:** a turn-end hook injects the line once. About 20 tokens per turn, against tens of thousands of base context, and correct because the host produced it. Each new injection replaces the meaning of the last, so the agent is told not to repeat it.

Which surface is used is harness configuration (`waiting_line.surface: status|append|inject|off`); the engine only provides the command. Nothing here assumes one harness or one app.

### The agent stops quoting it

Central's prompt drops "end every message with podio waiting" and says instead: don't state a count of things waiting on the person; the host shows it. The agent still runs `podio waiting` when it needs the details to act on.

### Staleness is visible

The line carries the store's `version`. The page shows its own version; if a shown line's version is older than the page's, the line is marked stale (surface 1 and 2 refresh, so this matters mainly for surface 3).

## Context cost

| Approach | Model tokens per turn |
|---|---|
| Agent re-runs `podio waiting` | a tool call plus its output, typically several hundred, and an extra step |
| Agent quotes from memory (today) | a few, but wrong |
| Host surface or host append (1, 2) | zero |
| Host inject fallback (3) | about 20 |

## Rollout

- **MILE-2:** `podio waiting --line [--json]` and the store version.
- **MILE-5:** the hooks and the `waiting_line` setting; central's prompt change ships with it.
- The running engine can adopt option 1 or 2 earlier without waiting for the port.

## Open questions

- Which harnesses offer a surface outside the transcript, and can a non-central thread (a domain) use the same line for its own waiting items?
- Should urgent items be capped at three, or configured?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-09 | Initial record. | **structural** |
