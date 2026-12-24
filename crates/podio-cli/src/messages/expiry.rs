use podio_state::{direct, Actor, Collection, State};
use serde_json::{json, Value};

use super::ledger::{owed_all, undelivered_all};
use super::out::{out, truthy};
use super::{read_only, retry, time, tx, Result};
use crate::scope::Ctx;
use crate::settings::{self, Span};

const KEY: &str = "messages.expire_after";

#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    cmd: Sub,
}

#[derive(clap::Subcommand)]
enum Sub {
    /// List sent messages, each marked expired or not; `podio config set messages.expire_after` sets the window.
    List {
        /// Only the expired ones, and unread inbox items past the window.
        #[arg(long)]
        expired: bool,
    },
    /// Central: lift the hold on a chain that ran out of rounds.
    Release { chain: i64 },
    /// Central: refuse this domain's messages to other domains, asks included.
    Mute {
        domain: String,
        /// When the mute lapses: a time, or a duration such as 4h.
        #[arg(long)]
        until: Option<String>,
    },
    /// Central: lift a mute.
    Unmute { domain: String },
}

pub(super) fn run(ctx: &Ctx, who: &Actor, a: Args) -> Result<()> {
    let (meta_key, key, value, kind) = match a.cmd {
        Sub::List { expired } => return list(ctx, expired),
        Sub::Release { chain } => (
            direct::RELEASED,
            chain.to_string(),
            None,
            "message.released",
        ),
        Sub::Mute { domain, until } => {
            let until = match until {
                Some(u) => Value::String(
                    direct::deadline(&u, time::now() as i64)
                        .ok_or_else(|| format!("--until {u}: a time or a duration such as 4h"))?,
                ),
                None => Value::Null,
            };
            (direct::MUTED, domain, Some(until), "message.muted")
        }
        Sub::Unmute { domain } => (direct::MUTED, domain, None, "message.unmuted"),
    };
    if *who != Actor::Central {
        return Err(format!("{who} may not {kind}: it is central's"));
    }
    let payload = tx(ctx, who, |st| {
        let value = match (kind, value) {
            ("message.released", _) => {
                let last = st
                    .list(Collection::Messages)
                    .iter()
                    .filter_map(|m| m.get("id").and_then(Value::as_i64))
                    .max()
                    .unwrap_or(0);
                Some(json!(last))
            }
            (_, v) => v,
        };
        let entry = st.meta.entry(meta_key).or_insert_with(|| json!({}));
        let map = entry
            .as_object_mut()
            .ok_or_else(|| format!("meta.{meta_key} is not an object"))?;
        match &value {
            Some(v) => {
                map.insert(key.clone(), v.clone());
            }
            None => {
                map.shift_remove(&key);
            }
        }
        Ok(json!({"key": key, "value": value}))
    })?;
    let store = ctx.open()?;
    store
        .append_event(who, kind, Some(&key), &payload)
        .map_err(|e| e.to_string())?;
    out(&json!({kind: payload}));
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Window {
    Never,
    Secs(f64),
}

impl Window {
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

fn resolved(st: &State) -> Result<Value> {
    let r = settings::resolve(KEY, None, &st.meta)?;
    if r.invalid {
        return Err(r.problems.join("; "));
    }
    Ok(r.value)
}

pub(super) fn window(st: &State) -> Result<Window> {
    let v = resolved(st)?;
    match settings::duration(&v, true) {
        Some(Span::Never) => Ok(Window::Never),
        #[expect(
            clippy::cast_precision_loss,
            reason = "a window is far below 2^52 seconds"
        )]
        Some(Span::Secs(n)) => Ok(Window::Secs(n as f64)),
        None => Err(format!("{KEY}: {v} is not a duration")),
    }
}

/// Every message that is still owed or undelivered but past the window, and unread inbox items past it.
pub(super) fn list(ctx: &Ctx, expired_only: bool) -> Result<()> {
    let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
    let w = window(&st)?;
    let shown = resolved(&st)?;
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
            let o = row.as_object_mut()?;
            o.insert("expired".into(), expired.into());
            if let Some(state) = retry::state(m) {
                o.insert("state".into(), state.into());
            }
            Some(row)
        })
        .collect();
    let inbox: Vec<&Value> = st
        .list(Collection::Inbox)
        .iter()
        .filter(|m| !truthy(m.get("read_at")) && w.expired(m.get("at"), now))
        .collect();
    out(&json!({"expire_after": shown, "messages": rows, "inbox": inbox}));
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
