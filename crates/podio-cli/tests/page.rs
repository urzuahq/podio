#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::{Actor, Collection, State, Store};
use serde_json::{json, Value};

const PR: &str = "https://github.com/o/r/pull/7";
const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
echo "$*" >> "$d/calls"
if [ -e "$d/fail" ]; then echo "gh: HTTP 502" >&2; exit 1; fi
if [ "$1 $2" = "run download" ]; then
  src="$d/artifact-$3"
  [ -d "$src" ] || { echo "no valid artifacts found to download" >&2; exit 1; }
  shift 3
  while [ $# -gt 0 ]; do [ "$1" = "-D" ] && out="$2"; shift; done
  mkdir -p "$out" && cp -Rp "$src/." "$out/" && exit 0
fi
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
            "podio-page-test-{}-{}",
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
            .env("TZ", "UTC")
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

    fn cards(&self, extra: &[&str]) -> Value {
        let mut args = vec!["page", "cards"];
        args.extend_from_slice(extra);
        self.ok("central", &args)
    }

    fn edit(&self, f: impl FnOnce(&mut State)) {
        let mut store = Store::open(self.dir.join("state/t/state.db"), "t").unwrap();
        store
            .edit(&Actor::Central, |st| {
                f(st);
                Ok(())
            })
            .unwrap();
    }

    fn pr(&self, url: &str, extra: &Value) {
        let number: i64 = url.rsplit('/').next().unwrap().parse().unwrap();
        let mut doc = json!({"url": url, "repo": "o/r", "number": number, "added": "2026-12-10T00:00:00+00:00",
            "domain": "api", "class": "routine", "needs_person": false, "title": "A change"});
        for (k, v) in extra.as_object().unwrap() {
            doc[k] = v.clone();
        }
        self.edit(|st| st.list_mut(Collection::Prs).push(doc));
    }

    fn graphql(&self, prs: &[Value]) {
        let data: serde_json::Map<String, Value> = prs
            .iter()
            .enumerate()
            .map(|(i, p)| (format!("p{i}"), json!({"pullRequest": p})))
            .collect();
        fs::write(
            self.dir.join("gh/graphql.json"),
            json!({"data": data}).to_string(),
        )
        .unwrap();
    }

    fn artifact(&self, run: u64, files: &[(&str, &str)]) {
        let d = self.dir.join(format!("gh/artifact-{run}"));
        fs::create_dir_all(&d).unwrap();
        for (name, body) in files {
            fs::write(d.join(name), body).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn downloads(&self) -> usize {
        fs::read_to_string(self.dir.join("gh/calls")).map_or(0, |t| {
            t.lines().filter(|l| l.starts_with("run download")).count()
        })
    }

    fn gh_fail(&self) {
        fs::write(self.dir.join("gh/fail"), "").unwrap();
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn risk(needs_person: bool, approved: Option<u64>) -> Value {
    json!({"status": "pass", "risk": {"class": "ops", "needs_person": needs_person, "approvals": 1,
        "approved": approved, "matched_by": [
            {"path": ".github/workflows/release.yml", "pattern": ".github/workflows/**", "class": "ops"},
            {"path": "src/lib.rs", "pattern": "src/**", "class": "routine"}]}})
}

/// A head whose `records` check run has `conclusion`, made by workflow run 41, with `text` as its output.
fn check(head: &str, conclusion: &str, text: &str) -> Value {
    let runs = vec![json!({"name": "records", "conclusion": conclusion,
        "summary": "", "text": text, "detailsUrl": "https://github.com/o/r/runs/1"})];
    json!({"state": "OPEN", "mergedAt": null, "headRefOid": head,
        "commits": {"nodes": [{"commit": {"oid": head, "checkSuites": {"nodes": [
            {"workflowRun": {"databaseId": 41}, "checkRuns": {"nodes": runs}}]}}}]}})
}

/// A head whose failing gate check has `report` uploaded as its run's artifact.
fn gated(e: &Env, head: &str, report: &Value) -> Value {
    e.artifact(41, &[("garita.json", &report.to_string())]);
    check(head, "FAILURE", "")
}

fn live(head: &str, report: Option<&Value>) -> Value {
    let runs = report.map_or_else(Vec::new, |r| {
        vec![json!({"name": "records", "conclusion": "NEUTRAL",
            "summary": "garita risk", "text": format!("```json\n{r}\n```"),
            "detailsUrl": "https://github.com/o/r/runs/1"})]
    });
    json!({"state": "OPEN", "mergedAt": null, "headRefOid": head,
        "latestOpinionatedReviews": {"nodes": [], "pageInfo": {"hasNextPage": false}},
        "commits": {"nodes": [{"commit": {"oid": head, "checkSuites": {"nodes": [{"checkRuns": {"nodes": runs}}]}}}]}})
}

/// Whether a card's id is `at`, its subject and version, then the digest of what it shows.
fn id_at(card: &Value, at: &str) -> bool {
    let digest = card["id"]
        .as_str()
        .and_then(|id| id.strip_prefix(at)?.strip_prefix(':'));
    digest.is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[test]
fn a_pr_its_domain_can_merge_is_a_domain_item_not_a_card() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    e.graphql(&[live(HEAD_A, Some(&risk(false, None)))]);
    let page = e.cards(&[]);
    assert_eq!(page["status"], "ok", "{page}");
    assert_eq!(page["cards"], json!([]), "{page}");
    let group = &page["domain_items"][0];
    assert_eq!(group["domain"], "api", "{page}");
    assert_eq!(group["items"][0]["subject"], "pr:o/r#7", "{page}");
    assert_eq!(group["items"][0]["gate"]["needs_person"], false, "{page}");

    e.ok("central", &["config", "set", "domains.api.prs", "prs"]);
    let routed = e.cards(&[]);
    assert_eq!(routed["domain_items"][0]["domain"], "prs", "{routed}");
    assert_eq!(routed["config"]["domains.api.prs"], "prs", "{routed}");
}

#[test]
fn a_pr_whose_gate_needs_a_person_is_a_card_naming_the_path_until_approved() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    let g = gated(&e, HEAD_A, &risk(true, Some(0)));
    e.graphql(&[g]);
    let page = e.cards(&[]);
    let card = &page["cards"][0];
    assert_eq!(e.downloads(), 1, "{page}");
    assert_eq!(card["kind"], "gate", "{page}");
    assert!(id_at(card, &format!("pr:o/r#7@{HEAD_A}")), "{page}");
    assert_eq!(
        card["requires"],
        json!([{"path": ".github/workflows/release.yml", "pattern": ".github/workflows/**", "class": "ops"}]),
        "{page}"
    );
    assert!(
        card["reason"]
            .as_str()
            .unwrap()
            .contains(".github/workflows/release.yml"),
        "{page}"
    );
    assert_eq!(page["domain_items"], json!([]), "{page}");

    let g = gated(&e, HEAD_A, &risk(true, Some(1)));
    e.graphql(&[g]);
    let approved = e.cards(&[]);
    assert_eq!(approved["cards"], json!([]), "{approved}");
}

#[test]
fn every_open_todo_is_a_card_and_its_category_is_only_a_label() {
    let e = Env::new();
    e.edit(|st| {
        st.list_mut(Collection::Todos).push(json!({"id": 1, "title": "Accept RFC-5", "since": "2026-12-10T00:00:00+00:00",
            "domain": "docs", "owner": "docs",
            "accept": {"repo": "o/r", "branch": "rfc-5", "record": "docs/rfc/RFC-5-x.md", "id": "RFC-5"}}));
        st.list_mut(Collection::Todos).push(json!({"id": 2, "title": "Pick a name for the blog",
            "since": "2026-12-10T00:00:00+00:00", "domain": "docs", "owner": "docs"}));
        st.list_mut(Collection::Todos).push(json!({"id": 3, "title": "Accept RFC-4", "since": "2026-12-10T00:00:00+00:00",
            "done_at": "2026-12-10T01:00:00+00:00",
            "accept": {"repo": "o/r", "branch": "rfc-4", "record": "docs/rfc/RFC-4-x.md", "id": "RFC-4"}}));
    });
    let page = e.cards(&["--at", "2026-12-10T02:00:00Z"]);
    let cards = page["cards"].as_array().unwrap();
    let subjects: Vec<&Value> = cards.iter().map(|c| &c["subject"]).collect();
    assert_eq!(subjects, [&json!("todo:1"), &json!("todo:2")], "{page}");
    assert_eq!(cards[0]["category"], "accept", "{page}");
    assert_eq!(cards[0]["actions"][0], "accept", "{page}");
    assert_eq!(cards[1]["category"], Value::Null, "{page}");
    assert_eq!(cards[1]["domain"], "docs", "{page}");
    assert_eq!(
        cards[1]["actions"],
        json!(["done", "skip", "note"]),
        "{page}"
    );
    assert_eq!(page["domain_items"], json!([]), "{page}");

    e.ok("central", &["config", "set", "page.person", "rulesets"]);
    let narrowed = e.cards(&["--at", "2026-12-10T02:00:00Z"]);
    assert_eq!(narrowed["cards"].as_array().unwrap().len(), 2, "{narrowed}");
}

#[test]
fn a_domain_item_without_progress_past_stale_after_is_a_card_naming_the_domain() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    e.graphql(&[live(HEAD_A, Some(&risk(false, None)))]);
    let fresh = e.cards(&[]);
    assert_eq!(fresh["cards"], json!([]), "{fresh}");

    let later = "2100-01-01T00:00:00Z";
    let page = e.cards(&["--at", later]);
    let card = &page["cards"][0];
    assert_eq!(card["kind"], "stale", "{page}");
    assert_eq!(card["domain"], "api", "{page}");
    assert_eq!(card["actions"], json!([]), "{page}");
    assert!(card["reason"].as_str().unwrap().contains("api"), "{page}");
    assert_eq!(page["domain_items"], json!([]), "{page}");
}

#[test]
fn an_old_todo_stays_a_todo_card_with_done_not_doing_and_a_note() {
    let e = Env::new();
    e.edit(|st| {
        st.list_mut(Collection::Todos)
            .push(json!({"id": 9, "title": "Create the repo",
            "since": "2026-12-01T00:00:00+00:00", "domain": "urzua"}));
    });
    let page = e.cards(&["--at", "2100-01-01T00:00:00Z"]);
    let card = page["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["subject"] == "todo:9")
        .unwrap_or_else(|| panic!("{page}"));
    assert_eq!(card["kind"], "todo", "{page}");
    assert_eq!(card["actions"], json!(["done", "skip", "note"]), "{page}");
}

#[test]
fn merged_within_the_window_is_listed_and_older_is_not() {
    let e = Env::new();
    e.pr(
        PR,
        &json!({"state": "merged", "merged_at": "2026-12-10T10:00:00+00:00"}),
    );
    e.pr(
        "https://github.com/o/r/pull/8",
        &json!({"state": "merged", "merged_at": "2026-12-09T05:00:00+00:00"}),
    );
    e.edit(|st| {
        st.list_mut(Collection::Decisions).push(
            json!({"id": 5, "title": "Ship it?", "since": "2026-12-09T00:00:00+00:00",
            "answered_at": "2026-12-10T11:00:00+00:00", "answer": "yes", "via": "chat"}),
        );
    });
    let page = e.cards(&["--at", "2026-12-10T12:00:00Z"]);
    let merged = page["merged"].as_array().unwrap();
    let subjects: Vec<&str> = merged
        .iter()
        .map(|m| m["subject"].as_str().unwrap())
        .collect();
    assert_eq!(subjects, ["decision:5", "pr:o/r#7"], "{page}");
    assert_eq!(page["github"]["prs"], 0, "{page}");
}

#[test]
fn a_merged_reset_replaces_the_window() {
    let e = Env::new();
    e.pr(
        PR,
        &json!({"state": "merged", "merged_at": "2026-12-10T07:00:00+00:00"}),
    );
    e.pr(
        "https://github.com/o/r/pull/8",
        &json!({"state": "merged", "merged_at": "2026-12-10T05:00:00+00:00"}),
    );
    let at = ["--at", "2026-12-10T08:00:00Z"];
    assert_eq!(e.cards(&at)["merged"].as_array().unwrap().len(), 2);
    e.ok("central", &["config", "set", "page.merged_reset", "06:00"]);
    let page = e.cards(&at);
    assert_eq!(page["merged"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(page["merged"][0]["subject"], "pr:o/r#7", "{page}");
    assert_eq!(page["merged_since"], "2026-12-10T06:00:00+00:00", "{page}");
}

#[test]
fn a_merged_reset_counts_in_the_scopes_timezone() {
    let e = Env::new();
    e.pr(
        PR,
        &json!({"state": "merged", "merged_at": "2026-12-10T07:00:00+00:00"}),
    );
    e.pr(
        "https://github.com/o/r/pull/8",
        &json!({"state": "merged", "merged_at": "2026-12-10T05:00:00+00:00"}),
    );
    e.ok("central", &["config", "set", "page.merged_reset", "06:00"]);
    let at = ["--at", "2026-12-10T08:00:00Z"];
    assert_eq!(e.cards(&at)["merged"].as_array().unwrap().len(), 1);
    e.ok(
        "central",
        &["config", "set", "timezone", "Pacific/Auckland"],
    );
    let page = e.cards(&at);
    assert_eq!(page["merged"].as_array().unwrap().len(), 2, "{page}");
    assert_eq!(page["merged_since"], "2026-12-09T17:00:00+00:00", "{page}");
}

#[test]
fn a_new_head_re_pins_the_card() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    e.graphql(&[live(HEAD_B, Some(&risk(true, None)))]);
    let page = e.cards(&[]);
    let card = &page["cards"][0];
    assert!(id_at(card, &format!("pr:o/r#7@{HEAD_B}")), "{page}");
    assert_eq!(
        card["repinned_from"],
        format!("pr:o/r#7@{HEAD_A}"),
        "{page}"
    );
}

#[test]
fn a_github_failure_returns_the_stores_cards() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    e.edit(|st| {
        st.list_mut(Collection::Todos).push(
            json!({"id": 1, "title": "Turn on branch protection for main",
            "since": "2026-12-10T00:00:00+00:00"}),
        );
    });
    e.gh_fail();
    let page = e.cards(&["--at", "2026-12-10T02:00:00Z"]);
    assert_eq!(page["status"], "partial", "{page}");
    assert_eq!(page["github"]["status"], "unavailable", "{page}");
    assert_eq!(page["cards"][0]["category"], "rulesets", "{page}");
    assert_eq!(
        page["domain_items"][0]["items"][0]["subject"], "pr:o/r#7",
        "{page}"
    );
    assert_eq!(
        page["domain_items"][0]["items"][0]["gate"],
        Value::Null,
        "{page}"
    );
}

#[test]
fn the_page_reads_its_keys_from_the_registry() {
    let e = Env::new();
    let by_domain = e.run("domain/api", &["config", "set", "page.stale_after", "2h"]);
    assert!(!by_domain.status.success(), "a domain set page config");
    let bad = e.run("central", &["config", "set", "page.stale_after", "soon"]);
    assert!(!bad.status.success(), "a bad duration was taken");
    let bad = e.run(
        "central",
        &["config", "set", "page.person", "rulesets,lunch"],
    );
    assert!(!bad.status.success(), "an unknown category was taken");
    let page = e.cards(&[]);
    assert_eq!(page["config"]["page.gate_check"], "records", "{page}");
    assert_eq!(
        page["config"]["page.gate_artifact"], "garita-report",
        "{page}"
    );
    e.ok("central", &["config", "set", "page.stale_after", "7200"]);
    e.ok("central", &["config", "set", "page.merged_window", "3d"]);
    e.ok("central", &["config", "set", "page.gate_check", "garita"]);
    let page = e.cards(&[]);
    assert_eq!(page["config"]["page.stale_after"], 7200, "{page}");
    assert_eq!(page["config"]["page.merged_window"], "3d", "{page}");
    assert_eq!(page["config"]["page.gate_check"], "garita", "{page}");
    assert!(page.get("config_errors").is_none(), "{page}");
}

#[test]
fn a_green_gate_check_is_never_a_card_even_with_a_report_asking_for_a_person() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    let text = format!("```json\n{}\n```", risk(true, None));
    e.graphql(&[check(HEAD_A, "SUCCESS", &text)]);
    let page = e.cards(&[]);
    assert_eq!(page["cards"], json!([]), "{page}");
    assert_eq!(
        page["domain_items"][0]["items"][0]["subject"], "pr:o/r#7",
        "{page}"
    );
}

#[test]
fn a_new_head_is_progress_as_of_its_commit() {
    let e = Env::new();
    e.pr(
        PR,
        &json!({"head": HEAD_A, "added": "2026-12-01T00:00:00+00:00"}),
    );
    let mut l = live(HEAD_B, Some(&risk(false, None)));
    l["commits"]["nodes"][0]["commit"]["committedDate"] = json!("2026-12-10T00:00:00Z");
    e.graphql(&[l]);
    let fresh = e.cards(&["--at", "2026-12-10T12:00:00Z"]);
    assert_eq!(fresh["cards"], json!([]), "{fresh}");
    let item = &fresh["domain_items"][0]["items"][0];
    assert_eq!(
        item["last_progress"], "2026-12-10T00:00:00+00:00",
        "{fresh}"
    );
    // The repin is logged at the wall clock, so "later" is days past it, not a fixed date.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        + 3 * 86_400;
    let after = chrono::DateTime::from_timestamp(i64::try_from(secs).unwrap_or(i64::MAX), 0)
        .map(|t| t.date_naive().to_string())
        .unwrap_or_default();
    let later = e.cards(&["--at", &after]);
    assert_eq!(later["cards"][0]["kind"], "stale", "{later}");
    assert_eq!(
        later["cards"][0]["repinned_from"],
        format!("pr:o/r#7@{HEAD_A}"),
        "{later}"
    );
}

#[test]
fn the_newest_json_in_the_artifact_is_the_report() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    e.artifact(
        41,
        &[
            ("old.json", &risk(false, None).to_string()),
            ("notes.txt", "not json"),
            ("new.json", &risk(true, None).to_string()),
        ],
    );
    e.graphql(&[check(HEAD_A, "FAILURE", "")]);
    let page = e.cards(&[]);
    assert_eq!(page["cards"][0]["kind"], "gate", "{page}");
}

#[test]
fn a_green_gate_check_downloads_nothing_and_is_a_domain_item() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    e.artifact(41, &[("garita.json", &risk(true, None).to_string())]);
    e.graphql(&[check(HEAD_A, "SUCCESS", "")]);
    let page = e.cards(&[]);
    assert_eq!(e.downloads(), 0, "{page}");
    assert_eq!(page["cards"], json!([]), "{page}");
    assert_eq!(
        page["domain_items"][0]["items"][0]["gate"]["status"], "green",
        "{page}"
    );
}

#[test]
fn a_failed_gate_check_without_a_report_is_an_unreadable_domain_item() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    e.graphql(&[check(HEAD_A, "FAILURE", "")]);
    let page = e.cards(&[]);
    assert_eq!(page["cards"], json!([]), "{page}");
    let gate = &page["domain_items"][0]["items"][0]["gate"];
    assert_eq!(gate["status"], "unreadable", "{page}");
    assert_eq!(gate["url"], "https://github.com/o/r/runs/1", "{page}");
}

#[test]
fn without_an_artifact_the_check_run_output_is_read() {
    let e = Env::new();
    e.pr(PR, &json!({"head": HEAD_A}));
    let text = format!("```json\n{}\n```", risk(true, None));
    e.graphql(&[check(HEAD_A, "FAILURE", &text)]);
    let page = e.cards(&[]);
    assert_eq!(page["cards"][0]["kind"], "gate", "{page}");
}

#[test]
fn every_open_todo_and_decision_is_a_card_for_the_person() {
    let e = Env::new();
    let merge = |n: u64, head: &str| {
        json!({"id": 100 + n, "title": format!("Merge o/r#{n}"), "since": "2026-12-10T00:00:00+00:00",
            "domain": "api", "merge": {"url": format!("https://github.com/o/r/pull/{n}"), "head": head}})
    };
    e.edit(|st| {
        st.list_mut(Collection::Todos).extend([
            json!({"id": 1, "title": "Move the keystore", "since": "2026-12-10T00:00:00+00:00"}),
            json!({"id": 2, "title": "Turn on branch protection", "since": "2026-12-10T00:00:00+00:00", "category": "rulesets"}),
            json!({"id": 3, "title": "Done already", "since": "2026-12-10T00:00:00+00:00", "done_at": "2026-12-10T01:00:00+00:00"}),
            merge(7, HEAD_A),
            merge(8, HEAD_A),
            merge(9, HEAD_B),
        ]);
        st.list_mut(Collection::Decisions).extend([
            json!({"id": 20, "title": "Prepaid cards?", "since": "2026-12-10T00:00:00+00:00", "page": true}),
            json!({"id": 21, "title": "Name it", "since": "2026-12-10T00:00:00+00:00", "domain": "api"}),
            json!({"id": 22, "title": "Answered", "since": "2026-12-10T00:00:00+00:00", "answer": "yes",
                "answered_at": "2026-12-10T01:00:00+00:00"}),
        ]);
    });
    let missing = live(HEAD_A, None);
    let green = check(HEAD_A, "SUCCESS", "");
    let person = gated(&e, HEAD_B, &risk(true, None));
    e.graphql(&[missing, green, person]);
    let expected = [
        "todo:1",
        "todo:2",
        "todo:107",
        "todo:108",
        "todo:109",
        "decision:20",
        "decision:21",
    ];
    for extra in [&[][..], &["--no-github"][..]] {
        let page = e.cards(extra);
        let mut got: Vec<&str> = page["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["subject"].as_str().unwrap())
            .collect();
        got.sort_unstable();
        let mut want = expected.to_vec();
        want.sort_unstable();
        assert_eq!(
            got, want,
            "the store's open items are the person's cards: {page}"
        );
        assert_eq!(page["domain_items"], json!([]), "{page}");
    }
    let page = e.cards(&[]);
    let card = |s: &str| {
        page["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["subject"] == s)
            .unwrap()
            .clone()
    };
    for (id, n, head) in [(107, 7, HEAD_A), (108, 8, HEAD_A), (109, 9, HEAD_B)] {
        let m = card(&format!("todo:{id}"));
        assert_eq!(
            m["kind"], "merge",
            "every open merge todo is a Merge card: {m}"
        );
        assert_eq!(m["head"], head, "{m}");
        assert_eq!(m["url"], format!("https://github.com/o/r/pull/{n}"), "{m}");
        assert_eq!(m["merge"]["head"], head, "{m}");
        assert_eq!(
            m["actions"],
            json!(["merge", "done", "skip", "note"]),
            "{m}"
        );
        assert_eq!(
            m["override_ok"], false,
            "an unrecorded PR's class needs a person: {m}"
        );
    }
}

#[test]
fn a_todo_card_carries_size_due_and_notes_and_a_decision_kept_to_its_thread_says_so() {
    let e = Env::new();
    let note =
        json!({"when": "2026-12-10T01:00:00+00:00", "text": "waiting on keys", "via": "page"});
    e.edit(|st| {
        st.list_mut(Collection::Todos).extend([
            json!({"id": 1, "title": "Rotate keys", "since": "2026-12-10T00:00:00+00:00",
                "size": "15 min", "due": "2026-12-12", "notes": [note]}),
            json!({"id": 2, "title": "Bare", "since": "2026-12-10T00:00:00+00:00", "notes": []}),
        ]);
        st.list_mut(Collection::Decisions).extend([
            json!({"id": 20, "title": "Thread only", "since": "2026-12-10T00:00:00+00:00",
                "replies": ["yes", "no"], "page": false}),
            json!({"id": 21, "title": "On the page", "since": "2026-12-10T00:00:00+00:00", "page": true}),
        ]);
    });
    let page = e.cards(&["--no-github"]);
    let card = |s: &str| {
        page["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["subject"] == s)
            .unwrap()
            .clone()
    };
    let t = card("todo:1");
    assert_eq!(t["size"], "15 min", "{t}");
    assert_eq!(t["due"], "2026-12-12", "{t}");
    assert_eq!(t["notes"], json!([note]), "{t}");
    let bare = card("todo:2");
    for k in ["size", "due", "notes"] {
        assert!(bare.get(k).is_none(), "{k} only when set: {bare}");
    }
    assert_eq!(card("decision:20")["page"], false);
    assert!(card("decision:21").get("page").is_none());
}
