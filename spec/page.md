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

`podio serve [<scope>] --port <n> [--origin https://<host>[:<port>]]...` serves the page on `127.0.0.1:<n>` (0 picks a port; the first stdout line is `{"listening": "127.0.0.1:<port>", "scope": …}`). Expose it with `devbox-serve run <n> --purpose "…" -- podio serve <scope> --port <n> --origin <the URL devbox-serve prints>`.

- **Reads.** `GET /` (HTML rendered on the server from the cards document), `/cards.json`, `/events` (server-sent `status` events carrying the document's version; a store change reaches a connected page within about two seconds), `/whoami`. Only the configured origins' hosts (without `--origin`, any `*.ts.net` host) and `127.0.0.1:<port>` are answered.
- **Who.** The login is the `Tailscale-User-Login` header `tailscale serve` sets. Any process on the machine can send that header to `127.0.0.1`, so it only names who to check: every action also needs a passkey session for that login, and the login must be in `answerers`, re-read on each request.
- **Passkeys.** `WebAuthn` with user verification required, through `webauthn-rs`. Credentials and sessions live in `passkeys.json` and `page-sessions.json` under `~/.config/podio`, or under `PODIO_PAGE_DIR` for the page user (see Own user) (mode 600, the session token stored as its SHA-256), shared by every scope's page on the machine. The first passkey needs the one-time code `podio page passkeys --enroll-code` prints (central or the person only; 15 minutes, 5 tries); later ones need a session. A passkey signs in only its own login on its own rpId. Each enrollment, removal and code is logged in every scope on the machine. `podio page passkeys [--json]` lists them; `--remove <id>` removes one, never the last (that needs the page and a session). Sessions last `page.session_ttl` (default `12h`).
- **Every POST** must be JSON with `X-Podio: 1`, `Sec-Fetch-Site: same-origin` and `Origin` equal to the page's origin when sent (at least one must be), from a login in `answerers`. Actions and passkey removal also need the session's CSRF token in `X-Podio-Csrf` (derived from the session cookie; `/whoami` and `/auth/login` return it), compared in constant time.
- **Actions** act only on a card the store has right now that offers that action, and refuse a `card` id the page showed if the card has changed since: `POST /answer {id, reply, free?, card?}`, `/todo {id, action: done|skip|note, text?, card?}`, `/accept {id, card?}`, `/approve {subject, head, card?}`. They write as `user/<login>`, stamped `via: page`, `by` and `auth: passkey`, and tell the owning domain's thread, else central's, else central's inbox.
- **Accept** commits Status Accepted, the date and the clicker's GitHub login (`github_logins`, else a `<name>@github` login) to the record on its working branch in a throwaway worktree and pushes, under the repo's `page.accept` config on its default branch.
- **Approve** re-reads the gate on GitHub, requires a gate card on exactly `head`, the repo's `page.merge: true`, and that the clicker's GitHub login is the machine's `gh` login; it posts an APPROVE review pinned to `head`. The page never merges.
- GitHub is read at most once per `page.github_every` (default `60s`) for the page; approve always reads it fresh.
- **Own user (RFC-7).** `podio-page@<scope>.service` runs the page as the system user `podio-page`, from a root-owned `/usr/local/lib/podio/podio-<sha>` (`docs/cutover.md` §5 has the layout and the switch). What the page reads from its environment:
  - `PODIO_PAGE_DIR` holds passkeys, sessions and the enrollment code. It must be an absolute directory owned by the process, mode 0700, and the page refuses to start otherwise; it never falls back. Without it the page uses `~/.config/podio`, except as `podio-page`, where it refuses.
  - `$CREDENTIALS_DIRECTORY/gh-token` (systemd `LoadCredential=`) is the page's own GitHub token, passed to every `gh` call as `GH_TOKEN`. Without it `gh` keeps its own login.
  - `PODIO_PAGE_SOCKET` (default `/run/podio/<scope>/page.sock`) is the broker's socket, and `PODIO_PAGE_PUBLIC` (`/var/lib/podio-page/public`) is where the public keys live. The broker accepts only the uid in `PODIO_PAGE_UID`, else the `podio-page` account's.
  - `podio page install|migrate|rollback --print [<scope>...]` print the root scripts and run nothing.
  - `podio doctor` fails when the agent user can read `/var/lib/podio-page/private` or `/etc/podio-page/credentials`, when `/var/lib/podio-page` lists to others, when the unit or binary isn't root's alone, when the agent user is `podio-page` or in its group, and when a scope's socket directory isn't the agent's with group `podio-page`. It warns on passwordless `sudo` (`sudo -n true`), a root-equivalent group and `kernel.yama.ptrace_scope` below 1, and reports `page_isolated`.
