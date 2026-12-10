use std::io::Write;
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use super::clock;
use super::common::Res;
use crate::messages::pretty;

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, default_value_t = 1.0, allow_hyphen_values = true)]
    hours: f64,
}

fn dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".cache/podio/gh-usage"))
}

fn env_value(name: &str) -> Value {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .map_or(Value::Null, Value::String)
}

/// Logs one `gh` call for `podio gh-usage`; a failed write is ignored.
pub fn count(args: &[&str]) {
    let key = match args {
        ["api", "graphql", ..] => "api graphql".to_string(),
        ["api", ..] => "api rest".to_string(),
        _ => {
            let words: Vec<&str> = args
                .iter()
                .take(2)
                .copied()
                .filter(|a| !a.starts_with('-'))
                .collect();
            words.join(" ").chars().take(40).collect()
        }
    };
    let Some(dir) = dir() else {
        return;
    };
    let t = clock::now_secs();
    let s = clock::iso(t);
    let file = format!("{}{}{}{}.jsonl", &s[..4], &s[5..7], &s[8..10], &s[11..13]);
    let mut n = Map::new();
    n.insert(format!("user: {key}"), 1.into());
    let line = json!({
        "t": t,
        "scope": env_value("PODIO_SCOPE"),
        "actor": env_value("PODIO_ACTOR"),
        "pid": std::process::id(),
        "n": n,
    });
    let _ = std::fs::create_dir_all(&dir).and_then(|_| {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(file))?;
        writeln!(f, "{line}")
    });
}

fn add(m: &mut Map<String, Value>, k: &str, v: i64) {
    let cur = m.get(k).and_then(Value::as_i64).unwrap_or(0);
    m.insert(k.to_string(), (cur + v).into());
}

/// `{"by_token": {token: n}, "<scope> (<actor>)": {"<token>: <command>": n}}` over the last hours.
fn usage(hours: f64) -> Value {
    let since = clock::now_secs() as f64 - hours * 3600.0;
    let mut per_scope = Map::new();
    let mut by = Map::new();
    let mut files: Vec<PathBuf> = dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        for line in text.lines() {
            let Ok(r) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if r.get("t").and_then(Value::as_f64).unwrap_or(0.0) < since {
                continue;
            }
            let name = |k: &str| {
                r.get(k)
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("-")
                    .to_string()
            };
            let who = format!("{} ({})", name("scope"), name("actor"));
            let Some(per) = per_scope
                .entry(who)
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
            else {
                continue;
            };
            for (k, v) in r.get("n").and_then(Value::as_object).into_iter().flatten() {
                let k = if k.contains(": ") {
                    k.clone()
                } else {
                    format!("user: {k}")
                };
                let v = v.as_i64().unwrap_or(0);
                add(per, &k, v);
                add(&mut by, k.split(": ").next().unwrap_or_default(), v);
            }
        }
    }
    let mut doc = Map::new();
    doc.insert("by_token".into(), Value::Object(by));
    doc.extend(per_scope);
    Value::Object(doc)
}

pub fn run(a: Args) -> Res {
    println!("{}", pretty(&usage(a.hours)));
    Ok(())
}
