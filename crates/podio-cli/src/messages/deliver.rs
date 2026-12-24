use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::out::{display, truthy};
use super::Result;

const TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct Outcome {
    pub delivered: bool,
    pub route: &'static str,
    /// One line, never a stack trace.
    pub error: Option<String>,
}

/// What a look at a thread says about a message sent to it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Landed,
    Missing,
    /// The thread has queued work, whose text `t3 thread show` leaves out until it starts; the
    /// message may be there. Holds the newest queued run.
    Queued(String),
    Unknown(String),
}

/// How many of a thread's latest messages a look reads: a few, then, if those don't settle it, more
/// than a thread is expected to hold.
const LOOK_BACK: [usize; 2] = [400, 5000];

/// The last line of a delivered message: names it, so a look at the thread can find it.
pub(crate) fn mark(scope: &str, id: &Value) -> String {
    format!("[podio: message {} · {scope}]", display(Some(id)))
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

fn without_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next_if_eq(&'[').is_some() {
            while chars.next().is_some_and(|c| !c.is_ascii_alphabetic()) {}
        }
    }
    out
}

/// The cause in a command's error output, on one line: stack frames, source excerpts and node's
/// own lines are dropped.
pub(crate) fn brief(raw: &str) -> String {
    let text = without_ansi(raw);
    let noise = |l: &str| {
        let source = l
            .rsplit_once(':')
            .is_some_and(|(p, n)| p.contains('/') && !p.contains(' ') && n.parse::<u32>().is_ok());
        source
            || ["at ", "throw ", "node:", "Node.js v"]
                .iter()
                .any(|p| l.starts_with(p))
            || l.chars().all(|c| "^~{}[](),; ".contains(c))
    };
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !noise(l)).collect();
    let cause = lines.iter().find_map(|l| l.split_once("[cause]:"));
    let main = lines
        .iter()
        .find(|l| l.contains("Error:") || l.contains("error:"))
        .or(lines.last());
    let Some(main) = main else {
        return String::new();
    };
    let clean = |s: &str| s.trim().trim_end_matches('{').trim_end().to_string();
    let mut said = clean(main);
    if let Some((_, c)) = cause.filter(|_| !main.contains("[cause]:")) {
        said = format!("{said} ({})", clean(c));
    }
    said.chars().take(300).collect()
}

/// Whether an error says the message was turned down, so trying again can't help and it did not
/// arrive.
pub(crate) fn refused(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    [
        "no such thread",
        "was not found",
        "is archived",
        "not a thread id",
        "refused the arguments",
        "message is empty",
        "permission denied",
        "host key verification failed",
    ]
    .iter()
    .any(|p| e.contains(p))
}

/// How a message will reach a thread, settled before anything is sent.
pub(crate) struct Plan {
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
pub(crate) fn plan(thread: &Value) -> Result<Plan> {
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
pub(crate) fn deliver(plan: &Plan, text: &str) -> Result<Outcome> {
    deliver_within(plan, text, TIMEOUT)
}

fn deliver_within(plan: &Plan, text: &str, limit: Duration) -> Result<Outcome> {
    if plan.how == "mcp" {
        return Ok(Outcome {
            delivered: false,
            route: "mcp",
            error: Some(format!("no ssh route to environment {}", plan.host)),
        });
    }
    run(t3(plan, &["send"], &["-"])?, plan.route, text, limit)
}

/// `t3 thread <verb> <thread> <rest>`, here or over ssh. The words are the engine's own; the
/// thread id was checked by `plan`.
fn t3(plan: &Plan, verb: &[&str], rest: &[&str]) -> Result<Command> {
    let (host, id) = (&plan.host, &plan.id);
    Ok(if plan.how == "local" {
        let mut c = Command::new(t3_bin()?);
        c.arg("thread").args(verb).arg(id).args(rest);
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
            &format!(
                "t3=$(command -v t3 || echo ~/.local/bin/t3); \"$t3\" thread {} {id} {}",
                verb.join(" "),
                rest.join(" ")
            ),
        ]);
        c
    })
}

/// Whether the message marked `mark` is in the thread. `after` is the queued run an earlier look
/// stopped at: once that run has started, everything queued before it can be read.
pub(crate) fn look(plan: &Plan, mark: &str, after: Option<&str>) -> Look {
    if plan.how == "mcp" {
        return Look::Unknown(format!("no ssh route to environment {}", plan.host));
    }
    let read = |last: usize| {
        let n = last.to_string();
        let shown = t3(plan, &["show", "--json", "--messages", &n], &[])
            .and_then(|c| finish(c, "", TIMEOUT));
        match shown {
            Ok(Ended::Exit(true, out, _)) => read_thread(&out, mark, after, last),
            Ok(Ended::Exit(false, out, err)) => Look::Unknown(why(&out, &err)),
            Ok(Ended::TimedOut) => Look::Unknown("timed out".into()),
            Err(e) => Look::Unknown(brief(&e)),
        }
    };
    match read(LOOK_BACK[0]) {
        Look::Unknown(e) if e == TOO_LONG => read(LOOK_BACK[1]),
        look => look,
    }
}

const TOO_LONG: &str = "the thread has more messages than podio reads";

/// `last`: how many messages were asked for. That many without the mark says nothing about the
/// ones before them.
fn read_thread(json: &str, mark: &str, after: Option<&str>, last: usize) -> Look {
    let Ok(v) = serde_json::from_str::<Value>(json.trim()) else {
        return Look::Unknown("t3 thread show printed something podio can't read".into());
    };
    let Some(messages) = v["messages"].as_array() else {
        return Look::Unknown("t3 thread show gave no messages".into());
    };
    let landed = messages.iter().any(|m| {
        m["role"] != "assistant"
            && m["text"]
                .as_str()
                .is_some_and(|t| t.trim_end().ends_with(mark))
    });
    if landed {
        return Look::Landed;
    }
    let run = |k: &str| v["thread"][k].as_str();
    let started = |r: &str| {
        run("activeRunId") == Some(r) || messages.iter().any(|m| m["runId"].as_str() == Some(r))
    };
    let missing = if messages.len() >= last {
        Look::Unknown(TOO_LONG.into())
    } else {
        Look::Missing
    };
    if after.is_some_and(started) {
        return missing;
    }
    let latest = run("latestRunId");
    let queued = match run("activeRunId") {
        Some(active) => latest.filter(|l| *l != active),
        None => latest.filter(|_| v["thread"]["status"] == "queued"),
    };
    // The earlier run stays the one to wait for, or a thread that is always busy would never pass.
    queued.map_or(missing, |q| Look::Queued(after.unwrap_or(q).into()))
}

/// Why a command failed, on one line.
fn why(out: &str, err: &str) -> String {
    [err, out]
        .iter()
        .map(|s| brief(s))
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| "t3 failed and gave no reason".into())
}

fn run(cmd: Command, route: &'static str, text: &str, limit: Duration) -> Result<Outcome> {
    let error = match finish(cmd, text, limit)? {
        Ended::Exit(true, ..) => None,
        Ended::Exit(false, out, err) => Some(why(&out, &err)),
        Ended::TimedOut => Some("timed out".into()),
    };
    Ok(Outcome {
        delivered: error.is_none(),
        route,
        error,
    })
}

enum Ended {
    /// Whether it succeeded, its output and its error output.
    Exit(bool, String, String),
    TimedOut,
}

fn finish(mut cmd: Command, text: &str, limit: Duration) -> Result<Ended> {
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
        Ok(Ended::TimedOut)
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
    Ok(Ended::Exit(status.success(), out, err))
}

/// How to send a message by hand. `maybe`: a try may have arrived all the same.
pub(super) fn hint(thread: &Value, id: &Value, maybe: bool) -> String {
    let id = display(Some(id));
    let look = if maybe {
        " It may have arrived all the same, so look in the thread first."
    } else {
        ""
    };
    format!(
        "Not delivered.{look} Send it with t3_thread_send (environmentId {}, threadId {}), then run `podio delivered {id}`; or `podio resend {id}` once the machine is reachable.",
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
    fn a_stack_trace_becomes_its_cause_on_one_line() {
        let node = "node:internal/process/promises:394\n      triggerUncaughtException(err, true);\n      ^\n\nTypeError: fetch failed\n    at node:internal/deps/undici/undici:13510:13\n    at async main (/opt/t3/cli.js:10:3) {\n  [cause]: Error: connect ECONNREFUSED 127.0.0.1:3773\n      at TCPConnectWrap.afterConnect [as oncomplete] (node:net:1611:16) {\n    errno: -111\n  }\n}\n\nNode.js v22.21.0\n";
        assert_eq!(
            brief(node),
            "TypeError: fetch failed (Error: connect ECONNREFUSED 127.0.0.1:3773)"
        );
        let thrown = "/opt/t3/cli.js:12\n    throw new Error('x');\n    ^\n\n\u{1b}[31mError: Cannot reach the server\u{1b}[0m\n    at Object.<anonymous> (/opt/t3/cli.js:12:11)\n";
        assert_eq!(brief(thrown), "Error: Cannot reach the server");
        assert_eq!(
            brief("Warning: added a key.\nssh: connect to host m port 22: Connection timed out\n"),
            "ssh: connect to host m port 22: Connection timed out"
        );
        assert_eq!(brief("    at foo (/a.js:1:2)\n"), "");
        assert!(!why("", "    at foo (/a.js:1:2)\n").contains("a.js"));
    }

    #[test]
    fn a_missing_thread_is_a_refusal_and_a_missing_t3_is_not() {
        assert!(refused("Thread t-1 was not found in project p-1."));
        assert!(refused(
            "Thread t-1 is archived and cannot receive messages."
        ));
        for passing in [
            "bash: line 1: t3: command not found",
            "sh: 1: t3: not found",
            "t3 CLI not found",
            "timed out",
        ] {
            assert!(!refused(passing), "{passing}");
        }
    }

    #[test]
    fn a_look_finds_the_mark_and_never_guesses_past_a_queue() {
        let m = mark("demo", &serde_json::json!(7));
        let thread = |latest: &str, active: Value, status: &str, msgs: Value| {
            serde_json::json!({"thread": {"latestRunId": latest, "activeRunId": active, "status": status}, "messages": msgs, "error": null})
                .to_string()
        };
        let said = |role: &str, run: &str, text: &str| serde_json::json!({"role": role, "runId": run, "text": text});
        let landed = thread(
            "r2",
            "r2".into(),
            "running",
            vec![said("user", "r2", &format!("hi\n\n{m}\n"))].into(),
        );
        assert_eq!(read_thread(&landed, &m, None, 9), Look::Landed);
        let quoted = thread(
            "r2",
            Value::Null,
            "completed",
            vec![
                said("assistant", "r2", &m),
                said("user", "r2", &format!("about {m}: ok")),
            ]
            .into(),
        );
        assert_eq!(
            read_thread(&quoted, &m, None, 9),
            Look::Missing,
            "a quote isn't the message"
        );
        let queued = thread(
            "r3",
            "r2".into(),
            "running",
            vec![said("user", "r2", "x")].into(),
        );
        assert_eq!(read_thread(&queued, &m, None, 9), Look::Queued("r3".into()));
        let held = thread("r3", Value::Null, "queued", Vec::<Value>::new().into());
        assert_eq!(read_thread(&held, &m, None, 9), Look::Queued("r3".into()));
        let past = thread(
            "r9",
            "r3".into(),
            "running",
            vec![said("user", "r3", "y")].into(),
        );
        assert_eq!(read_thread(&past, &m, Some("r3"), 9), Look::Missing);
        assert_eq!(
            read_thread(&past, &m, Some("r4"), 9),
            Look::Queued("r4".into())
        );
        assert_eq!(
            read_thread(&quoted, &m, None, 2),
            Look::Unknown(TOO_LONG.into()),
            "a full window leaves older messages unread"
        );
        assert!(matches!(read_thread("oops", &m, None, 9), Look::Unknown(_)));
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
