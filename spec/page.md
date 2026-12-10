# Page cards v1

Status: draft. RFC-5 §2 and §3. The data the status page renders (MILE-4): `podio page cards [--at <RFC 3339>] [--no-github]` prints it as one JSON object. The command only reads; the page and `podio brief` own every write.

## Rules

- **A card means the person must act.** There are three sources, and nothing else makes a card:
  1. **A todo or decision in a `page.person` category** (see Categories).
  2. **A PR whose gate needs a person on its exact head.** podio reads the verdict from the last check run named `page.gate_check` (default `records`) on the PR's head commit. The card shows when the gate check's conclusion is not `SUCCESS`, the gate's report has `risk.needs_person` not `false`, and the person's approval isn't given: `risk.approved` is null, or below `max(risk.approvals, 1)`. A green gate check on the head is the merge verdict, so it never makes a card, whatever a report says. podio never derives this from its own gate lists or a PR's stored class.
     - **CI must upload garita's JSON report** as a workflow-run artifact named `page.gate_artifact` (default `garita-report`) from the run that produces the gate check. The check run's output is empty in CI today and the report is otherwise only in the job log.
     - The report is read, in order, from: that artifact (one JSON file, or the newest `*.json` in it), downloaded only when the gate check isn't green, with one `gh run download` per such PR; then the check run's output `text`, else `summary` (the whole text, or its outermost `{...}`).
     - Without a report, the PR stays a domain item whose `gate.status` is `green` (the check passed), `pending` (no conclusion yet) or `unreadable` (any other conclusion), with the check's `url`.
  3. **A domain item without progress for longer than `page.stale_after`** (default `24h`). Progress is the latest event about the item in the log at or before `at`, else when it was added; a PR whose head differs from the stored `head` counts as progress at that commit's `committedDate`. The card names the domain; a stale todo keeps `done`, `skip` and `note`, since a todo is always the person's, and any other stale card offers no action.
- **Everything else is a domain item**, listed under its owning domain. A PR's owner is its `domain`, routed by `domains.<domain>.prs` (`self`, the default, or another domain's name). A todo or decision belongs to its `domain`, else its `owner`, else no domain (`null`).
- **Cards close themselves.** A card's identity is `<subject>@<version>`. A merged, closed, done, skipped, answered or superseded subject drops out. A PR whose gate check is approved on its head drops out. A PR on a new head gets a new identity and `repinned_from` names the old one.
- **Merged list.** PRs merged and decisions answered or closed since `merged_since`: `at - page.merged_window` (default `24h`), or, when `page.merged_reset` (`HH:MM`, local time) is set, the latest such time at or before `at`. Newest first. A closed, unmerged PR is in neither list.
- **GitHub** is read in one GraphQL call for every open PR (store `state` not `merged` or `closed`). When that call fails, the output still has every store-only card, `status` is `partial`, `github` is `{status: "unavailable", reason}`, and each PR is a domain item with `gate: null`. `--no-github` skips the call (`github: {status: "off"}`).

## Categories

`page.person` lists the categories that make a card; default all four.

| Category | Meaning |
|---|---|
| `rulesets` | rulesets and branch protection |
| `workflows` | workflows that gate merges or releases |
| `secrets` | secrets and release or publish config |
| `accept` | a record's Status moving to Accepted |

A todo or decision's category, first that applies:

1. its `category` field, when it is one of the four;
2. an `accept` object (an Accept card): `accept`;
3. an `apply` object (an Apply card): `workflows` when a file is under `.github/workflows/`, else `rulesets` (Apply patches the repo's protected policy paths);
4. its `title`, `what` and `why`, matched in the table's order: rulesets or branch protection or required checks; a workflow; a secret, release or publish config, a signing or deploy key; Status to Accepted.

An open todo with a `merge` object is not a todo item: its PR is the subject, through rule 2 or as a domain item.

## Output

```json
{
  "status": "ok",
  "next_action": null,
  "next_action_reason": null,
  "next_action_inputs": [],
  "at": "2026-12-10T12:00:00+00:00",
  "github": {"status": "ok", "prs": 2},
  "cards": [
    {
      "id": "pr:o/r#7@<40 hex>",
      "subject": "pr:o/r#7",
      "version": "<40 hex>",
      "kind": "gate",
      "category": "gate",
      "title": "Release workflow",
      "url": "https://github.com/o/r/pull/7",
      "head": "<40 hex>",
      "repinned_from": "pr:o/r#7@<old head>",
      "domain": "api",
      "since": "2026-12-10T00:00:00+00:00",
      "reason": "records on bbbbbbb needs a person (approved 0 of 1): .github/workflows/release.yml",
      "requires": [{"path": ".github/workflows/release.yml", "pattern": ".github/workflows/**", "class": "ops"}],
      "setting": "class ops in the repo's gate config: 1 approval(s)",
      "gate": {"status": "ok", "check": "records", "url": "…", "head": "…", "conclusion": "NEUTRAL", "class": "ops",
               "needs_person": true, "approvals": 1, "approved": 0, "given": false, "setting": "…", "requires": ["…"]},
      "actions": ["review", "approve"]
    },
    {
      "id": "todo:12@2026-12-10T00:00:00+00:00",
      "subject": "todo:12",
      "version": "2026-12-10T00:00:00+00:00",
      "kind": "todo",
      "category": "accept",
      "title": "Accept RFC-5",
      "domain": "docs",
      "since": "2026-12-10T00:00:00+00:00",
      "accept": {"repo": "o/r", "branch": "rfc-5", "record": "docs/rfc/RFC-5-x.md", "id": "RFC-5"},
      "actions": ["accept", "done", "skip", "note"]
    },
    {
      "id": "pr:o/r#9@<40 hex>",
      "subject": "pr:o/r#9",
      "version": "<40 hex>",
      "kind": "stale",
      "category": "stale",
      "title": "…",
      "url": "https://github.com/o/r/pull/9",
      "head": "<40 hex>",
      "domain": "api",
      "since": "2026-12-08T09:00:00+00:00",
      "reason": "api has made no progress on this since 2026-12-08T09:00:00+00:00",
      "item": {"…": "the domain item it was"},
      "actions": []
    }
  ],
  "merged": [
    {"subject": "decision:5", "kind": "decision", "title": "Ship it?", "domain": null, "answer": "yes", "at": "…"},
    {"subject": "pr:o/r#6", "kind": "pr", "title": "…", "url": "…", "domain": "api", "at": "…"}
  ],
  "merged_since": "2026-12-09T12:00:00+00:00",
  "domain_items": [
    {"domain": "api", "items": [
      {"subject": "pr:o/r#8", "kind": "pr", "version": "<40 hex>", "title": "…", "url": "…", "state": "open",
       "head": "<40 hex>", "domain": "api", "gate": {"status": "ok", "needs_person": false, "…": "…"},
       "last_progress": "…"},
      {"subject": "todo:3", "kind": "todo", "version": "…", "title": "Pick a name", "category": null,
       "domain": "api", "last_progress": "…"}
    ]}
  ],
  "config": {"page.person": ["rulesets", "workflows", "secrets", "accept"], "page.stale_after": "24h",
             "page.merged_window": "24h", "page.merged_reset": null, "page.gate_check": "records",
             "page.gate_artifact": "garita-report"},
  "config_errors": ["only present when a key is malformed; its default is used"]
}
```

- **Config errors.** A stored key that fails the registry's validation is named in `config_errors` and its default is used, so a bad setting never hides the page.
- **Card fields.** Always: `id`, `subject` (`pr:<owner>/<repo>#<n>`, `todo:<id>`, `decision:<id>`), `version` (a PR's head; a todo or decision's `edited`, else `since`; may be null), `kind` (`gate`, `todo`, `decision`, `stale`), `category` (a `page.person` category, `gate` or `stale`), `title`, `domain`, `since`, `actions`. A gate card adds `url`, `head`, `reason`, `requires` (the gate's `matched_by` entries of the PR's class, else all of them), `setting` and `gate`. A todo or decision card copies `why`, `what`, `recommendation`, `replies`, `steps`, `links`, `accept`, `apply` and `urgent` when set. `repinned_from` appears only on a re-pin.
- **Actions** name the page's buttons: `review` (open the PR to approve it on GitHub), `approve` (approve the PR's exact head from the page; see Server), `answer`, `accept`, `apply`, `done`, `skip`, `note`. A stale todo has `done`, `skip` and `note`, any other stale card has none, and no card has a merge button: merging is the owning domain's once the gate is green.
- **Domain items** carry `gate` with `status` `ok` (a report), `green`, `pending`, `unreadable` (see rule 2), or `missing` (no gate check run on the head), or null when GitHub wasn't read.

## Config

Every key above is in the registry (`spec/config.md`) and read through it: `page.person`, `page.stale_after`, `page.merged_window`, `page.merged_reset`, `page.gate_check`, `page.gate_artifact` and `domains.<name>.prs`. `podio config set <key> <value>` sets one (central only); `podio config get <key>` shows the effective value and its source. `config` in the output lists each key's effective value, and `domains.<name>.prs` for every domain under `meta.domains`.

## Server

`podio serve [<scope>] --port <n> [--origin https://<host>[:<port>]]... [--state-dir <dir>] [--broker <socket>]` serves the page on `127.0.0.1:<n>` (0 picks a port; the first stdout line is `{"listening": "127.0.0.1:<port>", "scope": …}`). Expose it with `devbox-serve run <n> --purpose "…" -- podio serve <scope> --port <n> --origin <the URL devbox-serve prints>`.

- **Reads.** `GET /` (HTML rendered on the server from the cards document), `/cards.json`, `/events` (server-sent `status` events carrying the document's version; a store change reaches a connected page within about two seconds), `/whoami`. Only the configured origins' hosts (without `--origin`, any `*.ts.net` host) and `127.0.0.1:<port>` are answered.
- **Who.** The login is the `Tailscale-User-Login` header `tailscale serve` sets. Any process on the machine can send that header to `127.0.0.1`, so it only names who to check: every action also needs a passkey session for that login, and the login must be in `answerers`, re-read on each request.
- **Passkeys.** `WebAuthn` with user verification required, through `webauthn-rs`. Credentials and sessions live in the page's state directory (`--state-dir`, else `PODIO_PAGE_DIR`, else `~/.config/podio`), in `passkeys.json` and `page-sessions.json` (mode 600, the session token stored as its SHA-256), shared by every scope's page on the machine. The first passkey needs the one-time code `podio page passkeys --enroll-code` prints (central or the person only; 15 minutes, 5 tries); later ones need a session. A passkey signs in only its own login on its own rpId. Each enrollment, removal and code is logged in every scope on the machine. `podio page passkeys [--json]` lists them; `--remove <id>` removes one, never the last (that needs the page and a session). Sessions last `page.session_ttl` (default `12h`).
- **Session cookie.** `__Host-podio_session`: HttpOnly, Secure, SameSite=Strict, `Path=/`, no `Domain`, so no other host or subdomain can set or shadow it. A cookie under any other name is not a session. Browsers don't scope cookies by port, so the cookie still goes to every port on the page's host name; any other server on that host can read it. The step-up below is what keeps a captured cookie from approving or accepting. A host name of the page's own is RFC-7.
- **Every POST** must be JSON with `X-Podio: 1`, `Sec-Fetch-Site: same-origin` and `Origin` equal to the page's origin when sent (at least one must be), from a login in `answerers`. Actions and passkey removal also need the session's CSRF token in `X-Podio-Csrf` (derived from the session cookie; `/whoami` and `/auth/login` return it), compared in constant time.
- **Actions** act only on a card the store has right now that offers that action, and refuse a `card` id the page showed if the card has changed since: `POST /answer {id, reply, free?, card?}`, `/todo {id, action: done|skip|note, text?, card?}`, `/accept {id, card, stepup}`, `/approve {subject, head, card, stepup}`. They write as `user/<login>`, stamped `via: page`, `by` and `auth` (`passkey`, or `passkey+stepup` for a step-up action), and tell the owning domain's thread, else central's, else central's inbox.
- **Step-up.** Accept and approve (and Apply, once the page takes it) need a fresh passkey assertion for that one request, on top of the session and its CSRF token:
  1. The page posts `/auth/stepup/options {path, body}`, where `body` is the action's exact body. It needs the session and CSRF token, and `body.card` must be set. The server answers `{attempt, options}`: a challenge held in the server's memory only, bound to the session (its token's hash), the login, the page's origin, `path` and `body` (so the card id, the task or PR, and for approve the head). It lives two minutes.
  2. The page calls `navigator.credentials.get` with `options` and posts the action with `stepup: {attempt, credential}` added to the same body.
  3. The server takes the attempt out of memory (single use, even when the check fails), refuses it if expired, if made for another session, login, origin or path, or if the body without `stepup` differs in any field. It then verifies the assertion with user verification required, against the login's passkeys on that rpId, and refuses a signature counter that doesn't move forward, checked again under the passkey file's lock.
  4. Without a valid step-up the action answers 401 `{"error": …, "auth": "step_up_required"}` and nothing happens. A sign-in attempt is not a step-up, and a step-up opens no session.
  5. The action records `auth: passkey+stepup`: an Accept's todo gets `done_auth` and a note stamped with it, and the `accept.run`, `approve.done` and `approve.failed` events carry `auth` and `stepup_passkey` (the passkey's short id).
- **Answers and todos keep the session alone** while `page.sign` is off (see Signed actions for when it is on). A decision answer and Done, Not doing or a note on a todo need only the session and CSRF token. They are recorded and relayed for an agent to act on, change no repository, and are visible and reversible in the store, while Accept pushes a commit and approve posts a GitHub review. A prompt on every answer would also make the page's main use, quick replies from a phone, much slower.
- **Accept** commits Status Accepted, the date and the clicker's GitHub login (`github_logins`, else a `<name>@github` login) to the record on its working branch in a throwaway worktree and pushes, under the repo's `page.accept` config on its default branch.
- **Approve** re-reads the gate on GitHub, requires a gate card on exactly `head`, the repo's `page.merge: true`, and that the clicker's GitHub login is the machine's `gh` login; it posts an APPROVE review pinned to `head`. The page never merges.
- GitHub is read at most once per `page.github_every` (default `60s`) for the page; approve always reads it fresh.

### Residual risk

The step-up closes two paths to Accept and approve: a session minted by writing `page-sessions.json`, and a session cookie captured by another server on the same host. It does not make the page safe from a process that runs as the same Unix user:

- Such a process can still mint a session and, with it, answer decisions and settle or note todos (forging the `Tailscale-User-Login` header on `127.0.0.1`).
- It can also write `passkeys.json` to add a passkey of its own, then pass a step-up with it; such a passkey has no `page.passkey_added` event, and the step-up's `stepup_passkey` names it. It can likewise edit the store, the server's binary or its memory.

The fix is RFC-7: the page runs as its own Unix user, signs what it writes (below), and moves to a host name of its own, which keeps the cookie from other servers.

### Signed actions (RFC-7)

Off until a scope sets `page.sign: true`, and always on behind the broker. Nothing changes for a page that has neither.

- **The page's key.** An Ed25519 key in `page-key.json` (mode 600; a key file others can read is refused) in the page's state directory, made on first use. The page writes its public key and every passkey's public key to `public/` there (`page.json`: `{v, key}`; `passkeys.json`: `{v, passkeys: [{credential, login, rp_id, alg, spki}]}`, `alg` the COSE algorithm, `spki` the base64url DER public key), on each signed action and after each passkey change.
- **Every action is an envelope** ([state.md](state.md#page-envelopes-rfc-7-new)): the page signs `answer`, `todo`, `accept`, `approve` and the passkey changes it logs, and stores the envelope as `page_envelope` on the record or event the action writes.
- **The step-up signs the action.** Answer joins accept and approve as a step-up action (`/whoami` lists them in `step_up`, and `signing: true`). `/auth/stepup/options` builds the envelope there, and the challenge it returns is the SHA-256 of the envelope's canonical form, not a random one; the assertion the browser returns is stored in the envelope, so it proves the person's authenticator agreed to that exact action. The step-up's other checks are unchanged. A step-up started before `page.sign` was turned on is refused with `step_up_required`. Done, Not doing and notes carry only the page's signature.
- **Who checks.** `podio page verify [--since <RFC 3339>] [--keys <dir>]` checks every `via: page` decision and todo (settle and notes) and every `accept.run`, `approve.*` and page-logged passkey event: an envelope that verifies against the keys and says what the record says (same kind, scope, login, id, reply or todo action or note text, PR and head), and no envelope copied onto another subject. A page record without an envelope counts only from `--since`, else `page.verify_since`; earlier ones are counted as `unsigned_before_since`. It exits 1 when any record doesn't verify, and says `isolated: false` when the keys directory belongs to the user running it, since then the keys prove nothing. `podio doctor` runs the same check for every scope with page envelopes or a `page.verify_since`: unverified records are a note while `page.verify` is `warn` (the default) and a failed check once it is `fail`, and it notes keys that belong to the agent user.
- **Keys come from outside the store.** A verifier reads them from `--keys`, else `PODIO_PAGE_KEYS`, else `/var/lib/podio-page/public` when it exists, else `~/.config/podio/public`. The store is never a source of keys, because any agent can write it.
- A domain told about a signed answer or todo is told to act only once `podio page verify` shows it verified.

### Broker (RFC-7)

`podio page broker [<scope>] [--socket <path>] [--allow-uid <uid>] [--keys <dir>]` is the agent-side process for a page that runs as its own user. It runs as the agent user that owns the store, listens on `--socket`, else `page.broker_socket`, else `/run/podio/<scope>/page.sock` (mode 0660; the directory's group, set up with the page user, gives the page access), and prints `{"listening", "scope", "allow_uid", "keys"}`.

- **Callers.** It reads each connection's `SO_PEERCRED` and answers only the uid `--allow-uid`, else `page.broker_uid`, else the `podio-page` user's; any other caller gets `{"ok": false, "status": 403}` and nothing else. Linux only.
- **Protocol.** One JSON request per line per connection, one JSON answer per line: `{"verb": "cards"}` answers `{ok, version, page, settings: {answerers, session_ttl, sign}}`; `{"verb": "watch", "version"}` streams `{"version"}` each time the cards change and `{"ping"}` every 15 seconds; `{"verb": "act", "envelope"}` answers `{ok: true, status, out}`, the action's own status and body.
- **An action is written only when** its envelope verifies against the keys (`--keys` or as `page verify` finds them, read on every action), names the broker's scope, has an `at` within five minutes of the broker's clock, a login in `answerers`, and a nonce not used before. The nonce is logged as a `page.act` event before the action runs, so a replay is refused across restarts. The broker then runs the action as the page would, as `user/<login>`, and stores the envelope with it. It is plumbing, not a trust anchor: one that is tampered with can drop or forge records, and forgeries fail verification.
- **The page behind it.** `podio serve --broker <socket>` never opens the store: it reads cards, settings and changes from the broker and sends every action, signed, through `act`. Passkeys, sessions and its key stay in its own state directory.

