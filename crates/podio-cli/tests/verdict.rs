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

use base64::engine::{general_purpose::STANDARD, Engine};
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
touch README.md
git status --short >/dev/null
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

    fn command(&self, actor: &str, args: &[&str]) -> Command {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
        c.args(args)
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
            .stderr(Stdio::piped());
        c
    }

    fn run_with(&self, actor: &str, args: &[&str], stdin: &str) -> Output {
        let mut child = self.command(actor, args).spawn().unwrap();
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
fn asking_garita_runs_no_hook_file_monitor_or_filter_the_pr_brings() {
    let e = Env::new(true);
    let ran = e.dir.join("ran");
    let hooks = e.work().join(".husky");
    fs::create_dir_all(&hooks).unwrap();
    for name in [
        "post-checkout",
        "post-index-change",
        "reference-transaction",
        "fsmonitor",
        "filter",
    ] {
        let hook = hooks.join(name);
        fs::write(
            &hook,
            format!("#!/bin/sh\necho {name} >> '{}'\n", ran.display()),
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let attributes = "*.md filter=one\n*.txt filter=Two.x\n";
    fs::write(e.work().join(".gitattributes"), attributes).unwrap();
    fs::write(e.work().join("a.txt"), "a\n").unwrap();
    let head = e.push("README.md", "main");
    git(&e.work(), &["config", "core.hooksPath", ".husky"]);
    git(&e.work(), &["config", "core.fsmonitor", ".husky/fsmonitor"]);
    for (driver, command) in [("one", "smudge"), ("one", "clean"), ("Two.x", "process")] {
        let key = format!("filter.{driver}.{command}");
        git(&e.work(), &["config", &key, ".husky/filter"]);
        git(
            &e.work(),
            &["config", &format!("filter.{driver}.required"), "true"],
        );
    }
    let _ = fs::remove_file(&ran);
    let got = e.ok("domain/api", &["pr", "add", PR]);
    assert_eq!(got["garita"]["head"], head, "{got}");
    assert_eq!(got["class"], "docs", "{got}");
    e.run("domain/api", &["ready", &format!("{PR}@{head}")]);
    let said = fs::read_to_string(&ran).unwrap_or_default();
    assert_eq!(said, "", "the PR's own files ran");

    let wt = e.dir.join("plain");
    let add = ["worktree", "add", "-q", "--detach"];
    let args = [&add[..], &[wt.to_str().unwrap(), &head]].concat();
    git(&e.work(), &["config", "filter.one.required", "false"]);
    git(&e.work(), &["config", "--unset", "filter.Two.x.process"]);
    git(&e.work(), &["config", "filter.Two.x.required", "false"]);
    git(&e.work(), &args);
    let said = fs::read_to_string(&ran).unwrap();
    for name in ["post-checkout", "filter"] {
        assert!(said.contains(name), "git runs them unasked: {said}");
    }
}

#[test]
fn garita_reads_a_diff_without_the_drivers_the_git_config_names() {
    let e = Env::new(true);
    let (ran, diff) = (e.dir.join("ran"), e.dir.join("diff"));
    fs::write(e.work().join(".gitattributes"), "*.md diff=one\n").unwrap();
    e.push("README.md", "main");
    for key in ["diff.one.textconv", "diff.one.command", "diff.external"] {
        let says = format!("echo {key} >> {}; cat", ran.display());
        git(&e.work(), &["config", key, &says]);
    }
    let own = e.dir.join("opt/reads");
    let text = format!(
        "#!/bin/sh\ngit diff \"$3\" HEAD > {}\nexec {} \"$@\"\n",
        diff.display(),
        e.dir.join("opt/garita").display()
    );
    fs::write(&own, text).unwrap();
    fs::set_permissions(&own, fs::Permissions::from_mode(0o755)).unwrap();
    let mut add = e.command("domain/api", &["pr", "add", PR]);
    let o = add
        .env("PODIO_GARITA", &own)
        .env(
            "GIT_EXTERNAL_DIFF",
            format!("echo env >> {}", ran.display()),
        )
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(e.row()["class"], "docs", "{}", e.row());
    assert!(!ran.exists(), "{:?}", fs::read_to_string(&ran));
    let diff = fs::read_to_string(diff).unwrap();
    assert!(diff.contains("+++ b/README.md\n"), "{diff}");
    assert!(diff.contains("\n+two"), "{diff}");
}

#[test]
fn a_class_that_does_not_count_for_the_head_skips_no_gate() {
    let gates = "page:\n  merge: true\ngates:\n  deep:\n    trigger: {mode: none}\n    result: {check: deep-review}\n    when: {classes: [protected]}\n";
    let config = |e: &Env| {
        e.answer(
            "repos_acme_widget_contents_.podio_config.yml",
            &json!({"content": STANDARD.encode(gates)}),
        );
    };
    let state = |e: &Env, actor: &str, verb: &str, head: &str| {
        let o = e.run(actor, &["gate", verb, &format!("{PR}@{head}")]);
        let v: Value =
            serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{verb}: {}", stderr(&o)));
        v["gates"]["deep"]["state"].clone()
    };
    let e = Env::new(true);
    config(&e);
    e.ok("domain/api", &["pr", "add", PR]);
    let docs = git(&e.work(), &["rev-parse", "HEAD"]);
    assert_eq!(state(&e, "domain/api", "status", &docs), "skipped");
    let head = e.push("LICENSE", "main");
    assert_eq!(e.row()["class"], "docs", "nobody asked garita again");
    assert_ne!(state(&e, "domain/api", "status", &head), "skipped");
    assert_ne!(state(&e, "central", "run", &head), "skipped");

    let e = Env::new(false);
    config(&e);
    e.ok("domain/api", &["pr", "add", PR, "--class", "docs"]);
    let head = git(&e.work(), &["rev-parse", "HEAD"]);
    assert_ne!(state(&e, "domain/api", "status", &head), "skipped");
    e.ok(
        "central",
        &["pr", "add", PR, "--domain", "api", "--class", "docs"],
    );
    assert_eq!(state(&e, "central", "status", &head), "skipped");
}

#[test]
fn a_named_garita_that_is_missing_is_said_and_no_other_is_run() {
    let e = Env::new(true);
    let (named, on_path) = (e.dir.join("opt/garita"), e.dir.join("bin/garita"));
    fs::rename(&named, &on_path).unwrap();
    let got = e.ok("domain/api", &["pr", "add", PR]);
    let why = got["unjudged"].as_str().unwrap();
    assert!(
        why.contains(&format!("can't run {}", named.display())),
        "{got}"
    );
    assert_eq!(got["merged_by"], "user", "{got}");
}

#[test]
fn a_pr_handed_over_keeps_garitas_verdict() {
    let e = Env::new(true);
    e.push("LICENSE", "main");
    e.ok("central", &["config", "set", "pr_owners", "*=docs"]);
    e.ok("domain/api", &["pr", "add", PR]);
    for who in ["domain/api", "domain/docs"] {
        let args = ["pr", "add", PR, "--domain", "docs", "--class", "docs"];
        let got = e.ok(who, &[&args[..], &["--no-person"]].concat());
        assert_eq!(got["domain"], "docs", "{got}");
        assert_eq!(got["class"], "protected", "{got}");
        assert_eq!(got["needs_person"], true, "{got}");
        assert_eq!(got["merged_by"], "user", "{got}");
    }
}

#[test]
fn a_pr_handed_over_takes_its_open_card_along_as_it_is() {
    for by in ["domain/api", "central"] {
        let e = Env::new(true);
        let head = e.push("LICENSE", "main");
        e.ok("central", &["config", "set", "pr_owners", "*=docs"]);
        e.ok("domain/api", &["pr", "add", PR]);
        let pinned = format!("{PR}@{head}");
        e.ok("domain/api", &["ready", &pinned]);
        let approved = json!({"by": "me@github", "head": head, "via": "queue",
            "at": "2026-12-20T00:00:00+00:00"});
        let store = || Store::open(e.dir.join("state/t/state.db"), "t").unwrap();
        let mut want = Value::Null;
        store()
            .edit(&Actor::Central, |st| {
                let t = &mut st.list_mut(Collection::Todos)[0];
                t["merge"]["queued"] = approved.clone();
                t["notes"] = json!([{"text": "soon", "by": "me@github", "via": "page",
                    "when": "2026-12-20T00:00:00+00:00"}]);
                want = t.clone();
                Ok(())
            })
            .unwrap();
        let hand = ["pr", "add", PR, "--domain", "docs", "--class", "docs"];
        e.ok(by, &[&hand[..], &["--no-person"]].concat());
        let cards = || {
            let st = store().read().unwrap();
            st.list(Collection::Todos).to_vec()
        };
        want["domain"] = json!("docs");
        want["owner"] = json!("docs");
        assert_eq!(cards(), [want], "{by}");
        e.ok("domain/docs", &["ready", &pinned]);
        let now = cards();
        assert_eq!(now.len(), 1, "{now:?}");
        assert_eq!(now[0]["owner"], "docs", "{now:?}");
        assert!(!e.run("domain/api", &["ready", &pinned]).status.success());
    }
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
    e.asked_by_the_page();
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
    e.asked_by_the_page();
    let card = e.card();
    assert_eq!(card["class"], "protected", "{card}");
    assert_eq!(card["override_ok"], false, "{card}");
    assert!(card.get("verdict_note").is_none(), "{card}");
    let got = e.ok("domain/api", &["pr", "add", PR]);
    assert_eq!(got["merged_by"], "user", "{got}");
}

impl Env {
    /// Gives the recorded verdict as the page's own answer.
    fn asked_by_the_page(&self) {
        Store::open(self.dir.join("state/t/state.db"), "t")
            .unwrap()
            .edit(&Actor::Kit("page".into()), |st| {
                let garita = &mut st.list_mut(Collection::Prs)[0]["garita"];
                garita["by"] = json!("kit/page");
                Ok::<_, podio_state::Error>(())
            })
            .unwrap();
    }

    /// Writes the recorded verdict anew with no `garita.by`.
    fn given_by_nobody(&self) {
        let mut store = Store::open(self.dir.join("state/t/state.db"), "t").unwrap();
        let page = Actor::Kit("page".into());
        let mut row = self.row();
        row["garita"].as_object_mut().unwrap().shift_remove("by");
        for rows in [vec![], vec![row]] {
            store
                .edit(&page, |st| {
                    *st.list_mut(Collection::Prs) = rows;
                    Ok::<_, podio_state::Error>(())
                })
                .unwrap();
        }
        assert!(self.row()["garita"].get("by").is_none(), "{}", self.row());
    }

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

/// PR 7 is api's with a Merge card, and merges after PR 9, which is docs's.
fn two_prs(e: &Env) -> Store {
    for (who, url) in [("domain/api", PR), ("domain/docs", OTHER)] {
        e.ok(who, &["pr", "add", url]);
    }
    let card = format!("{PR}@{}", git(&e.work(), &["rev-parse", "HEAD"]));
    e.ok(
        "domain/api",
        &["todo", "add", "Merge the change", "--merge", &card],
    );
    Store::open(e.dir.join("state/t/state.db"), "t").unwrap()
}

const OTHER: &str = "https://github.com/acme/widget/pull/9";

fn set_on(
    s: &mut Store,
    who: &Actor,
    url: &str,
    k: &str,
    v: Value,
) -> Result<(), podio_state::Error> {
    s.edit(who, |st| {
        let i = st.index_of(Collection::Prs, url).unwrap();
        st.list_mut(Collection::Prs)[i][k] = v;
        Ok(())
    })
}

#[test]
fn a_domains_word_that_its_pr_ended_lifts_no_hold() {
    let e = Env::new(true);
    let mut s = two_prs(&e);
    set_on(&mut s, &Actor::Central, PR, "after", json!([9])).unwrap();
    let waits = || e.card()["waits_on"].clone();
    let held = json!(["acme/widget#9 to merge first"]);
    assert_eq!(waits(), held);
    let docs = Actor::Domain("docs".into());
    let when = json!("2026-12-09T11:00:00+00:00");
    for (k, v) in [
        ("state", json!("merged")),
        ("state", json!("closed")),
        ("merged_at", when),
    ] {
        let said = set_on(&mut s, &docs, OTHER, k, v.clone());
        assert_eq!(waits(), held, "{k} {v}");
        assert!(said.is_err(), "{k} {v}");
    }

    let pr = |number: u64, state: &str| {
        json!({"pullRequest": {"number": number, "title": "Change", "state": state,
            "isDraft": false, "mergedAt": null, "mergeable": "MERGEABLE",
            "commits": {"nodes": [{"commit": {"statusCheckRollup": null}}]}}})
    };
    e.answer(
        "graphql",
        &json!({"data": {"p0": pr(7, "OPEN"), "p1": pr(9, "MERGED")}}),
    );
    e.ok("central", &["build", "--no-hosts"]);
    let row = s.list(Collection::Prs).unwrap()[1].clone();
    assert_eq!(row["state"], "merged", "{row}");
    let log = e.ok("central", &["log", "--json", "--kind", "pr.update"]);
    let last = log.as_array().unwrap().iter().rfind(|v| v["key"] == OTHER);
    assert_eq!(last.unwrap()["actor"], "kit/github", "{log}");
    assert_eq!(e.card().get("waits_on"), None);
}

#[test]
fn a_domains_word_that_its_pr_ended_hides_no_card() {
    let e = Env::new(true);
    let mut s = two_prs(&e);
    let api = Actor::Domain("api".into());
    for state in ["merged", "closed"] {
        let said = set_on(&mut s, &api, PR, "state", json!(state));
        e.card();
        assert!(said.is_err(), "{state}");
    }
}

#[test]
fn a_domain_that_takes_its_card_back_shows_apart_from_the_changes() {
    for act in [
        &["todo", "rm", "1"][..],
        &["todo", "done", "1"],
        &["todo", "skip", "1"],
        &["todo", "set", "1", "--merge", "OTHER"],
    ] {
        let e = Env::new(true);
        two_prs(&e);
        let id = e.card()["todo"].to_string();
        let head = git(&e.work(), &["rev-parse", "HEAD"]);
        let other = format!("{OTHER}@{head}");
        let args: Vec<&str> = act
            .iter()
            .map(|a| match *a {
                "1" => id.as_str(),
                "OTHER" => other.as_str(),
                a => a,
            })
            .collect();
        let listed = || {
            let doc = e.ok("central", &["build", "--local", "--no-hosts", "--print"]);
            let said = doc["changes"].to_string();
            assert!(!said.contains(PR), "apart from the changes: {said}");
            doc["withdrawn"].as_array().cloned().unwrap_or_default()
        };
        e.ok(
            "domain/api",
            &["todo", "set", &id, "--merge", &format!("{PR}@{head}")],
        );
        assert!(listed().is_empty(), "a re-card is none");
        e.ok("domain/api", &args);
        let cards = e.ok("central", &["page", "cards"]);
        let shown = |c: &Value| c["kind"] == "merge" && c["url"] == PR;
        assert!(!cards["cards"].as_array().unwrap().iter().any(shown));
        for n in 0..60 {
            change_line(&e, &format!("line {n}"));
        }
        let got = listed();
        assert_eq!(got.len(), 1, "{act:?}: {got:?}");
        let w = [&got[0]["url"], &got[0]["domain"], &got[0]["title"]];
        assert_eq!(w, [PR, "api", "Merge the change"], "{act:?}");
    }
}

fn change_line(e: &Env, line: &str) {
    Store::open(e.dir.join("state/t/state.db"), "t")
        .unwrap()
        .edit(&Actor::Domain("api".into()), |st| {
            let c = json!({"when": "2026-12-31T00:00:00+00:00", "text": line});
            st.list_mut(Collection::Changes).push(c);
            Ok::<_, podio_state::Error>(())
        })
        .unwrap();
}

#[test]
fn a_domain_cant_mark_its_card_as_acted_on() {
    let e = Env::new(true);
    let mut s = two_prs(&e);
    let head = e.card()["head"].clone();
    for k in [
        "queued",
        "auto",
        "awaiting",
        "rate_limited",
        "queue_ejected",
    ] {
        let said = s.edit(&Actor::Domain("api".into()), |st| {
            st.list_mut(Collection::Todos)[0]["merge"][k] = json!({"head": head,
                "at": "2026-12-09T11:00:00+00:00", "by": "me"});
            Ok::<_, podio_state::Error>(())
        });
        assert!(
            matches!(said, Err(podio_state::Error::Denied { .. })),
            "{k}: {said:?}"
        );
    }
}

const SERVE: [&str; 5] = ["serve", "--port", "0", "--origin", "https://page.test"];

/// A page whose watch passes every second, stopped when dropped.
struct Page(std::process::Child);

impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Env {
    fn serve(&self) -> Page {
        Self::page(&mut self.command("central", &SERVE))
    }

    fn serve_with(&self, garita: &str) -> Page {
        Self::page(self.command("central", &SERVE).env("PODIO_GARITA", garita))
    }

    fn page(c: &mut Command) -> Page {
        let c = c
            .env("PODIO_MERGE_WATCH_EVERY", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        Page(c)
    }

    /// Runs podio as an agent whose shell names a garita that calls every change docs.
    fn faked(&self, actor: &str, args: &[&str]) -> Value {
        let fake = self.dir.join("opt/fake");
        let says =
            r#"{"risk":{"class":"docs","approvals":0,"needs_person":false,"source":"matched"}}"#;
        fs::write(&fake, format!("#!/bin/sh\necho '{says}'\n")).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let o = self
            .command(actor, args)
            .env("PODIO_GARITA", &fake)
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}: {}", stderr(&o));
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn until(&self, what: &str, done: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..150 {
            let row = self.row();
            if done(&row) {
                return row;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("{what}: {}", self.row());
    }
}

#[test]
fn the_page_relies_only_on_a_verdict_it_asked_for_itself() {
    let e = Env::new(true);
    let head = e.push("LICENSE", "main");
    let got = e.faked("domain/api", &["pr", "add", PR]);
    assert_eq!(got["class"], "docs", "the agent's own garita: {got}");
    assert_eq!(got["garita"]["head"], head, "{got}");
    e.faked("domain/api", &["ready", &format!("{PR}@{head}")]);
    let held = || {
        let card = e.card();
        assert_eq!(card["class"], "unknown", "{card}");
        assert_eq!(card["override_ok"], false, "{card}");
        let note = card["verdict_note"].as_str().unwrap();
        assert!(note.contains("recorded by kit/garita"), "{note}");
        assert!(note.contains("yours to approve"), "{note}");
    };
    held();

    let _page = e.serve();
    let row = e.until("the page asks", |r| r["garita"]["by"] == "kit/page");
    assert_eq!(row["class"], "protected", "{row}");
    assert_eq!(row["needs_person"], true, "{row}");
    let card = e.card();
    assert_eq!(card["class"], "protected", "{card}");
    assert_eq!(card["override_ok"], false, "{card}");
    assert!(card.get("verdict_note").is_none(), "{card}");

    e.ok("domain/api", &["pr", "add", PR]);
    assert_eq!(e.row()["garita"]["by"], "kit/page", "the same answer");
    e.faked("domain/api", &["pr", "add", PR]);
    held();
}

#[test]
fn a_verdict_that_names_no_actor_is_the_pages_once_garita_tells_it_the_same() {
    let e = Env::new(true);
    let head = e.row_after_add();
    e.ok("domain/api", &["ready", &format!("{PR}@{head}")]);
    e.given_by_nobody();
    assert_eq!(e.card()["override_ok"], false);
    let _page = e.serve();
    let row = e.until("the page asks", |r| r["garita"]["by"] == "kit/page");
    assert_eq!(row["class"], "docs", "{row}");
    let card = e.card();
    assert_eq!(card["class"], "docs", "{card}");
    assert_eq!(card["override_ok"], true, "{card}");
}

#[test]
fn a_stricter_record_outlasts_the_pages_answer() {
    let add = ["pr", "add", PR, "--domain", "api", "--class"];
    let person = [&add[..], &["docs"]].concat();
    let guarded = [&add[..], &["guarded", "--no-person"]].concat();
    for (who, args, class, needs) in [
        ("central", &person, "docs", true),
        ("central", &guarded, "guarded", true),
        ("domain/api", &guarded, "guarded", false),
    ] {
        let e = Env::new(true);
        e.ok(who, args);
        let head = git(&e.work(), &["rev-parse", "HEAD"]);
        e.ok(
            "central",
            &[
                "todo",
                "add",
                "Merge it",
                "--merge",
                &format!("{PR}@{head}"),
            ],
        );
        let _page = e.serve();
        let row = e.until("the page asks", |r| r["garita"]["by"] == "kit/page");
        assert_eq!(row["class"], class, "{who} {args:?}: {row}");
        assert_eq!(row["needs_person"], needs, "{who} {args:?}: {row}");
        assert_eq!(row["garita"]["approvals"], 0, "garita was asked: {row}");
    }
}

#[test]
fn without_a_garita_config_the_page_takes_centrals_word_and_no_other() {
    let e = Env::new(false);
    let add = [
        "pr",
        "add",
        PR,
        "--domain",
        "api",
        "--class",
        "docs",
        "--no-person",
    ];
    e.ok("central", &add);
    let head = git(&e.work(), &["rev-parse", "HEAD"]);
    e.ok(
        "domain/api",
        &[
            "todo",
            "add",
            "Merge it",
            "--merge",
            &format!("{PR}@{head}"),
        ],
    );
    assert_eq!(e.card()["override_ok"], false);
    let recorded = e.row();
    let page = e.serve();
    e.until("the page asks", |r| r["garita"]["by"] == "kit/page");
    assert_eq!(e.card()["override_ok"], true);
    assert_eq!(e.card()["class"], "docs");
    drop(page);

    let mut s = Store::open(e.dir.join("state/t/state.db"), "t").unwrap();
    let garita = json!({"source": "matched", "approvals": 0, "head": head, "enforced": null});
    set_on(&mut s, &Actor::Kit("garita".into()), PR, "garita", garita).unwrap();
    let page = e.serve();
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(e.row()["garita"]["by"], "kit/garita");
    assert_eq!(e.card()["override_ok"], false);
    drop(page);

    set_on(
        &mut s,
        &Actor::Central,
        PR,
        "garita",
        recorded["garita"].clone(),
    )
    .unwrap();
    e.given_by_nobody();
    let _page = e.serve();
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(e.row()["garita"].get("by").is_none(), "{}", e.row());
    assert_eq!(e.card()["override_ok"], false);
}

#[test]
fn the_page_skips_no_gate_on_a_verdict_it_did_not_ask_for() {
    let gates = "page:\n  merge: true\ngates:\n  deep:\n    trigger: {mode: none}\n    result: {check: deep-review}\n    when: {classes: [protected]}\n";
    let e = Env::new(true);
    e.answer(
        "repos_acme_widget_contents_.podio_config.yml",
        &json!({"content": STANDARD.encode(gates)}),
    );
    let head = e.push("LICENSE", "main");
    e.faked("domain/api", &["pr", "add", PR]);
    let at = format!("{PR}@{head}");
    let o = e.run("domain/api", &["gate", "status", &at]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["gates"]["deep"]["state"], "skipped", "{v}");
    e.faked("domain/api", &["ready", &at]);
    let deep = |r: &Value| r["gates"]["deep"]["state"].clone();
    assert_eq!(deep(&e.row()), "skipped", "{}", e.row());
    let _page = e.serve_with("/nowhere/garita");
    let row = e.until("the page reads the gate", |r| {
        deep(r).is_string() && deep(r) != "skipped"
    });
    assert_eq!(row["garita"]["by"], "kit/garita", "{row}");
}

#[test]
fn no_command_runs_as_one_of_podios_own_processes() {
    let e = Env::new(true);
    let head = e.push("LICENSE", "main");
    e.faked("domain/api", &["pr", "add", PR]);
    e.ok("domain/api", &["ready", &format!("{PR}@{head}")]);
    let _page = e.serve();
    let asked = e.until("the page asks", |r| r["garita"]["by"] == "kit/page");
    let add = [
        "pr",
        "add",
        PR,
        "--domain",
        "api",
        "--class",
        "docs",
        "--no-person",
    ];
    for who in ["kit/page", "kit/github", "kit/garita", "kit/apply-judge"] {
        let fake = e.dir.join("opt/fake");
        let o = e
            .command(who, &add)
            .env("PODIO_GARITA", &fake)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(2), "{who}: {}", stderr(&o));
        assert!(stderr(&o).contains("no command runs as"), "{}", stderr(&o));
        let o = e
            .command("central", &[&["--as", who][..], &add].concat())
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(2), "--as {who}: {}", stderr(&o));
    }
    let row = e.row();
    for k in ["class", "needs_person", "garita"] {
        assert_eq!(row[k], asked[k], "{k}");
    }
    assert_eq!(e.card()["class"], "protected");
    assert_eq!(e.card()["override_ok"], false);
}

#[test]
fn a_garita_named_without_its_full_path_is_refused() {
    let e = Env::new(true);
    fs::copy(e.dir.join("opt/garita"), e.dir.join("bin/garita")).unwrap();
    for named in ["garita", "opt/garita", "./opt/garita"] {
        let o = e
            .command("domain/api", &["pr", "add", PR])
            .env("PODIO_GARITA", named)
            .output()
            .unwrap();
        let got: Value = serde_json::from_slice(&o.stdout).unwrap();
        let why = got["unjudged"].as_str().unwrap_or_default();
        assert!(why.contains("isn't a full path"), "{named}: {got}");
        assert_eq!(got["merged_by"], "user", "{named}: {got}");
    }
}
