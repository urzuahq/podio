---
Stable-Id: 01M9YTVEJQHNXHV1G4YZMWZ81F
Status: Planned
Phase: 9
Track: rust-port
Depends-on: MILE-4, MILE-6
Blocked-on:
Implements: RFC-7
Target: 2026-12-22
Priority: P0
---
# 8 — Status page isolation: its own host name, its own Unix user and signed actions

## What

RFC-7 built on the current page: the page is served on a host name of its own, runs as a dedicated Unix user from a root-owned binary and never opens a store, and every action it writes carries the page's signature, with the person's passkey assertion over the step-up actions. Tracked by issue #178; the earlier parts (#76, #77, #78) were closed unmerged because they conflict with the page auth in #165 and #166.

## Why

The page is where the person's decisions enter podio, and while it runs as the same user as the agents, nothing it writes can be told apart from what an agent could write (RFC-7, Motivation). Priority P2 and Target 2027-01-09, after the cutover, from the milestone audit plan central approved on 2026-12-16 in reply to message 4027.

## Done means

- The page answers on its own host name with the `__Host-podio_session` cookie, and `--origin` refuses any other `*.ts.net` host, shown by tests in `crates/podio-cli/tests/serve.rs`.
- `podio page install --print` writes the root setup script, and `podio serve` started as the page user never opens a store: cards, watch and act go through the broker socket, which refuses a peer whose uid is not the page user, shown by tests.
- The broker writes an action only when its page signature, and for approve, accept and answer the person's WebAuthn assertion over that exact action, verify against keys in the page's public directory; a tampered or unsigned action is refused, shown by tests.
- `podio doctor` reports a `via: page` record without a valid envelope, and `podio page verify` prints the check for each, shown by tests.
- The merging GitHub credential, `passkeys.json`, `page-sessions.json` and `security.json` belong to the page's user alone, mode 700. The agents' users hold only a bot identity that can't merge to a protected branch, approve as a decider or change protection, and have no passwordless sudo. `podio doctor`, run as an agents' user, passes "merging GitHub credential sealed" and "no passwordless sudo" (spec/page.md, Agents on an untrusted box), shown by tests.
- The podio, urzua and Apply judge (`dak`) binaries the page runs are root-owned, with no directory on their path an agents' user can write. `podio serve --isolated` refuses to start otherwise, and the Apply judge runs in the page server, not in an agent's `todo --apply`. `podio doctor` passes "decision tools sealed", shown by tests.
- One machine runs the page as its own user on its own name, set up by the person with the printed script, and an approve from it is recorded as verified.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-16 | Initial record as Planned, P2, target 2027-01-09, per urzuahq decision 4051. | **structural** |
> | 2026-12-16 | Priority P0 and Target 2026-12-22, per urzuahq decision 4335 (the user: the security fix comes first, ahead of the slowdown). Two Done-means items added from the audit in urzuahq/internal#3. The merging GitHub credential and the page's passkey, session and security files belong to the page's user alone, and agents hold only a bot identity with no passwordless sudo. The decision tools the page runs (podio, urzua, the Apply judge) are root-owned, and the judge runs in the page. The plan, in central's message 4340, puts the credential split first (the seal, about 2026-12-18), then the host name, broker and signed actions. | **substantive** |
