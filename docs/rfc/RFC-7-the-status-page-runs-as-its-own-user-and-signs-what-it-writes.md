---
Stable-Id: 01M9GQTBHWB1WDESW270WMA7T6
Status: Accepted
Date: 2026-12-10
Accepted: 2026-12-10
Author: beauwilliams
Deciders: beauwilliams
---
# 7 — The status page runs as its own user and signs what it writes

## Summary

The status page is where the person's decisions enter podio, but today it runs as the same Unix user as every agent it governs, so nothing it writes can be told apart from what an agent could write. Three changes:

1. **Its own hostname.** The page moves off the machine's shared tailnet name to a name of its own, so its session cookie stops reaching other dev servers. Cheap, and it can ship first.
2. **Its own Unix user.** `podio serve` runs as a dedicated system user, from a root-owned binary, with its own passkey files, its own signing key and its own GitHub token. It never opens a store; an agent-side broker takes its signed actions over one Unix socket.
3. **Actions anyone can verify.** Every page action carries a signature by the page's key, and the actions that matter carry the person's WebAuthn assertion over that exact action. `podio doctor` and domains check them against public keys that agents can't write.

RFC-5's page is unchanged: same cards, same buttons, the page still never merges. What changes is who can produce a record that says the person clicked.

## Motivation

A security review of `podio serve` (`crates/podio-cli/src/web/`) found that its checks hold against browsers and the tailnet but not against the agents on the same machine:

- **Sessions can be minted.** Credentials and sessions are `~/.config/podio/passkeys.json` and `page-sessions.json` (`auth.rs`). Mode 600 keeps out other users, not the agents, which run as the owner. An agent that appends a credential, or a session hash for a token it chose, has a session.
- **The login header can be forged.** `tailscale serve` sets `Tailscale-User-Login`, but any local process can send it to `127.0.0.1:<port>` with a `*.ts.net` Host (`http.rs` `login_of`, `site_of`). The passkey session was meant to be the proof, and it lives in agent-writable files.
- **`auth: passkey` is a claim, not evidence.** Actions are written as `user/<login>` with `via: page, auth: passkey` (`actions.rs`). Any agent can open the store and write the same fields. A domain told "verify with `podio decision list --all`" is verifying a string.
- **The cookie is shared.** Cookies ignore ports, and the rpId is the host name (`auth.rs`), so `podio_session` goes to every server on `devbox.tail24e0dd.ts.net`, including the dev servers agents start. `HttpOnly` keeps it from scripts, not from the server that receives the request.
- **Approve posts as the agents' GitHub login.** It requires the clicker's login to be the machine's `gh` login (`actions.rs`), the same token the agents hold. An agent doesn't need the page to approve a PR as the person.

ADR-3 rejected signed receipts because "the key can't be hidden from same-user agents". That is the root cause here too, and the fix is to stop being the same user.

The near-term mitigations being built now (a fresh passkey step-up on approve and accept, a required `--origin`, a cap on `page.session_ttl`) shrink what a stolen cookie gets, but a forged session file or a direct store write still gets through. This record is the longer-term design.

## Proposal

### 1. Preconditions

Isolation means nothing if an agent can become root or the page user. On every machine that runs a page: the agent user has no passwordless `sudo`, is not in `docker`, `lxd` or another root-equivalent group, and `kernel.yama.ptrace_scope` is at least 1. `podio doctor` checks all three and reports the page as not isolated otherwise.

### 2. Its own hostname

- The page is served on a name nothing else uses: a Tailscale Service (`svc:podio`, reached as `podio.<tailnet>.ts.net`) advertised by the machine, or, where Services aren't available, a second `tailscaled` in userspace mode owned by the page user, which joins the tailnet as its own node (`podio-<machine>`).
- The cookie becomes `__Host-podio_session` (already `Secure`, `Path=/` and without `Domain`, so only the name changes). The prefix stops a sibling subdomain from setting it; the separate name is what stops it being sent to other ports.
- `--origin` names only the page's own name; `site_of` no longer accepts any `*.ts.net` host.
- Passkeys are scoped to the rpId, so moving names means enrolling again with a one-time code. The old credentials stay until removed, so a rollback to the old name still signs in.

### 3. Its own Unix user

| | Today | Proposed |
|---|---|---|
| Process | user unit `podio serve <scope>` from `~/.local/lib/podio` | system unit `podio-page@<scope>.service`, `User=podio-page`, from a root-owned `/usr/local/lib/podio/podio-<sha>` |
| Passkeys, sessions, enroll code | `~/.config/podio/*.json` | `/var/lib/podio-page/` (0700, page user) |
| Public keys | agent-writable | `/var/lib/podio-page/public/` (0755, page user): the page's Ed25519 key and every passkey's public key |
| Store | opened directly | never opened; talks to the broker (below) |
| GitHub | the agents' `gh` login | its own token (below) |
| Who reaches the HTTP port | any local process | connections owned by `tailscaled` only |

- **A dedicated user, not `DynamicUser`.** `DynamicUser` gives a new uid per start and hides `/var/lib` state behind `/var/lib/private`, which makes the group and ownership the broker checks awkward to pin. One `podio-page` user per machine, created through `sysusers.d`, serves every scope as one instance each. The unit adds the usual hardening (`ProtectHome=yes`, `ProtectSystem=strict`, `NoNewPrivileges=yes`, `StateDirectory=podio-page`).
- **The binary is root-owned.** If the page ran a binary under the agent's home, an agent could swap it. `podio install` keeps installing the agent-side binary as it does (PR #65); the page's copy is a separate step that needs root (§6).
- **Only `tailscaled` reaches the page.** The page accepts a loopback connection only when the peer socket's owner (read from `/proc/net/tcp`) is `tailscaled`'s uid, or listens on a Unix socket if the installed `tailscale serve` can proxy to one. With that, `Tailscale-User-Login` is trustworthy again, and a forged header from an agent never reaches a handler.
- **The broker.** An agent-side `podio page broker <scope>` (a user unit, as the agent user that owns the store) listens on `/run/podio/<scope>/page.sock`, group `podio-page`, mode 0660, and accepts only peers whose `SO_PEERCRED` uid is the page user. It has three verbs: `cards` (the `podio page cards` document and its version), `watch` (version changes, for `/events`) and `act` (one signed action, §4). It verifies an action's signatures against `/var/lib/podio-page/public/` before writing, then writes it as today: `user/<login>`, `via: page`, plus the signed envelope. The broker is plumbing, not a trust anchor: an agent that tampers with it can drop or forge records, and the forgeries fail verification (§4).
- **GitHub.** The page holds a fine-grained token for the person's account, readable only by the page user: the repos with `page.merge: true`, Pull requests read and write, Checks and Actions read (the gate check and its artifact), Metadata read. No Contents write. Accept no longer pushes from the page: the page signs the accept, and the broker's side (the agents' credentials) makes the commit and pushes. That is no weaker than today, because the decider gate on the PR (`diff.decider-required`, approver evidence) is what makes Accepted stick, not who pushed the commit.
- **The agents lose the person's token.** While the agents hold a token that can approve as the person, the page's own token proves nothing. The agents move to their own GitHub identity (an App installation or a machine account) before the page's approvals are counted as the person's (§6, step 4).

### 4. Actions anyone can verify

Each action the page sends to the broker is an envelope:

```json
{"v": 1, "scope": "urzuahq", "kind": "approve", "login": "…", "at": "…", "nonce": "…",
 "action": {"subject": "pr:o/r#7", "head": "<40 hex>", "card": "pr:o/r#7@<40 hex>"},
 "page": {"key": "ed25519:…", "sig": "…"},
 "assertion": {"credential": "…", "authenticator_data": "…", "client_data_json": "…", "signature": "…"}}
```

- **The page signs every action.** `page.sig` is Ed25519 over `podio-page-v1:` and the RFC 8785 canonical form of the envelope without `page` and `assertion`, the same construction receipts use (`spec/receipt.md`). It proves the page process accepted the action under its own checks.
- **The person's authenticator signs the ones that matter.** For approve and accept (the step-up actions) and answer (a decision steers agents), the WebAuthn challenge is the SHA-256 of that same canonical form. The assertion then proves that a registered authenticator, with user verification, agreed to this exact action on the page's origin, and a verifier needs nothing from the page server to check it: recompute the challenge, check `client_data_json`'s challenge, type and origin, the UV flag, and the signature against the credential's public key. Todo done, skip and note carry only the page signature, so they don't cost a touch.
- **Public keys live where agents can't write.** `/var/lib/podio-page/public/` holds the page key and each passkey's public key, login and rpId. A verifier reads keys only from there (or a copy the person pins), never from the store, since an agent could add its own key to anything it can write.
- **Who checks.** The broker before writing. `podio decision list` and `podio todo list` show `verified` per page record, and the message a domain receives says to act only on a verified one. `podio doctor` reports every `via: page` record or event since the cutover date (§6) without a valid envelope, and `podio page verify [--since]` prints the check for each.
- **MAC instead of signatures?** An HMAC is cheaper but only the key holder can check it, so `doctor` would have to ask the page, and an auditor elsewhere couldn't check at all. Rejected (Alternatives).

### 5. What stays the same

- RFC-5's cards, the `page.person` categories, the actions and their rules in `spec/page.md`: a card must offer the action, a changed card is refused, approve re-reads the gate fresh and is pinned to the head, the page never merges.
- The store format. The envelope is a new field on the records and events the page writes (`page_envelope`); engines that don't know it keep it (`spec/state.md`, Versioning).
- `answerers` as the list of who may act, the CSRF and same-origin checks, the one-time enrollment code.
- Agents, domains and the relay: no change except reading `verified`.

### 6. Cost, migration and rollback

**Setup, once per machine, as root:** create the user (`sysusers.d`), install the root-owned binary and the template unit, create `/run/podio` (`tmpfiles.d`), store the page's GitHub token, and either define and approve the Tailscale Service in the admin console or start the page's own `tailscaled`. podio can't do this as the agent user and shouldn't hold root, so `podio page install --print` writes the script and the person runs it with `sudo`. `podio install` gains `--page`, which only checks that the page's binary matches the release and prints the command to update it.

**Steps:**

1. Near-term mitigations land (step-up, required `--origin`, TTL cap).
2. Own hostname and `__Host-` cookie; passkeys enrolled again. Ships alone.
3. Envelopes: the page signs and asks for assertions, the broker and `doctor` verify. Built while the page is still the agent user, where it proves nothing yet (the key and passkey list are agent-readable), so `doctor` only reports.
4. The agents move to their own GitHub identity, and the person's token goes to the page user only.
5. The page moves to its own user: keys regenerated and passkeys enrolled again under `/var/lib/podio-page`, the broker started, the old user unit removed. That day is the cutover date.
6. After a week with no unverified page records, `doctor` fails on one, and domains ignore unverified decisions.

**Rollback:** stop `podio-page@<scope>`, re-enable the user unit with `podio status init <scope>`, and put the agent's `gh` login back for approve. The old `~/.config/podio` files are kept until step 6 so the old page signs in again. Records written meanwhile keep their envelopes, which the old page ignores. Rehearsed like the cutover's (`docs/cutover.md` §4) before step 5.

**macOS:** the user unit and LaunchAgent keep working; isolation there (a LaunchDaemon and a `dscl` user) is not in this record.

## Alternatives

- **Keep one user and encrypt the secrets.** The agent can read the key from the page's memory or its unit, so this is ceremony, as ADR-3 says of same-user signing.
- **HMAC instead of signatures.** See §4: only the key holder can verify, so audit depends on the page being up and honest.
- **The page writes the store directly through a group ACL.** No broker, but the page then needs write access to agent-owned files and their WAL and shm files, and every page bug becomes a store bug. A socket with three verbs is easier to audit.
- **A separate outbox file the engine imports.** The page appends signed actions to a file only it can write and the engine imports them. No daemon, but reads (cards and their version) still need a path from the agent side, and imports add delay to a click.
- **Only the WebAuthn assertion, no page key.** Strongest per action, but a touch for every note and done, and nothing proves who wrote an assertion-less record. The page key covers those.
- **A separate machine for the page.** Cleanest isolation, but the store, the checkouts and the relay are on the agents' machines, so it needs a remote broker. Kept as the next step if this isn't enough.

## Open questions

- Is the tailnet able to use Tailscale Services, and is the person happy to approve one in the admin console, or should the page run its own `tailscaled` node?
- Which GitHub identity do the agents move to (an App, or a machine account), and does garita count the person's approval the same way once PRs are no longer authored by the person's own account?
- Should answer require an assertion (a touch per decision), or only approve and accept, with answer signed by the page key?
- Does Accept's push move to the agent side as proposed, or does the page keep a Contents write token for it?
- Where does the person pin the page key for verifiers off the machine: a scope setting, a file in each repo, or only `/var/lib/podio-page/public/`?

> **Revision log**
>
> | Date | Change | Class |
> |---|---|---|
> | 2026-12-10 | Initial record. | **structural** |
