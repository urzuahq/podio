#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

struct Kit {
    dir: PathBuf,
}

impl Kit {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-prompt-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["kit/prompt-profiles", "launch/s", "home"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let k = Kit { dir };
        k.file(
            "kit/domain.md",
            "# {{DOMAIN: the name}}\n{{IF REPLACING: Replacing {{OLD}}.}}\n\n",
        );
        k.file("kit/central.md", "# Central\n");
        k.file("kit/prompt-profiles/code.md", "Code profile.\n");
        k.file("kit/prompt-profiles/ops.md", "Ops profile.\n");
        k.file("kit/handoff.md", "Hand over to {{REPLACEMENT}}.\n");
        k.file("kit/common.md", "Common for {{DOMAIN}}.\n");
        k.file(
            "launch/s/api.json",
            &json!({"DOMAIN": "api", "IF REPLACING": false}).to_string(),
        );
        k
    }

    fn file(&self, rel: &str, text: &str) {
        fs::write(self.dir.join(rel), text).unwrap();
    }

    fn path(&self, rel: &str) -> String {
        self.dir.join(rel).display().to_string()
    }

    fn run(&self, args: &[&str], stdin: &str) -> Output {
        self.run_in(args, stdin, &[])
    }

    fn run_in(&self, args: &[&str], stdin: &str, env: &[(&str, &str)]) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env_clear()
            .envs(env.iter().copied())
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.dir.join("home"))
            .env("PODIO_KIT", self.dir.join("kit"))
            .env("PODIO_FALLBACK", "/bin/false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn transcript(&self, lines: &[Value]) -> String {
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        self.file("t.jsonl", &text);
        self.path("t.jsonl")
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn launch_line(vars: &str) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": [
        {"type": "text", "text": format!("<!-- orch-prompt tier=domain vars={vars} -->\nGo.")}
    ]}})
}

#[test]
fn fills_a_tier_with_common_and_the_scopes_rules() {
    let k = Kit::new();
    k.file("launch/s/common.md", "Scope rule for {{DOMAIN}}.\n");
    let o = k.run(
        &["prompt", "domain", "--vars", &k.path("launch/s/api.json")],
        "",
    );
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        text(&o),
        "# api\n\n\nCommon for api.\n\n\n# This scope's rules\n\nThese add to the rules above and win where they conflict.\n\nScope rule for api.\n"
    );
}

#[test]
fn central_takes_its_prompt_profiles() {
    let k = Kit::new();
    let o = k.run(
        &["prompt", "central", "--vars", "-", "--allow-unfilled"],
        r#"{"PROMPT_PROFILES": "ops, code"}"#,
    );
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        text(&o),
        "# Central\n\nOps profile.\n\nCode profile.\n\nCommon for {{DOMAIN}}.\n"
    );
    let o = k.run(
        &["prompt", "central", "--vars", "-"],
        r#"{"PROMPT_PROFILES": "nope"}"#,
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        "podio: unknown prompt profile 'nope'; one of code, garita, ops\n"
    );
}

#[test]
fn unfilled_slots_are_refused_unless_allowed() {
    let k = Kit::new();
    let o = k.run(&["prompt", "handoff"], "");
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        "podio: unfilled: [\"REPLACEMENT\"]  (run `podio placeholders handoff`)\n"
    );
    let o = k.run(&["prompt", "handoff", "--allow-unfilled"], "");
    assert_eq!(text(&o), "Hand over to {{REPLACEMENT}}.\n");
    let o = k.run(&["prompt", "bogus"], "");
    assert_eq!(
        err(&o),
        "podio: unknown tier 'bogus'; one of central, domain, deploy, host\n"
    );
}

#[test]
fn the_hook_reloads_the_launch_prompt_after_compaction() {
    let k = Kit::new();
    let t = k.transcript(&[launch_line(&k.path("launch/s/api.json"))]);
    let o = k.run(
        &["prompt-hook"],
        &json!({"source": "compact", "transcript_path": t}).to_string(),
    );
    assert!(o.status.success(), "{}", err(&o));
    let v: Value = serde_json::from_str(&text(&o)).unwrap();
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
    let ctx = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        ctx.starts_with("Your standing instructions, re-loaded"),
        "{ctx}"
    );
    assert!(ctx.ends_with("# api\n\n\nCommon for api.\n"), "{ctx}");

    let o = k.run(
        &["prompt-hook"],
        &json!({"source": "startup", "transcript_path": t}).to_string(),
    );
    assert!(
        o.status.success() && o.stdout.is_empty(),
        "a fresh session already has its prompt"
    );
}

#[test]
fn the_hook_lets_a_session_start_whatever_goes_wrong() {
    let k = Kit::new();
    k.file("launch/s/partial.json", r#"{"DOMAIN": "TODO"}"#);
    let t = k.transcript(&[launch_line(&k.path("launch/s/partial.json"))]);
    let unfilled = k.run(
        &["prompt-hook"],
        &json!({"source": "clear", "transcript_path": t}).to_string(),
    );
    let missing = k.run(
        &["prompt-hook"],
        &json!({"source": "clear", "transcript_path": "/nonexistent"}).to_string(),
    );
    let junk = k.run(&["prompt-hook"], "not json");
    for o in [&unfilled, &missing, &junk] {
        assert_eq!(o.status.code(), Some(0), "{}", err(o));
        assert!(o.stdout.is_empty());
    }
    assert!(
        err(&unfilled).starts_with("podio: unfilled:"),
        "{}",
        err(&unfilled)
    );
    let log = fs::read_to_string(k.dir.join("home/.local/share/podio/guard/errors.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 3, "{log}");
    assert!(log.contains("\"kind\": \"hook.error\""), "{log}");
}

#[test]
fn placeholders_lists_each_slot_once_with_its_description() {
    let k = Kit::new();
    k.file(
        "kit/domain.md",
        "# {{DOMAIN: the name}} {{IF REPLACING: {{OLD: who é}}}}\n",
    );
    let o = k.run(&["placeholders", "domain"], "");
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        text(&o),
        "{\n  \"DOMAIN\": \"the name\",\n  \"IF REPLACING\": \"true to keep this block, false to drop it\",\n  \"OLD\": \"who \\u00e9\"\n}\n"
    );
    let o = k.run(&["placeholders", "central"], "");
    let v: Value = serde_json::from_str(&text(&o)).unwrap();
    assert!(v["PROMPT_PROFILES"]
        .as_str()
        .unwrap()
        .starts_with("comma list"));
    assert_eq!(v["DOMAIN"], "");
    let o = k.run(&["placeholders", "bogus"], "");
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        "podio: unknown tier 'bogus'; one of central, domain, deploy, host\n"
    );
}

#[test]
fn a_new_session_in_a_thread_with_a_marks_file_reloads_and_adopt_writes_one() {
    let k = Kit::new();
    fs::create_dir_all(k.dir.join("home/.config/podio/launch/s")).unwrap();
    let vars = k.dir.join("home/.config/podio/launch/s/api.json");
    fs::copy(k.dir.join("launch/s/api.json"), &vars).unwrap();
    let thread = [("T3CODE_THREAD_ID", "mcp:old-1")];
    let startup = json!({"source": "startup", "transcript_path": k.path("none.jsonl")}).to_string();

    let o = k.run_in(&["prompt-hook"], &startup, &thread);
    assert!(
        o.status.success() && o.stdout.is_empty(),
        "a first launch has no marks file and stays silent: {}",
        err(&o)
    );

    let outside = k.run(
        &[
            "launch",
            "domain",
            "--vars",
            &k.path("launch/s/api.json"),
            "--project",
            &k.path("home"),
            "--adopt",
            "mcp:old-1",
        ],
        "",
    );
    assert!(
        !outside.status.success(),
        "vars outside the launch folder are refused"
    );
    assert!(
        err(&outside).contains("under <config root>/launch/"),
        "{}",
        err(&outside)
    );
    let bad = k.run(
        &[
            "launch",
            "domain",
            "--vars",
            &vars.display().to_string(),
            "--project",
            &k.path("home"),
            "--adopt",
            "not a thread",
        ],
        "",
    );
    assert!(!bad.status.success(), "a malformed thread id is refused");

    let o = k.run(
        &[
            "launch",
            "domain",
            "--vars",
            &vars.display().to_string(),
            "--project",
            &k.path("home"),
            "--adopt",
            "mcp:old-1",
        ],
        "",
    );
    assert!(o.status.success(), "{}", err(&o));
    let made: Value = serde_json::from_str(&text(&o)).unwrap();
    assert_eq!(made["adopted"], true);
    let mark: Value = serde_json::from_str(
        &fs::read_to_string(k.dir.join("home/.local/share/podio/marks/mcp_old-1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(mark["tier"], "domain");
    assert_eq!(mark["thread"], "mcp:old-1");

    let o = k.run_in(&["prompt-hook"], &startup, &thread);
    assert!(o.status.success(), "{}", err(&o));
    let v: Value = serde_json::from_str(&text(&o)).unwrap();
    let ctx = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        ctx.starts_with("Your standing instructions, re-loaded") && ctx.contains("# api"),
        "a provider switch starts a new session, and the marks file reloads it: {ctx}"
    );
    let mut launched = mark;
    launched.as_object_mut().unwrap().remove("adopted");
    fs::write(
        k.dir.join("home/.local/share/podio/marks/mcp_old-1.json"),
        launched.to_string(),
    )
    .unwrap();
    let o = k.run_in(&["prompt-hook"], &startup, &thread);
    assert!(
        o.status.success() && o.stdout.is_empty(),
        "the first session of a thread podio launch just started already has its prompt"
    );
    launched["at"] = json!("2099-01-01T00:00:00+00:00");
    fs::write(
        k.dir.join("home/.local/share/podio/marks/mcp_old-1.json"),
        launched.to_string(),
    )
    .unwrap();
    let o = k.run_in(&["prompt-hook"], &startup, &thread);
    assert!(
        text(&o).contains("re-loaded"),
        "a launch time in the future never holds the reload off: {}",
        err(&o)
    );
    let o = k.run_in(
        &["prompt-hook"],
        &startup,
        &[("T3CODE_THREAD_ID", "mcp:other-2")],
    );
    assert!(
        o.status.success() && o.stdout.is_empty(),
        "another thread's mark is not this one's"
    );
}

#[test]
fn adopt_replaces_only_an_earlier_adoption_and_dry_run_writes_nothing() {
    let k = Kit::new();
    fs::create_dir_all(k.dir.join("home/.config/podio/launch/s")).unwrap();
    let vars = k.dir.join("home/.config/podio/launch/s/api.json");
    fs::copy(k.dir.join("launch/s/api.json"), &vars).unwrap();
    let vars = vars.display().to_string();
    let home = k.path("home");
    let marks = k.dir.join("home/.local/share/podio/marks");
    let adopt = |thread: &str, extra: &[&str]| {
        let mut args = vec![
            "launch",
            "domain",
            "--vars",
            &vars,
            "--project",
            &home,
            "--adopt",
            thread,
        ];
        args.extend_from_slice(extra);
        k.run(&args, "")
    };

    let o = adopt("mcp:dry-1", &["--dry-run"]);
    assert!(o.status.success(), "{}", err(&o));
    let v: Value = serde_json::from_str(&text(&o)).unwrap();
    assert_eq!(v["mark"]["adopted"], true, "{v}");
    assert!(
        !marks.join("mcp_dry-1.json").exists(),
        "a dry run writes no marks file"
    );

    assert!(adopt("mcp:re-1", &[]).status.success());
    let o = adopt("mcp:re-1", &[]);
    assert!(o.status.success(), "an adoption may be redone: {}", err(&o));

    let skilled = json!({"tier": "domain", "vars": vars, "thread": "mcp:sk-1", "skill": "release",
        "skill_version": 1, "skill_hash": "ab", "scope": "s", "decision": "9"});
    fs::write(marks.join("mcp_sk-1.json"), skilled.to_string()).unwrap();
    let o = adopt("mcp:sk-1", &[]);
    assert!(
        !o.status.success(),
        "a launch's skill mark is never replaced"
    );
    assert!(
        err(&o).contains("already has a mark from podio launch"),
        "{}",
        err(&o)
    );
    let kept: Value =
        serde_json::from_str(&fs::read_to_string(marks.join("mcp_sk-1.json")).unwrap()).unwrap();
    assert_eq!(kept, skilled, "the skill mark is untouched");

    fs::write(marks.join("mcp_cut-1.json"), "{\"tier\": \"dom").unwrap();
    let o = adopt("mcp:cut-1", &[]);
    assert!(
        !o.status.success() && err(&o).contains("not a valid mark"),
        "a broken mark is named as such and kept: {}",
        err(&o)
    );
}

#[test]
fn a_kit_with_no_core_prompts_gets_the_built_in_ones() {
    let k = Kit::new();
    fs::remove_dir_all(k.dir.join("kit")).unwrap();
    for tier in ["central", "domain", "deploy", "host", "handoff"] {
        let o = k.run(&["prompt", tier, "--allow-unfilled"], "");
        assert!(o.status.success(), "{tier}: {}", err(&o));
        let t = text(&o);
        assert_eq!(
            t.contains("## Rules every thread follows"),
            tier != "handoff",
            "{tier}"
        );
        assert_eq!(t.contains("# Code profile"), tier == "central", "{tier}");
    }
    let o = k.run(&["placeholders", "domain"], "");
    assert!(text(&o).contains("\"DOMAIN\""), "{}", err(&o));
}

#[test]
fn a_kit_file_wins_over_the_built_in_one_and_a_local_file_adds_to_either() {
    let k = Kit::new();
    fs::remove_file(k.dir.join("kit/common.md")).unwrap();
    k.file("kit/common.local.md", "House rule for {{DOMAIN}}.\n");
    k.file("kit/domain.local.md", "Domain extra.\n");
    let vars = k.path("launch/s/api.json");
    let o = k.run(&["prompt", "domain", "--vars", &vars], "");
    assert!(o.status.success(), "{}", err(&o));
    let t = text(&o);
    let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("no {s:?} in {t}"));
    assert!(
        t.starts_with("# api\n"),
        "the kit's own domain.md, not the built-in: {t}"
    );
    assert!(
        at("Domain extra.") < at("## Rules every thread follows")
            && at("## Rules every thread follows") < at("House rule for api."),
        "each local file follows the text it adds to: {t}"
    );
}

#[test]
fn a_kit_file_that_cannot_be_read_is_an_error_not_the_default() {
    let k = Kit::new();
    fs::remove_file(k.dir.join("kit/common.md")).unwrap();
    std::os::unix::fs::symlink("/nonexistent", k.dir.join("kit/common.md")).unwrap();
    let vars = k.path("launch/s/api.json");
    let o = k.run(&["prompt", "domain", "--vars", &vars], "");
    assert!(!o.status.success(), "{}", text(&o));
    assert!(err(&o).contains("can't read"), "{}", err(&o));
}

/// The built-in prompts are public and for anyone: no one operator's paths, hosts or helpers.
#[test]
fn the_built_in_prompts_name_no_operators_own_setup() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../kit");
    for f in [
        "central.md",
        "domain.md",
        "deploy.md",
        "host.md",
        "handoff.md",
        "common.md",
        "prompt-profiles/code.md",
    ] {
        let t = fs::read_to_string(root.join(f)).unwrap();
        for own in [
            "dotfiles",
            "devbox",
            "/home/",
            "~/.config/",
            "~/.local/",
            "ORCH_",
            ".orch",
        ] {
            assert!(!t.contains(own), "{f} names {own}");
        }
    }
}

#[test]
fn garita_is_a_profile_on_by_default_and_a_scope_without_it_is_not_told_to_run_it() {
    let k = Kit::new();
    fs::remove_dir_all(k.dir.join("kit")).unwrap();
    for (profiles, on, code) in [
        (None, true, true),
        (Some("code,garita"), true, true),
        (Some("code"), false, true),
        (Some("none"), false, false),
    ] {
        let mut vars = json!({"DOMAIN": "api"});
        if let Some(p) = profiles {
            vars["PROMPT_PROFILES"] = json!(p);
        }
        k.file("launch/s/p.json", &vars.to_string());
        for tier in ["central", "domain"] {
            let v = k.path("launch/s/p.json");
            let o = k.run(&["prompt", tier, "--vars", &v, "--allow-unfilled"], "");
            assert!(o.status.success(), "{}", err(&o));
            let t = text(&o);
            let named = t
                .lines()
                .any(|l| l.contains("garita") && !l.contains(".garita/**"));
            assert_eq!(named, on, "{tier} {profiles:?}");
            assert_eq!(t.contains("### Risk class and who merges"), on, "{tier}");
            assert_eq!(t.contains("### Review and who merges"), !on, "{tier}");
            assert_eq!(t.contains("# Code profile"), code && tier == "central");
            assert!(!t.contains("{{IF"), "{tier}: every block is decided");
        }
    }
    let o = k.run(&["placeholders", "domain"], "");
    assert!(
        !text(&o).contains("GARITA"),
        "no vars file sets it: {}",
        text(&o)
    );
}

#[test]
fn a_domains_scope_comes_from_its_launch_folder_when_its_vars_name_none() {
    let k = Kit::new();
    k.file("kit/domain.md", "# {{DOMAIN}} in {{SCOPE}}\n");
    fs::create_dir_all(k.dir.join("home/.config/podio/launch/shop")).unwrap();
    let old = "home/.config/podio/launch/shop/api.json";
    k.file(old, &json!({"DOMAIN": "api"}).to_string());
    let o = k.run(&["prompt", "domain", "--vars", &k.path(old)], "");
    assert!(text(&o).starts_with("# api in shop\n"), "{}", err(&o));
    k.file(old, &json!({"DOMAIN": "api", "SCOPE": "own"}).to_string());
    let o = k.run(&["prompt", "domain", "--vars", &k.path(old)], "");
    assert!(text(&o).starts_with("# api in own\n"), "{}", err(&o));
    let o = k.run(
        &["prompt", "domain", "--vars", &k.path("launch/s/api.json")],
        "",
    );
    assert!(err(&o).contains("SCOPE"), "a file elsewhere names no scope");
}
