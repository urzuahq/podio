---
Stable-Id: 01M9ZS6HAH0XVF1THSTQ77C8KC
Status: Planned
Phase: 13
Track: page
Depends-on: MILE-10, MILE-8
Blocked-on:
Target: 2027-02-19
Priority: P2
---
# 12 — Batch and policy approvals

## What

Approve several like items at once with a hold-to-confirm control; an 'always allow' that shows the policy it will create before it is created; the cost and usage of an item on its approval card; and a trail of who approved what.

## Why

The landscape research found no tool that batches approvals with a visible policy, shows cost at the moment of approving, or keeps a readable approval trail; podio already holds that data.

## Done means

- A batch approval lists the items and the shared policy, needs a hold to confirm, and writes each approval through the page's signed-action path, shown by tests.
- 'Always allow' shows the exact policy before it is created, and the created policy is recorded like any other policy change, shown by tests.
- Approval cards show the item's cost and usage, and the page lists who approved what, shown by tests.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P2, target 2027-02-19, per urzuahq decision 4105 (the UI plan in message 4075). | **structural** |
> | 2026-12-16 | Built now per decision 4246, ahead of MILE-8: Approve all (one bar per shared policy, the kit's hold-to-confirm, a fresh step-up bound to the exact list, each item through Approve's guarded path), cost and usage on approval cards, and the "Who approved what" trail ([spec/page.md](../../spec/page.md)). MILE-8's signed actions are deferred: the passkey session and step-up stand in as the page's signed-action path. 'Always allow' is not built: no policy type covers a standing approval, so it waits on one. | **structural** |
> | 2026-12-16 | 'Always allow' built per central's reply to 4266, relaying the user's decision: the page-set record `approvals.allow.approve.<class>`, saved only from the page with a fresh step-up bound to the exact rule shown, logged, revocable from the page, refused to agents and the CLI; the watch approves new Approve cards of that class at the pinned head with `auth: policy:<key>` ([spec/page.md](../../spec/page.md)). | **structural** |
