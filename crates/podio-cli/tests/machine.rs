#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::Store;
use serde_json::{json, Value};

/// A throwaway HOME with a `bin` folder put first on PATH, for fake ssh and friends.
struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-machine-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        Home(dir)
    }

    fn script(&self, name: &str, body: &str) {
        let p = self.0.join("bin").join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn podio(&self, args: &[&str]) -> Output {
        let path = format!(
            "{}:{}",
            self.0.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env("HOME", &self.0)
            .env("PATH", path)
            .env("PODIO_STATE_ROOT", self.0.join("state"))
            .env("PODIO_SPOOL", self.0.join("spool"))
            .env("PODIO_VIA", "local")
            .env_remove("PODIO_STATE_FILE")
            .env_remove("PODIO_FALLBACK")
            .env_remove("PODIO_SCOPE")
            .env_remove("PODIO_ACTOR")
            .env_remove("PODIO_HOSTS_FILE")
            .env_remove("PODIO_KIT")
            .output()
            .unwrap()
    }

    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn json_of(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)))
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn hosts_probe_each_machine_over_ssh() {
    let h = Home::new();
    h.write(
        ".config/podio/hosts.json",
        r#"[{"name": "a", "ssh": "box-a"}, {"name": "b", "ssh": "box-b"}]"#,
    );
    h.script(
        "ssh",
        r#"for host; do :; done
case "$*" in
  *box-a*) cat >/dev/null; printf 'host=a\nuptime=2 days\ndisk /=/ 50 100\nt3=1.0\n' ;;
  *) echo "no route" >&2; exit 255 ;;
esac"#,
    );
    let o = h.podio(&["hosts", "--json"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let v = json_of(&o);
    assert_eq!(v["hosts"][0]["reachable"], true);
    assert_eq!(v["hosts"][0]["t3"], "1.0");
    assert_eq!(v["hosts"][0]["disks"]["/"]["free_gb"], 50);
    assert_eq!(
        v["hosts"][1],
        json!({"name": "b", "reachable": false, "error": "no route"})
    );
    assert_eq!(v["t3_versions_match"], true);
    let text = String::from_utf8(h.podio(&["hosts"]).stdout).unwrap();
    assert_eq!(
        text,
        "a: up 2 days, t3 1.0, / 50G free, served []\nb: UNREACHABLE (no route)\n"
    );
}

#[test]
fn security_set_tightens_freely_and_refuses_loosening_once_a_passkey_exists() {
    let h = Home::new();
    let o = h.podio(&["security", "set", "page_auth", "passkey"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        json_of(&o),
        json!({"key": "page_auth", "from": "off", "to": "passkey", "scope": "machine"})
    );
    let mode = fs::metadata(h.0.join(".config/podio/security.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    h.write(
        ".config/podio/passkeys.json",
        r#"{"credentials": [{"id": "k1"}]}"#,
    );
    let o = h.podio(&["security", "set", "page_auth", "off"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("loosens security while a passkey exists"));
    let o = h.podio(&["security", "set", "github_reads", "app"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let show = json_of(&h.podio(&["security", "show"]));
    assert_eq!(show["effective"]["page_auth"], "passkey");
    assert_eq!(show["effective"]["github_reads"], "app");
    assert_eq!(show["passkeys"], 1);
    assert_eq!(show["scope"], Value::Null);
}

#[test]
fn a_scope_setting_is_logged_in_that_scope_and_only_with_the_flag() {
    let h = Home::new();
    let store = h.0.join("state/demo/state.db");
    drop(Store::open(&store, "demo").unwrap());
    let o = h.podio(&[
        "security",
        "set",
        "bypass_warning",
        "warn",
        "--scope",
        "demo",
    ]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(json_of(&o)["scope"], "demo");
    let s = Store::open_read_only(&store, "demo").unwrap();
    let ev = s.events(Some("security.changed"), 0).unwrap();
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].actor, "kit/cli");
    let o = Command::new(env!("CARGO_BIN_EXE_podio"))
        .args(["security", "show"])
        .env("HOME", &h.0)
        .env("PODIO_SCOPE", "demo")
        .env_remove("PODIO_FALLBACK")
        .output()
        .unwrap();
    let v = json_of(&o);
    assert_eq!(v["scope"], Value::Null, "PODIO_SCOPE alone is not --scope");
    assert_eq!(v["effective"]["bypass_warning"], "info");
}

#[test]
fn doctor_reports_what_is_missing_and_exits_1() {
    let h = Home::new();
    let o = h.podio(&["doctor"]);
    assert_eq!(o.status.code(), Some(1));
    let v = json_of(&o);
    let names: Vec<&str> = v["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["check"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"kit found"), "{names:?}");
    assert!(names.contains(&"hosts.json"), "{names:?}");
    assert!(names.contains(&"prompt central.md parses"), "{names:?}");
}

#[test]
fn doctor_passes_the_kit_checks_on_a_good_kit() {
    let h = Home::new();
    for f in [
        "central.md",
        "domain.md",
        "deploy.md",
        "host.md",
        "prompt-profiles/code.md",
    ] {
        h.write(&format!(".config/podio/kit/{f}"), "{{NAME: who}}\n");
    }
    h.write(".config/podio/kit/common.md", "rules\n");
    h.write(".config/podio/hosts.json", "[]");
    let v = json_of(&h.podio(&["doctor"]));
    let failed: Vec<&str> = v["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["check"].as_str().unwrap())
        .collect();
    assert!(
        !failed
            .iter()
            .any(|f| f.starts_with("prompt") || *f == "kit found" || *f == "hosts.json"),
        "{failed:?}"
    );
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", stderr(&o));
}

#[test]
fn kit_push_pushes_and_fast_forwards_each_host() {
    let h = Home::new();
    let remote = h.0.join("remote.git");
    let kit = h.0.join("code/kit");
    fs::create_dir_all(&kit).unwrap();
    git(&h.0, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    git(&kit, &["init", "-q"]);
    h.write("code/kit/orchestration/common.md", "x\n");
    git(&kit, &["add", "."]);
    git(&kit, &["commit", "-q", "-m", "x"]);
    git(&kit, &["remote", "add", "origin", remote.to_str().unwrap()]);
    let head = String::from_utf8(
        Command::new("git")
            .args(["rev-parse", "--short", "HEAD"])
            .current_dir(&kit)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    h.write(
        ".config/podio/hosts.json",
        r#"[{"name": "far", "ssh": "far"}, {"name": "here", "local": true, "ssh": "here"}, {"name": "old", "ssh": "old"}]"#,
    );
    let script = format!(
        "for a; do last=\"$a\"; done\necho \"$last\" >> \"$HOME/ssh.log\"\ncase \"$*\" in *far*) echo {} ;; *) echo stale ;; esac",
        head.trim()
    );
    h.script("ssh", &script);
    let o = Command::new(env!("CARGO_BIN_EXE_podio"))
        .args(["kit", "push"])
        .env("HOME", &h.0)
        .env(
            "PATH",
            format!(
                "{}:{}",
                h.0.join("bin").display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .env("PODIO_KIT", kit.join("orchestration"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("PODIO_FALLBACK")
        .env_remove("PODIO_HOSTS_FILE")
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "old is behind: {}", stderr(&o));
    let v = json_of(&o);
    assert_eq!(v["head"], head.trim());
    assert_eq!(
        v["hosts"].as_array().unwrap().len(),
        2,
        "local hosts are skipped"
    );
    assert_eq!(
        v["hosts"][0],
        json!({"name": "far", "ok": true, "head": head.trim()})
    );
    let log = fs::read_to_string(h.0.join("ssh.log")).unwrap();
    assert!(log.contains("git -C ~/code/kit pull -q --ff-only"), "{log}");
}
