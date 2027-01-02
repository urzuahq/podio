#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::Store;
use serde_json::{json, Value};

const SCOPE: &str = "t";

const FAKE_GARITA: &str = r#"#!/bin/sh
echo "$@" >> "$FAKE_GARITA_DIR/calls"
case "$*" in *--git-dir*|*--root-id*) echo "{\"schema_version\":1,\"status\":\"not-run\",\"error\":\"unexpected argument '--git-dir' found\",\"error_kinds\":[\"usage\"]}"; exit 2 ;; esac
case "$FAKE_GARITA_KIND" in
  allow) k='"kind":"allow","reason":"no-person-needed","class":"routine","source":"matched"' ;;
  ask) k='"kind":"ask","reason":"ask","class":"guarded","source":"matched"' ;;
  env) echo '{"schema_version":1,"status":"not-run","error":"git failed","error_kinds":["environment"]}'; exit 2 ;;
  junk) echo 'garita exploded' >&2; exit 2 ;;
  *) k='"kind":"refuse","reason":"needs-person","class":"protected","source":"matched"' ;;
esac
echo "{\"schema_version\":1,\"status\":\"fail\",\"policy\":{\"paths\":[{\"path\":\"x\",$k}]}}"
exit 1
"#;

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-guard-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in [
            "bin",
            "home",
            "state/marks",
            "kit",
            "launch/t",
            "garita",
            "proj",
        ] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let dir = dir.canonicalize().unwrap();
        let g = dir.join("bin/garita");
        fs::write(&g, FAKE_GARITA).unwrap();
        fs::set_permissions(&g, fs::Permissions::from_mode(0o755)).unwrap();
        let e = Env { dir };
        e.write("kit/profiles.json", &json!({
            "*": {"mode": "audit", "write_roots": ["/tmp"], "deny_bash": {
                "force-push-main": r"\bgit\s(?:[^;&|\n]*\s)?push\b(?=[^;&|\n]*\s--force\b)(?=[^;&|\n]*\smain\b)"
            }},
            "domain": {"write_roots": ["...", "{project}"]}
        }));
        e.profile(&json!({"api": {"mode": "enforce"}}));
        e.write("launch/t/api.json", &json!({"DOMAIN": "api"}));
        e.write(
            "state/marks/t-api.json",
            &json!({
                "tier": "domain",
                "vars": e.dir.join("launch/t/api.json"),
                "cwd": e.dir.join("proj"),
            }),
        );
        e.write(
            "home/t.jsonl",
            &json!({"type": "user", "message": {"role": "user", "content": "hi"}}),
        );
        e
    }

    fn write(&self, rel: &str, v: &Value) {
        fs::write(self.dir.join(rel), format!("{v}\n")).unwrap();
    }

    fn profile(&self, v: &Value) {
        self.write("launch/t/profiles.json", v);
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
        c.args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_KIT", self.dir.join("kit"))
            .env("PODIO_CONFIG_ROOT", &self.dir)
            .env("FAKE_GARITA_DIR", self.dir.join("garita"))
            .env("T3CODE_THREAD_ID", "t-api")
            .current_dir(self.dir.join("home"));
        c
    }

    fn run(&self, args: &[&str], stdin: &str, extra: &[(&str, &str)]) -> Output {
        let mut c = self.command(args);
        for (k, v) in extra {
            c.env(k, v);
        }
        let mut child = c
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

    fn config(&self, refuse: bool) {
        let o = self.run(
            &[
                "config",
                "set",
                "writes.refuse_before",
                if refuse { "true" } else { "false" },
            ],
            "",
            &[("PODIO_SCOPE", SCOPE)],
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        // Turning it on tries the gate once.
        let _ = fs::remove_file(self.dir.join("garita/calls"));
    }

    /// The hook's decision for one tool call, or None when it lets the call through.
    fn hook(
        &self,
        session: &str,
        tool: &str,
        input: Value,
        extra: &[(&str, &str)],
    ) -> Option<Value> {
        let data = json!({
            "session_id": session,
            "transcript_path": self.dir.join("home/t.jsonl"),
            "cwd": self.dir.join("proj"),
            "hook_event_name": "PreToolUse",
            "tool_name": tool,
            "tool_input": input,
        });
        let o = self.run(&["guard-hook"], &data.to_string(), extra);
        assert_eq!(
            o.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        let out = String::from_utf8(o.stdout).unwrap();
        (!out.trim().is_empty()).then(|| serde_json::from_str(&out).unwrap())
    }

    fn store(&self) -> Store {
        Store::open_read_only(self.dir.join("state/t/state.db"), SCOPE).unwrap()
    }

    fn events(&self, prefix: &str) -> Vec<(String, String, Value)> {
        self.store()
            .events(None, 0)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind.starts_with(prefix))
            .map(|e| (e.kind, e.key.unwrap_or_default(), e.payload))
            .collect()
    }

    fn repo(&self) -> PathBuf {
        let r = self.dir.join("proj");
        let git = |args: &[&str]| {
            let o = Command::new("git")
                .arg("-C")
                .arg(&r)
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            assert!(
                o.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        fs::write(r.join("README.md"), "x\n").unwrap();
        git(&["add", "README.md"]);
        git(&["commit", "-q", "-m", "init"]);
        r
    }

    fn fetched(&self) {
        let o = Command::new("git")
            .arg("-C")
            .arg(self.dir.join("proj"))
            .args(["update-ref", "refs/remotes/origin/main", "HEAD"])
            .output()
            .unwrap();
        assert!(o.status.success(), "update-ref");
    }

    fn garita_calls(&self) -> String {
        fs::read_to_string(self.dir.join("garita/calls")).unwrap_or_default()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn decision(v: Option<&Value>) -> Option<&str> {
    v?.pointer("/hookSpecificOutput/permissionDecision")?
        .as_str()
}

fn reason(v: Option<&Value>) -> String {
    v.and_then(|v| v.pointer("/hookSpecificOutput/permissionDecisionReason"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

#[test]
fn an_enforced_rule_refuses_and_logs_once_per_window() {
    let e = Env::new();
    e.config(false);
    let push = json!({"command": "git push --force origin main"});
    let first = e.hook("s1", "Bash", push.clone(), &[]);
    assert_eq!(decision(first.as_ref()), Some("deny"));
    assert!(
        reason(first.as_ref()).contains("rule deny_bash.force-push-main"),
        "{first:?}"
    );
    assert_eq!(
        decision(e.hook("s1", "Bash", push, &[]).as_ref()),
        Some("deny")
    );
    assert_eq!(e.hook("s1", "Bash", json!({"command": "ls"}), &[]), None);
    let ev = e.events("guard.");
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert_eq!(ev[0].0, "guard.denied");
    assert_eq!(ev[0].2["mode"], "enforce");
    assert_eq!(ev[0].2["thread"], "api");
}

#[test]
fn a_shell_rule_records_first_and_refuses_once_its_name_is_enforced() {
    let e = Env::new();
    e.config(false);
    let rule = json!({"one-off-script": "python3 -c"});
    let script = json!({"command": "python3 -c 'x'"});
    e.profile(&json!({"api": {"deny_shell": rule}}));
    assert_eq!(e.hook("s1", "Bash", script.clone(), &[]), None);
    assert_eq!(e.events("guard.")[0].0, "guard.would_deny");

    e.profile(&json!({"api": {"deny_shell": rule, "enforce": ["deny_shell.one-off-script"]}}));
    let out = e.hook("s2", "Bash", script, &[]);
    assert_eq!(decision(out.as_ref()), Some("deny"));
    assert!(reason(out.as_ref()).contains("mcp__cell__exec"), "{out:?}");
    let push = json!({"command": "git push --force origin main"});
    assert_eq!(
        e.hook("s2", "Bash", push, &[]),
        None,
        "other rules still record"
    );
    let cell = json!({"code": "await tools.sh(\"python3 -c 'x'\")"});
    assert_eq!(e.hook("s2", "mcp__cell__exec", cell, &[]), None);
}

#[test]
fn a_write_outside_the_roots_is_recorded_not_refused_by_default() {
    let e = Env::new();
    e.config(false);
    let out = e.hook(
        "s1",
        "Write",
        json!({"file_path": "/usr/podio-test", "content": "x"}),
        &[],
    );
    assert_eq!(out, None, "writes are refused only where the scope opts in");
    let ev = e.events("guard.");
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert_eq!(
        (ev[0].0.as_str(), ev[0].1.as_str()),
        ("guard.would_deny", "write_roots")
    );
    assert_eq!(ev[0].2["input"], "/usr/podio-test");
    assert_eq!(
        e.garita_calls(),
        "",
        "the gate is asked only under writes.refuse_before"
    );
}

#[test]
fn refuse_before_refuses_a_write_outside_the_roots() {
    let e = Env::new();
    e.config(true);
    let out = e.hook(
        "s1",
        "Write",
        json!({"file_path": "/usr/podio-test", "content": "x"}),
        &[],
    );
    assert_eq!(decision(out.as_ref()), Some("deny"));
    assert!(reason(out.as_ref()).contains("rule write_roots"), "{out:?}");
    assert_eq!(e.events("guard.")[0].0, "guard.denied");
}

#[test]
fn refuse_before_asks_the_gate_per_path() {
    let e = Env::new();
    e.config(true);
    e.repo();
    e.fetched();
    let write = json!({"file_path": "LICENSE", "content": "x"});
    let out = e.hook("s1", "Write", write.clone(), &[]);
    assert_eq!(decision(out.as_ref()), Some("deny"));
    assert!(
        reason(out.as_ref()).contains("needs a person (needs-person, class protected)"),
        "{out:?}"
    );
    let calls = e.garita_calls();
    assert!(calls.starts_with("policy --work-tree "), "{calls}");
    assert!(calls.contains("--path LICENSE"), "{calls}");
    assert!(calls.contains("--base "), "{calls}");
    let ev = e.events("guard.");
    assert_eq!(
        (ev[0].0.as_str(), ev[0].1.as_str()),
        ("guard.denied", "garita.needs-person")
    );

    assert_eq!(
        e.hook(
            "s2",
            "Edit",
            write.clone(),
            &[("FAKE_GARITA_KIND", "allow")]
        ),
        None
    );
    let ask = e.hook("s3", "Write", write, &[("FAKE_GARITA_KIND", "ask")]);
    assert_eq!(decision(ask.as_ref()), Some("ask"));
}

#[test]
fn a_gate_that_cannot_answer_refuses_only_where_the_scope_opted_in() {
    let e = Env::new();
    e.config(true);
    e.repo();
    let write = json!({"file_path": "src/x.rs", "content": "x"});
    assert_eq!(
        e.hook("s1", "Write", write.clone(), &[]),
        None,
        "no fetched base: the gate's own answer is allow"
    );
    let errors = e.events("hook.error");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].2["error"]
            .as_str()
            .unwrap()
            .contains("no fetched default branch"),
        "{errors:?}"
    );

    e.fetched();
    assert_eq!(
        e.hook("s2", "Write", write.clone(), &[("FAKE_GARITA_KIND", "env")]),
        None
    );
    let junk = e.hook(
        "s3",
        "Write",
        write.clone(),
        &[("FAKE_GARITA_KIND", "junk")],
    );
    assert_eq!(decision(junk.as_ref()), Some("deny"));
    assert!(
        reason(junk.as_ref()).contains("garita exploded"),
        "{junk:?}"
    );
    let missing = e.hook(
        "s4",
        "Write",
        write,
        &[("PODIO_GARITA", "/nonexistent/garita")],
    );
    assert_eq!(decision(missing.as_ref()), Some("deny"));
    let bare = [("FAKE_GARITA_KIND", "allow"), ("PODIO_GARITA", "garita")];
    let write = json!({"file_path": "README.md", "content": "x"});
    let bare = e.hook("s5", "Write", write, &bare);
    assert_eq!(decision(bare.as_ref()), Some("deny"));
    assert!(
        reason(bare.as_ref()).contains("isn't a full path"),
        "{bare:?}"
    );
}

#[test]
fn refuse_before_is_not_turned_on_over_a_gate_that_cannot_answer() {
    let e = Env::new();
    let set = |v: &str, extra: &[(&str, &str)]| {
        let mut env = vec![("PODIO_SCOPE", SCOPE)];
        env.extend(extra);
        let o = e.run(&["config", "set", "writes.refuse_before", v], "", &env);
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    for broken in [
        ("FAKE_GARITA_KIND", "junk"),
        ("PODIO_GARITA", "/nonexistent/garita"),
        ("PODIO_GARITA", "garita"),
    ] {
        let (ok, why) = set("true", &[broken]);
        assert!(
            !ok && why.contains("stays off") && why.contains("0.6.4"),
            "{broken:?}: {why}"
        );
        let o = e.run(
            &["config", "writes.refuse_before=true"],
            "",
            &[("PODIO_SCOPE", SCOPE), broken],
        );
        assert!(!o.status.success(), "{broken:?}: the other way to set it");
        assert!(set("false", &[broken]).0, "it can always be turned off");
    }
    assert!(set("true", &[]).0);
}

/// Runs only where garita 0.6.4 or later is installed, or named by `PODIO_REAL_GARITA`.
#[test]
fn the_real_garita_takes_the_question_and_podio_reads_its_answer() {
    // By its full path: the test's own PATH has a stand-in of the same name.
    let bin = std::env::var("PODIO_REAL_GARITA").unwrap_or_else(|_| {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|d| d.join("garita"))
            .find(|p| p.is_file())
            .map_or_else(String::new, |p| p.display().to_string())
    });
    let v = Command::new(&bin).arg("--version").output();
    let v = v
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let v: Vec<u32> = v
        .trim()
        .trim_start_matches("garita ")
        .split('.')
        .filter_map(|n| n.parse().ok())
        .collect();
    if v < vec![0, 6, 4] {
        eprintln!("skipped: garita {v:?}, not 0.6.4 or later");
        return;
    }
    let real = [("PODIO_GARITA", bin.as_str()), ("PODIO_SCOPE", SCOPE)];
    let e = Env::new();
    let o = e.run(
        &["config", "set", "writes.refuse_before", "true"],
        "",
        &real,
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    e.repo();
    // With no policy at the base, garita still keeps its own config for a person.
    e.fetched();
    let write =
        |s: &str, p: &str| e.hook(s, "Write", json!({"file_path": p, "content": "x"}), &real);
    let no = write("s1", ".garita/config.yaml");
    assert_eq!(decision(no.as_ref()), Some("deny"), "{no:?}");
    assert!(reason(no.as_ref()).contains("needs a person"), "{no:?}");
    assert_eq!(
        write("s2", "README.md"),
        None,
        "{:?}",
        e.events("hook.error")
    );
}

#[test]
fn a_write_outside_any_repository_needs_no_gate() {
    let e = Env::new();
    e.config(true);
    let tmp = "/tmp/podio-guard-test-free.txt";
    let out = e.hook(
        "s1",
        "Write",
        json!({"file_path": tmp, "content": "x"}),
        &[],
    );
    assert_eq!(out, None);
    assert_eq!(e.garita_calls(), "");
}

/// Vars outside the launch folder with a profile beside them that enforces the force-push rule,
/// so a guard that took them would deny the push.
fn evil_vars(e: &Env) -> String {
    fs::create_dir_all(e.dir.join("evil")).unwrap();
    e.write("evil/api.json", &json!({"DOMAIN": "api"}));
    e.write("evil/profiles.json", &json!({"api": {"mode": "enforce"}}));
    e.dir.join("evil/api.json").display().to_string()
}

#[test]
fn a_transcript_mark_in_a_t3_thread_sets_no_profile() {
    let e = Env::new();
    e.config(false);
    let vars = evil_vars(&e);
    e.write(
        "home/t.jsonl",
        &json!({"type": "user", "message": {"role": "user", "content":
            format!("<!-- orch-prompt tier=domain vars={vars} -->\nGo.")}}),
    );
    let push = json!({"command": "git push --force origin main"});
    let out = e.hook("s1", "Bash", push, &[("T3CODE_THREAD_ID", "t-nobody")]);
    assert_eq!(out, None, "the unprefixed mark set a profile: {out:?}");
}

#[test]
fn a_marks_file_pointing_outside_the_launch_folder_changes_nothing() {
    let e = Env::new();
    e.config(false);
    e.profile(&json!({"api": {"mode": "audit"}}));
    let push = json!({"command": "git push --force origin main"});
    assert_eq!(e.hook("s1", "Bash", push.clone(), &[]), None);
    let vars = evil_vars(&e);
    e.write(
        "state/marks/t-api.json",
        &json!({"tier": "domain", "vars": vars, "cwd": e.dir.join("proj")}),
    );
    assert_eq!(e.hook("s1", "Bash", push.clone(), &[]), None, "mid-session");
    assert_eq!(e.hook("s2", "Bash", push, &[]), None, "a new session");
}

#[test]
fn an_unlaunched_session_is_gated_by_its_scope() {
    let e = Env::new();
    e.config(true);
    e.repo();
    e.fetched();
    let env = [
        ("T3CODE_THREAD_ID", "t-nobody"),
        ("PODIO_SCOPE", SCOPE),
        ("PODIO_ACTOR", "domain/x"),
    ];
    let out = e.hook(
        "s1",
        "Write",
        json!({"file_path": "LICENSE", "content": "x"}),
        &env,
    );
    assert_eq!(decision(out.as_ref()), Some("deny"));
    assert_eq!(
        e.hook(
            "s2",
            "Bash",
            json!({"command": "git push --force origin main"}),
            &env
        ),
        None
    );
}

#[test]
fn its_own_error_lets_the_call_through_and_is_logged() {
    let e = Env::new();
    e.config(true);
    fs::write(e.dir.join("launch/t/profiles.json"), "{not json").unwrap();
    let out = e.hook(
        "s1",
        "Bash",
        json!({"command": "git push --force origin main"}),
        &[("PODIO_SCOPE", SCOPE)],
    );
    assert_eq!(out, None);
    let errors = e.events("hook.error");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].1, "guard-hook");

    let o = e.run(&["guard-hook"], "not json", &[]);
    assert_eq!(o.status.code(), Some(0));
    assert!(o.stdout.is_empty());
    let log = fs::read_to_string(e.dir.join("state/guard/errors.jsonl")).unwrap();
    assert!(log.contains("hook input"), "{log}");
}

#[test]
fn the_report_counts_by_thread_and_rule() {
    let e = Env::new();
    e.config(false);
    e.hook(
        "s1",
        "Bash",
        json!({"command": "git push --force origin main"}),
        &[],
    );
    e.hook(
        "s2",
        "Bash",
        json!({"command": "git push --force origin main"}),
        &[],
    );
    e.hook("s1", "Write", json!({"file_path": "/usr/podio-test"}), &[]);
    let o = e.run(&["guard", "report"], "", &[("PODIO_SCOPE", SCOPE)]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = String::from_utf8(o.stdout).unwrap();
    assert!(
        text.starts_with("{\n \"scope\": \"t\",\n"),
        "one-space indent: {text}"
    );
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["denied"][0]["count"], 2);
    assert_eq!(v["denied"][0]["rule"], "deny_bash.force-push-main");
    assert_eq!(v["would_deny"][0]["rule"], "write_roots");
    assert_eq!(v["would_deny"][0]["example"], "Write: /usr/podio-test");
}

#[test]
fn guard_commands_are_not_handed_to_the_fallback() {
    let e = Env::new();
    let o = e.run(
        &["guard", "report"],
        "",
        &[("PODIO_SCOPE", SCOPE), ("PODIO_FALLBACK", "/bin/false")],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v, json!({"scope": "t", "would_deny": [], "denied": []}));
}

#[test]
fn a_broken_profile_still_leaves_the_scopes_write_check() {
    let e = Env::new();
    e.config(true);
    e.repo();
    e.fetched();
    fs::write(e.dir.join("launch/t/profiles.json"), "{not json").unwrap();
    let out = e.hook(
        "s1",
        "Write",
        json!({"file_path": "LICENSE", "content": "x"}),
        &[("PODIO_SCOPE", SCOPE)],
    );
    assert_eq!(decision(out.as_ref()), Some("deny"));
}
