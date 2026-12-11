//! `podio task revise`: send a delivery under review back to its worker with the requester's
//! feedback. Only the Task Market provider has the verb.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::adapter::{Refusal, Verb};
use super::strategy::Provider;
use super::{followed, said, update, Failure};
use crate::records::common::out;
use crate::scope::Ctx;

const TEXT_MAX: usize = 4_000;
const ITEMS_MAX: usize = 50;
const ITEM_TEXT_MAX: usize = 1_000;
const EXPECTED_MAX: usize = 500;
const FILE_MAX: usize = 300;
const BYTES_MAX: usize = 32 * 1024;
const ITEM_KEYS: &[&str] = &[
    "id", "level", "text", "expected", "checkId", "file", "line", "endLine",
];

pub(super) struct Feedback {
    pub note: Option<String>,
    pub note_file: Option<String>,
    pub file: Option<String>,
    pub items: Vec<String>,
}

fn text_ok(what: &str, v: &str, max: usize) -> Result<(), String> {
    if v.is_empty() {
        return Err(format!("{what} is empty"));
    }
    if v != v.trim() {
        return Err(format!("{what} starts or ends with whitespace"));
    }
    if v.chars().count() > max {
        return Err(format!("{what} is over {max} characters"));
    }
    if v.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(format!(
            "{what} has a control character other than \\n or \\t"
        ));
    }
    Ok(())
}

fn id_ok(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= 40
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}

fn item_ok(n: usize, item: &Value) -> Result<(), String> {
    let at = format!("items[{n}]");
    let o = item.as_object().ok_or(format!("{at} is not an object"))?;
    if let Some(k) = o.keys().find(|k| !ITEM_KEYS.contains(&k.as_str())) {
        return Err(format!("{at} has an unknown key {k:?}"));
    }
    let str_of = |k: &str| o.get(k).and_then(Value::as_str);
    if !str_of("id").is_some_and(id_ok) {
        return Err(format!(
            "{at}.id must be a-z, 0-9, '.', '_' or '-', at most 40"
        ));
    }
    if !matches!(str_of("level"), Some("must" | "should")) {
        return Err(format!("{at}.level must be \"must\" or \"should\""));
    }
    text_ok(
        &format!("{at}.text"),
        str_of("text").ok_or(format!("{at}.text is missing"))?,
        ITEM_TEXT_MAX,
    )?;
    if let Some(e) = o.get("expected") {
        let e = e.as_str().ok_or(format!("{at}.expected is not a string"))?;
        if !e.is_empty() {
            text_ok(&format!("{at}.expected"), e, EXPECTED_MAX)?;
        }
    }
    if let Some(f) = o.get("file") {
        let f = f.as_str().ok_or(format!("{at}.file is not a string"))?;
        if f.is_empty()
            || f.chars().count() > FILE_MAX
            || f.starts_with(['/', '\\'])
            || f.split(['/', '\\']).any(|p| p == "..")
        {
            return Err(format!(
                "{at}.file must be a relative path with no .. of at most {FILE_MAX} characters"
            ));
        }
    }
    let line = |k: &str| match o.get(k) {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|n| *n >= 1)
            .map(Some)
            .ok_or(format!("{at}.{k} must be a whole number of at least 1")),
    };
    let (l, end) = (line("line")?, line("endLine")?);
    if l.is_some() && !o.contains_key("file") {
        return Err(format!("{at}.line needs file"));
    }
    if end.is_some() && l.is_none() {
        return Err(format!("{at}.endLine needs line"));
    }
    if l.zip(end).is_some_and(|(l, e)| e < l) {
        return Err(format!("{at}.endLine must be at least line"));
    }
    Ok(())
}

/// The feedback file as the market CLI reads it: `{text, items?}`, each item with an `id`, a
/// `level` of `must` or `should` and its `text`.
fn check_file(path: &str) -> Result<(), String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("can't read feedback file {path}: {e}"))?;
    let v: Value =
        serde_json::from_str(&raw).map_err(|e| format!("feedback file {path} isn't JSON: {e}"))?;
    let bad = |m: String| format!("feedback file {path}: {m}");
    let o = v
        .as_object()
        .ok_or_else(|| bad("must be an object {text, items?}".into()))?;
    if let Some(k) = o.keys().find(|k| *k != "text" && *k != "items") {
        return Err(bad(format!("unknown key {k:?}")));
    }
    text_ok(
        "text",
        o.get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("text is required".into()))?,
        TEXT_MAX,
    )
    .map_err(bad)?;
    if let Some(items) = o.get("items") {
        let items = items
            .as_array()
            .ok_or_else(|| bad("items must be a list".into()))?;
        if items.is_empty() || items.len() > ITEMS_MAX {
            return Err(bad(format!("items must hold 1 to {ITEMS_MAX} entries")));
        }
        let mut seen = std::collections::HashSet::new();
        for (n, item) in items.iter().enumerate() {
            item_ok(n, item).map_err(bad)?;
            if !seen.insert(item["id"].as_str().unwrap_or_default()) {
                return Err(bad(format!("item id {} is used twice", item["id"])));
            }
        }
    }
    if raw.len() > BYTES_MAX {
        return Err(bad(format!("over {BYTES_MAX} bytes")));
    }
    Ok(())
}

fn check(f: &Feedback) -> Result<(), String> {
    let given = [&f.note, &f.note_file, &f.file]
        .iter()
        .filter(|g| g.is_some())
        .count();
    if given != 1 {
        return Err("give exactly one of --note, --note-file or --feedback-file".into());
    }
    if f.file.is_some() && !f.items.is_empty() {
        return Err(
            "--item can't be combined with --feedback-file; put the items in the file".into(),
        );
    }
    if let Some(n) = &f.note {
        text_ok("--note", n, TEXT_MAX)?;
    }
    if let Some(p) = &f.note_file {
        let n = std::fs::read_to_string(Path::new(p))
            .map_err(|e| format!("can't read note file {p}: {e}"))?;
        text_ok("the note file's text", n.trim(), TEXT_MAX)?;
    }
    if let Some(p) = &f.file {
        check_file(p)?;
    }
    if f.items.len() > ITEMS_MAX {
        return Err(format!("at most {ITEMS_MAX} --item"));
    }
    for (n, i) in f.items.iter().enumerate() {
        text_ok(&format!("--item {}", n + 1), i, ITEM_TEXT_MAX)?;
    }
    Ok(())
}

pub(super) fn revise(id: &str, f: &Feedback, ctx: &Ctx) -> Result<(), Failure> {
    check(f)?;
    let (row, strategy, handle) = followed(id, ctx)?;
    let Some(provider @ Provider::TaskMarket(_)) = strategy.provider.as_ref() else {
        return Err(format!(
            "task {id} runs under {}, which isn't the taskmarket provider; only Task Market takes a revision request",
            strategy.name
        )
        .into());
    };
    let state = row["state"].as_str().unwrap_or_default();
    if !["running", "collected"].contains(&state) {
        return Err(format!(
            "task {id} is {state}; a revision is requested only of work that is in: run podio task status or collect first"
        )
        .into());
    }
    let paid = ["payout", "payout_ref"]
        .iter()
        .any(|k| !row[*k].is_null() && row[*k] != json!(""));
    if paid {
        return Err(format!("task {id} has a payout recorded; nothing is left to revise").into());
    }
    let by = crate::records::actor(ctx)?.to_string();
    let mut request = Map::new();
    request.insert("handle".into(), json!(handle));
    request.insert("note".into(), json!(f.note));
    request.insert("note_file".into(), json!(f.note_file));
    request.insert("feedback_file".into(), json!(f.file));
    request.insert("items".into(), json!(f.items));
    let reply = super::adapter::call(
        provider,
        Verb::Revise,
        &Value::Object(request),
        strategy.timeout,
    )
    .map_err(|r: Refusal| {
        said(
            "the market refused the revision request",
            &r,
            json!({"id": id, "handle": handle, "sent": false}),
        )
    })?;
    let at = podio_state::now();
    let record = json!({"by": by, "at": at, "market": reply["market"]});
    update(ctx, id, |r| {
        r.insert("revision_request".into(), record.clone());
    })?;
    out(
        &json!({"ok": true, "id": id, "handle": handle, "sent": true,
                "revision_request": record,
                "next": format!("podio task collect {id} shows the worker's next delivery")}),
    );
    Ok(())
}
