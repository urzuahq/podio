use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::out::{display, truthy};
use super::Result;

const TIMEOUT: Duration = Duration::from_secs(60);

pub struct Outcome {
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
fn route_for(thread: &Value) -> Result<(&'static str, String)> {
    let env = thread.get("env");
    let here = local_env();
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

/// Sends text to a thread: delivered or not, the route taken, and why not.
pub fn deliver(thread: &Value, text: &str) -> Result<Outcome> {
    let (how, host) = route_for(thread)?;
    if how == "mcp" {
        return Ok(Outcome {
            delivered: false,
            route: "mcp",
            error: Some(format!("no ssh route to environment {host}")),
        });
    }
    let id = display(Some(
        thread
            .get("thread_id")
            .ok_or("thread has no thread_id".to_string())?,
    ));
    let mut cmd = if how == "local" {
        let mut c = Command::new(t3_bin()?);
        c.args(["thread", "send", &id, "-"]);
        c
    } else {
        let mut c = Command::new("ssh");
        c.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=6",
            &host,
            &format!("t3=$(command -v t3 || echo ~/.local/bin/t3); \"$t3\" thread send {id} -"),
        ]);
        c
    };
    let route = if how == "local" { "local" } else { "ssh" };
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", cmd.get_program().to_string_lossy()))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let body = text.to_string();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(body.as_bytes());
    });
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut s);
        s
    });
    let err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut stderr, &mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() >= TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let Some(status) = status else {
        return Ok(Outcome {
            delivered: false,
            route,
            error: Some("timed out".into()),
        });
    };
    let _ = writer.join();
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    Ok(Outcome {
        delivered: status.success(),
        route,
        error: (!status.success()).then(|| tail(if err.is_empty() { &out } else { &err }, 300)),
    })
}

pub fn hint(thread: &Value, id: &Value) -> String {
    let id = display(Some(id));
    format!(
        "Not delivered. Send it with t3_thread_send (environmentId {}, threadId {}), then run `podio delivered {id}`; or `podio resend {id}` once the machine is reachable.",
        display(thread.get("env")),
        display(thread.get("thread_id")),
    )
}
