use podio_state::{Collection, State};
use serde_json::{Map, Value};

use super::out::{num, out, round, truthy};
use super::{expiry, time};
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

pub(super) fn undelivered(st: &State) -> Result<Vec<&Value>> {
    expiry::live(st, undelivered_all(st), "sent")
}

pub(super) fn owed(st: &State) -> Result<Vec<&Value>> {
    expiry::live(st, owed_all(st), "sent")
}

pub(super) fn run_undelivered(ctx: &Ctx) -> Result<()> {
    let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
    let rows: Vec<Value> = undelivered(&st)?
        .into_iter()
        .map(|m| {
            let mut row = Map::new();
            for k in [
                "id", "to", "kind", "ref", "sent", "summary", "route", "error",
            ] {
                row.insert(k.into(), m.get(k).cloned().unwrap_or(Value::Null));
            }
            Value::Object(row)
        })
        .collect();
    out(&Value::Array(rows));
    Ok(())
}

pub(super) fn run_owed(ctx: &Ctx) -> Result<()> {
    let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
    let now = time::now();
    let mut rows = Vec::new();
    for m in owed(&st)? {
        let sent = m
            .get("sent")
            .and_then(Value::as_str)
            .and_then(time::parse)
            .ok_or_else(|| "a message has no readable sent time".to_string())?;
        let mut row = m.clone();
        let hours = round((now - sent) / 3600.0, 1);
        row.as_object_mut()
            .ok_or("a message is not an object")?
            .insert("waiting_hours".into(), num(hours));
        rows.push(row);
    }
    out(&Value::Array(rows));
    Ok(())
}
