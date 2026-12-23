#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-config-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        let e = Env { dir };
        e.ok("central", &["note", "start"]);
        e
    }

    fn run(&self, actor: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env_clear()
            .env("HOME", self.dir.join("home"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_ACTOR", actor)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, actor: &str, args: &[&str]) -> Value {
        let o = self.run(actor, args);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
    }

    fn refused(&self, actor: &str, args: &[&str]) -> String {
        let o = self.run(actor, args);
        assert_eq!(o.status.code(), Some(1), "{args:?} should be refused");
        String::from_utf8_lossy(&o.stderr).into_owned()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn defaults_list_every_key_with_value_and_source() {
    let e = Env::new();
    let all = e.ok("central", &["config", "--defaults"]);
    let keys = all["keys"].as_array().unwrap();
    assert!(keys.len() >= 20, "{all}");
    for k in keys {
        assert_eq!(k["source"], "default", "{k}");
        assert_eq!(k["value"], k["default"], "{k}");
        assert!(k["type"].is_string() && k["about"].is_string(), "{k}");
    }
    let window = keys.iter().find(|k| k["key"] == "page.merged_window");
    assert_eq!(window.unwrap()["default"], "24h", "{all}");
}

#[test]
fn defaults_work_without_a_store() {
    let e = Env::new();
    let o = Command::new(env!("CARGO_BIN_EXE_podio"))
        .args(["config", "get", "audit.sample"])
        .env_clear()
        .env("HOME", e.dir.join("home"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!((&v["value"], &v["source"]), (&json!(10), &json!("default")));
}

#[test]
fn set_then_get_round_trips_and_shows_the_scope_as_source() {
    let e = Env::new();
    let set = e.ok("central", &["config", "set", "page.merged_window", "48h"]);
    assert_eq!(set["value"], "48h", "{set}");
    let got = e.ok("central", &["config", "get", "page.merged_window"]);
    assert_eq!(
        (&got["value"], &got["source"]),
        (&json!("48h"), &json!("scope"))
    );
    assert_eq!(got["default"], "24h", "{got}");

    e.ok(
        "central",
        &["config", "set", "writes.refuse_before", "false"],
    );
    e.ok("central", &["config", "set", "domains.api.prs", "web"]);
    assert_eq!(
        e.ok("central", &["config", "get", "domains.api.prs"])["value"],
        "web"
    );
    assert_eq!(
        e.ok("central", &["config", "get", "writes.refuse_before"])["value"],
        false
    );
    let all = e.ok("central", &["config", "--defaults"]);
    let sources: Vec<&Value> = all["keys"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|k| k["source"] == "scope")
        .map(|k| &k["key"])
        .collect();
    assert_eq!(
        sources,
        [&json!("page.merged_window"), &json!("writes.refuse_before")]
    );
}

#[test]
fn set_shares_the_brief_report_key() {
    let e = Env::new();
    e.ok(
        "central",
        &["config", "set", "report.freshness", "max-age:30"],
    );
    e.ok("central", &["brief", "config", "--github", "true"]);
    let policy = e.ok("central", &["brief", "--policy"]);
    assert_eq!(policy["freshness"], "max-age:30", "{policy}");
    assert_eq!(policy["github"], true, "{policy}");
    assert_eq!(
        e.ok("central", &["config", "get", "report.github"])["value"],
        true
    );
}

#[test]
fn a_value_of_the_wrong_type_is_refused_and_nothing_is_stored() {
    let e = Env::new();
    for (key, value) in [
        ("page.merged_window", "soon"),
        ("writes.refuse_before", "yes"),
        ("page.merged_reset", "25:00"),
        ("report.freshness", "sometimes"),
        ("audit.outside", "trust"),
    ] {
        let err = e.refused("central", &["config", "set", key, value]);
        assert!(err.contains(key) && err.contains("expected"), "{err}");
    }
    let err = e.refused("central", &["config", "set", "no.such.key", "1"]);
    assert!(err.contains("unknown key"), "{err}");
    let all = e.ok("central", &["config", "--defaults"]);
    assert!(
        all["keys"]
            .as_array()
            .unwrap()
            .iter()
            .all(|k| k["source"] == "default"),
        "{all}"
    );
}

#[test]
fn set_is_central_only_and_repo_keys_are_not_set_here() {
    let e = Env::new();
    for actor in ["domain/api", "user/ann", "task/t1"] {
        let err = e.refused(actor, &["config", "set", "page.stale_after", "1h"]);
        assert!(err.contains("central's"), "{actor}: {err}");
    }
    let err = e.refused("central", &["config", "set", "audit.sample", "5"]);
    assert!(err.contains(".podio/config.yml"), "{err}");
    assert_eq!(
        e.ok("central", &["config", "get", "page.stale_after"])["source"],
        "default"
    );
}

#[test]
fn the_old_audit_name_is_the_same_key() {
    let e = Env::new();
    let got = e.ok("central", &["config", "get", "audit.strategy"]);
    assert_eq!(got["key"], "audit.level", "{got}");
    assert_eq!(got["value"], "by-class", "{got}");
    assert_eq!(got["aliases"], json!(["audit.strategy"]), "{got}");
}

#[test]
fn remove_strategy_drops_only_that_strategy() {
    let e = Env::new();
    e.ok("central", &["config", "set", "strategies.a.timeout", "60"]);
    e.ok("central", &["config", "set", "strategies.b.timeout", "90"]);
    e.ok("central", &["config", "set", "strategies.c.timeout", "120"]);
    e.ok("central", &["config", "set", "page.merged_window", "48h"]);
    let r = e.ok("central", &["config", "remove-strategy", "a", "c"]);
    assert_eq!(r, json!({"removed": ["a", "c"]}));
    let gone = e.ok("central", &["config", "get", "strategies.a.timeout"]);
    assert_eq!(
        (&gone["value"], &gone["source"]),
        (&json!(300), &json!("default"))
    );
    let kept = e.ok("central", &["config", "get", "strategies.b.timeout"]);
    assert_eq!(kept["value"], 90, "{kept}");
    let w = e.ok("central", &["config", "get", "page.merged_window"]);
    assert_eq!(w["value"], "48h", "{w}");
}

#[test]
fn remove_strategy_refuses_an_unknown_name_and_changes_nothing() {
    let e = Env::new();
    e.ok("central", &["config", "set", "strategies.a.timeout", "60"]);
    let before = e.ok("central", &["config"]);
    let err = e.refused("central", &["config", "remove-strategy", "a", "nope"]);
    assert!(err.contains("nope"), "{err}");
    assert_eq!(e.ok("central", &["config"]), before);
}

#[test]
fn remove_strategy_names_each_once_and_keeps_the_routed_and_non_central_cases() {
    let e = Env::new();
    e.ok("central", &["config", "set", "strategies.a.timeout", "60"]);
    e.ok("central", &["config", "set", "strategies.b.timeout", "90"]);
    e.ok("central", &["config", "set", "routing.default", "b"]);
    let before = e.ok("central", &["config"]);
    let err = e.refused("central", &["config", "remove-strategy", "a", "b"]);
    assert!(err.contains("routing.default"), "{err}");
    e.refused("web", &["config", "remove-strategy", "a"]);
    assert_eq!(e.ok("central", &["config"]), before);
    let r = e.ok("central", &["config", "remove-strategy", "a", "a"]);
    assert_eq!(r, json!({"removed": ["a"]}));
}
