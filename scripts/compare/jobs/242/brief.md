# One passkey check a day for the GitHub sign-in, a guided setup, and passkeys that can be told apart

With the page's GitHub sign-in on, every merge and approval asks for the passkey, whatever `page.stepup_ttl` says. Setting the sign-in up is confusing for somebody new, and the passkey list is hard to read. Change all three.

## Once per window

- With `page.stepup_ttl` set to a duration, one passkey check unlocks the GitHub sign-in for that session's step-up window. Until it ends, merges and approvals on that session run as the person with no further check. The default stays `always`: a check each time.
- Nothing that unlocks the sign-in is ever written to disk, and it works only for the session that confirmed it. It goes when the window ends, on signing out, when the sign-in is removed, when the setting goes back to `always`, and on a restart. After that, and from any other session, a merge or approval asks for the passkey again.
- What asks for a fresh check every time today, such as a merge past red checks, still does.
- A merge that waits for checks and finishes later runs as the person while their sign-in is still unlocked. Otherwise it runs on the machine's own login, as now.
- Say in the page's spec what another process of the same Unix user could get at during the window, and describe the new behaviour there.

## Guided setup

One flow on the page: add a passkey, create the App, authorize it, choose its repositories, test.

- Each step says what the GitHub screen is before it opens, and why the page wants its own sign-in. Progress shows. The passkey step is skipped when a capable passkey exists.
- After every GitHub screen, choosing repositories included, GitHub sends the person back to the page, and the setup goes on at the right step by itself.
- Creating the App and signing in take one passkey check together, when done on the same session. The check doesn't count for another session.
- The test is `POST /github/test`. It asks GitHub, as the person, which repositories the App is installed on, and answers 200 with `repositories`, how many it reaches, and `missing`, a list of the `owner/name` of each repository this scope has pull requests in that it doesn't reach.

## Passkeys

- Settings lists each passkey with a plain name, the date it was added, whether it works for the GitHub sign-in (yes or no), and a Remove button.
- Removing one on the page (`POST /auth/passkey/remove`, as now) needs a fresh passkey check each time, inside the window too, confirmed the way other protected actions are.
- The last passkey can't be removed, not even with a check.
- The page warns before it removes the passkey that locks the GitHub sign-in. The server refuses that removal unless the body also has `"github": true`, which the page sends once the person has seen the warning.
- When a passkey that can lock the sign-in is added beside an older one that can't, the page offers to remove the older one.

Update the tests that describe the old behaviour.
