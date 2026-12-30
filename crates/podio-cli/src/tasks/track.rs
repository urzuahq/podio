//! `podio task records`: track records per strategy, outside worker and reviewer (RFC-6 section 5),
//! computed from the scope's task table and its `task.*` events so they can't drift from them.

use std::collections::{BTreeMap, BTreeSet};

use podio_state::{Collection, Event};
use serde_json::{json, Map, Value};

use crate::records::clock;
use crate::settings::{self, Span};

pub(super) struct Filter {
    pub strategy: Option<String>,
    pub worker: Option<String>,
    pub since: Option<i64>,
}

/// A `--since` value: a duration back from `now` (`7d`, `36h`, whole seconds) or a date or RFC 3339 time.
pub(super) fn since(text: &str, now: i64) -> Result<i64, String> {
    if let Some(Span::Secs(s)) = settings::duration(&Value::String(text.into()), false) {
        return i64::try_from(s)
            .map(|s| now - s)
            .map_err(|_| format!("--since {text:?}: too long a duration"));
    }
    clock::parse(text).ok_or_else(|| {
        format!("--since {text:?}: a duration such as 7d, 12h or 90m, or a date or RFC 3339 time")
    })
}

const KINDS: &[&str] = &["task.add", "task.update", "task.remove", "task.refused"];

pub(super) fn load(store: &podio_state::Store) -> Result<(Vec<Value>, Vec<Event>), String> {
    let rows = store.list(Collection::Tasks).map_err(|e| e.to_string())?;
    let mut events = Vec::new();
    for kind in KINDS {
        events.extend(store.events(Some(kind), 0).map_err(|e| e.to_string())?);
    }
    events.sort_by_key(|e| e.id);
    Ok((rows, events))
}

#[derive(PartialEq)]
enum Ended {
    Expired,
    Cancelled,
}

/// One try at one task: the last document it had, and what happened along the way.
struct Attempt {
    doc: Value,
    submitted: bool,
    accepted: bool,
    accepted_at: Option<i64>,
    ended: Option<Ended>,
    refusals: Vec<String>,
    last: Option<(i64, String)>,
}

impl Attempt {
    fn new(doc: Value, ts: Option<&str>) -> Attempt {
        let mut a = Attempt {
            doc: Value::Null,
            submitted: false,
            accepted: false,
            accepted_at: None,
            ended: None,
            refusals: Vec::new(),
            last: None,
        };
        a.observe(doc, ts);
        a
    }

    fn touch(&mut self, ts: &str) {
        if let Some(at) = clock::parse(ts) {
            if self.last.as_ref().is_none_or(|(l, _)| at >= *l) {
                self.last = Some((at, ts.to_string()));
            }
        }
    }

    fn observe(&mut self, doc: Value, ts: Option<&str>) {
        let market = doc["market"]["state"].as_str().unwrap_or_default();
        let state = doc["state"].as_str().unwrap_or_default();
        let at = ts
            .and_then(clock::parse)
            .or_else(|| doc["market"]["checked"].as_str().and_then(clock::parse));
        self.submitted |= matches!(market, "submitted" | "accepted")
            || matches!(state, "collected" | "verified")
            || doc["candidates"].as_array().is_some_and(|c| !c.is_empty());
        if !self.accepted && (market == "accepted" || state == "verified") {
            self.accepted = true;
            self.accepted_at = at;
        }
        if self.ended.is_none() {
            if market == "expired" {
                self.ended = Some(Ended::Expired);
            } else if state == "cancelled" || market == "cancelled" {
                self.ended = Some(Ended::Cancelled);
            }
        }
        if let Some(ts) = ts {
            self.touch(ts);
        } else if let Some(u) = doc["updated"].as_str() {
            self.touch(u);
        }
        self.doc = doc;
    }

    fn paid(&self) -> bool {
        self.accepted
            && self.doc["payout_ref"]
                .as_str()
                .is_some_and(|r| !r.is_empty())
    }

    fn reward_units(&self) -> u128 {
        match &self.doc["market"]["reward"] {
            Value::String(s) => s.parse().unwrap_or(0),
            Value::Number(n) => n.as_u64().map_or(0, u128::from),
            _ => 0,
        }
    }

    fn workers(&self) -> BTreeSet<(String, bool)> {
        let mut seen: BTreeMap<String, bool> = BTreeMap::new();
        for c in self.doc["candidates"].as_array().into_iter().flatten() {
            if let Some(w) = c["worker"].as_str().filter(|w| !w.is_empty()) {
                *seen.entry(worker_key(w)).or_default() |= c["winner"] == json!(true);
            }
        }
        seen.into_iter().collect()
    }
}

fn worker_key(w: &str) -> String {
    if w.starts_with("0x") {
        w.to_ascii_lowercase()
    } else {
        w.to_string()
    }
}

fn apply(doc: &mut Value, change: &Value) {
    let Some(o) = doc.as_object_mut() else { return };
    for (k, v) in change["set"].as_object().into_iter().flatten() {
        o.insert(k.clone(), v.clone());
    }
    for k in change["unset"].as_array().into_iter().flatten() {
        if let Some(k) = k.as_str() {
            o.remove(k);
        }
    }
}

/// Every attempt of every task. An attempt is a task row's life at one `attempt` number: a task
/// document is replaced in place when it is dispatched again, so the event log keeps the earlier
/// ones; a task with no events (an imported store) is its row alone.
fn attempts(rows: &[Value], events: &[Event]) -> Vec<Attempt> {
    let mut by_task: BTreeMap<&str, Vec<&Event>> = BTreeMap::new();
    for e in events {
        if let Some(k) = e.key.as_deref() {
            by_task.entry(k).or_default().push(e);
        }
    }
    let row_of: BTreeMap<&str, &Value> = rows
        .iter()
        .filter_map(|r| Some((r["id"].as_str()?, r)))
        .collect();
    let ids: BTreeSet<&str> = by_task.keys().chain(row_of.keys()).copied().collect();
    let mut all = Vec::new();
    for id in ids {
        let mut done: Vec<Attempt> = Vec::new();
        let mut cur: Option<Attempt> = None;
        for e in by_task.get(id).into_iter().flatten() {
            match e.kind.as_str() {
                "task.add" => {
                    done.extend(cur.take());
                    cur = Some(Attempt::new(e.payload.clone(), Some(&e.ts)));
                }
                "task.update" => {
                    let Some(c) = cur.as_mut() else { continue };
                    let mut doc = c.doc.clone();
                    apply(&mut doc, &e.payload);
                    if doc["attempt"] == c.doc["attempt"] {
                        c.observe(doc, Some(&e.ts));
                    } else {
                        done.extend(cur.take());
                        cur = Some(Attempt::new(doc, Some(&e.ts)));
                    }
                }
                "task.remove" => done.extend(cur.take()),
                "task.refused" => {
                    let reason = e.payload["reason"].as_str().unwrap_or("unspecified");
                    let of = |a: &Attempt| {
                        e.payload
                            .get("attempt")
                            .is_none_or(|n| *n == a.doc["attempt"])
                    };
                    if let Some(a) = cur.as_mut().or(done.last_mut()).filter(|a| of(a)) {
                        a.refusals.push(reason.to_string());
                        a.touch(&e.ts);
                    }
                }
                _ => {}
            }
        }
        if let Some(row) = row_of.get(id) {
            match cur.as_mut() {
                Some(c) if c.doc["attempt"] == row["attempt"] => c.observe((*row).clone(), None),
                _ => {
                    done.extend(cur.take());
                    cur = Some(Attempt::new((*row).clone(), None));
                }
            }
        }
        done.extend(cur);
        all.extend(done);
    }
    // Only a price held while podio posted it, or released since: no market had it.
    all.retain(|a| !a.doc["reservation"].is_object() && !a.doc["released"].is_object());
    all
}

#[derive(Default)]
struct Tally {
    dispatched: u64,
    submitted: u64,
    accepted: u64,
    refused: BTreeMap<String, u64>,
    expired: u64,
    cancelled: u64,
    paid: u64,
    paid_units: u128,
    to_accept: Vec<i64>,
    last: Option<(i64, String)>,
}

impl Tally {
    /// `credited` is whether the attempt's outcome is this party's: the strategy and the reviewer
    /// own it, a worker only when they won it.
    fn add(&mut self, a: &Attempt, submitted: bool, credited: bool) {
        self.dispatched += 1;
        self.submitted += u64::from(submitted);
        self.expired += u64::from(a.ended == Some(Ended::Expired));
        self.cancelled += u64::from(a.ended == Some(Ended::Cancelled));
        for r in &a.refusals {
            *self.refused.entry(r.clone()).or_default() += 1;
        }
        if credited && a.accepted {
            self.accepted += 1;
            let from = a.doc["dispatched_at"].as_str().and_then(clock::parse);
            if let (Some(from), Some(to)) = (from, a.accepted_at) {
                self.to_accept.push((to - from).max(0));
            }
            if a.paid() {
                self.paid += 1;
                self.paid_units += a.reward_units();
            }
        }
        if let Some(l) = &a.last {
            if self.last.as_ref().is_none_or(|(t, _)| l.0 >= *t) {
                self.last = Some(l.clone());
            }
        }
    }

    fn json(&self) -> Value {
        let mut t = self.to_accept.clone();
        t.sort_unstable();
        let median = match t.len() {
            0 => Value::Null,
            n if n % 2 == 1 => json!(t[n / 2]),
            n => json!(i64::midpoint(t[n / 2 - 1], t[n / 2])),
        };
        json!({
            "dispatched": self.dispatched,
            "submitted": self.submitted,
            "accepted": self.accepted,
            "refused": {"total": self.refused.values().sum::<u64>(), "by_reason": self.refused},
            "expired": self.expired,
            "cancelled": self.cancelled,
            "paid": {"tasks": self.paid, "reward_units": self.paid_units.to_string()},
            "median_secs_to_accepted": median,
            "last_seen": self.last.as_ref().map(|(_, s)| s),
        })
    }
}

fn section(m: BTreeMap<String, Tally>) -> Value {
    Value::Object(m.into_iter().map(|(k, t)| (k, t.json())).collect())
}

pub(super) fn report(rows: &[Value], events: &[Event], filter: &Filter) -> Value {
    let mut strategies: BTreeMap<String, Tally> = BTreeMap::new();
    let mut workers: BTreeMap<String, Tally> = BTreeMap::new();
    let mut reviewers: BTreeMap<String, Tally> = BTreeMap::new();
    let want = filter.worker.as_deref().map(worker_key);
    let mut counted = 0u64;
    for a in attempts(rows, events) {
        let strategy = a.doc["executor"].as_str().unwrap_or_default();
        if filter.strategy.as_deref().is_some_and(|s| s != strategy) {
            continue;
        }
        let parties = a.workers();
        if want
            .as_ref()
            .is_some_and(|w| !parties.iter().any(|(p, _)| p == w))
        {
            continue;
        }
        if let Some(since) = filter.since {
            let at = a.doc["dispatched_at"].as_str().and_then(clock::parse);
            if at.is_none_or(|at| at < since) {
                continue;
            }
        }
        counted += 1;
        strategies
            .entry(strategy.to_string())
            .or_default()
            .add(&a, a.submitted, true);
        for (w, won) in parties {
            if want.as_ref().is_some_and(|x| *x != w) {
                continue;
            }
            workers.entry(w).or_default().add(&a, true, won);
        }
        if let Some(r) = a.doc["reviewer"].as_str().filter(|r| !r.is_empty()) {
            reviewers
                .entry(worker_key(r))
                .or_default()
                .add(&a, a.submitted, true);
        }
    }
    let mut o = Map::new();
    o.insert("attempts".into(), json!(counted));
    let reserved: Vec<&Value> = rows
        .iter()
        .filter(|r| r["reservation"].is_object())
        .map(|r| &r["id"])
        .collect();
    o.insert("reserved".into(), json!(reserved));
    o.insert("strategies".into(), section(strategies));
    o.insert("workers".into(), section(workers));
    o.insert("reviewers".into(), section(reviewers));
    Value::Object(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, strategy: &str, at: &str, extra: Value) -> Value {
        let mut r = json!({
            "id": id, "attempt": 1, "domain": "d", "executor": strategy, "state": "dispatched",
            "dispatched_at": at, "updated": at, "market": {"state": "open"},
        });
        for (k, v) in extra.as_object().unwrap() {
            r[k] = v.clone();
        }
        r
    }

    fn event(id: i64, ts: &str, kind: &str, key: &str, payload: Value) -> Event {
        Event {
            id,
            ts: ts.into(),
            actor: "central".into(),
            kind: kind.into(),
            key: Some(key.into()),
            payload,
        }
    }

    fn none() -> Filter {
        Filter {
            strategy: None,
            worker: None,
            since: None,
        }
    }

    #[test]
    fn a_redispatch_is_a_second_attempt_and_acceptance_time_is_the_event_time() {
        let t0 = "2026-12-01T00:00:00+00:00";
        let first = row("t1", "market", t0, json!({}));
        let mut later = first.clone();
        later["attempt"] = json!(2);
        later["dispatched_at"] = json!("2026-12-02T00:00:00+00:00");
        later["market"] = json!({"state": "accepted", "reward": "5000000"});
        later["payout_ref"] = json!("0xabc");
        let events = [
            event(1, t0, "task.add", "t1", first),
            event(
                2,
                "2026-12-01T06:00:00+00:00",
                "task.update",
                "t1",
                json!({"set": {"market": {"state": "expired"}, "state": "failed"}}),
            ),
            event(
                3,
                "2026-12-02T00:00:00+00:00",
                "task.update",
                "t1",
                json!({"set": {"attempt": 2, "dispatched_at": "2026-12-02T00:00:00+00:00",
                    "state": "dispatched", "market": {"state": "open"}}}),
            ),
            event(
                4,
                "2026-12-02T01:00:00+00:00",
                "task.update",
                "t1",
                json!({"set": {"market": {"state": "accepted", "reward": "5000000"},
                    "payout_ref": "0xabc"}}),
            ),
            event(
                5,
                "2026-12-03T00:00:00+00:00",
                "task.update",
                "t1",
                json!({"set": {"updated": "2026-12-03T00:00:00+00:00"}}),
            ),
        ];
        let r = report(&[later], &events, &none());
        assert_eq!(r["attempts"], 2);
        let s = &r["strategies"]["market"];
        assert_eq!(s["dispatched"], 2);
        assert_eq!(s["expired"], 1);
        assert_eq!(s["accepted"], 1);
        assert_eq!(s["paid"], json!({"tasks": 1, "reward_units": "5000000"}));
        assert_eq!(s["median_secs_to_accepted"], 3600);
        assert_eq!(s["last_seen"], "2026-12-03T00:00:00+00:00");
    }

    #[test]
    fn the_median_of_an_even_count_is_the_mean_of_the_middle_two() {
        let mut rows = Vec::new();
        for (i, secs) in [60, 120, 600, 960].iter().enumerate() {
            let hours = secs / 3600;
            let mins = secs % 3600 / 60;
            let mut r = row(
                &format!("t{i}"),
                "market",
                "2026-12-01T00:00:00+00:00",
                json!({"market": {"state": "accepted", "checked": format!("2026-12-01T{hours:02}:{mins:02}:00+00:00")}}),
            );
            r["state"] = json!("running");
            rows.push(r);
        }
        let r = report(&rows, &[], &none());
        assert_eq!(r["strategies"]["market"]["median_secs_to_accepted"], 360);
    }

    #[test]
    fn a_task_with_no_events_is_its_row_and_an_unknown_kind_is_ignored() {
        let rows = [row("t1", "market", "2026-12-01T00:00:00+00:00", json!({}))];
        let events = [event(
            1,
            "2026-12-01T00:00:00+00:00",
            "task.other",
            "t1",
            json!({}),
        )];
        let r = report(&rows, &events, &none());
        assert_eq!(r["strategies"]["market"]["dispatched"], 1);
        assert_eq!(r["strategies"]["market"]["refused"]["total"], 0);
    }

    #[test]
    fn since_reads_the_repos_durations_and_dates() {
        assert_eq!(since("7d", 1_000_000).unwrap(), 1_000_000 - 604_800);
        assert_eq!(since("90m", 10_000).unwrap(), 10_000 - 5_400);
        assert_eq!(since("2026-12-01", 0).unwrap(), 1_796_083_200);
        assert!(since("last week", 0).is_err());
        assert!(since("0d", 0).is_err());
    }
}
