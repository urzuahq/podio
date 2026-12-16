//! What the page shows around an approval: an item's cost and usage from the store's spend
//! data, and the trail of who approved what from the event log.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use podio_state::{Collection, EventFilter, State, Store};
use serde_json::{json, Map, Value};

use super::render::{esc, s};
use super::status;
use crate::records::common::{py_str, text};

/// The events that record an approval the person gave from the page, with how the trail names each.
const TRAIL: [(&str, &str); 4] = [
    ("approve.done", "Approved"),
    ("merge.approved", "Approved to merge"),
    ("accept.run", "Accepted"),
    ("apply.done", "Applied"),
];
const TRAIL_MAX: usize = 20;
const TOKENS: [&str; 5] = [
    "input",
    "output",
    "cache_read",
    "cache_write_5m",
    "cache_write_1h",
];

/// The PR URL and todo id an approval card is about, when it has them.
fn item_of(c: &Value) -> (Option<&str>, Option<String>) {
    let url = text(&c["merge"], "url")
        .or_else(|| text(c, "url"))
        .filter(|u| !u.is_empty());
    let todo = c
        .get("todo")
        .filter(|t| !t.is_null())
        .map(|t| py_str(Some(t)))
        .or_else(|| {
            text(c, "subject")
                .and_then(|x| x.strip_prefix("todo:"))
                .map(str::to_string)
        });
    (url, todo)
}

/// Whether a card asks the person to approve something: a gate, Merge, Accept or Apply card.
fn approval_card(c: &Value) -> bool {
    matches!(s(c, "kind"), "gate" | "merge") || c["accept"].is_object() || c["apply"].is_object()
}

/// The cost and usage of the work behind a card: the tasks whose deliverable is its PR or that
/// filed its Merge card, their rewards, the tokens their usage rows hold, and the measured spend
/// of the sessions those rows came from. None when the store has none of it.
pub(super) fn cost_of(st: &State, c: &Value) -> Option<Value> {
    let (url, todo) = item_of(c);
    let tasks: Vec<&Value> = st
        .list(Collection::Tasks)
        .iter()
        .filter(|t| {
            url.is_some_and(|u| text(&t["deliverable"], "pr") == Some(u))
                || todo.as_deref().is_some_and(|id| {
                    !t["merge_todo"].is_null() && py_str(t.get("merge_todo")) == id
                })
        })
        .collect();
    if tasks.is_empty() {
        return None;
    }
    let ids: BTreeSet<String> = tasks.iter().map(|t| py_str(t.get("id"))).collect();
    let mut tokens = Map::new();
    let mut sessions = BTreeSet::new();
    let mut messages = 0u64;
    for u in st.list(Collection::Usage) {
        if !text(u, "task").is_some_and(|t| ids.contains(t)) {
            continue;
        }
        messages += 1;
        if let Some(sess) = text(u, "session").filter(|x| !x.is_empty()) {
            sessions.insert(sess.to_string());
        }
        for k in TOKENS {
            let n = u[k].as_u64().unwrap_or(0);
            let e = tokens.entry(k).or_insert(json!(0));
            *e = json!(e.as_u64().unwrap_or(0) + n);
        }
    }
    // A session's spend can't be split by task, so only a session that worked on these tasks alone counts.
    let shared: BTreeSet<&str> = st
        .list(Collection::Usage)
        .iter()
        .filter(|u| !text(u, "task").is_some_and(|t| ids.contains(t)))
        .filter_map(|u| text(u, "session"))
        .collect();
    sessions.retain(|x| !shared.contains(x.as_str()));
    let spent: Vec<f64> = st
        .list(Collection::Spend)
        .iter()
        .filter(|r| {
            r["measured"] == true && text(r, "session").is_some_and(|x| sessions.contains(x))
        })
        .filter_map(|r| r["amount"].as_f64())
        .collect();
    let rewards: Vec<Value> = tasks
        .iter()
        .filter(|t| t["reward"].is_object())
        .map(|t| t["reward"].clone())
        .collect();
    Some(json!({
        "tasks": ids,
        "spend": (!spent.is_empty()).then(|| (spent.iter().sum::<f64>() * 100.0).round() / 100.0),
        "rewards": rewards,
        "tokens": if messages == 0 { Value::Null } else { Value::Object(tokens) },
        "messages": messages,
    }))
}

/// Adds `cost` to each approval card the store has cost or usage for.
pub(super) fn add_costs(st: &State, doc: &mut Value) {
    let Some(cards) = doc.get_mut("cards").and_then(Value::as_array_mut) else {
        return;
    };
    for c in cards.iter_mut().filter(|c| approval_card(c)) {
        if let Some(cost) = cost_of(st, c) {
            c["cost"] = cost;
        }
    }
}

fn short(n: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "a rounded display figure")]
    let f = n as f64;
    if n >= 1_000_000 {
        format!("{:.1}M", f / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", f / 1e3)
    } else {
        n.to_string()
    }
}

/// "Cost: $1.20 measured · reward 5 USDC · 12.3k tokens in, 800 out (task t1)", or nothing.
pub(super) fn cost_line(c: &Value) -> String {
    let cost = &c["cost"];
    if !cost.is_object() {
        return String::new();
    }
    let mut parts = Vec::new();
    if let Some(d) = cost["spend"].as_f64() {
        parts.push(format!("${d:.2} measured"));
    }
    for r in cost["rewards"].as_array().into_iter().flatten() {
        parts.push(format!(
            "reward {} {}",
            py_str(r.get("amount")),
            py_str(r.get("currency"))
        ));
    }
    if let Some(t) = cost["tokens"].as_object() {
        let n = |k: &str| t.get(k).and_then(Value::as_u64).unwrap_or(0);
        let mut tok = vec![
            format!("{} in", short(n("input"))),
            format!("{} out", short(n("output"))),
        ];
        if n("cache_read") > 0 {
            tok.push(format!("{} cache read", short(n("cache_read"))));
        }
        let w = n("cache_write_5m") + n("cache_write_1h");
        if w > 0 {
            tok.push(format!("{} cache write", short(w)));
        }
        parts.push(format!("tokens {}", tok.join(", ")));
    }
    if parts.is_empty() {
        parts.push("no spend or usage recorded".into());
    }
    let tasks: Vec<String> = cost["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| py_str(Some(t)))
        .collect();
    format!(
        "<div class=\"meta cost\">Cost and usage: {} ({} {})</div>",
        esc(&parts.join(" · ")),
        if tasks.len() == 1 { "task" } else { "tasks" },
        esc(&tasks.join(", "))
    )
}

/// The newest approvals the page recorded, newest first: who approved what, when, and how
/// they confirmed it. Failed Accepts are left out.
pub(super) fn trail(store: &Store) -> Vec<Value> {
    let mut rows = Vec::new();
    for (kind, label) in TRAIL {
        let f = EventFilter {
            kind_like: Some(kind),
            ..EventFilter::default()
        };
        let Ok(events) = store.events_tail(&f, Some(TRAIL_MAX)) else {
            continue;
        };
        for e in events {
            if e.kind != kind || !e.payload["error"].is_null() {
                continue;
            }
            let by = text(&e.payload, "by")
                .map(str::to_string)
                .or_else(|| e.actor.strip_prefix("user/").map(str::to_string))
                .unwrap_or_else(|| e.actor.clone());
            rows.push(json!({
                "id": e.id, "at": e.ts, "kind": kind, "label": label, "by": by,
                "what": e.key, "head": e.payload.get("head"), "todo": e.payload.get("todo"),
                "auth": e.payload.get("auth"),
            }));
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r["id"].as_i64().unwrap_or(0)));
    rows.truncate(TRAIL_MAX);
    rows
}

/// The "Who approved what" section, in the kit's audit-trail rows.
pub(super) fn trail_html(doc: &Value) -> String {
    let Some(rows) = doc["approvals"].as_array().filter(|r| !r.is_empty()) else {
        return String::new();
    };
    let mut h = format!(
        "<section><details class=\"uk-disclosure fold\" data-key=\"sec:approvals\"><summary>{}<h2>Who approved what <span class=\"count\">{}</span></h2></summary><ol class=\"uk-audit\">",
        status::CHEVRON,
        rows.len()
    );
    for r in rows {
        let mut what = s(r, "what").to_string();
        if let Some(head) = text(r, "head").filter(|x| x.len() >= 7) {
            let short: String = head.chars().take(7).collect();
            let _ = write!(what, " at {short}");
        }
        let via = text(r, "auth")
            .map(|a| format!("via {a}"))
            .unwrap_or_default();
        let _ = write!(
            h,
            "<li class=\"uk-audit__row\" data-decision=\"allow-once\">{at}<span class=\"uk-audit__who\">{by}</span><span class=\"uk-chip\" data-tone=\"done\">{label}</span><span class=\"uk-audit__what\" title=\"{what}\">{what}</span><span class=\"uk-audit__via\">{via}</span></li>",
            at = status::rel(s(r, "at"), false),
            by = esc(s(r, "by")),
            label = esc(s(r, "label")),
            what = esc(&what),
            via = esc(&via)
        );
    }
    h.push_str("</ol></details></section>");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with(tasks: Value, usage: Value, spend: Value) -> State {
        let mut st = State::default();
        for t in tasks.as_array().unwrap() {
            st.list_mut(Collection::Tasks).push(t.clone());
        }
        for u in usage.as_array().unwrap() {
            st.list_mut(Collection::Usage).push(u.clone());
        }
        for r in spend.as_array().unwrap() {
            st.list_mut(Collection::Spend).push(r.clone());
        }
        st
    }

    const URL: &str = "https://github.com/o/r/pull/7";

    #[test]
    fn a_card_shows_the_cost_and_usage_of_the_task_behind_its_pr() {
        let st = store_with(
            json!([{"id": "t1", "deliverable": {"repo": "o/r", "pr": URL, "head": "h"},
                    "reward": {"amount": "5", "currency": "USDC"}},
                   {"id": "t2", "deliverable": {"repo": "o/r", "pr": "https://github.com/o/r/pull/8"}}]),
            json!([{"msg_id": "m1", "task": "t1", "session": "s1", "input": 1200, "output": 300,
                    "cache_read": 0, "cache_write_5m": 0, "cache_write_1h": 0},
                   {"msg_id": "m2", "task": "t1", "session": "s1", "input": 800, "output": 200,
                    "cache_read": 5000, "cache_write_5m": 10, "cache_write_1h": 0},
                   {"msg_id": "m3", "task": "t2", "session": "s2", "input": 9, "output": 9}]),
            json!([{"domain": "api", "amount": 1.25, "measured": true, "session": "s1", "when": "x"},
                   {"domain": "api", "amount": 9.0, "measured": true, "session": "s2", "when": "x"},
                   {"domain": "api", "amount": 3, "what": "estimate", "when": "x"}]),
        );
        let card = json!({"kind": "merge", "todo": 4, "merge": {"url": URL, "head": "h"}});
        let cost = cost_of(&st, &card).unwrap();
        assert_eq!(cost["tasks"], json!(["t1"]));
        assert_eq!(cost["spend"], json!(1.25));
        assert_eq!(cost["tokens"]["input"], 2000);
        assert_eq!(cost["tokens"]["output"], 500);
        assert_eq!(cost["tokens"]["cache_read"], 5000);
        assert_eq!(cost["messages"], 2);
        let line = cost_line(&json!({"cost": cost}));
        assert!(line.contains("$1.25 measured"), "{line}");
        assert!(line.contains("reward 5 USDC"), "{line}");
        assert!(
            line.contains("tokens 2.0k in, 500 out, 5.0k cache read, 10 cache write"),
            "{line}"
        );
        assert!(line.contains("(task t1)"), "{line}");
    }

    #[test]
    fn a_session_shared_with_another_task_adds_no_spend() {
        let st = store_with(
            json!([{"id": "t1", "deliverable": {"pr": URL}}, {"id": "t2"}]),
            json!([{"task": "t1", "session": "s1", "input": 10, "output": 1},
                   {"task": "t2", "session": "s1", "input": 10, "output": 1}]),
            json!([{"amount": 4.0, "measured": true, "session": "s1"}]),
        );
        let cost = cost_of(&st, &json!({"kind": "merge", "merge": {"url": URL}})).unwrap();
        assert!(cost["spend"].is_null(), "{cost}");
        assert_eq!(cost["tokens"]["input"], 10);
    }

    #[test]
    fn a_merge_card_a_task_filed_finds_it_by_its_todo() {
        let st = store_with(json!([{"id": "t9", "merge_todo": 4}]), json!([]), json!([]));
        let card = json!({"kind": "merge", "todo": "4", "merge": {"url": URL}});
        let cost = cost_of(&st, &card).unwrap();
        assert_eq!(cost["tasks"], json!(["t9"]));
        assert!(cost["spend"].is_null() && cost["tokens"].is_null());
        assert!(cost_line(&json!({"cost": cost})).contains("no spend or usage recorded"));
    }

    #[test]
    fn a_card_with_no_task_behind_it_shows_no_cost() {
        let st = store_with(json!([{"id": "t1", "merge_todo": 5}]), json!([]), json!([]));
        let mut doc = json!({"cards": [
            {"kind": "merge", "todo": 4, "merge": {"url": URL}},
            {"kind": "decision", "subject": "decision:5"}]});
        add_costs(&st, &mut doc);
        assert!(doc["cards"][0].get("cost").is_none());
        assert!(doc["cards"][1].get("cost").is_none());
        assert_eq!(cost_line(&doc["cards"][0]), "");
    }

    #[test]
    fn the_trail_lists_who_approved_what_newest_first() {
        let doc = json!({"approvals": [
            {"id": 9, "at": "2026-12-16T10:00:00+00:00", "label": "Approved", "by": "ana",
             "what": URL, "head": "abcdef1234", "auth": "passkey+stepup"},
            {"id": 3, "at": "2026-12-16T09:00:00+00:00", "label": "Accepted", "by": "bo",
             "what": "o/r:rfc-5:docs/rfc/RFC-5.md", "auth": "passkey+window"}]});
        let h = trail_html(&doc);
        assert!(
            h.contains("Who approved what <span class=\"count\">2</span>"),
            "{h}"
        );
        assert!(h.contains("<ol class=\"uk-audit\">"), "{h}");
        let ana = h.find("ana").unwrap();
        let bo = h.find(">bo<").unwrap();
        assert!(ana < bo, "{h}");
        assert!(
            h.contains(&format!("title=\"{URL} at abcdef1\">{URL} at abcdef1<")),
            "{h}"
        );
        let odd = json!({"approvals": [{"label": "Approved", "by": "x", "what": "w", "head": "ééééééé"}]});
        assert!(trail_html(&odd).contains("w at ééééééé"));
        assert!(h.contains("via passkey+stepup"), "{h}");
        assert_eq!(trail_html(&json!({"approvals": []})), "");
    }
}
