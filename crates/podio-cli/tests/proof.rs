#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use serde_json::{json, Value};

const REPO: &str = "acme/widget";
const URL: &str = "https://github.com/acme/widget";

const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
[ "$1 $2" = "pr view" ] && { cat "$d/view"; exit 0; }
[ "$1" = api ] || exit 2
name=$(echo "$2" | sed 's|^repos/[^/]*/[^/]*/contents/||; s|/|_|g')
if [ -e "$d/$name.json" ]; then cat "$d/$name.json"; exit 0; fi
echo "gh: Not Found (HTTP 404)" >&2
exit 1
"#;

/// A scope store, a fake gh, a bare origin, and a checkout of it under `~/code` whose origin
/// reads as the GitHub repo but fetches from the bare one.
struct Env {
    dir: PathBuf,
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-proof-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["bin", "gh", "home/code/widget", "state", "origin.git"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let gh = dir.join("bin/gh");
        fs::write(&gh, FAKE_GH).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        let e = Env { dir };
        git_in(
            &e.dir.join("origin.git"),
            &["init", "-q", "--bare", "-b", "main"],
        );
        let w = e.work();
        git_in(&w, &["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.email", "test@example.com"),
            ("user.name", "test"),
            ("commit.gpgsign", "false"),
        ] {
            git_in(&w, &["config", k, v]);
        }
        git_in(&w, &["remote", "add", "origin", URL]);
        let bare = e.dir.join("origin.git");
        git_in(
            &w,
            &["config", &format!("url.{}.insteadOf", bare.display()), URL],
        );
        e.write(".gitignore", "*.flag\n");
        e.write("tracked.txt", "one\n");
        e.commit("first");
        git_in(&w, &["push", "-q", "origin", "main"]);
        git_in(&w, &["remote", "set-head", "origin", "main"]);
        e
    }

    fn work(&self) -> PathBuf {
        self.dir.join("home/code/widget")
    }

    fn write(&self, rel: &str, text: &str) {
        fs::write(self.work().join(rel), text).unwrap();
    }

    fn commit(&self, message: &str) -> String {
        git_in(&self.work(), &["add", "-A"]);
        git_in(&self.work(), &["commit", "-q", "-m", message]);
        git_in(&self.work(), &["rev-parse", "HEAD"])
    }

    fn config(&self, yaml: &str) {
        let content = base64::engine::general_purpose::STANDARD.encode(yaml);
        fs::write(
            self.dir.join("gh/.podio_config.yml.json"),
            format!("{{\"content\": \"{content}\"}}"),
        )
        .unwrap();
    }

    fn command(&self, actor: &str, args: &[&str]) -> Command {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
        c.args(args)
            .current_dir(self.work())
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("TMPDIR", &self.dir)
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

    fn with_stdin(&self, actor: &str, args: &[&str], stdin: &str) -> Output {
        use std::io::Write;
        let mut child = self
            .command(actor, args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// Proves `command` as `domain/web`, returning the receipt id.
    fn prove(&self, command: &[&str]) -> String {
        let mut args = vec!["prove", "--"];
        args.extend_from_slice(command);
        let o = self.run("domain/web", &args);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let line = String::from_utf8_lossy(&o.stdout);
        let v: Value = serde_json::from_str(line.lines().last().unwrap()).unwrap();
        v["receipt"].as_str().unwrap().to_string()
    }

    fn events(&self, kind: &str) -> Vec<Value> {
        let o = self.run("central", &["log", "--json", "--kind", kind]);
        assert!(o.status.success(), "{}", stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        v.as_array().cloned().unwrap_or_default()
    }

    /// Pushes the checkout's HEAD as PR 7's head and returns `--pr`'s value for it.
    fn pr(&self) -> String {
        let head = git_in(&self.work(), &["rev-parse", "HEAD"]);
        git_in(
            &self.work(),
            &[
                "push",
                "-q",
                "-f",
                "origin",
                &format!("{head}:refs/pull/7/head"),
            ],
        );
        fs::write(
            self.dir.join("gh/repos_acme_widget_pulls_7.json"),
            json!({"number": 7, "head": {"sha": head}}).to_string(),
        )
        .unwrap();
        let view = json!({"headRefOid": head}).to_string();
        fs::write(self.dir.join("gh/view"), view).unwrap();
        format!("{URL}/pull/7@{head}")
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

fn json_out(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)))
}

#[test]
fn prove_records_the_receipt_and_proof_shows_it() {
    let e = Env::new();
    let o = e.run("domain/web", &["prove", "sh", "-c", "echo hi"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let stdout = String::from_utf8_lossy(&o.stdout);
    let line = stdout.lines().last().unwrap();
    let tree = git_in(&e.work(), &["rev-parse", "HEAD^{tree}"]);
    let v: Value = serde_json::from_str(line).unwrap();
    let id = v["receipt"].as_str().unwrap();
    assert_eq!(
        line,
        format!(r#"{{"receipt": "{id}", "exit_code": 0, "tree": "{tree}"}}"#)
    );
    let shown = json_out(&e.run("task/x", &["proof", id]));
    assert_eq!(shown["by"], "domain/web");
    assert_eq!(shown["receipt"]["id"], id);
    assert_eq!(shown["receipt"]["repo"], REPO);
    assert_eq!(
        shown["receipt"].as_object().unwrap().keys().next().unwrap(),
        "id"
    );
    let missing = format!("sha256:{}", "0".repeat(64));
    assert_eq!(
        stderr(&e.run("central", &["proof", &missing])),
        format!("podio: no receipt {missing} in scope t\n")
    );
    assert!(stderr(&e.run("central", &["proof", "nope"])).contains("expected a receipt id"));
}

#[test]
fn prove_exits_with_the_command_and_refuses_a_changed_tree() {
    let e = Env::new();
    let o = e.run("domain/web", &["prove", "--", "sh", "-c", "exit 3"]);
    assert_eq!(o.status.code(), Some(3));
    let o = e.run(
        "domain/web",
        &["prove", "--", "sh", "-c", "echo x > new.txt"],
    );
    assert_eq!(o.status.code(), Some(3));
    assert!(
        stderr(&o).starts_with("podio: prove: the command changed files in the checkout (new.txt)")
    );
    assert_eq!(e.events("proof.receipt").len(), 1);
    let o = e.run("domain/web", &["prove"]);
    assert_eq!(
        stderr(&o),
        "podio: prove: give the command after --, e.g. podio prove -- pnpm test\n"
    );
}

#[test]
fn proof_verifies_against_the_pr_head() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    let pr = e.pr();
    let o = e.run("central", &["proof", &id, "--pr", &pr]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!("{{\"receipt\": \"{id}\", \"verified\": true, \"problems\": []}}\n")
    );
    e.write("tracked.txt", "two\n");
    e.commit("second");
    let later = e.pr();
    let o = e.run("central", &["proof", &id, "--pr", &later]);
    assert_eq!(o.status.code(), Some(1));
    let v = json_out(&o);
    assert!(
        v["problems"][0]
            .as_str()
            .unwrap()
            .ends_with("they differ in tracked.txt"),
        "{v}"
    );
    let kinds: Vec<Value> = e
        .events("proof.")
        .iter()
        .map(|x| x["kind"].clone())
        .collect();
    assert_eq!(
        kinds,
        vec![
            json!("proof.receipt"),
            json!("proof.verified"),
            json!("proof.rejected")
        ]
    );
}

fn settlement(id: &str, pr: &str) -> String {
    let (url, head) = pr.rsplit_once('@').unwrap();
    json!({"settlement": 1, "task": "t-1", "agent": {"id": "task/x"}, "at": "2026-12-10T00:00:00Z",
        "outcome": "done", "summary": "did it", "pr": {"url": url, "head": head}, "receipts": [id]})
    .to_string()
}

#[test]
fn settle_verifies_and_lists_the_receipts_to_audit() {
    let e = Env::new();
    e.config("audit:\n  strategy: full\n");
    let id = e.prove(&["true"]);
    let pr = e.pr();
    let o = e.with_stdin("domain/web", &["settle", "-"], &settlement(&id, &pr));
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json_out(&o);
    assert_eq!(
        v,
        json!({"task": "t-1", "outcome": "done", "verified": true, "problems": {},
            "audit": [{"receipt": id, "strategy": "full", "why": "full: every receipt"}],
            "next": "Verified. Run `podio audit <id> --pr <url>@<head> --force` for each receipt under audit, then the PR flow."})
    );
    let ev = e.events("settlement");
    assert_eq!(ev[0]["key"], "t-1");
    let stale = format!("{}@{}", pr.rsplit_once('@').unwrap().0, "f".repeat(40));
    let o = e.with_stdin("domain/web", &["settle", "-"], &settlement(&id, &stale));
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(json_out(&o)["verified"], false);
    let o = e.with_stdin("task/x", &["settle", "-"], &settlement(&id, &pr));
    assert!(stderr(&o).contains("may run only `podio prove` and `podio proof`"));
    let o = e.with_stdin("domain/web", &["settle", "-"], "{\"settlement\": 2}");
    assert!(stderr(&o).starts_with("podio: settle: invalid settlement: settlement must be 1;"));
}

#[test]
fn audit_reruns_in_a_fresh_worktree_and_records_matches_and_mismatches() {
    let e = Env::new();
    e.config("audit:\n  strategy: full\n");
    let clean = e.prove(&["test", "-e", "tracked.txt"]);
    e.write("ok.flag", "");
    let flaky = e.prove(&["test", "-e", "ok.flag"]);
    let o = e.run("domain/web", &["audit", &clean]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let v = json_out(&o);
    assert_eq!(v["match"], true);
    assert_eq!(v["audited"], true);
    assert_eq!(v["strategy"], "full");
    assert_eq!(v["agent"], "domain/web");
    let o = e.run("domain/web", &["audit", &flaky]);
    assert_eq!(o.status.code(), Some(1));
    let v = json_out(&o);
    assert_eq!(
        (v["expected"].clone(), v["got"].clone()),
        (json!(0), json!(1))
    );
    assert!(v["next"].as_str().unwrap().starts_with("Mismatch"));
    let h = json_out(&e.run("central", &["audit-history", "domain/web"]));
    assert_eq!(h["clean_in_a_row"], 0);
    assert_eq!(h["audits"], 2);
    assert_eq!(h["last_mismatch"]["receipt"], flaky.as_str());
    let void = ["audit", &flaky, "--void", "no flag in a fresh tree"];
    let o = e.run("domain/web", &void);
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("only central voids an audit"),
        "{}",
        stderr(&o)
    );
    let o = e.run("central", &void);
    assert_eq!(json_out(&o)["voided"], true);
    let h = json_out(&e.run("central", &["audit-history", "domain/web"]));
    assert_eq!(
        (h["clean_in_a_row"].clone(), h["audits"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(h["last_mismatch"], Value::Null);
    let worktrees = git_in(&e.work(), &["worktree", "list"]);
    assert_eq!(worktrees.lines().count(), 1, "{worktrees}");
}

#[test]
fn audit_follows_the_strategy_and_its_configured_numbers() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    e.config("audit:\n  strategy: trust\n");
    let v = json_out(&e.run("domain/web", &["audit", &id]));
    assert_eq!(
        v,
        json!({"receipt": id, "audited": false, "strategy": "trust", "why": "trust: receipts and required checks only"})
    );
    assert_eq!(e.events("audit.skipped").len(), 1);
    e.config("audit:\n  strategy: adaptive\n  adaptive_after: 1\n  trusted_sample: 1\n");
    let v = json_out(&e.run("domain/web", &["audit", &id]));
    assert_eq!(
        v["why"],
        "adaptive: domain/web has 0 clean audits since its last mismatch (every job until 1)"
    );
    let v = json_out(&e.run("domain/web", &["audit", &id]));
    assert_eq!(v["why"], "adaptive: domain/web is trusted, 1 in 1");
    assert_eq!(v["audited"], true);
    e.config("audit:\n  strategy: nope\n");
    let v = json_out(&e.run("domain/web", &["audit", &id]));
    assert_eq!(
        v["why"],
        "full: every receipt; acme/widget's audit config is invalid; auditing every receipt until it's fixed"
    );
}

#[test]
fn audit_times_out_and_reports_a_failed_setup() {
    let e = Env::new();
    e.write("fast.flag", "");
    let slow = e.prove(&["sh", "-c", "test -e fast.flag || sleep 30"]);
    e.config("audit:\n  strategy: full\n  timeout: 1\n");
    let o = e.run("domain/web", &["audit", &slow]);
    assert_eq!(o.status.code(), Some(1));
    let v = json_out(&o);
    assert_eq!(v["got"], Value::Null);
    assert_eq!(v["output_tail"], "timed out after 1s");
    e.config("audit:\n  strategy: full\n  setup: echo broken; exit 3\n");
    let o = e.run("domain/web", &["audit", &slow]);
    assert_eq!(o.status.code(), Some(2));
    let v = json_out(&o);
    assert_eq!(v["setup_failed"], true);
    assert_eq!(v["output_tail"], "broken\n");
    assert_eq!(e.events("audit.setup_failed").len(), 1);
}

#[test]
fn no_write_transaction_is_held_while_commands_run() {
    let e = Env::new();
    e.config("audit:\n  strategy: full\n");
    let podio = env!("CARGO_BIN_EXE_podio");
    let id = e.prove(&["env", "PODIO_ACTOR=central", podio, "note", "from inside"]);
    let o = e.run("domain/web", &["audit", &id]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(json_out(&o)["match"], true);
}

#[test]
fn receipt_add_checks_and_records_once() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    let shown = json_out(&e.run("central", &["proof", &id]));
    let receipt = shown["receipt"].to_string();
    let o = e.with_stdin("task/x", &["receipt-add", "-"], &receipt);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!("{{\"receipt\": \"{id}\"}}\n")
    );
    assert_eq!(e.events("proof.receipt").len(), 1);
    let mut tampered = shown["receipt"].clone();
    tampered["exit_code"] = json!(1);
    let o = e.with_stdin("task/x", &["receipt-add", "-"], &tampered.to_string());
    assert_eq!(
        stderr(&o),
        "podio: receipt-add: its id doesn't match its contents\n"
    );
}

/// `receipt` under the id of `text`, its canonical form without `id`.
fn with_id(mut receipt: Value, text: &str) -> Value {
    use sha2::Digest;
    let hex: String = sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    receipt["id"] = json!(format!("sha256:{hex}"));
    receipt
}

#[test]
fn an_id_is_rfc_8785s_and_one_recorded_in_the_older_form_still_verifies() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    let base = e.events("proof.receipt")[0]["payload"]["receipt"].clone();
    assert_eq!(base["id"], id);
    let (emoji, private) = ("\u{1f600}", "\u{e000}");
    let made = |ms: Value, first: &str, second: &str| {
        let mut r = base.clone();
        r["duration_ms"] = ms;
        r["runner"] = json!({first: 1, second: 2});
        let mut body = r.as_object().unwrap().clone();
        body.shift_remove("id");
        let sorted: std::collections::BTreeMap<_, _> = body.into_iter().collect();
        // Its own keys are ASCII, where every order is the same, and `runner` stays as made.
        let text = serde_json::to_string(&sorted).unwrap();
        with_id(r, &text)
    };
    let add = |r: &Value| e.with_stdin("task/x", &["receipt-add", "-"], &r.to_string());

    let canonical = made(json!(5), emoji, private);
    let o = add(&canonical);
    assert!(o.status.success(), "{}", stderr(&o));
    for (old, why) in [
        (
            made(json!(5), private, emoji),
            "its id doesn't match its contents",
        ),
        (made(json!(1.5), "a", "b"), "its numbers must be integers"),
    ] {
        let o = add(&old);
        assert!(stderr(&o).contains(why), "{}", stderr(&o));
        podio_state::Store::open(e.dir.join("state/t/state.db"), "t")
            .unwrap()
            .append_event(
                &podio_state::Actor::Central,
                "proof.receipt",
                old["id"].as_str(),
                &json!({"receipt": old}),
            )
            .unwrap();
        let o = e.run(
            "central",
            &["proof", old["id"].as_str().unwrap(), "--pr", &e.pr()],
        );
        assert!(o.status.success(), "{}", stderr(&o));
    }
}

#[test]
fn proof_refuses_a_commit_that_isnt_the_pr_head() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    let old = e.pr();
    e.write("tracked.txt", "two\n");
    let head = e.commit("second");
    e.pr();
    let o = e.run("central", &["proof", &id, "--pr", &old]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    let v = json_out(&o);
    assert_eq!(
        v["problems"][0],
        format!(
            "{} isn't the head of {URL}/pull/7, which is {}: verify against the current head",
            &old.rsplit_once('@').unwrap().1[..12],
            &head[..12]
        ),
        "{v}"
    );
}

fn signed_receipt() -> Value {
    let e = Env::new();
    let key = e.dir.join("key");
    fs::write(&key, [7u8; 32]).unwrap();
    let o = e.run(
        "domain/web",
        &["prove", "--key", key.to_str().unwrap(), "--", "true"],
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let line = String::from_utf8_lossy(&o.stdout);
    let id: Value = serde_json::from_str(line.lines().last().unwrap()).unwrap();
    let shown = json_out(&e.run("central", &["proof", id["receipt"].as_str().unwrap()]));
    assert!(shown["receipt"]["signature"].is_object(), "{shown}");
    shown["receipt"].clone()
}

#[test]
fn receipt_add_checks_signatures_and_takes_a_signed_copy_after_an_unsigned_one() {
    let signed = signed_receipt();
    let id = signed["id"].as_str().unwrap();
    let e = Env::new();
    let mut forged = signed.clone();
    let sig = forged["signature"]["sig"].as_str().unwrap();
    let flipped = if sig.starts_with('A') { "B" } else { "A" };
    forged["signature"]["sig"] = format!("{flipped}{}", &sig[1..]).into();
    let o = e.with_stdin("task/x", &["receipt-add", "-"], &forged.to_string());
    assert_eq!(
        stderr(&o),
        "podio: receipt-add: its signature doesn't verify\n"
    );
    let mut unsigned = signed.clone();
    unsigned.as_object_mut().unwrap().remove("signature");
    for (actor, copy) in [
        ("task/x", &unsigned),
        ("task/y", &unsigned),
        ("domain/x", &signed),
        ("task/x", &signed),
        ("task/y", &unsigned),
    ] {
        let o = e.with_stdin(actor, &["receipt-add", "-"], &copy.to_string());
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        if e.events("proof.receipt").len() == 1 {
            let o = e.with_stdin("task/y", &["receipt-add", "-"], &signed.to_string());
            assert!(stderr(&o).contains("task/x recorded it"), "{}", stderr(&o));
        }
    }
    let events = e.events("proof.receipt");
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["actor"], "domain/x", "{events:?}");
    let shown = json_out(&e.run("central", &["proof", id]));
    assert_eq!(shown["receipt"]["signature"], signed["signature"]);
    assert_eq!(shown["by"], "task/x");
}

#[test]
fn settle_reports_a_gh_failure_without_rejecting_receipts() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    let pr = e.pr();
    fs::remove_file(e.dir.join("gh/repos_acme_widget_pulls_7.json")).unwrap();
    let o = e.with_stdin("domain/web", &["settle", "-"], &settlement(&id, &pr));
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
    assert!(
        stderr(&o).starts_with(
            "podio: settle: can't read https://github.com/acme/widget/pull/7's head from GitHub, so nothing was verified"
        ),
        "{}",
        stderr(&o)
    );
    assert!(o.stdout.is_empty(), "no settlement result");
    assert!(e.events("proof.rejected").is_empty(), "nothing rejected");
    assert!(e.events("settlement").is_empty(), "nothing settled");
}

#[test]
fn an_ignored_hangup_stays_ignored_during_an_audit() {
    use std::time::{Duration, Instant};
    let e = Env::new();
    e.config("audit:\n  strategy: full\n");
    e.write("fast.flag", "");
    let pid_file = e.dir.join("pid");
    let go = e.dir.join("go");
    let script = format!(
        "test -e fast.flag || {{ echo $$ > {}; while [ ! -e {} ]; do sleep 0.05; done; }}",
        pid_file.display(),
        go.display()
    );
    let id = e.prove(&["sh", "-c", &script]);
    let podio = env!("CARGO_BIN_EXE_podio");
    let base = e.command("domain/web", &[]);
    let mut child = Command::new("sh")
        .args(["-c", "trap '' HUP; exec \"$0\" audit \"$1\"", podio, &id])
        .env_clear()
        .envs(base.get_envs().filter_map(|(k, v)| v.map(|v| (k, v))))
        .current_dir(e.work())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while !pid_file.exists() {
        assert!(
            started.elapsed().as_secs() < 20,
            "the audited command never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let sent = Command::new("kill")
        .args(["-HUP", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success(), "kill failed");
    std::thread::sleep(Duration::from_millis(200));
    fs::write(&go, "").unwrap();
    let mut out = String::new();
    std::io::Read::read_to_string(child.stdout.as_mut().unwrap(), &mut out).unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0), "{status:?} {out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["match"], true, "{v}");
}

#[test]
fn a_signal_takes_down_the_audited_command_and_its_worktree() {
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};
    let e = Env::new();
    e.config("audit:\n  strategy: full\n");
    e.write("fast.flag", "");
    let pid_file = e.dir.join("pid");
    let script = format!(
        "test -e fast.flag || {{ echo $$ > {}; sleep 30; }}",
        pid_file.display()
    );
    let id = e.prove(&["sh", "-c", &script]);
    let mut podio = e
        .command("domain/web", &["audit", &id])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let pid = loop {
        if let Some(p) = fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            break p;
        }
        assert!(
            started.elapsed().as_secs() < 20,
            "the audited command never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let sent = Command::new("kill")
        .args(["-TERM", &podio.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success(), "kill failed");
    let status = podio.wait().unwrap();
    assert_eq!(status.signal(), Some(15), "{status:?}");
    let gone = || {
        Command::new("kill")
            .args(["-0", "--", &format!("-{pid}")])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| !s.success())
    };
    let started = Instant::now();
    while !gone() && started.elapsed().as_secs() < 5 {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(gone(), "the command's process group is still running");
    let left: Vec<_> = fs::read_dir(&e.dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|d| d.file_name().to_string_lossy().starts_with("orch-audit-"))
        .collect();
    assert!(left.is_empty(), "worktree folder left: {left:?}");
    let list = git_in(&e.work(), &["worktree", "list", "--porcelain"]);
    assert_eq!(list.matches("worktree ").count(), 1, "{list}");
}

fn example(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/settlement/valid")
        .join(name);
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// examples/settlement/valid/done.json, pointed at this checkout's head and citing `id`.
fn done_at(e: &Env, id: &str) -> (String, String) {
    let head = git_in(&e.work(), &["rev-parse", "HEAD"]);
    let mut s = example("done.json");
    s["pr"] = json!({"url": format!("{URL}/pull/7"), "head": head});
    s["receipts"] = json!([id]);
    let path = e.dir.join("done.json");
    fs::write(&path, s.to_string()).unwrap();
    (path.display().to_string(), format!("{REPO}@{head}"))
}

fn reason(o: &Output) -> String {
    json_out(o)["next_action_reason"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn settle_at_head_reports_verified_in_one_line_and_shows_the_record() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    let (file, pr) = done_at(&e, &id);
    let o = e.run("domain/web", &["settle", &file, "--pr", &pr]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 1);
    let v = json_out(&o);
    let rid = v["receipt"].as_str().unwrap().to_string();
    assert!(rid.starts_with("r_") && rid.len() == 66, "{rid}");
    assert_eq!(
        v,
        json!({"status": "verified", "receipt": rid, "next_action": null,
            "next_action_reason": null, "next_action_inputs": []})
    );

    let o = e.run("domain/web", &["receipt", "show", &rid]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let record = json_out(&o);
    assert_eq!(record["id"], rid);
    assert_eq!(record["status"], "verified");
    assert_eq!(record["executor"]["id"], "domain/api/steward-3");
    assert_eq!(record["head"], pr.rsplit_once('@').unwrap().1);
    let step = &record["steps"][1];
    assert_eq!(step["receipt"], id);
    assert_eq!(step["evidence"]["exit_code"], 0);
    assert_eq!(step["evidence"]["command"], json!(["true"]));
    assert_eq!(step["evidence"]["tree"], record["tree"]);
    assert!(record.get("audit").is_none());
    assert_eq!(
        podio_contracts::settlement::record_id(&record).unwrap(),
        rid,
        "the id is the record's content id"
    );

    let o = e.run("domain/web", &["settle", &file, "--pr", &pr, "--full"]);
    assert_eq!(json_out(&o), record);
    assert_eq!(
        e.events("settlement.record").len(),
        1,
        "settling twice keeps one record"
    );

    let o = e.run("domain/web", &["receipt", "show", "r_nope"]);
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn settle_at_head_fails_a_tampered_receipt_a_missing_one_and_another_head() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    let (file, pr) = done_at(&e, &id);
    let o = e.run("domain/web", &["proof", &id]);
    let mut tampered = json_out(&o)["receipt"].clone();
    tampered["command"] = json!(["false"]);
    let forged = e.dir.join("forged.json");
    fs::write(&forged, tampered.to_string()).unwrap();
    let o = e.run(
        "domain/web",
        &[
            "settle",
            &file,
            "--pr",
            &pr,
            "--receipt",
            forged.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    let v = json_out(&o);
    let rid = v["receipt"].as_str().unwrap();
    assert_eq!(v["status"], "failed");
    assert_eq!(v["next_action"], format!("podio receipt show {rid}"));
    assert_eq!(v["next_action_inputs"], json!([]));
    let why = reason(&o);
    assert!(
        why.starts_with("receipt sha256:") && why.contains("hash to"),
        "{why}"
    );

    let (file, pr) = done_at(&e, &format!("sha256:{}", "0".repeat(64)));
    let o = e.run("domain/web", &["settle", &file, "--pr", &pr]);
    assert_eq!(o.status.code(), Some(1));
    assert!(reason(&o).contains("no receipt"), "{}", reason(&o));

    let (file, _) = done_at(&e, &id);
    let other = format!("{REPO}@{}", "f".repeat(40));
    let o = e.run("domain/web", &["settle", &file, "--pr", &other]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        reason(&o).starts_with("pr: the settlement names head"),
        "{}",
        reason(&o)
    );
}

#[test]
fn settle_at_head_passes_partial_and_blocked_through() {
    let e = Env::new();
    let head = git_in(&e.work(), &["rev-parse", "HEAD"]);
    let pr = format!("{REPO}@{head}");
    for (name, status, code, why) in [
        (
            "partial.json",
            "partial",
            3,
            "Bids share a middleware another domain owns.",
        ),
        (
            "blocked.json",
            "blocked",
            4,
            "needs access: Read access to the staging database from devbox.",
        ),
    ] {
        let mut s = example(name);
        if s.get("pr").is_some() {
            s["pr"] = json!({"url": format!("{URL}/pull/7"), "head": head});
        }
        let path = e.dir.join(name);
        fs::write(&path, s.to_string()).unwrap();
        let o = e.run(
            "domain/web",
            &["settle", path.to_str().unwrap(), "--pr", &pr],
        );
        assert_eq!(o.status.code(), Some(code), "{name}: {}", stderr(&o));
        let v = json_out(&o);
        assert_eq!(v["status"], status);
        assert_eq!(v["next_action_reason"], why);
        let rid = v["receipt"].as_str().unwrap();
        let o = e.run("domain/web", &["receipt", "show", rid]);
        assert_eq!(json_out(&o)["status"], status);
    }
}

#[test]
fn a_subagent_only_scope_settles_by_receipts_as_before() {
    let e = Env::new();
    let id = e.prove(&["true"]);
    let (file, pr) = done_at(&e, &id);
    let before = json_out(&e.run("domain/web", &["settle", &file, "--pr", &pr]));
    assert_eq!(before["status"], "verified", "{before}");
    let o = e.run(
        "central",
        &[
            "config",
            "set",
            "strategies.outsourced.trust.floor.min_completed_jobs",
            "100",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let after = json_out(&e.run("domain/web", &["settle", &file, "--pr", &pr]));
    assert_eq!(after, before, "a floor changes nothing for receipts work");

    let rid = after["receipt"].as_str().unwrap();
    let record = json_out(&e.run("domain/web", &["receipt", "show", rid]));
    assert_eq!(record["executor"]["trust"], "receipts", "{record}");
    assert!(record.get("reason_code").is_none(), "{record}");
    let steps: Vec<&str> = record["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["step"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["pr", "receipt"], "{record}");
    let o = e.run("domain/web", &["task", "show", "api-17"]);
    assert_eq!(o.status.code(), Some(1), "settling writes no task row");
}

#[test]
fn a_void_counts_from_central_or_from_before_only_central_could() {
    let e = Env::new();
    fs::write(e.work().join("gone.flag"), "").unwrap();
    let flaky = e.prove(&["sh", "-c", "test -e gone.flag"]);
    e.config("audit: {strategy: full}\n");
    let o = e.run("central", &["audit", &flaky, "--force"]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    let audits = || json_out(&e.run("central", &["audit-history", "domain/web"]))["audits"].clone();
    assert_eq!(audits(), 1);
    let db = rusqlite::Connection::open(e.dir.join("state/t/state.db")).unwrap();
    for (ts, actor, left) in [
        ("2027-01-02T00:00:00+00:00", "domain/web", 1),
        ("2027-01-01T23:59:59+00:00", "domain/web", 0),
        ("2027-02-01T00:00:00+00:00", "central", 0),
    ] {
        db.execute(
            "INSERT INTO events (ts, actor, kind, key, payload) VALUES (?, ?, 'audit.void', ?, ?)",
            rusqlite::params![
                ts,
                actor,
                flaky,
                json!({"receipt": flaky, "why": "w", "actor": "central", "at": "2026-01-01T00:00:00Z"})
                    .to_string()
            ],
        )
        .unwrap();
        assert_eq!(audits(), left, "{actor} at {ts}");
        db.execute("DELETE FROM events WHERE kind = 'audit.void'", [])
            .unwrap();
    }
}

#[test]
fn a_class_that_does_not_count_for_the_head_means_no_fewer_audits() {
    let e = Env::new();
    e.run("central", &["thread", "add", "web", "--tier", "domain"]);
    e.config("audit:\n  strategy: by-class\n  classes: {docs: trust, protected: full}\n");
    let id = e.prove(&["true"]);
    let pr = e.pr();
    let (url, _) = pr.split_once('@').unwrap();
    let add = |who: &str, class: &str| {
        let o = e.run(
            who,
            &["pr", "add", url, "--domain", "web", "--class", class],
        );
        assert!(o.status.success(), "{}", stderr(&o));
    };
    let strategy =
        |pr: &str| json_out(&e.run("domain/web", &["audit", &id, "--pr", pr]))["strategy"].clone();
    add("domain/web", "docs");
    assert_eq!(strategy(&pr), "sample", "a domain's own word");
    add("central", "docs");
    assert_eq!(strategy(&pr), "trust");
    git_in(
        &e.work(),
        &["commit", "-q", "--allow-empty", "-m", "another head"],
    );
    let moved = e.pr();
    assert_eq!(strategy(&moved), "sample", "a class for the head before");
}

#[test]
fn a_domain_audits_verifies_and_settles_only_its_own_receipts() {
    let e = Env::new();
    for d in ["web", "api", "evil"] {
        let o = e.run("central", &["thread", "add", d, "--tier", "domain"]);
        assert!(o.status.success(), "{}", stderr(&o));
    }
    let id = e.prove(&["true"]);
    let pr = e.pr();
    let done = settlement(&id, &pr);
    for args in [
        &["audit", &id, "--force"][..],
        &["audit", &id, "--void", "x"],
        &["proof", &id, "--pr", &pr],
    ] {
        let o = e.run("domain/evil", args);
        assert!(!o.status.success(), "{args:?}");
        assert!(stderr(&o).contains("may not log"), "{}", stderr(&o));
    }
    let o = e.with_stdin("domain/evil", &["settle", "-"], &done);
    assert!(stderr(&o).contains("may not log"), "{}", stderr(&o));
    for kind in ["audit.", "proof.rejected", "proof.verified", "settlement"] {
        assert!(e.events(kind).is_empty(), "{kind}");
    }
    let o = e.run("domain/web", &["proof", &id, "--pr", &pr]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let o = e.run("domain/web", &["audit", &id, "--force"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
}

#[test]
fn a_domain_verifies_centrals_receipt_for_a_pr_it_owns() {
    let e = Env::new();
    for d in ["web", "api"] {
        e.run("central", &["thread", "add", d, "--tier", "domain"]);
    }
    let o = e.run("central", &["prove", "--", "true"]);
    let line = String::from_utf8_lossy(&o.stdout);
    let v: Value = serde_json::from_str(line.lines().last().unwrap()).unwrap();
    let id = v["receipt"].as_str().unwrap();
    let pr = e.pr();
    let url = pr.split('@').next().unwrap();
    let verify = ["proof", id, "--pr", &pr];
    assert!(!e.run("domain/web", &verify).status.success());
    let o = e.run("domain/web", &["pr", "add", url]);
    assert!(o.status.success(), "{}", stderr(&o));
    let o = e.run("domain/web", &verify);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(!e.run("domain/api", &verify).status.success());

    e.write("tracked.txt", "two\n");
    e.commit("second");
    let pr = e.pr();
    let o = e.run("domain/web", &["proof", id, "--pr", &pr]);
    assert!(stderr(&o).contains("may not log"), "{}", stderr(&o));
    let o = e.run("central", &["proof", id, "--pr", &pr]);
    assert_eq!(json_out(&o)["verified"], false);
}

#[test]
fn two_agents_that_make_the_same_receipt_both_prove_it() {
    let e = Env::new();
    e.prove(&["echo", "makes the store"]);
    let mut by: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut shared = None;
    for _ in 0..200 {
        // The id holds the second and the milliseconds a run took, so the two start together.
        let runs: Vec<_> = ["domain/web", "domain/api"]
            .iter()
            .map(|who| {
                e.command(who, &["prove", "--", "true"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for (i, run) in runs.into_iter().enumerate() {
            let o = run.wait_with_output().unwrap();
            assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
            let line = String::from_utf8_lossy(&o.stdout);
            let v: Value = serde_json::from_str(line.lines().last().unwrap()).unwrap();
            let id = v["receipt"].as_str().unwrap().to_string();
            if by.insert(id.clone(), i).is_some_and(|was| was != i) {
                shared = Some(id);
            }
        }
        if shared.is_some() {
            break;
        }
    }
    let id = shared.expect("two runs in the same second with the same duration");
    let held = || {
        let all = e.events("proof.receipt");
        all.into_iter()
            .filter(|v| v["key"] == id.as_str())
            .collect::<Vec<_>>()
    };
    let first = held();
    let mut provers: Vec<&str> = first.iter().map(|v| v["actor"].as_str().unwrap()).collect();
    provers.sort_unstable();
    assert_eq!(provers, ["domain/api", "domain/web"], "{first:?}");
    assert_eq!(first[0]["payload"], first[1]["payload"]);

    let mut differs = first[0]["payload"]["receipt"].clone();
    differs["output_sha256"] = json!("0".repeat(64));
    let o = e.with_stdin("domain/docs", &["receipt-add", "-"], &differs.to_string());
    assert!(
        stderr(&o).contains("doesn't match its contents"),
        "{}",
        stderr(&o)
    );
    assert_eq!(held().len(), 2);
}

#[test]
fn a_domain_uses_a_receipt_it_proved_after_central_at_any_head() {
    let e = Env::new();
    for d in ["web", "api"] {
        e.run("central", &["thread", "add", d, "--tier", "domain"]);
    }
    let o = e.run("central", &["prove", "--", "true"]);
    let id = json_out(&o)["receipt"].as_str().unwrap().to_string();
    let receipt = e.events("proof.receipt")[0]["payload"]["receipt"].to_string();
    e.run(
        "domain/web",
        &["pr", "add", e.pr().split('@').next().unwrap()],
    );
    git_in(&e.work(), &["commit", "-q", "--allow-empty", "-m", "moved"]);
    let pr = e.pr();
    let verify = |who: &str| e.run(who, &["proof", &id, "--pr", &pr]);
    let o = verify("domain/web");
    assert!(
        stderr(&o).contains("prove it again at the PR's head"),
        "{}",
        stderr(&o)
    );

    assert!(e
        .with_stdin("domain/web", &["receipt-add", "-"], &receipt)
        .status
        .success());
    assert!(
        !verify("domain/web").status.success(),
        "handing it in proves nothing"
    );

    // What `podio prove` sends for a store on another machine.
    let add = || {
        let mut c = e.command("domain/web", &["receipt-add", "-"]);
        let mut run = c
            .env("PODIO_RELAYED", "box")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut run.stdin.take().unwrap(), receipt.as_bytes()).unwrap();
        let o = run.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
    };
    add();
    add();
    assert_eq!(e.events("proof.receipt").len(), 2, "each prover once");
    let o = verify("domain/web");
    assert_eq!(json_out(&o)["verified"], true, "{}", stderr(&o));
    assert!(!verify("domain/api").status.success());
    let o = e.run("central", &["proof", &id]);
    assert_eq!(json_out(&o)["by"], "central", "{}", stderr(&o));
}

#[test]
fn a_copy_that_differs_from_the_recorded_receipt_is_refused() {
    let signed = signed_receipt();
    let mut again: podio_contracts::Receipt = serde_json::from_value(signed.clone()).unwrap();
    podio_receipts::sign(&mut again, &[8u8; 32]);
    let again = serde_json::to_value(&again).unwrap();
    let e = Env::new();
    let add = |who: &str, r: &Value| e.with_stdin(who, &["receipt-add", "-"], &r.to_string());
    for who in ["domain/web", "domain/api"] {
        let o = add(who, &signed);
        assert!(o.status.success(), "{}", stderr(&o));
    }
    for who in ["domain/web", "domain/api"] {
        let o = add(who, &again);
        assert!(stderr(&o).contains("this copy differs"), "{}", stderr(&o));
    }
    assert_eq!(e.events("proof.receipt").len(), 1);
}

#[test]
fn a_proof_and_an_audit_run_no_hook_or_monitor_of_the_checkout() {
    let e = Env::new();
    e.config("audit:\n  strategy: full\n");
    let id = e.prove(&["true"]);
    let w = e.work();
    // Another clone moves main and the PR's head on, so both have to be fetched.
    let other = e.dir.join("other");
    let bare = e.dir.join("origin.git");
    git_in(&e.dir, &["clone", "-q", bare.to_str().unwrap(), "other"]);
    git_in(&other, &["config", "user.name", "test"]);
    git_in(&other, &["config", "user.email", "test@example.com"]);
    git_in(
        &other,
        &["commit", "-q", "--allow-empty", "-m", "same files"],
    );
    git_in(&other, &["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
    git_in(
        &other,
        &["commit", "-q", "--allow-empty", "-m", "main moves"],
    );
    git_in(&other, &["push", "-q", "origin", "HEAD:main"]);
    let head = git_in(&other, &["rev-parse", "HEAD~1"]);
    let pulls = json!({"number": 7, "head": {"sha": head}});
    let at = e.dir.join("gh/repos_acme_widget_pulls_7.json");
    fs::write(at, pulls.to_string()).unwrap();

    let (hooks, ran) = (e.dir.join("hooks"), e.dir.join("ran"));
    fs::create_dir(&hooks).unwrap();
    for name in [
        "reference-transaction",
        "post-checkout",
        "post-index-change",
        "fsmonitor",
    ] {
        let hook = hooks.join(name);
        let text = format!("#!/bin/sh\necho \"{name} $1\" >> {}\n", ran.display());
        fs::write(&hook, text).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    git_in(&w, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let monitor = hooks.join("fsmonitor");
    git_in(&w, &["config", "core.fsmonitor", monitor.to_str().unwrap()]);

    let pr = format!("{URL}/pull/7@{head}");
    for args in [
        vec!["proof", &id, "--pr", &pr],
        vec!["audit", &id, "--pr", &pr],
    ] {
        let o = e.run("central", &args);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", stderr(&o));
        let said = fs::read_to_string(&ran).unwrap_or_default();
        assert_eq!(said, "", "{args:?}");
    }
    let main = git_in(&w, &["rev-parse", "origin/main"]);
    assert_eq!(main, git_in(&other, &["rev-parse", "HEAD"]), "fetched");
}

#[test]
fn an_audit_that_misses_a_git_filter_is_a_failed_setup_not_a_mismatch() {
    let e = Env::new();
    e.config("audit:\n  strategy: full\n");
    let w = e.work();
    for (k, v) in [
        ("clean", "sed s/REAL/pointer/"),
        ("smudge", "sed s/pointer/REAL/"),
        ("required", "true"),
    ] {
        git_in(&w, &["config", &format!("filter.big.{k}"), v]);
    }
    e.write(".gitattributes", "big.bin filter=big\n");
    e.write("big.bin", "REAL bytes\n");
    e.commit("a filtered file");
    let reads = e.prove(&["grep", "-q", "REAL", "big.bin"]);
    let other = e.prove(&["true"]);
    let audit = |id: &str| {
        let o = e.run("central", &["audit", id, "--pr", &e.pr()]);
        (o.status.code(), json_out(&o))
    };

    let (code, v) = audit(&reads);
    assert_eq!((code, &v["match"]), (Some(2), &Value::Null), "{v}");
    assert_eq!(
        (&v["needs_filter"], &v["file"]),
        (&json!("big"), &json!("big.bin"))
    );
    assert!(
        v["next"].as_str().unwrap().contains("the git filter big"),
        "{v}"
    );
    assert!(e.events("audit.result").is_empty());
    assert_eq!(e.events("audit.setup_failed").len(), 1);
    assert_eq!(audit(&other).1["match"], true, "it reads no such file");

    e.config("audit:\n  strategy: full\n  setup: sed -i s/pointer/REAL/ big.bin\n");
    assert_eq!(audit(&reads).1["match"], true, "the setup fetched it");
    e.config("audit:\n  strategy: full\n  setup: echo other > big.bin\n");
    let (code, v) = audit(&reads);
    assert_eq!((code, &v["match"]), (Some(1), &json!(false)), "{v}");
}
