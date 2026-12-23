---
Stable-Id: 01MAHK47DTP34V3KFPAFYND4E4
Status: Planned
Phase: 17
Track: page
Priority: P1
---
# 28 — GitHub sign-in asks for the passkey once a day, and setup is guided

## What

With the GitHub sign-in on, one passkey check covers a session's merges and approvals for as long as `page.stepup_ttl` allows. Setting it up is one guided flow, and passkeys can be told apart and removed on the page.

## Why

The maintainer was asked for a passkey on every merge and found the setup confusing, and agreed both changes on 2026-12-23 (urzuahq decision 4775).

## Done means

- Under a duration, one passkey check unlocks the sign-in for the session's window, in memory only; signing out, `always`, removing the passkey or the sign-in, and a restart end it.
- A merge that waits for checks runs as the person while the sign-in is unlocked.
- Setup says what each GitHub screen is, continues by itself on return, takes one passkey check for GitHub, and ends with a test.
- The page names each passkey, says whether it works for the GitHub sign-in, and removes one only with a passkey, never the last.
- Any of the person's passkeys can open the GitHub sign-in, and the page offers to add the computer they are on.
- The maintainer has set it up on a phone with the new flow.

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-23 | Initial record, per urzuahq decision 4775. | **structural** |
> | 2026-12-23 | Any passkey may open the sign-in, asked for under 4775: the maintainer works on a desktop with the passkey on their phone. | **substantive** |
