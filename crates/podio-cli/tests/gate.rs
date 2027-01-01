#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use serde_json::{json, Value};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const URL: &str = "https://github.com/acme/widget/pull/7";

/// Answers each GitHub call from a file named after it; logs every call.
const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
echo "$*" >> "$d/calls"
if [ "$1" = pr ]; then
  key="pr_$2"
elif [ "$1" = api ]; then
  shift
  [ "$1" = --paginate ] && shift
  if [ "$1" = graphql ]; then
    key=graphql
  else
    key=$(echo "$1" | sed 's|?.*||; s|/|_|g')
  fi
fi
if [ -e "$d/$key" ]; then cat "$d/$key"; exit 0; fi
echo "gh: Not Found (HTTP 404)" >&2
exit 1
"#;

const CONFIG: &str = r#"gates:
  review:
    trigger: {mode: auto, comment: "@bot review"}
    result: {review_by: "bot[bot]", unavailable_text: ["Rate limit exceeded"]}
    when: {code_only: true}
  strict:
    trigger: {mode: auto, comment: "@bot review"}
    result: {review_by: "bot[bot]"}
    unavailable: block
  lint:
    trigger: {mode: none}
    result: {check: lint}
"#;

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-gate-test-{}-{}",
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
        let content = base64::engine::general_purpose::STANDARD.encode(CONFIG);
        e.answer(
            "repos_acme_widget_contents_.podio_config.yml",
            &format!("{{\"content\": \"{content}\"}}"),
        );
        e.answer(
            "pr_view",
            &json!({"state": "OPEN", "headRefOid": HEAD}).to_string(),
        );
        e.answer("pr_comment", "ok\n");
        e.answer("user", "Me\n");
        e.answer("repos_acme_widget_pulls_7_files", "src/lib.rs\n");
        e.answer(
            &format!("repos_acme_widget_commits_{HEAD}_check-runs"),
            "{\"name\": \"lint\", \"status\": \"completed\", \"conclusion\": \"success\", \"started_at\": \"2026-12-01T00:00:00Z\"}\n",
        );
        e.answer(
            "repos_acme_widget_pulls_7_reviews",
            &format!("{{\"login\": \"bot[bot]\", \"commit_id\": \"{HEAD}\", \"state\": \"COMMENTED\"}}\n"),
        );
        e.answer(
            "graphql",
            "{\"resolved\": false, \"author\": \"bot\"}\n{\"resolved\": true, \"author\": \"bot\"}\n",
        );
        e.answer("repos_acme_widget_issues_7_comments", "");
        e
    }

    fn answer(&self, key: &str, text: &str) {
        fs::write(self.dir.join("gh").join(key), text).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.dir.join("gh/calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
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
            .env("PODIO_FALLBACK", self.dir.join("bin/no-such-engine"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, actor: &str, args: &[&str]) -> Value {
        let o = self.run(actor, args);
        assert!(o.status.success(), "{args:?}: {}", stderr(&o));
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn fails(&self, actor: &str, args: &[&str]) -> String {
        let o = self.run(actor, args);
        assert_eq!(o.status.code(), Some(1), "{args:?}: {}", stderr(&o));
        stderr(&o)
    }

    fn track(&self, domain: Option<&str>) {
        let mut args = vec!["pr", "add", URL, "--class", "standard"];
        if let Some(d) = domain {
            self.ok("central", &["thread", "add", d, "--tier", "domain"]);
            args.extend(["--domain", d]);
        }
        self.ok("central", &args);
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn target(sha: &str) -> String {
    format!("{URL}@{sha}")
}

fn posts(e: &Env) -> usize {
    e.calls()
        .iter()
        .filter(|c| c.starts_with("pr comment"))
        .count()
}

#[test]
fn run_posts_a_shared_trigger_once_and_reads_the_review() {
    let e = Env::new();
    e.track(None);
    let before = e.ok("central", &["gate", "status", &target(HEAD)]);
    assert_eq!(
        before["gates"]["review"],
        json!({"state": "pending", "why": "not triggered yet: podio gate run"})
    );
    assert_eq!(
        before["gates"]["lint"],
        json!({"state": "clean", "why": null})
    );
    assert_eq!(posts(&e), 0, "status never triggers");

    let got = e.ok("central", &["gate", "run", &target(&HEAD[..7])]);
    assert_eq!(
        got,
        json!({"gates": {
            "review": {"state": "findings", "why": "1 unresolved thread"},
            "strict": {"state": "findings", "why": "1 unresolved thread"},
            "lint": {"state": "clean", "why": null}},
            "blocking": ["review", "strict"]})
    );
    assert_eq!(posts(&e), 1, "two gates with one comment post it once");
    let prs = e.ok("central", &["pr", "list"]);
    let entry = &prs[0]["gates"]["review"];
    assert_eq!(entry["head"], HEAD);
    assert_eq!(entry["by"], "me");
    assert!(entry["triggered_at"].is_string());

    e.ok("central", &["gate", "run", &target(HEAD)]);
    assert_eq!(posts(&e), 1, "a triggered head isn't triggered again");

    let log = String::from_utf8(e.run("central", &["log", "--kind", "gate."]).stdout).unwrap();
    assert_eq!(log.matches("gate.triggered").count(), 2, "{log}");
    assert_eq!(
        log.matches("\"to\": \"findings\"").count(),
        2,
        "unchanged states log nothing: {log}"
    );
}

#[test]
fn a_rate_limit_reply_is_unavailable_for_the_gate_that_lists_it() {
    let e = Env::new();
    e.track(None);
    e.answer("repos_acme_widget_pulls_7_reviews", "");
    e.answer("graphql", "");
    e.answer(
        "repos_acme_widget_issues_7_comments",
        "{\"login\": \"bot[bot]\", \"created_at\": \"2099-01-01T00:00:00Z\", \"body\": \"> Rate limit exceeded\"}\n",
    );
    let got = e.ok("central", &["gate", "run", &target(HEAD)]);
    assert_eq!(
        got["gates"]["review"],
        json!({"state": "unavailable", "why": "rate-limited"})
    );
    assert_eq!(
        got["gates"]["strict"],
        json!({"state": "pending", "why": "waiting for bot[bot] at 0123456"}),
        "only a gate that lists the text reads it"
    );
    assert_eq!(got["blocking"], json!(["strict"]));
}

#[test]
fn docs_only_changes_skip_a_code_only_gate() {
    let e = Env::new();
    e.track(None);
    e.answer("repos_acme_widget_pulls_7_files", "README.md\ndocs/a.txt\n");
    let got = e.ok("central", &["gate", "status", &target(HEAD)]);
    assert_eq!(
        got["gates"]["review"],
        json!({"state": "skipped", "why": "by rule docs only"})
    );
}

#[test]
fn refusals_name_the_problem() {
    let e = Env::new();
    assert!(e
        .fails("central", &["gate", "status", &target(HEAD)])
        .contains("isn't recorded; run `podio pr add"));
    e.track(Some("api"));
    assert!(e
        .fails("domain/web", &["gate", "status", &target(HEAD)])
        .contains("gate status: https://github.com/acme/widget/pull/7 belongs to api"));
    assert!(e
        .fails("central", &["gate", "status", &target(&"f".repeat(40))])
        .contains("head moved: the PR is at 0123456, not fffffff"));
    e.answer(
        "pr_view",
        &json!({"state": "MERGED", "headRefOid": HEAD}).to_string(),
    );
    assert!(e
        .fails("central", &["gate", "run", &target(HEAD)])
        .contains("gate run: the PR is merged, not open"));
    assert!(e
        .fails("central", &["gate", "status", "nope"])
        .contains("gate needs <pr url>@<head sha>"));
    assert!(e
        .fails(
            "central",
            &["gate", "skip", &target(HEAD), "review", "--why", "x"]
        )
        .contains("only the user skips a gate"));
    assert_eq!(posts(&e), 0);
}

#[test]
fn a_repo_without_gates_has_nothing_to_wait_on() {
    let e = Env::new();
    fs::remove_file(
        e.dir
            .join("gh/repos_acme_widget_contents_.podio_config.yml"),
    )
    .unwrap();
    let got = e.ok("central", &["gate", "run", &target(HEAD)]);
    assert_eq!(got, json!({"gates": {}, "blocking": []}));
    assert!(
        e.calls().iter().all(|c| c.contains("contents")),
        "nothing past the config is read"
    );
}

#[test]
fn a_recorded_review_shows_and_says_whether_it_is_of_the_current_head() {
    let e = Env::new();
    e.track(Some("web"));
    e.ok("central", &["thread", "add", "docs", "--tier", "domain"]);
    let review = |v: &Value| v.get("review").cloned();
    let status = || review(&e.ok("domain/web", &["gate", "status", &target(HEAD)]));
    let listed = || review(&e.ok("domain/web", &["pr", "list"])[0]);
    assert_eq!((status(), listed()), (None, None));

    let record = ["pr", "review", URL, "--head", HEAD];
    e.ok(
        "domain/docs",
        &[&record[..], &["--findings", "a typo"]].concat(),
    );
    e.ok("domain/docs", &[&record[..], &["--clean"]].concat());
    let at = |head: &str| {
        e.answer(
            "graphql",
            &json!({"data": {"p0": {"pullRequest": {"state": "OPEN", "headRefOid": head}}}})
                .to_string(),
        );
    };
    at(HEAD);
    let shown = listed().unwrap();
    assert_eq!(shown["verdict"], "clean", "{shown}");
    assert_eq!(shown["reviewer"], "domain/docs", "{shown}");
    assert_eq!(shown["head"], HEAD, "{shown}");
    assert_eq!(shown["current"], true, "{shown}");

    let moved = "f".repeat(40);
    at(&moved);
    assert_eq!(listed().unwrap()["current"], false);
    e.answer("graphql", "");
    assert_eq!(
        listed().unwrap()["current"],
        Value::Null,
        "GitHub didn't say"
    );
    assert_eq!(status().unwrap(), shown, "gate status shows the same");

    fs::remove_file(
        e.dir
            .join("gh/repos_acme_widget_contents_.podio_config.yml"),
    )
    .unwrap();
    e.answer(
        "pr_view",
        &json!({"state": "OPEN", "headRefOid": moved}).to_string(),
    );
    assert_eq!(status().unwrap()["current"], false, "also without gates");
    let why = e.fails("domain/docs", &[&record[..], &["--clean"]].concat());
    assert!(why.contains(&format!("is at {moved}, not {HEAD}")), "{why}");
    fs::remove_file(e.dir.join("gh/pr_view")).unwrap();
    let why = e.fails("domain/docs", &[&record[..], &["--clean"]].concat());
    assert!(why.contains("nothing was recorded, run it again"), "{why}");
}

#[test]
fn a_review_by_who_owns_the_pr_by_now_shows_no_verdict() {
    let e = Env::new();
    e.ok("central", &["thread", "add", "docs", "--tier", "domain"]);
    e.ok("central", &["thread", "add", "web", "--tier", "domain"]);
    e.track(None);
    let record = ["pr", "review", URL, "--head", HEAD, "--clean"];
    let why = e.fails("domain/docs", &record);
    assert!(why.contains("podio pr add <url> --domain <owner>"), "{why}");

    e.ok("domain/web", &["pr", "add", URL]);
    e.ok("domain/docs", &record);
    e.ok(
        "central",
        &["pr", "add", URL, "--class", "standard", "--domain", "docs"],
    );
    for shown in [
        e.ok("central", &["pr", "list"])[0]["review"].clone(),
        e.ok("central", &["gate", "status", &target(HEAD)])["review"].clone(),
    ] {
        assert_eq!(shown["verdict"], Value::Null, "{shown}");
        assert!(shown["not_independent"].is_string(), "{shown}");
    }

    let give = |d: &str| {
        e.ok(
            "central",
            &["pr", "add", URL, "--class", "standard", "--domain", d],
        );
    };
    let silent = |when: &str| {
        let shown = e.ok("central", &["pr", "list"])[0]["review"].clone();
        assert_eq!(shown["verdict"], Value::Null, "{when}: {shown}");
        for earlier in ["domain/docs", "domain/web"] {
            let why = e.fails(earlier, &record);
            assert!(why.contains("owned or wrote"), "{when}, {earlier}: {why}");
        }
    };
    e.ok("central", &["thread", "add", "ops", "--tier", "domain"]);
    give("ops");
    silent("moved on twice");
    e.ok("central", &["pr", "rm", URL]);
    give("ops");
    silent("removed and added again");
    e.ok("central", &record);
    let as_central = [
        "pr", "add", URL, "--class", "standard", "--domain", "central",
    ];
    assert!(!e.run("central", &as_central).status.success());
}

#[test]
fn the_owning_domain_runs_its_gates() {
    let e = Env::new();
    e.track(Some("web"));
    let got = e.ok("domain/web", &["gate", "run", &target(HEAD)]);
    assert_eq!(got["gates"]["lint"]["state"], "clean");
    let log = String::from_utf8(e.run("central", &["log", "--kind", "gate."]).stdout).unwrap();
    assert!(log.contains("domain/web gate.triggered"), "{log}");
}
