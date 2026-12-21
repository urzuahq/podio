# Domain skills v1

Status: draft. Source: RFC-9. Code: `crates/podio-cli/src/skill.rs`, the prompt builder (`prompt.rs`) and `podio launch` (`machine/launch.rs`).

A skill is a versioned charter the kit ships for a common domain role. A domain launched with a skill is an ordinary domain: same tier, roster, owner rule and guard profile. Nothing in the owner rule, the guards or the relay reads `skill`.

## Files

A framework skill is the podio repo's folder `kit/skills/<name>/`, built into the binary. The operator kit (`PODIO_KIT`, else `<config root>/kit`) may override one with `<kit>/skills/<name>/`: a kit folder with a `skill.json` is resolved first, else the framework skill. Where this spec says "the kit's files", it means the files so resolved. Each framework skill's files hash is recorded per version in `kit/skills/hashes.json`, and a test fails when the files change without a version bump. A name is lowercase letters, digits and dashes.

| File | Required | Contents |
|---|---|---|
| `skill.json` | yes | `name` (the folder's name), `version` (a whole number of at least 1, bumped on every change to any of the three files), `summary` (text), `commands` (the podio command paths the charter uses, such as `pr add`), `config` (the keys it reads, each with its assumed default). |
| `charter.md` | yes | The prompt, with a "never does" section. It may use the vars' `{{...}}` slots. |
| `vars.schema.json` | no | The launch vars the skill accepts, as JSON Schema. The prompt builder checks only its `required` list: a render missing one of them is refused. |

A skill file holds no secrets and no repo names; scope-specific text comes from the scope's vars and `common.md`.

## The prompt

`podio prompt domain --vars F --skill <name>` renders, and `podio launch domain ... --skill <name>` launches with, in order:

1. the tier's prompt (`domain.md`);
2. the skill's `charter.md`, where central's prompt profiles go;
3. the kit's `common.md`;
4. the scope's `common.md` beside the vars file, under "This scope's rules", as without a skill;
5. a fixed closing section, "The `<name>` skill's limits": the charter's "never does" section is not overridable by the scope's rules, and a scope that wants different authority changes its policy keys, not its text.

The vars fill every slot of the whole text. A skill renders only the `domain` tier.

## Hashes

Each hash is sha256, hex, over its parts in the order listed, each part framed as `<label> NUL <decimal byte length> NUL <bytes>`. A part that doesn't exist is left out, label and all.

- **Files hash**, the pin's `hash`: `charter.md`, `skill.json`, `vars.schema.json`.
- **Launch hash**, a thread's `skill_hash`: `charter.md`, `skill.json`, `vars.schema.json`, `vars` (the vars file's bytes), `common.md` (the scope's, beside the vars file).

The pin is per scope and the vars are per domain, so the pin carries the files hash and each thread the launch hash.

## Pins

`skills.<name>.pin` in scope config is `{version, hash}` (files hash). `config set` and `config key=value` refuse it. Pinning copies the pinned files into `<state root>/<scope>/skills/<name>/<files hash>/`; diffs are against that snapshot. A snapshot is written without following links: a folder on the way that is a link is refused, each file goes through a new temp file opened with `O_NOFOLLOW` and renamed into place, an optional file the skill lacks is removed, and the folder is re-read and must hash to its name. A snapshot is used only while its files still hash to the pin; otherwise `skill update` refuses and says to restore it.

- **`podio skill update <name>`** (central) prints the pin, the kit's version and hash, and each of the three files that differ with a line diff (`-` removed, `+` added, a space kept). It says `current: true` when the kit's files hash is the pin's. Files that changed under the same or a lower version are refused: the version must go up.
- **`--accept`** snapshots the kit's files and moves the pin:
  - A change confined to `summary` (and the `version` bump) in `skill.json`: central sets the pin at once and the change is logged. The write re-reads the pin and refuses if it moved since the command read it.
  - Anything else, or a scope with no pin: a decision only the page answers, the path a loosened policy takes. Its `policy` is `{key: "skills.<name>.pin", on: {"apply": <new pin>, "keep v<N>": <old pin>}}`, it needs an answerer with a passkey session and a fresh step-up (`spec/page.md`), and the page sets the pin in the same write; `podio policy` and `podio build` apply any answered one not yet applied. An `apply` moves the pin only when it came via the page with a fresh step-up (`auth: passkey+stepup`; the page asks for one even inside a step-up window, for launches too), and only while the proposed snapshot, in the scope folder beside the store that records the answer, still hashes to the new pin. With `answerers` unset the command refuses, the pin stays, and it says so. An open decision for the same new pin is reused. An answer moves the pin only while the pin is still the one the decision was opened against (its `keep` value) and only to a higher version, so an older decision answered late does nothing. An `apply` that moves nothing is still marked applied, gets `ignored: <why>`, and the changes log says why. The store enforces the same from its side: the person may change `meta.skills` only by setting a `<name>.pin` to a higher version.
- **`podio skill list`** and **`podio skill show <name>`** print the framework and kit skills with version, files hash, `source` (`framework` or `kit`) and the scope's pin.

## Launch

`podio launch domain --vars F --project P [--roster NAME] --skill <name>` starts no thread at once. It needs `--vars` to be a file under `<config root>/launch/<scope>/`, whose name names no secret store (passkey, secret, token, credential, password, session, private, auth, .env), whose path holds no whitespace (the mark carries it as one word) and whose text is a JSON object; `--project` an absolute path or a project name, never one relative to the folder it runs in; central, and the scope's store on this machine. When the scope has a pin, the kit's files hash must equal it (else: run `podio skill update`).

1. **Ask.** Without `--approved`, it opens a decision only the page answers, `{key: "skills.<name>.launch", on: {"approve": <launch>, "refuse": null}}`, where `<launch>` is `{skill, version, hash, skill_hash, vars, kit, vars_text, common_text, project, roster, start}`, `kit` is where the skill's files were read (the kit folder, or `framework:<name>`), which the page rechecks (a `framework:<name>` against the page server's own build, so the page server must run the same podio build as the CLI that asked; an approval made across a build change is refused until the page restarts on the new build), `vars_text` and `common_text` are the vars file and the scope's `common.md` (or null) as read when it asks, each opened once without following a link and read from that handle, refused unless it is a regular file with no other hard link whose real path is under the launch folder and whose name names no secret store, over 32768 bytes, or not UTF-8 (reload reads them the same way), and `start` holds the `t3 thread start` arguments (`title`, `provider`, `model`, `options`, `worktree`), prints `awaiting_page: {decision}`, and exits 0. With no `answerers` it is refused. An open decision for the same launch is reused. `--dry-run` reports `needs_approval` and writes nothing.
2. **Approve.** The person answers `approve` on the page with a step-up. The card shows the recorded launch (skill, version, both hashes, project, roster, start arguments, the stored `vars_text` and `common_text` in full, and whether the kit's files, the vars file and `common.md` still match them), never the decision's `what` and never the files as they are now. The page refuses an `approve` (409) while any of them differs; central opens a new launch. `decision set` refuses any decision that carries `policy`, so its text can't change after it is asked. The page records the answer and marks it applied; it starts nothing, since the page server can't start a thread on the launching machine. Central is told of the answer as for any decision.
3. **Run.** Central re-runs the same command with `--approved <decision>`. In one write it applies any answered page decision, then checks that the decision is a `skills.<name>.launch` one, that its `approve` value is exactly this launch (same skill, version, files hash, launch hash, vars, project, roster and start arguments), that it was answered `approve` via the page with `auth: passkey+stepup` and applied, that the scope's pin, if any, is still the approved files hash, and that it has no `launched_at`. Once the prompt has rendered, a second write repeats the checks, sets `launched_at`, so one approval starts one thread, and records the pin when the scope has none; then the thread starts. A render that fails leaves the approval unused; a `t3 thread start` that fails after it does not. A relaunch, for a migration or a new pin, needs a new approval.

The launched thread's first message carries the mark `<!-- orch-prompt tier=domain vars=<path> skill=<name>@<version> hash=<launch hash> -->`, and `<state root>/marks/<thread>.json` carries `skill`, `skill_version`, `skill_hash`, `scope` and `decision`. Once the thread has started, the decision records it as `launched_thread`. If that write fails, the launch reports `skill_unbound`, and `podio skill bind <decision> <thread>` (central) records it: only for a `skills.*.launch` decision with `launched_at` and no `launched_thread`, and only a thread whose marks file names that decision and skill. With `--roster`, the row is added and then given `skill`, `skill_version` and `skill_hash` in a `thread.update`, only while the row still points at the new thread.

## Render checks

Every render with a skill recomputes the launch hash from the files it reads. `podio launch` renders through `podio prompt --skill <name> --skill-version <v> --skill-hash <h>`.

The SessionStart hook (`podio prompt-hook`) inside a T3 thread (`T3CODE_THREAD_ID` set) takes only the thread's marks file, and the tool guard only that or the thread's roster row: any message there may be agent-sent, and `podio launch` writes a marks file whenever it writes a mark. A marks file whose vars lie outside `<config root>/launch/` (its scope's folder, when it names one) counts as none. Outside a T3 thread, it reads a mark only at the very start of the thread's first user message with text of its own, and only when that message does not open with T3 Code's delivery prefix, matched as the pattern `[T3 Code: ...]` and a blank line: T3 Code puts it before every message an agent sends through its tools, `t3 thread start` included, so a mark after it is agent-sent and never trusted. Never a later message. With neither, inside a T3 thread, it gives the thread a one-line warning. The tool guard's session cache, versioned, is read again from the start when it predates this rule or the transcript shrinks; the tool guard's tier detection does the same. Messages from other threads arrive as user messages, so a mark anywhere else could otherwise attach a skill or strip one, and `podio send` breaks `<!--` and the mark's word in every body and every header field (sender, kind, reference), as does the page's note to central. A skill mark renders only when the thread's own marks file (by `T3CODE_THREAD_ID`, an id `podio launch` would mark) names the same vars and skill, and the launch decision that file records has `launched_thread` equal to this thread and the same vars, and the marks file's version and launch hash equal either the decision's approved ones or the ones `podio skill reload` wrote on the row that points at this thread; they then come from the marks file. `thread set` refuses `skill`, `skill_version` and `skill_hash`, which only launch and reload write. When the current skill's version or launch hash differs from the mark's, the render uses the scope's snapshot under `<state root>/<scope>/skills/<name>/` whose version is the mark's and whose launch hash, over the same vars and `common.md`, is the mark's; a snapshot counts only when its files hash to its folder name; the checks that the folder and files are not links, that each file is a regular file and that none is over 256 KiB are defence in depth. The current skill failing to load counts as a mismatch, and its error is the refusal when no snapshot fits. A launch writes its skill's snapshot before the thread starts. The fallback ignores the current pin: a thread keeps rendering its launched version until `podio skill reload`, until the thread stops, or until its snapshot is removed; those are the ways to stop a bad version. With no such snapshot the render is refused with `SKILL MISMATCH`. Whenever a skill render fails, the hook logs `hook.error` and gives the thread a message that its instructions could not be re-loaded and that it should stop and tell central, instead of the prompt. Without a version or hash (`podio prompt --skill` alone) the render is not checked, which is how a new version is tried before it is pinned.

## Reload

A session that starts fresh (`source=startup`) inside a T3 thread whose marks file holds a mark re-loads from that file, the same as after compaction. Switching a thread's provider instance starts such a session. Startup without a marks file stays silent, and so does a startup within 5 minutes of the `at` that `podio launch` wrote, since that session's first message already carries the prompt. Outside a T3 thread, startup stays silent.

`podio launch <tier> --vars <file> --project <dir> --adopt <thread>` records the mark for a thread that is already running, one started before `podio launch`. It renders the tier with the vars to check them, then writes `<state root>/marks/<thread>.json` with `tier`, `vars`, `cwd`, `thread`, `at` and `adopted: true`. It starts no thread and sends nothing. The vars must be a file under `<config root>/launch/`, the only vars the hook reads. `--adopt` refuses `--skill`, because a skill thread's approval binds at launch. It replaces only an earlier adoption's mark, never one `podio launch` wrote, which may carry a skill. `--dry-run` prints the mark and writes nothing. A mark it can't read or parse is never replaced; it says which, so the operator can check and remove it. A re-adopted mark takes effect at the thread's next session: the tool guard keeps the tier it cached for the current one. Writing a marks file is open to anyone who can run podio, as it was by hand, and this command adds no trust: the hook still reads only vars from the launch folder.

`podio skill reload <domain>` (central) takes a domain onto the scope's pin. The skill is the row's, else the one its thread's marks file names, which is how a launch without `--roster` gets its row filled once `podio thread set <name> thread_id=<thread>` points the row at it. The kit's files hash must equal the pin, and the vars must pass the launch checks and carry the skill's required vars. It writes the row's `skill`, `skill_version` and `skill_hash` first, then the marks file (`skill_version`, `skill_hash`, `reloaded`); if the marks file can't be written the row is put back, unless another write changed it since. `decision rm` refuses a launch decision that has launched a thread, since every re-render checks it. A pin diff aligns at most a million line pairs past the lines both ends share; a larger middle shows whole. The hook reads the version and hash from the marks file, so the change takes effect at the domain's next render, never mid-turn. A reload is not a message: no `request` carries it.

## Limits

Central can start a thread with `t3` directly and write any mark into its first message. That thread has no recorded launch, so the hook refuses its skill mark: the binding between the marks file and the approved decision's `launched_thread` is what makes a skill render need the person's approval. Central can still write a store or a marks file by hand; podio doesn't defend against its own central.

## Display

`podio thread list` adds `skill_shown` to a row with a skill: `<name>@<version>`, then ` stale` when the row's version is below the scope's pin. The page's in-flight list shows the same as a pill on the domain, marked when stale.

## Doctor

`podio doctor` reports a kit `skills` folder it can't read, and a stored pin that isn't `{version, hash}`. It also checks, on the machine it runs on, that each skill, framework or kit override, loads and that every entry in its `commands` is a podio command, and, for each scope store on the machine and each pin in it, that the kit's files hash equals the pin and that the pin's snapshot is there and unchanged. A far machine's kit is checked by running `podio doctor` on that machine.

`podio placeholders domain --skill <name>` lists the slots the charter adds, and an unfilled-slot refusal from a skill render names that command.

## Tests

A test recomputes the files hash of each fixture skill and compares it with the hash recorded for its version; a change to a file without a version bump and a recorded hash fails it. Another walks each `commands` entry through the clap command tree.
