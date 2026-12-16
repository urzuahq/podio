//! Messages between threads, central's inbox, the reply ledger, spend, and the waiting line.

use std::process::ExitCode;

use podio_state::{Actor, Collection, Error, State, Store};
use serde_json::Value;

use crate::scope::Ctx;

mod cost;
pub(crate) mod deliver;
pub(crate) mod expiry;
mod inbox;
pub(crate) mod ledger;
mod out;
pub(crate) use out::{indented, pretty};
mod send;
pub(crate) use send::{send_logged, Outgoing};
mod spend;
pub(crate) mod time;
pub(crate) mod waiting;

pub(crate) type Result<T> = std::result::Result<T, String>;

#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// The "Still waiting on you" block for chat, from state; `--line` is one line for a host to show.
    Waiting(waiting::Args),
    /// Central's inbox: unread first, one line each; marks them read unless --peek.
    Inbox(inbox::Args),
    /// Messages still waiting for a reply; `--by` who owes, `--to` who is owed.
    Owed(ledger::Filter),
    /// Messages logged but not delivered.
    Undelivered(ledger::Filter),
    /// Spend ledger: add | report | measure.
    Spend(spend::Args),
    /// Message a roster thread with the standard header, and log it.
    Send(send::Args),
    /// Messages: list, and central's release, mute and unmute of direct messages.
    Messages(expiry::Args),
    /// Mark a sent message as answered.
    Replied(send::Id),
    #[expect(
        clippy::doc_markdown,
        reason = "clap prints backticks in help text literally"
    )]
    /// Mark a message sent by hand (t3_thread_send) as delivered.
    Delivered(send::Id),
    /// Retry delivering a message that did not arrive.
    Resend(send::Id),
}

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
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
        Cmd::Inbox(a) => inbox::run(ctx, &who, a)?,
        Cmd::Owed(f) => ledger::run_owed(ctx, &who, &f)?,
        Cmd::Undelivered(f) => ledger::run_undelivered(ctx, &who, &f)?,
        Cmd::Spend(a) => spend::run(ctx, &who, a)?,
        Cmd::Messages(a) => expiry::run(ctx, &who, a)?,
        Cmd::Send(a) => return send::run(ctx, &who, a),
        Cmd::Replied(a) => send::replied(ctx, &who, a)?,
        Cmd::Delivered(a) => send::delivered(ctx, &who, a)?,
        Cmd::Resend(a) => return send::resend(ctx, &who, a),
    }
    Ok(ExitCode::SUCCESS)
}

/// The actor, checked as the running engine checks it before any command runs.
fn actor_of(ctx: &Ctx) -> Result<Actor> {
    let s = ctx.actor.as_deref().unwrap_or("central");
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

fn find_mut<'a>(
    st: &'a mut State,
    coll: Collection,
    id: &str,
    what: &str,
) -> Result<&'a mut Value> {
    st.list_mut(coll)
        .iter_mut()
        .find(|it| out::display(it.get("id")) == id)
        .ok_or_else(|| format!("no {what} {}", out::repr(id)))
}

/// One write transaction. A failure the command reports in its own words rolls the change back
/// and comes out as that text.
fn tx<T>(ctx: &Ctx, who: &Actor, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
    scope_name(ctx)?;
    let mut store = ctx.open()?;
    let mut said = None;
    let done = store.edit(who, |st| {
        f(st).map_err(|m| {
            said = Some(m);
            Error::Invalid {
                field: String::new(),
                message: String::new(),
            }
        })
    });
    done.map_err(|e| said.unwrap_or_else(|| e.to_string()))
}

/// A write transaction whose outside effect (a delivery) happens only once the change is known to
/// be allowed: `decide` makes the change, `finish` completes it with the effect's outcome.
fn tx_then<D, T>(
    ctx: &Ctx,
    who: &Actor,
    decide: impl FnOnce(&mut State) -> Result<D>,
    finish: impl FnOnce(D, &mut State) -> Result<T>,
) -> Result<T> {
    scope_name(ctx)?;
    let mut store = ctx.open()?;
    let said = std::cell::RefCell::new(None);
    let refused = |m: String| {
        *said.borrow_mut() = Some(m);
        Error::Invalid {
            field: String::new(),
            message: String::new(),
        }
    };
    let done = store.edit_then(
        who,
        |st| decide(st).map_err(refused),
        |d, st| finish(d, st).map_err(refused),
    );
    done.map_err(|e| said.take().unwrap_or_else(|| e.to_string()))
}
