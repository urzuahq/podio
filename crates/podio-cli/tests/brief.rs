#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::{Actor, Store};
use serde_json::{json, Value};

const PR: &str = "https://github.com/o/r/pull/7";

const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
echo "$*" >> "$d/calls"
if [ -e "$d/fail" ]; then echo "gh: HTTP 502" >&2; exit 1; fi
if [ "$1 $2" = "api graphql" ] && [ -e "$d/graphql.json" ]; then cat "$d/graphql.json"; exit 0; fi
exit 2
"#;

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-brief-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["bin", "gh", "home", "state"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let gh = dir.join("bin/gh");
        fs::write(&gh, FAKE_GH).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        let e = Env { dir };
        e.ok("central", &["note", "start"]);
        e
    }

    fn run(&self, actor: &str, args: &[&str]) -> Output {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("FAKE_GH_DIR", self.dir.join("gh"))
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

    fn meta(&self, key: &str, value: Value) {
        let mut store = Store::open(self.dir.join("state/t/state.db"), "t").unwrap();
        store
            .edit(&Actor::Central, |st| {
                st.meta.insert(key.into(), value);
                Ok(())
            })
            .unwrap();
    }

    fn gh_file(&self, name: &str, text: &str) {
        fs::write(self.dir.join("gh").join(name), text).unwrap();
    }

    /// The batched reads; `pr add` reads the PR's head on its own.
    fn gh_calls(&self) -> usize {
        fs::read_to_string(self.dir.join("gh/calls"))
            .map_or(0, |t| t.lines().filter(|l| l.contains("graphql")).count())
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_todo_the_user_finished_is_stale_and_changed_then_the_next_brief_shows_nothing() {
    let e = Env::new();
    e.meta("answerers", json!(["ann"]));
    e.ok("central", &["todo", "add", "Send the form"]);
    let first = e.ok("central", &["brief", "todo:1"]);
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(first["items"][0]["stale"], false, "{first}");
    assert_eq!(first["since"], Value::Null, "{first}");

    e.ok("user/ann", &["todo", "done", "1"]);
    let second = e.ok("central", &["brief", "todo:1"]);
    let item = &second["items"][0];
    assert_eq!(item["state"], "done", "{second}");
    assert_eq!(item["stale"], true, "{second}");
    assert_eq!(second["changed"][0]["ref"], "todo:1", "{second}");
    assert_eq!(second["changed"][0]["changes"], json!(["done"]), "{second}");
    assert_eq!(second["changed"][0]["by"], "user/ann", "{second}");

    let third = e.ok("central", &["brief", "todo:1"]);
    assert_eq!(third["changed"], json!([]), "{third}");
    assert_eq!(third["items"][0]["stale"], true, "{third}");
}

#[test]
fn each_actor_has_its_own_last_brief_and_its_own_changes_are_not_news() {
    let e = Env::new();
    e.ok("central", &["todo", "add", "A"]);
    e.ok("domain/api", &["brief"]);
    e.ok("central", &["todo", "done", "1"]);
    let by_domain = e.ok("domain/api", &["brief", "todo:1"]);
    assert_eq!(by_domain["changed"][0]["ref"], "todo:1", "{by_domain}");
    let by_central = e.ok("central", &["brief", "todo:1"]);
    assert_eq!(by_central["changed"], json!([]), "{by_central}");
}

#[test]
fn a_github_failure_still_returns_the_stores_state() {
    let e = Env::new();
    e.ok("central", &["pr", "add", PR, "--class", "routine"]);
    fs::write(e.dir.join("gh/fail"), "").unwrap();
    let r = e.ok("central", &["brief", "pr:o/r#7", "--github"]);
    assert_eq!(r["github"]["status"], "unavailable", "{r}");
    assert!(
        r["github"]["reason"].as_str().unwrap().contains("502"),
        "{r}"
    );
    assert_eq!(r["status"], "partial", "{r}");
    assert_eq!(r["items"][0]["ref"], "pr:o/r#7", "{r}");
    assert_eq!(r["items"][0]["stale"], false, "{r}");
    assert_eq!(e.gh_calls(), 1, "one batched call");
}

#[test]
fn live_pr_state_is_read_in_one_call_and_ends_the_card_on_it() {
    let e = Env::new();
    e.ok("central", &["pr", "add", PR, "--class", "routine"]);
    e.ok(
        "central",
        &[
            "pr",
            "add",
            "https://github.com/o/r/pull/8",
            "--class",
            "routine",
        ],
    );
    e.gh_file(
        "graphql.json",
        r#"{"data":{
          "p0":{"pullRequest":{"state":"MERGED","merged":true,"mergedAt":"2026-12-10T10:00:00Z","headRefOid":"abc","mergeable":"UNKNOWN","reviewDecision":"APPROVED","isDraft":false}},
          "p1":{"pullRequest":{"state":"OPEN","merged":false,"mergedAt":null,"headRefOid":"def","mergeable":"MERGEABLE","reviewDecision":null,"isDraft":false}}}}"#,
    );
    let r = e.ok(
        "central",
        &[
            "brief",
            "pr:o/r#7",
            "https://github.com/o/r/pull/8",
            "--github",
        ],
    );
    assert_eq!(r["github"]["status"], "ok", "{r}");
    assert_eq!(r["items"][0]["state"], "merged", "{r}");
    assert_eq!(r["items"][0]["stale"], true, "{r}");
    assert_eq!(r["items"][0]["live"]["head"], "abc", "{r}");
    assert_eq!(r["items"][1]["stale"], false, "{r}");
    assert_eq!(r["items"][1]["live"]["mergeable"], "mergeable", "{r}");
    assert_eq!(e.gh_calls(), 1, "one batched call");
}

#[test]
fn github_is_off_unless_configured_or_asked_for() {
    let e = Env::new();
    e.ok("central", &["pr", "add", PR, "--class", "routine"]);
    let off = e.ok("central", &["brief", "pr:o/r#7"]);
    assert_eq!(off["github"]["status"], "off", "{off}");
    assert_eq!(e.gh_calls(), 0, "no gh call while off");
    e.meta("report", json!({"github": true}));
    e.ok("central", &["brief", "pr:o/r#7"]);
    assert_eq!(e.gh_calls(), 1, "report.github turns it on");
    e.ok("central", &["brief", "pr:o/r#7", "--no-github"]);
    assert_eq!(e.gh_calls(), 1, "--no-github turns it off");
}

#[test]
fn max_age_short_circuits_a_bare_brief_until_forced() {
    let e = Env::new();
    e.meta("report", json!({"freshness": "max-age:30"}));
    let first = e.ok("central", &["brief"]);
    assert_eq!(first["fresh"], Value::Null, "{first}");
    let again = e.ok("central", &["brief"]);
    assert_eq!(again["fresh"], true, "{again}");
    assert_eq!(again["status"], "fresh", "{again}");
    let forced = e.ok("central", &["brief", "--force"]);
    assert_eq!(forced["fresh"], Value::Null, "{forced}");
    e.ok("central", &["todo", "add", "A"]);
    let named = e.ok("central", &["brief", "todo:1"]);
    assert_eq!(named["fresh"], Value::Null, "{named}");
    let other = e.ok("domain/api", &["brief"]);
    assert_eq!(other["fresh"], Value::Null, "{other}");
}

#[test]
fn the_policy_is_the_defaults_or_the_scopes_config() {
    let e = Env::new();
    let p = e.ok("central", &["brief", "--policy"]);
    assert_eq!(p["freshness"], "always", "{p}");
    assert_eq!(p["github"], false, "{p}");
    assert_eq!(p["last_brief"], Value::Null, "{p}");
    assert_eq!(p["fresh"], false, "{p}");

    e.meta("report", json!({"freshness": "on-pull", "github": true}));
    let p = e.ok("central", &["brief", "--policy"]);
    assert_eq!(p["freshness"], "on-pull", "{p}");
    assert_eq!(p["github"], true, "{p}");

    e.meta("report", json!({"freshness": "max-age:15"}));
    e.ok("central", &["brief"]);
    let p = e.ok("central", &["brief", "--policy"]);
    assert_eq!(p["freshness"], "max-age:15", "{p}");
    assert_eq!(p["fresh"], true, "{p}");
    assert_eq!(p["age_minutes"], 0, "{p}");
}

#[test]
fn a_bad_ref_is_refused_and_a_removed_item_is_stale() {
    let e = Env::new();
    let o = e.run("central", &["brief", "task:1"]);
    assert!(!o.status.success(), "task:1 is not an item kind");
    let r = e.ok("central", &["brief", "todo:99", "decision:5", "deploy:3"]);
    for i in 0..3 {
        assert_eq!(r["items"][i]["stale"], true, "{r}");
        assert_eq!(r["items"][i]["state"], "missing", "{r}");
    }
}

#[test]
fn since_reads_the_log_from_a_time_not_the_last_brief() {
    let e = Env::new();
    e.ok("central", &["todo", "add", "A"]);
    e.ok("domain/api", &["brief"]);
    e.ok("central", &["todo", "done", "1"]);
    let r = e.ok(
        "domain/api",
        &["brief", "todo:1", "--since", "2020-01-01T00:00:00Z"],
    );
    let refs: Vec<&Value> = r["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["ref"])
        .collect();
    assert_eq!(refs, vec!["todo:1"], "{r}");
    assert_eq!(r["since"], "2020-01-01T00:00:00Z", "{r}");
}

fn brief_events(e: &Env) -> usize {
    let store = Store::open(e.dir.join("state/t/state.db"), "t").unwrap();
    store.events(Some("brief"), 0).unwrap().len()
}

#[test]
fn a_brief_with_nothing_new_since_the_last_writes_no_event() {
    let e = Env::new();
    e.ok("central", &["todo", "add", "A"]);
    let first = e.ok("central", &["brief"]);
    assert_eq!(first["recorded"], true, "{first}");
    let again = e.ok("central", &["brief"]);
    assert_eq!(again["recorded"], false, "{again}");
    assert_eq!(brief_events(&e), 1, "one event for two briefs");
    e.ok("central", &["todo", "add", "B"]);
    let next = e.ok("central", &["brief"]);
    assert_eq!(next["recorded"], true, "{next}");
    assert_eq!(brief_events(&e), 2, "new events arrived");
}

#[test]
fn only_central_sets_the_report_config_and_unspecified_fields_stay() {
    let e = Env::new();
    let o = e.run("domain/api", &["brief", "config", "--github", "true"]);
    assert!(!o.status.success(), "a domain may not set report config");
    e.ok("central", &["brief", "config", "--freshness", "max-age:20"]);
    let r = e.ok("central", &["brief", "config", "--github", "true"]);
    assert_eq!(
        r["report"],
        json!({"freshness": "max-age:20", "github": true}),
        "{r}"
    );
    let p = e.ok("central", &["brief", "--policy"]);
    assert_eq!(p["freshness"], "max-age:20", "{p}");
    assert_eq!(p["github"], true, "{p}");
    let bad = e.run("central", &["brief", "config", "--freshness", "max-age:0"]);
    assert!(!bad.status.success(), "max-age:0 is refused");
    let none = e.run("central", &["brief", "config"]);
    assert!(!none.status.success(), "a config with no field is refused");
}

#[test]
fn a_pr_number_past_graphql_int_is_refused() {
    let e = Env::new();
    let o = e.run("central", &["brief", "pr:o/r#2147483648"]);
    assert!(!o.status.success(), "2^31 is not a PR number GitHub takes");
    let ok = e.run("central", &["brief", "pr:o/r#2147483647"]);
    assert!(ok.status.success(), "2^31-1 is the largest Int");
}

#[test]
fn a_domain_may_log_a_brief_only_under_its_own_key() {
    let e = Env::new();
    let store = Store::open(e.dir.join("state/t/state.db"), "t").unwrap();
    let me = Actor::parse("domain/api").unwrap();
    let other = store.append_event(&me, "brief", Some("central"), &json!({}));
    assert!(other.is_err(), "another actor's key is refused");
    let own = store.append_event(&me, "brief", Some("domain/api"), &json!({}));
    assert!(own.is_ok(), "its own key is allowed");
}
