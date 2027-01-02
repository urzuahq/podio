# Let any of a person's passkeys open the GitHub sign-in

Somebody who works on a desktop with their passkey on their phone has to reach for the phone at every approval. They should be able to have a passkey on the desktop too. Today only the passkey that set up the GitHub sign-in opens it; a second one signs in to the page but is no use for merges and approvals on GitHub.

**Letting another passkey in**

- When a passkey that can lock the GitHub sign-in is added, the page lets it open the sign-in as well. If the sign-in is unlocked at that moment, only the new passkey is asked. If it is locked, the page asks once for a passkey that already opens it, then for the new one.
- Afterwards either passkey opens the sign-in alone, and `github.passkeys` in `/whoami` lists both.
- Two requests do this, with the page's usual checks:
  - `POST /github/unlock` with `{}` returns `{"ticket": "..."}`. It needs a step-up with a passkey that opens the sign-in, unless the sign-in is unlocked in this session.
  - `POST /github/share` with `{"id", "ticket"}` lets in the passkey with that short id (the `registered` value from adding it). It always needs a step-up with that same passkey, whose PRF output comes along as in any other step-up. A passkey that gives none can't be let in. A ticket works once, in the session that asked for it.
- It must work with every `page.stepup_ttl`, `always` included.
- As now, no PRF output, key or token is written to disk or to the log in the clear.

**Removing a passkey**

Removing a passkey that opens the sign-in takes the sign-in with it only if no other passkey opens it. So only then does the page warn, and only then does the request need `github: true`.

**On the page**

- Settings shows which passkeys open the GitHub sign-in.
- When someone signs in on a computer with a passkey that is on another device, such as a phone, the page offers a button "Add this computer", which adds a passkey for the computer itself.

**The offer to remove an older passkey**

After a new passkey is added, the page asks "Remove the older passkey?". The question vanishes on a reload, even unanswered, and never comes back.

- Show it whenever a passkey of the older kind, which can't lock the GitHub sign-in, sits beside one that can, until the person presses Remove or "Keep it". The browser remembers "Keep it".
- The name alone misleads when both passkeys were made on the same device. Put the date in the button: "Remove the one from 3 March (Android phone, Chrome)".

Update `spec/page.md` to match.
