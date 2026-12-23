//! `podio cell --report`: how much of the agents' work goes through code mode, and what a step costs
//! there and in the shell. It reads Claude's transcripts and the cells' journal on this machine.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};

use super::{home, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Cell,
    Script,
    Shell,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Cell => "code_mode",
            Kind::Script => "one_off_scripts",
            Kind::Shell => "other_shell",
        }
    }
}

/// One finished step.
#[derive(Debug, Clone, PartialEq)]
struct Step {
    day: String,
    kind: Kind,
    /// Characters the agent wrote, and those that came back into its context.
    sent: usize,
    back: usize,
    ms: i64,
    failed: bool,
}

fn millis(v: &Value) -> Option<i64> {
    let t = chrono::DateTime::parse_from_rfc3339(v["timestamp"].as_str()?).ok()?;
    Some(t.timestamp_millis())
}

fn length(content: &Value) -> usize {
    match content {
        Value::String(s) => s.chars().count(),
        Value::Array(a) => a
            .iter()
            .filter_map(|p| p["text"].as_str())
            .map(|t| t.chars().count())
            .sum(),
        _ => 0,
    }
}

/// The finished steps of one transcript since `since` (ms), by tool call id.
fn steps(
    lines: impl Iterator<Item = String>,
    since: i64,
    one_off: Option<&fancy_regex::Regex>,
) -> HashMap<String, Step> {
    let mut open: HashMap<String, (Kind, i64, usize)> = HashMap::new();
    let mut done = HashMap::new();
    for line in lines {
        if !line.contains("\"tool_use\"") && !line.contains("\"tool_result\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(at) = millis(&v).filter(|t| *t >= since) else {
            continue;
        };
        for part in v["message"]["content"].as_array().into_iter().flatten() {
            match part["type"].as_str() {
                Some("tool_use") => {
                    let input = &part["input"];
                    let kind = match part["name"].as_str() {
                        Some("mcp__cell__exec") => Kind::Cell,
                        Some("Bash") => {
                            let cmd = input["command"].as_str().unwrap_or_default();
                            if one_off.is_some_and(|r| r.is_match(cmd).unwrap_or(false)) {
                                Kind::Script
                            } else {
                                Kind::Shell
                            }
                        }
                        _ => continue,
                    };
                    let id = part["id"].as_str().unwrap_or_default().to_string();
                    let sent = input["code"].as_str().or(input["command"].as_str());
                    let sent = sent.map_or(0, |s| s.chars().count());
                    open.entry(id).or_insert((kind, at, sent));
                }
                Some("tool_result") => {
                    let id = part["tool_use_id"].as_str().unwrap_or_default();
                    let Some((kind, began, sent)) = open.remove(id) else {
                        continue;
                    };
                    let day = crate::records::clock::iso(began / 1000);
                    let day = day.get(..10).unwrap_or_default().to_string();
                    done.insert(
                        id.to_string(),
                        Step {
                            day,
                            kind,
                            sent,
                            back: length(&part["content"]),
                            ms: (at - began).max(0),
                            failed: part["is_error"] == true,
                        },
                    );
                }
                _ => {}
            }
        }
    }
    done
}

fn transcripts(dir: &Path, since: SystemTime, depth: u8, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        // A session can end while this reads, and take its file along.
        let Ok(m) = p.metadata() else { continue };
        if m.is_dir() && depth > 0 {
            transcripts(&p, since, depth - 1, out);
        } else if p.extension().is_some_and(|x| x == "jsonl")
            && m.modified().is_ok_and(|t| t >= since)
        {
            out.push(p);
        }
    }
}

fn lines(path: &Path) -> impl Iterator<Item = String> {
    let file = std::fs::File::open(path).ok().map(BufReader::new);
    file.into_iter().flat_map(|mut f| {
        std::iter::from_fn(move || {
            let mut buf = Vec::new();
            match f.read_until(b'\n', &mut buf) {
                Ok(n) if n > 0 => Some(String::from_utf8_lossy(&buf).into_owned()),
                _ => None,
            }
        })
    })
}

fn median(mut v: Vec<i64>) -> i64 {
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

fn figures(steps: &[&Step]) -> Value {
    let n = steps.len();
    let mean = |f: &dyn Fn(&Step) -> usize| steps.iter().map(|s| f(s)).sum::<usize>() / n.max(1);
    let failed = steps.iter().filter(|s| s.failed).count();
    json!({
        "steps": n,
        "chars_sent_mean": mean(&|s| s.sent),
        "chars_back_mean": mean(&|s| s.back),
        "chars_back_median": median(steps.iter().map(|s| i64::try_from(s.back).unwrap_or(i64::MAX)).collect()),
        "ms_median": median(steps.iter().map(|s| s.ms).collect()),
        "failed_pct": (failed * 1000 / n.max(1)) as f64 / 10.0,
    })
}

fn by_kind(steps: &[&Step]) -> Map<String, Value> {
    let mut out = Map::new();
    for kind in [Kind::Cell, Kind::Script, Kind::Shell] {
        let of: Vec<&Step> = steps.iter().filter(|s| s.kind == kind).copied().collect();
        if !of.is_empty() {
            out.insert(kind.name().into(), figures(&of));
        }
    }
    let count = |k: Kind| steps.iter().filter(|s| s.kind == k).count();
    let (cell, script) = (count(Kind::Cell), count(Kind::Script));
    if cell + script > 0 {
        // Of the steps code mode is for, how many went through it.
        let pct = (cell * 1000 / (cell + script)) as f64 / 10.0;
        out.insert("code_mode_pct_of_scripted".into(), json!(pct));
    }
    out
}

/// Cells started and the tool calls they made, by day, from the journal.
fn inner_calls(lines: impl Iterator<Item = String>) -> BTreeMap<String, (u64, u64)> {
    let mut days: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(day) = v["t"].as_str().and_then(|t| t.get(..10)) else {
            continue;
        };
        match v["phase"].as_str() {
            Some("cell") => days.entry(day.into()).or_default().0 += 1,
            Some("start") => days.entry(day.into()).or_default().1 += 1,
            _ => {}
        }
    }
    days
}

/// A cell's record: its header, with its calls and how it ended put together from the lines after.
fn run_of(lines: impl Iterator<Item = String>) -> Option<Value> {
    let mut lines = lines.filter_map(|l| serde_json::from_str::<Value>(&l).ok());
    let mut run = lines.next().filter(Value::is_object)?;
    let mut calls: BTreeMap<u64, Map<String, Value>> = BTreeMap::new();
    for l in lines {
        let Value::Object(l) = l else { continue };
        if let Some(n) = l.get("n").and_then(Value::as_u64) {
            calls.entry(n).or_default().extend(l);
        } else {
            run.as_object_mut()?.extend(l);
        }
    }
    let calls = calls.into_values().map(|mut c| {
        // It began and nothing says how it ended.
        c.entry("outcome").or_insert_with(|| json!("unknown"));
        Value::Object(c)
    });
    run["calls"] = calls.collect();
    Some(run)
}

/// The last cells run, or the one with this id.
pub(super) fn runs(id: &str) -> Result<Value> {
    let root = crate::paths::state_root()?.join("exec/runs");
    let mut files = Vec::new();
    transcripts(&root, SystemTime::UNIX_EPOCH, 1, &mut files);
    files.retain(|f| !f.to_string_lossy().ends_with(".results.jsonl"));
    if !id.is_empty() {
        let name = format!("{id}.jsonl");
        let file = files
            .iter()
            .find(|f| f.file_name().is_some_and(|n| n == name.as_str()));
        return file
            .and_then(|f| run_of(lines(f)))
            .ok_or_else(|| format!("no record of cell {id}: podio cell --runs lists them"));
    }
    let mut all: Vec<Value> = files.iter().filter_map(|f| run_of(lines(f))).collect();
    all.sort_by(|a, b| b["started"].as_str().cmp(&a["started"].as_str()));
    all.truncate(20);
    for r in &mut all {
        let calls = r["calls"].as_array().map_or(0, Vec::len);
        let good = |c: &&Value| c["outcome"] == "ok" || c["outcome"] == "replayed";
        let fine = r["calls"]
            .as_array()
            .map_or(0, |c| c.iter().filter(good).count());
        *r = json!({"run": r["run"], "started": r["started"], "thread": r["thread"], "title": r["title"],
            "calls": calls, "failed": calls - fine, "error": r["error"], "retry_of": r["retry_of"]});
    }
    Ok(Value::Array(all))
}

pub(super) fn report(days: u32) -> Result<Value> {
    let back = Duration::from_secs(u64::from(days) * 86_400);
    let from = SystemTime::now().checked_sub(back).ok_or("too many days")?;
    let since = (crate::records::clock::now_secs() - i64::from(days) * 86_400) * 1000;
    let mut files = Vec::new();
    for e in std::fs::read_dir(home()?).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == ".claude" || name.starts_with(".claude-") {
            transcripts(&e.path().join("projects"), from, 3, &mut files);
        }
    }
    let one_off = crate::guard::one_off_script();
    let workers = std::thread::available_parallelism()
        .map_or(4, usize::from)
        .min(8);
    let next = std::sync::atomic::AtomicUsize::new(0);
    // A resumed session repeats its earlier steps in a new file, so each call id counts once.
    let mut all: HashMap<String, Step> = HashMap::new();
    std::thread::scope(|s| {
        let hands: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut mine = HashMap::new();
                    while let Some(f) =
                        files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                    {
                        mine.extend(steps(lines(f), since, one_off.as_ref()));
                    }
                    mine
                })
            })
            .collect();
        for h in hands {
            all.extend(h.join().unwrap_or_default());
        }
    });
    let journal = crate::paths::state_root()?.join("exec/journal.jsonl");
    let calls = inner_calls(lines(&journal));
    let steps: Vec<&Step> = all.values().collect();
    let mut by_day: BTreeMap<&str, Vec<&Step>> = BTreeMap::new();
    for s in &steps {
        by_day.entry(&s.day).or_default().push(s);
    }
    let by_day: Map<String, Value> = by_day
        .into_iter()
        .map(|(day, s)| {
            let mut d = by_kind(&s);
            if let Some((cells, made)) = calls.get(day).filter(|c| c.0 > 0) {
                d.insert(
                    "calls_per_cell".into(),
                    json!((made * 10 / cells) as f64 / 10.0),
                );
            }
            (day.to_string(), Value::Object(d))
        })
        .collect();
    Ok(
        json!({"days": days, "transcripts": files.len(), "total": by_kind(&steps), "by_day": by_day}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str, input: &Value, s: u32) -> String {
        json!({"timestamp": format!("2026-12-23T10:00:{s:02}.000Z"), "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}).to_string()
    }

    fn result(id: &str, content: &Value, failed: bool, s: u32) -> String {
        json!({"timestamp": format!("2026-12-23T10:00:{s:02}.500Z"), "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": content, "is_error": failed}]}}).to_string()
    }

    #[test]
    fn steps_are_told_apart_and_measured() {
        let lines = [
            call("a", "mcp__cell__exec", &json!({"code": "text(1)"}), 1),
            result("a", &json!([{"type": "text", "text": "éé"}]), false, 3),
            call("b", "Bash", &json!({"command": "python3 -c 'x'"}), 4),
            result("b", &json!("long out"), true, 4),
            call("c", "Bash", &json!({"command": "ls"}), 5),
            result("c", &json!(""), false, 5),
            call("d", "Read", &json!({}), 6),
            result("d", &json!("x"), false, 6),
            call("e", "Bash", &json!({"command": "never ends"}), 7),
        ];
        let rx = crate::guard::one_off_script();
        assert!(rx.is_some());
        let got = steps(lines.iter().cloned(), 0, rx.as_ref());
        assert_eq!(got.len(), 3, "{got:?}");
        let a = &got["a"];
        assert_eq!((a.kind, a.sent, a.back, a.ms), (Kind::Cell, 7, 2, 2500));
        assert!(got["b"].kind == Kind::Script && got["b"].failed);
        assert_eq!(got["c"].kind, Kind::Shell);
        let all: Vec<&Step> = got.values().collect();
        assert_eq!(by_kind(&all)["code_mode_pct_of_scripted"], 50.0);
        assert!(steps(lines.iter().cloned(), i64::MAX, None).is_empty());
    }

    #[test]
    fn a_file_that_is_no_record_is_passed_over() {
        let of = |l: &[&str]| run_of(l.iter().map(|s| (*s).to_string()));
        assert!(of(&["[1]", "{}"]).is_none() && of(&["7"]).is_none() && of(&[]).is_none());
        let run = of(&[
            r#"{"run": "a-c1"}"#,
            r#"{"n": 1, "tool": "sh"}"#,
            "3",
            "cut of",
        ])
        .unwrap();
        assert_eq!(run["calls"][0]["outcome"], "unknown", "{run}");
    }

    #[test]
    fn calls_are_counted_for_the_day_of_their_cells() {
        let day = "2026-12-23T01:00:00Z";
        let lines = ["cell", "start", "end", "start", "end"]
            .map(|p| json!({"t": day, "phase": p}).to_string());
        assert_eq!(inner_calls(lines.into_iter())["2026-12-23"], (1, 2));
    }
}
