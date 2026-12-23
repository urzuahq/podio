//! When to notify: the new items on the person's "For you" list, and `podio notify`. podio never
//! sends anything; each entry names the skill (`notify.skill`) the caller runs to do it.

use std::collections::BTreeSet;

use podio_state::{Actor, Collection, State};
use serde_json::{json, Map, Value};

use super::common::{die, invalid, out, text, Res};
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
        .map_or_else(|| "urgent".into(), str::to_string)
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
