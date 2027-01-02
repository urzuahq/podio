//! Who a PR's verdict comes from, and for which head it counts, through the command.
#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::{Actor, Collection, Store};
use serde_json::{json, Value};

const PR: &str = "https://github.com/acme/widget/pull/7";

const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
[ "$1 $2" = "pr view" ] && { cat "$d/view"; exit 0; }
[ "$1" = api ] && key=$(echo "$2" | sed 's|?.*||; s|/|_|g')
if [ -n "$key" ] && [ -e "$d/$key" ]; then cat "$d/$key"; exit 0; fi
echo "gh: Not Found (HTTP 404)" >&2
exit 1
"#;

/// Judges what the head changes against the base it is given: LICENSE is protected, the rest docs.
const FAKE_GARITA: &str = r#"#!/bin/sh
[ "$1 $2" = "risk --base" ] || exit 2
at=$(git rev-parse HEAD)
if git diff --name-only "$3...HEAD" | grep -q LICENSE; then
  r='"class":"protected","approvals":1,"needs_person":true'
else
  r='"class":"docs","approvals":0,"needs_person":false'
fi
echo "{\"status\":\"pass\",\"commit\":\"$at\",\"risk\":{$r,\"source\":\"matched\",\"enforced\":true}}"
"#;

struct Env {
    dir: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

impl Env {
    /// A repo whose PR 7 changes only docs, tracked by nobody yet; `configured` with garita.
    fn new(configured: bool) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-verdict-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in [
            "bin",
            "opt",
            "gh",
            "home/code/widget",
            "state",
            "origin.git",
        ] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        // garita is off PATH, as it is for a page's service.
        for (name, body) in [("bin/gh", FAKE_GH), ("opt/garita", FAKE_GARITA)] {
            let bin = dir.join(name);
            fs::write(&bin, body).unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let e = Env { dir };
        let (w, bare) = (e.work(), e.dir.join("origin.git"));
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        git(&w, &["init", "-q", "-b", "main"]);
        let url = "https://github.com/acme/widget";
        git(&w, &["remote", "add", "origin", url]);
        let instead = format!("url.{}.insteadOf", bare.display());
        git(&w, &["config", &instead, url]);
        fs::write(w.join("LICENSE"), "one\n").unwrap();
        e.commit();
        git(&w, &["push", "-q", "origin", "main"]);
        let base = git(&w, &["rev-parse", "HEAD"]);
        e.answer(
            "repos_acme_widget_git_ref_heads_main",
            &json!({"object": {"sha": base}}),
        );
        if configured {
            e.answer(
                "repos_acme_widget_contents_.garita_config.yaml",
                &json!({"content": ""}),
            );
        }
        e.answer(
            "repos_acme_widget_contents_.podio_config.yml",
            &json!({"content": "cGFnZToKICBtZXJnZTogdHJ1ZQo="}),
        );
        e.push("README.md", "main");
        for d in ["api", "docs"] {
            e.ok("central", &["thread", "add", d, "--tier", "domain"]);
        }
        e.ok("central", &["pr", "observe-off", "acme/widget"]);
        e
    }

    fn work(&self) -> PathBuf {
        self.dir.join("home/code/widget")
    }

    fn answer(&self, key: &str, doc: &Value) {
        fs::write(self.dir.join("gh").join(key), doc.to_string()).unwrap();
    }

    fn commit(&self) -> String {
        git(&self.work(), &["add", "-A"]);
        git(&self.work(), &["commit", "-q", "-m", "change"]);
        git(&self.work(), &["rev-parse", "HEAD"])
    }

    /// Changes `file` and pushes it as PR 7's head, into the branch `base`.
    fn push(&self, file: &str, base: &str) -> String {
        fs::write(self.work().join(file), "two\n").unwrap();
        let head = self.commit();
        git(
            &self.work(),
            &["push", "-q", "-f", "origin", "HEAD:refs/pull/7/head"],
        );
        self.answer(
            "repos_acme_widget_pulls_7",
            &json!({"number": 7, "head": {"sha": head},
                "base": {"ref": base, "repo": {"default_branch": "main"}}}),
        );
        self.answer(
            "view",
            &json!({"url": PR, "number": 7, "state": "OPEN", "headRefOid": head,
                "baseRefName": base, "title": "Change", "isDraft": false,
                "mergeable": "MERGEABLE", "statusCheckRollup": [], "changedFiles": 1}),
        );
        head
    }

    fn run_with(&self, actor: &str, args: &[&str], stdin: &str) -> Output {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .current_dir(&self.dir)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("TMPDIR", &self.dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("FAKE_GH_DIR", self.dir.join("gh"))
            .env("PODIO_GARITA", self.dir.join("opt/garita"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_ACTOR", actor)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
        child.wait_with_output().unwrap()
    }

    fn run(&self, actor: &str, args: &[&str]) -> Output {
        self.run_with(actor, args, "")
    }

    fn ok(&self, actor: &str, args: &[&str]) -> Value {
        let o = self.run(actor, args);
        assert!(o.status.success(), "{args:?}: {}", stderr(&o));
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn row(&self) -> Value {
        self.ok("central", &["pr", "list"])[0].clone()
    }

    fn card(&self) -> Value {
        let page = self.ok("central", &["page", "cards"]);
        let cards = page["cards"].as_array().unwrap();
        cards
            .iter()
            .find(|c| c["kind"] == "merge")
            .unwrap_or_else(|| panic!("no merge card: {page}"))
            .clone()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_domain_never_lowers_the_class_garita_gives_its_pr() {
    let e = Env::new(true);
    e.push("LICENSE", "main");
    let claimed = r#"{"risk": {"class": "docs", "needs_person": false, "approvals": 0}}"#;
    for args in [
        &["pr", "add", PR, "--class", "docs", "--no-person"][..],
        &["pr", "add", PR, "--garita", "-"],
        &["pr", "add", PR],
    ] {
        let o = e.run_with("domain/api", args, claimed);
        assert!(o.status.success(), "{args:?}: {}", stderr(&o));
        let got: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(got["class"], "protected", "{args:?}: {got}");
        assert_eq!(got["needs_person"], true, "{args:?}: {got}");
        assert_eq!(got["merged_by"], "user", "{args:?}: {got}");
        assert_eq!(e.row()["class"], "protected", "{args:?}");
    }
    let o = e.run("domain/api", &["pr", "user-class", PR, "--class", "docs"]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("central does"), "{}", stderr(&o));
    assert!(e.row().get("user_class").is_none());
}

#[test]
fn a_domains_claim_makes_its_pr_stricter() {
    let e = Env::new(true);
    let got = e.ok("domain/api", &["pr", "add", PR]);
    assert_eq!(got["merged_by"], "domain", "{got}");
    let got = e.ok("domain/api", &["pr", "add", PR, "--class", "guarded"]);
    assert_eq!(got["class"], "guarded", "{got}");
    assert_eq!(got["merged_by"], "user", "{got}");
}

#[test]
fn central_keeps_a_pr_for_the_person_whatever_its_domain_asks_garita() {
    let e = Env::new(true);
    e.ok("domain/api", &["pr", "add", PR]);
    let kept = ["pr", "add", PR, "--domain", "api", "--class", "docs"];
    assert_eq!(e.ok("central", &kept)["needs_person"], true);
    for _ in 0..2 {
        let got = e.ok("domain/api", &["pr", "add", PR]);
        assert_eq!(got["needs_person"], true, "{got}");
    }
    let freed = [&kept[..], &["--no-person"]].concat();
    e.ok("central", &freed);
    let got = e.ok("domain/api", &["pr", "add", PR]);
    assert_eq!(got["needs_person"], false, "{got}");
    assert_eq!(got["merged_by"], "domain", "{got}");
}

#[test]
fn a_verdict_counts_only_for_the_head_it_was_given_for() {
    let e = Env::new(true);
    let old = e.row_after_add();
    let card_at = |head: &str| e.ok("domain/api", &["ready", &format!("{PR}@{head}")]);
    card_at(&old);
    let card = e.card();
    assert_eq!(card["class"], "docs", "{card}");
    assert_eq!(card["override_ok"], true, "{card}");

    let head = e.push("LICENSE", "main");
    let pulls = e.dir.join("gh/repos_acme_widget_pulls_7");
    let hidden = e.dir.join("gh/hidden");
    fs::rename(&pulls, &hidden).unwrap();
    let got = e.ok("domain/api", &["pr", "add", PR]);
    assert_eq!(got["merged_by"], "user", "garita isn't asked: {got}");
    assert!(got["unjudged"].is_string(), "{got}");
    let got = card_at(&head);
    assert!(got["unjudged"].is_string(), "{got}");
    let card = e.card();
    assert_eq!(card["class"], "unknown", "{card}");
    assert_eq!(card["override_ok"], false, "{card}");
    let note = card["verdict_note"].as_str().unwrap();
    assert!(note.contains("out of date"), "{note}");
    assert!(note.contains("yours to approve"), "{note}");

    fs::rename(&hidden, &pulls).unwrap();
    card_at(&head);
    let row = e.row();
    assert_eq!(row["class"], "protected", "ready asks again: {row}");
    assert_eq!(row["garita"]["head"], head, "{row}");
    let card = e.card();
    assert_eq!(card["class"], "protected", "{card}");
    assert_eq!(card["override_ok"], false, "{card}");
    assert!(card.get("verdict_note").is_none(), "{card}");
    let got = e.ok("domain/api", &["pr", "add", PR]);
    assert_eq!(got["merged_by"], "user", "{got}");
}

impl Env {
    fn row_after_add(&self) -> String {
        let got = self.ok("domain/api", &["pr", "add", PR]);
        assert_eq!(got["class"], "docs", "{got}");
        assert_eq!(got["merged_by"], "domain", "{got}");
        git(&self.work(), &["rev-parse", "HEAD"])
    }
}

#[test]
fn a_pr_into_another_branch_has_its_class_but_stays_the_persons() {
    let e = Env::new(true);
    e.push("README2.md", "stack");
    let tip = git(&e.work(), &["rev-parse", "HEAD~1"]);
    e.answer(
        "repos_acme_widget_git_ref_heads_stack",
        &json!({"object": {"sha": tip}}),
    );
    let got = e.ok("domain/api", &["pr", "add", PR]);
    assert_eq!(got["class"], "docs", "{got}");
    assert_eq!(got["merged_by"], "user", "{got}");
}

#[test]
fn without_a_garita_config_a_domains_class_is_its_own_word_and_centrals_counts() {
    let e = Env::new(false);
    let mine = ["pr", "add", PR, "--class", "docs", "--no-person"];
    let got = e.ok("domain/api", &mine);
    assert_eq!(got["class"], "docs", "{got}");
    assert_eq!(got["garita"]["source"], "domain", "{got}");
    assert_eq!(got["needs_person"], true, "{got}");
    assert_eq!(got["merged_by"], "user", "{got}");

    let central = [&mine[..], &["--domain", "api"]].concat();
    assert_eq!(e.ok("central", &central)["merged_by"], "domain");
    assert_eq!(
        e.ok("domain/api", &["pr", "add", PR])["merged_by"],
        "domain"
    );
    e.push("README3.md", "main");
    assert_eq!(e.ok("domain/api", &mine)["merged_by"], "user");
}

#[test]
fn the_store_keeps_a_domain_from_writing_the_verdict() {
    let e = Env::new(true);
    e.ok("domain/api", &["pr", "add", PR]);
    let mut store = Store::open(e.dir.join("state/t/state.db"), "t").unwrap();
    let api = Actor::Domain("api".into());
    for (k, v) in [
        ("class", json!("low")),
        ("user_class", json!("low")),
        ("needs_person", json!(true)),
        ("garita", json!({"approvals": 0})),
        ("files", json!(["AGENTS.md"])),
        ("overridden", json!({"by": "me"})),
        (
            "gates",
            json!({"bot": {"state": "skipped", "why": "by me"}}),
        ),
    ] {
        let r = store.edit(&api, |st| {
            st.list_mut(Collection::Prs)[0][k] = v;
            Ok(())
        });
        assert!(r.is_err(), "{k}");
    }
    store
        .edit(&api, |st| {
            st.list_mut(Collection::Prs)[0]["title"] = json!("t");
            Ok(())
        })
        .unwrap();
}
