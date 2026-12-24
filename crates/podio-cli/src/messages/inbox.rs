use crate::outside;
use podio_state::{Actor, Collection, State};
use serde_json::{json, Map, Value};

use super::expiry;
use super::out::{display, out, truthy};
use super::{find, read_only, tx, Result};
use crate::scope::Ctx;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Show one item in full.
    id: Option<String>,
    /// List without marking anything read.
    #[arg(long)]
    pub peek: bool,
    /// When central last pulled; how many messages you sent central hasn't read yet
    /// (`your_unread`); and, for a domain or task, the last messages sent to you (`to_you`). A
    /// domain has no inbox: messages to it are delivered into its thread.
    #[arg(long)]
    status: bool,
    /// List recent items, read or not.
    #[arg(long)]
    pub all: bool,
    #[arg(long, default_value_t = 50, allow_negative_numbers = true)]
    pub limit: i64,
}

fn meta_or(st: &State, key: &str, default: Value) -> Value {
    st.meta.get(key).cloned().unwrap_or(default)
}

/// How many of the latest messages addressed to a domain or task `--status` lists.
const TO_YOU: usize = 10;

fn status(st: &State, me_actor: &Actor) -> Result<Value> {
    let me = me_actor.to_string();
    let w = expiry::window(st)?;
    let now = super::time::now();
    let mine: Vec<&Value> = st
        .list(Collection::Inbox)
        .iter()
        .filter(|m| m.get("from").and_then(Value::as_str) == Some(&me) && !truthy(m.get("read_at")))
        .filter(|m| !w.expired(m.get("at"), now))
        .collect();
    let mut o = Map::new();
    o.insert(
        "central_pull".into(),
        meta_or(st, "central_pull", json!("ask")),
    );
    o.insert(
        "central_wake".into(),
        meta_or(st, "central_wake", json!("default")),
    );
    o.insert("last_pull".into(), meta_or(st, "last_pull", Value::Null));
    o.insert("idle".into(), truthy(st.meta.get("idle_since")).into());
    o.insert("idle_since".into(), meta_or(st, "idle_since", Value::Null));
    o.insert("your_unread".into(), mine.len().into());
    if let Actor::Domain(name) | Actor::Task(name) = me_actor {
        let mut to_you: Vec<Value> = st
            .list(Collection::Messages)
            .iter()
            .filter(|m| m.get("to").and_then(Value::as_str) == Some(name.as_str()))
            .map(|m| {
                let mut x = Map::new();
                for k in [
                    "id",
                    "from",
                    "kind",
                    "ref",
                    "sent",
                    "delivered",
                    "delivered_at",
                    "summary",
                ] {
                    if let Some(v) = m.get(k) {
                        x.insert(k.into(), v.clone());
                    }
                }
                Value::Object(x)
            })
            .collect();
        let keep = to_you.len().saturating_sub(TO_YOU);
        to_you.drain(..keep);
        o.insert("to_you".into(), Value::Array(to_you));
    }
    o.insert(
        "your_oldest_unread".into(),
        mine.first()
            .and_then(|m| m.get("at").cloned())
            .unwrap_or(Value::Null),
    );
    Ok(Value::Object(o))
}

pub(super) fn line(m: &Value) -> String {
    let flag = if truthy(m.get("read_at")) { "" } else { "* " };
    let reference = if truthy(m.get("ref")) {
        display(m.get("ref"))
    } else {
        "-".into()
    };
    format!(
        "{flag}#{} {} {} {reference}: {}",
        display(m.get("id")),
        display(m.get("kind")),
        display(m.get("from")),
        display(m.get("summary"))
    )
}

/// `items[-limit:]` as Python slices it.
pub(super) fn last(items: &[Value], limit: i64) -> &[Value] {
    let len = items.len() as i64;
    let start = if limit == 0 {
        0
    } else if limit > 0 {
        (len - limit).max(0)
    } else {
        (-limit).min(len)
    };
    &items[start as usize..]
}

/// A domain's inbox: the direct messages to it that did not wake it.
fn domain_inbox(ctx: &Ctx, who: &Actor, dom: &str, peek: bool) -> Result<()> {
    let waiting = |m: &Value| {
        m.get("to").and_then(Value::as_str) == Some(dom)
            && m.get("route").and_then(Value::as_str) == Some("inbox")
            && !truthy(m.get("read_at"))
    };
    let line = |m: &Value| {
        format!(
            "* #{} {} {} {}: {}",
            display(m.get("id")),
            display(m.get("kind")),
            display(m.get("from")),
            if truthy(m.get("ref")) {
                display(m.get("ref"))
            } else {
                "-".into()
            },
            display(m.get("summary"))
        )
    };
    let shown: Vec<String> = if peek {
        let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
        st.list(Collection::Messages)
            .iter()
            .filter(|m| waiting(m))
            .map(line)
            .collect()
    } else {
        tx(ctx, who, |st| {
            let at = podio_state::now();
            let mut shown = Vec::new();
            for m in st.list_mut(Collection::Messages) {
                if waiting(m) {
                    shown.push(line(m));
                    if let Some(o) = m.as_object_mut() {
                        o.insert("read_at".into(), at.clone().into());
                    }
                }
            }
            Ok(shown)
        })?
    };
    for l in &shown {
        println!("{}", outside::line(l));
    }
    if shown.is_empty() {
        println!("inbox: nothing unread");
    }
    Ok(())
}

pub(super) fn run(ctx: &Ctx, who: &Actor, a: Args) -> Result<()> {
    if a.status {
        let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
        out(&status(&st, who)?);
        return Ok(());
    }
    if let Actor::Domain(dom) = who {
        return domain_inbox(ctx, who, dom, a.peek);
    }
    if let Some(id) = &a.id {
        let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
        let m = find(st.list(Collection::Inbox), "id", id, "inbox item")?;
        println!(
            "#{} {} from {} · {} · {}\n\n{}",
            display(m.get("id")),
            display(m.get("kind")),
            display(m.get("from")),
            if truthy(m.get("ref")) {
                outside::line(&display(m.get("ref")))
            } else {
                "-".into()
            },
            display(m.get("at")),
            outside::message(&display(m.get("text")))
        );
        return Ok(());
    }
    let list = |st: &State| -> Result<Vec<String>> {
        let items = st.list(Collection::Inbox);
        let w = expiry::window(st)?;
        let now = super::time::now();
        let unread = items
            .iter()
            .filter(|m| !truthy(m.get("read_at")) && !w.expired(m.get("at"), now));
        Ok(if a.all {
            last(items, a.limit).iter().map(line).collect()
        } else {
            unread.map(line).collect()
        })
    };
    let shown = if a.peek {
        let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
        list(&st)?
    } else {
        tx(ctx, who, |st| {
            let shown = list(st)?;
            let at = podio_state::now();
            let w = expiry::window(st)?;
            let now = super::time::now();
            for m in st.list_mut(Collection::Inbox) {
                if !truthy(m.get("read_at")) && !w.expired(m.get("at"), now) {
                    if let Some(o) = m.as_object_mut() {
                        o.insert("read_at".into(), at.clone().into());
                    }
                }
            }
            Ok(shown)
        })?
    };
    for l in &shown {
        println!("{}", outside::line(l));
    }
    if shown.is_empty() {
        println!("inbox: nothing unread");
    }
    Ok(())
}
