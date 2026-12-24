use podio_state::{direct, Actor, Collection, State};
use serde_json::{Map, Value};

use super::out::{num, out, round, truthy};
use super::{deliver, expiry, retry, time};
use super::{read_only, Result};
use crate::scope::Ctx;

pub(super) fn undelivered_all(st: &State) -> Vec<&Value> {
    st.list(Collection::Messages)
        .iter()
        .filter(|m| m.get("delivered") == Some(&Value::Bool(false)))
        .collect()
}

pub(super) fn owed_all(st: &State) -> Vec<&Value> {
    st.list(Collection::Messages)
        .iter()
        .filter(|m| {
            truthy(m.get("needs_reply"))
                && !truthy(m.get("replied_at"))
                && m.get("delivered") != Some(&Value::Bool(false))
        })
        .collect()
}

pub(crate) fn undelivered(st: &State) -> Result<Vec<&Value>> {
    expiry::live(st, undelivered_all(st), "sent")
}

pub(crate) fn owed(st: &State) -> Result<Vec<&Value>> {
    expiry::live(st, owed_all(st), "sent")
}

#[derive(clap::Args)]
pub(crate) struct Filter {
    /// Only what this thread owes: messages addressed to it.
    #[arg(long)]
    by: Option<String>,
    /// Only what is owed to this thread: messages it sent.
    #[arg(long)]
    to: Option<String>,
}

/// Whether `m` passes the filter; a domain with none sees what it owes and is owed.
fn kept(m: &Value, f: &Filter, who: &Actor) -> bool {
    let to = m.get("to").and_then(Value::as_str);
    let from = m.get("from").and_then(Value::as_str);
    let sent_by = |n: &str| from.is_some_and(|f| f == n || direct::domain_of(f) == Some(n));
    match (&f.by, &f.to, who) {
        (None, None, Actor::Domain(d)) => to == Some(d.as_str()) || sent_by(d),
        (by, sent, _) => {
            by.as_deref().is_none_or(|b| to == Some(b)) && sent.as_deref().is_none_or(sent_by)
        }
    }
}

pub(super) fn run_undelivered(ctx: &Ctx, who: &Actor, f: &Filter) -> Result<()> {
    let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
    let rows: Vec<Value> = undelivered(&st)?
        .into_iter()
        .filter(|m| kept(m, f, who))
        .map(|m| {
            let mut row = Map::new();
            for k in [
                "id", "to", "from", "kind", "ref", "sent", "summary", "route", "error",
            ] {
                row.insert(k.into(), m.get(k).cloned().unwrap_or(Value::Null));
            }
            // A row from an older podio can hold a stack trace.
            if let Some(e) = m.get("error").and_then(Value::as_str) {
                row.insert("error".into(), deliver::brief(e).into());
            }
            row.insert(
                "owed_by".into(),
                m.get("to").cloned().unwrap_or(Value::Null),
            );
            row.insert("state".into(), retry::state(m).into());
            if retry::pending(m) {
                for (k, from) in [("tries", "tries"), ("next_try", "at"), ("until", "until")] {
                    row.insert(k.into(), m["retry"][from].clone());
                }
            }
            Value::Object(row)
        })
        .collect();
    out(&Value::Array(rows));
    Ok(())
}

pub(super) fn run_owed(ctx: &Ctx, who: &Actor, f: &Filter) -> Result<()> {
    let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
    let now = time::now();
    let mut rows = Vec::new();
    for m in owed(&st)?.into_iter().filter(|m| kept(m, f, who)) {
        let sent = m
            .get("sent")
            .and_then(Value::as_str)
            .and_then(time::parse)
            .ok_or_else(|| "a message has no readable sent time".to_string())?;
        let mut row = m.clone();
        let hours = round((now - sent) / 3600.0, 1);
        let o = row.as_object_mut().ok_or("a message is not an object")?;
        o.entry("from").or_insert(Value::Null);
        o.insert(
            "owed_by".into(),
            m.get("to").cloned().unwrap_or(Value::Null),
        );
        o.insert("waiting_hours".into(), num(hours));
        rows.push(row);
    }
    out(&Value::Array(rows));
    Ok(())
}
