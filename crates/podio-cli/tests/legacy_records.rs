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

struct Env(PathBuf);

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-legacy-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        let engine = dir.join("engine");
        fs::write(&engine, "#!/bin/sh\nexit 99\n").unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
        Env(dir)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .args(["--scope", "demo"])
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.0.join("home"))
            .env("PODIO_STATE_ROOT", self.0.join("state"))
            .env("PODIO_FALLBACK", self.0.join("engine"))
            .env("PODIO_FALLBACK_LOG", self.0.join("fallback.jsonl"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn replaced(args: &[&str], by: &str) {
    let env = Env::new();
    let out = env.run(args);
    assert_ne!(out.status.code(), Some(99), "{args:?} reached the fallback");
    assert!(
        !env.0.join("fallback.jsonl").exists(),
        "{args:?} logged a handoff"
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["replaced_by"], by, "{v}");
    assert_eq!(v["exit"], out.status.code().unwrap(), "{v}");
    assert!(v.get("output").is_some(), "{v}");
    assert_ne!(
        v["exit"], 2,
        "{args:?}: the replacement rejected its arguments: {v}"
    );
}

#[test]
fn sent_carries_the_replacement_output_and_exit() {
    let env = Env::new();
    let out = env.run(&["sent"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let direct = env.run(&["messages", "list"]);
    assert_eq!(v["exit"], direct.status.code().unwrap(), "{v}");
    let text = String::from_utf8_lossy(&direct.stdout);
    let want =
        serde_json::from_str::<Value>(text.trim()).unwrap_or_else(|_| Value::from(text.as_ref()));
    assert_eq!(v["output"], want, "{v}");
}

#[test]
fn read_runs_inbox() {
    replaced(&["read", "m1"], "podio inbox m1");
}

#[test]
fn show_peeks_the_inbox_item() {
    replaced(&["show", "m1"], "podio inbox m1 --peek");
}

#[test]
fn card_show_runs_page_cards() {
    replaced(
        &["card", "show", "--no-github"],
        "podio page cards --no-github",
    );
}

#[test]
fn sent_lists_messages() {
    replaced(&["sent"], "podio messages list");
}

#[test]
fn todos_lists_every_todo() {
    replaced(&["todos"], "podio todo list --all");
}

#[test]
fn lesson_runs_learn() {
    replaced(&["lesson", "api", "--json"], "podio learn api --json");
}

#[test]
fn charter_is_refused_with_its_replacement() {
    let env = Env::new();
    let out = env.run(&["charter", "api"]);
    assert_eq!(out.status.code(), Some(2));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["refused"], "charter");
    assert_eq!(v["replaced_by"], "podio skill show <name>");
}

#[test]
fn a_domain_reading_one_item_is_refused() {
    let env = Env::new();
    for verb in ["read", "show"] {
        let out = env.run(&["--as", "domain/api", verb, "m1"]);
        assert_eq!(out.status.code(), Some(2), "{verb}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["replaced_by"], "podio inbox --peek", "{verb}");
    }
}

#[test]
fn hold_list_runs_pr_list() {
    replaced(&["hold", "list"], "podio pr list");
    replaced(
        &["hold", "list", "--uncovered"],
        "podio pr list --uncovered",
    );
}

#[test]
fn hold_runs_pr_hold() {
    let env = Env::new();
    let out = env.run(&["hold", "7", "--until-pr", "8"]);
    assert_ne!(out.status.code(), Some(99));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["replaced_by"], "podio pr hold 7 --until-pr 8");
}

#[test]
fn ask_runs_send_as_an_ask() {
    let env = Env::new();
    let out = env.run(&["ask", "central", "hello"]);
    assert_ne!(out.status.code(), Some(99));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["replaced_by"], "podio send --kind ask central hello");
}
