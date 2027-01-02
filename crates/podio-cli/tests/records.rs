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

use base64::Engine;
use serde_json::Value;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
[ "$1" = api ] || exit 2
echo "$2" >> "$d/calls"
if [ -e "$d/hold" ]; then
  : > "$d/started"
  i=0
  while [ ! -e "$d/release" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i+1)); done
fi
name=$(echo "$2" | sed 's|^repos/[^/]*/[^/]*/contents/||; s|/|_|g')
if [ -e "$d/$name.json" ]; then cat "$d/$name.json"; exit 0; fi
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
            "podio-records-test-{}-{}",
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
        Env { dir }
    }

    fn command(&self, actor: &str, args: &[&str]) -> Command {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
        c.args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("FAKE_GH_DIR", self.dir.join("gh"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_ACTOR", actor)
            .stdin(Stdio::null());
        c
    }

    fn run(&self, actor: &str, args: &[&str]) -> Output {
        self.command(actor, args).output().unwrap()
    }

    fn ok(&self, actor: &str, args: &[&str]) -> Value {
        let o = self.run(actor, args);
        assert!(o.status.success(), "{args:?}: {}", stderr(&o));
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn fails(&self, actor: &str, args: &[&str]) -> String {
        let o = self.run(actor, args);
        assert!(!o.status.success(), "{args:?} should fail");
        stderr(&o)
    }

    fn gh_file(&self, name: &str, text: &str) {
        let content = base64::engine::general_purpose::STANDARD.encode(text);
        fs::write(
            self.dir.join("gh").join(format!("{name}.json")),
            format!("{{\"content\": \"{content}\"}}"),
        )
        .unwrap();
    }

    fn gh_calls(&self) -> usize {
        fs::read_to_string(self.dir.join("gh/calls")).map_or(0, |t| t.lines().count())
    }

    fn security(&self, text: &str) {
        let dir = self.dir.join("home/.config/podio");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("security.json"), text).unwrap();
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

fn merge_arg(repo: &str) -> String {
    format!("https://github.com/{repo}/pull/7@{SHA}")
}

fn todo_with_merge(e: &Env, repo: &str) -> Output {
    e.run(
        "central",
        &["todo", "add", "Review", "--merge", &merge_arg(repo)],
    )
}

fn wait_for(path: &Path) {
    let start = Instant::now();
    while !path.exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_legacy_repo_config_is_read_only_when_named_in_the_environment() {
    let e = Env::new();
    e.gh_file("old_config.yml", "page:\n  merge: true\n");
    let refused = todo_with_merge(&e, "acme/web");
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("has no .podio/config.yml on its default branch"),
        "{}",
        stderr(&refused)
    );

    let mut c = e.command(
        "central",
        &["todo", "add", "Review", "--merge", &merge_arg("acme/web")],
    );
    c.env("PODIO_LEGACY_REPO_CONFIG", "other/none.yml::old/config.yml");
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
}

#[test]
fn the_primary_config_wins_over_a_legacy_one() {
    let e = Env::new();
    e.gh_file(".podio_config.yml", "page:\n  merge: false\n");
    e.gh_file("old_config.yml", "page:\n  merge: true\n");
    let mut c = e.command(
        "central",
        &["todo", "add", "Review", "--merge", &merge_arg("acme/web")],
    );
    c.env("PODIO_LEGACY_REPO_CONFIG", "old/config.yml");
    let o = c.output().unwrap();
    assert!(!o.status.success());
    assert!(stderr(&o).contains("doesn't set page.merge: true"));
}

#[test]
fn page_merge_reads_yaml_one_point_one_booleans() {
    for (word, enabled) in [
        ("yes", true),
        ("Yes", true),
        ("YES", true),
        ("on", true),
        ("On", true),
        ("True", true),
        ("TRUE", true),
        ("no", false),
        ("off", false),
        ("False", false),
        ("\"yes\"", false),
        ("'on'", false),
        ("y", false),
        ("yEs", false),
    ] {
        let e = Env::new();
        e.gh_file(".podio_config.yml", &format!("page:\n  merge: {word}\n"));
        let o = todo_with_merge(&e, "acme/web");
        assert_eq!(o.status.success(), enabled, "merge: {word}: {}", stderr(&o));
    }
    let e = Env::new();
    e.gh_file(".podio_config.yml", "page: {merge: on, merge_via: queue}\n");
    assert!(todo_with_merge(&e, "acme/web").status.success());
}

#[test]
fn no_write_transaction_is_open_while_gh_runs() {
    let e = Env::new();
    e.gh_file(".podio_config.yml", "page:\n  merge: true\n");
    fs::write(e.dir.join("gh/hold"), "").unwrap();
    let mut slow = e
        .command(
            "central",
            &["todo", "add", "Review", "--merge", &merge_arg("acme/web")],
        )
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&e.dir.join("gh/started"));
    let start = Instant::now();
    e.ok("central", &["todo", "add", "Other"]);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "a second writer waited on the first"
    );
    fs::write(e.dir.join("gh/release"), "").unwrap();
    assert!(slow.wait().unwrap().success());
    let todos = e.ok("central", &["todo", "list"]);
    assert_eq!(todos.as_array().unwrap().len(), 2);
}

#[test]
fn a_decision_reads_github_before_it_writes() {
    let e = Env::new();
    e.gh_file(".podio_config.yml", "page:\n  merge: true\n");
    fs::write(e.dir.join("gh/hold"), "").unwrap();
    let mut slow = e
        .command(
            "central",
            &[
                "decision",
                "add",
                "--title",
                "ok to merge acme/web#7 when green",
                "--what",
                "w",
                "--why",
                "y",
                "--recommend",
                "r",
                "--reply",
                "ok",
            ],
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for(&e.dir.join("gh/started"));
    let start = Instant::now();
    e.ok("central", &["todo", "add", "Other"]);
    assert!(start.elapsed() < Duration::from_secs(3));
    fs::write(e.dir.join("gh/release"), "").unwrap();
    assert!(!slow.wait().unwrap().success());
}

#[test]
fn a_decision_can_pre_approve_a_merge_only_by_the_fixed_security_file() {
    let args = [
        "decision",
        "add",
        "--title",
        "ok to merge acme/web#7 when green",
        "--what",
        "w",
        "--why",
        "y",
        "--recommend",
        "r",
        "--reply",
        "ok",
    ];
    let e = Env::new();
    e.gh_file(".podio_config.yml", "page:\n  merge: true\n");
    assert!(e
        .fails("central", &args)
        .contains("can't pre-approve a merge"));

    let allow = e.dir.join("allow.json");
    fs::write(&allow, r#"{"machine": {"decision_merge_asks": "allow"}}"#).unwrap();
    let mut c = e.command("central", &args);
    c.env("PODIO_SECURITY_FILE", &allow);
    let o = c.output().unwrap();
    assert!(!o.status.success(), "the environment must not loosen it");

    e.security("not json");
    assert!(!e.run("central", &args).status.success());

    e.security(r#"{"scopes": {"t": {"decision_merge_asks": "allow"}}}"#);
    e.ok("central", &args);

    e.security(r#"{"machine": {"decision_merge_asks": "allow"}, "scopes": {"t": {"decision_merge_asks": "refuse"}}}"#);
    assert!(!e.run("central", &args).status.success());
}

#[test]
fn a_decision_that_does_not_ask_for_a_merge_never_calls_gh() {
    let e = Env::new();
    e.ok(
        "central",
        &[
            "decision",
            "add",
            "--title",
            "t",
            "--what",
            "w",
            "--why",
            "y",
            "--recommend",
            "r",
            "--reply",
            "ok",
        ],
    );
    assert_eq!(e.gh_calls(), 0);
}

fn setup_pr(e: &Env) -> &'static str {
    let url = "https://github.com/acme/web/pull/9";
    e.ok("central", &["thread", "add", "billing", "--tier", "domain"]);
    e.ok(
        "central",
        &["pr", "add", url, "--class", "infra", "--no-person"],
    );
    url
}

#[test]
fn a_domain_taking_an_ownerless_pr_cannot_change_its_class() {
    let e = Env::new();
    let url = setup_pr(&e);
    let who = "domain/billing";
    for extra in [
        &["--class", "code"][..],
        &["--no-person"],
        &["--class", "infra"],
    ] {
        let mut args = vec!["pr", "add", url];
        args.extend(extra);
        let msg = e.fails(who, &args);
        assert!(msg.contains("may take over a PR nobody owns"), "{msg}");
    }
    let changing = r#"{"risk": {"class": "code", "needs_person": true}}"#;
    let mut c = e.command(who, &["pr", "add", url, "--garita", "-"]);
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), changing.as_bytes()).unwrap();
    let o = child.wait_with_output().unwrap();
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("would change its class"),
        "{}",
        stderr(&o)
    );

    let pr = e.ok(who, &["pr", "add", url]);
    assert_eq!(pr["domain"], "billing");
    assert_eq!(pr["class"], "infra");
    assert_eq!(pr["needs_person"], false);
}

#[test]
fn a_domain_taking_an_ownerless_pr_may_report_the_same_verdict() {
    let e = Env::new();
    let url = setup_pr(&e);
    let same = r#"{"risk": {"class": "infra", "needs_person": false, "source": "config"}}"#;
    let mut c = e.command("domain/billing", &["pr", "add", url, "--garita", "-"]);
    c.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = c.spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), same.as_bytes()).unwrap();
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success());
    let pr: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(pr["domain"], "billing");
    assert_eq!(pr["garita"]["source"], "recorded");
    assert_eq!(pr["class"], "infra");
}

#[test]
fn a_domains_class_for_a_new_pr_waits_for_garitas_answer() {
    let e = Env::new();
    e.ok("central", &["thread", "add", "billing", "--tier", "domain"]);
    let pr = e.ok(
        "domain/billing",
        &[
            "pr",
            "add",
            "https://github.com/acme/web/pull/3",
            "--class",
            "docs",
            "--no-person",
        ],
    );
    assert_eq!(pr["class"], "unknown");
    assert_eq!(pr["needs_person"], true);
    assert_eq!(pr["merged_by"], "user");
    assert!(pr["unjudged"].is_string(), "{pr}");
}

#[test]
fn a_domains_deploy_request_defaults_to_its_own_domain() {
    let e = Env::new();
    e.ok("central", &["thread", "add", "billing", "--tier", "domain"]);
    e.ok(
        "domain/billing",
        &[
            "deploy",
            "request",
            "--title",
            "ship",
            "--rollback",
            "revert",
        ],
    );
    let list = e.ok("central", &["deploy", "list"]);
    assert_eq!(list[0]["domain"], "billing");
    let by_central = e.ok(
        "central",
        &["deploy", "request", "--title", "x", "--rollback", "r"],
    );
    assert!(by_central["id"].is_number());
    assert!(e.ok("central", &["deploy", "list"])[1]["domain"].is_null());
}

#[test]
fn parked_until_without_an_offset_is_local_time() {
    let e = Env::new();
    e.ok("central", &["thread", "add", "a", "--tier", "domain"]);
    let set = |value: &str| {
        let mut c = e.command(
            "central",
            &["thread", "set", "a", &format!("parked_until={value}")],
        );
        c.env("TZ", "XXX-2");
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
        let t: Value = serde_json::from_slice(&o.stdout).unwrap();
        t["parked_until"].as_str().unwrap().to_string()
    };
    assert_eq!(set("2026-12-09T09:00"), "2026-12-09T09:00:00+02:00");
    assert_eq!(set("2026-12-09"), "2026-12-09T23:59:59+02:00");
    assert_eq!(set("2026-12-09T09:00:00Z"), "2026-12-09T11:00:00+02:00");
    assert_eq!(
        set("2026-12-09T09:00:00-05:00"),
        "2026-12-09T16:00:00+02:00"
    );
}

#[test]
fn times_with_whitespace_or_a_day_long_offset_are_refused() {
    let e = Env::new();
    for due in [
        " 2026-12-20",
        "2026-12-20 ",
        "2026-12-20T10:00:00+24:00",
        "2026-12-20T10:00:00-23:60",
    ] {
        let msg = e.fails("central", &["todo", "add", "t", "--due", due]);
        assert!(msg.contains("invalid isoformat string"), "{due}: {msg}");
    }
    e.ok(
        "central",
        &["todo", "add", "t", "--due", "2026-12-20T10:00:00+23:59"],
    );
}

#[test]
fn deploy_and_host_actors_are_named_as_unsupported() {
    let e = Env::new();
    for actor in ["deploy/ship", "host/box"] {
        let msg = e.fails(actor, &["thread", "list"]);
        assert!(
            msg.contains("doesn't support deploy/ or host/ actors"),
            "{msg}"
        );
    }
    let msg = e.fails("nonsense", &["thread", "list"]);
    assert!(msg.contains("central, or <tier>/<name>"));
}

#[test]
fn unskip_reopens_a_skipped_todo_with_one_update_event() {
    let e = Env::new();
    let id = e.ok("central", &["todo", "add", "Rotate keys"])["id"].clone();
    let id = id.to_string();
    e.ok("central", &["todo", "skip", &id, "later"]);
    let skipped = e.ok("central", &["todo", "list", "--all"]);
    assert_eq!(skipped[0]["skipped"], "later");
    assert!(e
        .ok("central", &["todo", "list"])
        .as_array()
        .unwrap()
        .is_empty());

    let out = e.ok("central", &["todo", "unskip", &id]);
    assert_eq!(out["unskipped"], true);
    let open = e.ok("central", &["todo", "list"]);
    let todo = &open[0];
    for k in [
        "skipped_at",
        "skipped_via",
        "skipped",
        "skipped_by",
        "skipped_auth",
    ] {
        assert!(todo.get(k).is_none(), "{k} left behind: {todo}");
    }

    let log = e.ok("central", &["log", "--json", "--limit", "20"]);
    let unsets: Vec<&Value> = log
        .as_array()
        .unwrap()
        .iter()
        .filter(|ev| ev["kind"] == "todo.update" && ev["payload"]["unset"].is_array())
        .collect();
    assert_eq!(unsets.len(), 1, "{log}");
    let unset = unsets[0]["payload"]["unset"].as_array().unwrap();
    for k in ["skipped_at", "skipped_via", "skipped"] {
        assert!(unset.iter().any(|u| u == k), "{k} not in {unset:?}");
    }
}

#[test]
fn unskip_refuses_a_todo_that_is_not_skipped() {
    let e = Env::new();
    let id = e.ok("central", &["todo", "add", "Rotate keys"])["id"].to_string();
    let msg = e.fails("central", &["todo", "unskip", &id]);
    assert!(msg.contains("not skipped"), "{msg}");
    e.ok("central", &["todo", "done", &id]);
    let msg = e.fails("central", &["todo", "unskip", &id]);
    assert!(msg.contains("not skipped"), "{msg}");
}

#[test]
fn a_domain_unskips_only_its_own_todo() {
    let e = Env::new();
    let own = e.ok("domain/web", &["todo", "add", "Mine"])["id"].to_string();
    let central = e.ok("central", &["todo", "add", "Central's"])["id"].to_string();
    e.ok("central", &["todo", "skip", &central]);
    e.ok("domain/web", &["todo", "skip", &own]);
    let msg = e.fails("domain/web", &["todo", "unskip", &central]);
    assert!(msg.contains("belongs to central"), "{msg}");
    e.ok("domain/web", &["todo", "unskip", &own]);
}

#[test]
fn the_handing_domain_holds_and_orders_a_pr_the_pr_domain_clears() {
    let e = Env::new();
    let url = "https://github.com/acme/web/pull/41";
    for d in ["web", "prs", "api"] {
        e.ok("central", &["thread", "add", d, "--tier", "domain"]);
    }
    e.ok("central", &["config", "set", "pr_owners", "*=prs"]);
    e.ok("domain/web", &["pr", "add", url, "--class", "code"]);
    e.ok("domain/web", &["pr", "add", url, "--domain", "prs"]);
    e.ok(
        "central",
        &[
            "pr",
            "add",
            "https://github.com/acme/api/pull/41",
            "--class",
            "code",
        ],
    );
    assert!(e
        .fails("domain/web", &["pr", "hold", "41", "--until-pr", "39"])
        .contains("several tracked PRs are #41"));

    let pr = e.ok(
        "domain/web",
        &[
            "pr",
            "hold",
            url,
            "--until-pr",
            "#39",
            "--reason",
            "schema",
            "--message",
            "7",
        ],
    );
    assert_eq!(pr["hold"]["until_pr"], 39, "{pr}");
    assert_eq!(pr["hold"]["by"], "domain/web", "{pr}");
    assert_eq!(pr["domain"], "prs", "{pr}");
    let pr = e.ok("domain/web", &["pr", "after", url, "39", "40", "39"]);
    assert_eq!(pr["after"], serde_json::json!([39, 40]), "{pr}");

    for (who, args) in [
        ("domain/api", &["pr", "hold", url, "--clear"][..]),
        ("domain/prs", &["pr", "hold", url, "--until-pr", "38"]),
        ("domain/prs", &["pr", "after", url, "38"]),
    ] {
        e.fails(who, args);
    }
    assert!(e
        .fails(
            "domain/web",
            &["pr", "after", url, "https://github.com/acme/api/pull/3"]
        )
        .contains("a hold or order names a PR in acme/web"));
    assert!(e
        .fails("domain/web", &["pr", "after", url, "41"])
        .contains("can't wait on itself"));
    e.fails("domain/web", &["pr", "hold", url]);
    e.fails("domain/web", &["pr", "hold", url, "--until", "soon"]);

    let pr = e.ok(
        "domain/prs",
        &["pr", "hold", url, "--clear", "--message", "8"],
    );
    assert!(pr.get("hold").is_none(), "{pr}");
    let pr = e.ok("domain/prs", &["pr", "after", url, "--clear"]);
    assert!(pr.get("after").is_none(), "{pr}");
    let pr = e.ok(
        "central",
        &["pr", "hold", url, "--until", "2027-01-02T03:04:05Z"],
    );
    assert_eq!(pr["hold"]["until"], "2027-01-02T03:04:05+00:00", "{pr}");

    let store = podio_state::Store::open(e.dir.join("state/t/state.db"), "t").unwrap();
    let holds = store.events(Some("pr.hold"), 0).unwrap();
    let who: Vec<(&str, &Value)> = holds
        .iter()
        .map(|ev| (ev.actor.as_str(), &ev.payload["message"]))
        .collect();
    assert_eq!(
        who,
        [
            ("domain/web", &serde_json::json!(7)),
            ("domain/prs", &serde_json::json!(8)),
            ("central", &Value::Null)
        ]
    );
    assert_eq!(store.events(Some("pr.after"), 0).unwrap().len(), 2);
}

#[test]
fn log_limit_and_filters_apply_in_the_query_to_the_newest_rows() {
    let e = Env::new();
    for i in 0..8 {
        e.ok("central", &["todo", "add", &format!("Item {i}")]);
    }
    e.ok("central", &["todo", "skip", "1", "later"]);
    let ids = |v: &Value| -> Vec<i64> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|ev| ev["id"].as_i64().unwrap())
            .collect()
    };
    let all = ids(&e.ok("central", &["log", "--json", "--limit", "-1"]));
    assert!(all.len() > 9);
    assert!(all.windows(2).all(|w| w[0] < w[1]));

    let tail = ids(&e.ok("central", &["log", "--json", "--limit", "3"]));
    assert_eq!(tail, all[all.len() - 3..]);
    assert!(ids(&e.ok("central", &["log", "--json", "--limit", "0"])).is_empty());

    let adds = e.ok(
        "central",
        &["log", "--json", "--kind", "todo.add", "--limit", "3"],
    );
    let adds = adds.as_array().unwrap();
    assert_eq!(adds.len(), 3);
    assert!(adds.iter().all(|ev| ev["kind"] == "todo.add"));

    let by = e.ok(
        "central",
        &["log", "--json", "--actor", "central", "--limit", "2"],
    );
    assert_eq!(ids(&by), all[all.len() - 2..]);

    let since = all[all.len() - 4].to_string();
    let after = ids(&e.ok(
        "central",
        &["log", "--json", "--since", &since, "--limit", "2"],
    ));
    assert_eq!(after, all[all.len() - 2..]);

    let until = all[all.len() - 2].to_string();
    let between = ids(&e.ok(
        "central",
        &["log", "--json", "--since", &since, "--until", &until],
    ));
    assert_eq!(between, all[all.len() - 3..all.len() - 2]);
}

fn add_event(e: &Env, ts: &str, payload: &str) {
    rusqlite::Connection::open(e.dir.join("state/t/state.db"))
        .unwrap()
        .execute(
            "INSERT INTO events (ts, actor, kind, key, payload) VALUES (?, 'central', 'x.y', NULL, ?)",
            [ts, payload],
        )
        .unwrap();
}

#[test]
fn log_reads_a_span_of_time_in_any_offset() {
    let e = Env::new();
    e.ok("central", &["todo", "add", "Item"]);
    for h in ["09", "10", "11", "12"] {
        add_event(&e, &format!("2026-01-02T{h}:00:00+00:00"), "{}");
    }
    for (since, until) in [
        ("2026-01-02T10:00:00+00:00", "2026-01-02T12:00:00+00:00"),
        ("2026-01-02T10:00:00Z", "2026-01-02T12:00:00Z"),
        ("2026-01-02T12:00:00+02:00", "2026-01-02T14:00:00+02:00"),
    ] {
        let got = e.ok(
            "central",
            &["log", "--json", "--since", since, "--until", until],
        );
        let hours: Vec<&str> = got
            .as_array()
            .unwrap()
            .iter()
            .map(|ev| &ev["ts"].as_str().unwrap()[11..13])
            .collect();
        assert_eq!(hours, ["10", "11"], "{since} to {until}");
    }
    let day = e.ok("central", &["log", "--json", "--until", "2026-01-03"]);
    assert_eq!(day.as_array().unwrap().len(), 4);
    assert!(e
        .fails("central", &["log", "--until", "soon"])
        .contains("invalid isoformat string: 'soon'"));
}

#[test]
fn log_prints_each_row_before_it_reads_the_next() {
    let e = Env::new();
    e.ok("central", &["todo", "add", "Item"]);
    add_event(&e, "2026-01-02T10:00:00+00:00", "{\"n\": 1}");
    add_event(&e, "2026-01-02T11:00:00+00:00", "not json");
    for args in [&["log"][..], &["log", "--json"]] {
        let o = e.run("central", args);
        assert!(!o.status.success());
        let got = String::from_utf8(o.stdout).unwrap();
        assert!(got.contains("{\"n\": 1}"), "{args:?}: {got}");
    }
}
