# Core prompts v1

Status: draft. Source: RFC-9 section 1. Code: `crates/podio-cli/src/prompt.rs`. Text: `kit/`.

podio ships the core prompts, built into the binary from this repo's `kit/`: `central.md`, `domain.md`, `deploy.md`, `host.md`, `handoff.md`, `common.md` and `prompt-profiles/code.md`. They are generic and public: they name no operator's paths, hosts or helpers, and a test checks that.

## Resolution

For each file, by its path in the kit (`PODIO_KIT`, else `<config root>/kit`):

1. the kit's file, when there is one. One that is there but can't be read, a dangling link included, is an error, never a fall back to the default;
2. else the built-in one;
3. then the kit's `<name>.local.md`, when there is one, is added after it, whichever it was. It holds the operator's own rules, so they need no copy of the whole file.

A kit is optional. A prompt profile (`PROMPT_PROFILES` in central's vars, default `code`) that is neither in the kit nor built in is refused.

## Order

The tier's prompt; for central, each prompt profile; for a domain launched with a skill, its charter ([skills.md](skills.md)); `common.md`; then the scope's own `common.md` beside the vars file, which adds to the rules above and wins where they conflict. Slots are filled last, over the whole text, so a `.local.md` file may use them. `handoff.md` stands alone. A domain's vars that set no `SCOPE` get the name of their launch folder, `<config root>/launch/<scope>/`.

A skill launch's hash covers the skill's files, the vars and the scope's `common.md`, not the core prompts or a `.local.md`. So those can change without a new approval, as the kit's prompts always could.

## Profiles

`PROMPT_PROFILES` in a thread's vars is a comma list; absent means `code,garita`, and `none` or empty means neither.

- **`code`** is a file, added to central's prompt.
- **`garita`** has no file. It says the scope's repos run garita for risk classes: every tier keeps its `{{IF GARITA: ...}}` text and drops its `{{IF NO GARITA: ...}}` text. Without it, no gate classes a PR, so the user merges each one unless the merge policy is `auto`. podio sets both conditions; no vars file needs to.

The tool guard's default profiles, `profiles.json`, resolve the same way: the kit's file, else the built-in one ([guard.md](guard.md)).
