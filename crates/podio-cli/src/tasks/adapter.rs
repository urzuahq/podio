//! The adapter protocol (RFC-4 section 3): `<adapter> <verb>`, one JSON request on stdin, one
//! JSON response on stdout. A non-zero exit, or a response with `error`, is a refusal.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::review;
use super::strategy::Provider;
use super::taskmarket;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verb {
    Dispatch,
    Status,
    Collect,
    Confirm,
    Cancel,
    /// The owner sends a delivery back to its worker with feedback.
    Revise,
    /// The owner accepts a delivered review, which pays the reviewer and not the worker.
    AcceptReview,
}

impl Verb {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Verb::Dispatch => "dispatch",
            Verb::Status => "status",
            Verb::Collect => "collect",
            Verb::Confirm => "confirm",
            Verb::Cancel => "cancel",
            Verb::Revise => "revise",
            Verb::AcceptReview => "accept_review",
        }
    }
}

/// The states `status` reports, whatever the provider: `open` (posted, nobody on it), `working`
/// (a worker holds it), `submitted` (work is in, not yet accepted), `accepted` (a winner was
/// chosen), `expired` and `cancelled`.
pub(crate) const STATES: &[&str] = &[
    "open",
    "working",
    "submitted",
    "accepted",
    "expired",
    "cancelled",
];

/// A refusal from the adapter or the market, with whatever detail it gave.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Refusal {
    pub message: String,
    pub detail: Value,
}

impl Refusal {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Refusal {
            message: message.into(),
            detail: Value::Null,
        }
    }
}

/// Task Market's refusal of a worker or reviewer under a task's track-record floor.
pub(crate) const TRACK_RECORD_BELOW: &str = "track_record_below";
/// Task Market's refusal when it can't count the record a floor needs; it fails closed.
pub(crate) const TRACK_RECORD_UNAVAILABLE: &str = "track_record_unavailable";

impl Refusal {
    /// The track-record reason code the market or adapter gave, under `reason` or `code`.
    pub(crate) fn track_record(&self) -> Option<&'static str> {
        let given = |k: &str| self.detail.get(k).and_then(Value::as_str);
        [TRACK_RECORD_BELOW, TRACK_RECORD_UNAVAILABLE]
            .into_iter()
            .find(|c| given("reason") == Some(c) || given("code") == Some(c))
    }

    /// The reason code the refusal carries, when it is one podio logs.
    pub(crate) fn reason(&self) -> Option<&'static str> {
        self.track_record().or_else(|| {
            [
                review::REVIEWER_BELOW_FLOOR,
                review::FLOOR_UNKNOWN,
                review::MARKET_UNREACHABLE,
                PAYOUT_MISMATCH,
                "over_cap",
                "over_budget",
            ]
            .into_iter()
            .find(|c| self.detail.get("reason").and_then(Value::as_str) == Some(c))
        })
    }
}

/// The reason code for a payout the market would send that isn't the one podio checked.
pub(crate) const PAYOUT_MISMATCH: &str = "payout_mismatch";

pub(crate) type Reply = Result<Value, Refusal>;

/// Runs one verb against a provider and checks the response has the verb's shape.
pub(crate) fn call(provider: &Provider, verb: Verb, request: &Value, limit: Duration) -> Reply {
    let reply = match provider {
        Provider::TaskMarket(tm) => taskmarket::call(tm, verb, request, limit)?,
        Provider::Command(argv) => command(argv, verb, request, limit)?,
    };
    check(verb, &reply).map_err(|e| Refusal {
        message: format!(
            "{} {} answered out of protocol: {e}",
            provider.label(),
            verb.name()
        ),
        detail: reply.clone(),
    })?;
    Ok(reply)
}

/// What [`run`] says of a program that never started.
const NOT_STARTED: &str = "can't run ";

/// A failure of [`run`]; one that never started the program sent nothing.
pub(crate) fn unrun(what: &str, error: &str) -> Refusal {
    Refusal {
        message: format!("{what}: {error}"),
        detail: if error.starts_with(NOT_STARTED) {
            json!({"sent": false})
        } else {
            Value::Null
        },
    }
}

fn command(argv: &[String], verb: Verb, request: &Value, limit: Duration) -> Reply {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| Refusal::new("the adapter command is empty"))?;
    let mut cmd = Command::new(program);
    cmd.args(args).arg(verb.name());
    let run = run(cmd, &request.to_string(), limit)
        .map_err(|e| unrun(&format!("adapter {program}"), &e))?;
    let parsed: Option<Value> = serde_json::from_str(run.stdout.trim()).ok();
    match (run.success, parsed) {
        (true, Some(v)) if v.get("error").is_none() => Ok(v),
        (_, Some(v)) if v.get("error").is_some() => Err(Refusal {
            message: v["error"]
                .as_str()
                .map_or_else(|| v["error"].to_string(), str::to_string),
            detail: v,
        }),
        (true, _) => Err(Refusal::new(format!(
            "adapter {program} {} printed no JSON object",
            verb.name()
        ))),
        (false, _) => Err(Refusal::new(format!(
            "adapter {program} {} failed: {}",
            verb.name(),
            tail(if run.stderr.trim().is_empty() {
                &run.stdout
            } else {
                &run.stderr
            })
        ))),
    }
}

fn is_sha(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `{repo, pr, head}`: `pr` a GitHub pull request URL, `head` a full lowercase sha.
pub(crate) fn deliverable_ok(d: &Value) -> bool {
    let (Some(repo), Some(pr), Some(head)) = (
        d.get("repo").and_then(Value::as_str),
        d.get("pr").and_then(Value::as_str),
        d.get("head").and_then(Value::as_str),
    ) else {
        return false;
    };
    let pr_ok = pr
        .strip_prefix("https://github.com/")
        .and_then(|rest| rest.split_once("/pull/"))
        .is_some_and(|(r, n)| {
            r.eq_ignore_ascii_case(repo)
                && n.bytes().next().is_some_and(|b| (b'1'..=b'9').contains(&b))
                && n.bytes().all(|b| b.is_ascii_digit())
        });
    repo.split_once('/')
        .is_some_and(|(o, n)| !o.is_empty() && !n.is_empty() && !n.contains('/'))
        && pr_ok
        && is_sha(head)
        && d.as_object().is_some_and(|o| o.len() == 3)
}

fn check(verb: Verb, v: &Value) -> Result<(), String> {
    let obj = v.as_object().ok_or("not a JSON object")?;
    let text = |k: &str| obj.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    match verb {
        Verb::Dispatch if text("handle").is_none() => Err("dispatch needs a handle".into()),
        Verb::Status if !text("state").is_some_and(|s| STATES.contains(&s)) => {
            Err(format!("state must be one of {}", STATES.join(", ")))
        }
        Verb::Collect => {
            match obj.get("deliverable") {
                None | Some(Value::Null) => {}
                Some(d) if deliverable_ok(d) => {}
                Some(_) => return Err("deliverable must be null or {repo, pr, head}".into()),
            }
            match obj.get("submissions") {
                None | Some(Value::Array(_)) => {}
                Some(_) => return Err("submissions must be a list".into()),
            }
            match obj.get("review") {
                None | Some(Value::Null) => {}
                Some(r) => review::review_shape(r)?,
            }
            match obj.get("panel") {
                None | Some(Value::Null) => {}
                Some(p) => review::panel_shape(p)?,
            }
            match obj.get("reviewer_trust") {
                None | Some(Value::Null) => Ok(()),
                Some(t) if review::ReviewerTrust::unread(t).is_some() => Ok(()),
                Some(t) => review::ReviewerTrust::from_value(t).map(|_| ()),
            }
        }
        Verb::Confirm | Verb::Cancel | Verb::AcceptReview if text("state").is_none() => {
            Err(format!("{} needs a state", verb.name()))
        }
        _ => Ok(()),
    }
}

pub(crate) struct Run {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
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

fn kill_group(pid: u32) {
    // SAFETY: signals the process group this call created; no memory is touched.
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

/// Runs `cmd` with `input` on stdin for at most `limit`, then kills its process group.
pub(crate) fn run(mut cmd: Command, input: &str, limit: Duration) -> Result<Run, String> {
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
        .map_err(|e| format!("{NOT_STARTED}{}: {e}", cmd.get_program().to_string_lossy()))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let body = input.to_string();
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
        Err(format!("timed out after {}s", limit.as_secs()))
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => return timed_out(&mut child),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let left = |d: Instant| d.saturating_duration_since(Instant::now());
    let (Ok(stdout), Ok(stderr)) = (
        out.recv_timeout(left(deadline)),
        err.recv_timeout(left(deadline)),
    ) else {
        return timed_out(&mut child);
    };
    Ok(Run {
        success: status.success(),
        stdout,
        stderr,
    })
}

pub(crate) fn tail(s: &str) -> String {
    let chars: Vec<char> = s.trim().chars().collect();
    chars[chars.len().saturating_sub(500)..].iter().collect()
}

/// The request each verb sends after `dispatch`.
pub(crate) fn handle_request(handle: &str) -> Value {
    json!({ "handle": handle })
}

/// A `status` request: the handle, and the review loop dispatch posted, which says whether the
/// run may chain work tasks.
pub(crate) fn status_request(handle: &str, row: &Value) -> Value {
    let mut r = handle_request(handle);
    if row["review_loop"].is_object() {
        r["review_loop"] = row["review_loop"].clone();
    }
    r
}

/// A `collect` request: the handle, and the review policy dispatch sent, which says whether a
/// panel reviews the task.
pub(crate) fn collect_request(handle: &str, row: &Value) -> Value {
    let mut r = handle_request(handle);
    if row["review_policy"].is_object() {
        r["review"] = row["review_policy"].clone();
    }
    if row["review_loop"].is_object() {
        r["review_loop"] = row["review_loop"].clone();
    }
    r
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[expect(clippy::unwrap_used, reason = "test helper: a panic is the assertion")]
    fn script(name: &str, body: &str) -> String {
        let dir = std::env::temp_dir().join(format!("podio-adapter-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("adapter");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// Run through sh, not exec'd: a script exec'd while another test thread's fork holds its write fd fails with ETXTBSY.
    fn provider(path: String) -> Provider {
        Provider::Command(vec!["/bin/sh".into(), path])
    }

    const SECOND: Duration = Duration::from_secs(5);

    #[test]
    fn a_command_adapter_gets_the_verb_and_the_request() {
        let p = provider(script(
            "echo",
            r#"read line; printf '{"handle":"%s","verb":"%s"}' "$(echo "$line" | tr -d '"{}:' )" "$1""#,
        ));
        let reply = call(&p, Verb::Dispatch, &json!({"x": 1}), SECOND).unwrap();
        assert_eq!(reply["verb"], "dispatch");
        assert_eq!(reply["handle"], "x1");
    }

    #[test]
    fn refusals_and_out_of_protocol_answers() {
        let p = provider(script("err", r#"echo '{"error":"no budget"}'; exit 1"#));
        let e = call(&p, Verb::Dispatch, &json!({}), SECOND).unwrap_err();
        assert_eq!(e.message, "no budget");

        let p = provider(script("bad", r#"echo '{"state":"floating"}'"#));
        let e = call(&p, Verb::Status, &json!({}), SECOND).unwrap_err();
        assert!(e.message.contains("out of protocol"), "{}", e.message);

        let p = provider(script("noisy", "echo boom >&2; exit 3"));
        let e = call(&p, Verb::Status, &json!({}), SECOND).unwrap_err();
        assert!(e.message.ends_with("failed: boom"), "{}", e.message);

        let p = provider(script("slow", "sleep 5"));
        let e = call(&p, Verb::Status, &json!({}), Duration::from_millis(200)).unwrap_err();
        assert!(e.message.contains("timed out"), "{}", e.message);
    }

    #[test]
    fn deliverables_are_pinned_heads() {
        let good =
            json!({"repo": "o/r", "pr": "https://github.com/o/r/pull/3", "head": "a".repeat(40)});
        assert!(deliverable_ok(&good));
        for bad in [
            json!({"repo": "o/r", "pr": "https://github.com/o/x/pull/3", "head": "a".repeat(40)}),
            json!({"repo": "o/r", "pr": "https://github.com/o/r/pull/0", "head": "a".repeat(40)}),
            json!({"repo": "o/r", "pr": "https://github.com/o/r/pull/3", "head": "A".repeat(40)}),
            json!({"repo": "o/r", "pr": "https://github.com/o/r/pull/3"}),
        ] {
            assert!(!deliverable_ok(&bad), "{bad}");
        }
    }
}
