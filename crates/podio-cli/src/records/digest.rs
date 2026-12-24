use crate::outside::one_line;
use std::collections::BTreeSet;

use podio_state::{Collection, State};
use serde_json::{json, Number, Value};

use super::clock;
use super::common::{die, is_set, out, py_str, repr, text, Res};
use super::derive::{observe_report, owed, settled, todo_open, undelivered};
use crate::scope::Ctx;

#[derive(clap::Args)]
pub(crate) struct Args {
    #[arg(long, default_value_t = 7, allow_hyphen_values = true)]
    days: i64,
}

pub(super) fn run(a: Args, ctx: &Ctx) -> Res {
    let st = super::read(ctx)?.read()?;
    let now = clock::now_secs();
    let since = now - a.days.saturating_mul(86_400);
    let recent = |v: Option<&Value>| -> Res<bool> {
        match v.and_then(Value::as_str).filter(|s| !s.is_empty()) {
            None => Ok(false),
            Some(s) => match clock::parse(s) {
                Some(t) => Ok(t >= since),
                None => die(format!("invalid isoformat string: {}", repr(s))),
            },
        }
    };
    let mut merged = vec![];
    for p in st.list(Collection::Prs) {
        if recent(p.get("merged_at"))? {
            let past = p
                .get("overridden")
                .filter(|o| o.is_object())
                .map(|o| {
                    let past = o.get("past").unwrap_or(&o["red"]);
                    let past: Vec<String> = past
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|x| py_str(Some(x)))
                        .collect();
                    format!(
                        ", overridden by {} past {}",
                        py_str(o.get("by")),
                        past.join(", ")
                    )
                })
                .unwrap_or_default();
            merged.push(format!(
                "#{} {} ({}, {}{past})",
                py_str(p.get("number")),
                one_line(text(p, "title").unwrap_or(""), 200),
                p.get("domain")
                    .filter(|d| is_set(Some(d)))
                    .map_or("no domain".to_string(), |d| py_str(Some(d))),
                py_str(p.get("class")),
            ));
        }
    }
    let mut deploys = vec![];
    for d in st.list(Collection::Deploys) {
        if recent(d.get("finished"))? {
            deploys.push(format!(
                "{}: {}{}",
                one_line(&py_str(d.get("title")), 200),
                py_str(d.get("state")),
                if is_set(d.get("verified")) {
                    ", verified"
                } else {
                    ""
                }
            ));
        }
    }
    let mut answered = 0;
    for d in st.list(Collection::Decisions) {
        if recent(d.get("answered_at"))? {
            answered += 1;
        }
    }
    let open_d: Vec<Value> = st
        .list(Collection::Decisions)
        .iter()
        .filter(|d| !settled(d))
        .map(|d| json!({"id": d.get("id"), "title": d.get("title"), "since": d.get("since")}))
        .collect();
    let mut stalled = vec![];
    for t in st.list(Collection::Threads) {
        if text(t, "tier") == Some("domain")
            && matches!(text(t, "state"), Some("blocked" | "idle"))
            && !recent(
                t.get("updated")
                    .filter(|u| is_set(Some(u)))
                    .or_else(|| t.get("added")),
            )?
        {
            stalled.push(t.get("name").cloned().unwrap_or(Value::Null));
        }
    }
    let mut spend = vec![];
    for t in st.list(Collection::Threads) {
        if is_set(t.get("budget")) {
            spend.push(spend_report(&st, t, now)?);
        }
    }
    let repos: BTreeSet<&str> = st
        .list(Collection::Prs)
        .iter()
        .filter_map(|p| text(p, "repo"))
        .collect();
    let owed = crate::messages::expiry::live(&st, owed(&st), "sent").or_else(die)?;
    let lost = crate::messages::expiry::live(&st, undelivered(&st), "sent").or_else(die)?;
    let digest = json!({
        "days": a.days,
        "merged": merged,
        "deploys": deploys,
        "decisions_answered": answered,
        "decisions_open": open_d,
        "spend": spend,
        "observe": repos.iter().map(|r| observe_report(&st, r)).collect::<Vec<_>>(),
        "stalled_domains": stalled,
        "unanswered_messages": owed.iter()
            .map(|m| json!({"to": m.get("to"), "summary": m.get("summary"), "since": m.get("sent")}))
            .collect::<Vec<_>>(),
        "undelivered_messages": lost.iter()
            .map(|m| {
                let mut row = json!({"id": m.get("id"), "to": m.get("to"), "summary": m.get("summary")});
                if crate::messages::retry::pending(m) {
                    row["pending"] = true.into();
                }
                row
            })
            .collect::<Vec<_>>(),
        "todos_open": st.list(Collection::Todos).iter()
            .filter(|t| todo_open(t))
            .map(|t| json!({"id": t.get("id"), "title": t.get("title")}))
            .collect::<Vec<_>>(),
    });
    out(&digest);
    Ok(())
}

fn float(x: f64) -> Value {
    Number::from_f64(x).map_or(Value::Null, Value::Number)
}

pub(super) fn spend_report(st: &State, thread: &Value, now: i64) -> Res<Value> {
    let name = thread.get("name").cloned().unwrap_or(Value::Null);
    let budget = thread.get("budget").and_then(Value::as_f64).unwrap_or(0.0);
    let period = text(thread, "period").unwrap_or("week");
    let start = clock::period_start(period, now);
    let mut used = 0.0;
    let mut whole = true;
    for s in st.list(Collection::Spend) {
        if s.get("domain") != Some(&name) {
            continue;
        }
        let when = text(s, "when").unwrap_or("");
        let Some(t) = clock::parse(when) else {
            return die(format!("invalid isoformat string: {}", repr(when)));
        };
        if t >= start {
            let amount = s.get("amount");
            whole &= amount.is_some_and(|a| a.is_i64() || a.is_u64());
            used += amount.and_then(Value::as_f64).unwrap_or(0.0);
        }
    }
    let used = if whole {
        json!(used as i64)
    } else {
        float(format!("{used:.2}").parse().unwrap_or(used))
    };
    let percent = if budget == 0.0 {
        Value::Null
    } else {
        json!((100.0 * used.as_f64().unwrap_or(0.0) / budget).round_ties_even() as i64)
    };
    Ok(
        json!({"domain": name, "used": used, "budget": float(budget), "period": period, "percent": percent}),
    )
}
