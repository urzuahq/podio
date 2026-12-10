//! `podio fallback report`: the fallback log summed up, and how long it has been clean.

use std::collections::BTreeMap;
use std::process::ExitCode;

use serde_json::{json, Value};

use crate::records::clock;
use crate::settings::{self, Span};

#[derive(clap::Subcommand)]
pub(crate) enum Action {
    /// Hand-offs counted by command, subcommand, actor and scope, with the whole days since the last one.
    Report {
        /// Only hand-offs within this long (`7d`, `36h`, seconds as `s`) or on or after this date or time.
        #[arg(long)]
        since: Option<String>,
    },
}

pub(super) fn run(action: &Action) -> ExitCode {
    let Action::Report { since } = action;
    let cutoff = match since.as_deref().map(|s| cutoff(s, clock::now_secs())) {
        None => None,
        Some(Some(c)) => Some(c),
        Some(None) => {
            eprintln!("podio: --since wants a duration like 7d or a date like 2026-12-01");
            return ExitCode::from(2);
        }
    };
    let path = crate::paths::fallback_log();
    let text = path
        .as_deref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let mut out = summarize(&text, cutoff, clock::now_secs());
    out["log"] = json!(path.map(|p| p.display().to_string()));
    println!("{out}");
    ExitCode::SUCCESS
}

fn cutoff(since: &str, now: i64) -> Option<i64> {
    match settings::duration(&Value::String(since.into()), false) {
        Some(Span::Secs(n)) => Some(now - i64::try_from(n).ok()?),
        _ => clock::parse(since),
    }
}

fn bump(map: &mut BTreeMap<String, u64>, key: String) {
    *map.entry(key).or_default() += 1;
}

fn key(v: &Value, name: &str) -> String {
    v.get(name)
        .and_then(Value::as_str)
        .unwrap_or("(none)")
        .to_string()
}

/// The JSON report for a log's text. `days_clean` counts from the last hand-off in the whole log,
/// not just the ones after `cutoff`, and is null when the log holds none.
fn summarize(text: &str, cutoff: Option<i64>, now: i64) -> Value {
    let (mut commands, mut subs, mut actors, mut scopes) = (
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
    );
    let (mut total, mut unported) = (0u64, 0u64);
    let (mut first, mut last_in_window, mut last_ever): (Option<i64>, Option<i64>, Option<i64>) =
        (None, None, None);
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(at) = v.get("ts").and_then(Value::as_str).and_then(clock::parse) else {
            continue;
        };
        last_ever = last_ever.max(Some(at));
        if cutoff.is_some_and(|c| at < c) {
            continue;
        }
        total += 1;
        unported += u64::from(v.get("unported").and_then(Value::as_bool) == Some(true));
        first = Some(first.map_or(at, |f| f.min(at)));
        last_in_window = last_in_window.max(Some(at));
        let command = key(&v, "command");
        if let Some(sub) = v.get("sub").and_then(Value::as_str) {
            bump(&mut subs, format!("{command} {sub}"));
        }
        bump(&mut commands, command);
        bump(&mut actors, key(&v, "actor"));
        bump(&mut scopes, key(&v, "scope"));
    }
    json!({
        "since": cutoff.map(clock::iso),
        "total": total,
        "unported": unported,
        "first": first.map(clock::iso),
        "last": last_in_window.map(clock::iso),
        "by_command": commands,
        "by_sub": subs,
        "by_actor": actors,
        "by_scope": scopes,
        "days_clean": last_ever.map(|t| (now - t).max(0) / 86_400),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_900_000;

    fn at(secs_ago: i64) -> String {
        clock::iso(NOW - secs_ago)
    }

    fn fixture() -> String {
        [
            json!({"ts": at(10 * 86_400), "scope": "a", "actor": "central", "command": "digest", "sub": null, "unported": false, "pid": 1}),
            json!({"ts": at(3 * 86_400 + 60), "scope": "a", "actor": "domain/x", "command": "page", "sub": "passkeys", "unported": true, "pid": 2}),
            json!({"ts": at(2 * 86_400 + 3_600), "scope": "b", "actor": "central", "command": "page", "sub": "passkeys", "unported": true, "pid": 3}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .chain(["not json\n".into(), "{\"ts\": \"nope\"}\n".into()])
        .collect()
    }

    #[test]
    fn counts_by_command_sub_actor_and_scope_and_whole_days_clean() {
        let r = summarize(&fixture(), None, NOW);
        assert_eq!(r["total"], 3);
        assert_eq!(r["unported"], 2);
        assert_eq!(r["by_command"], json!({"digest": 1, "page": 2}));
        assert_eq!(r["by_sub"], json!({"page passkeys": 2}));
        assert_eq!(r["by_actor"], json!({"central": 2, "domain/x": 1}));
        assert_eq!(r["by_scope"], json!({"a": 2, "b": 1}));
        assert_eq!(r["first"], at(10 * 86_400));
        assert_eq!(r["last"], at(2 * 86_400 + 3_600));
        assert_eq!(r["days_clean"], 2);
    }

    #[test]
    fn since_narrows_the_counts_but_not_days_clean() {
        let r = summarize(&fixture(), cutoff("4d", NOW), NOW);
        assert_eq!(r["total"], 2);
        assert_eq!(r["by_command"], json!({"page": 2}));
        let none = summarize(&fixture(), cutoff("1d", NOW), NOW);
        assert_eq!(none["total"], 0);
        assert_eq!(none["first"], Value::Null);
        assert_eq!(none["days_clean"], 2);
    }

    #[test]
    fn an_empty_log_has_no_days_clean() {
        let r = summarize("", None, NOW);
        assert_eq!(r["total"], 0);
        assert_eq!(r["days_clean"], Value::Null);
    }

    #[test]
    fn since_takes_a_duration_or_a_date() {
        assert_eq!(cutoff("7d", NOW), Some(NOW - 7 * 86_400));
        assert_eq!(cutoff("36h", NOW), Some(NOW - 36 * 3_600));
        assert_eq!(cutoff("2026-12-01", NOW), clock::parse("2026-12-01"));
        assert_eq!(cutoff("soon", NOW), None);
    }
}
