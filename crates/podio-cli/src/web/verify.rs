//! Checking what the page wrote (RFC-7 §4): every `via: page` record and page event either carries
//! an envelope that verifies against the public keys and matches the record, or is reported. Used
//! by `podio page verify` and `podio doctor`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use podio_state::{Collection, Event, State, Store};
use serde_json::{json, Value};

use super::envelope::{self, Keys};
use super::setting;
use crate::records::clock;
use crate::records::common::{py_str, text};
use crate::scope::Ctx;

const EVENT_KINDS: &[&str] = &[
    "accept.run",
    "approve.done",
    "approve.failed",
    "page.passkey_added",
    "page.passkey_removed",
];
const NOTE_MAX: usize = 1000;

/// What a page record says happened, which its envelope must say too.
#[derive(Debug, Clone)]
enum Expect {
    Answer { id: String, answer: String },
    Settle { id: String, action: &'static str },
    Note { id: String, text: String },
    Accept { id: String },
    Approve { url: String, head: String },
    Passkey { event: String, credential: String },
}

#[derive(Debug)]
struct Item {
    reference: String,
    subject: String,
    when: Option<String>,
    by: Option<String>,
    env: Option<Value>,
    expect: Expect,
}

/// One checked record.
#[derive(Debug, Clone)]
pub(crate) struct Finding {
    pub reference: String,
    pub at: Option<String>,
    pub problem: Option<String>,
}

/// The result for one scope: every record checked, and those before `since` left unsigned.
#[derive(Debug, Default)]
pub(crate) struct Report {
    pub findings: Vec<Finding>,
    pub before: usize,
}

impl Report {
    pub(crate) fn problems(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| f.problem.is_some())
    }
}

fn id_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn envelope_of(v: &Value) -> Option<Value> {
    v.get("page_envelope").filter(|e| !e.is_null()).cloned()
}

fn items(st: &State, events: &[Event]) -> Vec<Item> {
    let mut out = Vec::new();
    for d in st.list(Collection::Decisions) {
        if text(d, "via") != Some("page") || d.get("answer").is_none() {
            continue;
        }
        let id = py_str(d.get("id"));
        out.push(Item {
            reference: format!("decision:{id}"),
            subject: format!("decision:{id}"),
            when: text(d, "answered_at").map(str::to_string),
            by: text(d, "by").map(str::to_string),
            env: envelope_of(d),
            expect: Expect::Answer {
                id,
                answer: py_str(d.get("answer")),
            },
        });
    }
    for t in st.list(Collection::Todos) {
        let id = py_str(t.get("id"));
        for (via, at, by, action) in [
            ("done_via", "done_at", "done_by", "done"),
            ("skipped_via", "skipped_at", "skipped_by", "skip"),
        ] {
            if text(t, via) == Some("page") {
                out.push(Item {
                    reference: format!("todo:{id} {action}"),
                    subject: format!("todo:{id}"),
                    when: text(t, at).map(str::to_string),
                    by: text(t, by).map(str::to_string),
                    env: envelope_of(t),
                    expect: Expect::Settle {
                        id: id.clone(),
                        action,
                    },
                });
            }
        }
        let notes = t.get("notes").and_then(Value::as_array);
        for (i, n) in notes.into_iter().flatten().enumerate() {
            if text(n, "via") != Some("page") {
                continue;
            }
            out.push(Item {
                reference: format!("todo:{id} note {}", i + 1),
                subject: format!("todo:{id}"),
                when: text(n, "when").map(str::to_string),
                by: text(n, "by").map(str::to_string),
                env: envelope_of(n),
                expect: Expect::Note {
                    id: id.clone(),
                    text: py_str(n.get("text")),
                },
            });
        }
    }
    for e in events {
        let p = &e.payload;
        let key = e.key.clone().unwrap_or_default();
        let (subject, by, expect) = match e.kind.as_str() {
            "accept.run" => {
                let id = py_str(p.get("todo"));
                (format!("todo:{id}"), text(p, "by"), Expect::Accept { id })
            }
            "approve.done" | "approve.failed" => (
                key.clone(),
                text(p, "by"),
                Expect::Approve {
                    url: key.clone(),
                    head: py_str(p.get("head")),
                },
            ),
            "page.passkey_added" | "page.passkey_removed" if text(p, "login").is_some() => (
                format!("passkey:{key}"),
                text(p, "login"),
                Expect::Passkey {
                    event: e.kind.clone(),
                    credential: key.clone(),
                },
            ),
            _ => continue,
        };
        out.push(Item {
            reference: format!("event:{} {}", e.id, e.kind),
            subject,
            when: Some(e.ts.clone()),
            by: by.map(str::to_string),
            env: envelope_of(p),
            expect,
        });
    }
    out
}

fn pr_subject_url(subject: &str) -> Option<String> {
    let rest = subject.strip_prefix("pr:")?;
    let (repo, n) = rest.split_once('#')?;
    Some(format!("https://github.com/{repo}/pull/{n}"))
}

/// Whether the envelope says what the record says, for the same login and scope.
fn binds(item: &Item, env: &Value, scope: &str) -> Result<(), String> {
    let field = |k: &str| env.get(k).and_then(Value::as_str).unwrap_or_default();
    if field("scope") != scope {
        return Err(format!("signed for scope {}", field("scope")));
    }
    if item.by.as_deref().is_some_and(|b| b != field("login")) {
        return Err(format!(
            "signed for {}, not the record's {}",
            field("login"),
            item.by.as_deref().unwrap_or_default()
        ));
    }
    let a = env.get("action").unwrap_or(&Value::Null);
    let kind = field("kind");
    let same_id = |id: &str| id_text(a.get("id")).as_deref() == Some(id);
    let act = text(a, "action").unwrap_or_default();
    let ok = match &item.expect {
        Expect::Answer { id, answer } => {
            let reply = text(a, "reply").unwrap_or_default();
            let reply = if a.get("free") == Some(&Value::Bool(true)) {
                reply.trim()
            } else {
                reply
            };
            kind == "answer" && same_id(id) && reply == answer
        }
        Expect::Settle { id, action } => {
            same_id(id)
                && ((kind == "todo" && act == *action) || (kind == "accept" && *action == "done"))
        }
        Expect::Note { id, text: note } => {
            let sent: String = text(a, "text")
                .map(|t| t.trim().chars().take(NOTE_MAX).collect())
                .unwrap_or_default();
            same_id(id)
                && ((kind == "todo" && matches!(act, "note" | "done" | "skip") && sent == *note)
                    || kind == "accept")
        }
        Expect::Accept { id } => kind == "accept" && same_id(id),
        Expect::Approve { url, head } => {
            kind == "approve"
                && text(a, "head") == Some(head.as_str())
                && text(a, "subject").and_then(pr_subject_url).as_deref() == Some(url.as_str())
        }
        Expect::Passkey { event, credential } => {
            kind == "passkey"
                && text(a, "event") == Some(event.as_str())
                && text(a, "credential") == Some(credential.as_str())
        }
    };
    if ok {
        Ok(())
    } else {
        Err(format!("its envelope ({kind}) is for another action"))
    }
}

/// Checks every page record and event; unsigned ones count from `since` on.
pub(crate) fn check(
    st: &State,
    events: &[Event],
    scope: &str,
    keys: &Keys,
    since: Option<i64>,
) -> Report {
    let all = items(st, events);
    let mut nonces: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for i in &all {
        if let Some(n) = i
            .env
            .as_ref()
            .and_then(|e| e.get("nonce"))
            .and_then(Value::as_str)
        {
            nonces
                .entry(n.to_string())
                .or_default()
                .insert(i.subject.clone());
        }
    }
    let mut r = Report::default();
    for i in all {
        let problem = if let Some(env) = &i.env {
            envelope::verify(env, keys)
                .and_then(|_| binds(&i, env, scope))
                .and_then(|()| {
                    let n = env.get("nonce").and_then(Value::as_str).unwrap_or_default();
                    match nonces.get(n) {
                        Some(subjects) if subjects.len() > 1 => Err(format!(
                            "the same envelope is on {}",
                            subjects.iter().cloned().collect::<Vec<_>>().join(", ")
                        )),
                        _ => Ok(()),
                    }
                })
                .err()
        } else {
            let at = i.when.as_deref().and_then(clock::parse);
            if since.is_none_or(|s| at.is_some_and(|a| a < s)) {
                r.before += 1;
                continue;
            }
            Some("unsigned: no page envelope".to_string())
        };
        r.findings.push(Finding {
            reference: i.reference,
            at: i.when,
            problem,
        });
    }
    r
}

/// `page.verify_since`, as seconds; an unparseable value is an error, not "check nothing".
pub(crate) fn since_of(st: &State) -> Result<Option<i64>, String> {
    match setting(st, "page.verify_since") {
        Value::String(s) if !s.is_empty() => clock::parse(&s)
            .map(Some)
            .ok_or_else(|| format!("page.verify_since {s:?} is not an RFC 3339 time")),
        _ => Ok(None),
    }
}

/// Whether unverified page records fail `doctor` (`fail`) or are only reported (`warn`).
pub(crate) fn fails(st: &State) -> bool {
    setting(st, "page.verify") == json!("fail")
}

/// Every page event a check reads, oldest first.
pub(crate) fn page_events(store: &Store) -> Result<Vec<Event>, String> {
    let mut out = Vec::new();
    for k in EVENT_KINDS {
        out.extend(store.events(Some(k), 0).map_err(|e| e.to_string())?);
    }
    out.sort_by_key(|e| e.id);
    Ok(out)
}

/// One scope's check, as doctor and `page verify` report it.
#[derive(Debug)]
pub(crate) struct ScopeCheck {
    pub report: Report,
    pub since: Option<i64>,
    pub fails: bool,
    pub keys: PathBuf,
    pub keys_error: Option<String>,
}

pub(crate) fn check_store(
    store: &Store,
    scope: &str,
    keys_dir: &Path,
    since: Option<i64>,
) -> Result<ScopeCheck, String> {
    let st = store.read().map_err(|e| e.to_string())?;
    let since = match since {
        Some(s) => Some(s),
        None => since_of(&st)?,
    };
    let events = page_events(store)?;
    let (keys, keys_error) = match Keys::load(keys_dir) {
        Ok(k) => (k, None),
        Err(e) => (Keys::default(), Some(e)),
    };
    Ok(ScopeCheck {
        report: check(&st, &events, scope, &keys, since),
        since,
        fails: fails(&st),
        keys: keys_dir.to_path_buf(),
        keys_error,
    })
}

/// `podio page verify [--since T] [--keys DIR]`: prints the check for each page record; exits 1
/// when any doesn't verify.
pub(crate) fn run(ctx: &Ctx, since: Option<&str>, keys: Option<&Path>) -> Result<bool, String> {
    let scope = ctx.scope()?.to_string();
    let since = since
        .map(|s| clock::parse(s).ok_or_else(|| format!("--since {s:?} is not an RFC 3339 time")))
        .transpose()?;
    let dir = envelope::keys_dir(keys)?;
    let store = ctx.open_read_only()?;
    let c = check_store(&store, &scope, &dir, since)?;
    let records: Vec<Value> = c
        .report
        .findings
        .iter()
        .map(|f| {
            let mut v = json!({"ref": f.reference, "at": f.at, "verified": f.problem.is_none()});
            if let Some(p) = &f.problem {
                v["problem"] = json!(p);
            }
            v
        })
        .collect();
    let bad = c.report.problems().count();
    println!(
        "{}",
        crate::messages::pretty(&json!({
            "scope": scope,
            "keys": dir.display().to_string(),
            "keys_error": c.keys_error,
            "isolated": !envelope::keys_are_mine(&dir),
            "since": c.since.map(clock::iso),
            "checked": records.len(),
            "verified": records.len() - bad,
            "unverified": bad,
            "unsigned_before_since": c.report.before,
            "records": records,
        }))
    );
    Ok(bad == 0)
}
