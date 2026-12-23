---
Stable-Id: 01MACVYX3S8QKV3T152X8VKDJB
Status: Planned
Phase: 17
Track: rust-port
Depends-on: MILE-5
Priority: P2
---
# 17 — Thread runtime and guard follow-ups

## What

Follow-ups to MILE-5's thread runtime and the tool guard: a guard on the pop-up question tool, a sharper stall check, the review items left from the skills work (#129), deny rules for marks files, a default profile for unmarked threads, and a waiting count the host appends.

## Why

Each lets a thread drift from what central and the person can see: a domain blocked on a question no one sees, a stale count, or a profile looser than its tier. They were GitHub issues #137, #136, #134, #133, #132 and #13; urzuahq decision 4455 moved them into records.

## Done means

- The guard refuses the pop-up question tool (AskUserQuestion) in domain-tier sessions, with a refusal naming `podio ready <pr>@<head>` and `podio decision add`; central keeps it (was #137).
- `podio pull` flags a thread as stalled when it has a pending question to the person or a run queued over 30 minutes, and says which signal fired and for how long (was #136).
- Each open review item from #129 listed in #134 is fixed or recorded as not needed with a reason: the cached launch mark's vars check, a bound skill thread with no vars file, the bounded `common.md` read, the snapshot no-link check, `--approved --dry-run` committing policies, an ignored pin answer in `applied`, and round 4's minor list (was #134).
- Kit-profile deny rules on `<state root>/marks/**` and the session cache hold for every tier but central, whatever `refuse_before` says (was #133).
- A deploy policy can be set for one thread, so a thread that must have the person's go for every change keeps asking when its scope's policy is `auto`.
- A T3 Code thread with no launch mark gets a restrictive default profile instead of none (was #132).
- Central's count of what waits on the person is appended by the host from `podio waiting`, never typed by the agent, so it can't go stale (was #13).

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-21 | Initial record: the open GitHub issues it lists move here, per urzuahq decision 4455 (podio keeps its follow-ups in records, not issues). | **structural** |
> | 2026-12-22 | Adds the deploy policy for one thread: a scope on `auto` had to override the deploy prompt in a vars file. | **substantive** |
