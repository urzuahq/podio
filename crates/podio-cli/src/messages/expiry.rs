use podio_state::{Actor, Collection, State};
use serde_json::{json, Map, Value};

use super::ledger::{owed_all, undelivered_all};
use super::out::{out, truthy};
use super::{read_only, time, tx, Result};
use crate::scope::Ctx;

const DEFAULT: &str = "24h";

#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    cmd: Sub,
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

pub(super) fn run(ctx: &Ctx, who: &Actor, a: Args) -> Result<()> {
    match a.cmd {
        Sub::Config { expire_after } => set(ctx, who, &expire_after),
        Sub::List { expired } => list(ctx, expired),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Window {
    Never,
    Secs(f64),
}

impl Window {
    pub(super) fn parse(s: &str) -> Option<Self> {
        if s == "never" {
            return Some(Self::Never);
        }
        let unit = match s.chars().last()? {
            'm' => 60.0,
            'h' => 3600.0,
            'd' => 86_400.0,
            _ => return None,
        };
        let n = &s[..s.len() - 1];
        let ok = (1..=6).contains(&n.len())
            && !n.starts_with('0')
            && n.bytes().all(|b| b.is_ascii_digit());
        n.parse::<u32>()
            .ok()
            .filter(|_| ok)
            .map(|n| Self::Secs(f64::from(n) * unit))
    }

    /// A stamp that does not parse never expires.
    pub(super) fn expired(self, stamp: Option<&Value>, now: f64) -> bool {
        let Self::Secs(window) = self else {
            return false;
        };
        stamp
            .and_then(Value::as_str)
            .and_then(time::parse)
            .is_some_and(|at| now - at > window)
    }
}

pub(super) fn text(st: &State) -> String {
    st.meta
        .get("messages")
        .and_then(|m| m.get("expire_after"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT)
        .to_string()
}

pub(super) fn window(st: &State) -> Result<Window> {
    match st.meta.get("messages") {
        None => {}
        Some(Value::Object(o)) => {
            if let Some(v) = o.get("expire_after") {
                return v.as_str().and_then(Window::parse).ok_or_else(|| {
                    format!(
                        "meta.messages.expire_after {}: <n>m, <n>h, <n>d or never",
                        super::out::repr(&super::out::display(Some(v)))
                    )
                });
            }
        }
        Some(_) => return Err("meta.messages: an object".into()),
    }
    Window::parse(DEFAULT).ok_or_else(|| "default window".into())
}

pub(super) fn set(ctx: &Ctx, who: &Actor, expire_after: &str) -> Result<()> {
    if Window::parse(expire_after).is_none() {
        return Err(format!(
            "--expire-after {}: <n>m, <n>h, <n>d or never",
            super::out::repr(expire_after)
        ));
    }
    let messages = tx(ctx, who, |st| {
        let mut messages = match st.meta.get("messages") {
            Some(Value::Object(o)) => o.clone(),
            _ => Map::new(),
        };
        messages.insert("expire_after".into(), json!(expire_after));
        st.meta
            .insert("messages".into(), Value::Object(messages.clone()));
        Ok(messages)
    })?;
    out(&json!({"messages": messages}));
    Ok(())
}

/// Every message that is still owed or undelivered but past the window, and unread inbox items past it.
pub(super) fn list(ctx: &Ctx, expired_only: bool) -> Result<()> {
    let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
    let w = window(&st)?;
    let now = time::now();
    let (owed, lost) = (owed_all(&st), undelivered_all(&st));
    let rows: Vec<Value> = st
        .list(Collection::Messages)
        .iter()
        .filter_map(|m| {
            let open = owed.iter().chain(&lost).any(|o| std::ptr::eq(*o, m));
            let expired = open && w.expired(m.get("sent"), now);
            if expired_only && !expired {
                return None;
            }
            let mut row = m.clone();
            row.as_object_mut()?
                .insert("expired".into(), expired.into());
            Some(row)
        })
        .collect();
    let inbox: Vec<&Value> = st
        .list(Collection::Inbox)
        .iter()
        .filter(|m| !truthy(m.get("read_at")) && w.expired(m.get("at"), now))
        .collect();
    out(&json!({"expire_after": text(&st), "messages": rows, "inbox": inbox}));
    Ok(())
}

/// The items still inside the window, by their `stamp` field.
pub(crate) fn live<'a>(
    st: &State,
    items: Vec<&'a Value>,
    stamp: &str,
) -> std::result::Result<Vec<&'a Value>, String> {
    let w = window(st)?;
    let now = time::now();
    Ok(items
        .into_iter()
        .filter(|m| !w.expired(m.get(stamp), now))
        .collect())
}
