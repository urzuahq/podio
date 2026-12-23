#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]
#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

const FAKE_GH: &str = r#"#!/bin/sh
o="$FAKE_GH_ORIGINS"
case "$1 $2" in
  "repo clone")
    git clone -q "$o/$3.git" "$4" || exit 1
    git -C "$4" remote set-url origin "https://github.com/$3.git"
    git -C "$4" config "url.$o/$3.git.insteadOf" "https://github.com/$3.git"
    exit 0 ;;
esac
if [ "$1" = api ]; then
  case "$2" in
    repos/*/*/contents/.podio/config.yml)
      repo=${2#repos/}; repo=${repo%/contents/*}
      text=$(git -C "$o/$repo.git" show main:.podio/config.yml 2>/dev/null | base64 -w0) || text=
      if [ -n "$text" ]; then printf '{"content": "%s"}\n' "$text"; exit 0; fi ;;
    repos/*/*)
      if [ "$3" = --jq ]; then echo main; exit 0; fi ;;
  esac
fi
echo "gh: Not Found (HTTP 404)" >&2
exit 1
"#;

struct Env {
    dir: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-cards-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["bin", "home", "state", "origins/acme", "work"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let gh = dir.join("bin/gh");
        fs::write(&gh, FAKE_GH).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        Env { dir }
    }

    /// A bare origin for acme/<name> with a record on main and on `rfc-9`, and `config` as its
    /// `.podio/config.yml` when given.
    fn repo(&self, name: &str, config: Option<&str>) {
        let origin = self.dir.join(format!("origins/acme/{name}.git"));
        let work = self.dir.join(format!("work/{name}"));
        git(
            &self.dir,
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        git(
            &self.dir,
            &["init", "-q", "-b", "main", work.to_str().unwrap()],
        );
        fs::create_dir_all(work.join("docs/rfc")).unwrap();
        fs::write(work.join("docs/rfc/RFC-9-plan.md"), "- Status: Proposed\n").unwrap();
        if let Some(c) = config {
            fs::create_dir_all(work.join(".podio")).unwrap();
            fs::write(work.join(".podio/config.yml"), c).unwrap();
        }
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "first"]);
        git(
            &work,
            &["push", "-q", origin.to_str().unwrap(), "main", "main:rfc-9"],
        );
    }

    fn podio(&self) -> Command {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
        c.env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("FAKE_GH_ORIGINS", self.dir.join("origins"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_ACTOR", "central")
            .env("PODIO_FALLBACK", "/bin/false");
        c
    }

    /// Runs the page until it has put every Apply card waiting on the judge to it.
    fn page_judges(&self) {
        let mut page = self
            .podio()
            .args(["serve", "--port", "0", "--origin", "https://page.test"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let waiting = || {
            self.ok(&["todo", "list", "--all"], "")
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["apply"]["judge"]["kind"] == "pending")
        };
        let start = std::time::Instant::now();
        while waiting() && start.elapsed() < std::time::Duration::from_secs(90) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let _ = page.kill();
        let _ = page.wait();
        assert!(!waiting(), "the page didn't judge the waiting cards");
    }

    fn run(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = self
            .podio()
            .args(args)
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

    fn ok(&self, args: &[&str], stdin: &str) -> Value {
        let o = self.run(args, stdin);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn refused(&self, args: &[&str], stdin: &str) -> String {
        let o = self.run(args, stdin);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        String::from_utf8_lossy(&o.stderr).into_owned()
    }

    fn checkout(&self, name: &str) -> String {
        self.dir
            .join("home/.local/share/orchestration/checkouts/acme")
            .join(name)
            .display()
            .to_string()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const WEB: &str =
    "page:\n  apply: true\n  accept:\n    decider:\n      \"\": Deciders\n      docs/rfc: Approvers\n";
const RECORD: &str = "docs/rfc/RFC-9-plan.md";

fn new_file(path: &str) -> String {
    format!("diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1 @@\n+x\n")
}

#[test]
fn an_accept_card_stores_the_record_and_its_fields() {
    let e = Env::new();
    e.repo("web", Some(WEB));
    e.ok(
        &[
            "todo",
            "add",
            "Accept RFC-9",
            "--accept",
            "github:acme/web",
            "rfc-9",
            "./docs//rfc/RFC-9-plan.md",
            "--set",
            "Supersedes: RFC-3",
            "--also",
            "docs/rfc/RFC-3-old.md",
            "Superseded-by: RFC-9",
        ],
        "",
    );
    let todos = e.ok(&["todo", "list"], "");
    assert_eq!(
        todos[0]["accept"],
        json!({"repo": e.checkout("web"), "github": "acme/web", "branch": "rfc-9", "record": RECORD, "id": "RFC-9",
               "set": [["Supersedes", "RFC-3"]],
               "also": [["docs/rfc/RFC-3-old.md", "Superseded-by", "RFC-9"]]})
    );
    let accept = [
        "todo",
        "add",
        "x",
        "--accept",
        "github:acme/web",
        "rfc-9",
        RECORD,
    ];
    let with = |extra: &[&'static str]| [&accept[..], extra].concat();
    assert_eq!(
        e.refused(&with(&["--set", "Approvers: me"]), ""),
        "podio: --set: Approvers is set by the Accept button itself\n",
        "the folder's decider field is the button's"
    );
    assert_eq!(
        e.refused(
            &[
                "todo",
                "add",
                "x",
                "--accept",
                "github:acme/web",
                "main",
                RECORD
            ],
            ""
        ),
        "podio: --accept: main is a default branch; the page pushes only to a working branch\n"
    );
    assert_eq!(
        e.refused(
            &[
                "todo",
                "add",
                "x",
                "--accept",
                "github:acme/web",
                "-b",
                RECORD
            ],
            ""
        ),
        "podio: --accept: '-b' is not a valid branch name\n"
    );
    assert_eq!(
        e.refused(&["todo", "add", "x", "--set", "Key: v"], ""),
        "podio: --set and --also go with --accept\n"
    );
}

#[test]
fn a_repo_without_page_accept_gets_no_accept_card() {
    let e = Env::new();
    e.repo("off", Some("page:\n  merge: true\n"));
    let err = e.refused(
        &[
            "todo",
            "add",
            "x",
            "--accept",
            "github:acme/off",
            "rfc-9",
            RECORD,
        ],
        "",
    );
    assert!(
        err.starts_with("podio: --accept: acme/off's .podio/config.yml doesn't set page.accept. The repo turns the Accept button on with"),
        "{err}"
    );
}

#[test]
fn an_apply_card_stores_the_patch_and_its_files() {
    let e = Env::new();
    e.repo("web", Some(WEB));
    let patch = new_file("docs/notes.md");
    e.ok(
        &[
            "todo",
            "add",
            "Apply",
            "--apply",
            "github:acme/web",
            "notes",
            "-",
        ],
        &patch,
    );
    let todos = e.ok(&["todo", "list"], "");
    let apply = &todos[0]["apply"];
    assert_eq!(apply["repo"], e.checkout("web"));
    assert_eq!(apply["branch"], "notes");
    assert_eq!(apply["patch"], patch);
    assert_eq!(apply["files"], json!(["docs/notes.md"]));
    assert_eq!(apply["sha256"].as_str().unwrap().len(), 64);
    let plain = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
    assert!(e
        .refused(
            &[
                "todo",
                "add",
                "x",
                "--apply",
                "github:acme/web",
                "notes",
                "-"
            ],
            plain
        )
        .starts_with("podio: --apply: only git-format patches are accepted"));
}

#[test]
fn a_repo_without_page_apply_may_only_turn_it_on() {
    let e = Env::new();
    e.repo("off", Some("page:\n  merge: true\n"));
    let enable = "diff --git a/.podio/config.yml b/.podio/config.yml\n--- a/.podio/config.yml\n+++ b/.podio/config.yml\n@@ -1,2 +1,3 @@\n page:\n   merge: true\n+  apply: true\n";
    let args = [
        "todo",
        "add",
        "Enable",
        "--apply",
        "github:acme/off",
        "enable-apply",
        "-",
    ];
    e.ok(&args, enable);
    let more = "diff --git a/.podio/config.yml b/.podio/config.yml\n--- a/.podio/config.yml\n+++ b/.podio/config.yml\n@@ -1,2 +1,3 @@\n page:\n-  merge: true\n+  merge: false\n+  apply: true\n";
    assert!(e
        .refused(&args, more)
        .contains("may change it only by adding page.apply: true and nothing else"));
    assert!(e
        .refused(&args, &new_file("src/a.txt"))
        .contains("doesn't set page.apply: true; a patch here must add it"));
}

#[test]
fn a_repo_without_config_may_only_add_one() {
    let e = Env::new();
    e.repo("bare", None);
    let args = [
        "todo",
        "add",
        "Bootstrap",
        "--apply",
        "github:acme/bare",
        "setup",
        "-",
    ];
    e.ok(&args, &new_file(".podio/config.yml"));
    let extra = format!("{}{}", new_file(".podio/config.yml"), new_file("src/a.txt"));
    assert!(e
        .refused(&args, &extra)
        .contains("by the bootstrap rule Apply may only touch .podio/config.yml and .garita/config.yaml until it has one; this patch also touches src/a.txt"));
}

/// A repo whose `page.apply_judge` runs `judge edit` (found on PATH) in `mode`: that judge keeps
/// each input it is given in `bin/judge.inputs`, runs `also`, prints `answer` and exits `code`.
fn judged(e: &Env, mode: &str, answer: &str, code: i32) {
    judged_doing(e, mode, answer, code, "");
}

fn judged_doing(e: &Env, mode: &str, answer: &str, code: i32, also: &str) {
    fs::write(
        e.dir.join("home/.gitconfig"),
        "[user]\n\tname = Judge Test\n\temail = judge@example.com\n",
    )
    .unwrap();
    let judge = e.dir.join("bin/judge");
    fs::write(
        &judge,
        format!("#!/bin/sh\ncat >> \"$0.inputs\"\necho >> \"$0.inputs\"\n{also}\nprintf '%s\\n' '{answer}'\nexit {code}\n"),
    )
    .unwrap();
    fs::set_permissions(&judge, fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = format!(
        "page:\n  apply: true\n  apply_judge:\n    command: \"judge edit\"\n    mode: {mode}\n"
    );
    e.repo("web", Some(&cfg));
}

const ALLOW: &str = r#"{"verdict":"allow","reason":"ci-pin: only moves the urzua pin to 0.4.30"}"#;
const ESCALATE: &str = r#"{"verdict":"escalate","reason":"needs-person: not a version update"}"#;

fn add_apply(e: &Env, patch: &str) -> Value {
    e.ok(
        &[
            "todo",
            "add",
            "Add notes",
            "--apply",
            "github:acme/web",
            "notes",
            "-",
        ],
        patch,
    )
}

fn inputs(e: &Env) -> Vec<Value> {
    fs::read_to_string(e.dir.join("bin/judge.inputs"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_judges_allow_applies_the_patch_and_files_no_card() {
    let e = Env::new();
    judged(&e, "on", ALLOW, 0);
    let added = add_apply(&e, &new_file("docs/notes.md"));
    // The agent's podio files the card and asks no judge: the page does.
    assert!(added.get("applied").is_none(), "{added}");
    assert!(!e.dir.join("bin/judge.inputs").exists());
    let todos = e.ok(&["todo", "list"], "");
    assert_eq!(todos[0]["apply"]["judge"]["kind"], "pending");
    assert_eq!(todos[0]["apply"]["github"], "acme/web");
    e.page_judges();
    // The judge was given urzua.judge/1 for the path: no text before, the patch's text after.
    let q = &inputs(&e)[0];
    assert_eq!(q["schema"], "urzua.judge/1");
    assert_eq!(q["path"], "docs/notes.md");
    assert_eq!(q["actor"], "agent");
    assert_eq!(q["before"], Value::Null);
    assert_eq!(q["after"], "x\n");
    assert!(q["diff"]
        .as_str()
        .unwrap()
        .starts_with("diff --git a/docs/notes.md"));
    assert_eq!(q["repo"]["head"].as_str().unwrap().len(), 40);
    assert_eq!(q["repo"]["remote"], "https://github.com/acme/web");
    // Pushed to the branch, as the domain's podio, saying the judge let it through.
    let origin = e.dir.join("origins/acme/web.git");
    let log = Command::new("git")
        .arg("-C")
        .arg(&origin)
        .args(["log", "-1", "--format=%H%n%B", "notes"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&log.stdout);
    assert!(log.contains("Applied-on-judge: todo "), "{log}");
    assert!(log.contains("Applied-by: page"), "{log}");
    // The task is settled, so no Apply card waits on the person.
    assert_eq!(e.ok(&["todo", "list"], ""), json!([]));
    let all = e.ok(&["todo", "list", "--all"], "");
    assert_eq!(all[0]["done_via"], "judge");
    assert_eq!(all[0]["apply"]["judge"]["kind"], "allow");
}

#[test]
fn an_escalation_is_an_apply_card_with_the_judges_reason() {
    let e = Env::new();
    judged(&e, "on", ESCALATE, 0);
    let patch = format!("{}{}", new_file("docs/a.md"), new_file("docs/b.md"));
    add_apply(&e, &patch);
    e.page_judges();
    // One input per path, and each path's reason on the card.
    assert_eq!(inputs(&e).len(), 2);
    let todos = e.ok(&["todo", "list"], "");
    let j = &todos[0]["apply"]["judge"];
    assert_eq!(j["kind"], "escalate");
    assert_eq!(
        j["reasons"],
        json!([
            "docs/a.md: needs-person: not a version update",
            "docs/b.md: needs-person: not a version update"
        ])
    );
    assert!(todos[0].get("done_at").is_none());
}

#[test]
fn an_allow_that_doesnt_hold_is_escalated_and_shadow_only_shows_it() {
    // An allow with a non-zero exit is not an allow.
    let e = Env::new();
    judged(&e, "on", ALLOW, 2);
    add_apply(&e, &new_file("docs/notes.md"));
    e.page_judges();
    let todos = e.ok(&["todo", "list"], "");
    assert_eq!(todos[0]["apply"]["judge"]["kind"], "escalate");
    // Shadow: the allow is kept on the card, and the person still applies it.
    let e = Env::new();
    judged(&e, "shadow", ALLOW, 0);
    add_apply(&e, &new_file("docs/notes.md"));
    e.page_judges();
    let todos = e.ok(&["todo", "list"], "");
    assert_eq!(todos[0]["apply"]["judge"]["kind"], "allow");
    assert_eq!(todos[0]["apply"]["judge"]["mode"], "shadow");
}

#[test]
fn a_branch_that_moves_while_the_judge_reads_it_is_left_to_the_person() {
    let e = Env::new();
    e.repo("seed", None);
    // While judging, someone pushes to the branch the judge read.
    let origin = e.dir.join("origins/acme/web.git");
    let push = format!(
        "git -C {} push -q {} main:notes 2>/dev/null",
        e.dir.join("work/seed").display(),
        origin.display()
    );
    judged_doing(&e, "on", ALLOW, 0, &push);
    add_apply(&e, &new_file("docs/notes.md"));
    e.page_judges();
    let todos = e.ok(&["todo", "list"], "");
    let err = &todos[0]["apply"]["judge"]["apply_error"];
    assert!(err.as_str().unwrap().contains("moved"), "{err}");
    assert!(todos[0].get("done_at").is_none());
    // A later note on the card, or the page running again, doesn't try the stored allow again.
    e.ok(&["todo", "note", &todos[0]["id"].to_string(), "seen"], "");
    e.page_judges();
    assert_eq!(inputs(&e).len(), 1);
}

#[test]
fn a_mode_change_escalates_without_asking_and_a_path_command_is_refused() {
    let e = Env::new();
    judged(&e, "on", ALLOW, 0);
    let exec = "diff --git a/run.sh b/run.sh\nnew file mode 100755\n--- /dev/null\n+++ b/run.sh\n@@ -0,0 +1 @@\n+x\n";
    add_apply(&e, exec);
    e.page_judges();
    let todos = e.ok(&["todo", "list"], "");
    assert_eq!(todos[0]["apply"]["judge"]["kind"], "escalate");
    assert!(!e.dir.join("bin/judge.inputs").exists());
    let e = Env::new();
    e.repo(
        "web",
        Some("page:\n  apply: true\n  apply_judge:\n    command: \"./node_modules/.bin/dak judge edit\"\n    mode: on\n"),
    );
    let err = e.refused(
        &[
            "todo",
            "add",
            "x",
            "--apply",
            "github:acme/web",
            "notes",
            "-",
        ],
        &new_file("docs/notes.md"),
    );
    assert!(err.contains("installed command on PATH"), "{err}");
}
