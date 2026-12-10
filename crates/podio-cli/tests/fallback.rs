#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_podio");

const ENGINE: &str = "#!/bin/sh\necho \"$PODIO_SCOPE $PODIO_ACTOR $*\" > \"$0.ran\"\nexit 7\n";

struct Env(PathBuf);

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-fallback-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        let engine = dir.join("engine");
        fs::write(&engine, ENGINE).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
        Env(dir)
    }

    fn log(&self) -> PathBuf {
        self.0.join("logs/fallback.jsonl")
    }

    fn run(&self, log: &PathBuf, args: &[&str]) -> Output {
        Command::new(BIN)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.0.join("home"))
            .env("PODIO_STATE_ROOT", self.0.join("state"))
            .env("PODIO_FALLBACK", self.0.join("engine"))
            .env("PODIO_FALLBACK_LOG", log)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ran(&self) -> String {
        fs::read_to_string(self.0.join("engine.ran")).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lines(path: &PathBuf) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_handoff_writes_one_line_without_the_other_arguments() {
    let e = Env::new();
    let out = e.run(
        &e.log(),
        &[
            "--scope",
            "alpha",
            "--as",
            "domain/x",
            "page",
            "passkeys",
            "--text",
            "secret message body",
        ],
    );
    assert_eq!(out.status.code(), Some(7));
    assert_eq!(
        e.ran().trim(),
        "alpha domain/x page passkeys --text secret message body"
    );
    let text = fs::read_to_string(e.log()).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(!text.contains("secret"), "{text}");
    let v = &lines(&e.log())[0];
    assert_eq!(v["command"], "page");
    assert_eq!(v["sub"], "passkeys");
    assert_eq!(v["scope"], "alpha");
    assert_eq!(v["actor"], "domain/x");
    assert_eq!(v["unported"], true);
    assert!(v["pid"].as_u64().is_some());
    assert!(v["ts"].as_str().unwrap().ends_with("+00:00"));
    let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        ["actor", "command", "pid", "scope", "sub", "ts", "unported"]
    );
    let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(e.log()), 0o600);
    assert_eq!(mode(e.0.join("logs")), 0o700);
}

#[test]
fn an_option_is_not_logged_as_the_subcommand() {
    let e = Env::new();
    e.run(&e.log(), &["frobnicate", "--flag", "x"]);
    let v = &lines(&e.log())[0];
    assert_eq!(v["command"], "frobnicate");
    assert_eq!(v["sub"], Value::Null);
    assert_eq!(v["unported"], false);
}

#[test]
fn an_unwritable_log_still_hands_off() {
    let e = Env::new();
    let blocker = e.0.join("blocker");
    fs::write(&blocker, "a file, not a directory").unwrap();
    let out = e.run(&blocker.join("sub/fallback.jsonl"), &["frobnicate", "x"]);
    assert_eq!(out.status.code(), Some(7));
    assert_eq!(e.ran().trim(), "frobnicate x");
}

#[test]
fn a_known_command_logs_nothing() {
    let e = Env::new();
    e.run(&e.log(), &["fallback", "report"]);
    assert!(!e.log().exists());
}

#[test]
fn report_counts_the_log_and_days_clean_is_zero_after_a_handoff() {
    let e = Env::new();
    e.run(&e.log(), &["--as", "central", "page", "passkeys"]);
    e.run(&e.log(), &["--as", "domain/x", "frobnicate"]);
    let out = e.run(&e.log(), &["fallback", "report"]);
    assert_eq!(out.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["total"], 2);
    assert_eq!(v["unported"], 1);
    assert_eq!(v["by_command"]["page"], 1);
    assert_eq!(v["by_sub"]["page passkeys"], 1);
    assert_eq!(v["by_actor"]["central"], 1);
    assert_eq!(v["by_scope"]["(none)"], 2);
    assert_eq!(v["days_clean"], 0);
    let day = e.run(&e.log(), &["fallback", "report", "--since", "1d"]);
    assert_eq!(day.status.code(), Some(0));
}

#[test]
fn report_on_a_missing_log_is_empty_and_succeeds() {
    let e = Env::new();
    let out = e.run(&e.log(), &["fallback", "report"]);
    assert_eq!(out.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["total"], 0);
    assert_eq!(v["days_clean"], Value::Null);
}

#[test]
fn report_rejects_a_bad_since() {
    let e = Env::new();
    let out = e.run(&e.log(), &["fallback", "report", "--since", "soon"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn free_text_in_an_unknown_command_is_not_logged() {
    let e = Env::new();
    let out = e.run(&e.log(), &["nosuchcommand", "Hello there, private words"]);
    assert_eq!(out.status.code(), Some(7));
    let text = fs::read_to_string(e.log()).unwrap();
    assert!(!text.contains("private"), "{text}");
    let v = &lines(&e.log())[0];
    assert_eq!(v["command"], "nosuchcommand");
    assert_eq!(v["sub"], "?");
}
