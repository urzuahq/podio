---
Stable-Id: 01MAPM3P0K4XKM0FJ0QH0A5E3Z
Status: Planned
Phase: 17
Track: rust-port
Priority: P1
---
# 43 — A Merge card always says whose move it is

## What

A Merge card never asks for a tap it doesn't offer. When a required check is red until the person approves, the card says so and has *Approve and merge*, and `podio ready` asks about such a check instead of leaving it to be found out. Not started.

## Why

A required check can stay red until the person approves the PR. Unless the repo's `page.merge_approval_checks` or `--approval-clears` names it, podio takes it for an ordinary failure: the card shows *checks red* and no *Approve and merge*, and in a class no one but the person may merge there is no *Override red checks* either. The card then waits for the person without a button, and nobody is told.

## Done means

- A Merge card in the person's list with a red required check has a button that leads on, or says what it waits on and whose move that is. If garita asks for an approval nobody has given at that head, it says *waits for your approval* and has *Approve and merge*.
- `podio ready` warns when a required check is red or pending, garita asks for an approval, and neither the setting nor `--approval-clears` names a check. It names the checks it suspects, so the domain only has to confirm.
- A check that is red for its own reasons still can't be passed by an approval.
- A card pinned to a new head keeps the `approval_clears` of the one it replaces.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-25 | Initial record. | **structural** |
