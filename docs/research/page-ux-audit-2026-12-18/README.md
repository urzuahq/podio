# Status page UX audit, phone first (2026-12-18)

This is podio's input for the ui-kit review that central opens on 2026-12-20 (message 4398). The
user asked for a full UX review of the status page and for tabs with a bottom navigation bar in
place of one long scrolling page. This audit proposes a tab structure. Nothing here gets built
until ui-kit confirms it.

Method: I loaded the live urzuahq page at 430 × 932 (a large phone), with 10 items for you and
6 in the review queue. I opened rows, measured each section and tried the answer flow. I also
used the user's reports from 2026-12-17 and 2026-12-18.

## What broke this week, and why

Every breakage the user hit came from moving the page onto the kit's `uk-session-list`
(#189, #193, #198). Each was found on a phone, by the user. podio works around them (#215,
#217, #218, #219), but three of the fixes belong in the kit:

| What the user saw | Cause | Where to fix it |
|---|---|---|
| The keyboard closed after one letter | The list regroups on any subtree change, a field's counter included, and a regroup re-inserts every row, which blurs the focused field | Kit: regroup only when rows are added or removed, or a row's own attributes change |
| Tapping an option did nothing | The peek's option pick marks the option and waits for Enter, which a phone doesn't have | Kit: give touch a send path |
| The bottom buttons were dead | "Tap again" disarms on blur, and the regroup blurred the button | Kit: the regroup fix above; consider not disarming on blur |
| Two sets of answer buttons | The kit's option list and the card's own buttons were both shown | podio: hides the option list (#219) |
| The newest-first sort was gone | The kit orders each section oldest first, and #198 dropped the sort menu | podio: the sort menu is back (#218); kit: let the host choose the order |
| Three options in one button | The asker packed them into one reply | podio: splits " \| " (#218) |

Lesson for the review: test every page change on a phone, against real cards, before it ships.

## Findings (phone)

### Structure

1. **The page is 13,000 px tall, about 14 screens.** The review queue takes 7,500 px (8 screens)
   for 6 items; each card is 930–1,540 px. The sections after it (risks, since the last update,
   in flight at 2,400 px, deploys, spend, roster) sit 9 or more screens down, and nobody reaches them.
2. **The header takes the first 250 px:**
   - the scope and the count;
   - when it was last updated;
   - a theme switch;
   - five policy settings (merge, deploy, guarded, page clicks wake, notify);
   - a tailnet notice;
   - two notices that merges run as a login who can bypass repo rules.

   On a phone, the first screen shows two inbox rows.
3. **The same item has two homes.** A merge or approval appears as a For you row *and* as a
   review queue card. The row's peek says only "Open it in the review queue", a jump 8 screens
   down. The action lives far from where the item is listed.

### The For you list

4. **Row titles are cut to about 14 characters.** Every merge row reads "Merge urzua#8…", so they
   look the same. The domain, the id and a state label take about 60% of the row. The state label
   repeats the section: every row under "Needs you" says "Needs answer" or "Needs approval".
5. **The summary is hidden on a phone** (it renders at zero width), so the row says nothing about
   what is asked.
6. **The toolbar above the list repeats itself.** "10" appears four times: the header, the For you
   badge, the "10 need you" filter chip and the section header. It also shows a "Keyboard
   shortcuts" button on a phone, a disabled "Merge all ready (4)" with no reason, and the sort menu.
7. **The confirm patterns differ:** "Tap again" on most buttons and hold-to-send for risky ones on
   a phone. Both are reasonable, but the page never says which one a button wants until it is tapped.

### Feedback and state

8. **A disabled control never says why.** "Merge all ready" is greyed with no reason. When the
   24-hour sign-in expires, every action button goes grey without a word; that is how the user
   first lost the Merge button on 2026-12-17. A tapped option now says "Sign in first", but
   buttons don't.
9. **Sign-in state isn't shown near the actions.** The only line about it is in the header
   ("Open this page through its tailnet address to act on it"), which a phone reader has scrolled past.
10. **Toasts appear at the top** (`#notices` is fixed at 16 px), away from the thumb and the
    button that was tapped.

### Review queue cards

11. **Each card repeats its own head.** The repo and PR number, the verdict and the summary
    appear once in the card's summary and again in the full card nested inside it.
12. **Evidence comes before the decision,** which is intended (#201). On a phone that means about
    a screen of evidence before the Approve button.

## Proposal: tabs with a bottom bar

Four tabs. Each has its own URL hash (`#for-you`, `#review`, `#activity`, `#settings`), so a
notification can open the right tab and the back button works. A tab shows its count as a badge.
The scope switcher (urzuahq, taskmarket, …) stays at the top. On a desktop the same tabs sit in
a top bar or a side rail.

| Tab | Holds | Notes |
|---|---|---|
| **For you** (default) | Only what needs the user: answers, approvals, merges, tasks | Every action works in place. A merge or approval row expands to its verdict, risk and buttons; the evidence and diff sit behind a disclosure. "Merge all ready" sticks to the bottom of the tab, above the bar, and says why when it can't run. |
| **Review** | The review queue, one collapsed card per PR: verdict, risk, buttons | It no longer holds the actions For you already has; it is for reading evidence and diffs. Could merge into For you if ui-kit prefers three tabs. |
| **Activity** | Merged and decided, who approved what, since the last update, in flight, deploys, notifications, risks and deadlines | Read-only; newest first. |
| **Settings** | Sign-in and passkeys, the policy line (merge, deploy, guarded, notify), the bypass notices, theme, spend and observe mode, roster | The header shrinks to the scope, the count and a sign-in pill. |

Across tabs:

- **A sign-in pill in the top bar.** It shows "Sign in to act" whenever the session is missing or
  expired, and a tap opens the passkey prompt. No action button goes grey without a reason.
- **Toasts above the bottom bar,** near the thumb.
- **Rows show their full title on two lines** and drop the state label the section already gives.
  The domain and id go on the second line.
- **One confirm pattern per risk level,** with a hint on the button before the first tap.

## Questions for ui-kit

1. Does the kit have, or want, a bottom tab bar and a top tab bar for the desktop, with
   hash routing and badges?
2. Should a card's detail open in place, as the peek does now, or as a bottom sheet on a phone?
3. A sticky action bar above the tab bar, for "Merge all ready" and the like?
4. Toast placement on touch: above the bottom bar?
5. Will the kit take the three fixes in the first table, so podio can drop its workarounds?
