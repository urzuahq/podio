use podio_state::{Collection, State};
use serde_json::{json, Value};

use super::out::{float_sum, num, out, pretty, round, truthy};
use super::{cost, find, read_only, time, Result};
use crate::scope::Ctx;

#[derive(clap::ValueEnum, Clone, Copy, PartialEq)]
pub enum Verb {
    Add,
    Report,
    Measure,
}

#[derive(clap::Args)]
pub struct Args {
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

pub fn is_add(a: &Args) -> bool {
    a.verb == Verb::Add
}

enum Amount {
    Int(i64),
    Float(f64),
}

/// `sum()` over spend amounts, which stays an integer while every amount is one.
fn total(amounts: &[Value]) -> Amount {
    if amounts.iter().all(|a| a.is_i64()) {
        return Amount::Int(amounts.iter().filter_map(Value::as_i64).sum());
    }
    Amount::Float(float_sum(amounts.iter().filter_map(Value::as_f64)))
}

pub fn report(st: &State, name: &str) -> Result<Value> {
    let t = find(st.list(Collection::Threads), "name", name, "thread")?;
    let budget = match t.get("budget") {
        Some(b) if truthy(Some(b)) => b.as_f64().ok_or("a budget is not a number")?,
        _ => 0.0,
    };
    let period = t.get("period").cloned().unwrap_or_else(|| json!("week"));
    let start = time::period_start(period.as_str() == Some("month"));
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
        Amount::Float(f) => {
            let r = round(f, 2);
            (num(r), r)
        }
    };
    let percent = if budget != 0.0 {
        json!((100.0 * used_f / budget).round_ties_even() as i64)
    } else {
        Value::Null
    };
    Ok(json!({
        "domain": name,
        "used": used,
        "budget": num(budget),
        "period": period,
        "percent": percent,
    }))
}

pub fn run(ctx: &Ctx, a: Args) -> Result<()> {
    match a.verb {
        Verb::Measure => {
            let Some(session) = a.session else {
                return Err("podio spend measure --session <session id or transcript path>".into());
            };
            let path = cost::find_transcript(&session).map_err(|e| format!("--session: {e}"))?;
            let m = cost::measure(&path).map_err(|e| format!("--session: {e}"))?;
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
        Verb::Add => unreachable!("handed off before this"),
    }
}
