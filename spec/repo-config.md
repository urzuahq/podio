# Repo config v1 (`.podio/config.yml`)

Status: draft. Schema: [`schema/repo-config.v1.schema.json`](../schema/repo-config.v1.schema.json).

Each repo decides what the status page may do in it, in `.podio/config.yml`. The page reads the file from the repo's **default branch** at each use, never from the branch it acts on, so a pull request can't switch its own repo on. Guard the file like other repo policy: map `.podio/**` to the repo's highest risk class.

```yaml
page:
  merge: true                        # the Merge button may merge this repo's PRs
  merge_approval_checks: [records]   # optional: required checks red only until the person approves
  apply: true                        # the Apply button may commit stored patches to working branches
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

## `page.accept`

`true`, or an object, lets the Accept button accept a decision record on a working branch, as the person who clicks. It sets `Status: Accepted`, writes the date and the clicker's login, runs `prepare` and `check`, commits and pushes. Accept never targets the default branch.

- `check`: a shell command. `{record}` is replaced with the record's path. A non-zero exit refuses the acceptance and shows the output.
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
