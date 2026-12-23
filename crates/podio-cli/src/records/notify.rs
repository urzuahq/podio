//! When to notify: the new items on the person's "For you" list, and `podio notify`. podio never
//! sends anything; each entry names the skill (`notify.skill`) the caller runs to do it.

use std::collections::BTreeSet;

use podio_state::{Actor, Collection, State};
use serde_json::{json, Map, Value};

use super::common::{die, invalid, out, text, Res};
use super::derive::todo_open;
use crate::machine::status;
use crate::messages::waiting::{for_user, open_decisions};
use crate::scope::Ctx;
use crate::settings;

const SUMMARY_OVER: usize = 3;

#[derive(clap::Args)]
pub(crate) struct Args {
    #[arg(long)]
    title: String,
    #[arg(long)]
    link: Option<String>,
    #[arg(long)]
    urgent: bool,
    message: String,
}

fn setting(meta: &Map<String, Value>, key: &str) -> Value {
    settings::resolve(key, None, meta)
        .map(|r| r.value)
        .unwrap_or(Value::Null)
}

pub(crate) fn level(meta: &Map<String, Value>) -> String {
    setting(meta, "notify.level")
        .as_str()
        .map_or_else(|| "default".into(), str::to_string)
}

fn passes(level: &str, urgent: bool) -> bool {
    match level {
        "never" => false,
        "urgent" => urgent,
        _ => true,
    }
}

fn entry(
    meta: &Map<String, Value>,
    urgent: bool,
    title: &str,
    message: &str,
    link: Option<&str>,
    key: Option<&str>,
) -> Value {
    let title = if urgent {
        format!("Urgent: {title}")
    } else {
        title.to_string()
    };
    json!({
        "skill": setting(meta, "notify.skill"),
        "urgency": if urgent { "urgent" } else { "normal" },
        "title": title,
        "message": message,
        "link": link,
        "key": key,
    })
}

struct Item {
    key: String,
    urgent: bool,
    title: &'static str,
    message: String,
}

/// The "For you" list the page and `waiting` show: open decisions and the person's open todos.
fn for_you(st: &State) -> Vec<Item> {
    let urgent = |v: &Value| v.get("urgent") == Some(&json!(true));
    let message = |v: &Value| text(v, "title").unwrap_or_default().to_string();
    let id = |v: &Value| {
        v.get("id")
            .map(|i| i.to_string().trim_matches('"').to_string())
    };
    let decisions = open_decisions(st).into_iter().filter_map(|d| {
        Some(Item {
            key: format!("d:{}", id(d)?),
            urgent: urgent(d),
            title: "Needs you",
            message: message(d),
        })
    });
    let todos = st
        .list(Collection::Todos)
        .iter()
        .filter(|t| for_user(t))
        .filter_map(|t| {
            Some(Item {
                key: format!("t:{}", id(t)?),
                urgent: urgent(t),
                title: "For you",
                message: message(t),
            })
        });
    decisions.chain(todos).collect()
}

/// The record of an entry the pull printed: what was said and when (the event's own time), never
/// the skill, the link or where it went.
pub(crate) fn emitted(entry: &Value) -> Value {
    json!({
        "key": entry.get("key"),
        "urgency": entry.get("urgency"),
        "title": entry.get("title"),
        "message": entry.get("message"),
    })
}

/// New items since the last call as notify entries. The first call with no `pushed` list only seeds
/// it. `pushed` is the list as last seen, whatever the level let through, so lowering the level
/// later doesn't announce old items. Delivery is at most once: the write commits before the caller runs the skill.
pub(crate) fn pending(st: &mut State, link: Option<&str>) -> Vec<Value> {
    let items = for_you(st);
    let seeded = st.meta.get("pushed").and_then(Value::as_array).cloned();
    let pushed: BTreeSet<String> = seeded
        .iter()
        .flatten()
        .filter_map(|k| k.as_str().map(str::to_string))
        .collect();
    let fresh: Vec<&Item> = items.iter().filter(|i| !pushed.contains(&i.key)).collect();
    let level = level(&st.meta);
    let sent: Vec<&Item> = if seeded.is_some() {
        fresh
            .iter()
            .copied()
            .filter(|i| passes(&level, i.urgent))
            .collect()
    } else {
        Vec::new()
    };
    let entries = if sent.len() > SUMMARY_OVER {
        let urgent = sent.iter().any(|i| i.urgent);
        vec![entry(
            &st.meta,
            urgent,
            "Needs you",
            &format!("{} new items need you", sent.len()),
            link,
            None,
        )]
    } else {
        sent.iter()
            .map(|i| entry(&st.meta, i.urgent, i.title, &i.message, link, Some(&i.key)))
            .collect()
    };
    let current: BTreeSet<String> = items.iter().map(|i| i.key.clone()).collect();
    if seeded.is_none() || current != pushed {
        st.meta.insert(
            "pushed".into(),
            json!(current.into_iter().collect::<Vec<_>>()),
        );
    }
    entries
}

/// How long items may keep arriving for the person with no notification before podio says so, and how
/// many it takes: one or two can be old news by the time anyone looks.
const SILENT_DAYS: i64 = 3;
const SILENT_ITEMS: usize = 5;
/// An item settled sooner than this may have come and gone between two pulls.
const PULL_GAP_S: i64 = 2 * 3600;

/// Whether an item that arrived at `came` waited on the person long enough for a pull to announce it.
fn waited(item: &Value, came: i64, now_s: i64) -> bool {
    let ended = ["answered_at", "closed_at", "done_at", "skipped_at"]
        .iter()
        .find_map(|k| text(item, k).filter(|t| !t.is_empty()));
    match ended {
        Some(t) => super::clock::parse(t).is_some_and(|t| t - came >= PULL_GAP_S),
        None => now_s - came >= PULL_GAP_S,
    }
}

/// Why the person hears of nothing although items keep arriving for them; None while a notification
/// went out lately, too little arrived to tell, or `notify.level` is `never`, which asks for silence.
pub(crate) fn silence(store: &podio_state::Store, st: &State, now_s: i64) -> Option<String> {
    if level(&st.meta) == "never" {
        return None;
    }
    let since = super::clock::iso(now_s - SILENT_DAYS * 86_400);
    let lately = |kind: &str| -> Vec<(Option<String>, i64)> {
        let recent = podio_state::EventFilter {
            since_ts: Some(&since),
            kind_like: Some(kind),
            ..Default::default()
        };
        store
            .events_tail(&recent, None)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|e| Some((e.key, super::clock::parse(&e.ts)?)))
            .collect()
    };
    if !lately("notify.emitted").is_empty() {
        return None;
    }
    let theirs = |kind: &str, coll: Collection| -> Vec<i64> {
        let items = st.list(coll);
        lately(kind)
            .into_iter()
            .filter(|(key, came)| {
                items
                    .iter()
                    .find(|i| {
                        i.get("id")
                            .map(|id| id.to_string().trim_matches('"').to_string())
                            == *key
                    })
                    // An open todo off the person's list is its domain's, or already approved.
                    .is_some_and(|i| (!todo_open(i) || for_user(i)) && waited(i, *came, now_s))
            })
            .map(|(_, came)| came)
            .collect()
    };
    let mut came = theirs("todo.add", Collection::Todos);
    came.extend(theirs("decision.add", Collection::Decisions));
    silent(
        &level(&st.meta),
        setting(&st.meta, "notify.skill").is_null(),
        &came,
        now_s,
    )
}

/// The same from what arrived in the last `SILENT_DAYS`, when nothing was sent.
fn silent(level: &str, no_skill: bool, came: &[i64], now_s: i64) -> Option<String> {
    // Items from the last day alone may only be waiting for the next pull.
    let old = came.iter().min().is_some_and(|t| now_s - t >= 86_400);
    if level == "never" || came.len() < SILENT_ITEMS || !old {
        return None;
    }
    let why = if no_skill {
        "notify.skill isn't set, so nothing says how to send one: podio config notify.skill=<skill>"
    } else if level == "urgent" {
        "notify.level is urgent and none of them was: podio config notify.level=default sends every new one"
    } else {
        "central's `podio pull` hasn't printed one: check that it runs, and that its notify: line isn't filtered out"
    };
    Some(format!(
        "{} items for you in {SILENT_DAYS} days and no notification: {why}",
        came.len()
    ))
}

/// The scope page's address, when a build has recorded it.
fn page_url(ctx: &Ctx) -> Option<String> {
    let dir = status::scope_dir(ctx.scope().ok()?).ok()?;
    status::page_state(&dir)
        .get("url")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
}

pub(super) fn run(a: Args, ctx: &Ctx) -> Res {
    let actor = super::actor(ctx)?;
    if !matches!(actor, Actor::Central) {
        return die(format!(
            "{actor} may not notify: only central notifies the person; tell central with podio send"
        ));
    }
    let meta = settings::scope_meta(ctx).map_err(|e| invalid(&e))?;
    let level = level(&meta);
    if !passes(&level, a.urgent) {
        let why = if level == "never" {
            "notify.level is never".to_string()
        } else {
            format!("notify.level is {level}, and this one isn't urgent")
        };
        out(&json!({"sent": false, "reason": why}));
        return Ok(());
    }
    let link = a.link.or_else(|| page_url(ctx));
    let e = entry(&meta, a.urgent, &a.title, &a.message, link.as_deref(), None);
    out(&json!({"notify": e}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_said_once_enough_arrived_and_names_its_cause() {
        let now = 1_000_000;
        let days: Vec<i64> = (0..5).map(|d| now - d * 40_000).collect();
        let why = |level: &str, no_skill: bool| silent(level, no_skill, &days, now).unwrap();
        assert!(why("urgent", false).contains("notify.level=default"));
        assert!(why("default", true).contains("notify.skill"));
        assert!(why("default", false).contains("podio pull"));
        assert!(silent("never", false, &days, now).is_none(), "asked for");
        assert!(
            silent("urgent", false, &days[..4], now).is_none(),
            "too few"
        );
        assert!(
            silent("urgent", false, &[now - 60; 9], now).is_none(),
            "too new"
        );
    }
}
