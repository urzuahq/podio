use podio_state::{Actor, Collection, State};
use serde_json::{json, Value};

use super::out::{self, float_sum, num, out, pretty, round, truthy};
use super::{cost, find, read_only, time, tx, Result};
use crate::records::clock;
use crate::scope::Ctx;

#[derive(clap::ValueEnum, Clone, Copy)]
pub(super) enum Verb {
    Add,
    Report,
    Measure,
}

#[derive(clap::Args)]
pub(crate) struct Args {
    verb: Verb,
    pub domain: Option<String>,
    #[arg(allow_negative_numbers = true)]
    pub amount: Option<f64>,
    #[arg(long, default_value = "")]
    pub what: String,
    /// Measure the dollars from a Claude session's transcript: an id under ~/.claude*/projects, or a path.
    #[arg(long, value_name = "ID|PATH")]
    pub session: Option<String>,
    #[arg(long, hide = true)]
    pub measured: bool,
}

enum Amount {
    Int(i64),
    Float(f64),
}

/// `sum()` over spend amounts, which stays an integer while every amount is one.
fn total(amounts: &[Value]) -> Amount {
    if amounts.iter().all(serde_json::Value::is_i64) {
        return Amount::Int(amounts.iter().filter_map(Value::as_i64).sum());
    }
    Amount::Float(float_sum(amounts.iter().filter_map(Value::as_f64)))
}

pub(super) fn report(st: &State, name: &str) -> Result<Value> {
    let t = find(st.list(Collection::Threads), "name", name, "thread")?;
    let budget = match t.get("budget") {
        Some(b) if truthy(Some(b)) => b.as_f64().ok_or("a budget is not a number")?,
        _ => 0.0,
    };
    let period = t.get("period").cloned().unwrap_or_else(|| json!("week"));
    let start = clock::period_start(period.as_str().unwrap_or("week"), clock::now_secs()) as f64;
    let mut amounts = Vec::new();
    for s in st.list(Collection::Spend) {
        if s.get("domain").and_then(Value::as_str) != Some(name) {
            continue;
        }
        let when = s
            .get("when")
            .and_then(Value::as_str)
            .and_then(time::parse)
            .ok_or("a spend row has no readable time")?;
        if when >= start {
            amounts.push(s.get("amount").cloned().unwrap_or(Value::Null));
        }
    }
    let (used, used_f) = match total(&amounts) {
        Amount::Int(i) => (json!(i), i as f64),
        Amount::Float(f) => (num(round(f, 2)), f),
    };
    let percent = if budget == 0.0 {
        Value::Null
    } else {
        json!((100.0 * used_f / budget).round_ties_even() as i64)
    };
    Ok(json!({
        "domain": name,
        "used": used,
        "budget": num(budget),
        "period": period,
        "percent": percent,
    }))
}

pub(super) fn run(ctx: &Ctx, who: &Actor, a: Args) -> Result<()> {
    match a.verb {
        Verb::Measure => {
            let Some(session) = a.session else {
                return Err("podio spend measure --session <session id or transcript path>".into());
            };
            let table = pricing(ctx)?;
            let table = table.as_ref().map(|(rows, version)| cost::Table {
                rows,
                version: version.clone(),
            });
            let path = cost::find_transcript(&session).map_err(|e| format!("--session: {e}"))?;
            let m = cost::measure(&path, table.as_ref()).map_err(|e| format!("--session: {e}"))?;
            println!("{}", pretty(&m));
            Ok(())
        }
        Verb::Report => {
            let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
            let mut rows = Vec::new();
            for t in st.list(Collection::Threads) {
                if truthy(t.get("budget")) {
                    let name = t.get("name").and_then(Value::as_str).unwrap_or_default();
                    rows.push(report(&st, name)?);
                }
            }
            out(&Value::Array(rows));
            Ok(())
        }
        Verb::Add => add(ctx, who, a),
    }
}

const THRESHOLDS: [i64; 3] = [50, 80, 100];

fn stem(path: &str) -> Value {
    let name = path.rsplit('/').next().unwrap_or_default();
    let stem = match name.rsplit_once('.') {
        Some((left, _)) if !left.is_empty() => left,
        _ => name,
    };
    if stem.is_empty() {
        Value::Null
    } else {
        stem.into()
    }
}

/// What `spend measure` prints, carried in on stdin by the relay.
fn carried() -> Result<Value> {
    let bad = || "--measured: expected the JSON `podio spend measure` prints, on stdin".to_string();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).map_err(|e| e.to_string())?;
    let m: Value = serde_json::from_str(&text).map_err(|_| bad())?;
    match m.get("dollars").and_then(Value::as_f64) {
        Some(d) if m.is_object() && d >= 0.0 => Ok(m),
        _ => Err(bad()),
    }
}

/// The scope's `meta.pricing` table, when it has one; read before the write so a bad transcript
/// leaves no store behind.
fn pricing(ctx: &Ctx) -> Result<Option<(Vec<Value>, Value)>> {
    let Some(st) = read_only(ctx).ok().and_then(|s| s.read().ok()) else {
        return Ok(None);
    };
    let Some(rows) = st
        .meta
        .get("pricing")
        .and_then(Value::as_array)
        .filter(|r| !r.is_empty())
    else {
        return Ok(None);
    };
    match st.meta.get("pricing_version") {
        Some(v) if v.as_str().is_some_and(|s| !s.is_empty()) => Ok(Some((rows.clone(), v.clone()))),
        _ => Err("meta.pricing has no meta.pricing_version to name it; central sets one before sessions are priced from it".into()),
    }
}

/// A roster name the state docs accept in a `domain` field.
fn is_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn usage_rows(path: &std::path::Path, domain: &str) -> Result<Vec<Value>> {
    let now = podio_state::now();
    Ok(cost::messages(path)?
        .into_iter()
        .filter_map(|m| {
            let model = m.model.filter(|m| !m.is_empty() && m != "<synthetic>")?;
            let mut row = json!({
                "thread": domain, "domain": domain, "msg_id": m.id,
                "ts": m.ts.unwrap_or_else(|| now.clone()), "model": model,
                "input": m.tokens[0], "output": m.tokens[1], "cache_read": m.tokens[2],
                "cache_write_5m": m.tokens[3], "cache_write_1h": m.tokens[4],
            });
            if !is_name(domain) {
                row.as_object_mut()?.remove("domain");
            }
            Some(row)
        })
        .collect())
}

fn add(ctx: &Ctx, who: &Actor, a: Args) -> Result<()> {
    if let Actor::Domain(dom) = who {
        if a.domain.as_deref() != Some(dom) {
            return Err(format!(
                "domain/{dom} logs only its own spend: podio spend add {dom} <amount> --what ..."
            ));
        }
    }
    let Some(domain) = a.domain.clone().filter(|d| !d.is_empty()) else {
        return Err(
            "podio spend add <domain> (<dollars> | --session <id or path>) --what ...".into(),
        );
    };
    let session = a.session.clone().filter(|s| !s.is_empty());
    let mut entry = serde_json::Map::new();
    entry.insert("domain".into(), domain.clone().into());
    entry.insert("amount".into(), a.amount.map_or(Value::Null, num));
    entry.insert("what".into(), a.what.clone().into());
    let mut usage = Vec::new();
    if session.is_some() || a.measured {
        if a.amount.is_some() {
            return Err("give dollars or --session, not both: --session measures the dollars from the transcript".into());
        }
        let m = if a.measured {
            carried()?
        } else {
            let found = session.as_deref().unwrap_or_default();
            let table = pricing(ctx)?;
            let table = table.as_ref().map(|(rows, version)| cost::Table {
                rows,
                version: version.clone(),
            });
            let path = cost::find_transcript(found).map_err(|e| format!("--session: {e}"))?;
            let m = cost::measure(&path, table.as_ref()).map_err(|e| format!("--session: {e}"))?;
            usage = usage_rows(&path, &domain)?;
            m
        };
        let from = m
            .get("transcript")
            .filter(|t| truthy(Some(t)))
            .map(|t| out::display(Some(t)))
            .or(session)
            .unwrap_or_default();
        if !truthy(m.get("price_version")) {
            return Err("--measured: the measurement names no price_version".into());
        }
        entry.insert("amount".into(), m["dollars"].clone());
        entry.insert("measured".into(), true.into());
        entry.insert("price_version".into(), m["price_version"].clone());
        entry.insert("session".into(), stem(&from));
        entry.insert(
            "tokens".into(),
            m.get("tokens").cloned().unwrap_or(Value::Null),
        );
        if truthy(m.get("unpriced")) {
            entry.insert("unpriced".into(), m["unpriced"].clone());
        }
        if let Some(s) = entry["session"].as_str() {
            for u in &mut usage {
                u["session"] = s.into();
            }
        }
    } else if a.amount.is_none() {
        return Err("podio spend add <domain> <dollars> --what ..., or --session <id or path> to measure a Claude session".into());
    }
    let shown = tx(ctx, who, |st| {
        let before = report(st, &domain)?;
        let mut row = entry.clone();
        row.insert("when".into(), podio_state::now().into());
        st.list_mut(Collection::Spend).push(Value::Object(row));
        for u in usage {
            let key = u["msg_id"].as_str().unwrap_or_default().to_string();
            if st.get(Collection::Usage, &key).is_none() {
                st.list_mut(Collection::Usage).push(u);
            }
        }
        let after = report(st, &domain)?;
        let pct = |r: &Value| r["percent"].as_i64();
        let crossed: Vec<i64> = THRESHOLDS
            .into_iter()
            .filter(|t| pct(&after).is_some_and(|p| pct(&before).unwrap_or(0) < *t && *t <= p))
            .collect();
        if let Some(top) = crossed.last() {
            st.list_mut(Collection::Changes).push(json!({
                "when": podio_state::now(),
                "text": format!("{domain} reached {top}% of its budget."),
            }));
        }
        let mut o = after.as_object().cloned().unwrap_or_default();
        o.insert("added".into(), entry["amount"].clone());
        for k in ["price_version", "session", "unpriced"] {
            if let Some(v) = entry.get(k) {
                o.insert(k.into(), v.clone());
            }
        }
        o.insert("crossed".into(), json!(crossed));
        o.insert("stop".into(), pct(&after).is_some_and(|p| p >= 100).into());
        Ok(Value::Object(o))
    })?;
    out(&shown);
    Ok(())
}
