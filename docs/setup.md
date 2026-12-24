# Setting podio up on a machine

1. **Install the binary:** `podio install --init` writes `~/.local/bin/podio` and the versioned binary behind it. After that, `podio install` updates every machine in the hosts file.
2. **List your machines** in the hosts file (`PODIO_HOSTS_FILE`, else `~/.config/podio/hosts.json`): `[{"name": "box", "local": true}, {"name": "box2", "ssh": "box2", "env": "<T3 environment id>"}]`. Add `"production": true` to a machine that holds production credentials.
3. **Set up your Claude accounts:** `podio wire` puts podio's hooks, [code mode](code-mode.md) and the permission to use it in every account of this user (`~/.claude` and `~/.claude-*`), and leaves the rest of each file alone. Before its first change to a file it keeps a copy beside it as `<name>.before-podio`, with the same permissions; the copy of `.claude.json` holds that account's credentials, so delete it once you're happy with the result; `--dry-run` shows what would change. Run it again after adding an account.
   - `PreToolUse` runs `podio guard-hook` ([guard.md](../spec/guard.md)).
   - `SessionStart` runs `podio prompt-hook`, which loads a thread's instructions again.
4. **Check it:** `podio doctor` names any account that no longer matches. If your agents push with a login of their own, set `podio security set agent_git "<their gitconfig> <its credential helper>"`, and run `podio doctor` in an agent's shell: it fails when another helper took its place. `gh auth setup-git` puts one there when `GIT_CONFIG_GLOBAL` names that file.
5. **Launch the threads:** the host agent and, if you ship to production, the deploy orchestrator; then central. `podio placeholders <tier>` lists what each vars file needs. Keep vars files under `<config root>/launch/<scope>/`.
6. **Declare risk classes** in each repo's garita configuration, or leave garita out with `"PROMPT_PROFILES": "code"`. Until a repo has classes, every PR there goes to you.
7. **Start with one repo and one domain,** and add more once a full cycle has worked.

A kit is optional: it holds your own skills and any prompt or guard profile you want to change ([prompts.md](../spec/prompts.md)).
