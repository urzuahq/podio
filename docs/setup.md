# Setting podio up on a machine

1. **Build and install the binary.** podio has no releases yet, so the first copy comes from a checkout. You need Git and [Rust](https://rustup.rs); rustup fetches the version the repo pins.

   ```sh
   git clone https://github.com/urzuahq/podio && cd podio
   cargo build --release --locked -p podio-cli
   ./target/release/podio install --init
   ```

   This writes `~/.local/bin/podio`, a small wrapper, and the versioned binary behind it. `~/.local/bin` must be on your `PATH`. To update, pull, build again and run `./target/release/podio install`: it updates every machine in the hosts file. A wrapper that is there keeps its settings, with `--init` too.

   **Before going back to an older podio,** run `podio task records` in each scope: `reserved` must be empty. A reservation holds the price of a task that may already be on the market, and an older podio can't settle it or count its price. Settle each one first by running its dispatch again (`podio task status <id>` prints the command), or have central release it.
2. **List your machines** in the hosts file, `~/.config/podio/hosts.json` unless the machine uses other folders ([below](#which-folders-a-machine-uses)): `[{"name": "box", "local": true}, {"name": "box2", "ssh": "box2", "env": "<T3 environment id>"}]`. The T3 environment id is in `~/.t3/userdata/environment-id` on that machine. Add `"production": true` to a machine that holds production credentials.
3. **Set up your Claude accounts:** run `podio wire --dry-run` to see what would change, then `podio wire`. It puts podio's hooks, [code mode](code-mode.md) and the permission to use it in every account of this user (`~/.claude` and `~/.claude-*`), and leaves the rest of each file alone. Before its first change to a file it keeps a copy beside it as `<name>.before-podio`, with the same permissions; the copy of `.claude.json` holds that account's credentials, so delete it once you're happy with the result. Run it again after adding an account.
   - `PreToolUse` runs `podio guard-hook` ([guard.md](../spec/guard.md)).
   - `SessionStart` runs `podio prompt-hook`, which loads a thread's instructions again.
4. **Check it:** `podio doctor` names any account that no longer matches. If your agents push with a login of their own, set `podio security set agent_git "<their gitconfig> <its credential helper>"`, and run `podio doctor` in an agent's shell: it fails when another helper took its place. `gh auth setup-git` puts one there when `GIT_CONFIG_GLOBAL` names that file.
5. **Launch the threads.** A *scope* is what one central covers, such as an organisation; pick a short lower-case name and set `PODIO_SCOPE` to it. A *tier* is a thread's role: `central`, `host`, `deploy` or `domain`. For each thread:

   1. `podio placeholders <tier>` lists what its vars file needs.
   2. Write the values as JSON to `~/.config/podio/launch/<scope>/<thread>.json`. podio reads the file again whenever the thread's session starts anew, so keep it there.
   3. `podio launch <tier> --vars <file> --project <repo path> --roster <name>` starts the thread and prints its id. Add `--dry-run` to look first.

   Launch **central first**, with `IF HAS_HOST` and `IF HAS_DEPLOY` false and `IF NO_DEPLOY` true: the others need its link and ids. Then launch the host agent and, if you ship to production, the deploy orchestrator. Put their links and ids in central's vars file, turn the conditions round for each one you launched, and tell central about them; its instructions have them from its next session start.
6. **Declare risk classes** in each repo's garita configuration, or leave garita out with `"PROMPT_PROFILES": "code"`. Until a repo has classes, every PR there goes to you.
7. **Start with one repo and one domain,** and add more once a full cycle has worked.

A kit is optional: it holds your own skills and any prompt or guard profile you want to change ([prompts.md](../spec/prompts.md)).

## Which folders a machine uses

`podio where` prints them: `state_root` holds each scope's store, `config_root` the hosts and vars files, and `kit` the kit. podio's own are `~/.local/share/podio` and `~/.config/podio`.

A machine set up earlier may use `~/.local/share/orchestration` and `~/.config/orchestration`. Its wrapper says so in `export` lines, which `podio install` keeps. Then the hosts and vars files above go under `~/.config/orchestration`; security settings stay in `~/.config/podio` on every machine. A file in a folder the machine doesn't use is ignored without a warning.

`podio install --init` writes a wrapper only where none is. It changes nothing and says why when it would have to guess: the machine has stores, a hosts file, vars files or a kit in folders of both kinds, or the file at `~/.local/bin/podio` sets `PODIO_` variables but isn't a wrapper podio can update. With folders of both kinds, choose the one in `~/.local/share` that holds your stores. Then write the wrapper yourself, make it executable, and run `podio install` without `--init`, which fills in the version. For podio's own folders:

```sh
#!/bin/sh
exec "$HOME/.local/lib/podio/podio-none" "$@"
```

For the older ones, put the `export` lines from [cutover.md](cutover.md#installing-a-release-binary) between the two. The `exec` line must be the last.
