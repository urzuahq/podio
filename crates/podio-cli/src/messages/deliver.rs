use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::out::{display, truthy};
use super::Result;

const TIMEOUT: Duration = Duration::from_secs(60);

pub(super) struct Outcome {
    pub delivered: bool,
    pub route: &'static str,
    pub error: Option<String>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn t3_bin() -> Result<PathBuf> {
    let on_path = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join("t3"))
            .find(|c| c.is_file())
    });
    let home = home();
    on_path
        .or_else(|| {
            [".local/bin/t3", ".t3/bin/t3"]
                .iter()
                .filter_map(|r| home.as_ref().map(|h| h.join(r)))
                .find(|c| c.exists())
        })
        .ok_or_else(|| "t3 CLI not found".to_string())
}

fn local_env() -> Option<String> {
    let text = std::fs::read_to_string(home()?.join(".t3/userdata/environment-id")).ok()?;
    Some(text.trim().to_string())
}

/// The machines thread messages can be sent to over ssh: `PODIO_HOSTS_FILE`, else
/// `~/.config/podio/hosts.json`, a list of `{name, ssh, env, production}`.
fn hosts() -> Result<Vec<Value>> {
    let path = match std::env::var_os("PODIO_HOSTS_FILE").filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => match home() {
            Some(h) => h.join(".config/podio/hosts.json"),
            None => return Ok(Vec::new()),
        },
    };
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match serde_json::from_str(&text) {
        Ok(Value::Array(a)) => Ok(a),
        _ => Err(format!("{}: expected a JSON list of hosts", path.display())),
    }
}

/// How to reach a thread: local, over ssh to a host, or only through an MCP tool.
fn route_for(
    thread: &Value,
    here: Option<String>,
    hosts: impl FnOnce() -> Result<Vec<Value>>,
) -> Result<(&'static str, String)> {
    let env = thread.get("env");
    if !truthy(env) || here.as_deref().is_some_and(|h| h == display(env)) {
        return Ok(("local", String::new()));
    }
    for h in hosts()? {
        let named = truthy(thread.get("machine")) && h.get("name") == thread.get("machine");
        if truthy(h.get("ssh")) && !truthy(h.get("production")) && (h.get("env") == env || named) {
            return Ok(("ssh", display(h.get("ssh"))));
        }
    }
    Ok(("mcp", display(env)))
}

fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.trim().chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

/// How a message will reach a thread, settled before anything is sent.
pub(super) struct Plan {
    how: &'static str,
    host: String,
    id: String,
    pub route: &'static str,
}

fn is_thread_id(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
}

/// The route to a thread, refusing what would not be sent safely.
pub(super) fn plan(thread: &Value) -> Result<Plan> {
    plan_with(thread, local_env(), hosts)
}

fn plan_with(
    thread: &Value,
    here: Option<String>,
    hosts: impl FnOnce() -> Result<Vec<Value>>,
) -> Result<Plan> {
    let (how, host) = route_for(thread, here, hosts)?;
    if how == "mcp" {
        return Ok(Plan {
            how,
            host,
            id: String::new(),
            route: "mcp",
        });
    }
    let id = display(Some(
        thread
            .get("thread_id")
            .ok_or("thread has no thread_id".to_string())?,
    ));
    if how == "ssh" {
        if !is_thread_id(&id) {
            return Err(format!(
                "thread id {}: expected letters, digits, -, _ and : only",
                super::out::repr(&id)
            ));
        }
        if host.starts_with('-') {
            return Err(format!(
                "ssh host {}: can't start with -",
                super::out::repr(&host)
            ));
        }
    }
    Ok(Plan {
        how,
        host,
        id,
        route: if how == "local" { "local" } else { "ssh" },
    })
}

fn kill_group(pid: u32) {
    // SAFETY: signals the process group this delivery created; no memory is touched.
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

fn reader(mut pipe: impl std::io::Read + Send + 'static) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = pipe.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    rx
}

/// Sends text to a thread: delivered or not, the route taken, and why not.
pub(super) fn deliver(plan: &Plan, text: &str) -> Result<Outcome> {
    deliver_within(plan, text, TIMEOUT)
}

fn deliver_within(plan: &Plan, text: &str, limit: Duration) -> Result<Outcome> {
    let (how, host, id) = (plan.how, &plan.host, &plan.id);
    if how == "mcp" {
        return Ok(Outcome {
            delivered: false,
            route: "mcp",
            error: Some(format!("no ssh route to environment {host}")),
        });
    }
    let cmd = if how == "local" {
        let mut c = Command::new(t3_bin()?);
        c.args(["thread", "send", id, "-"]);
        c
    } else {
        let mut c = Command::new("ssh");
        c.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=6",
            "--",
            host,
            &format!("t3=$(command -v t3 || echo ~/.local/bin/t3); \"$t3\" thread send {id} -"),
        ]);
        c
    };
    run(cmd, plan.route, text, limit)
}

fn run(mut cmd: Command, route: &'static str, text: &str, limit: Duration) -> Result<Outcome> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", cmd.get_program().to_string_lossy()))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let body = text.to_string();
    std::thread::spawn(move || {
        let _ = stdin.write_all(body.as_bytes());
    });
    let out = reader(child.stdout.take().expect("stdout is piped"));
    let err = reader(child.stderr.take().expect("stderr is piped"));
    let deadline = Instant::now() + limit;
    let timed_out = |child: &mut std::process::Child| {
        kill_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
        Ok(Outcome {
            delivered: false,
            route,
            error: Some("timed out".into()),
        })
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => return timed_out(&mut child),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    // A grandchild that keeps the pipes open past the deadline counts as the delivery hanging.
    let left = |d: Instant| d.saturating_duration_since(Instant::now());
    let (Ok(out), Ok(err)) = (
        out.recv_timeout(left(deadline)),
        err.recv_timeout(left(deadline)),
    ) else {
        return timed_out(&mut child);
    };
    Ok(Outcome {
        delivered: status.success(),
        route,
        error: (!status.success()).then(|| tail(if err.is_empty() { &out } else { &err }, 300)),
    })
}

pub(super) fn hint(thread: &Value, id: &Value) -> String {
    let id = display(Some(id));
    format!(
        "Not delivered. Send it with t3_thread_send (environmentId {}, threadId {}), then run `podio delivered {id}`; or `podio resend {id}` once the machine is reachable.",
        display(thread.get("env")),
        display(thread.get("thread_id")),
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[expect(clippy::unwrap_used, reason = "test helper: a panic is the assertion")]
    fn script(name: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("podio-deliver-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t3");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Through `sh`, not exec: another test's fork can still hold the fresh script open for
    /// writing, which makes exec fail with ETXTBSY.
    fn sh(script: &std::path::Path) -> Command {
        let mut c = Command::new("sh");
        c.arg(script);
        c
    }

    #[test]
    fn a_grandchild_holding_the_pipes_times_out_the_delivery() {
        let t3 = script("hang", "sleep 30 &\ncat >/dev/null");
        let started = Instant::now();
        let o = run(sh(&t3), "local", "hi", Duration::from_millis(500)).unwrap();
        let _ = std::fs::remove_dir_all(t3.parent().unwrap());
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!o.delivered);
        assert_eq!(o.error.as_deref(), Some("timed out"));
    }

    #[test]
    fn a_clean_exit_with_no_stragglers_is_delivered() {
        let t3 = script("ok", "cat >/dev/null");
        let o = run(sh(&t3), "local", "hi", Duration::from_secs(10)).unwrap();
        let _ = std::fs::remove_dir_all(t3.parent().unwrap());
        assert!(o.delivered);
    }

    #[test]
    fn thread_ids_and_hosts_that_could_be_options_or_shell_are_refused() {
        let thread =
            |id: &str, env: &str| serde_json::json!({"name": "a", "thread_id": id, "env": env});
        let plan = |t: &Value| {
            plan_with(t, None, || {
                Ok(serde_json::from_str(
                    r#"[{"name": "m", "ssh": "-oProxyCommand=x", "env": "far"}, {"name": "n", "ssh": "box", "env": "near"}]"#,
                )
                .unwrap())
            })
        };
        assert!(plan(&thread("t-1", "far")).is_err());
        assert!(plan(&thread("t1; rm -rf ~", "near")).is_err());
        assert_eq!(plan(&thread("t_1-a", "near")).unwrap().route, "ssh");
        assert_eq!(plan(&thread("mcp:36b2-a", "near")).unwrap().route, "ssh");
        assert!(plan(&thread("-x", "near")).is_err(), "not an option to t3");
    }
}
