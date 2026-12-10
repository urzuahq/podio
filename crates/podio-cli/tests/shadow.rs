#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_podio");

const PRIMARY: &str = r#"#!/bin/sh
case "$*" in
"thread list") echo "{\"at\": \"$(date -u +%Y-%m-%dT%H:%M:%S+00:00)\", \"threads\": [1, 2]}"; echo note >&2; exit 0 ;;
"todo list") echo '[1]'; exit 0 ;;
"owed") echo '{"waiting_hours": 1.5}'; exit 4 ;;
*) echo "primary $*"; exit 3 ;;
esac
"#;

const CANDIDATE: &str = r#"#!/bin/sh
echo "$PODIO_READ_ONLY $PODIO_VIA ${PODIO_FALLBACK:-nofallback} $(command -v gh)" > "$HOME/candidate-env"
case "$*" in
"thread list") sleep 1; echo "{\"threads\": [1, 2], \"at\": \"2001-01-01T00:00:00Z\"}"; echo note >&2 ;;
"todo list") echo '[2]' ;;
"owed") exec sleep 30 ;;
*) echo "candidate ran a write: $*" >&2; exit 1 ;;
esac
"#;

struct Env(PathBuf);

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-shadow-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["home", "state"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        for (name, text) in [("primary", PRIMARY), ("candidate", CANDIDATE)] {
            let p = dir.join(name);
            fs::write(&p, text).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Env(dir)
    }

    fn shadow(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.0.join("home"))
            .env("PODIO_STATE_ROOT", self.0.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_FALLBACK", "/nonexistent/fallback")
            .env("PODIO_SHADOW_PRIMARY", self.0.join("primary"))
            .env("PODIO_SHADOW_CANDIDATE", self.0.join("candidate"))
            .env("PODIO_SHADOW_DIR", self.0.join("shadow"))
            .env("PODIO_SHADOW_TIMEOUT", "2")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn lines(&self) -> Vec<Value> {
        let mut out = vec![];
        for e in fs::read_dir(self.0.join("shadow"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if e.file_name().to_string_lossy().starts_with("shadow-") {
                for l in fs::read_to_string(e.path()).unwrap().lines() {
                    out.push(serde_json::from_str(l).unwrap());
                }
            }
        }
        out
    }

    fn wait_for(&self, n: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let lines = self.lines();
            if lines.len() >= n || Instant::now() > deadline {
                return lines;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn by_key(&self, n: usize, key: &str) -> Value {
        self.wait_for(n)
            .into_iter()
            .find(|l| l["key"] == key)
            .unwrap_or_else(|| panic!("no line for {key}: {:?}", self.lines()))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn a_read_answers_from_the_primary_at_once_and_logs_a_masked_match() {
    let env = Env::new();
    let started = Instant::now();
    let out = env.shadow(&["thread", "list"]);
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "the caller didn't wait on the candidate's 1 s"
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(
        text(&out.stdout).contains("\"threads\": [1, 2]"),
        "{}",
        text(&out.stdout)
    );
    assert_eq!(text(&out.stderr), "note\n");
    let line = env.by_key(1, "thread list");
    assert_eq!(line["outcome"], "match", "{line}");
    assert_eq!(line["exit"], serde_json::json!([0, 0]), "{line}");
    let seen = fs::read_to_string(env.0.join("home/candidate-env")).unwrap();
    let blocked = env.0.join("shadow/blocked/gh");
    assert_eq!(
        seen.trim(),
        format!("1 local nofallback {}", blocked.display()),
        "the candidate runs read-only, local, without the fallback and with gh stubbed"
    );
    assert!(
        fs::read_dir(env.0.join("shadow/pending"))
            .unwrap()
            .next()
            .is_none(),
        "the case file is removed"
    );
}

#[test]
fn a_diff_is_logged_with_its_path_and_never_reaches_the_caller() {
    let env = Env::new();
    let out = env.shadow(&["todo", "list"]);
    assert_eq!(text(&out.stdout), "[1]\n");
    assert_eq!(out.status.code(), Some(0));
    let line = env.by_key(1, "todo list");
    assert_eq!(line["outcome"], "diff", "{line}");
    assert_eq!(line["diff"]["field"], "stdout", "{line}");
    assert_eq!(line["diff"]["path"], "$[0]", "{line}");
    assert_eq!(line["diff"]["primary"], 1, "{line}");
    assert_eq!(line["diff"]["candidate"], 2, "{line}");
}

#[test]
fn a_slow_candidate_is_killed_and_logged_and_the_exit_code_is_the_primarys() {
    let env = Env::new();
    let out = env.shadow(&["owed"]);
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(text(&out.stdout), "{\"waiting_hours\": 1.5}\n");
    let line = env.by_key(1, "owed");
    assert_eq!(line["outcome"], "candidate-timeout", "{line}");
}

#[test]
fn a_write_goes_to_the_primary_alone() {
    let env = Env::new();
    let out = env.shadow(&["thread", "add", "web"]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(text(&out.stdout), "primary thread add web\n");
    let out = env.shadow(&["inbox"]);
    assert_eq!(out.status.code(), Some(3));
    let out = env.shadow(&["thread", "list"]);
    assert_eq!(out.status.code(), Some(0));
    env.wait_for(1);
    std::thread::sleep(Duration::from_millis(300));
    let lines = env.lines();
    assert_eq!(lines.len(), 1, "only the read was shadowed: {lines:?}");
    assert_eq!(lines[0]["key"], "thread list");
}

#[test]
fn a_missing_primary_fails_like_a_shell() {
    let env = Env::new();
    fs::remove_file(env.0.join("primary")).unwrap();
    let out = env.shadow(&["thread", "add", "x"]);
    assert_eq!(out.status.code(), Some(127));
    assert!(
        text(&out.stderr).contains("PODIO_SHADOW_PRIMARY"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn shadow_report_runs_here_even_in_shadow_mode() {
    let env = Env::new();
    let _ = env.shadow(&["todo", "list"]);
    env.wait_for(1);
    let out = env.shadow(&["shadow", "report"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["commands"]["todo list"]["outcomes"]["diff"], 1, "{r}");
}

/// The store's content: the database file's bytes and what its WAL holds. A read-only reader
/// may create an empty WAL and a shared-memory index; neither holds data.
fn store_files(dir: &Path) -> (Vec<u8>, u64) {
    let wal = fs::metadata(dir.join("state.db-wal")).map_or(0, |m| m.len());
    (fs::read(dir.join("state.db")).unwrap(), wal)
}

fn podio(home: &Path, state: &Path, read_only: bool, args: &[&str]) -> Output {
    let mut c = Command::new(BIN);
    c.args(args)
        .current_dir(home)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("PODIO_STATE_ROOT", state)
        .env("PODIO_SCOPE", "t")
        .env("PODIO_VIA", "local")
        .stdin(Stdio::null());
    if read_only {
        c.env("PODIO_READ_ONLY", "1");
    }
    c.output().unwrap()
}

/// Each shadowed form, run as the candidate is, leaves the store's files byte for byte as they
/// were; a write run the same way is refused.
#[test]
fn every_shadowed_form_leaves_the_store_untouched_under_podio_read_only() {
    let env = Env::new();
    let home = env.0.join("home");
    let state = env.0.join("state");
    for args in [
        &["thread", "add", "web", "--tier", "domain"][..],
        &["todo", "add", "Do the thing"],
        &[
            "decision",
            "add",
            "--title",
            "Ship it?",
            "--what",
            "x",
            "--why",
            "y",
            "--recommend",
            "yes",
            "--reply",
            "yes",
        ],
        &["note", "hello"],
    ] {
        let out = podio(&home, &state, false, args);
        assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
    }
    fs::write(home.join("task.json"), "{}").unwrap();
    let store = state.join("t");
    let before = store_files(&store);
    let reads: &[&[&str]] = &[
        &["thread", "list"],
        &["pr", "list"],
        &["decision", "list"],
        &["todo", "list", "--all"],
        &["risk", "list"],
        &["deploy", "list"],
        &["page", "cards", "--no-github"],
        &["brief", "--policy"],
        &["log", "--json"],
        &["digest"],
        &["gh-usage"],
        &["waiting"],
        &["waiting", "--line", "--json"],
        &["owed"],
        &["undelivered"],
        &["messages", "list"],
        &["inbox", "--peek"],
        &["inbox", "--status"],
        &["learn", "web"],
        &["spend", "report"],
        &["proof", "p_1"],
        &["receipt", "show", "r_1"],
        &["audit-history"],
        &["guard", "report"],
        &["security", "show"],
        &["config", "get", "report.github"],
        &["config", "--defaults"],
        &["task", "check", "task.json"],
        &["task", "show", "t1"],
    ];
    for args in reads {
        let out = podio(&home, &state, true, args);
        let err = text(&out.stderr);
        assert!(
            !err.contains("readonly") && !err.contains("read-only"),
            "{args:?} tried to write: {err}"
        );
        assert_eq!(store_files(&store), before, "{args:?} changed the store");
    }
    let out = podio(
        &home,
        &state,
        true,
        &["thread", "add", "other", "--tier", "domain"],
    );
    assert!(
        !out.status.success(),
        "a write under PODIO_READ_ONLY is refused"
    );
    assert_eq!(store_files(&store), before);
}
