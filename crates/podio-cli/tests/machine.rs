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
    h.script("sudo", "exit 1");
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
    h.script("sudo", "exit 1");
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

impl Home {
    fn podio_env(&self, args: &[&str], env: &[(&str, &str)], stdin: Option<&str>) -> Output {
        use std::io::Write;
        let path = format!(
            "{}:{}",
            self.0.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
        c.args(args)
            .env("HOME", &self.0)
            .env("PATH", path)
            .env("PODIO_STATE_ROOT", self.0.join("state"))
            .env_remove("PODIO_STATE_FILE")
            .env_remove("PODIO_FALLBACK")
            .env_remove("PODIO_SCOPE")
            .env_remove("PODIO_ACTOR")
            .env_remove("PODIO_KIT")
            .envs(env.iter().copied())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        let mut pipe = child.stdin.take().unwrap();
        if let Some(s) = stdin {
            pipe.write_all(s.as_bytes()).unwrap();
        }
        drop(pipe);
        child.wait_with_output().unwrap()
    }
}

#[test]
fn status_check_write_url_and_off() {
    let h = Home::new();
    let bad = h.podio_env(&["status", "check", "-"], &[], Some(r#"{"scope": "x"}"#));
    assert_eq!(bad.status.code(), Some(1));
    assert_eq!(
        json_of(&bad),
        json!({"ok": false, "errors": ["headline: required string", "updated: required string", "updated: must be ISO 8601"]})
    );
    let o = h.podio_env(&["status", "write", "demo", "-"], &[], Some("{}"));
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("run `podio status init demo`"),
        "{}",
        stderr(&o)
    );
    let dir = h.0.join("state/demo");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(".orch.json"),
        r#"{"scope": "demo", "port": 8790, "url": "https://box.ts.net:8790"}"#,
    )
    .unwrap();
    let o = h.podio_env(
        &["status", "write", "demo", "-"],
        &[],
        Some(r#"{"scope": "demo", "headline": "All good.", "needs_you": [{"title": "t"}]}"#),
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let v = json_of(&o);
    assert_eq!(v["url"], "https://box.ts.net:8790");
    assert_eq!(v["needs_you"], 1);
    let written: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("status.json")).unwrap()).unwrap();
    assert!(written["updated"].is_string(), "write stamps updated");
    let url = h.podio_env(&["status", "url", "demo"], &[], None);
    assert_eq!(
        String::from_utf8(url.stdout).unwrap(),
        "https://box.ts.net:8790\n"
    );
    let o = h.podio_env(&["status", "url"], &[], None);
    assert!(stderr(&o).contains("status url needs a scope"));
    h.script("systemctl", "echo \"$*\" >> \"$HOME/systemctl.log\"");
    h.script("devbox-serve", "echo \"$*\" >> \"$HOME/ds.log\"");
    let o = h.podio_env(&["status", "off", "demo", "--purge"], &[], None);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(json_of(&o), json!({"off": "demo", "purged": true}));
    assert!(!dir.exists());
    assert_eq!(
        fs::read_to_string(h.0.join("ds.log")).unwrap(),
        "off 8790\n"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn status_init_installs_the_service_and_exposes_the_port() {
    let h = Home::new();
    h.script("systemctl", "echo \"$*\" >> \"$HOME/systemctl.log\"");
    h.script("devbox-serve", "echo \"Serving on https://box.ts.net:$1\"");
    h.write(".config/podio/kit/status-page/index.html", "<html></html>");
    let o = h.podio_env(
        &["status", "init", "demo", "--port", "8791"],
        &[("PODIO_FALLBACK", "/opt/old-podio")],
        None,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let dir = h.0.join("state/demo");
    let v = json_of(&o);
    assert_eq!(
        v,
        json!({"scope": "demo", "port": 8791, "url": "https://box.ts.net:8791", "dir": dir.display().to_string()})
    );
    assert!(fs::symlink_metadata(dir.join("index.html"))
        .unwrap()
        .file_type()
        .is_symlink());
    let unit =
        fs::read_to_string(h.0.join(".config/systemd/user/orchestration-status-demo.service"))
            .unwrap();
    assert!(unit.contains(" serve demo --port 8791\n"), "{unit}");
    assert!(
        unit.contains("Environment=PODIO_FALLBACK=/opt/old-podio\n"),
        "{unit}"
    );
    let log = fs::read_to_string(h.0.join("systemctl.log")).unwrap();
    assert_eq!(
        log,
        "--user daemon-reload\n--user enable --now orchestration-status-demo\n--user restart orchestration-status-demo\n"
    );
    let status: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("status.json")).unwrap()).unwrap();
    assert_eq!(status["headline"], "Setting up.");
    assert_eq!(
        String::from_utf8(h.podio_env(&["status", "url", "demo"], &[], None).stdout).unwrap(),
        "https://box.ts.net:8791\n"
    );
}

#[test]
fn launch_starts_a_thread_with_the_filled_prompt_and_marks_it() {
    let h = Home::new();
    h.write("kit/domain.md", "Prompt for domain from {{VARS}}\n");
    h.write("kit/common.md", "");
    h.write("kit/prompt-profiles/code.md", "");
    h.script(
        "t3",
        "cat > \"$HOME/t3.stdin\"\necho \"$*\" > \"$HOME/t3.args\"\necho '{\"threadId\": \"mcp:abc-1\", \"title\": \"API\"}'",
    );
    let vars = h.0.join("scope/domain.json");
    let vars_arg = vars.to_str().unwrap();
    h.write("scope/domain.json", &json!({"VARS": vars_arg}).to_string());
    let kit = h.0.join("kit");
    let env = [("PODIO_KIT", kit.to_str().unwrap())];
    let dry = h.podio_env(
        &[
            "launch",
            "domain",
            "--vars",
            vars_arg,
            "--project",
            "/p",
            "--dry-run",
        ],
        &env,
        None,
    );
    assert!(dry.status.success(), "{}", stderr(&dry));
    let v = json_of(&dry);
    assert_eq!(
        v["argv"].as_array().unwrap()[1..],
        ["thread", "start", "/p", "-", "--json"]
    );
    let o = h.podio_env(
        &[
            "launch",
            "domain",
            "--vars",
            vars_arg,
            "--project",
            "/p",
            "--title",
            "API",
        ],
        &env,
        None,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let v = json_of(&o);
    assert_eq!(v["threadId"], "mcp:abc-1");
    assert_eq!(
        v["next"],
        "In the T3 app, set this thread to full access and pin it; t3 thread start sets neither."
    );
    let canon = vars.canonicalize().unwrap();
    assert_eq!(
        fs::read_to_string(h.0.join("t3.stdin")).unwrap(),
        format!(
            "<!-- orch-prompt tier=domain vars={} -->\nPrompt for domain from {vars_arg}\n\n",
            canon.display()
        )
    );
    assert!(fs::read_to_string(h.0.join("t3.args"))
        .unwrap()
        .contains("--title API"));
    let mark: Value =
        serde_json::from_str(&fs::read_to_string(h.0.join("state/marks/mcp_abc-1.json")).unwrap())
            .unwrap();
    assert_eq!(mark["tier"], "domain");
    assert_eq!(mark["thread"], "mcp:abc-1");
    assert_eq!(mark["vars"], canon.display().to_string());
}

#[test]
fn launch_stops_when_the_prompt_does_not_fill() {
    let h = Home::new();
    h.write("kit/domain.md", "Hello {{NAME}}\n");
    h.write("kit/common.md", "");
    h.write("kit/prompt-profiles/code.md", "");
    let vars = h.write("v.json", "{}");
    h.script("t3", "echo should-not-run > \"$HOME/t3.ran\"");
    let kit = h.0.join("kit");
    let o = h.podio_env(
        &[
            "launch",
            "domain",
            "--vars",
            vars.to_str().unwrap(),
            "--project",
            "/p",
        ],
        &[("PODIO_KIT", kit.to_str().unwrap())],
        None,
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("unfilled"), "{}", stderr(&o));
    assert!(!h.0.join("t3.ran").exists());
}

#[test]
fn doctor_warns_on_the_rfc7_preconditions_where_a_status_page_runs() {
    let h = Home::new();
    h.script("sudo", "[ \"$*\" = \"-n true\" ] && exit 0; exit 1");
    h.script("id", "echo \"$(whoami) docker\"");
    h.write("state/demo/.orch.json", r#"{"port": 1}"#);
    let v = json_of(&h.podio(&["doctor"]));
    let warnings: Vec<&str> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect();
    assert!(
        warnings.iter().any(|w| w.contains("passwordless sudo")),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| w.contains("docker")),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| w.contains("no podio-page user")),
        "{warnings:?}"
    );
    assert_eq!(v["page_isolated"], false);
    let failed = v["failed"].as_array().unwrap();
    assert!(
        !failed
            .iter()
            .any(|c| c["check"].as_str().unwrap().contains("sudo")),
        "the preconditions warn, they don't fail"
    );
}

#[test]
fn doctor_leaves_page_isolation_out_where_no_page_runs() {
    let h = Home::new();
    h.script("sudo", "echo ran > \"$HOME/sudo-ran\"; exit 0");
    let v = json_of(&h.podio(&["doctor"]));
    assert_eq!(v["page_isolated"], Value::Null);
    assert_eq!(v["warnings"], json!([]));
    assert!(!h.0.join("sudo-ran").exists(), "no page, no sudo probe");
}

#[test]
fn page_install_prints_the_root_setup_for_each_status_page_and_runs_nothing() {
    let h = Home::new();
    h.write(
        "state/demo/.orch.json",
        r#"{"port": 8601, "url": "https://devbox.example.ts.net:8443/"}"#,
    );
    h.write("state/other/state.db", "");
    let o = h.podio(&["page", "install", "--print"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let s = String::from_utf8(o.stdout).unwrap();
    assert!(s.starts_with("#!/bin/sh\n"));
    assert!(
        s.contains("PODIO_PAGE_PORT=8601\nPODIO_PAGE_ORIGIN=https://devbox.example.ts.net:8443\n")
    );
    assert!(s.contains("d /run/podio/demo 2750 $AGENT podio-page -"));
    assert!(!s.contains("/run/podio/other"), "only scopes with a page");
    let sha = s
        .lines()
        .find_map(|l| l.strip_prefix("SHA256="))
        .unwrap()
        .to_string();
    assert_eq!(sha.len(), 64);
    assert!(s.contains(&format!("BIN=/usr/local/lib/podio/podio-{}\n", &sha[..12])));
    assert!(s.contains(&format!(
        "ExecStart=/usr/local/lib/podio/podio-{} serve %i",
        &sha[..12]
    )));

    let o = h.podio(&["page", "install", "demo"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(o.stdout.is_empty());
    assert!(stderr(&o).contains("--print"), "{}", stderr(&o));

    let o = h.podio(&["page", "install", "--print", "nope"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("podio status init nope"),
        "{}",
        stderr(&o)
    );

    let o = h.podio(&[
        "page",
        "install",
        "--print",
        "demo",
        "--origin",
        "https://podio.example.ts.net",
    ]);
    let s = String::from_utf8(o.stdout).unwrap();
    assert!(
        s.contains("PODIO_PAGE_ORIGIN=https://podio.example.ts.net\n"),
        "{s}"
    );
    let o = h.podio(&[
        "page",
        "install",
        "--print",
        "--origin",
        "http://evil.example",
    ]);
    assert_eq!(
        o.status.code(),
        Some(1),
        "an origin is https: {}",
        stderr(&o)
    );
}

#[test]
fn page_migrate_and_rollback_print_scripts_for_the_named_scopes() {
    let h = Home::new();
    h.write("state/demo/.orch.json", r#"{"port": 8601}"#);
    let m = h.podio(&["page", "migrate", "--print", "demo"]);
    assert_eq!(m.status.code(), Some(0), "{}", stderr(&m));
    let m = String::from_utf8(m.stdout).unwrap();
    assert!(m.contains("SCOPES='demo'\n"));
    assert!(m.contains("enable --now \"podio-page@$s.service\""));
    let r = h.podio(&["page", "rollback", "--print"]);
    assert_eq!(r.status.code(), Some(0), "{}", stderr(&r));
    let r = String::from_utf8(r.stdout).unwrap();
    assert!(
        r.contains("SCOPES='demo'\n"),
        "every scope with a page by default"
    );
    assert!(r.contains("enable --now \"orchestration-status-$s.service\""));
    let bad = h.podio(&["page", "migrate", "--print", "Bad Scope"]);
    assert_eq!(bad.status.code(), Some(1));
}
