//! The tool guard: a `PreToolUse` hook that holds a launched thread to its tier's profile, and
//! `podio guard report`. A guard against mistakes and overreach, not a security boundary: Bash can
//! reach anything the user can. It runs before every tool call, so it never touches the network
//! and never fails a call because of its own error, except that a scope with
//! `writes.refuse_before` refuses a write it couldn't check.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use podio_state::{Actor, Store};
use serde_json::{json, Map, Value};

use crate::records::common::dumps;
use crate::scope::Ctx;
use crate::{paths, settings};

mod gate;
mod profile;
mod report;
mod session;

const LOG_EVERY: Duration = Duration::from_secs(600);
pub(crate) const LOCK_WAIT: Duration = Duration::from_millis(500);
const REFUSE_BEFORE: &str = "writes.refuse_before";

#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// Hook run before each tool call: hold a launched thread to its tier's profile (the kit's and the scope's profiles.json).
    GuardHook,
    /// What the profiles refused, or would refuse, by thread and rule.
    Guard {
        #[command(subcommand)]
        action: Action,
    },
}

#[derive(clap::Subcommand)]
pub(crate) enum Action {
    /// Refusals and would-be refusals counted by thread and rule, from the scope's record and this machine's fallback log.
    Report {
        /// Only events at or after this ISO time.
        #[arg(long)]
        since: Option<String>,
    },
}

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    match cmd {
        Cmd::GuardHook => {
            let mut input = String::new();
            if let Err(e) = std::io::stdin().read_to_string(&mut input) {
                log_hook_error("guard-hook", None, &format!("can't read stdin: {e}"));
                return ExitCode::SUCCESS;
            }
            if let Some(out) = hook(&input) {
                println!("{out}");
            }
            ExitCode::SUCCESS
        }
        Cmd::Guard {
            action: Action::Report { since },
        } => match report::report(ctx, since.as_deref()) {
            Ok(v) => {
                println!("{}", report::indented(&v));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("podio: {e}");
                ExitCode::from(1)
            }
        },
    }
}

/// Who a guarded session acts as, and in which scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Who {
    pub tier: String,
    pub thread: String,
    pub scope: Option<String>,
    pub actor: String,
}

impl Who {
    /// A session no launch marks: the scope and actor from its environment.
    fn from_env() -> Who {
        let actor = std::env::var("PODIO_ACTOR")
            .ok()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "central".into());
        let (tier, thread) = match actor.split_once('/') {
            Some((t, n)) => (t.to_string(), n.to_string()),
            None => (actor.clone(), actor.clone()),
        };
        Who {
            tier,
            thread,
            scope: std::env::var("PODIO_SCOPE").ok().filter(|s| !s.is_empty()),
            actor,
        }
    }

    fn ask(&self) -> &'static str {
        if self.tier == "central" {
            "Ask the user in this thread for an exception"
        } else {
            "If the work needs it, ask central for an exception (podio send central --kind request) and wait"
        }
    }
}

/// Why `path` may not be set to `value` on this machine: refusing writes the gate doesn't clear needs
/// a gate that answers.
pub(crate) fn unsettable(path: &str, value: &Value) -> Result<(), String> {
    if path != REFUSE_BEFORE || *value != Value::Bool(true) {
        return Ok(());
    }
    gate::answers().map_err(|e| {
        format!("{REFUSE_BEFORE} stays off: the gate on this machine can't answer, so every write would be refused ({e}). It needs garita 0.6.4 or later")
    })
}

/// Why writes are refused here with no gate to ask, for doctor; None when the scope doesn't opt in.
pub(crate) fn gate_trouble(scope: &str) -> Option<String> {
    let on = refuses_before(Some(scope)).unwrap_or(false);
    on.then(gate::answers).and_then(Result::err)
}

/// The guard's own pattern for a one-off script in the shell, so a report counts what it would.
pub(crate) fn one_off_script() -> Option<fancy_regex::Regex> {
    let own = profile::kit_profiles(None).ok()?;
    let rx = own.get("*")?["deny_shell"]["one-off-script"].as_str()?;
    fancy_regex::Regex::new(rx).ok()
}

fn valid_scope(s: &str) -> bool {
    regex::Regex::new(r"^[a-z0-9][a-z0-9-]{0,40}$")
        .expect("a valid pattern")
        .is_match(s)
}

fn chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn decision(kind: &str, reason: &str) -> String {
    dumps(&json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": kind,
        "permissionDecisionReason": reason,
    }}))
}

fn profile_reason(hit: &profile::Hit, who: &Who) -> String {
    if hit.is_shell() {
        return format!(
            "podio guard: rule {} keeps one-off scripts out of the shell ({}). Do this step in code mode instead: the `exec` tool (mcp__cell__exec) runs JavaScript, with tools.sh, tools.read and tools.edit. A project's own scripts and commands still run in the shell. If code mode can't do it, say so to whoever you report to.",
            hit.rule,
            chars(&hit.what, 160)
        );
    }
    format!(
        "podio guard: the {} profile's rule {} refuses this ({}). This is a limit on this thread, not an error to work around. {}; the user changes the profile (the scope's profiles.json, or PROFILE in this thread's vars file).",
        who.tier,
        hit.rule,
        chars(&hit.what, 160),
        who.ask()
    )
}

fn store_path(scope: &str) -> Option<std::path::PathBuf> {
    Some(
        paths::state_root()
            .ok()?
            .join(scope)
            .join(paths::state_file().ok()?),
    )
}

/// `writes.refuse_before` for the scope, from its store's meta.
fn refuses_before(scope: Option<&str>) -> Result<bool, String> {
    let Some(scope) = scope.filter(|s| valid_scope(s)) else {
        return Ok(false);
    };
    let Some(path) = store_path(scope).filter(|p| p.exists()) else {
        return Ok(false);
    };
    let meta = Store::open_read_only_waiting(&path, scope, LOCK_WAIT)
        .and_then(|s| s.meta())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let r = settings::resolve(REFUSE_BEFORE, None, &meta)?;
    if r.invalid {
        return Err(r.problems.join("; "));
    }
    Ok(r.value == Value::Bool(true))
}

/// The hook's stdout for one `PreToolUse` input; `None` lets the call through.
pub(crate) fn hook(input: &str) -> Option<String> {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let out = std::panic::catch_unwind(|| decide(input));
    std::panic::set_hook(prev);
    out.unwrap_or_else(|_| {
        log_hook_error("guard-hook", None, "the guard panicked");
        None
    })
}

fn decide(input: &str) -> Option<String> {
    let data: Value = match serde_json::from_str(input) {
        Ok(v) => v,
        Err(e) => {
            log_hook_error("guard-hook", None, &format!("hook input: {e}"));
            return None;
        }
    };
    // A session or profile that can't be read skips the profile, not the scope's write check.
    let mut sess = session::open(&data).unwrap_or_else(|e| {
        log_hook_error("guard-hook", Who::from_env().scope.as_deref(), &e);
        None
    });
    let prof = match sess.as_ref().and_then(session::Session::mark) {
        None => None,
        Some(m) => profile::resolve(&m)
            .inspect_err(|e| note_error(sess.as_mut(), Who::from_env().scope.as_deref(), e))
            .ok(),
    };
    let who = prof.as_ref().map_or_else(Who::from_env, |p| p.who.clone());
    let target = profile::write_target(&data);
    let refuse = if target.is_some() {
        match refuses_before(who.scope.as_deref()) {
            Ok(r) => r,
            Err(e) => {
                note_error(
                    sess.as_mut(),
                    who.scope.as_deref(),
                    &format!("{REFUSE_BEFORE}: {e}"),
                );
                false
            }
        }
    } else {
        false
    };
    if let Some(p) = &prof {
        if let Some(hit) = profile::check(&data, p) {
            // Writes are refused only where the scope opts in (RFC-5 section 7); elsewhere they are recorded.
            let enforce = p.enforces(&hit.rule) && (!hit.is_write() || refuse);
            let out = enforce.then(|| decision("deny", &profile_reason(&hit, &who)));
            let mode = if enforce { "enforce" } else { "audit" };
            if let Some(s) = sess.as_mut() {
                record(s, &who, mode, &data, &hit.rule, &hit.what);
            }
            if out.is_some() {
                return out;
            }
        }
    }
    let path = target.filter(|_| refuse)?;
    let shown = path.display().to_string();
    let (kind, rule, reason) = match gate::ask(&path) {
        gate::Answer::Allow => return None,
        gate::Answer::Warn(w) => {
            note_error(sess.as_mut(), who.scope.as_deref(), &w);
            return None;
        }
        gate::Answer::Ask { class } => (
            "ask",
            "garita.ask".to_string(),
            format!("podio guard: the repo's gate wants a person to approve writing {shown} (class {class}) before it happens; this scope sets {REFUSE_BEFORE}."),
        ),
        gate::Answer::Refuse { reason, class } => (
            "deny",
            format!("garita.{}", if reason.is_empty() { "refuse" } else { &reason }),
            format!(
                "podio guard: the repo's gate says writing {shown} needs a person ({reason}, class {class}), and this scope refuses such writes before they happen ({REFUSE_BEFORE}). {}; the review the path needs is the way through.",
                who.ask()
            ),
        ),
        gate::Answer::Unanswered(e) => (
            "deny",
            "garita.unanswered".to_string(),
            format!(
                "podio guard: couldn't ask the repo's gate about writing {shown} ({e}), and this scope refuses writes it can't check ({REFUSE_BEFORE}). {}.",
                who.ask()
            ),
        ),
    };
    if let Some(s) = sess.as_mut() {
        record(
            s,
            &who,
            if kind == "ask" { "ask" } else { "enforce" },
            &data,
            &rule,
            &shown,
        );
    }
    Some(decision(kind, &reason))
}

fn note_error(sess: Option<&mut session::Session>, scope: Option<&str>, error: &str) {
    if let Some(s) = sess {
        let due = s.due("error", LOG_EVERY);
        let _ = s.save();
        if due.is_none() {
            return;
        }
    }
    log_hook_error("guard-hook", scope, error);
}

/// Log one refusal (or would-be refusal), at most once per rule every `LOG_EVERY` per session.
fn record(s: &mut session::Session, who: &Who, mode: &str, data: &Value, rule: &str, what: &str) {
    let due = s.due(rule, LOG_EVERY);
    let _ = s.save();
    let (Some(count), Some(scope)) = (due, who.scope.as_deref().filter(|s| valid_scope(s))) else {
        return;
    };
    let sid = data.get("session_id").and_then(Value::as_str).unwrap_or("");
    let mut payload = Map::new();
    payload.insert("tier".into(), json!(who.tier));
    payload.insert("thread".into(), json!(who.thread));
    payload.insert(
        "tool".into(),
        data.get("tool_name").cloned().unwrap_or(Value::Null),
    );
    payload.insert("input".into(), json!(chars(what, 200)));
    payload.insert("rule".into(), json!(rule));
    payload.insert("mode".into(), json!(mode));
    payload.insert("session".into(), json!(chars(sid, 8)));
    payload.insert("count".into(), json!(count));
    let kind = if mode == "audit" {
        "guard.would_deny"
    } else {
        "guard.denied"
    };
    let actor = Actor::parse(&who.actor).unwrap_or_else(|_| Actor::Kit("guard".into()));
    log_event(scope, &actor, kind, rule, &Value::Object(payload));
}

/// Append one event to the scope's record without waiting on a busy writer; when the store isn't
/// on this machine or stays locked, to `<state root>/guard/<scope>.jsonl` instead.
fn log_event(scope: &str, actor: &Actor, kind: &str, key: &str, payload: &Value) {
    let in_store = store_path(scope).filter(|p| p.exists()).is_some_and(|p| {
        Store::open_waiting(&p, scope, LOCK_WAIT)
            .and_then(|s| s.append_event(actor, kind, Some(key), payload))
            .is_ok()
    });
    if in_store {
        return;
    }
    let Ok(root) = paths::state_root() else {
        return;
    };
    let line = json!({"ts": podio_state::now(), "actor": actor.to_string(), "kind": kind, "key": key, "payload": payload});
    append_line(&root.join("guard").join(format!("{scope}.jsonl")), &line);
}

fn append_line(path: &Path, line: &Value) {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{}", dumps(line));
    }
}

/// A hook's own failure, logged where the person can find it; the hook still lets the call
/// through. `hook.error` in the scope's record when the scope is known, else
/// `<state root>/guard/errors.jsonl`.
pub(crate) fn log_hook_error(hook: &str, scope: Option<&str>, error: &str) {
    let actor = Actor::Kit(hook.into());
    let payload = json!({"error": chars(error, 500)});
    if let Some(scope) = scope.filter(|s| valid_scope(s)) {
        log_event(scope, &actor, "hook.error", hook, &payload);
        return;
    }
    if let Ok(root) = paths::state_root() {
        let line = json!({"ts": podio_state::now(), "actor": actor.to_string(), "kind": "hook.error", "key": hook, "payload": payload});
        append_line(&root.join("guard").join("errors.jsonl"), &line);
    }
}
