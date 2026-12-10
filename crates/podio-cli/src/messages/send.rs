use std::io::Read;
use std::process::ExitCode;

use podio_state::{Actor, Collection, State};
use serde_json::{json, Map, Value};

use super::deliver::{deliver, hint, plan, Outcome, Plan};
use super::out::{display, out, truthy};
use super::{find_mut, tx, tx_then, Result};
use crate::scope::Ctx;

const KINDS: [&str; 7] = [
    "ask",
    "report",
    "request",
    "decision-needed",
    "fyi",
    "ack",
    "reply",
];
const QUIET_KINDS: [&str; 3] = ["fyi", "report", "ack"];

#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    cmd: Option<Sub>,
    /// The roster thread to message.
    to: Option<String>,
    /// The text, or - for stdin.
    message: Option<String>,
    #[arg(long)]
    kind: Option<String>,
    #[arg(long = "ref")]
    reference: Option<String>,
    #[expect(
        clippy::doc_markdown,
        reason = "clap prints backticks in help text literally"
    )]
    /// Who it is from; default $PODIO_ACTOR, else central.
    #[arg(long = "from")]
    sender: Option<String>,
    #[arg(long)]
    needs_reply: bool,
    /// Log it as not delivered and print it, without sending.
    #[arg(long = "print")]
    print_only: bool,
    /// Wake central for an fyi, report or ack that can't wait.
    #[arg(long)]
    wake: bool,
}

struct Outgoing {
    to: String,
    message: String,
    kind: String,
    reference: Option<String>,
    sender: Option<String>,
    needs_reply: bool,
    print_only: bool,
    wake: bool,
}

#[derive(clap::Subcommand)]
enum Sub {
    /// Set when an unanswered message expires (central only).
    Config {
        /// <n>m, <n>h, <n>d or never; default 24h.
        #[arg(long)]
        expire_after: String,
    },
    /// List sent messages, each marked expired or not.
    List {
        /// Only the expired ones, and unread inbox items past the window.
        #[arg(long)]
        expired: bool,
    },
}

#[derive(clap::Args)]
pub(crate) struct Id {
    pub id: String,
}

fn is_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r'
            | '\x0b'
            | '\x0c'
            | '\x1c'
            | '\x1d'
            | '\x1e'
            | '\u{85}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// Python `str.strip()`.
pub(super) fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

fn first_line(s: &str, n: usize) -> Result<String> {
    let body = strip(s);
    if body.is_empty() {
        return Err("empty message".into());
    }
    let line = body.split(is_break).next().unwrap_or_default();
    Ok(line.chars().take(n).collect())
}

/// A roster thread by name; `central` also finds the scope's central-tier thread under any name.
fn roster_thread(st: &State, name: &str) -> Result<Value> {
    let threads = st.list(Collection::Threads);
    let named = |n: &str| threads.iter().find(|t| display(t.get("name")) == n);
    let central = || {
        threads
            .iter()
            .find(|t| t.get("tier").and_then(Value::as_str) == Some("central"))
    };
    named(name)
        .or_else(|| if name == "central" { central() } else { None })
        .cloned()
        .ok_or_else(|| {
            if name == "central" {
                "no central thread on the roster; central runs: podio thread add central --tier central --id <its thread id> --env <its environment id> --link <its link>".to_string()
            } else {
                format!("no thread {}", super::out::repr(name))
            }
        })
}

fn set(m: &mut Value, k: &str, v: Value) {
    if let Some(o) = m.as_object_mut() {
        o.insert(k.into(), v);
    }
}

/// What a delivery attempt did to the message it was for.
fn record(m: &mut Value, d: &Outcome) {
    set(m, "delivered", d.delivered.into());
    set(m, "route", d.route.into());
    if d.delivered {
        set(m, "delivered_at", podio_state::now().into());
        if let Some(o) = m.as_object_mut() {
            o.shift_remove("error");
        }
    } else {
        set(
            m,
            "error",
            d.error.clone().map_or(Value::Null, Value::String),
        );
    }
}

/// A message to deliver once the write that logs it is known to be allowed.
struct Pending {
    id: Value,
    to_name: String,
    to: Value,
    plan: Plan,
    text: String,
    needs_reply: bool,
}

type Shown = (Option<Value>, ExitCode, Option<(String, String)>);

enum Decided {
    Done(Shown),
    Deliver(Pending),
}

pub(super) fn run(ctx: &Ctx, who: &Actor, a: Args) -> Result<ExitCode> {
    match a.cmd {
        Some(Sub::Config { expire_after }) => {
            super::expiry::set(ctx, who, &expire_after)?;
            return Ok(ExitCode::SUCCESS);
        }
        Some(Sub::List { expired }) => {
            super::expiry::list(ctx, expired)?;
            return Ok(ExitCode::SUCCESS);
        }
        None => {}
    }
    let (Some(to), Some(message), Some(kind)) = (a.to, a.message, a.kind) else {
        return Err(
            "send needs <TO> <MESSAGE> and --kind (or the config and list subcommands)".into(),
        );
    };
    let a = Outgoing {
        to,
        message,
        kind,
        reference: a.reference,
        sender: a.sender,
        needs_reply: a.needs_reply,
        print_only: a.print_only,
        wake: a.wake,
    };
    if !KINDS.contains(&a.kind.as_str()) {
        return Err(
            "kind: one of ('ask', 'report', 'request', 'decision-needed', 'fyi', 'ack', 'reply')"
                .into(),
        );
    }
    let body = if a.message == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| e.to_string())?;
        s
    } else {
        a.message
    };
    if std::env::var_os("PODIO_RELAYED").is_some_and(|v| !v.is_empty())
        && a.sender
            .as_deref()
            .is_some_and(|s| !s.is_empty() && s != who.to_string())
    {
        return Err("--from isn't allowed over the relay: you send as yourself".into());
    }
    let sender = a
        .sender
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| who.to_string());
    let needs_reply = a.needs_reply || a.kind == "ask";
    let reference = a.reference.clone().map_or(Value::Null, Value::String);
    let decided = |st: &mut State| -> Result<Decided> {
        let to = roster_thread(st, &a.to)?;
        if to.get("tier").and_then(Value::as_str) == Some("central") {
            let mode = st
                .meta
                .get("central_wake")
                .cloned()
                .unwrap_or_else(|| json!("default"));
            let quiet = match mode.as_str() {
                Some("never") => true,
                Some("urgent") => !a.wake,
                Some("default") => QUIET_KINDS.contains(&a.kind.as_str()) && !a.wake,
                _ => return Err(format!("central_wake {}", display(Some(&mode)))),
            };
            let at = podio_state::now();
            let text = strip(&body).to_string();
            let mut item = Map::new();
            item.insert("id".into(), st.next_id().into());
            item.insert("from".into(), sender.clone().into());
            item.insert("kind".into(), a.kind.clone().into());
            item.insert("ref".into(), reference.clone());
            item.insert("at".into(), at.clone().into());
            item.insert("woke".into(), (!quiet).into());
            item.insert("summary".into(), first_line(&body, 160)?.into());
            item.insert("text".into(), text.into());
            if a.wake {
                item.insert("wake_asked".into(), true.into());
            }
            let id = item["id"].clone();
            st.list_mut(Collection::Inbox).push(Value::Object(item));
            if quiet && !QUIET_KINDS.contains(&a.kind.as_str()) && truthy(st.meta.get("idle_since"))
            {
                st.meta.remove("idle_since");
                st.meta
                    .entry("pull_needed_since")
                    .or_insert_with(|| at.clone().into());
            }
            if quiet {
                let last = st.meta.get("last_pull").cloned().unwrap_or(Value::Null);
                return Ok(Decided::Done((
                    Some(json!({"id": id, "to": a.to, "inbox": true, "woke": false,
                                "central_wake": mode, "central_last_pulled": last})),
                    ExitCode::SUCCESS,
                    None,
                )));
            }
        }
        let to_central = to.get("tier").and_then(Value::as_str) == Some("central");
        if matches!(who, Actor::Domain(_)) && !to_central && a.kind != "ask" {
            return Err(
                "domains message other threads through central, or `--kind ask` another domain: podio send central ...".into(),
            );
        }
        let header = format!(
            "FROM: {sender} · KIND: {} · REF: {}",
            a.kind,
            a.reference
                .as_deref()
                .filter(|r| !r.is_empty())
                .unwrap_or("-")
        );
        let text = format!("{header}\n\n{}\n", strip(&body));
        let id = st.next_id();
        let mut m = json!({"id": id, "to": a.to, "kind": a.kind, "ref": reference,
                           "sent": podio_state::now(), "needs_reply": needs_reply,
                           "summary": first_line(&body, 120)?, "text": text});
        let thread_id = truthy(to.get("thread_id"));
        if a.print_only || !thread_id {
            set(&mut m, "delivered", false.into());
            st.list_mut(Collection::Messages).push(m);
            let note = format!(
                "\n[podio: message {id} logged as not delivered; run `podio delivered {id}` once sent]\n"
            );
            return Ok(Decided::Done((None, ExitCode::SUCCESS, Some((text, note)))));
        }
        let route = plan(&to)?;
        set(&mut m, "delivered", false.into());
        st.list_mut(Collection::Messages).push(m);
        Ok(Decided::Deliver(Pending {
            id: json!(id),
            to_name: a.to.clone(),
            to,
            plan: route,
            text,
            needs_reply,
        }))
    };
    let (shown, code, note) = tx_then(ctx, who, decided, |d, st| match d {
        Decided::Done(shown) => Ok(shown),
        Decided::Deliver(p) => {
            let d = deliver(&p.plan, &p.text)?;
            let slot = find_mut(st, Collection::Messages, &display(Some(&p.id)), "message")?;
            record(slot, &d);
            Ok(if d.delivered {
                (
                    Some(
                        json!({"id": p.id, "to": p.to_name, "route": d.route, "needs_reply": p.needs_reply}),
                    ),
                    ExitCode::SUCCESS,
                    None,
                )
            } else {
                let err = d.error.map_or(Value::Null, Value::String);
                (
                    Some(
                        json!({"id": p.id, "to": p.to_name, "delivered": false, "route": d.route,
                                "error": err, "next": hint(&p.to, &p.id)}),
                    ),
                    ExitCode::from(2),
                    None,
                )
            })
        }
    })?;
    if let Some(v) = shown {
        out(&v);
    }
    if let Some((text, note)) = note {
        print!("{text}");
        eprint!("{note}");
    }
    Ok(code)
}

pub(super) fn replied(ctx: &Ctx, who: &Actor, a: Id) -> Result<()> {
    let v = tx(ctx, who, |st| {
        let m = find_mut(st, Collection::Messages, &a.id, "message")?;
        set(m, "replied_at", podio_state::now().into());
        Ok(json!({"id": m["id"], "replied": true}))
    })?;
    out(&v);
    Ok(())
}

pub(super) fn delivered(ctx: &Ctx, who: &Actor, a: Id) -> Result<()> {
    let v = tx(ctx, who, |st| {
        let m = find_mut(st, Collection::Messages, &a.id, "message")?;
        set(m, "delivered", true.into());
        set(m, "delivered_at", podio_state::now().into());
        if let Some(o) = m.as_object_mut() {
            o.shift_remove("error");
        }
        Ok(json!({"id": m["id"], "delivered": true}))
    })?;
    out(&v);
    Ok(())
}

pub(super) fn resend(ctx: &Ctx, who: &Actor, a: Id) -> Result<ExitCode> {
    let decide = |st: &mut State| -> Result<(Value, Value, Plan)> {
        let m = find_mut(st, Collection::Messages, &a.id, "message")?.clone();
        let flag = m.get("delivered").cloned().unwrap_or(Value::Bool(true));
        if truthy(Some(&flag)) {
            return Err(format!("message {} was already delivered", a.id));
        }
        if !truthy(m.get("text")) {
            return Err(format!(
                "message {} has no stored text; send it again with `podio send`",
                a.id
            ));
        }
        let to_name = display(m.get("to"));
        let to = super::find(st.list(Collection::Threads), "name", &to_name, "thread")?.clone();
        let route = plan(&to)?;
        let slot = find_mut(st, Collection::Messages, &a.id, "message")?;
        record(
            slot,
            &Outcome {
                delivered: true,
                route: route.route,
                error: None,
            },
        );
        Ok((m, to, route))
    };
    let (v, code) = tx_then(ctx, who, decide, |(m, to, route), st| {
        let d = deliver(&route, &display(m.get("text")))?;
        let slot = find_mut(st, Collection::Messages, &a.id, "message")?;
        *slot = m.clone();
        record(slot, &d);
        Ok(if d.delivered {
            (
                json!({"id": m["id"], "delivered": true, "route": d.route}),
                ExitCode::SUCCESS,
            )
        } else {
            let err = d.error.map_or(Value::Null, Value::String);
            (
                json!({"id": m["id"], "delivered": false, "route": d.route, "error": err,
                       "next": hint(&to, &m["id"])}),
                ExitCode::from(2),
            )
        })
    })?;
    out(&v);
    Ok(code)
}
