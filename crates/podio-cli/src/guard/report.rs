//! `podio guard report`: what the profiles refused, or would refuse, by thread and rule.

use std::collections::HashMap;

use serde_json::{json, Map, Value};

use crate::paths;
use crate::scope::Ctx;

struct Row {
    ts: String,
    actor: String,
    kind: String,
    key: String,
    payload: Value,
}

fn rows(ctx: &Ctx, scope: &str, since: Option<&str>) -> Result<Vec<Row>, String> {
    let mut out = Vec::new();
    if ctx.store_path()?.exists() {
        let store = ctx.open_read_only()?;
        for e in store.events(None, 0).map_err(|e| e.to_string())? {
            if e.kind.starts_with("guard.") && since.is_none_or(|s| e.ts.as_str() >= s) {
                out.push(Row {
                    ts: e.ts,
                    actor: e.actor,
                    kind: e.kind,
                    key: e.key.unwrap_or_default(),
                    payload: e.payload,
                });
            }
        }
    }
    let log = paths::state_root()?
        .join("guard")
        .join(format!("{scope}.jsonl"));
    if let Ok(text) = std::fs::read_to_string(&log) {
        for line in text.lines() {
            let Ok(e) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let s = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let ts = s("ts");
            if since.is_none_or(|x| ts.as_str() >= x) {
                out.push(Row {
                    ts,
                    actor: s("actor"),
                    kind: s("kind"),
                    key: s("key"),
                    payload: e.get("payload").cloned().unwrap_or(Value::Null),
                });
            }
        }
    }
    Ok(out)
}

fn chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Python's `str()` of a payload field, as the example line shows it.
fn shown(v: Option<&Value>) -> String {
    crate::records::common::py_str(v)
}

pub(super) fn report(ctx: &Ctx, since: Option<&str>) -> Result<Value, String> {
    let scope = ctx.scope()?;
    if !regex::Regex::new(r"^[a-z0-9][a-z0-9-]{0,40}$")
        .expect("a valid pattern")
        .is_match(scope)
    {
        return Err("scope must be lowercase letters, digits and dashes".into());
    }
    let mut order: Vec<(String, String, String)> = Vec::new();
    let mut groups: HashMap<(String, String, String), Map<String, Value>> = HashMap::new();
    for r in rows(ctx, scope, since)? {
        let p = &r.payload;
        let thread = p
            .get("thread")
            .filter(|t| !t.is_null() && *t != "")
            .map_or_else(|| r.actor.clone(), |t| shown(Some(t)));
        let id = (r.kind.clone(), thread.clone(), r.key.clone());
        let g = groups.entry(id.clone()).or_insert_with(|| {
            order.push(id);
            let mut g = Map::new();
            g.insert("thread".into(), json!(thread));
            g.insert("tier".into(), p.get("tier").cloned().unwrap_or(Value::Null));
            g.insert("rule".into(), json!(r.key));
            g.insert("count".into(), json!(0));
            g.insert("first".into(), json!(r.ts));
            g.insert("last".into(), json!(r.ts));
            g
        });
        let n = p
            .get("count")
            .and_then(Value::as_i64)
            .filter(|n| *n != 0)
            .unwrap_or(1);
        let count = g.get("count").and_then(Value::as_i64).unwrap_or(0) + n;
        g.insert("count".into(), json!(count));
        let first = g
            .get("first")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let last = g
            .get("last")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        g.insert("first".into(), json!(first.min(r.ts.clone())));
        let last = last.max(r.ts.clone());
        g.insert("last".into(), json!(last));
        if r.ts >= last {
            let input = p.get("input").map_or_else(String::new, |i| shown(Some(i)));
            g.insert(
                "example".into(),
                json!(format!("{}: {}", shown(p.get("tool")), chars(&input, 120))),
            );
        }
    }
    let mut out = Map::new();
    out.insert("scope".into(), json!(scope));
    for (kind, label) in [
        ("guard.would_deny", "would_deny"),
        ("guard.denied", "denied"),
    ] {
        let mut list: Vec<&Map<String, Value>> = order
            .iter()
            .filter(|(k, _, _)| k == kind)
            .filter_map(|id| groups.get(id))
            .collect();
        let s = |g: &Map<String, Value>, k: &str| {
            g.get(k).and_then(Value::as_str).unwrap_or("").to_string()
        };
        list.sort_by(|a, b| {
            let n = |g: &Map<String, Value>| g.get("count").and_then(Value::as_i64).unwrap_or(0);
            n(b).cmp(&n(a))
                .then_with(|| s(a, "thread").cmp(&s(b, "thread")))
                .then_with(|| s(a, "rule").cmp(&s(b, "rule")))
        });
        out.insert(
            label.into(),
            Value::Array(list.into_iter().map(|g| Value::Object(g.clone())).collect()),
        );
    }
    Ok(Value::Object(out))
}

/// JSON with one space of indent and unescaped text, as the running engine prints the report.
pub(super) fn indented(v: &Value) -> String {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(v, &mut ser).expect("a Value always serializes");
    String::from_utf8(buf).expect("serde_json writes UTF-8")
}
