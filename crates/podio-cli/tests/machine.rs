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
    assert!(names.contains(&"hosts.json"), "{names:?}");
    assert!(
        !names
            .iter()
            .any(|n| *n == "kit found" || n.starts_with("prompt")),
        "podio's own prompts need no kit: {names:?}"
    );
}

#[test]
fn doctor_names_a_kit_that_is_not_there_and_a_kit_prompt_that_does_not_parse() {
    let h = Home::new();
    let failed = |kit: &str| -> Vec<String> {
        let o = Command::new(env!("CARGO_BIN_EXE_podio"))
            .arg("doctor")
            .env("HOME", &h.0)
            .env("PODIO_KIT", h.0.join(kit))
            .output()
            .unwrap();
        json_of(&o)["failed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["check"].as_str().unwrap().to_string())
            .collect()
    };
    let f = failed("nowhere");
    assert!(f.contains(&"kit found".to_string()), "{f:?}");
    h.write("kit/domain.local.md", "{{UNCLOSED\n");
    let f = failed("kit");
    assert!(f.contains(&"prompt domain.md parses".to_string()), "{f:?}");
    assert!(!f.contains(&"kit found".to_string()), "{f:?}");
    assert!(
        !f.contains(&"prompt central.md parses".to_string()),
        "{f:?}"
    );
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
        &[
            ("PODIO_FALLBACK", "/opt/old-podio"),
            ("PODIO_GARITA", "/opt/garita"),
        ],
        None,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let dir = h.0.join("state/demo");
    let v = json_of(&o);
    assert_eq!(
        v,
        json!({"scope": "demo", "port": 8791, "url": "https://box.ts.net:8791", "origins": ["https://box.ts.net:8791"], "dir": dir.display().to_string()})
    );
    assert!(
        fs::symlink_metadata(dir.join("index.html")).is_err(),
        "podio serve draws the page; no template is linked"
    );
    let unit =
        fs::read_to_string(h.0.join(".config/systemd/user/orchestration-status-demo.service"))
            .unwrap();
    assert!(
        unit.contains(" serve demo --port 8791 --origin https://box.ts.net:8791\n"),
        "{unit}"
    );
    assert!(
        unit.contains(
            "Environment=PODIO_FALLBACK=/opt/old-podio\nEnvironment=PODIO_GARITA=/opt/garita\n"
        ),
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
fn doctor_says_when_a_page_service_has_no_garita_that_runs() {
    let h = Home::new();
    h.write("state/demo/.orch.json", r#"{"port": 1}"#);
    h.script("garita", "true");
    let garita = h.0.join("bin/garita").display().to_string();
    let fix = |env: &str| {
        h.write("unit.txt", &format!("Environment=A=1 {env}\n"));
        h.script(
            "systemctl",
            "case \"$*\" in *show-environment*) echo \"PATH=$MANAGER_PATH\";; *) cat \"$HOME/unit.txt\";; esac",
        );
        let v = json_of(&h.podio(&["doctor"]));
        let failed = v["failed"].as_array().unwrap();
        let c = failed
            .iter()
            .find(|c| c["check"] == "status page demo names a garita that runs");
        c.map(|c| c["fix"].as_str().unwrap().to_string())
    };
    assert_eq!(fix(&format!("PODIO_GARITA={garita}")), None);
    let none = |env: &str| fix(env).is_some_and(|f| f.contains("names no garita and finds none"));
    assert!(none("PATH=/nonexistent"));
    assert_eq!(fix(&format!("PATH={}", h.0.join("bin").display())), None);
    fs::create_dir_all(h.0.join(".cargo/bin")).unwrap();
    fs::copy(&garita, h.0.join(".cargo/bin/garita")).unwrap();
    assert_eq!(fix("PATH=/nonexistent"), None);
    assert!(none("PATH=/nonexistent HOME=/nonexistent"));
    fs::remove_file(h.0.join(".cargo/bin/garita")).unwrap();
    assert!(none(""), "nor on the PATH it inherits");
    assert_eq!(fix("\nLoadState=not-found"), None);
    for bad in ["garita", "/nonexistent/garita"] {
        let got = fix(&format!("PODIO_GARITA={bad}")).unwrap();
        assert!(got.contains(&format!("is {bad}, which isn't")), "{got}");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn status_init_keeps_a_recorded_origin_and_prefers_an_explicit_one() {
    let h = Home::new();
    h.script("systemctl", "true");
    h.script(
        "devbox-serve",
        "echo \"Serving on https://other.ts.net:$1\"",
    );
    h.write(".config/podio/kit/status-page/index.html", "<html></html>");
    let unit =
        h.0.join(".config/systemd/user/orchestration-status-demo.service");
    let first = h.podio_env(
        &[
            "status",
            "init",
            "demo",
            "--port",
            "8791",
            "--origin",
            "https://a.ts.net:1",
        ],
        &[],
        None,
    );
    assert!(first.status.success(), "{}", stderr(&first));
    assert!(fs::read_to_string(&unit)
        .unwrap()
        .contains(" serve demo --port 8791 --origin https://a.ts.net:1\n"));
    let again = h.podio_env(&["status", "init", "demo"], &[], None);
    assert!(again.status.success(), "{}", stderr(&again));
    assert_eq!(json_of(&again)["origins"], json!(["https://a.ts.net:1"]));
    let two = h.podio_env(
        &[
            "status",
            "init",
            "demo",
            "--origin",
            "https://b.ts.net:2",
            "--origin",
            "https://a.ts.net:1",
        ],
        &[],
        None,
    );
    assert!(two.status.success(), "{}", stderr(&two));
    assert!(fs::read_to_string(&unit)
        .unwrap()
        .contains(" --origin https://b.ts.net:2 --origin https://a.ts.net:1\n"));
}

#[test]
#[cfg(target_os = "linux")]
fn status_init_refuses_when_no_origin_can_be_determined_and_writes_nothing() {
    let h = Home::new();
    h.script("systemctl", "echo \"$*\" >> \"$HOME/systemctl.log\"");
    h.write(".config/podio/kit/status-page/index.html", "<html></html>");
    let bin = h.0.join("bin");
    let no_tool = h.podio_env(
        &["status", "init", "demo", "--port", "8791"],
        &[("PATH", bin.to_str().unwrap())],
        None,
    );
    assert_eq!(no_tool.status.code(), Some(1));
    assert!(
        stderr(&no_tool).contains("no https origin"),
        "{}",
        stderr(&no_tool)
    );
    h.script("devbox-serve", "echo \"listening on http://127.0.0.1:$1\"");
    let plain = h.podio_env(&["status", "init", "demo", "--port", "8791"], &[], None);
    assert_eq!(plain.status.code(), Some(1));
    assert!(stderr(&plain).contains("--origin"), "{}", stderr(&plain));
    let bad = h.podio_env(
        &[
            "status",
            "init",
            "demo",
            "--port",
            "8791",
            "--origin",
            "http://box.ts.net",
        ],
        &[],
        None,
    );
    assert_eq!(bad.status.code(), Some(1));
    assert!(!h.0.join("state/demo").exists());
    assert!(!h.0.join(".config/systemd/user").exists());
    assert!(!h.0.join("systemctl.log").exists());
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
fn doctor_notes_a_box_nobody_sealed_and_fails_no_check_for_it() {
    // The record's place is fixed on purpose, so a sealed box can't show this.
    if std::path::Path::new("/etc/podio-page").exists() {
        return;
    }
    let h = Home::new();
    let v = json_of(&h.podio(&["doctor"]));
    let notes = v["notes"].as_array().unwrap();
    let n = notes
        .iter()
        .filter(|n| n.as_str().is_some_and(|n| n.contains("isn't isolated")))
        .count();
    assert_eq!(n, 1, "{v}");
    assert!(!v["failed"].to_string().contains("untrusted box"), "{v}");
}

#[test]
fn the_exec_tool_registers_in_both_of_the_main_accounts_configs() {
    let h = Home::new();
    h.script("node", "exit 0");
    h.write(".local/bin/podio", "#!/bin/sh\n");
    h.write(".claude.json", "{}");
    let o = json_of(&h.podio(&["cell", "--register"]));
    assert_eq!(o["accounts"].as_array().unwrap().len(), 1, "{o}");
    assert!(!o["not_there_yet"].to_string().contains(".claude/"), "{o}");

    // As left by a start with CLAUDE_CONFIG_DIR=~/.claude, holding an old copy of the tool.
    h.write(
        ".claude/.claude.json",
        r#"{"mcpServers": {"cell": {"command": "node", "args": ["old/cell.mjs"]}}}"#,
    );
    let failed = json_of(&h.podio(&["doctor"]))["failed"].to_string();
    assert!(
        failed.contains("registered in .claude/.claude.json"),
        "{failed}"
    );
    assert!(h.podio(&["cell", "--register"]).status.success());
    let text = fs::read_to_string(h.0.join(".claude/.claude.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let podio = h.0.join(".local/bin/podio").display().to_string();
    let own = serde_json::json!({"type": "stdio", "command": podio, "args": ["cell"]});
    assert_eq!(
        v["mcpServers"]["cell"], own,
        "nothing of the old copy stays"
    );

    // Claude's own `mcp add` writes the same entry with an empty env.
    let mut by_claude = v;
    by_claude["mcpServers"]["cell"]["env"] = serde_json::json!({});
    h.write(".claude/.claude.json", &by_claude.to_string());
    let failed = json_of(&h.podio(&["doctor"]))["failed"].to_string();
    assert!(!failed.contains("exec tool registered"), "{failed}");

    fs::rename(h.0.join(".claude"), h.0.join("dotclaude")).unwrap();
    std::os::unix::fs::symlink(h.0.join("dotclaude"), h.0.join(".claude")).unwrap();
    h.write("dotclaude/.claude.json", "{}");
    let failed = json_of(&h.podio(&["doctor"]))["failed"].to_string();
    assert!(
        failed.contains("dotclaude/.claude.json"),
        "a linked folder's file is named: {failed}"
    );
}

#[test]
fn wire_gives_every_account_the_same_setup() {
    let h = Home::new();
    h.script("node", "exit 0");
    h.write(".local/bin/podio", "#!/bin/sh\n");
    h.write(".claude.json", "{}");
    h.write(".claude-work/.claude.json", "{}");
    let was = r#"{"model": "m", "hooks": {"SessionStart": [{"matcher": "resume", "hooks": [{"type": "command", "command": "podio prompt-hook"}]}]}}"#;
    h.write(".claude-work/settings.json", was);
    let read = |p: &str| fs::read_to_string(h.0.join(p)).unwrap();
    let failing = || {
        json_of(&h.podio(&["doctor"]))["failed"]
            .to_string()
            .matches("hooks and permissions in")
            .count()
    };
    assert_eq!(failing(), 2);

    let dry = h.podio(&["wire", "--dry-run"]);
    assert!(dry.status.success(), "{}", stderr(&dry));
    assert_eq!(json_of(&dry)["settings"].as_array().unwrap().len(), 2);
    assert!(!h.0.join(".claude/settings.json").exists());
    assert_eq!(read(".claude-work/settings.json"), was);

    let o = h.podio(&["wire"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(read(".claude-work/settings.json.before-podio"), was);
    let main: Value = serde_json::from_str(&read(".claude/settings.json")).unwrap();
    let work: Value = serde_json::from_str(&read(".claude-work/settings.json")).unwrap();
    assert_eq!(main["hooks"], work["hooks"]);
    assert_eq!(main["permissions"], work["permissions"]);
    assert_eq!(work["model"], "m");
    assert!(read(".claude-work/.claude.json").contains("cell"));
    assert_eq!(failing(), 0);
    let again = json_of(&h.podio(&["wire"]));
    assert!(!again.to_string().contains("\"changed\":true"), "{again}");

    h.write(".claude-work/settings.json", r#"{"later": 1}"#);
    assert!(h.podio(&["wire"]).status.success());
    assert!(read(".claude-work/settings.json").contains("guard-hook"));
    assert_eq!(
        read(".claude-work/settings.json.before-podio"),
        was,
        "the copy from before podio stays"
    );

    h.write(".claude/settings.json", r#"{"disableAllHooks": true}"#);
    assert_eq!(failing(), 1);
}

#[test]
fn registering_the_exec_tool_keeps_every_other_number_exact() {
    let h = Home::new();
    h.script("node", "exit 0");
    h.write(".local/bin/podio", "#!/bin/sh\n");
    h.write(
        ".claude.json",
        r#"{"oauthAccount": {}, "lastCost": 0.21862175000000006}"#,
    );
    let f = h.0.join(".claude.json");
    let o = h.podio(&["cell", "--register"]);
    let text = fs::read_to_string(&f).unwrap();
    assert!(text.contains("podio"), "{o:?} {text}");
    assert!(text.contains("0.21862175000000006"), "{text}");
}

#[test]
fn the_exec_tool_registers_in_each_account_and_keeps_the_rest() {
    let h = Home::new();
    h.script("node", "exit 0");
    h.write(".local/bin/podio", "#!/bin/sh\n");
    h.write(
        ".claude.json",
        r#"{"zeta": 1, "mcpServers": {"cell": {"command": "node", "args": ["old/cell.mjs"]}, "x": {"command": "y"}}, "alpha": 2}"#,
    );
    let none = Home::new();
    none.script("node", "exit 0");
    none.write(".local/bin/podio", "#!/bin/sh\n");
    let o = none.podio(&["cell", "--register"]);
    assert!(!o.status.success() && stderr(&o).contains("start Claude once"));
    fs::create_dir_all(h.0.join(".claude-new")).unwrap();
    h.write(".claude-work/.claude.json", "{}");
    h.write(".claude-old.bak/.claude.json", "{}");
    fs::set_permissions(
        h.0.join(".claude.json"),
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let before = fs::read_to_string(h.0.join(".claude.json")).unwrap();
    let o = h.podio(&["cell", "--register", "--dry-run"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(json_of(&o)["accounts"].as_array().unwrap().len(), 2);
    let missing = json_of(&o)["not_there_yet"].to_string();
    assert!(missing.contains(".claude-new/.claude.json"), "{missing}");
    assert_eq!(
        fs::read_to_string(h.0.join(".claude.json")).unwrap(),
        before
    );

    let failed = json_of(&h.podio(&["doctor"]))["failed"].to_string();
    assert!(
        failed.contains("exec tool registered in .claude\""),
        "an old copy isn't this tool: {failed}"
    );
    assert!(h.podio(&["cell", "--register"]).status.success());
    let text = fs::read_to_string(h.0.join(".claude.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["mcpServers"]["cell"]["args"], serde_json::json!(["cell"]));
    assert_eq!(v["mcpServers"]["x"]["command"], "y");
    assert!(text.find("zeta") < text.find("alpha"), "order kept: {text}");
    let mode =
        std::os::unix::fs::MetadataExt::mode(&fs::metadata(h.0.join(".claude.json")).unwrap());
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        fs::read_to_string(h.0.join(".claude-old.bak/.claude.json")).unwrap(),
        "{}"
    );
    let failed = json_of(&h.podio(&["doctor"]))["failed"].to_string();
    assert!(!failed.contains("exec tool registered"), "{failed}");
    let again = json_of(&h.podio(&["cell", "--register"]));
    assert_eq!(again["accounts"][0]["changed"], false, "{again}");
}

#[test]
fn a_terminated_cell_starts_nothing_more() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: no node");
        return;
    }
    let h = Home::new();
    let after = h.0.join("after");
    let code = format!(
        "// @exec: {{\"yield_time_ms\": 300}}\ntry {{ await tools.sh('sleep 20'); }} catch (e) {{}}\ntry {{ await tools.sh('touch {}'); }} catch (e) {{ text(e.outcome); }}",
        after.display()
    );
    let call = |id: u32, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let mut child = Command::new("node")
        .args(["--input-type=module", "-e"])
        .arg(
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kit/cell.mjs"))
                .unwrap(),
        )
        .env("HOME", &h.0)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    let mut from = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut ask = |v: Value| -> String {
        use std::io::{BufRead, Write};
        writeln!(to, "{v}").unwrap();
        let mut line = String::new();
        from.read_line(&mut line).unwrap();
        line
    };
    let started = ask(call(1, "exec", json!({"code": code})));
    assert!(started.contains("c1"), "{started}");
    let stopped = ask(call(2, "wait", json!({"cell_id": "c1", "terminate": true})));
    assert!(stopped.contains("terminated"), "{stopped}");
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert!(!after.exists(), "the next command never ran");
    let _ = child.kill();
    let _ = child.wait();
}

/// What a cell server answers to each of `asks`, in order.
fn cell_answers(home: &Home, asks: &[Value]) -> Vec<Value> {
    cell_answers_as(home, "t-one", asks)
}

fn cell_answers_as(home: &Home, thread: &str, asks: &[Value]) -> Vec<Value> {
    use std::io::{BufRead, Write};
    let mut child = Command::new("node")
        .args(["--input-type=module", "-e"])
        .arg(
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kit/cell.mjs"))
                .unwrap(),
        )
        .env("HOME", &home.0)
        .env("PODIO_STATE_ROOT", home.0.join("state"))
        .env("T3CODE_THREAD_ID", thread)
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    let mut from = std::io::BufReader::new(child.stdout.take().unwrap());
    let out = asks
        .iter()
        .map(|v| {
            writeln!(to, "{v}").unwrap();
            let mut line = String::new();
            from.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        })
        .collect();
    let _ = child.kill();
    let _ = child.wait();
    out
}

#[test]
fn claude_loads_the_cell_from_the_start_and_sees_all_of_what_it_says() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: no node");
        return;
    }
    let a = cell_answers(
        &Home::new(),
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        ],
    );
    // Claude Code cuts what loads at the start of a session at this many characters.
    let fits = |v: &Value| (1..=4096).contains(&v.as_str().unwrap().chars().count());
    assert!(fits(&a[0]["result"]["instructions"]), "{}", a[0]);
    for t in a[1]["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["_meta"]["anthropic/alwaysLoad"], true, "{t}");
        assert!(fits(&t["description"]), "{t}");
    }
}

#[test]
fn a_retry_makes_only_the_calls_that_failed() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: no node");
        return;
    }
    let h = Home::new();
    let dir = h.0.display().to_string();
    // Ten calls that leave a mark each; the seventh fails until `ready` is there. One times out.
    let code = format!(
        r#"const r = await Promise.allSettled([...Array(10).keys()].map((i) => tools.sh({{ cwd: "{dir}", command: `echo ${{i}} >> made; [ ${{i}} != 7 ] || [ -e ready ]` }})));
text(r.map((x) => x.value.code).join(""));
try {{ await tools.sh({{ cwd: "{dir}", command: "echo slow >> made; sleep 5", timeout_ms: 200 }}); }} catch (e) {{ text(e.outcome); }}
if (r.some((x) => x.value.code)) throw new Error("one failed");"#
    );
    let call = |id: u32, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let ready = json!({"code": format!("await tools.sh('touch {dir}/ready')")});
    let a = cell_answers(
        &h,
        &[
            call(1, "exec", json!({"code": code, "title": "ten marks"})),
            call(2, "exec", ready),
            call(3, "retry", json!({"cell_id": "c1"})),
            call(4, "retry", json!({"cell_id": "c3", "unknown_too": true})),
            call(5, "retry", json!({"cell_id": "c99"})),
        ],
    );
    let said = |i: usize| {
        a[i]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(
        said(0).starts_with("0000000100\nunknown") && said(0).contains("retry with cell_id"),
        "{}",
        said(0)
    );
    assert_eq!(a[0]["result"]["isError"], true);
    assert!(said(2).starts_with("0000000000\nunknown"), "{}", said(2));
    assert_eq!(a[4]["result"]["isError"], true, "{}", a[4]);
    let made = fs::read_to_string(h.0.join("made")).unwrap();
    let times = |w: &str| made.lines().filter(|l| *l == w).count();
    assert_eq!(
        (times("7"), times("3")),
        (2, 1),
        "only the failed one ran again: {made}"
    );
    assert_eq!(times("slow"), 2, "the unknown one only when asked: {made}");

    // Another server, as after a restart, finds the first run by its full id.
    let runs = json_of(&h.podio(&["cell", "--runs"]));
    let first = runs
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == "ten marks" && r["retry_of"].is_null())
        .unwrap();
    assert_eq!(
        (&first["calls"], &first["failed"]),
        (&json!(11), &json!(2)),
        "{first}"
    );
    let id = first["run"].as_str().unwrap();
    let retry = [call(1, "retry", json!({"cell_id": id}))];
    let other = cell_answers_as(&h, "t-two", &retry);
    assert!(
        other[0].to_string().contains("another thread"),
        "{}",
        other[0]
    );
    let again = cell_answers(&h, &retry);
    let nameless = [
        call(
            1,
            "exec",
            json!({"code": "await tools.sh('exit 1')", "title": "nameless"}),
        ),
        call(2, "retry", json!({"cell_id": "c1"})),
    ];
    let own = cell_answers_as(&h, "", &nameless);
    assert_eq!(own[1]["result"]["isError"], false, "{}", own[1]);
    let runs = json_of(&h.podio(&["cell", "--runs"]));
    let theirs = runs
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == "nameless")
        .unwrap();
    let other = cell_answers_as(
        &h,
        "",
        &[call(1, "retry", json!({"cell_id": theirs["run"]}))],
    );
    assert!(
        other[0].to_string().contains("another thread"),
        "{}",
        other[0]
    );
    assert!(again[0].to_string().contains("0000000000"), "{}", again[0]);
    let after = fs::read_to_string(h.0.join("made")).unwrap();
    assert_eq!(
        after,
        format!("{made}7\n"),
        "what worked is answered from the record"
    );

    let full = json_of(&h.podio(&["cell", "--runs", id]));
    assert_eq!(full["source"], code);
    assert_eq!(full["calls"][7]["outcome"], "exit 1", "{full}");
    assert_eq!(full["calls"][10]["outcome"], "unknown", "{full}");
    assert!(!h.podio(&["cell", "--runs", "../../x"]).status.success());
}

#[test]
fn a_cells_commands_run_the_shells_startup_file_once() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: no node");
        return;
    }
    let h = Home::new();
    h.write(
        ".bashrc",
        "echo ran >> \"$HOME/startups\"\nexport PATH=\"$HOME/mine:$PATH\"\n",
    );
    let code = "const r = await Promise.all([...Array(40)].map(() => tools.sh('echo $PATH'))); text(r.every((x) => x.stdout.includes('/mine:')))";
    let a = cell_answers(
        &h,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "exec", "arguments": {"code": code}}}),
        ],
    );
    assert_eq!(a[0]["result"]["content"][0]["text"], "true", "{}", a[0]);
    let ran = fs::read_to_string(h.0.join("startups")).unwrap();
    assert_eq!(ran.lines().count(), 1, "{ran}");
}

#[test]
fn a_cell_edits_a_file_only_when_each_text_is_there_once() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: no node");
        return;
    }
    let h = Home::new();
    let filler = "é".repeat(100_000);
    h.write("a.txt", &format!("one two two {filler}\n"));
    let path = h.0.join("a.txt").display().to_string();
    let edit = |id: u32, edits: Value| {
        let code = format!(
            "text(await tools.edit({}));",
            json!({"path": path, "edits": edits})
        );
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "exec", "arguments": {"code": code}}})
    };
    let a = cell_answers(
        &h,
        &[
            edit(
                1,
                json!([{"old": "one", "new": "1"}, {"old": "two", "new": "2"}]),
            ),
            edit(
                2,
                json!([{"old": "one", "new": "$& 1"}, {"old": "two two", "new": "2"}]),
            ),
        ],
    );
    assert_eq!(a[0]["result"]["isError"], true, "{}", a[0]);
    assert!(a[0].to_string().contains("found 2 times"), "{}", a[0]);
    assert_eq!(a[1]["result"]["isError"], false, "{}", a[1]);
    let now = fs::read_to_string(h.0.join("a.txt")).unwrap();
    let head: String = now.chars().take(20).collect();
    assert!(now == format!("$& 1 2 {filler}\n"), "{head}");
    let left = fs::read_dir(&h.0).unwrap().flatten();
    let left: Vec<_> = left
        .map(|e| e.file_name())
        .filter(|n| n.to_string_lossy().contains(".podio-"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn doctor_runs_a_cell_rather_than_trusting_the_config() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: no node");
        return;
    }
    let h = Home::new();
    let failed = || json_of(&h.podio(&["doctor"]))["failed"].to_string();
    h.write(".claude.json", "{}");
    h.write(".local/bin/podio", "#!/bin/sh\n");
    fs::set_permissions(
        h.0.join(".local/bin/podio"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    assert!(failed().contains("ran no cell"), "{}", failed());
    let real = format!("#!/bin/sh\nexec '{}' \"$@\"\n", env!("CARGO_BIN_EXE_podio"));
    h.write(".local/bin/podio", &real);
    assert!(!failed().contains("code mode runs a cell"), "{}", failed());
}

/// The failed `podio doctor` checks about git's login, run with `GIT_CONFIG_GLOBAL` as `global`.
fn git_login_failures(h: &Home, global: Option<&Path>) -> Vec<Value> {
    git_login_failures_with(h, global, &[("GIT_CONFIG_NOSYSTEM", "1")])
}

fn git_login_failures_with(h: &Home, global: Option<&Path>, env: &[(&str, &str)]) -> Vec<Value> {
    let v = doctor_with(h, global, env);
    let mut failed = v["failed"].as_array().unwrap().clone();
    failed.retain(|c| c["check"].as_str().unwrap().starts_with("git in "));
    failed
}

fn doctor_with(h: &Home, global: Option<&Path>, env: &[(&str, &str)]) -> Value {
    let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
    c.arg("doctor")
        .env("HOME", &h.0)
        .env("PODIO_STATE_ROOT", h.0.join("state"))
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("GIT_CONFIG_NOSYSTEM")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG")
        .envs(env.iter().copied());
    if let Some(g) = global {
        c.env("GIT_CONFIG_GLOBAL", g);
    }
    json_of(&c.output().unwrap())
}

#[test]
fn doctor_fails_when_agents_git_would_push_with_another_login() {
    let h = Home::new();
    // Neither helper may run: each would leave a mark.
    h.script("app-helper", "touch \"$HOME/ran\"");
    h.script(
        "gh",
        "case \"$*\" in *git-credential*) touch \"$HOME/ran\" ;; esac",
    );
    let app = h.0.join("bin/app-helper").display().to_string();
    let section = |url: &str, helpers: &[&str]| {
        let lines: String = helpers
            .iter()
            .map(|x| format!("\thelper = {x}\n"))
            .collect();
        format!("[credential \"{url}\"]\n{lines}")
    };
    let (hub, gist) = ("https://github.com", "https://gist.github.com");
    let gh = "!/usr/bin/gh auth git-credential";
    let file = h.write("agents/gitconfig", &section(hub, &[gh]));
    assert!(
        git_login_failures(&h, Some(&file)).is_empty(),
        "nothing is set"
    );
    let unchecked = |global: Option<&Path>| {
        let notes = doctor_with(&h, global, &[("GIT_CONFIG_NOSYSTEM", "1")])["notes"].clone();
        let notes = notes.as_array().unwrap().clone();
        let about = |n: &&Value| n.as_str().unwrap().contains("agents' git login");
        notes.iter().find(about).map(ToString::to_string)
    };
    assert_eq!(unchecked(None), None, "nothing is set");

    let value = format!("{} {app}", file.display());
    let o = h.podio(&["security", "set", "agent_git", &value]);
    assert!(o.status.success(), "{}", stderr(&o));
    for (text, found) in [
        (section(hub, &[&app]), None),
        (section(hub, &["", &app]), None),
        (
            [section(hub, &["", &app]), section(gist, &["", gh])].concat(),
            None,
        ),
        (section(hub, &["", gh]), Some("gh auth git-credential")),
        (
            section(hub, &["", &app, gh]),
            Some("gh auth git-credential"),
        ),
        (section(gist, &["", gh]), Some("no credential helper")),
        (String::new(), Some("no credential helper")),
        ("[credential".into(), Some("can't read")),
    ] {
        fs::write(&file, &text).unwrap();
        let failed = git_login_failures(&h, Some(&file));
        match found {
            None => assert!(failed.is_empty(), "{text}: {failed:?}"),
            Some(says) => {
                assert_eq!(failed.len(), 1, "{text}");
                let fix = failed[0]["fix"].as_str().unwrap();
                assert!(fix.contains(says), "{fix}");
                assert!(fix.contains(&file.display().to_string()), "{fix}");
            }
        }
    }

    // The person's own config, or none named, is theirs to set up.
    fs::write(&file, section(hub, &["", gh])).unwrap();
    let own = h.write(".gitconfig", &section(hub, &["", gh]));
    assert!(git_login_failures(&h, None).is_empty());
    assert!(git_login_failures(&h, Some(&own)).is_empty());
    let how = format!("GIT_CONFIG_GLOBAL={} podio doctor", file.display());
    for global in [None, Some(own.as_path())] {
        let note = unchecked(global).unwrap_or_default();
        assert!(note.contains(&how), "{global:?}: {note}");
    }
    assert_eq!(unchecked(Some(&file)), None, "it was checked");

    // A push doesn't obey GIT_CONFIG, so naming a good file there hides nothing.
    let good = h.write("good", &section(hub, &["", &app]));
    let good = good.display().to_string();
    let env = [("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG", good.as_str())];
    let failed = git_login_failures_with(&h, Some(&file), &env);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(!h.0.join("ran").exists(), "a helper was run");
}

#[test]
fn doctor_sees_a_helper_git_reads_beside_the_agents_config() {
    let h = Home::new();
    let app = "/opt/agents/git-credential-app";
    let bare = format!("[credential \"https://github.com\"]\n\thelper = {app}\n");
    let reset = format!("[credential \"https://github.com\"]\n\thelper =\n\thelper = {app}\n");
    let file = h.write("agents/gitconfig", &bare);
    let system = h.write("system/gitconfig", "[credential]\n\thelper = osxkeychain\n");
    let system = system.display().to_string();
    let value = format!("{} {app}", file.display());
    let o = h.podio(&["security", "set", "agent_git", &value]);
    assert!(o.status.success(), "{}", stderr(&o));
    let with_system = [("GIT_CONFIG_SYSTEM", system.as_str())];
    let from_env = [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "credential.helper"),
        ("GIT_CONFIG_VALUE_0", "store"),
    ];

    let failed = git_login_failures_with(&h, Some(&file), &with_system);
    assert_eq!(failed.len(), 1, "{failed:?}");
    let fix = failed[0]["fix"].as_str().unwrap();
    assert!(
        fix.contains("osxkeychain") && fix.contains(&system),
        "{fix}"
    );
    assert!(git_login_failures(&h, Some(&file)).is_empty());

    fs::write(&file, &reset).unwrap();
    assert!(git_login_failures_with(&h, Some(&file), &with_system).is_empty());
    let failed = git_login_failures_with(&h, Some(&file), &from_env);
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(failed[0]["fix"]
        .as_str()
        .unwrap()
        .contains("GIT_CONFIG_COUNT"));

    // A repo's own config isn't what agents push from.
    let repo = h.0.join("repo");
    for args in [
        &["init", "-q"][..],
        &["config", "credential.helper", "store"],
    ] {
        fs::create_dir_all(&repo).unwrap();
        let mut git = Command::new("git");
        git.arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1");
        assert!(git.output().unwrap().status.success());
    }
    let dir = repo.join(".git").display().to_string();
    let in_repo = [("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_DIR", dir.as_str())];
    assert!(git_login_failures_with(&h, Some(&file), &in_repo).is_empty());

    fs::remove_file(&file).unwrap();
    let failed = git_login_failures(&h, Some(&file));
    assert_eq!(failed.len(), 1, "a config that isn't there: {failed:?}");
}
