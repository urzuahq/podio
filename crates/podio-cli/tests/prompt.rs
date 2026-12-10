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
        let mut child = Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env_clear()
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
        "podio: unknown prompt profile 'nope'; one of code, ops\n"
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
