#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]
#![cfg(unix)]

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
            "podio-legacy-scope-test-{}-{}",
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
        let out = Command::new(BIN)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.0.join("home"))
            .env("PODIO_STATE_ROOT", self.0.join("state"))
            .env("PODIO_CONFIG_ROOT", self.0.join("config"))
            .env("PODIO_FALLBACK", self.0.join("engine"))
            .env("PODIO_FALLBACK_LOG", self.0.join("fallback.jsonl"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_ne!(
            out.status.code(),
            Some(99),
            "{args:?} reached PODIO_FALLBACK"
        );
        out
    }

    fn ok(&self, args: &[&str]) -> Output {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.ok(args).stdout).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn with_threads(e: &Env) {
    e.ok(&["-s", "s", "thread", "add", "api", "--tier", "domain"]);
    e.ok(&["-s", "s", "thread", "add", "boss", "--tier", "central"]);
}

#[test]
fn domain_list_domain_and_domains_print_the_domain_threads() {
    let e = Env::new();
    with_threads(&e);
    for args in [
        ["-s", "s", "domain", "list"].as_slice(),
        &["-s", "s", "domain"],
        &["-s", "s", "domains"],
    ] {
        let v = e.json(args);
        let rows = v.as_array().unwrap();
        assert_eq!(rows.len(), 1, "{args:?}");
        assert_eq!(rows[0]["name"], "api");
    }
}

#[test]
fn roster_prints_every_thread() {
    let e = Env::new();
    with_threads(&e);
    assert_eq!(e.json(&["-s", "s", "roster"]).as_array().unwrap().len(), 2);
}

#[test]
fn where_and_state_dir_name_the_scope_folder() {
    let e = Env::new();
    let w = e.json(&["-s", "s", "where"]);
    let dir = e.0.join("state/s").display().to_string();
    assert_eq!(w["state_dir"], dir.as_str());
    assert_eq!(w["store_exists"], false);
    assert_eq!(e.json(&["-s", "s", "state-dir"])["state_dir"], dir.as_str());
    let root = e.0.join("state").display().to_string();
    assert_eq!(e.json(&["state-dir"])["state_dir"], root.as_str());
}

#[test]
fn settings_get_prints_the_key_like_config_get() {
    let e = Env::new();
    with_threads(&e);
    let key = "routing.default";
    let a = e.json(&["-s", "s", "settings", "get", key]);
    assert_eq!(a, e.json(&["-s", "s", "config", "get", key]));
    assert_eq!(a["key"], key);
}

#[test]
fn strategy_show_prints_the_resolved_block() {
    let e = Env::new();
    with_threads(&e);
    let v = e.json(&["-s", "s", "strategy", "show", "subagent"]);
    assert_eq!(v["name"], "subagent");
    assert_eq!(v["kind"], "subagent");
    e.ok(&[
        "-s",
        "s",
        "config",
        "set",
        "strategies.fast.kind",
        "command",
    ]);
    let names = e.json(&["-s", "s", "strategy"]);
    assert!(names["strategies"]
        .as_array()
        .unwrap()
        .contains(&Value::from("fast")));
    let o = e.json(&["-s", "s", "strategy", "show", "outsourced"]);
    assert_eq!(o["kind"], "outsourced", "{o}");
    let missing = e.run(&["-s", "s", "strategy", "show", "nope"]);
    assert_eq!(missing.status.code(), Some(1));
}

#[test]
fn dispatch_is_refused_and_names_task_dispatch() {
    let e = Env::new();
    with_threads(&e);
    let o = e.run(&["-s", "s", "dispatch", "task.json", "--strategy", "x"]);
    assert_eq!(o.status.code(), Some(2));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["replaced_by"], "podio task dispatch <file>");
}
