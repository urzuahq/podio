# Setting podio up on a machine

1. **Install the binary:** `podio install --init` writes `~/.local/bin/podio` and the versioned binary behind it. After that, `podio install` updates every machine in the hosts file.
2. **List your machines** in the hosts file (`PODIO_HOSTS_FILE`, else `~/.config/podio/hosts.json`): `[{"name": "box", "local": true}, {"name": "box2", "ssh": "box2", "env": "<T3 environment id>"}]`. Add `"production": true` to a machine that holds production credentials.
3. **Register the exec tool:** `podio cell --register`.
4. **Add the hooks** to each Claude account's `settings.json`:
   - `PreToolUse`, matcher `*`: `<home>/.local/bin/podio guard-hook` ([guard.md](../spec/guard.md));
   - `SessionStart`, matcher `startup|resume|clear|compact`: `<home>/.local/bin/podio prompt-hook`, which loads a thread's instructions again.
5. **Check it:** `podio doctor`.
6. **Launch the threads:** the host agent and, if you ship to production, the deploy orchestrator; then central. `podio placeholders <tier>` lists what each vars file needs. Keep vars files under `<config root>/launch/<scope>/`.
7. **Declare risk classes** in each repo's garita configuration, or leave garita out with `"PROMPT_PROFILES": "code"`. Until a repo has classes, every PR there goes to you.
8. **Start with one repo and one domain,** and add more once a full cycle has worked.

A kit is optional: it holds your own skills and any prompt or guard profile you want to change ([prompts.md](../spec/prompts.md)).
