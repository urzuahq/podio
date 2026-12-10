//! `podio shadow report`: the shadow log summed up per command, the most frequent diffs, and the
//! nightly write replays (`scripts/shadow_nightly.py` writes one `summary.json` per scope and day).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{json, Value};

#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// The shadow directory (default: `PODIO_SHADOW_DIR`, else `~/.local/state/podio/shadow`).
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Only days on or after this one (YYYY-MM-DD).
    #[arg(long)]
    since: Option<String>,
    /// How many diff groups to list.
    #[arg(long, default_value_t = 10)]
    top: usize,
}

/// Outcomes that say something about the candidate; `raced`, `too-large` and `dropped` don't.
const COMPARED: &[&str] = &["match", "diff", "candidate-error", "candidate-timeout"];

#[derive(Default)]
struct Tally {
    outcomes: BTreeMap<String, u64>,
}

impl Tally {
    fn add(&mut self, outcome: &str) {
        *self.outcomes.entry(outcome.to_string()).or_default() += 1;
    }

    fn summary(&self) -> Value {
        let n = |k: &str| self.outcomes.get(k).copied().unwrap_or(0);
        let seen: u64 = self.outcomes.values().sum();
        let compared: u64 = COMPARED.iter().map(|k| n(k)).sum();
        let rate = if compared == 0 {
            Value::Null
        } else {
            json!((n("match") as f64 / compared as f64 * 1000.0).round() / 1000.0)
        };
        json!({"seen": seen, "compared": compared, "match_rate": rate, "outcomes": self.outcomes})
    }
}

fn day_of(name: &str) -> Option<&str> {
    name.strip_prefix("shadow-")?.strip_suffix(".jsonl")
}

pub(crate) fn summarize(dir: &Path, since: Option<&str>, top: usize) -> Value {
    let mut days: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let day = day_of(&name)?.to_string();
            since
                .is_none_or(|s| day.as_str() >= s)
                .then(|| (day, e.path()))
        })
        .collect();
    days.sort();

    let mut all = Tally::default();
    let mut by_key: BTreeMap<String, Tally> = BTreeMap::new();
    let mut groups: BTreeMap<(String, String, String), (u64, Value)> = BTreeMap::new();
    let mut unreadable = 0u64;
    for (_, path) in &days {
        let Ok(text) = std::fs::read_to_string(path) else {
            unreadable += 1;
            continue;
        };
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                unreadable += 1;
                continue;
            };
            let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("?").to_string();
            let (key, outcome) = (s("key"), s("outcome"));
            all.add(&outcome);
            by_key.entry(key.clone()).or_default().add(&outcome);
            if outcome == "match" || !COMPARED.contains(&outcome.as_str()) {
                continue;
            }
            let (field, path) = match v.get("diff") {
                Some(d) => (
                    d.get("field")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string(),
                    d.get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string(),
                ),
                None => (outcome.clone(), String::new()),
            };
            let entry = groups
                .entry((key, field, path))
                .or_insert_with(|| (0, v.clone()));
            entry.0 += 1;
        }
    }

    let mut ranked: Vec<_> = groups.into_iter().collect();
    ranked.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then_with(|| a.0.cmp(&b.0)));
    let top_diffs: Vec<Value> = ranked
        .into_iter()
        .take(top)
        .map(|((key, field, path), (count, example))| {
            json!({
                "key": key,
                "field": field,
                "path": path,
                "count": count,
                "example": {
                    "at": example.get("at"),
                    "argv": example.get("argv"),
                    "exit": example.get("exit"),
                    "diff": example.get("diff"),
                    "detail": example.get("detail"),
                },
            })
        })
        .collect();
    let commands: BTreeMap<String, Value> =
        by_key.into_iter().map(|(k, t)| (k, t.summary())).collect();
    json!({
        "dir": dir,
        "days": days.iter().map(|(d, _)| d).collect::<Vec<_>>(),
        "total": all.summary(),
        "commands": commands,
        "top_diffs": top_diffs,
        "unreadable_lines": unreadable,
        "nightly": nightly(dir, since),
    })
}

fn nightly(dir: &Path, since: Option<&str>) -> Vec<Value> {
    let mut out = vec![];
    for scope in std::fs::read_dir(dir.join("nightly"))
        .into_iter()
        .flatten()
        .flatten()
    {
        for day in std::fs::read_dir(scope.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = day.file_name().to_string_lossy().into_owned();
            if since.is_some_and(|s| name.as_str() < s) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(day.path().join("summary.json")) else {
                continue;
            };
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                out.push(v);
            }
        }
    }
    out.sort_by_key(|v| {
        (
            v.get("day")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            v.get("scope")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        )
    });
    out
}

pub(crate) fn run(a: &Args) -> ExitCode {
    let Some(dir) = a.dir.clone().or_else(super::dir) else {
        eprintln!("podio: no shadow dir: pass --dir or set PODIO_SHADOW_DIR");
        return ExitCode::from(2);
    };
    println!("{}", summarize(&dir, a.since.as_deref(), a.top));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_outcomes_and_ranks_diffs() {
        let dir = std::env::temp_dir().join(format!("podio-shadow-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("nightly/urzuahq/2026-12-10")).expect("temp dir");
        let lines = [
            json!({"key": "thread list", "outcome": "match"}),
            json!({"key": "thread list", "outcome": "match"}),
            json!({"key": "owed", "outcome": "diff", "diff": {"field": "stdout", "path": "$[0].id"}}),
            json!({"key": "owed", "outcome": "diff", "diff": {"field": "stdout", "path": "$[0].id"}}),
            json!({"key": "digest", "outcome": "diff", "diff": {"field": "stdout", "path": "$.spend"}}),
            json!({"key": "digest", "outcome": "raced"}),
            json!({"key": "log", "outcome": "candidate-timeout"}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(dir.join("shadow-2026-12-10.jsonl"), text).expect("write log");
        std::fs::write(
            dir.join("shadow-2026-12-01.jsonl"),
            "{\"key\":\"old\",\"outcome\":\"match\"}\nnot json\n",
        )
        .expect("write old log");
        std::fs::write(
            dir.join("nightly/urzuahq/2026-12-10/summary.json"),
            json!({"scope": "urzuahq", "day": "2026-12-10", "ok": true}).to_string(),
        )
        .expect("write summary");

        let r = summarize(&dir, Some("2026-12-05"), 2);
        assert_eq!(r["total"]["seen"], 7, "{r}");
        assert_eq!(r["total"]["compared"], 6, "raced isn't compared: {r}");
        assert_eq!(r["total"]["match_rate"], json!(0.333), "{r}");
        assert_eq!(
            r["commands"]["thread list"]["match_rate"],
            json!(1.0),
            "{r}"
        );
        assert_eq!(r["top_diffs"].as_array().map(Vec::len), Some(2), "{r}");
        assert_eq!(r["top_diffs"][0]["key"], "owed", "{r}");
        assert_eq!(r["top_diffs"][0]["count"], 2, "{r}");
        assert_eq!(r["nightly"][0]["ok"], true, "{r}");
        assert_eq!(
            r["unreadable_lines"], 0,
            "the old day is before --since: {r}"
        );

        let all = summarize(&dir, None, 10);
        assert_eq!(all["total"]["seen"], 8, "{all}");
        assert_eq!(all["unreadable_lines"], 1, "{all}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
