//! When to notify: the new items on the person's "For you" list, and `podio notify`. A scope has one
//! sender. With `notify_tool` set it is the page (web/notify.rs); else each entry names the skill
//! (`notify.skill`) the caller of `podio pull` runs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use podio_state::{Actor, Collection, State};
use serde_json::{json, Map, Value};
use sha2::{Digest as _, Sha256};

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

/// The person's own tool: a program that reads one notification as JSON on stdin and exits 0
/// once it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tool {
    path: PathBuf,
    hash: String,
}

impl Tool {
    /// The tool at `path` as it is now, and its bytes.
    fn at(path: &Path) -> Result<(Tool, Vec<u8>), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let tool = Tool {
            hash: format!("{:x}", Sha256::digest(&bytes)),
            path: path.to_path_buf(),
        };
        Ok((tool, bytes))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// As `notify_tool` stores it.
    fn setting(&self) -> String {
        format!("{} {}", self.hash, self.path.display())
    }

    /// The bytes the person turned on, while the file still holds them.
    fn approved(&self) -> Result<Vec<u8>, String> {
        let (now, bytes) = Tool::at(&self.path)?;
        if now.hash == self.hash {
            Ok(bytes)
        } else {
            Err(format!(
                "{} changed since you turned it on: turn it on again on the page, under More, Security settings",
                self.path.display()
            ))
        }
    }

    /// The page's own copy of the approved bytes, which is what it runs: the file itself could be
    /// swapped between the check and the run.
    pub(crate) fn copy(&self) -> Result<PathBuf, String> {
        use std::io::Write as _;
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
        let bytes = self.approved()?;
        let dir = crate::machine::config_dir()?.join("tools");
        let copy = dir.join(&self.hash);
        if Tool::at(&copy).is_ok_and(|(t, _)| t.hash == self.hash) {
            return Ok(copy);
        }
        let tmp = dir.join(format!("{}.{}", self.hash, std::process::id()));
        let made = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .and_then(|()| match std::fs::remove_file(&tmp) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            })
            .and_then(|()| {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o700)
                    .open(&tmp)
            })
            .and_then(|mut f| f.write_all(&bytes))
            .and_then(|()| std::fs::rename(&tmp, &copy));
        made.map_err(|e| format!("{}: {e}", copy.display()))?;
        Ok(copy)
    }
}

/// The tool the person turned on for the page to run; None while the caller of `podio pull`
/// sends notifications.
pub(crate) fn turned_on(scope: &str) -> Option<Tool> {
    let v = crate::machine::security::setting("notify_tool", Some(scope));
    let (hash, path) = crate::machine::security::approved(v.as_str()?)?;
    Some(Tool {
        path: path.to_path_buf(),
        hash: hash.to_string(),
    })
}

/// The `notify_tool` value that would turn on what `notify.tool` names, while it isn't the one in
/// use; the reason when there is no such program.
pub(crate) fn offered(meta: &Map<String, Value>, scope: &str) -> Option<Result<String, String>> {
    let named = setting(meta, "notify.tool");
    let named = named.as_str()?;
    let path = match named.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map(PathBuf::from)?.join(rest),
        None => PathBuf::from(named),
    };
    if !path.is_absolute() {
        return Some(Err(format!("notify.tool isn't an absolute path: {named}")));
    }
    match Tool::at(&path) {
        Err(e) => Some(Err(format!("notify.tool can't be read: {e}"))),
        Ok((t, _)) => (turned_on(scope).as_ref() != Some(&t)).then(|| Ok(t.setting())),
    }
}

/// What keeps the page from sending: a tool that waits on the person, or can't be read.
pub(crate) fn sender_trouble(meta: &Map<String, Value>, scope: &str) -> Option<String> {
    if let Some(Err(why)) = turned_on(scope).map(|t| t.approved()) {
        return Some(format!("notifications are held: {why}"));
    }
    if let Some(why) = stuck(meta, super::clock::now_secs()) {
        return Some(why);
    }
    match offered(meta, scope)? {
        Ok(_) => Some(
            "notify.tool waits for you: turn it on under More, Security settings, and the page sends your notifications with it"
                .into(),
        ),
        Err(why) => Some(why),
    }
}

/// How long new items gather before the page sends them.
pub(crate) fn gather(meta: &Map<String, Value>) -> i64 {
    match settings::duration(&setting(meta, "notify.gather"), false) {
        Some(settings::Span::Secs(s)) => i64::try_from(s).unwrap_or(120),
        _ => 120,
    }
}

const QUEUE: &str = "notify_queue";
/// More than this waiting means nothing is sending them.
const QUEUE_MAX: usize = 50;
/// A page that is up empties the queue within seconds.
const QUEUE_LATE_S: i64 = 5 * 60;

/// Takes what `podio notify` left for the page to send: the page does, or the next pull once the
/// tool is off.
pub(crate) fn take_queued(st: &mut State) -> Vec<Value> {
    let mut es = st
        .meta
        .shift_remove(QUEUE)
        .and_then(|q| q.as_array().cloned())
        .unwrap_or_default();
    for e in es.iter_mut().filter_map(Value::as_object_mut) {
        e.shift_remove("at");
    }
    es
}

/// Adds an entry for the page to send.
fn queue(st: &mut State, mut e: Value) -> Result<(), String> {
    e["at"] = json!(super::common::now());
    let q = st.meta.entry(QUEUE).or_insert_with(|| json!([]));
    if !q.is_array() {
        *q = json!([]);
    }
    let q = q.as_array_mut().expect("just made a list");
    if q.len() >= QUEUE_MAX {
        return Err(format!(
            "{QUEUE_MAX} notifications already wait for the page: check that its server runs"
        ));
    }
    q.push(e);
    Ok(())
}

/// What `podio notify` queued that the page should have sent by now.
fn stuck(meta: &Map<String, Value>, now_s: i64) -> Option<String> {
    let late = meta
        .get(QUEUE)?
        .as_array()?
        .iter()
        .filter_map(|e| super::clock::parse(text(e, "at")?))
        .filter(|at| now_s - at > QUEUE_LATE_S)
        .count();
    (late > 0).then(|| {
        format!("the page hasn't sent {late} notification(s) queued over 5 minutes ago: check that its server runs")
    })
}

pub(crate) fn has_queued(st: &State) -> bool {
    st.meta.contains_key(QUEUE)
}

/// The keys on the "For you" list not yet announced; None before the list was first seen.
pub(crate) fn unannounced(st: &State) -> Option<Vec<String>> {
    let pushed = st.meta.get("pushed")?.as_array()?;
    Some(
        for_you(st)
            .into_iter()
            .map(|i| i.key)
            .filter(|k| !pushed.iter().any(|p| p == k))
            .collect(),
    )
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
    let message = |v: &Value| crate::outside::one_line(text(v, "title").unwrap_or_default(), 200);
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
/// later doesn't announce old items. The write commits before anything is sent, so two senders never
/// announce the same item.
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
    let sent = lately("notify.emitted");
    if let Some((why, at)) = failure(store, &since) {
        if sent.iter().all(|(_, t)| *t <= at) {
            return Some(format!("the last notification wasn't sent: {why}"));
        }
    }
    if !sent.is_empty() {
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
        if turned_on(store.scope()).is_some() {
            Sender::Page
        } else if setting(&st.meta, "notify.skill").is_null() {
            Sender::Nobody
        } else {
            Sender::Pull
        },
        &came,
        now_s,
    )
}

/// Why the page's last failed notification failed, and when.
fn failure(store: &podio_state::Store, since: &str) -> Option<(String, i64)> {
    let failed = podio_state::EventFilter {
        since_ts: Some(since),
        kind_like: Some("notify.failed"),
        ..Default::default()
    };
    let e = store.events_tail(&failed, Some(1)).ok()?.pop()?;
    Some((
        text(&e.payload, "error").unwrap_or("no reason").to_string(),
        super::clock::parse(&e.ts)?,
    ))
}

#[derive(Clone, Copy)]
enum Sender {
    Page,
    Pull,
    Nobody,
}

/// The same from what arrived in the last `SILENT_DAYS`, when nothing was sent.
fn silent(level: &str, sender: Sender, came: &[i64], now_s: i64) -> Option<String> {
    // Items from the last day alone may only be waiting for the next pull.
    let old = came.iter().min().is_some_and(|t| now_s - t >= 86_400);
    if level == "never" || came.len() < SILENT_ITEMS || !old {
        return None;
    }
    let why = match sender {
        Sender::Nobody => "notify.skill isn't set, so nothing says how to send one: podio config notify.skill=<skill>",
        _ if level == "urgent" => "notify.level is urgent and none of them was: podio config notify.level=default sends every new one",
        Sender::Page => "the page sends them and hasn't: check that its server runs",
        Sender::Pull => "central's `podio pull` hasn't printed one: check that it runs, and that its notify: line isn't filtered out",
    };
    Some(format!(
        "{} items for you in {SILENT_DAYS} days and no notification: {why}",
        came.len()
    ))
}

/// The scope page's address, when a build has recorded it.
pub(crate) fn page_url(ctx: &Ctx) -> Option<String> {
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
    if let Some(tool) = turned_on(ctx.scope().or_else(die)?) {
        super::write(ctx, |st, _| queue(st, e).or_else(die))?;
        let mut said = json!({"queued": true, "sender": "page"});
        if let Err(why) = tool.approved() {
            said["held"] = json!(why);
        }
        out(&said);
        return Ok(());
    }
    out(&json!({"notify": e}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_nobody_empties_is_said_and_bounded() {
        let mut st = State::default();
        queue(&mut st, json!({"title": "T"})).unwrap();
        let now = super::super::clock::now_secs();
        assert!(stuck(&st.meta, now).is_none(), "just queued");
        assert!(stuck(&st.meta, now + 600).unwrap().contains("server"));
        for _ in 1..QUEUE_MAX {
            queue(&mut st, json!({"title": "T"})).unwrap();
        }
        assert!(queue(&mut st, json!({})).is_err());
        let es = take_queued(&mut st);
        assert_eq!(es.len(), QUEUE_MAX);
        assert_eq!(es[0], json!({"title": "T"}));
        assert!(stuck(&st.meta, now + 600).is_none());
    }

    #[test]
    fn silence_is_said_once_enough_arrived_and_names_its_cause() {
        let now = 1_000_000;
        let days: Vec<i64> = (0..5).map(|d| now - d * 40_000).collect();
        let why = |level: &str, by: Sender| silent(level, by, &days, now).unwrap();
        assert!(why("urgent", Sender::Pull).contains("notify.level=default"));
        assert!(why("default", Sender::Nobody).contains("notify.skill"));
        assert!(why("default", Sender::Pull).contains("podio pull"));
        assert!(why("default", Sender::Page).contains("server"));
        assert!(
            silent("never", Sender::Pull, &days, now).is_none(),
            "asked for"
        );
        assert!(
            silent("urgent", Sender::Pull, &days[..4], now).is_none(),
            "too few"
        );
        assert!(
            silent("urgent", Sender::Pull, &[now - 60; 9], now).is_none(),
            "too new"
        );
    }
}
