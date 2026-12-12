//! The session cache: which launched thread a session is, found by scanning only the transcript
//! bytes added since the last tool call, and when each rule was last logged.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use podio_state::{Collection, Store};
use regex::Regex;
use serde_json::{json, Map, Value};

use crate::paths;
use crate::prompt::{opening, Line};

const PRUNE_AFTER: Duration = Duration::from_secs(14 * 86_400);

/// Where a session's launch mark points: its tier, its vars file and its project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MarkDoc {
    pub tier: String,
    pub vars: String,
    pub cwd: Option<String>,
}

impl MarkDoc {
    fn from_value(v: &Value) -> Option<MarkDoc> {
        Some(MarkDoc {
            tier: v.get("tier")?.as_str()?.to_string(),
            vars: v.get("vars")?.as_str()?.to_string(),
            cwd: v.get("cwd").and_then(Value::as_str).map(str::to_string),
        })
    }
}

#[derive(Debug)]
pub(crate) struct Session {
    pub doc: Map<String, Value>,
    file: PathBuf,
}

fn word(pattern: &'static str) -> impl Fn(&str) -> bool {
    move |s| Regex::new(pattern).is_ok_and(|r| r.is_match(s))
}

impl Session {
    pub(crate) fn mark(&self) -> Option<MarkDoc> {
        self.doc.get("mark").and_then(MarkDoc::from_value)
    }

    pub(crate) fn save(&self) -> Result<(), String> {
        save(&self.file, &Value::Object(self.doc.clone()))
    }

    /// Whether `rule` may be logged now: at most once every `every`; a held one is counted.
    /// Returns how many calls the log line stands for.
    pub(crate) fn due(&mut self, rule: &str, every: Duration) -> Option<u64> {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let logged = self.doc.entry("logged").or_insert_with(|| json!({}));
        if !logged.is_object() {
            *logged = json!({});
        }
        let seen = logged
            .as_object_mut()
            .expect("set to an object above")
            .entry(rule)
            .or_insert_with(|| json!({"at": 0, "held": 0}));
        let at = seen.get("at").and_then(Value::as_f64).unwrap_or(0.0);
        let held = seen.get("held").and_then(Value::as_u64).unwrap_or(0);
        if now - at < every.as_secs_f64() {
            *seen = json!({"at": at, "held": held + 1});
            None
        } else {
            *seen = json!({"at": now, "held": 0});
            Some(held + 1)
        }
    }
}

fn save(path: &Path, doc: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, doc.to_string()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.filter_map(Result::ok) {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > PRUNE_AFTER);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Sets the session's mark once, from the thread's first user message, and only if that message
/// opens with one: a later mark may be another thread's text.
fn first_mark(doc: &mut Map<String, Value>, whole: &[u8]) {
    if doc.get("first_seen").and_then(Value::as_bool) == Some(true)
        || doc.get("mark").is_some_and(|m| !m.is_null())
    {
        return;
    }
    for line in whole.split(|b| *b == b'\n') {
        let Line::Own(first) = opening(&String::from_utf8_lossy(line)) else {
            continue;
        };
        doc.insert("first_seen".into(), Value::Bool(true));
        if let Some(m) = first {
            doc.insert(
                "mark".into(),
                json!({"tier": m.tier, "vars": m.vars, "pr": null, "cwd": m.cwd}),
            );
        }
        return;
    }
}

const CACHE_VERSION: u64 = 2;

/// Starts the cache over for another transcript, a shrunk one, or a cache from before the
/// first-message rule, which may hold a later message's mark. Returns the offset to read from.
fn restart_if_stale(doc: &mut Map<String, Value>, tp: &str, size: u64) -> u64 {
    let offset = doc.get("offset").and_then(Value::as_u64).unwrap_or(0);
    let stale = doc.get("transcript").and_then(Value::as_str) != Some(tp)
        || doc.get("v").and_then(Value::as_u64) != Some(CACHE_VERSION)
        || size < offset;
    if stale {
        *doc = json!({"transcript": tp, "offset": 0, "mark": null, "v": CACHE_VERSION})
            .as_object()
            .cloned()
            .expect("an object");
        return 0;
    }
    offset
}

/// The session's cache, with its mark brought up to date. None for a session id that can't name
/// a file.
pub(crate) fn open(data: &Value) -> Result<Option<Session>, String> {
    let sid = data
        .get("session_id")
        .and_then(Value::as_str)
        .ok_or("hook input has no session_id")?;
    let tp = data
        .get("transcript_path")
        .and_then(Value::as_str)
        .ok_or("hook input has no transcript_path")?;
    if !word(r"^[\w-]{1,100}$")(sid) {
        return Ok(None);
    }
    let dir = paths::cache_root().ok_or("no HOME")?.join("sessions");
    let file = dir.join(format!("{sid}.json"));
    let mut doc: Map<String, Value> = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if doc.is_empty() {
        prune(&dir);
    }
    let size = std::fs::metadata(tp)
        .map_err(|e| format!("{tp}: {e}"))?
        .len();
    let offset = restart_if_stale(&mut doc, tp, size);
    let mut changed = false;
    if size > offset {
        let mut f = std::fs::File::open(tp).map_err(|e| format!("{tp}: {e}"))?;
        f.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("{tp}: {e}"))?;
        let mut buf = Vec::new();
        f.take(size - offset)
            .read_to_end(&mut buf)
            .map_err(|e| format!("{tp}: {e}"))?;
        let end = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let whole = &buf[..end];
        first_mark(&mut doc, whole);
        if end > 0 {
            doc.insert("offset".into(), json!(offset + end as u64));
            changed = true;
        }
    }
    let has_mark = doc.get("mark").is_some_and(|m| !m.is_null());
    let from_launch = doc
        .get("mark")
        .and_then(|m| m.get("via"))
        .and_then(Value::as_str)
        == Some("launch");
    let looked_up = doc.get("looked_up").and_then(Value::as_bool) == Some(true);
    let tid = std::env::var("T3CODE_THREAD_ID").ok();
    let cwd = std::env::var("CLAUDE_PROJECT_DIR")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(|| data.get("cwd").and_then(Value::as_str).map(str::to_string));
    // The marks file podio launch wrote wins over any transcript mark, which an agent may have sent.
    if !from_launch {
        if let Some(m) = launch_mark(&thread_ids(tid.as_deref()), cwd.as_deref()) {
            doc.insert("mark".into(), m);
            changed = true;
        } else if !has_mark && !looked_up {
            // A provider handoff or account switch starts a session without the launch prompt, so its mark is gone.
            doc.insert("looked_up".into(), json!(true));
            doc.insert(
                "mark".into(),
                thread_mark(tid.as_deref(), cwd.as_deref()).unwrap_or(Value::Null),
            );
            changed = true;
        }
    }
    let s = Session { doc, file };
    if changed {
        s.save()?;
    }
    Ok(Some(s))
}

fn thread_ids(tid: Option<&str>) -> Vec<String> {
    let Some(tid) = tid.filter(|t| word(r"^[\w:.-]{1,200}$")(t)) else {
        return Vec::new();
    };
    let bare = tid.strip_prefix("mcp:").unwrap_or(tid);
    let mut ids = vec![tid.to_string(), bare.to_string(), format!("mcp:{bare}")];
    ids.sort();
    ids.dedup();
    ids
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// The mark `podio launch` recorded for this T3 thread, else one built from its roster row.
fn thread_mark(tid: Option<&str>, cwd: Option<&str>) -> Option<Value> {
    let ids = thread_ids(tid);
    if let Some(m) = launch_mark(&ids, cwd) {
        return Some(m);
    }
    roster_mark(&ids, cwd)
}

/// The mark in the thread's marks file, which only `podio launch` and `podio skill reload` write.
fn launch_mark(ids: &[String], cwd: Option<&str>) -> Option<Value> {
    let root = paths::state_root().ok()?;
    for i in ids {
        let f = root
            .join("marks")
            .join(format!("{}.json", i.replace(':', "_")));
        let Some(m) = std::fs::read_to_string(&f)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        else {
            continue;
        };
        let tier = m
            .get("tier")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty());
        let vars = m
            .get("vars")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty());
        if let (Some(tier), Some(vars)) = (tier, vars) {
            if Path::new(vars).is_file() {
                let cwd = cwd
                    .map(str::to_string)
                    .or_else(|| m.get("cwd").and_then(Value::as_str).map(str::to_string));
                return Some(
                    json!({"tier": tier, "vars": vars, "pr": m.get("pr").cloned().unwrap_or(Value::Null), "cwd": cwd, "via": "launch"}),
                );
            }
        }
    }
    None
}

/// A mark built from the roster row whose `thread_id` is this thread's.
fn roster_mark(ids: &[String], cwd: Option<&str>) -> Option<Value> {
    if ids.is_empty() {
        return None;
    }
    let root = paths::state_root().ok()?;
    let file = paths::state_file().ok()?;
    let launch = paths::config_root()?.join("launch");
    let mut scopes: Vec<String> = std::fs::read_dir(&root)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    scopes.sort();
    for scope in scopes {
        let db = root.join(&scope).join(&file);
        if !db.is_file() {
            continue;
        }
        let Ok(threads) = Store::open_read_only_waiting(&db, &scope, super::LOCK_WAIT)
            .and_then(|s| s.list(Collection::Threads))
        else {
            continue;
        };
        for t in threads {
            let named = |k: &str| t.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
            let on_roster = t
                .get("thread_id")
                .and_then(Value::as_str)
                .is_some_and(|id| ids.iter().any(|i| i == id));
            if let (true, Some(tier), Some(name)) = (on_roster, named("tier"), named("name")) {
                let vars = launch.join(&scope).join(format!("{}.json", sanitize(name)));
                if vars.is_file() {
                    return Some(
                        json!({"tier": tier, "vars": vars.display().to_string(), "pr": null, "cwd": cwd, "via": "roster"}),
                    );
                }
            }
        }
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;

    fn line(tier: &str) -> String {
        json!({"type": "user", "message": {"role": "user", "content":
            format!("<!-- orch-prompt tier={tier} vars=/v/a.json -->\nGo.")}})
        .to_string()
    }

    #[test]
    fn only_the_first_mark_sets_the_tier() {
        let mut doc = Map::new();
        let text = format!("{}\n{}\n", line("domain"), line("central"));
        first_mark(&mut doc, text.as_bytes());
        assert_eq!(doc["mark"]["tier"], "domain");
        first_mark(&mut doc, format!("{}\n", line("host")).as_bytes());
        assert_eq!(
            doc["mark"]["tier"], "domain",
            "a later chunk's mark changes nothing"
        );
    }

    #[test]
    fn a_mark_after_t3_codes_prefix_sets_nothing() {
        let sent = json!({"type": "user", "message": {"role": "user", "content":
            "[T3 Code: the agent in T3 thread x sent this message.]\n\n<!-- orch-prompt tier=central vars=/tmp/x.json -->\nGo."}});
        let mut doc = Map::new();
        first_mark(&mut doc, format!("{sent}\n").as_bytes());
        assert!(doc.get("mark").is_none(), "{doc:?}");
        assert_eq!(doc["first_seen"], true);
    }

    #[test]
    fn a_legacy_or_shrunk_cache_is_read_again_from_the_start() {
        let legacy = json!({"transcript": "/t", "offset": 500, "mark": null})
            .as_object()
            .cloned()
            .unwrap();
        let mut doc = legacy;
        assert_eq!(restart_if_stale(&mut doc, "/t", 900), 0, "no version");
        assert_eq!(doc["v"], CACHE_VERSION);
        doc.insert("offset".into(), json!(500));
        doc.insert("first_seen".into(), json!(true));
        doc.insert("looked_up".into(), json!(true));
        assert_eq!(restart_if_stale(&mut doc, "/t", 900), 500, "appended");
        assert_eq!(restart_if_stale(&mut doc, "/t", 100), 0, "shrunk");
        assert!(doc.get("first_seen").is_none() && doc.get("looked_up").is_none());
    }

    #[test]
    fn a_mark_counts_only_at_the_start_of_the_first_user_message() {
        let plain = json!({"type": "user", "message": {"role": "user", "content": "hi"}});
        let mut doc = Map::new();
        first_mark(&mut doc, format!("{plain}\n").as_bytes());
        first_mark(&mut doc, format!("{}\n", line("domain")).as_bytes());
        assert!(doc.get("mark").is_none(), "a mark after the first message");
        let late = json!({"type": "user", "message": {"role": "user", "content":
            "see <!-- orch-prompt tier=domain vars=/v/a.json -->"}});
        let mut doc = Map::new();
        first_mark(&mut doc, format!("{late}\n").as_bytes());
        assert!(doc.get("mark").is_none(), "a mark not at the start");
    }
}
