use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::out::{float_sum, num, round, truthy};

pub const PRICE_VERSION: &str = "2026-12-09";

const KEYS: [&str; 5] = ["in", "out", "read", "w5m", "w1h"];

/// Dollars per million tokens: in, out, read, w5m, w1h.
struct Price {
    name: &'static str,
    per_million: [f64; 5],
}

const PRICES: [Price; 4] = [
    Price {
        name: "sonnet-5",
        per_million: [2.0, 10.0, 0.10, 2.50, 4.00],
    },
    Price {
        name: "opus-5-5",
        per_million: [4.0, 20.0, 0.20, 5.00, 8.00],
    },
    Price {
        name: "haiku-5-5",
        per_million: [0.10, 0.50, 0.01, 0.125, 0.20],
    },
    Price {
        name: "fable-5-2",
        per_million: [8.0, 40.0, 0.20, 10.00, 16.00],
    },
];

fn matches(price: &Price, model: &str) -> bool {
    if price.name != "sonnet-5" {
        return model.contains(price.name);
    }
    model
        .match_indices(price.name)
        .any(|(i, m)| !model[i + m.len()..].starts_with(|c: char| c.is_ascii_digit()))
}

fn price_of(model: Option<&str>) -> Option<&'static Price> {
    let model = model.unwrap_or("");
    PRICES.iter().find(|p| matches(p, model))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn normalized(p: &str) -> String {
    let absolute = p.starts_with('/');
    let parts: Vec<&str> = p
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    format!("{}{}", if absolute { "/" } else { "" }, parts.join("/"))
}

fn session_id(s: &str) -> bool {
    (8..=80).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A transcript given as a path, or found by session id under every Claude account directory.
pub fn find_transcript(session: &str) -> Result<PathBuf, String> {
    let home = home();
    let expanded = match (session.strip_prefix("~/"), &home) {
        (Some(rest), Some(h)) => format!("{}/{rest}", h.display()),
        _ => session.to_string(),
    };
    let p = normalized(&expanded);
    if p.ends_with(".jsonl") || session.contains('/') {
        return if Path::new(&p).is_file() {
            Ok(PathBuf::from(p))
        } else {
            Err(format!("no transcript at {p}"))
        };
    }
    if !session_id(session) {
        return Err(format!(
            "not a session id or transcript path: {}",
            super::out::repr(session)
        ));
    }
    let home = home.unwrap_or_default();
    let mut hits = Vec::new();
    for account in std::fs::read_dir(&home).into_iter().flatten().flatten() {
        let name = account.file_name().to_string_lossy().into_owned();
        if name != ".claude" && !name.starts_with(".claude-") {
            continue;
        }
        for project in std::fs::read_dir(account.path().join("projects"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let f = project.path().join(format!("{session}.jsonl"));
            if f.is_file() {
                hits.push(f);
            }
        }
    }
    hits.sort();
    hits.dedup();
    match hits.len() {
        0 => Err(format!(
            "no transcript for session {session} under {}/.claude*/projects/*/",
            home.display()
        )),
        1 => Ok(hits.remove(0)),
        _ => Err(format!(
            "session {session} matches several transcripts; pass the path: {}",
            hits.iter()
                .map(|h| h.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn count(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        _ => 0,
    }
}

/// One assistant message's usage, counted once per message id.
pub struct Message {
    pub id: String,
    pub model: Option<String>,
    pub tokens: [i64; 5],
    pub ts: Option<String>,
}

/// Every distinct assistant message with usage, in first-seen order; a repeated id keeps its
/// place and takes the last usage.
pub fn messages(path: &Path) -> Result<Vec<Message>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let mut seen: Vec<Message> = Vec::new();
    for line in text.lines() {
        let Ok(Value::Object(o)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if o.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let empty = Value::Object(Map::new());
        let m = o
            .get("message")
            .filter(|m| truthy(Some(m)))
            .unwrap_or(&empty);
        let (id, usage) = (m.get("id"), m.get("usage"));
        if !truthy(id) || !truthy(usage) {
            continue;
        }
        let u = usage.expect("checked above");
        let cc = u.get("cache_creation").filter(|c| truthy(Some(c)));
        let cw = count(u.get("cache_creation_input_tokens"));
        let tokens = [
            count(u.get("input_tokens")),
            count(u.get("output_tokens")),
            count(u.get("cache_read_input_tokens")),
            match cc {
                Some(c) => count(c.get("ephemeral_5m_input_tokens")),
                None => cw,
            },
            cc.map_or(0, |c| count(c.get("ephemeral_1h_input_tokens"))),
        ];
        let id = match id.expect("checked above") {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let msg = Message {
            id,
            model: m.get("model").and_then(Value::as_str).map(str::to_string),
            tokens,
            ts: o
                .get("timestamp")
                .and_then(Value::as_str)
                .map(str::to_string),
        };
        match seen.iter_mut().find(|s| s.id == msg.id) {
            Some(slot) => *slot = msg,
            None => seen.push(msg),
        }
    }
    Ok(seen)
}

/// Dollars per million tokens for a message from a `meta.pricing` table: the row for its exact
/// model with the latest `from` on or before its day.
fn table_price(table: &[Value], m: &Message) -> Option<[f64; 5]> {
    let day =
        m.ts.as_deref()
            .and_then(|t| t.get(..10))
            .unwrap_or("9999-12-31");
    let row = table
        .iter()
        .filter(|r| r.get("model").and_then(Value::as_str) == m.model.as_deref())
        .filter(|r| {
            r.get("from")
                .and_then(Value::as_str)
                .is_some_and(|f| f <= day)
        })
        .max_by_key(|r| r.get("from").and_then(Value::as_str).unwrap_or_default())?;
    let f = |k: &str| row.get(k).and_then(Value::as_f64);
    Some([
        f("input")?,
        f("output")?,
        f("cache_read")?,
        f("cache_write_5m")?,
        f("cache_write_1h")?,
    ])
}

/// A `meta.pricing` table and the `meta.pricing_version` that names it.
pub struct Table<'a> {
    pub rows: &'a [Value],
    pub version: Value,
}

/// The session's tokens and dollars, per model and in total; priced by the built-in table,
/// or by `table` when the scope has one.
pub fn measure(path: &Path, table: Option<&Table>) -> Result<Value, String> {
    let msgs = messages(path)?;
    struct Row {
        model: Option<String>,
        price: Option<String>,
        messages: i64,
        tokens: [i64; 5],
        parts: Vec<f64>,
    }
    let mut rows: Vec<Row> = Vec::new();
    let mut unpriced: Vec<(Option<String>, i64)> = Vec::new();
    for m in msgs {
        if m.model.as_deref() == Some("<synthetic>") {
            continue;
        }
        let price: Option<(String, [f64; 5])> = match table {
            Some(t) => table_price(t.rows, &m).map(|p| (m.model.clone().unwrap_or_default(), p)),
            None => price_of(m.model.as_deref()).map(|p| (p.name.to_string(), p.per_million)),
        };
        let at = match rows.iter().position(|r| r.model == m.model) {
            Some(i) => i,
            None => {
                rows.push(Row {
                    model: m.model.clone(),
                    price: price.as_ref().map(|p| p.0.clone()),
                    messages: 0,
                    tokens: [0; 5],
                    parts: Vec::new(),
                });
                rows.len() - 1
            }
        };
        let row = &mut rows[at];
        row.messages += 1;
        for (t, n) in row.tokens.iter_mut().zip(m.tokens) {
            *t += n;
        }
        match price {
            Some((_, p)) => {
                let cost = float_sum((0..5).map(|k| m.tokens[k] as f64 * p[k])) / 1e6;
                row.parts.push(cost);
            }
            None => match unpriced.iter_mut().find(|(k, _)| *k == m.model) {
                Some((_, n)) => *n += 1,
                None => unpriced.push((m.model.clone(), 1)),
            },
        }
    }
    let key = |m: &Option<String>| m.clone().unwrap_or_else(|| "null".into());
    let mut models = Map::new();
    let mut dollars = Vec::new();
    let mut tokens = [0i64; 5];
    for r in &rows {
        // `+=` per message in the running engine: plain left-to-right addition.
        let d = round(r.parts.iter().fold(0.0, |a, b| a + b), 4);
        dollars.push(d);
        for (t, n) in tokens.iter_mut().zip(r.tokens) {
            *t += n;
        }
        let mut row = Map::new();
        row.insert(
            "price".into(),
            r.price.clone().map_or(Value::Null, Value::String),
        );
        row.insert("messages".into(), r.messages.into());
        for (k, n) in KEYS.iter().zip(r.tokens) {
            row.insert((*k).into(), n.into());
        }
        row.insert("dollars".into(), num(d));
        models.insert(key(&r.model), Value::Object(row));
    }
    let total = if dollars.is_empty() {
        json!(0)
    } else {
        num(round(float_sum(dollars), 2))
    };
    let mut unpriced_map = Map::new();
    for (k, n) in unpriced {
        unpriced_map.insert(key(&k), n.into());
    }
    let mut tok = Map::new();
    for (k, n) in KEYS.iter().zip(tokens) {
        tok.insert((*k).into(), n.into());
    }
    Ok(json!({
        "transcript": path.display().to_string(),
        "price_version": table.map_or_else(|| json!(PRICE_VERSION), |t| t.version.clone()),
        "dollars": total,
        "models": models,
        "unpriced": unpriced_map,
        "tokens": tok,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sonnet_5_does_not_match_sonnet_5_5() {
        assert!(price_of(Some("claude-sonnet-5")).is_some());
        assert!(price_of(Some("claude-sonnet-5-20261201")).is_some());
        assert!(price_of(Some("claude-sonnet-55")).is_none());
        assert!(price_of(Some("claude-opus-5-5")).is_some());
        assert!(price_of(Some("claude-unknown")).is_none());
        assert!(price_of(None).is_none());
    }

    #[test]
    fn paths_are_normalized_like_pathlib() {
        assert_eq!(normalized("./a//b/"), "a/b");
        assert_eq!(normalized("/x/./y.jsonl"), "/x/y.jsonl");
    }
}
