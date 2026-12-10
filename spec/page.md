# Page cards v1

Status: draft. RFC-5 §2 and §3. The data the status page renders (MILE-4): `podio page cards [--at <RFC 3339>] [--no-github]` prints it as one JSON object. The command only reads; the page and `podio brief` own every write.

## Rules

- **A card means the person must act.** There are four sources, and nothing else makes a card:
  1. **Every open todo and every open decision.** The person decided on 2026-12-10 that "For you" lists everything they owe, as `podio waiting` counts it; a category (see Categories) is a label on the card, not a filter.
  2. **A PR whose gate needs a person on its exact head.** podio reads the verdict from the last check run named `page.gate_check` (default `records`) on the PR's head commit. The card shows when the gate check's conclusion is not `SUCCESS`, the gate's report has `risk.needs_person` not `false`, and the person's approval isn't given: `risk.approved` is null, or below `max(risk.approvals, 1)`. A green gate check on the head is the merge verdict, so it never makes a card, whatever a report says. podio never derives this from its own gate lists or a PR's stored class.
     - **CI must upload garita's JSON report** as a workflow-run artifact named `page.gate_artifact` (default `garita-report`) from the run that produces the gate check. The check run's output is empty in CI today and the report is otherwise only in the job log.
     - The report is read, in order, from: that artifact (one JSON file, or the newest `*.json` in it), downloaded only when the gate check isn't green, with one `gh run download` per such PR; then the check run's output `text`, else `summary` (the whole text, or its outermost `{...}`).
     - Without a report, the PR stays a domain item whose `gate.status` is `green` (the check passed), `pending` (no conclusion yet) or `unreadable` (any other conclusion), with the check's `url`.
  2b. **Every open merge todo is a Merge card**, kind `merge`, subject `todo:<id>`, whatever its PR's gate says: it is the person's todo, so a missing verdict shows it rather than hiding it. The card carries the todo's `merge` object (`url`, the pinned `head`, and `approve_only`, `needs_approval`, `when_green`, `queued`, `auto`, `awaiting`, `queue_ejected`, `auto_off` when set), its `gates`, the PR's `class` and `override_ok` (see Server, Merge card). Its PR is not also a gate card or a domain item.
  3. **A domain item without progress for longer than `page.stale_after`** (default `24h`). Progress is the latest event about the item in the log at or before `at`, else when it was added; a PR whose head differs from the stored `head` counts as progress at that commit's `committedDate`. The card names the domain and offers no action. Todos and decisions are already cards, so only a PR becomes stale.
  4. **A policy decision** (one with a `policy` object, which `podio config` makes when a value loosens a policy). Only the page can confirm it, so it is always a card, with category `policy`.
- **Every other PR is a domain item**, listed under its owning domain. A PR's owner is its `domain`, routed by `domains.<domain>.prs` (`self`, the default, or another domain's name). A todo or decision card names its `domain`, else its `owner`, else no domain (`null`).
- **Cards close themselves.** A card's identity is `<subject>@<version>`. A merged, closed, done, skipped, answered or superseded subject drops out. A PR whose gate check is approved on its head drops out. A PR on a new head gets a new identity and `repinned_from` names the old one.
- **Merged list.** PRs merged and decisions answered or closed since `merged_since`: `at - page.merged_window` (default `24h`), or, when `page.merged_reset` (`HH:MM`, in the scope's `timezone`, else the machine's zone) is set, the latest such time at or before `at`. Newest first. A closed, unmerged PR is in neither list.
- **A PR with a card but no row in the store's `prs`** (an old card, written before `ready` recorded its PR) still shows and can be approved: the approve action reads GitHub, not the row. The page never records a PR, because the person's writes are limited to decisions and todos (`spec/state.md`, Ownership). Commands that need the row (`gate run`, `gate status`, `gate skip`) refuse and name the fix: the owning domain re-runs `podio ready <url>@<head>`, which records it, or central runs `podio pr add <url> --garita -`. `podio doctor` lists these cards per scope.
- **GitHub** is read in one GraphQL call for every open PR (store `state` not `merged` or `closed`). When that call fails, the output still has every store-only card, `status` is `partial`, `github` is `{status: "unavailable", reason}`, and each PR is a domain item with `gate: null`. `--no-github` skips the call (`github: {status: "off"}`); the page server's rate-limit floor skips it as `{status: "off", paused: "rate limit"}`.

## Categories

A category labels a todo or decision card. `page.person` lists the categories the registry knows; it no longer decides which items are cards.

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

An open todo with a `merge` object is not a todo item: it is a Merge card (rule 2b).

## The waiting headline

`podio waiting` and `podio waiting --line` count every open decision and every open todo that is the person's. Each is a card under "For you" (an open merge todo as its Merge card), so the headline normally ends `(the status page: all under "For you")`. If an item ever isn't a card, the headline says where it sits instead, so nothing looks missing:

- `podio waiting`: `**5 things need you:** 1 decision, 4 tasks (the status page: 4 under "For you", 1 listed under their domains: web 1)`. A domain is the item's `domain`, else its `owner`, else `no domain`; the list is ordered by count, then name.
- `podio waiting --line`: `5 need you, 4 on For you and 1 under their domains · v1842`; with every item a card it stays `5 need you`.
- `podio waiting --line --json`: `count` is the total, as before; `on_page` counts the cards among them and `with_domains` the rest.

The split reads the store only, as the page does with `--no-github`.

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
- **Card fields.** Always: `id`, `subject` (`pr:<owner>/<repo>#<n>`, `todo:<id>`, `decision:<id>`), `version` (a PR's head; a todo or decision's `edited`, else `since`; may be null), `kind` (`gate`, `merge`, `todo`, `decision`, `stale`), `category` (a `page.person` category, `gate`, `merge`, `stale`, `policy`, or null for an uncategorized todo or decision), `title`, `domain`, `since`, `actions`. A gate card adds `url`, `head`, `reason`, `requires` (the gate's `matched_by` entries of the PR's class, else all of them), `setting` and `gate`. A todo or decision card copies `why`, `what`, `recommendation`, `replies`, `steps`, `links`, `accept`, `apply`, `urgent`, `size`, `due` and `notes` when set, and `page: false` (only when false: the decision is answered in its thread, not on the page). A Merge card adds `todo`, `url`, `head`, `merge`, `class`, `override_ok`, and `why`, `what`, `steps`, `links`, `notes`, `urgent` and `gates` when set; its id is `todo:<id>@<version>:<head>`. `repinned_from` appears only on a re-pin.
- **Actions** name the page's buttons: `review` (open the PR to approve it on GitHub), `approve` (approve the PR's exact head from the page; see Server), `merge` (a Merge card's merge, override, approve-and-merge and gate buttons), `answer`, `accept`, `apply`, `done`, `skip`, `note`. A Merge card has `merge` (or `approve` on an Approve card), `done`, `skip` and `note`. A stale todo has `done`, `skip` and `note`, and any other stale card has none.
- **Domain items** carry `gate` with `status` `ok` (a report), `green`, `pending`, `unreadable` (see rule 2), or `missing` (no gate check run on the head), or null when GitHub wasn't read.

## Config

Every key above is in the registry (`spec/config.md`) and read through it: `page.person`, `page.stale_after`, `page.merged_window`, `page.merged_reset`, `page.gate_check`, `page.gate_artifact` and `domains.<name>.prs`. `podio config set <key> <value>` sets one (central only); `podio config get <key>` shows the effective value and its source. `config` in the output lists each key's effective value, and `domains.<name>.prs` for every domain under `meta.domains`.

## Server

`podio serve [<scope>] --port <n> --origin https://<host>[:<port>] [--origin …]...` serves the page on `127.0.0.1:<n>` (0 picks a port; at least one `--origin` is required, and the server won't start without one; the first stdout line is `{"listening": "127.0.0.1:<port>", "scope": …}`). Expose it with `devbox-serve run <n> --purpose "…" -- podio serve <scope> --port <n> --origin <the URL devbox-serve prints>`. `podio status init <scope> [--port <n>] [--origin <url>]...` installs that service itself and always writes at least one `--origin` into its unit: the ones given, else the ones its `.orch.json` records (`origins`), else the https URL `devbox-serve <port>` prints. With `--origin`, init doesn't run devbox-serve. If none can be determined (no devbox-serve, or it prints no https URL) it refuses, with a message naming `--origin`, and writes nothing.

- **Reads.** `GET /` (HTML rendered on the server from the cards document and the status document), `/cards.json`, `/status.json` (the status document below, as JSON, read-only, with only the keys the page renders), `/events` (server-sent `status` events carrying the document's version; a store change reaches a connected page within about two seconds), `/whoami` (the login, `can_answer`, the session and `github_login`: the GitHub login Accept, Apply and Approve act as, from `github_logins`, else a `<name>@github` login, else null; also `page_auth`, `auth_required` and `security`, every security setting's effective value for the scope), `/diff?todo=<id>` (see Merge card). Only the configured origins' hosts and `127.0.0.1:<port>` are answered, so a forged `Host` naming any other name, a `*.ts.net` one included, is refused for reads and for every POST.
- **The page's For you list** is rendered on the server from the cards document, with no inline script or style (the CSP forbids both), and `page.js` only adds behaviour.
  - **Order.** Urgent cards first, then the oldest `since` first. A select sorts it as the person prefers (urgent still first): oldest (the default), newest, by domain, quickest (a decision 1 minute, a card with a one-click button 0, a `size` read as minutes or hours or days, anything else last). The choice is kept in `localStorage` under `for-you-sort`, every read and write in `try`/`catch`. A bar above the cards counts them: `2 one click · 3 decisions · 1 task · urgent first`.
  - **A todo or decision card** shows `#<id>`, its `size` as a pill, the domain, `Due <due>`, how long it has waited (`waiting 3 h`, refreshed in the browser every minute) and each note (`Note 2 h ago: <text>`). A link with no label (or `url` or `link`) is named `PR #<n>`, `Issue #<n>` or the file's name when it points at GitHub, else by its URL.
  - **Steps.** A step that starts with a command word (`git`, `podio`, `cargo`, a `NAME=value`, and the like, with an optional `$ `) is shown as a command with a Copy button, and a card with more than one gets Copy all commands. An Accept or Apply card folds its steps under *Or do it by hand*, below its button.
  - **A decision with `page: false`** has its replies as copy buttons and the hint *Answer in its thread*, and no answer buttons or free-text box.
  - **Accept and Apply cards** say *as you (<github login>)* once `/whoami` names one. When it names none the button stays disabled and the card says to run `podio config github_logins=<login>=<github login>`. Approve needs the GitHub login too. The button is also disabled without a session. When the card's check carries an `error`, the card shows *Last try failed: <error>*. One map keeps the last failed Accept or Apply per todo, at most its last 500 bytes, with the head and config it ran against (Accept: the fingerprint of the repo's `page.accept` config from the card's last check; Apply: the patch's `sha256`). It shows only while the card's check finds that same head and config; a try made with no config to match is not kept. A click that succeeds clears it, and it goes with its card.
  - **An Apply card** shows its files and the patch as a diff: file headers, hunks, added and removed lines each coloured. A patch of more than 20 lines is cut there until *Show all*, and a branch that doesn't exist yet is noted (*a new branch from the default branch*).
- **Context sections.** Below "For you" and "Merged and decided" the page draws the status document (`podio build --print`'s document, built from the store alone: no GitHub reads, no machine probes, so no merge-bypass warnings), in the old page's order. Each is absent without data:
  1. the policy line under the header: merge, deploy, release, guarded classes and what a page click wakes;
  2. *Risks and deadlines*, *Not delivered*, *Waiting on others*, *Since last update*;
  3. *In flight*, one row per domain thread: its link, `stalled` and state, next and when it moved, why it stalled, outcome, note, open PRs without a Merge card and each PR's class and state (beside *With the domains*, which lists the cards document's items);
  4. after *With the domains*: *Deploys* (the queue and the last deploy; absent while both are empty), *Spend and observe mode* and *Roster* (both collapsed), and *Page problems*, which also names a pull overdue and a missing central thread.

  The page's title and scope label are `title` from the scope's config, else the scope id. The headline is `headline` when set, else the count of cards. Times show in the config's `timezone` (an IANA name; one that doesn't parse is the machine's zone): `Updated 3 min ago · Wed 9 Dec, 14:05`, `waiting 3 h`, with the instant in the zone as the tooltip. The page's script keeps the ages current, and marks `Updated` stale past 45 minutes. Accept dates the record in the same zone.
- **Who.** The login is the `Tailscale-User-Login` header `tailscale serve` sets. Any process on the machine can send that header to `127.0.0.1`, so it only names who to check: every action also needs a passkey session for that login (except answer and todo while `page_auth` is off; see Security settings), and the login must be in `answerers`, re-read on each request.
- **Passkeys.** `WebAuthn` with user verification required, through `webauthn-rs`. Credentials and sessions live in `~/.config/podio/passkeys.json` and `page-sessions.json` (mode 600, the session token stored as its SHA-256), shared by every scope's page on the machine. The first passkey needs the one-time code `podio page passkeys --enroll-code` prints (central or the person only; 15 minutes, 5 tries); later ones need a session. A passkey signs in only its own login on its own rpId. Each enrollment, removal and code is logged in every scope on the machine. `podio page passkeys [--json]` lists them; `--remove <id>` removes one for central or the person only, never the last (that needs the page and a session), and the log names who removed it. Sessions last `page.session_ttl` (default `12h`), capped at `24h`: a longer value is used as `24h`. A sign-in attempt in flight is held for two minutes; a login with 16 in flight, or a full table, drops its oldest, so a flood can't keep the person's own sign-in out.
- **Session cookie.** `__Host-podio_session`: HttpOnly, Secure, SameSite=Strict, `Path=/`, no `Domain`, so no other host or subdomain can set or shadow it. A cookie under any other name is not a session. Browsers don't scope cookies by port, so the cookie still goes to every port on the page's host name; any other server on that host can read it. The step-up below is what keeps a captured cookie from accepting, applying, approving or loosening a policy. A host name of the page's own is RFC-7.
- **Every POST** must be JSON with `X-Podio: 1`, `Sec-Fetch-Site: same-origin` and `Origin` equal to the page's origin when sent (at least one must be), from a login in `answerers`. Actions, passkey removal and `/security/set` with a session also need the session's CSRF token in `X-Podio-Csrf` (derived from the session cookie; `/whoami` and `/auth/login` return it), compared in constant time.
- **Actions** act only on a card the store has right now that offers that action, and refuse a `card` id the page showed if the card has changed since: `POST /answer {id, reply, free?, card?, stepup?}`, `/todo {id, action: done|skip|note, text?, card?}`, `/accept {id, card, head, stepup}`, `/apply {id, card, sha256, head, stepup}`, `/approve {subject, head, card, stepup}` or `{todo, head, card, stepup}`, `/merge {todo, override?, head, card, stepup}`, `/approve-merge {todo, head, card, stepup}`, `/merge-batch {items, card, stepup}`, `/gate {todo, gate, action: request|skip, head, card}`, `/security/set {key, value, scope_only?, stepup?}` (see Security settings). Every merge-card action and the todo form of `/approve` refuse a body without `card` (400). They write as `user/<login>`, stamped `via: page`, `by` and `auth` (`passkey`, or `passkey+stepup` for an action taken with a step-up), and tell the owner (see Telling the owner).
- **Telling the owner.** Every action that changes something (answer, Done, Not doing, a note, Accept, Apply, Approve) sends its outcome the way `podio send` does: the message is logged in `messages` before it is sent, with `from: user/<login>`, `kind` `reply` for an answer and `fyi` otherwise, `ref` (`decision <id>`, `task <id>`, or the PR's URL), and `text` with the page's `FROM · KIND · REF` header; delivery then records `delivered`, `route` and `error` on it. The person's store rights don't cover messages (`spec/state.md`, Ownership), so the server's own process writes the row, as `kit/page`. A message that isn't delivered stays in `podio undelivered` for `podio resend`, and the server's log names it with the error.
  1. The owner is the item's `owner`, else its `domain` (a gate card: its PR's domain). With an owner on the roster, the message goes to that thread; one without a thread id is logged as not delivered.
  2. When the owner wasn't told (no owner, not on the roster, or delivery failed), central is woken only if `central_wake` is `default` (or unset) or `page_wake` is `always`, and central's thread has a thread id. That message is logged to central's roster name; when the owner's message failed, it adds a line naming that message so central can relay or resend it.
  3. Unless central got it, central's inbox gets a line from `user (page, <login>)`: the outcome, then ` (sent to <thread>)` only when a delivery succeeded, else ` (not delivered: message <id> to <thread>)` for each message that failed.
  4. The reply's `delivered_to` is the thread that got it (`central` for central), else null; `undelivered` lists the ids of messages that weren't delivered.
- **Step-up.** Accept, Apply, approve, merge, approve-merge, merge-batch, the answer to a policy decision and a security setting that loosens protection or changes `github_read_token_cmd` need a fresh passkey assertion for that one request, on top of the session and its CSRF token:
  1. The page posts `/auth/stepup/options {path, body}`, where `body` is the action's exact body. It needs the session and CSRF token, `path` must be one of those actions' paths, and `body.card` must be set (for merge-batch, the Merge-all bar's id; for `/security/set`, `body.key` instead). The server answers `{attempt, options}`: a challenge held in the server's memory only, bound to the session (its token's hash), the login, the page's origin, `path` and `body` (so the card id, the task, decision or PR, the reply, and for Accept, Apply and approve the head, and for Apply the patch's `sha256`). It lives two minutes.
  2. The page calls `navigator.credentials.get` with `options` and posts the action with `stepup: {attempt, credential}` added to the same body. The page asks for it on every Accept, Apply, approve, merge, approve-merge and Merge all, and on a policy card's replies; the settings panel asks for it when `/security/set` answers `step_up_required`.
  3. The server takes the attempt out of memory (single use, even when the check fails), refuses it if expired, if made for another session, login, origin or path, or if the body without `stepup` differs in any field. It then verifies the assertion with user verification required, against the login's passkeys on that rpId, and refuses a signature counter that doesn't move forward, checked again under the passkey file's lock. This runs before the action matches the click to its card, so a step-up for another card, patch or head is refused before anything is read.
  4. Without a valid step-up the action answers 401 `{"error": …, "auth": "step_up_required"}` and nothing happens. `/answer` checks whether the decision is a policy one inside the same write that records the answer; a `stepup` sent with any answer is checked, and a failed one refuses the answer. `/security/set` decides from the setting's stored value and the passkeys on file, and checks again under the settings file's lock, so a change that turns out to loosen without a step-up is refused (403). A sign-in attempt is not a step-up, and a step-up opens no session.
  5. The action records `auth: passkey+stepup`: an Accept's or Apply's todo gets `done_auth` and a note stamped with it, a policy answer's decision gets `auth` and `stepup_passkey`, and the `accept.run`, `apply.done`, `apply.failed`, `approve.done` and `approve.failed` events carry `auth` and `stepup_passkey` (the passkey's short id), as does a `security.changed` the step-up allowed.
- **Other answers and todos keep the session alone.** A decision answer that isn't a policy one and Done, Not doing or a note on a todo need only the session and CSRF token. They are recorded and relayed for an agent to act on, change no repository or policy, and are visible and reversible in the store, while Accept and Apply push a commit, approve posts a GitHub review and a policy answer loosens a policy at once. A prompt on every answer would also make the page's main use, quick replies from a phone, much slower.
- **Policy answers.** A policy decision takes only one of its offered replies, never free words. The answer and the policy it chooses are written in one transaction: the server applies every answered, unapplied policy decision as `podio policy` does (a later change to the same key supersedes an older answer). A chat answer to a policy decision is refused; `podio policy` and `podio build` apply answers too, so one recorded by another server still takes effect.
- **Accept** commits Status Accepted, the date (in the scope's `timezone`) and the clicker's GitHub login (`github_logins`, else a `<name>@github` login) to the record on its working branch in a throwaway worktree and pushes, under the repo's `page.accept` config on its default branch.
  - The server adds `accept_check` to each Accept card, at most once per `page.github_every` per `accept` object: `{ok, blocked, head, repo, config, status, title, summary, url, error?}`. `head` is the branch's tip on origin, `repo` the checkout's GitHub repo and `config` a fingerprint of the repo's `page.accept` config. `status`, `title` and `summary` are read from the record at `head`: its Status, its `# ` heading (else its `title` field), and its Decision, Summary, Proposal, Recommendation or Outcome section (else its first paragraphs), clipped to 700 characters. `url` opens the record on GitHub at `head`. It is `ok` only when every check below that doesn't need the click holds, each named record (the record and every `also` record) is a regular file at `head`, and the record's Status is one of `page.accept.from`. The button shows only when `ok` and carries the card's id and `head`. The card shows everything the button writes: the GitHub repo and checkout, the branch at `head`, the record and its id, each `set` line and each `also` record with its line; and, to read before clicking, the record's title and Status, a "What you're accepting" summary and a link to the full record.
  - A failed click's error is kept as `error` while the check's `head` and `config` stay the same, and the card shows it as "Last try failed". Unless the error looks transient (a timeout, a failed fetch, push or worktree, a permission denied, or a held `index.lock`), the check is not `ok` until the branch or the config changes, since the same click would fail again.
  - **The click is bound to what the page showed.** On the server an Accept card's id is `todo:<id>@<digest>`, a SHA-256 over the todo's version, title, `what`, `why` and `steps`, the `accept` object's `repo`, `branch`, `record`, `id`, `set` and `also`, and `head`. The record's title, Status and summary need no place of their own: they are read at `head`, which the digest covers. `card` and `head` are both required. Before anything runs, the id recomputed with the click's `head` must be `card`, else the click is refused (409) as a changed card. The action then runs on the card's own `accept` object, not one re-read later.
  - `set` and `also` are checked again, since the store is not their only writer: each line is a field name matching `page.accept`'s field name pattern and a value of 1 to 300 printable characters with no control characters or line breaks, as `todo --accept` checks them. `set` may not name `Status`, `Accepted`, `Deciders` or the repo's `decider` and `date` fields for the record; `also` may not name `Status` and must name another record.
  - It is refused (409) unless the branch's tip on origin is still `head`. A branch with no commits of its own moves to the default branch's tip first; then each named record there must still be the blob it was at `head`. Each file written must resolve inside the worktree with no symlink on the way. After `prepare`, only the named records may have changed. The commit's parent is that tip, and a push that isn't a fast-forward fails.
- **Apply** commits the patch an Apply card holds (`podio todo add|set --apply`) to its working branch, as the machine's git identity with the clicker's GitHub login in an `Applied-by` trailer, and pushes it with `--no-verify`.
  - The server adds `apply_check` to each Apply card, at most once per `page.github_every` per patch: `{ok, blocked, head, new_branch}`. `head` is the branch's tip on origin, else (a branch not yet pushed) the default branch's tip. The button shows only when `ok`; it carries the card's id, the patch's `sha256` and that `head`, and the card shows the patch and its files.
  - **The click is bound to what the page showed.** On the server an Apply card's id is `todo:<id>@<digest>`, a SHA-256 over the todo's version, title, `what`, `why` and `steps`, the patch's repo, branch, `sha256` and files, and `head`. `card`, `sha256` and `head` are all required. Before anything runs, one check matches the click to the card the store has now: `sha256` must be its patch's, and the id recomputed with the click's `head` must be `card`, else the click is refused (409) as a changed card. The step-up, bound to the same `card`, `sha256` and `head`, is checked before this step. The action then runs on the card's own patch, not one re-read later.
  - It is also refused unless the stored patch still hashes to `sha256`; its files are still exactly the card's `files`; the repo's config on the default branch sets `page.apply: true` (or, by the bootstrap rule, the patch only adds it and touches `.garita/config.yaml`); the branch is a valid, non-default branch; and the branch's tip (as above) is still `head`. A moved head is refused (409), and so is a changed card.
  - The patch is applied with `git apply --check` then `--index` in a throwaway worktree that is always removed. Before and after, each file it names must resolve inside the worktree with no symlink on the way. Only the files the patch names may be staged, never a symlink or submodule. With `page.apply` on, `page.accept.check` runs (when it has no `{record}`); under the bootstrap rule the config must only gain `page.apply: true`, and garita must accept a changed `.garita/config.yaml`. The commit's parent is always `head`, and a push that isn't a fast-forward fails.
  - The outcome is logged as `apply.done` or `apply.failed` (with `by`, `via: page`, `auth: passkey+stepup`, `stepup_passkey`, the card, `sha256` and `head`); on success the todo is settled done and the owner is told to open or re-pin the branch's PR.
- **Approve** on a gate card (`{subject, head, card}`) re-reads the gate on GitHub, requires a gate card on exactly `head`, the repo's `page.merge: true`, and that the clicker's GitHub login is the machine's `gh` login; it posts an APPROVE review pinned to `head` and never merges. On an Approve card (`{todo, …}`) see Merge card.
- **Merge card.** Each Merge card's PR is read from GitHub at most once per `page.github_every` per todo and head, as the card's `merge_check`: `blocked` (closed, head moved, conflicts: never overridable), `waiting` (pending required checks, mergeability still computing, a review only someone other than the author can give), `failing` (red required checks, changes requested), `ok`, and `needs_approval` with the red checks moved to `until_approval` when the PR waits on the machine's `gh` login to approve it at the head; `detail` (additions, deletions, changed files, the first 100 files); `bypass` when the merging login can bypass the repo's rules (below); and `via`, the merge strategy last used. The card also shows its gates (`podio gate`) refreshed at the head. It renders, in order: queued or auto-merge on (no buttons; the card settles when GitHub merges); else the PR's class and size, its files, its diff, the bypass line and its gates; then one of:
  - **Approve** (`approve_only`): approves at the head as central's `gh` login, which must be the clicker's GitHub login, refuses unless `page.merge: true` and no gate blocks, settles the todo, and never merges.
  - **Approve and merge** (`needs_approval`, `when_green`, or `merge_check.needs_approval`): `/approve-merge` approves at the head, then with a merge queue or auto-merge strategy asks GitHub to merge once green (`gh pr merge --auto --match-head-commit`), else records `awaiting` for the watch. It never merges on red; a card already approved at the head, or held by GitHub, is refused.
  - **Merge** (enabled only when checks, review and mergeability are green and no gate blocks), and **Merge anyway (override)** when only `waiting` or `failing` stand in the way and `override_ok`: `/merge` with `override: true` merges with `--admin`, which GitHub honours only if the login may bypass its rules, and logs `merge.override` with what was unmet. `override_ok` is false when the PR's class needs a person (no record, no class, `unknown`, a guarded class, or garita asked for approvals), and then, while `override_person_classes` is `refuse`, an override is refused (403).
  - Every merge-card action refuses unless the todo is still open with a merge at the head the body names (409), the body names the card the page showed (400) and it is still the card (409), the repo's config sets `page.merge: true` (403), and no gate blocks (409 `waiting on gates: …`). Merges run as central's `gh` login with `--match-head-commit <head>`, approving first at the head when the PR needs that login's approval, using the first merge method the repo allows; one merge or approval per todo runs at a time. A merge settles the todo (`merged as <sha>`, with `overriding: …` after an override) and tells its owner; `merge.done` carries `auth` and `stepup_passkey`.
  - The strategy is `page.merge_via` in the repo config, else detected and cached six hours: `queue` (a merge queue rule on the base branch), `auto-merge` (the repo allows it), else `watch`. Detection that can't read GitHub uses `watch` for that click.
  - **Merge all ready (n)** shows when two or more cards would merge (green) or approve (red only until approval). It posts `/merge-batch {items: [[todo, head], …], card}` (at most 20, no task twice; `card` is the bar's id, a digest of `items`) and does each in order, approve-merge or merge without override, answering `{results: […]}`; `merge.batch` logs them.
  - **Gates.** `/gate` with `action: request` posts a card-mode gate's trigger comment as central's `gh` login (the clicker's GitHub login must be it), once per head; `skip` marks a skippable gate skipped at the head, by the clicker. Both refuse another head (409) and a bad gate name (400), write the PR's gate entry as `kit/page` naming the clicker, log `gate.triggered` or `gate.skipped`, and refresh the card's gates.
  - **Diff.** `GET /diff?todo=<id>` (an answerer's login) answers the unified diff from the PR's base to the pinned head, at most 400 lines and 200 kB, `{head, diff, lines, truncated, more}`, kept per PR and head.
  - **The watch** runs every 30 seconds: an approved card merges once GitHub is green (the approver's login, no override); one red with nothing pending re-runs its red Actions runs once after 90 seconds, and is marked failed if still red 90 seconds later, or if not green three hours after approval; a head that moved clears the approval. A card GitHub holds settles once merged, or returns to the person with `queue_ejected` or `auto_off` when GitHub lets go, and an ejected card's owner is told to rebase and re-card it.
  - **Bypass warnings.** While `bypass_warning` isn't `off`, the server checks (cached six hours) whether the merging login can bypass the repo's rules on its default branch: a ruleset bypass actor (org admin, a repository role it holds, the user itself), GitHub saying it may bypass, or admin on a branch protection that doesn't include administrators. Each Merge card shows the line, and the page shows one line per repo under its header: `warn` says guard is advisory there; `info` says merges run as a login that can bypass, accepted.
- **Security settings.** `POST /security/set {key, value, scope_only?}` (an answerer; CSRF token when signed in) sets one of `podio security`'s settings in `~/.config/podio/security.json`, machine-wide or, with `scope_only: true`, for this scope, with the same validation: `page_auth` (`passkey`, `off`), `page_auth_actions` (routes, or `all`), `override_person_classes`, `bypass_warning`, `decision_merge_asks`, `gates_off`, `github_reads`, `github_read_token_cmd`. A value that loosens protection while a passkey exists, and any change to `github_read_token_cmd` (a command the server runs), needs a step-up bound to that request (see Step-up): without a session it answers 401 `auth: required`, with one but no step-up 401 `auth: step_up_required`. Tightening needs only the session, or nothing while no passkey exists. Refusals answer 403 `{error, auth: "failed"}`; a change answers `{key, from, to, scope, auth}` and logs `security.changed` (`via: page`, `auth`: `passkey+stepup` with `stepup_passkey` when a step-up allowed it, else `passkey` or `none`). Changing `github_reads` or `github_read_token_cmd` drops the kept read token. The signed-in page shows these in a settings panel, which signs in or asks for the passkey when the answer says to.
  - `page_auth` is the scope's value, else the machine's; unset, it is `passkey` once a passkey exists. Enrolling the first passkey sets the machine's to `passkey`, and removing the last sets it back to `off`, each logged. While it is `off`, or leaves the route out of `page_auth_actions`, `/answer` and `/todo` run without a session, stamped `auth: none`, and the page says actions aren't passkey-protected. Every other action, and a policy answer, still needs a session.
- GitHub is read at most once per `page.github_every` (default `60s`) for the page; every action reads it fresh.
- **Read token.** With the machine's (or the scope's) `github_reads=app` (`podio security`), the page's GitHub reads run with `GH_TOKEN` set to what `github_read_token_cmd` prints: the GraphQL gate read, the gate artifact download, the repo config, the default branch and the rate limit. The command runs with a 30-second limit and must print one word; the token is kept for 10 minutes and is never logged or shown. A failed run is remembered for a minute: reads in that minute, and reads while another run is going, go straight to the user's login without running the command again. When the command fails, or the token is refused as invalid (401) or can't see the repo (403, 404), the read runs on the user's `gh` login and the server logs `github.read_fallback` with the reason, at most once an hour, with anything the command printed on stdout, and anything on stderr shaped like a token, redacted. Probing for the repo config is the exception: a 404 there means the file isn't there, so only a 401 or 403 moves it to the user's login. Writes (approve, Accept and Apply pushes) and reads whose answer depends on who asks (`gh api user`, approve's own re-read of the PR) always run as the user's `gh` login.
- **Rate-limit floor.** Before reading GitHub, the server reads `gh api rate_limit` (on the read token when there is one) at most once a minute. When the smaller remaining share of the GraphQL and core limits is under `build.github_reserve_percent` (default 5), it skips the read: `github` is `{status: "off", paused: "rate limit"}`, the page says "GitHub off: rate limit", and Accept, Apply and Merge cards keep their last check, or are blocked as paused when they have none. An unreadable rate limit doesn't pause reads. Approve and every Merge card action still read GitHub fresh.

### In the browser

`page.js` and `page.css` carry no inline script or style (the CSP forbids both). Every `localStorage` and `sessionStorage` access is in a `try`, and the page works without either.

- **Two taps.** An answer (a reply, Send, a policy answer), Accept, Apply and Approve arm on the first tap (the button reads `Tap again: …`) and act on the second; it disarms after 5 seconds, or when another button arms. A Merge card's buttons and Merge all arm the same way with their own label (`Tap again …`), disarming after 6 seconds (Merge all: 60), and an override also asks to confirm. Done, Not doing and Save note act on one tap. Send and Save note with an empty box focus the box instead.
- **Signed out mid-page.** A `401` from an action, or from the step-up options, prompts for the passkey sign-in and then runs the action once more, with a new step-up when it needs one. It is a separate prompt from the step-up. A failed or cancelled sign-in is a notice and nothing is retried.
- **Notices.** Every outcome is a notice, top right, that stays 60 seconds or until dismissed. An outcome with an `url` (Accept's and Apply's commit) carries a `(view)` link, kept only for `http(s)`. Notices live in `sessionStorage`, so a refresh keeps them.
- **Reasons.** A card with Done or Not doing has one reason box, sent as `text` with either. The server keeps it: a Done reason becomes a note stamped with the action, a Not doing reason is `skipped`. A note has its own box and needs text.
- **Live refresh.** When the version changes the page reloads, after saving which `<details>` (each has a `data-key`: the folded sections, the domains, the patch, the free-text boxes, the passkey list) are open and the scroll position in `sessionStorage`, and restoring them after. It waits while any box holds text or an action is running, and says `updated; reload` until it can.
- **Reconnecting.** When the event stream drops the page says `reconnecting…`, polls `/cards.json` every 60 seconds, and checks again when the stream returns. A stream the server closed is reopened after 5 seconds. Regaining focus or visibility checks the version and refreshes the sign-in state.
- **Theme.** `Theme: auto|dark|light` cycles and is saved in `localStorage` as `theme`.
- **Times.** A `<time>` whose text is still its ISO `datetime` shows relative (`3 h ago`, `in 2 min`) with the local date and time as its tooltip. A `<time data-rel>` the server wrote (`ago`, or `waiting` without the ` ago`) keeps the server's tooltip, in the scope's zone. Both are refreshed every 30 seconds. Other text the server formatted is left alone.
- **Passkeys.** Enrolling asks for a name, sent as `label`. A signed-in login sees its own passkeys (`/whoami`'s `passkeys`: label, short id, created, last used) and a Remove for each after a confirmation, through `/auth/passkey/remove`; a `401` there prompts the sign-in and retries once.

### Residual risk

The step-up closes two paths to Accept, Apply, approve, merges, policy answers and loosening security settings: a session minted by writing `page-sessions.json`, and a session cookie captured by another server on the same host. It does not make the page safe from a process that runs as the same Unix user:

- Such a process can still mint a session and, with it, answer decisions that aren't policy ones and settle or note todos (forging the `Tailscale-User-Login` header on `127.0.0.1`).
- It can also write `passkeys.json` to add a passkey of its own, then pass a step-up with it; such a passkey has no `page.passkey_added` event, and the step-up's `stepup_passkey` names it. It can likewise edit the store, the server's binary or its memory.

The real fix is a separate RFC: run the page as its own Unix user and MAC the credential and session records with a key only that user holds. A host name of the page's own, which keeps the cookie from other servers, is RFC-7.
