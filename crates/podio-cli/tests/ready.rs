use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
echo "$*" >> "$d/calls"
case "$1 $2" in
  "api user") echo octo; exit 0;;
  "api repos/acme/web/contents/.podio/config.yml") cat "$d/config.json"; exit 0;;
  "api --paginate") cat "$d/reviews" 2>/dev/null; exit 0;;
  "pr view") n=${3##*/}; cat "$d/pr$n.json"; exit 0;;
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
fn red_checks_refuse_unless_the_card_waits_on_the_persons_approval() {
    let e = Env::new();
    let red = r#"[{"name": "ci", "conclusion": "FAILURE"}]"#;
    e.pr(3, &pr_doc(3, red, ""));
    let out = e.ok("central", &["ready", &url(3)]);
    assert_eq!(out["merge"]["needs_approval"], true);
    assert_eq!(out["merge"]["red"], serde_json::json!(["ci"]));
    e.pr(4, &pr_doc(4, red, "").replace("\"bot\"", "\"Octo\""));
    assert!(e
        .fails("central", &["ready", &url(4)])
        .contains("podio: checks are red"));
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
    let out = e.ok("central", &["ready", &url(8), "--approve-only"]);
    assert_eq!(out["todo"], 1);
    let t = &e.ok("central", &["todo", "list"])[0];
    assert_eq!(t["title"], "Approve web#8: T8");
    assert_eq!(
        t["notes"][0]["text"],
        "re-pinned from aaaaaaa to 0123456; switched to approve only"
    );
    assert!(e
        .fails("domain/other", &["ready", &url(8)])
        .contains("todo 1 belongs to central; ask central"));
}

#[test]
fn a_repo_with_gates_is_refused_at_the_gates_boundary() {
    let e = Env::new();
    e.pr(9, &pr_doc(9, "[]", ""));
    fs::write(
        e.dir.join("gh/config.json"),
        base64_config("page:\n  merge: true\ngates:\n  review: {}\n"),
    )
    .unwrap();
    assert!(e
        .fails("central", &["ready", &url(9)])
        .contains("gates: acme/web declares gates"));
}

#[test]
fn config_tightens_from_chat_and_proposes_a_loosening_on_the_page() {
    let e = Env::new();
    let out = e.ok("central", &["config"]);
    assert_eq!(out["merge"], "class");
    assert_eq!(out["central_pull"], "ask");
    assert!(e
        .fails("central", &["config", "merge=auto"])
        .contains("set who may answer there first"));
    let out = e.ok("central", &["config", "merge=person", "answerers=a@x"]);
    assert_eq!(out["merge"], "person");
    assert_eq!(out["via"]["merge"]["via"], "chat");
    let out = e.ok("central", &["config", "merge=auto"]);
    assert_eq!(out["merge"], "person");
    assert_eq!(out["awaiting_page"][0]["merge"], "auto");
    let d = &e.ok("central", &["decision", "list"])[0];
    assert_eq!(d["title"], "Relax the merge policy to auto");
    assert_eq!(d["replies"], serde_json::json!(["apply", "keep person"]));
    assert!(e
        .fails("central", &["config", "merge=sometimes"])
        .contains("merge: one of ('person', 'class', 'auto')"));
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
    assert_eq!(out["by_token"]["user"], 3);
    assert_eq!(out["t (central)"]["user: pr view"], 1);
    assert_eq!(out["t (central)"]["user: api rest"], 2);
}
