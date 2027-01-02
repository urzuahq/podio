//! What the status page and central's pull derive from state: stalls, the unread and the stale,
//! answers since the last build, and the status document itself.

use std::collections::{BTreeMap, BTreeSet};

use crate::outside::one_line;
use podio_state::{direct, Collection, Event, State};
use serde_json::{json, Map, Value};

use super::clock;
use super::common::{is_set, log_change, now, text, Res};
use super::derive::{for_user, has_card, live_domain, observe_report, pr_open, settled, todo_open};

const QUIET_KINDS: &[&str] = &["fyi", "report", "ack"];
const STALL_STATES: &[&str] = &["idle", "waiting", "blocked"];

/// The limits a build and a pull use, from the config registry.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub window: i64,
    pub stall: f64,
    pub stale: f64,
    pub overdue: f64,
    pub changes: usize,
    pub decided: usize,
}

fn meta<'a>(st: &'a State, key: &str) -> Option<&'a Value> {
    st.meta.get(key).filter(|v| !v.is_null())
}

fn meta_str<'a>(st: &'a State, key: &str, default: &'a str) -> &'a str {
    meta(st, key).and_then(Value::as_str).unwrap_or(default)
}

fn hours_since(when: Option<&str>, now: i64) -> f64 {
    when.and_then(clock::parse)
        .map_or(f64::INFINITY, |t| (now - t) as f64 / 3600.0)
}

/// `{n}h`, or `{n}d` from two days, rounded as Python rounds.
fn age_text(hours: f64) -> String {
    if hours < 48.0 {
        format!("{}h", hours.round_ties_even() as i64)
    } else {
        format!("{}d", (hours / 24.0).round_ties_even() as i64)
    }
}

fn first16(s: &str) -> String {
    s.chars().take(16).collect()
}

fn domain_name(t: &Value) -> Option<&str> {
    text(t, "name")
}

/// Why a domain or deploy thread isn't moving, or None. One rule for the pull and the page.
pub(crate) fn stall_of(st: &State, t: &Value, lim: Limits, now: i64) -> Res<Option<String>> {
    let state = text(t, "state").unwrap_or("moving");
    if !matches!(text(t, "tier"), Some("domain" | "deploy")) || state == "done" {
        return Ok(None);
    }
    if is_set(t.get("budget")) {
        let r = super::digest::spend_report(st, t, now)?;
        if r["used"].as_f64().unwrap_or(0.0) >= r["budget"].as_f64().unwrap_or(0.0) {
            return Ok(None);
        }
    }
    let moved = text(t, "updated")
        .filter(|s| !s.is_empty())
        .or_else(|| text(t, "added").filter(|s| !s.is_empty()));
    let hours = hours_since(moved, now);
    let next = text(t, "next").filter(|s| !s.is_empty());
    if is_set(t.get("parked_until")) || is_set(t.get("waiting_on")) {
        let until = text(t, "parked_until").filter(|s| !s.is_empty());
        let waiting = text(t, "waiting_on").unwrap_or("");
        let (name, milestone) = waiting.split_once(':').unwrap_or((waiting, ""));
        let other = st
            .list(Collection::Threads)
            .iter()
            .find(|x| text(x, "name") == Some(name));
        if let Some(u) = until.filter(|u| clock::parse(u).is_some_and(|x| x <= now)) {
            let after = next.map_or_else(String::new, |n| format!(", next \"{n}\""));
            return Ok(Some(format!("park ended {}{after}", first16(u))));
        }
        if let Some(o) = other {
            let oname = text(o, "name").unwrap_or("");
            let done = text(o, "state") == Some("done");
            if milestone.is_empty() {
                let later = match (
                    text(o, "updated").and_then(clock::parse),
                    moved.and_then(clock::parse),
                ) {
                    (Some(a), Some(b)) => a > b,
                    _ => false,
                };
                if done || later {
                    let tail = text(o, "next")
                        .filter(|s| !s.is_empty())
                        .map_or_else(String::new, |n| format!(": {n}"));
                    return Ok(Some(format!("{oname} moved since you parked on it{tail}")));
                }
            } else {
                let finished = o
                    .get("finished")
                    .and_then(Value::as_array)
                    .is_some_and(|f| f.iter().any(|m| m.as_str() == Some(milestone)));
                if done || finished {
                    return Ok(Some(format!(
                        "{oname} finished {milestone}, which you wait on"
                    )));
                }
            }
        }
        if until.is_some() || other.is_some() {
            return Ok(None);
        }
    }
    let name = domain_name(t);
    let on_user = matches!(state, "waiting" | "blocked")
        && (st
            .list(Collection::Decisions)
            .iter()
            .any(|d| text(d, "domain") == name && !settled(d))
            || st
                .list(Collection::Todos)
                .iter()
                .any(|x| text(x, "domain") == name && todo_open(x)));
    let idle =
        STALL_STATES.contains(&state) && hours >= if on_user { lim.stale } else { lim.stall };
    let old = hours >= lim.stale;
    if !(idle || old || next.is_none()) {
        return Ok(None);
    }
    let mut why = Vec::new();
    if idle {
        why.push(format!("{state} {}", age_text(hours)));
    }
    why.push(next.map_or_else(|| "no next".to_string(), |n| format!("next \"{n}\"")));
    if old {
        let what = if is_set(t.get("note")) { "note" } else { "row" };
        why.push(format!("{what} {} old", age_text(hours)));
    }
    Ok(Some(why.join(", ")))
}

pub(crate) fn stalled_threads(st: &State, lim: Limits, now: i64) -> Res<Vec<String>> {
    let mut out = Vec::new();
    for t in st.list(Collection::Threads) {
        if let Some(why) = stall_of(st, t, lim, now)? {
            out.push(format!(
                "{} {}: {why}",
                text(t, "tier").unwrap_or(""),
                text(t, "name").unwrap_or("")
            ));
        }
    }
    Ok(out)
}

/// Open tracked PRs with no Merge card: `None` every one, `Some("")` the unowned, else one domain's.
pub(crate) fn uncovered<'a>(st: &'a State, domain: Option<&str>) -> Vec<&'a Value> {
    st.list(Collection::Prs)
        .iter()
        .filter(|p| pr_open(p) && !p.get("url").is_some_and(|u| has_card(st, u)))
        .filter(|p| match domain {
            None => true,
            Some("") => !live_domain(st, text(p, "domain")),
            Some(d) => text(p, "domain") == Some(d),
        })
        .collect()
}

fn py(v: Option<&Value>) -> String {
    super::common::py_str(v)
}

pub(crate) fn uncovered_lines(st: &State) -> Vec<String> {
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in uncovered(st, None) {
        let owner = text(p, "domain")
            .filter(|d| live_domain(st, Some(d)))
            .unwrap_or("unowned")
            .to_string();
        by.entry(owner)
            .or_default()
            .push(format!("{}#{}", py(p.get("repo")), py(p.get("number"))));
    }
    by.into_iter()
        .map(|(d, ps)| format!("{d}: {}", ps.join(", ")))
        .collect()
}

/// Why central's scheduled pull looks stopped, or None: podio sees only the pulls that arrive.
pub(crate) fn pull_overdue(st: &State, lim: Limits, now: i64) -> Option<String> {
    let idle = meta(st, "idle_since").is_some_and(|v| is_set(Some(v)));
    if let Some(needed) = meta(st, "pull_needed_since")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        if !idle {
            let n = st
                .list(Collection::Inbox)
                .iter()
                .filter(|m| {
                    !is_set(m.get("read_at"))
                        && !text(m, "kind").is_some_and(|k| QUIET_KINDS.contains(&k))
                })
                .count();
            return Some(format!(
                "Central's schedule paused while idle, and {n} request{} came in since {} UTC. Prompt central so it pulls and resumes its schedule.",
                if n == 1 { "" } else { "s" },
                first16(needed).replace('T', " ")
            ));
        }
    }
    let cadence = meta_str(st, "central_pull", "ask");
    if !matches!(cadence, "hourly" | "hourly-until-idle") || idle {
        return None;
    }
    let last = meta(st, "last_pull")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let hours = last
        .and_then(clock::parse)
        .map(|t| (now - t) as f64 / 3600.0);
    if hours.is_some_and(|h| h < lim.overdue) {
        return None;
    }
    let since = last.map_or_else(
        || "ever".to_string(),
        |l| format!("since {} UTC", first16(l).replace('T', " ")),
    );
    if cadence == "hourly-until-idle" {
        return Some(format!(
            "Central hasn't pulled {since} (cadence {cadence}): its schedule has likely paused after an idle pull, or failed. Prompt central to pull and re-enable the task in T3's scheduled tasks."
        ));
    }
    Some(format!(
        "Central hasn't pulled {since} although its cadence is {cadence}: its scheduled task has probably failed. Prompt central, and check the task in T3's scheduled tasks."
    ))
}

/// Answers, closings and task updates central hasn't been shown yet; marks them shown if asked.
pub(crate) fn since_last_build(st: &mut State, mark: bool) -> Vec<Value> {
    let seen: BTreeSet<String> = meta(st, "reported")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut news: Vec<(String, Value)> = Vec::new();
    let mut add = |key: String, item: Value| {
        if !seen.contains(&key) {
            news.push((key, item));
        }
    };
    for d in st.list(Collection::Decisions) {
        if settled(d) {
            let answer = d
                .get("answer")
                .filter(|a| is_set(Some(a)))
                .cloned()
                .unwrap_or_else(|| json!(format!("closed ({})", py(d.get("closed")))));
            let via = d
                .get("via")
                .filter(|v| is_set(Some(v)))
                .cloned()
                .unwrap_or_else(|| json!("closed"));
            add(
                format!("d{}", py(d.get("id"))),
                json!({"decision": d.get("id"), "title": d.get("title"), "via": via, "answer": answer}),
            );
        }
    }
    for x in st.list(Collection::Todos) {
        let id = py(x.get("id"));
        if is_set(x.get("done_at")) {
            add(
                format!("t{id}done"),
                json!({"task": x.get("id"), "title": x.get("title"), "done": true, "via": x.get("done_via")}),
            );
        }
        if is_set(x.get("skipped_at")) {
            add(
                format!("t{id}skip"),
                json!({"task": x.get("id"), "title": x.get("title"), "not_doing": x.get("skipped"), "via": x.get("skipped_via")}),
            );
        }
        for (i, n) in x
            .get("notes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            add(
                format!("t{id}n{i}"),
                json!({"task": x.get("id"), "title": x.get("title"), "note": n.get("text"), "via": n.get("via")}),
            );
        }
    }
    let first = !st.meta.contains_key("reported");
    if mark {
        let mut all = seen;
        all.extend(news.iter().map(|(k, _)| k.clone()));
        st.meta.insert(
            "reported".into(),
            json!(all.into_iter().collect::<Vec<_>>()),
        );
    }
    // A scope's first build with this record starts from now instead of replaying its history.
    if first {
        Vec::new()
    } else {
        news.into_iter().map(|(_, v)| v).collect()
    }
}

/// Unread inbox items still inside `messages.expire_after`.
pub(crate) fn inbox_unread(st: &State) -> Res<usize> {
    let unread: Vec<&Value> = st
        .list(Collection::Inbox)
        .iter()
        .filter(|m| !is_set(m.get("read_at")))
        .collect();
    crate::messages::expiry::live(st, unread, "at")
        .map(|l| l.len())
        .map_err(|e| super::common::invalid(&e))
}

pub(crate) fn pull_status(st: &State) -> Value {
    json!({
        "central_pull": meta_str(st, "central_pull", "ask"),
        "central_wake": meta_str(st, "central_wake", "default"),
        "last_pull": meta(st, "last_pull"),
        "idle": meta(st, "idle_since").is_some_and(|v| is_set(Some(v))),
        "idle_since": meta(st, "idle_since"),
    })
}

/// What a scheduled pull shows: unread inbox lines, owed and undelivered, and anything stale.
/// Marks the inbox read and records the pull.
pub(crate) fn pull_report(st: &mut State, lim: Limits, now_s: i64, events: &[Event]) -> Res<Value> {
    let cutoff = now_s - (lim.stale * 3600.0) as i64;
    let old = |s: Option<&str>| s.and_then(clock::parse).is_some_and(|t| t < cutoff);
    let unread: Vec<Value> = {
        let items: Vec<&Value> = st
            .list(Collection::Inbox)
            .iter()
            .filter(|m| !is_set(m.get("read_at")))
            .collect();
        crate::messages::expiry::live(st, items, "at")
            .map_err(|e| super::common::invalid(&e))?
            .into_iter()
            .cloned()
            .collect()
    };
    let lines: Vec<String> = unread
        .iter()
        .map(|m| {
            format!(
                "{} #{} {} {} {}: {}{}",
                if old(text(m, "at")) { "!" } else { "*" },
                py(m.get("id")),
                py(m.get("kind")),
                py(m.get("from")),
                one_line(text(m, "ref").filter(|r| !r.is_empty()).unwrap_or("-"), 200),
                one_line(&py(m.get("summary")), 200),
                if is_set(m.get("wake_asked")) {
                    " (asked to wake)"
                } else {
                    ""
                }
            )
        })
        .collect();
    let read_at = now();
    let ids: Vec<Value> = unread
        .iter()
        .map(|m| m.get("id").cloned().unwrap_or(Value::Null))
        .collect();
    for m in st.list_mut(Collection::Inbox) {
        if !is_set(m.get("read_at")) && ids.contains(&m.get("id").cloned().unwrap_or(Value::Null)) {
            if let Some(o) = m.as_object_mut() {
                o.insert("read_at".into(), json!(read_at));
            }
        }
    }
    let mut stale: Vec<String> = st
        .list(Collection::Decisions)
        .iter()
        .filter(|d| !settled(d) && old(text(d, "since")))
        .map(|d| {
            format!(
                "decision {} open since {}: {}",
                py(d.get("id")),
                first16(text(d, "since").unwrap_or("")),
                one_line(&py(d.get("title")), 200)
            )
        })
        .collect();
    let owed = crate::messages::ledger::owed(st).map_err(|e| super::common::invalid(&e))?;
    let directly = direct::mode(&st.meta) != direct::Mode::Off;
    let direct_cutoff = now_s - direct::stale_after(&st.meta);
    let stale_direct = |m: &Value| {
        directly
            && direct::is_direct(st, m)
            && text(m, "sent")
                .and_then(clock::parse)
                .is_some_and(|t| t < direct_cutoff)
    };
    let to_copy: Vec<Value> = owed
        .iter()
        .filter(|m| {
            direct::stale_to_inbox(&st.meta) && stale_direct(m) && !is_set(m.get("escalated_at"))
        })
        .map(|m| (*m).clone())
        .collect();
    stale.extend(
        owed.iter()
            .filter(|m| {
                if direct::is_direct(st, m) && directly {
                    stale_direct(m)
                } else {
                    old(text(m, "sent"))
                }
            })
            .map(|m| {
                format!(
                    "message {} to {} unanswered since {}",
                    py(m.get("id")),
                    py(m.get("to")),
                    first16(text(m, "sent").unwrap_or(""))
                )
            }),
    );
    let owed_n = owed.len();
    let (trying, lost): (Vec<&Value>, Vec<&Value>) = crate::messages::ledger::undelivered(st)
        .map_err(|e| super::common::invalid(&e))?
        .into_iter()
        .partition(|m| crate::messages::retry::pending(m));
    let pending: Vec<String> = trying
        .iter()
        .map(|m| {
            format!(
                "#{} to {}: {} (try {}, until {})",
                py(m.get("id")),
                py(m.get("to")),
                py(m.get("summary")),
                py(m["retry"].get("tries")),
                first16(text(&m["retry"], "until").unwrap_or(""))
            )
        })
        .collect();
    let undelivered: Vec<String> = lost
        .iter()
        .map(|m| {
            format!(
                "#{} to {}: {}",
                py(m.get("id")),
                py(m.get("to")),
                py(m.get("summary"))
            )
        })
        .collect();
    for m in &to_copy {
        let line = format!(
            "message {} from {} to {} unanswered since {}: {}",
            py(m.get("id")),
            py(m.get("from")),
            py(m.get("to")),
            first16(text(m, "sent").unwrap_or("")),
            crate::outside::quote(&py(m.get("summary")))
        );
        let item = json!({"id": st.next_id(), "from": "kit/messages", "kind": "fyi", "ref": Value::Null,
                          "at": now(), "woke": false, "summary": line.chars().take(160).collect::<String>(), "text": line});
        st.list_mut(Collection::Inbox).push(item);
        let at = now();
        if let Some(o) = st
            .list_mut(Collection::Messages)
            .iter_mut()
            .find(|x| x.get("id") == m.get("id"))
            .and_then(Value::as_object_mut)
        {
            o.insert("escalated_at".into(), json!(at));
        }
    }
    let previous = meta(st, "last_pull").cloned();
    let digest = direct_digest(st, previous.as_ref().and_then(Value::as_str), events);
    st.meta.insert("last_pull".into(), json!(now()));
    st.meta.shift_remove("pull_needed_since");
    Ok(json!({
        "previous_pull": previous,
        "inbox": lines,
        "owed": owed_n,
        "undelivered": undelivered,
        "delivery_pending": pending,
        "stale": stale,
        "stale_hours": hours_value(lim.stale),
        "stalled": stalled_threads(st, lim, now_s)?,
        "uncovered": uncovered_lines(st),
        "direct": digest,
    }))
}

/// Central's view of direct messages since the last pull: counts per pair, and refusals,
/// escalations, mutes and would-refuse counts, which always appear.
fn direct_digest(st: &State, since: Option<&str>, events: &[Event]) -> Value {
    let after = since.and_then(clock::parse).unwrap_or(i64::MIN);
    let recent = |ts: Option<&str>| ts.and_then(clock::parse).is_some_and(|t| t > after);
    let fresh: Vec<&Event> = events.iter().filter(|e| recent(Some(&e.ts))).collect();
    let mut pairs: BTreeMap<(String, String), [u64; 4]> = BTreeMap::new();
    for m in st.list(Collection::Messages) {
        if !direct::is_direct(st, m) || !recent(text(m, "sent")) {
            continue;
        }
        let from = text(m, "from")
            .and_then(direct::domain_of)
            .unwrap_or("")
            .to_string();
        let c = pairs
            .entry((from, text(m, "to").unwrap_or("").to_string()))
            .or_default();
        c[0] += 1;
        if is_set(m.get("replied_at")) {
            c[1] += 1;
        } else if is_set(m.get("needs_reply")) {
            c[2] += 1;
        }
    }
    let mut refused = Vec::new();
    let mut escalated = Vec::new();
    let mut would: BTreeMap<String, u64> = BTreeMap::new();
    for e in &fresh {
        let p = &e.payload;
        match e.kind.as_str() {
            "message.refused" => {
                let from = text(p, "from")
                    .and_then(direct::domain_of)
                    .unwrap_or("")
                    .to_string();
                if let Some(c) =
                    pairs.get_mut(&(from.clone(), text(p, "to").unwrap_or("").to_string()))
                {
                    c[3] += 1;
                } else {
                    pairs.insert(
                        (from, text(p, "to").unwrap_or("").to_string()),
                        [0, 0, 0, 1],
                    );
                }
                refused.push(p.clone());
            }
            "message.escalated" => escalated.push(p.get("line").cloned().unwrap_or(Value::Null)),
            "message.would_refuse" => {
                *would
                    .entry(text(p, "refused").unwrap_or("").to_string())
                    .or_default() += 1;
            }
            _ => {}
        }
    }
    let now_s = clock::now_secs();
    let muted: Vec<Value> = st
        .meta
        .get(direct::MUTED)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(d, _)| direct::muted(&st.meta, d, now_s))
        .map(|(d, until)| json!({"domain": d, "until": until}))
        .collect();
    let pairs: Vec<Value> = pairs
        .into_iter()
        .map(|((from, to), [sent, replied, owed, refused])| {
            json!({"from": from, "to": to, "sent": sent, "replied": replied, "owed": owed, "refused": refused})
        })
        .collect();
    json!({"mode": match direct::mode(&st.meta) {
               direct::Mode::Off => "off",
               direct::Mode::Shadow => "shadow",
               direct::Mode::On => "on",
               direct::Mode::Stop => "stop",
           },
           "pairs": pairs, "refused": refused, "escalated": escalated,
           "muted": muted, "would_refuse": would})
}

/// Hours as Python prints a float flag: `24` given as a whole number prints as `24.0`.
fn hours_value(h: f64) -> Value {
    serde_json::Number::from_f64(h).map_or(Value::Null, Value::Number)
}

fn sentence(s: &str) -> String {
    if s.trim_end().ends_with(['.', '?', '!']) {
        s.to_string()
    } else {
        format!("{s}.")
    }
}

fn auto_headline(
    st: &State,
    decisions: &[&Value],
    blocked: &[String],
    deploying: &[&Value],
) -> String {
    let todos = st
        .list(Collection::Todos)
        .iter()
        .filter(|t| for_user(t))
        .count();
    let things = format!(
        "{todos} thing{} only you can do",
        if todos == 1 { "" } else { "s" }
    );
    if let Some(u) = decisions.iter().find(|d| is_set(d.get("urgent"))) {
        let more = if decisions.len() > 1 {
            format!(
                " {} more need{} you.",
                decisions.len() - 1,
                if decisions.len() == 2 { "s" } else { "" }
            )
        } else {
            String::new()
        };
        return format!(
            "{}{more}",
            sentence(&format!("Urgent: {}", one_line(&py(u.get("title")), 200)))
        );
    }
    if let Some(first) = decisions.first() {
        let n = decisions.len();
        let extra = if todos > 0 {
            format!(" Also {things}.")
        } else {
            String::new()
        };
        return format!(
            "{}{extra}",
            sentence(&format!(
                "{n} decision{} need{} you. First: {}",
                if n > 1 { "s" } else { "" },
                if n > 1 { "" } else { "s" },
                one_line(&py(first.get("title")), 200)
            ))
        );
    }
    if todos > 0 {
        let mut c = things.chars();
        let cap: String = c
            .next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default();
        return format!("No decisions. {cap}, listed below.");
    }
    if let Some(d) = deploying.first() {
        return format!("Deploying now: {}. Nothing needs you.", py(d.get("title")));
    }
    if !blocked.is_empty() {
        return format!(
            "Nothing needs you. {} domain{} blocked: {}.",
            blocked.len(),
            if blocked.len() > 1 { "s" } else { "" },
            blocked.join(", ")
        );
    }
    "Nothing needs you. Everything is moving.".into()
}

fn filtered(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .filter(|(_, v)| is_set(Some(v)))
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn pr_row(st: &State, p: &Value, number: Value) -> Value {
    let mut o = Map::new();
    o.insert("number".into(), number);
    o.insert(
        "title".into(),
        p.get("title").cloned().unwrap_or_else(|| json!("")),
    );
    o.insert("url".into(), p.get("url").cloned().unwrap_or(Value::Null));
    o.insert(
        "class".into(),
        p.get("class").cloned().unwrap_or(Value::Null),
    );
    o.insert(
        "needs_person".into(),
        p.get("needs_person").cloned().unwrap_or(json!(true)),
    );
    o.insert(
        "state".into(),
        p.get("state").cloned().unwrap_or_else(|| json!("unknown")),
    );
    if pr_open(p) && !p.get("url").is_some_and(|u| has_card(st, u)) {
        o.insert("uncovered".into(), json!(true));
    }
    Value::Object(o)
}

fn shown_pr(p: &Value, cutoff: i64) -> bool {
    pr_open(p)
        || text(p, "merged_at")
            .and_then(clock::parse)
            .is_some_and(|t| t >= cutoff)
}

fn moved(t: &Value) -> Value {
    t.get("updated")
        .filter(|v| is_set(Some(v)))
        .or_else(|| t.get("added"))
        .cloned()
        .unwrap_or(Value::Null)
}

/// The status document the page reads, derived from state alone; no model judgment.
pub(crate) fn build_status(
    st: &State,
    scope: &str,
    machines: Vec<Value>,
    errors: &[String],
    bypass_on: bool,
    lim: Limits,
    now_s: i64,
) -> Res<Value> {
    let cutoff = now_s - lim.window;
    let mut decisions: Vec<&Value> = st
        .list(Collection::Decisions)
        .iter()
        .filter(|d| !settled(d))
        .collect();
    decisions.sort_by(|a, b| {
        (!is_set(a.get("urgent")), text(a, "since").unwrap_or(""))
            .cmp(&(!is_set(b.get("urgent")), text(b, "since").unwrap_or("")))
    });
    let threads = st.list(Collection::Threads);
    let mut domains: Vec<Value> = Vec::new();
    for t in threads.iter().filter(|t| text(t, "tier") == Some("domain")) {
        let name = text(t, "name").unwrap_or("");
        let prs: Vec<Value> = st
            .list(Collection::Prs)
            .iter()
            .filter(|p| text(p, "domain") == Some(name) && shown_pr(p, cutoff))
            .map(|p| {
                let number = p
                    .get("number")
                    .filter(|n| is_set(Some(n)))
                    .cloned()
                    .unwrap_or_else(|| {
                        json!(text(p, "url")
                            .unwrap_or("")
                            .rsplit('/')
                            .next()
                            .unwrap_or(""))
                    });
                pr_row(st, p, number)
            })
            .collect();
        let uncovered_n = if live_domain(st, Some(name)) {
            uncovered(st, Some(name)).len()
        } else {
            0
        };
        domains.push(filtered(vec![
            ("name", json!(name)),
            ("thread", t.get("link").cloned().unwrap_or(Value::Null)),
            ("outcome", t.get("outcome").cloned().unwrap_or(Value::Null)),
            (
                "skill",
                crate::skill::row_label(&st.meta, t).map_or(Value::Null, Value::from),
            ),
            (
                "state",
                t.get("state").cloned().unwrap_or_else(|| json!("moving")),
            ),
            ("note", t.get("note").cloned().unwrap_or(Value::Null)),
            ("next", t.get("next").cloned().unwrap_or(Value::Null)),
            ("moved", moved(t)),
            ("stalled", json!(stall_of(st, t, lim, now_s)?)),
            ("prs", json!(prs)),
            ("uncovered", json!(uncovered_n)),
        ]));
    }
    let names: Vec<&str> = threads
        .iter()
        .filter(|t| text(t, "tier") == Some("domain"))
        .filter_map(|t| text(t, "name"))
        .collect();
    let unowned: Vec<Value> = st
        .list(Collection::Prs)
        .iter()
        .filter(|p| !text(p, "domain").is_some_and(|d| names.contains(&d)) && shown_pr(p, cutoff))
        .map(|p| pr_row(st, p, p.get("number").cloned().unwrap_or(Value::Null)))
        .collect();
    let has_unowned = !unowned.is_empty();
    if has_unowned {
        domains.push(json!({"name": "unowned", "state": "waiting", "prs": unowned}));
    }
    let n = uncovered(st, Some("")).len();
    if n > 0 {
        if !has_unowned {
            domains.push(json!({"name": "unowned", "state": "waiting"}));
        }
        if let Some(last) = domains.last_mut() {
            last["uncovered"] = json!(n);
        }
    }
    let deploys = st.list(Collection::Deploys);
    let queue: Vec<&Value> = deploys
        .iter()
        .filter(|d| matches!(text(d, "state"), Some("queued" | "waiting" | "deploying")))
        .collect();
    let mut finished: Vec<&Value> = deploys
        .iter()
        .filter(|d| is_set(d.get("finished")))
        .collect();
    finished.sort_by(|a, b| text(a, "finished").cmp(&text(b, "finished")));
    let last = finished.last();
    let blocked: Vec<String> = domains
        .iter()
        .filter(|d| d["state"] == "blocked")
        .map(|d| py(d.get("name")))
        .collect();
    let deploying: Vec<&Value> = queue
        .iter()
        .copied()
        .filter(|d| text(d, "state") == Some("deploying"))
        .collect();
    let mut answered: Vec<&Value> = st
        .list(Collection::Decisions)
        .iter()
        .filter(|d| settled(d))
        .collect();
    let when = |d: &Value| {
        text(d, "answered_at")
            .filter(|s| !s.is_empty())
            .or_else(|| text(d, "closed_at"))
            .unwrap_or("")
            .to_string()
    };
    answered.sort_by_key(|d| when(d));
    let answered: Vec<&Value> = answered.iter().rev().take(lim.decided).copied().collect();
    let headline = meta(st, "headline")
        .filter(|h| is_set(Some(h)))
        .cloned()
        .unwrap_or_else(|| json!(auto_headline(st, &decisions, &blocked, &deploying)));
    let needs_you: Vec<Value> = decisions
        .iter()
        .map(|d| {
            Value::Object(
                d.as_object()
                    .map(|o| {
                        o.iter()
                            .filter(|(k, v)| {
                                !v.is_null()
                                    && v.as_array().is_none_or(|a| !a.is_empty())
                                    && (**v != json!(false) || k.as_str() == "page")
                            })
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect()
                    })
                    .unwrap_or_default(),
            )
        })
        .collect();
    let bypass = if bypass_on {
        let mut by: Vec<(String, Value)> = Vec::new();
        for t in st.list(Collection::Todos).iter().filter(|t| todo_open(t)) {
            if let Some(b) = t
                .get("merge_check")
                .and_then(|m| m.get("bypass"))
                .filter(|b| is_set(Some(b)))
            {
                let repo = py(b.get("repo"));
                match by.iter_mut().find(|(r, _)| *r == repo) {
                    Some(e) => e.1 = b.clone(),
                    None => by.push((repo, b.clone())),
                }
            }
        }
        json!(by.into_iter().map(|(_, b)| b).collect::<Vec<_>>())
    } else {
        json!(false)
    };
    let (trying, undelivered): (Vec<&Value>, Vec<&Value>) =
        crate::messages::ledger::undelivered(st)
            .map_err(|e| super::common::invalid(&e))?
            .into_iter()
            .partition(|m| crate::messages::retry::pending(m));
    let owed = crate::messages::ledger::owed(st).map_err(|e| super::common::invalid(&e))?;
    let changes: Vec<Value> = st
        .list(Collection::Changes)
        .iter()
        .filter(|c| {
            text(c, "when")
                .and_then(clock::parse)
                .is_some_and(|t| t >= cutoff)
        })
        .map(|c| c.get("text").cloned().unwrap_or(Value::Null))
        .collect();
    let changes: Vec<Value> = changes.iter().rev().take(lim.changes).cloned().collect();
    let mut spend = Vec::new();
    for t in threads.iter().filter(|t| is_set(t.get("budget"))) {
        let r = super::digest::spend_report(st, t, now_s)?;
        spend.push(json!({"domain": r["domain"], "used": r["used"], "budget": r["budget"], "period": r["period"]}));
    }
    let repos: BTreeSet<String> = st
        .list(Collection::Prs)
        .iter()
        .map(|p| py(p.get("repo")))
        .collect();
    let observe: Vec<Value> = repos
        .iter()
        .map(|r| {
            let o = observe_report(st, r);
            json!({"repo": o["repo"], "matched": o["matched"], "total": o["total"], "mode": o["mode"]})
        })
        .collect();
    let mut roster = Vec::new();
    for t in threads {
        let why = stall_of(st, t, lim, now_s)?;
        roster.push(json!({
            "name": t.get("name"), "tier": t.get("tier"), "machine": t.get("machine"), "link": t.get("link"),
            "state": t.get("state").cloned().unwrap_or_else(|| json!("moving")), "next": t.get("next"),
            "moved": moved(t), "stalled": why.is_some(), "stalled_reason": why,
        }));
    }
    let mut problems: Vec<Value> = errors.iter().map(|e| json!(e)).collect();
    problems.extend(pull_overdue(st, lim, now_s).map(Value::String));
    if !threads.iter().any(|t| text(t, "tier") == Some("central")) {
        problems.push(json!("No central thread on the roster, so domains' `podio send central` fails: orch thread add central --tier central --id <id> --env <env> --link <link>"));
    }
    let policy = json!({
        "merge": meta(st, "merge").cloned().unwrap_or_else(|| json!("class")),
        "deploy": meta(st, "deploy").cloned().unwrap_or_else(|| json!("ask")),
        "guard": meta(st, "guard").cloned().unwrap_or_else(|| json!([])),
        "page_wake": meta(st, "page_wake").cloned().unwrap_or_else(|| json!("follow")),
        "notify": super::notify::level(&st.meta),
    });
    let last_deploy = last.map_or(Value::Null, |l| {
        json!({"title": l.get("title"), "tag": l.get("tag"), "when": l.get("finished"),
               "verified": l.get("verified").cloned().unwrap_or(json!(false)), "rollback": l.get("rollback"),
               "state": l.get("state")})
    });
    let doc = vec![
        ("scope", meta(st, "title").filter(|t| is_set(Some(t))).cloned().unwrap_or_else(|| json!(scope))),
        ("headline", headline),
        ("updated", json!(now())),
        ("timezone", meta(st, "timezone").cloned().unwrap_or(Value::Null)),
        ("policy", policy),
        ("needs_you", json!(needs_you)),
        (
            "todos",
            json!(st.list(Collection::Todos).iter().filter(|t| for_user(t)).collect::<Vec<_>>()),
        ),
        ("bypass", bypass),
        (
            "undelivered",
            json!(undelivered
                .iter()
                .map(|m| json!({"to": m.get("to"), "summary": m.get("summary"), "since": m.get("sent")}))
                .collect::<Vec<_>>()),
        ),
        (
            "delivery_pending",
            json!(trying
                .iter()
                .map(|m| json!({"to": m.get("to"), "summary": m.get("summary"), "since": m.get("sent")}))
                .collect::<Vec<_>>()),
        ),
        ("risks", json!(st.list(Collection::Risks))),
        (
            "waiting_on",
            json!(owed
                .iter()
                .map(|m| json!({"to": m.get("to"), "summary": m.get("summary"), "since": m.get("sent"), "ref": m.get("ref")}))
                .collect::<Vec<_>>()),
        ),
        ("withdrawn", meta(st, "withdrawn").cloned().unwrap_or(Value::Null)),
        ("changes", json!(changes)),
        ("domains", json!(domains)),
        (
            "deploys",
            json!({
                "queue": queue.iter().map(|d| filtered(vec![
                    ("title", d.get("title").cloned().unwrap_or(Value::Null)),
                    ("domain", d.get("domain").cloned().unwrap_or(Value::Null)),
                    ("commits", d.get("commits").cloned().unwrap_or(Value::Null)),
                    ("state", d.get("state").cloned().unwrap_or(Value::Null)),
                    ("hand", d.get("hand").cloned().unwrap_or(Value::Null)),
                ])).collect::<Vec<_>>(),
                "last": last_deploy,
            }),
        ),
        (
            "decided",
            json!(answered
                .iter()
                .map(|d| json!({
                    "title": d.get("title"),
                    "answer": d.get("answer").filter(|a| is_set(Some(a))).cloned()
                        .unwrap_or_else(|| json!(format!("closed ({})", py(d.get("closed"))))),
                    "free": d.get("free"),
                    "when": json!(when(d)),
                    "via": d.get("via").filter(|v| is_set(Some(v))).cloned().unwrap_or_else(|| json!("closed")),
                }))
                .collect::<Vec<_>>()),
        ),
        ("spend", json!(spend)),
        ("observe", json!(observe)),
        ("machines", json!(machines)),
        ("roster", json!(roster)),
        ("problems", json!(problems)),
    ];
    Ok(Value::Object(
        doc.into_iter()
            .filter(|(_, v)| {
                !(v.is_null()
                    || v.as_array().is_some_and(Vec::is_empty)
                    || v.as_object().is_some_and(Map::is_empty))
            })
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    ))
}

/// Records a PR's GitHub facts on the store's copy, logging a merge the first time it is seen.
pub(crate) fn apply_pr_facts(st: &mut State, facts: &[(String, Value)]) {
    let mut merged = Vec::new();
    for p in st.list_mut(Collection::Prs) {
        let Some((_, f)) = facts
            .iter()
            .find(|(u, _)| Some(u.as_str()) == text(p, "url"))
        else {
            continue;
        };
        if text(f, "state") == Some("merged") && text(p, "state") != Some("merged") {
            merged.push(format!(
                "Merged: #{} {} ({}).",
                py(f.get("number")),
                py(f.get("title")),
                text(p, "domain")
                    .filter(|d| !d.is_empty())
                    .unwrap_or("no domain")
            ));
        }
        if let (Some(o), Some(fo)) = (p.as_object_mut(), f.as_object()) {
            for (k, v) in fo {
                o.insert(k.clone(), v.clone());
            }
            o.insert("checked".into(), json!(now()));
        }
    }
    for m in merged {
        log_change(st, &m);
    }
}

const RED: &[&str] = &["FAILURE", "ERROR", "TIMED_OUT", "CANCELLED"];

/// One state per check: a newer run of the same workflow and job supersedes older ones.
type Latest<'a> = Vec<((String, String), (String, &'a Value))>;

fn check_states(rollup: &[Value]) -> Vec<String> {
    let mut latest: Latest<'_> = Vec::new();
    for c in rollup {
        let key = (
            text(c, "workflowName").unwrap_or("").to_string(),
            text(c, "name")
                .or_else(|| text(c, "context"))
                .unwrap_or("")
                .to_string(),
        );
        let mut when = text(c, "startedAt")
            .or_else(|| text(c, "createdAt"))
            .unwrap_or("")
            .to_string();
        let status = text(c, "status").unwrap_or("").to_uppercase();
        if matches!(
            status.as_str(),
            "QUEUED" | "PENDING" | "WAITING" | "REQUESTED"
        ) || when.starts_with("0001")
        {
            when = "9999".into();
        }
        match latest.iter_mut().find(|(k, _)| *k == key) {
            Some(e) if when >= e.1 .0 => e.1 = (when, c),
            Some(_) => {}
            None => latest.push((key, (when, c))),
        }
    }
    latest
        .into_iter()
        .map(|(_, (_, c))| {
            text(c, "conclusion")
                .filter(|s| !s.is_empty())
                .or_else(|| text(c, "state").filter(|s| !s.is_empty()))
                .or_else(|| text(c, "status"))
                .unwrap_or("")
                .to_uppercase()
        })
        .collect()
}

/// A PR's facts from `gh pr view`'s JSON: `number`, `title`, `state`, `merged_at`.
pub(crate) fn pr_facts(d: &Value) -> Value {
    let rollup = d
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let concl = check_states(&rollup);
    let ci = if concl.iter().any(|c| RED.contains(&c.as_str())) {
        "failing"
    } else if concl.iter().any(|c| {
        matches!(
            c.as_str(),
            "PENDING" | "QUEUED" | "IN_PROGRESS" | "EXPECTED" | ""
        )
    }) {
        "running"
    } else if concl.is_empty() {
        "no checks"
    } else {
        "green"
    };
    let state = match text(d, "state") {
        Some("MERGED") => "merged",
        Some("CLOSED") => "closed",
        _ if text(d, "mergeable") == Some("CONFLICTING") => "conflicts",
        _ if matches!(ci, "failing" | "running") => ci,
        _ if is_set(d.get("isDraft")) => "draft",
        _ => "green",
    };
    json!({"number": d.get("number"), "title": d.get("title"), "state": state, "merged_at": d.get("mergedAt")})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_as_hours_then_days() {
        assert_eq!(age_text(2.5), "2h");
        assert_eq!(age_text(3.5), "4h");
        assert_eq!(age_text(72.0), "3d");
    }

    #[test]
    fn pr_state_follows_merge_conflicts_ci_and_draft() {
        let pr = |state: &str, extra: Value| {
            let mut d = json!({"number": 7, "title": "t", "state": state, "statusCheckRollup": []});
            for (k, v) in extra.as_object().unwrap() {
                d[k] = v.clone();
            }
            pr_facts(&d)["state"].as_str().unwrap().to_string()
        };
        assert_eq!(pr("MERGED", json!({})), "merged");
        assert_eq!(pr("OPEN", json!({"mergeable": "CONFLICTING"})), "conflicts");
        assert_eq!(
            pr(
                "OPEN",
                json!({"statusCheckRollup": [
                {"name": "ci", "conclusion": "FAILURE", "startedAt": "2026-01-01T00:00:00Z"},
                {"name": "ci", "conclusion": "SUCCESS", "startedAt": "2026-01-02T00:00:00Z"}]})
            ),
            "green",
            "a newer run supersedes an older failure"
        );
        assert_eq!(
            pr(
                "OPEN",
                json!({"statusCheckRollup": [{"name": "ci", "status": "QUEUED"}]})
            ),
            "running"
        );
        assert_eq!(pr("OPEN", json!({"isDraft": true})), "draft");
        assert_eq!(pr("OPEN", json!({})), "green");
    }

    fn overdue(cadence: &str) -> String {
        let mut st = State::default();
        st.meta.insert("central_pull".into(), json!(cadence));
        st.meta
            .insert("last_pull".into(), json!("2026-12-10T08:00:00+00:00"));
        let lim = Limits {
            window: 24,
            stall: 2.0,
            stale: 24.0,
            overdue: 2.0,
            changes: 10,
            decided: 10,
        };
        let now = clock::parse("2026-12-10T12:00:00+00:00").unwrap();
        pull_overdue(&st, lim, now).expect("overdue")
    }

    #[test]
    fn a_late_hourly_pull_blames_a_failed_task() {
        let m = overdue("hourly");
        assert!(m.contains("its scheduled task has probably failed"), "{m}");
        assert!(m.contains("since 2026-12-10 08:00 UTC"), "{m}");
    }

    #[test]
    fn a_late_until_idle_pull_says_the_schedule_paused_or_failed() {
        let m = overdue("hourly-until-idle");
        assert!(
            m.contains("(cadence hourly-until-idle): its schedule has likely paused after an idle pull, or failed"),
            "{m}"
        );
        assert!(m.contains("re-enable the task"), "{m}");
        assert!(!m.contains("probably failed"), "{m}");
    }
}
