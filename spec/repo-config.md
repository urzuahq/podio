# Repo config v1 (`.podio/config.yml`)

Status: draft. Schema: [`schema/repo-config.v1.schema.json`](../schema/repo-config.v1.schema.json).

Each repo decides what the status page may do in it, in `.podio/config.yml`. The page reads the file from the repo's **default branch** at each use, never from the branch it acts on, so a pull request can't switch its own repo on. Guard the file like other repo policy: map `.podio/**` to the repo's highest risk class.

```yaml
page:
  merge: true                        # the Merge button may merge this repo's PRs
  merge_approval_checks: [records]   # optional: required checks red only until the person approves
  apply: true                        # the Apply button may commit stored patches to working branches
  apply_judge:                       # optional: a judge decides which patches skip the Apply card
    command: "dak judge edit"        # reads urzua.judge/1 on stdin, prints {verdict, reason}
    mode: on                         # on: an allow applies it; shadow (the default): only show the verdict
  accept:                            # the Accept button may accept decision records here
    check: "urzua check {record}"    # optional: runs in the record's worktree before the commit
    prepare: "urzua index --apply"   # optional: runs before the check; may change files only beside the records
    from: [Proposed, Draft]          # optional: statuses a record may be accepted from (default [Proposed])
    decider: {docs/rfc: Approvers}   # optional: header field for the clicker's login (default Deciders)
    date: Accepted-on                # optional: header field for the accepted date (default Accepted)
audit:                               # optional: how many task receipts the domain re-runs (spec/receipt.md#audits)
  level: by-class                    # was `strategy`, still read as an alias
  sample: 10
  classes: {routine: trust, standard: sample, guarded: full}
  setup: "pnpm install --frozen-lockfile --prefer-offline"   # optional: runs in the fresh worktree before the command
  adaptive_after: 5                  # optional: adaptive audits every receipt until this many clean audits in a row
  trusted_sample: 10                 # optional: then 1 in this many
  timeout: 3600                      # optional: seconds the setup, and then the command, may each run
```

Every key is optional, and a missing `page` key means off. Unknown keys under `page` and `audit` are errors.

## `page.merge`

`true` lets the Merge button merge pull requests in this repo, at the exact head the person saw.

## `page.merge_approval_checks`

A list of check names or globs (fnmatch, case-sensitive: `*` any run, `?` one character) that are red only until the person approves the PR, such as a decider gate the approval re-runs. A name matches a check's name or its `workflow / name`. With it, `podio ready` cards a PR whose only red checks are on the list as Approve and merge instead of refusing it, and the page's Merge card counts those checks as waiting on the person's approval while central's login hasn't approved at the head; once it has, a red one fails as usual. Any other value is an error. List an aggregate check that is red only because a listed check is (`[records, ci]`).

## `page.apply`

`true` lets the Apply button commit a stored patch, byte for byte as the person reviewed it, onto a working branch, as the person who clicks. Apply never targets the default branch and never merges.

**Bootstrap.** A repo whose file is missing or doesn't set `page.apply` accepts only a patch that:

- touches nothing but `.podio/config.yml` and the risk-class config;
- and, when the file already exists, changes it only by adding `page.apply: true`. The page parses the file before and after and refuses any other difference.

## `page.apply_judge`

A judge that decides, for each Apply card `podio todo add|set --apply` files, whether the person needs to see the patch at all (urzuahq decisions 4282 and 4335). The page asks it, never the agent that filed the card: `todo --apply` stores `apply.judge` with `kind: pending`, and the running page puts the card to the judge within seconds, as its own user (spec/page.md, Agents on an untrusted box). Read only while `page.apply` is `true`, from the default branch like the rest of the file, so a branch can't change its own judge.

- `command` is a command line whose first word is an installed command found on `PATH`, such as `dak judge edit`. A first word with a `/` in it is refused, so a domain's checkout can never provide the judge. The page runs it in an empty temporary directory; an isolated page runs it only when its first word is a decision tool the install records, by that tool's root-owned path. It must read urzua's `urzua.judge/1` schema, the one urzua's harness sends its protected-paths judge, as the decision agent kit's `judge edit` does.
- `mode`: `on` lets an `allow` apply the patch with no card; `shadow` (the default) only shows the verdict on the Apply card, which still waits on the person; `off` is the same as leaving the key out.

podio calls the judge once per path the patch touches, with `{schema: "urzua.judge/1", path, tool: "Edit", actor: "agent", repo: {root, head, remote}, gate: null, before, after, diff, released_versions, urzua_version, harness_update}`:

- `head` is the full commit the patch applies to (the branch's tip on origin, else the default branch's);
- `before` and `after` are the path's text there and after the patch, null when the file is absent (a new file, a deletion), and `diff` is the patch's section for the path;
- `released_versions` are urzua's published releases, newest first, from GitHub (empty when GitHub doesn't answer);
- `urzua_version` is the installed urzua's version;
- `harness_update` is `{version: urzua_version, writes_path: false, content: null, after_matches: false}`, until `urzua harness update --dry-run` reports what it would write.

A path is allowed only when the judge exits 0 and prints `{"verdict": "allow", ...}`. Anything else escalates with the judge's `reason`, or with what went wrong: another verdict, a non-zero exit, no JSON object, no answer within 30 s, or a path that isn't UTF-8 text. The patch is allowed only when every path is. Without asking, podio escalates a patch that sets a file mode (`old mode`, `new mode`, or a new file other than `100644`), which a judge can't see in the texts, and a path whose text it can't read. It never sends a read failure as an absent file.

The verdict is kept on the card as `apply.judge` (`kind` `pending` until the page has asked, then `allow` or `escalate`, one `reasons` entry per escalated path, `command`, `mode`, `base`, `at`), and the page shows it first: why the judge escalated, or in shadow mode that it would have allowed the patch. With `mode: on` and an `allow`, the page, in the same pass that got the allow, re-reads the repo's config. If `page.apply_judge` still names the same command with `mode: on`, the page commits the patch at `base` exactly as Apply does (same worktree, file and config checks, with `page.accept.check`, a parent of `base` and a fast-forward push without local hooks), with an `Applied-on-judge` trailer, and settles the task done with `done_via: judge` and `done_auth: judge:allow`. `apply.done` (or `apply.failed`) is logged by `kit/apply-judge` with `via: judge` and `auth: judge:allow`, so it appears in "Who approved what". If that apply fails, for example because the branch moved after the judge read it or the config changed, the error is kept as `apply.judge.apply_error` and the card stays for the person; a stored allow is never tried again. If the push succeeds but the task changed meanwhile, the push stands and the task gets a note saying so. The page acts only on the verdict it has just got: a verdict already in the store, which an agent could have written, is shown on the card and never applied.

Neither mode ever merges: the branch's PR still goes through its class's gates and Merge card. Bootstrap patches (above) are never judged.

## `page.accept`

`true`, or an object, lets the Accept button accept a decision record on a working branch, as the person who clicks. It sets `Status: Accepted`, writes the date and the clicker's login, runs `prepare` and `check`, commits and pushes. The repo's git hooks don't run, so a formatter a hook would run belongs in `prepare`, and a rule in `check`. Accept never targets the default branch.

- `check`: a shell command. `{record}` is replaced with the record's path. A non-zero exit refuses the acceptance and shows the output. What it changes isn't committed.
- `prepare`: a shell command run before `check`. It may change only the named records (the record and each `also` record), so the page pushes nothing the card didn't show. Any other change, or any new untracked file, refuses the acceptance.
- `from`: the statuses a record may move from. It must not contain `Accepted`.
- `decider`: the header field the clicker's login goes in. Either a field name, or a map of record folder to field name, where the longest matching folder wins and `""` matches everything. It can be renamed but never turned off: an accepted record always names who accepted it.
- `date`: the header field for the acceptance date, in the same form as `decider`. An existing field is rewritten in place; a missing one is inserted after `Date`.

Field names match `^[A-Za-z][A-Za-z0-9-]*( [A-Za-z][A-Za-z0-9-]*)?$`.

When the repo keeps its records with [urzua](https://github.com/urzuahq/urzua), urzua owns the rules for who may accept a record and which fields it carries, and `check` runs `urzua check`. The Accept button is a client of those rules, not a second source of them.

## `audit`

How many task receipts the domain re-runs to keep them honest. Each strategy trades the domain's context and machine time against the risk of a bad `done` getting through.

| `level` (was `strategy`) | What gets audited |
|---|---|
| `trust` | nothing; receipts and required checks only |
| `sample` | 1 in `sample` receipts (default 10) |
| `adaptive` | a rate per agent and task kind that starts high, falls as verified history grows, and jumps back on any mismatch |
| `by-class` | the strategy `classes` gives the PR's risk class; a class not listed uses `sample` |
| `full` | every receipt |

Without an `audit` key the default is `by-class` with `{routine: trust, standard: sample, guarded: full}` and `sample: 10`. Outside agents are always audited `adaptive`, at least, whatever the repo sets. `classes` values are any strategy except `by-class`. Each audit records the strategy it ran under.

An audit runs in a fresh worktree, which has no installed dependencies. `setup` is a shell command run at the repo root first; without it, the auditor runs the install the root lockfile implies (`pnpm-lock.yaml`, `bun.lock`, `yarn.lock` or `package-lock.json`). A failed setup compares nothing and counts against no one.

Every number the auditor uses is a key here, with its default:

| Key | Default | What it sets |
|---|---|---|
| `adaptive_after` | 5 | adaptive: every receipt is audited until the agent has this many clean audits in a row |
| `trusted_sample` | 10 | adaptive: then 1 in this many |
| `timeout` | 3600 | seconds the setup step, and then the command, may each run |
| `git_timeout` | 60 | seconds for git's plain reads during an audit |
| `fetch_timeout` | 600 | seconds for a fetch or the worktree checkout |
| `unshallow_timeout` | 1200 | seconds for unshallowing a shallow clone |
| `output_tail` | 3000 | characters of output kept with a mismatch or a failed setup |

The full list of keys, with defaults, is in [`config.md`](config.md).

## `gates`

Signals beside CI that a PR head waits on, such as a review bot's verdict. podio posts the trigger and reads the result; it adds no judgment of its own. `podio gate run <pr url>@<head>` triggers what's due and reports, `podio gate status` reports without triggering, and the result is kept per head on the PR record (`gates`, [state.md](state.md)).

```yaml
gates:
  coderabbit:                          # a name: lowercase letters, digits, - and _
    trigger:
      mode: auto                       # auto: gate run posts it; card: the person clicks Request; none: nothing to post
      comment: "@coderabbitai review"  # what to post (not with mode none)
      as: user                         # only user: the gh login on central's machine
    result:
      review_by: "coderabbitai[bot]"   # or check: <check run name>, exactly one
      unavailable_text: ["Rate limit exceeded"]   # review_by only: a reply containing one means unavailable
    when:
      classes: [standard]              # optional: only PRs of these classes (unknown counts as any)
      code_only: true                  # optional: skip a PR that changes only docs (*.md, docs/, adr/)
    timeout: 30m                       # optional: s, m or h
    unavailable: proceed               # optional: proceed or block
    wait: true                         # optional: false reports without blocking
    skippable: false                   # optional: the person may skip it from the Merge card
```

A gate's state at a head is one of `pending`, `waiting for click`, `findings`, `clean`, `addressed` (every thread resolved), `unavailable` (the reviewer said it won't review, or the timeout passed) or `skipped`. It blocks while `wait` is true and the state is `pending`, `waiting for click` or `findings`, or `unavailable` with `unavailable: block`. The machine's security file can turn gates off for a scope (`gates_off`). Unknown keys under a gate are errors.
