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

use podio_state::{Actor, Store};
use serde_json::{json, Value};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
echo "$*" >> "$d/calls"
case "$1 $2" in
  "api user") echo octo; exit 0;;
  "api repos/acme/web/contents/.podio/config.yml") cat "$d/config.json"; exit 0;;
  "api --paginate") case "$3" in */rules/branches/*) [ -f "$d/required.json" ] && { echo '[]'; exit 0; };; esac; cat "$d/reviews" 2>/dev/null; exit 0;;
  "pr view") n=${3##*/}; cat "$d/pr$n.json"; exit 0;;
  "pr checks") [ -f "$d/required.json" ] && { cat "$d/required.json"; exit 0; };;
esac
echo "gh: Not Found (HTTP 404)" >&2
exit 1
"#;

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-ready-test-{}-{}",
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
        let config = base64_config("page:\n  merge: true\n");
        fs::write(dir.join("gh/config.json"), config).unwrap();
        Env { dir }
    }

    fn pr(&self, n: u32, doc: &str) {
        fs::write(self.dir.join(format!("gh/pr{n}.json")), doc).unwrap();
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
        serde_json::from_slice(&o.stdout).unwrap()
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

    fn calls(&self) -> String {
        fs::read_to_string(self.dir.join("gh/calls")).unwrap_or_default()
    }

    fn fails(&self, actor: &str, args: &[&str]) -> String {
        let o = self.run(actor, args);
        assert_eq!(o.status.code(), Some(1), "{args:?} should fail with 1");
        String::from_utf8_lossy(&o.stderr).into_owned()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn base64_config(text: &str) -> String {
    use base64::Engine;
    let c = base64::engine::general_purpose::STANDARD.encode(text);
    format!("{{\"content\": \"{c}\"}}")
}

fn pr_doc(n: u32, checks: &str, extra: &str) -> String {
    format!(
        r#"{{"url": "https://github.com/acme/web/pull/{n}", "state": "OPEN", "headRefOid": "{HEAD}", "title": "T{n}", "isDraft": false, "mergeable": "MERGEABLE", "number": {n}, "statusCheckRollup": {checks}, "reviewDecision": "", "author": {{"login": "bot"}}, "latestReviews": []{extra}}}"#
    )
}

fn url(n: u32) -> String {
    format!("https://github.com/acme/web/pull/{n}@0123456")
}

#[test]
fn a_green_pr_gets_a_merge_card_pinned_to_its_full_head() {
    let e = Env::new();
    e.pr(1, &pr_doc(1, "[]", ""));
    let out = e.ok("domain/search", &["ready", &url(1), "--why", "small"]);
    assert_eq!(out["todo"], 1);
    assert_eq!(out["merge"]["head"], HEAD);
    assert!(out.get("note").is_none());
    let todos = e.ok("central", &["todo", "list"]);
    assert_eq!(todos[0]["title"], "Merge web#1: T1");
    assert_eq!(todos[0]["owner"], "search");
    assert_eq!(todos[0]["size"], "1 tap");
}

#[test]
fn pending_checks_arm_merge_when_green_and_a_newer_run_supersedes_a_red_one() {
    let e = Env::new();
    let checks = r#"[{"name": "ci", "workflowName": "w", "conclusion": "FAILURE", "startedAt": "2026-12-01T00:00:00Z"},
                     {"name": "ci", "workflowName": "w", "status": "QUEUED", "startedAt": "0001-01-01T00:00:00Z"}]"#;
    e.pr(2, &pr_doc(2, checks, ""));
    let out = e.ok("central", &["ready", &url(2)]);
    assert_eq!(out["merge"]["when_green"], true);
    assert_eq!(out["merge"]["pending"], serde_json::json!(["ci"]));
    assert!(out["note"]
        .as_str()
        .unwrap()
        .starts_with("checks running: ci"));
}

#[test]
fn red_checks_refuse_with_no_approval_path() {
    let e = Env::new();
    let red = r#"[{"name": "ci", "conclusion": "FAILURE"}]"#;
    e.pr(3, &pr_doc(3, red, ""));
    assert!(e
        .fails("central", &["ready", &url(3)])
        .contains("podio: checks are red"));
    assert!(!e.calls().contains("api user"), "{}", e.calls());
}

#[test]
fn a_red_check_the_branch_does_not_require_is_named_on_the_card_and_blocks_nothing() {
    let e = Env::new();
    let base = r#", "baseRefName": "main""#;
    let checks = |ci: &str| {
        format!(
            r#"[{{"name": "claude / review", "conclusion": "FAILURE"}}, {{"name": "ci", "conclusion": "{ci}"}}]"#
        )
    };
    e.pr(6, &pr_doc(6, &checks("SUCCESS"), base));
    assert!(
        e.fails("central", &["ready", &url(6)])
            .contains("checks are red: claude / review"),
        "unreadable requirements still refuse"
    );
    fs::write(e.dir.join("gh/required.json"), r#"[{"name": "ci"}]"#).unwrap();
    let out = e.ok("central", &["ready", &url(6)]);
    assert_eq!(
        out["merge"]["red_optional"],
        serde_json::json!(["claude / review"]),
        "{out}"
    );
    assert!(out["note"]
        .as_str()
        .unwrap()
        .contains("red but not required"));
    e.pr(6, &pr_doc(6, &checks("FAILURE"), base));
    let said = e.fails("central", &["ready", &url(6)]);
    assert!(
        said.contains("checks are red: ci") && !said.contains("claude"),
        "{said}"
    );
}

#[test]
fn a_new_head_says_whose_approval_it_undid() {
    let e = Env::new();
    e.pr(8, &pr_doc(8, "[]", ""));
    let old = "a".repeat(40);
    let at = format!("https://github.com/acme/web/pull/8@{old}");
    e.ok("central", &["todo", "add", "Old", "--merge", &at]);
    Store::open(e.dir.join("state/t/state.db"), "t")
        .unwrap()
        .edit(&Actor::Central, |st| {
            st.list_mut(podio_state::Collection::Todos)[0]["merge"]["awaiting"] =
                serde_json::json!({"by": "me@github", "head": old, "approved_at": "2026-12-01T00:00:00+00:00"});
            Ok(())
        })
        .unwrap();
    let m = e.ok("central", &["ready", &url(8)])["merge"].clone();
    assert!(m["awaiting"].is_null(), "{m}");
    assert_eq!(m["reset"]["by"], "me@github", "{m}");
    assert_eq!(m["reset"]["head"], old, "{m}");
    let again = e.ok("central", &["ready", &url(8)])["merge"].clone();
    assert_eq!(
        again["reset"]["head"], old,
        "kept when carded again: {again}"
    );
}

#[test]
fn any_red_check_on_the_head_refuses_even_with_the_gate_green() {
    let e = Env::new();
    let gate_green = r#"[{"name": "lint", "conclusion": "FAILURE"}, {"name": "records", "conclusion": "SUCCESS"}]"#;
    e.pr(3, &pr_doc(3, gate_green, ""));
    assert!(e
        .fails("central", &["ready", &url(3)])
        .contains("checks are red"));
    let gate_red = r#"[{"name": "lint", "conclusion": "SUCCESS"}, {"name": "records", "conclusion": "FAILURE"}]"#;
    e.pr(4, &pr_doc(4, gate_red, ""));
    assert!(e
        .fails("central", &["ready", &url(4)])
        .contains("checks are red"));
}

fn approval_config(e: &Env, checks: &str) {
    let text = format!("page:\n  merge: true\n  merge_approval_checks: {checks}\n");
    fs::write(e.dir.join("gh/config.json"), base64_config(&text)).unwrap();
}

#[test]
fn red_checks_the_config_says_approval_clears_card_an_approve_and_merge() {
    let e = Env::new();
    approval_config(&e, r#"["records", "c?"]"#);
    let red = r#"[{"name": "records", "workflowName": "records", "conclusion": "FAILURE"},
                  {"name": "ci", "conclusion": "FAILURE"},
                  {"name": "lint", "conclusion": "SUCCESS"}]"#;
    e.pr(5, &pr_doc(5, red, ""));
    let out = e.ok("central", &["ready", &url(5)]);
    assert_eq!(out["merge"]["needs_approval"], true, "{out}");
    assert_eq!(out["merge"]["red"], json!(["records", "ci"]));
    assert_eq!(out["approval_cleared"], json!(["records", "ci"]));
    assert!(out["note"]
        .as_str()
        .unwrap()
        .starts_with("red until the user approves: records, ci"));
    let todos = e.ok("central", &["todo", "list"]);
    assert_eq!(todos[0]["merge"]["needs_approval"], true);
}

#[test]
fn a_red_check_approval_does_not_clear_still_refuses_and_is_named() {
    let e = Env::new();
    approval_config(&e, r#"["records"]"#);
    let red = r#"[{"name": "records", "conclusion": "FAILURE"},
                  {"name": "lint", "conclusion": "FAILURE"}]"#;
    e.pr(6, &pr_doc(6, red, ""));
    let err = e.fails("central", &["ready", &url(6)]);
    assert!(err.contains("checks are red: lint"), "{err}");
    assert!(!err.contains("records"), "{err}");
}

#[test]
fn the_approval_clears_flag_works_without_config() {
    let e = Env::new();
    let red = r#"[{"name": "build (release, gate)", "workflowName": "rust", "conclusion": "FAILURE"},
                  {"name": "authority gate (base branch build)", "conclusion": "FAILURE"}]"#;
    e.pr(7, &pr_doc(7, red, ""));
    assert!(e
        .fails("central", &["ready", &url(7)])
        .contains("checks are red: build (release, gate), authority gate (base branch build)"));
    let out = e.ok(
        "central",
        &[
            "ready",
            &url(7),
            "--approval-clears",
            "rust / build *",
            "--approval-clears",
            "authority gate*",
        ],
    );
    assert_eq!(out["merge"]["needs_approval"], true, "{out}");
    assert_eq!(
        out["approval_cleared"],
        json!([
            "build (release, gate)",
            "authority gate (base branch build)"
        ])
    );
    assert_eq!(
        out["merge"]["approval_clears"],
        json!(["rust / build *", "authority gate*"]),
        "the page's merge guard reads them back: {out}"
    );
}

#[test]
fn a_malformed_approval_checks_list_is_refused() {
    let e = Env::new();
    approval_config(&e, "records");
    e.pr(8, &pr_doc(8, "[]", ""));
    let err = e.fails("central", &["ready", &url(8)]);
    assert!(
        err.contains("page.merge_approval_checks must be a list"),
        "{err}"
    );
}

#[test]
fn a_moved_head_a_draft_and_a_closed_pr_are_refused() {
    let e = Env::new();
    e.pr(5, &pr_doc(5, "[]", "").replace("\"OPEN\"", "\"CLOSED\""));
    e.pr(
        6,
        &pr_doc(6, "[]", "").replace("\"isDraft\": false", "\"isDraft\": true"),
    );
    e.pr(7, &pr_doc(7, "[]", ""));
    assert!(e
        .fails("central", &["ready", &url(5)])
        .contains("the PR is closed, not open"));
    assert!(e
        .fails("central", &["ready", &url(6)])
        .contains("the PR is a draft"));
    let moved = format!("https://github.com/acme/web/pull/7@{}", "f".repeat(7));
    assert!(e
        .fails("central", &["ready", &moved])
        .contains("head moved: the PR is at 0123456, not fffffff"));
    assert!(e
        .fails("central", &["ready", "nonsense"])
        .contains("ready needs <pr url>@<head sha>"));
}

#[test]
fn ready_again_re_pins_the_open_card_and_notes_it() {
    let e = Env::new();
    e.pr(8, &pr_doc(8, "[]", ""));
    let old = format!("https://github.com/acme/web/pull/8@{}", "a".repeat(40));
    e.ok("central", &["todo", "add", "Old", "--merge", &old]);
    let out = e.ok("central", &["ready", &url(8)]);
    assert_eq!(out["todo"], 1);
    let t = &e.ok("central", &["todo", "list"])[0];
    assert_eq!(t["title"], "Old");
    assert_eq!(t["notes"][0]["text"], "re-pinned from aaaaaaa to 0123456");
    assert!(e
        .run("central", &["ready", &url(8), "--approve-only"])
        .status
        .code()
        .is_some_and(|c| c != 0));
    assert!(e
        .fails("domain/other", &["ready", &url(8)])
        .contains("todo 1 belongs to central; ask central"));
}

#[test]
fn a_repo_that_declares_gates_is_not_refused() {
    let e = Env::new();
    e.pr(9, &pr_doc(9, "[]", ""));
    fs::write(
        e.dir.join("gh/config.json"),
        base64_config("page:\n  merge: true\ngates:\n  review: {}\n"),
    )
    .unwrap();
    assert_eq!(e.ok("central", &["ready", &url(9)])["todo"], 1);
}

#[test]
fn config_tightens_from_chat_and_proposes_a_loosening_on_the_page() {
    let e = Env::new();
    let out = e.ok("central", &["config"]);
    assert_eq!(out["deploy"], "ask");
    assert_eq!(out["central_pull"], "ask");
    assert!(out.get("merge").is_none(), "{out}");
    assert!(e
        .fails("central", &["config", "release=domain"])
        .contains("unknown key release"));
    assert!(e
        .fails("central", &["config", "set", "release", "domain"])
        .contains("unknown key release"));
    let out = e.ok("central", &["config", "answerers=a@x", "deploy=auto"]);
    assert_eq!(out["deploy"], "ask");
    assert_eq!(out["awaiting_page"][0]["deploy"], "auto");
    let d = &e.ok("central", &["decision", "list"])[0];
    assert_eq!(d["title"], "Relax the deploy policy to auto");
    assert_eq!(d["replies"], serde_json::json!(["apply", "keep ask"]));
    assert!(e
        .fails("central", &["config", "deploy=sometimes"])
        .contains("deploy: expected one of ask, auto"));
}

#[test]
fn a_stored_release_key_is_ignored_and_central_can_unset_it() {
    let e = Env::new();
    e.ok("central", &["config"]);
    e.meta("release", json!("domain"));
    e.meta(
        "policy_via",
        json!({"release": {"via": "page", "when": "2026-11-28T23:58:22+00:00"}, "deploy": {"via": "page", "when": "2026-11-28T23:58:22+00:00"}}),
    );
    let policy = e.ok("central", &["policy"]);
    assert!(policy.get("release").is_none(), "{policy}");
    assert_eq!(policy["unconfirmed"], json!([]));
    assert!(e.ok("central", &["config"]).get("release").is_none());
    e.ok("central", &["config", "title=Still writes"]);
    assert!(e
        .fails("central", &["config", "unset", "deploy"])
        .contains("unset removes only retired keys"));
    assert!(!e
        .run("domain/web", &["config", "unset", "release"])
        .status
        .success());
    assert_eq!(
        e.ok("central", &["config", "unset", "release"])["removed"],
        true
    );
    let via = e.ok("central", &["policy"])["via"].clone();
    assert!(via.get("release").is_none(), "{via}");
    assert!(via.get("deploy").is_some(), "{via}");
    assert_eq!(
        e.ok("central", &["config", "unset", "release"])["removed"],
        false
    );
}

#[test]
fn the_legacy_form_and_set_are_one_surface() {
    let e = Env::new();
    let out = e.ok(
        "central",
        &[
            "config",
            "title=Acme",
            "github_logins=a@x=octo",
            "central_pull=hourly",
            "page.stale_after=2h",
        ],
    );
    assert_eq!(out["title"], "Acme");
    assert_eq!(out["github_logins"], serde_json::json!({"a@x": "octo"}));
    let got = e.ok("central", &["config", "get", "page.stale_after"]);
    assert_eq!(
        (&got["value"], &got["source"]),
        (&serde_json::json!("2h"), &serde_json::json!("scope"))
    );
    assert_eq!(
        e.ok("central", &["config", "get", "title"])["value"],
        "Acme"
    );
    e.ok(
        "central",
        &["config", "set", "pr_owners", "acme/web=search"],
    );
    assert_eq!(
        e.ok("central", &["config"])["pr_owners"],
        serde_json::json!({"acme/web": "search"})
    );
    e.ok("central", &["config", "pr_owners="]);
    assert_eq!(e.ok("central", &["config"])["pr_owners"], Value::Null);
    for (field, says) in [
        ("merge=auto", "repo's CI gate"),
        ("guard=infra", "repo's CI gate"),
        ("merge_owners=x", "is gone"),
        ("nope=1", "unknown key nope"),
        ("audit.sample=5", ".podio/config.yml"),
        ("github_logins=bad", "<tailscale login>=<github login>"),
        ("pr_owners=acme/web=Search", "<owner/repo>=<domain>"),
    ] {
        let err = e.fails("central", &["config", field]);
        assert!(err.contains(says), "{field}: {err}");
    }
}

#[test]
fn policy_reports_and_confirm_needs_answerers() {
    let e = Env::new();
    let out = e.ok("central", &["policy"]);
    assert_eq!(out["unconfirmed"], serde_json::json!([]));
    assert!(e
        .fails("central", &["policy", "--confirm"])
        .contains("set who may answer on the status page first"));
    e.ok("central", &["config", "answerers=a@x"]);
    assert_eq!(
        e.ok("central", &["policy", "--confirm"]),
        serde_json::json!({"awaiting_page": []})
    );
}

#[test]
fn gh_usage_counts_the_calls_this_engine_made() {
    let e = Env::new();
    e.pr(1, &pr_doc(1, "[]", ""));
    e.ok("central", &["ready", &url(1)]);
    let out = e.ok("central", &["gh-usage", "--hours", "1"]);
    assert_eq!(out["by_token"]["user"], 2);
    assert_eq!(out["t (central)"]["user: pr view"], 1);
    assert_eq!(out["t (central)"]["user: api rest"], 1);
}

const GATED: &str =
    "page:\n  merge: true\ngates:\n  lint:\n    trigger: {mode: none}\n    result: {check: lint}\n";

fn gated(e: &Env) {
    fs::write(e.dir.join("gh/config.json"), base64_config(GATED)).unwrap();
}

fn doctor_failures(e: &Env) -> Vec<String> {
    let o = e.run("central", &["doctor"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    v["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["check"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn ready_records_an_unrecorded_pr_and_the_gate_check_then_proceeds() {
    let e = Env::new();
    gated(&e);
    e.pr(20, &pr_doc(20, "[]", ""));
    let out = e.ok("domain/search", &["ready", &url(20)]);
    assert_eq!(out["recorded"], true);
    let prs = e.ok("central", &["pr", "list"]);
    assert_eq!(prs.as_array().unwrap().len(), 1);
    assert_eq!(prs[0]["url"], "https://github.com/acme/web/pull/20");
    assert_eq!(prs[0]["repo"], "acme/web");
    assert_eq!(prs[0]["number"], 20);
    assert_eq!(prs[0]["domain"], "search");
    assert_eq!(prs[0]["class"], "unknown");
    assert_eq!(prs[0]["needs_person"], true);
    let gates = e.ok("domain/search", &["gate", "status", &url(20)]);
    assert!(gates["gates"]["lint"].is_object(), "{gates}");
    assert!(doctor_failures(&e)
        .iter()
        .all(|c| !c.starts_with("merge cards")));
}

#[test]
fn central_ready_records_the_domain_it_is_given_and_a_domain_less_pr_stays_ownerless() {
    let e = Env::new();
    e.pr(21, &pr_doc(21, "[]", ""));
    e.pr(22, &pr_doc(22, "[]", ""));
    e.ok("central", &["thread", "add", "web", "--tier", "domain"]);
    e.ok("central", &["ready", &url(21), "--domain", "web"]);
    e.ok("central", &["ready", &url(22)]);
    let prs = e.ok("central", &["pr", "list"]);
    assert_eq!(prs[0]["domain"], "web");
    assert!(prs[1]["domain"].is_null());
    assert!(e
        .fails("central", &["ready", &url(21), "--domain", "nobody"])
        .contains("nobody"));
}

#[test]
fn ready_leaves_a_recorded_pr_alone() {
    let e = Env::new();
    e.pr(23, &pr_doc(23, "[]", ""));
    let pr = "https://github.com/acme/web/pull/23";
    e.ok(
        "central",
        &["pr", "add", pr, "--class", "docs", "--no-person"],
    );
    let before = e.ok("central", &["pr", "list"]);
    let out = e.ok("central", &["ready", &url(23)]);
    assert!(out.get("recorded").is_none());
    assert_eq!(e.ok("central", &["pr", "list"]), before);
    assert_eq!(before[0]["class"], "docs");
    assert_eq!(before[0]["needs_person"], false);
}

fn orphan_card(e: &Env, n: u32) -> String {
    let pr = format!("https://github.com/acme/web/pull/{n}");
    let out = e.ok("central", &["todo", "add", "Orphan"]);
    let id = out["id"].to_string();
    e.ok(
        "central",
        &["todo", "set", &id, "--merge", &format!("{pr}@{HEAD}")],
    );
    id
}

#[test]
fn todo_add_merge_records_the_pr_for_the_todos_domain_and_leaves_a_record_alone() {
    let e = Env::new();
    gated(&e);
    e.pr(25, &pr_doc(25, "[]", ""));
    e.pr(26, &pr_doc(26, "[]", ""));
    let pr = |n: u32| format!("https://github.com/acme/web/pull/{n}@{HEAD}");
    let out = e.ok(
        "domain/search",
        &["todo", "add", "Merge it", "--merge", &pr(25)],
    );
    assert_eq!(out["recorded"], true);
    let prs = e.ok("central", &["pr", "list"]);
    assert_eq!(prs.as_array().unwrap().len(), 1);
    assert_eq!(prs[0]["url"], "https://github.com/acme/web/pull/25");
    assert_eq!(prs[0]["domain"], "search");
    assert_eq!(prs[0]["class"], "unknown");
    assert_eq!(prs[0]["needs_person"], true);
    let gates = e.ok("domain/search", &["gate", "status", &url(25)]);
    assert!(gates["gates"]["lint"].is_object(), "{gates}");
    assert!(doctor_failures(&e)
        .iter()
        .all(|c| !c.starts_with("merge cards")));

    e.ok(
        "central",
        &[
            "pr",
            "add",
            "https://github.com/acme/web/pull/26",
            "--class",
            "docs",
            "--no-person",
        ],
    );
    let before = e.ok("central", &["pr", "list"]);
    let out = e.ok("central", &["todo", "add", "Again", "--merge", &pr(26)]);
    assert!(out.get("recorded").is_none());
    assert_eq!(e.ok("central", &["pr", "list"]), before);
}

#[test]
fn a_gate_refresh_records_the_pr_of_an_orphan_merge_card_and_proceeds() {
    let e = Env::new();
    gated(&e);
    e.pr(24, &pr_doc(24, "[]", ""));
    e.ok("central", &["thread", "add", "web", "--tier", "domain"]);
    let id = orphan_card(&e, 24);
    e.ok("central", &["todo", "set", &id, "--domain", "web"]);
    let failed = doctor_failures(&e);
    assert!(
        failed.contains(&"merge cards in t have their PR recorded".to_string()),
        "{failed:?}"
    );
    let gates = e.ok("domain/web", &["gate", "status", &url(24)]);
    assert!(gates["gates"]["lint"].is_object(), "{gates}");
    let prs = e.ok("central", &["pr", "list"]);
    assert_eq!(prs.as_array().unwrap().len(), 1);
    assert_eq!(prs[0]["domain"], "web");
    assert_eq!(prs[0]["class"], "unknown");
    assert!(doctor_failures(&e)
        .iter()
        .all(|c| !c.starts_with("merge cards")));
}

#[test]
fn a_gate_refresh_still_refuses_a_pr_with_no_open_merge_card() {
    let e = Env::new();
    gated(&e);
    e.pr(27, &pr_doc(27, "[]", ""));
    let err = e.fails("central", &["gate", "status", &url(27)]);
    assert!(err.contains("isn't recorded; run `podio pr add"), "{err}");
    let id = orphan_card(&e, 27);
    e.ok("central", &["todo", "done", &id]);
    let err = e.fails("central", &["gate", "status", &url(27)]);
    assert!(err.contains("isn't recorded; run `podio pr add"), "{err}");
    assert_eq!(e.ok("central", &["pr", "list"]), json!([]));
}
