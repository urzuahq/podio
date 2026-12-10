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

    fn run(&self, args: &[&str], stdin: &str) -> Output {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("FAKE_GH_ORIGINS", self.dir.join("origins"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_ACTOR", "central")
            .env("PODIO_FALLBACK", "/bin/false")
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
        json!({"repo": e.checkout("web"), "branch": "rfc-9", "record": RECORD, "id": "RFC-9",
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
