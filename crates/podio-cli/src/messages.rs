//! Messages between threads, central's inbox, the reply ledger, spend, and the waiting line.

use std::process::ExitCode;

use podio_state::{Actor, Store};
use serde_json::Value;

use crate::scope::Ctx;

mod cost;
mod inbox;
mod ledger;
mod out;
mod spend;
mod time;
mod waiting;

pub type Result<T> = std::result::Result<T, String>;

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// The "Still waiting on you" block for chat, from state; `--line` is one line for a host to show.
    Waiting(waiting::Args),
    /// Central's inbox: unread first, one line each; marks them read unless --peek.
    Inbox(inbox::Args),
    /// Messages still waiting for a reply.
    Owed,
    /// Messages logged but not delivered.
    Undelivered,
    /// Spend ledger: add | report | measure.
    Spend(spend::Args),
}

pub fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    match dispatch(cmd, ctx) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("podio: {message}");
            ExitCode::from(1)
        }
    }
}

fn dispatch(cmd: Cmd, ctx: &Ctx) -> Result<ExitCode> {
    let who = actor_of(ctx)?;
    match cmd {
        Cmd::Waiting(a) => waiting::run(ctx, a)?,
        Cmd::Inbox(a) if !a.reads_only() => return Ok(hand_off()),
        Cmd::Inbox(a) => inbox::run(ctx, &who, a)?,
        Cmd::Owed => ledger::run_owed(ctx)?,
        Cmd::Undelivered => ledger::run_undelivered(ctx)?,
        Cmd::Spend(a) if spend::is_add(&a) => return Ok(hand_off()),
        Cmd::Spend(a) => spend::run(ctx, a)?,
    }
    Ok(ExitCode::SUCCESS)
}

/// The actor, checked as the running engine checks it before any command runs.
fn actor_of(ctx: &Ctx) -> Result<Actor> {
    let s = ctx.actor.as_str();
    let ok = |name: &str, allowed: fn(char) -> bool| {
        let mut c = name.chars();
        c.next()
            .is_some_and(|f| f.is_ascii_lowercase() || f.is_ascii_digit())
            && name.chars().all(allowed)
    };
    let lower = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    let valid = s == "central"
        || s.strip_prefix("kit/").is_some_and(|n| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_lowercase() || c == '-')
        })
        || s.strip_prefix("user/")
            .is_some_and(|n| !n.is_empty() && !n.contains(char::is_whitespace))
        || ["domain/", "deploy/", "host/", "task/"]
            .iter()
            .any(|t| s.strip_prefix(t).is_some_and(|n| ok(n, lower)));
    if !valid {
        return Err(format!(
            "actor {}: central, or <tier>/<name> such as domain/api",
            out::repr(s)
        ));
    }
    if s.starts_with("task/") {
        return Err(format!(
            "{s} may run only `podio prove` and `podio proof`; the domain records everything else"
        ));
    }
    ctx.actor()
}

fn scope_name(ctx: &Ctx) -> Result<&str> {
    let scope = ctx.scope()?;
    let valid = scope.len() <= 41
        && scope.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && scope
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if valid {
        Ok(scope)
    } else {
        Err("scope must be lowercase letters, digits and dashes".into())
    }
}

fn read_only(ctx: &Ctx) -> Result<Store> {
    scope_name(ctx)?;
    ctx.open_read_only()
}

fn find<'a>(items: &'a [Value], key: &str, value: &str, what: &str) -> Result<&'a Value> {
    items
        .iter()
        .find(|it| out::display(it.get(key)) == value)
        .ok_or_else(|| format!("no {what} {}", out::repr(value)))
}

/// Runs this command in the engine named by `PODIO_FALLBACK`, for what this build doesn't do yet.
fn hand_off() -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let Some(engine) = std::env::var_os("PODIO_FALLBACK").filter(|e| !e.is_empty()) else {
        eprintln!("podio: this command isn't built here yet; set PODIO_FALLBACK to the engine that has it");
        return ExitCode::from(1);
    };
    let mut cmd = std::process::Command::new(engine);
    cmd.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        eprintln!("podio: can't run PODIO_FALLBACK: {}", cmd.exec());
        ExitCode::from(1)
    }
    #[cfg(not(unix))]
    match cmd.status() {
        Ok(s) => ExitCode::from(s.code().unwrap_or(1) as u8),
        Err(e) => {
            eprintln!("podio: can't run PODIO_FALLBACK: {e}");
            ExitCode::from(1)
        }
    }
}
