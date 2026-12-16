use std::sync::LazyLock;

use podio_state::Collection;
use regex::Regex;
use serde_json::{json, Map, Value};

use super::common::{claim, die, domain_of, find, guard_owner, now, obj, out, py_str, text, Res};
use super::derive::todo_open;
use super::github::{approval_checks, gh, glob, merge_page, merge_repo, parse_merge, Probe};
use crate::scope::Ctx;

const RED: [&str; 5] = [
    "FAILURE",
    "ERROR",
    "TIMED_OUT",
    "CANCELLED",
    "ACTION_REQUIRED",
];
const PENDING: [&str; 5] = ["PENDING", "QUEUED", "IN_PROGRESS", "EXPECTED", ""];

static SHA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{7,40}$").expect("pattern compiles"));

#[derive(clap::Args)]
pub(crate) struct Args {
    /// <pr url>@<head sha>
    #[arg(value_name = "URL@SHA")]
    target: String,
    #[arg(long)]
    why: Option<String>,
    /// central only: the owning domain.
    #[arg(long)]
    domain: Option<String>,
    /// A check (name or glob) the person's approval clears, for a repo whose config doesn't list
    /// it in `page.merge_approval_checks`. Repeatable.
    #[arg(long = "approval-clears", value_name = "CHECK")]
    approval_clears: Vec<String>,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    text(v, k).unwrap_or("")
}

pub(crate) fn check_state(c: &Value) -> String {
    ["conclusion", "state", "status"]
        .iter()
        .find_map(|k| text(c, k).filter(|x| !x.is_empty()))
        .unwrap_or("")
        .to_uppercase()
}

pub(crate) fn check_name(c: &Value) -> String {
    ["name", "context"]
        .iter()
        .find_map(|k| text(c, k).filter(|x| !x.is_empty()))
        .unwrap_or("?")
        .to_string()
}

/// Whether the person's approval clears `c`: its name, or `workflow / name`, matches one of
/// `patterns`.
pub(crate) fn clears_on_approval(patterns: &[String], c: &Value) -> bool {
    let name = check_name(c);
    let full = text(c, "workflowName")
        .filter(|w| !w.is_empty())
        .map(|w| format!("{w} / {name}"));
    patterns
        .iter()
        .any(|p| glob(p, &name) || full.as_deref().is_some_and(|f| glob(p, f)))
}

/// One check per workflow and job: a newer run supersedes older ones.
pub(crate) fn latest_checks(rollup: Option<&Value>) -> Vec<&Value> {
    let mut latest: Vec<((String, String), String, &Value)> = vec![];
    for c in rollup.and_then(Value::as_array).into_iter().flatten() {
        let name = [text(c, "name"), text(c, "context")]
            .into_iter()
            .flatten()
            .find(|x| !x.is_empty())
            .unwrap_or("");
        let key = (s(c, "workflowName").to_string(), name.to_string());
        let mut when = [text(c, "startedAt"), text(c, "createdAt")]
            .into_iter()
            .flatten()
            .find(|x| !x.is_empty())
            .unwrap_or("")
            .to_string();
        if matches!(
            s(c, "status").to_uppercase().as_str(),
            "QUEUED" | "PENDING" | "WAITING" | "REQUESTED"
        ) || when.starts_with("0001")
        {
            when = "9999".into();
        }
        match latest.iter_mut().find(|(k, _, _)| *k == key) {
            Some(e) if when >= e.1 => {
                e.1 = when;
                e.2 = c;
            }
            Some(_) => {}
            None => latest.push((key, when, c)),
        }
    }
    latest.into_iter().map(|(_, _, c)| c).collect()
}

fn short(x: &str) -> String {
    x.chars().take(7).collect()
}

pub(super) fn run(a: Args, ctx: &Ctx) -> Res {
    let actor = super::actor(ctx)?;
    let (url, sha) = a.target.rsplit_once('@').unwrap_or(("", &a.target));
    if url.is_empty() || !SHA.is_match(sha) {
        return die("ready needs <pr url>@<head sha>");
    }
    let target = format!("{url}@{}", "0".repeat(40));
    let page = merge_repo(&target).map(|r| {
        let page = merge_page(&r);
        (r, page)
    });
    let probe = match &page {
        Some((r, p)) => Probe::known(r.clone(), p.as_ref().err().cloned()),
        None => Probe::default(),
    };
    parse_merge(&target, &probe)?;
    let mut clears = match &page {
        Some((_, Ok(p))) => approval_checks(p),
        _ => Vec::new(),
    };
    clears.extend(a.approval_clears.iter().cloned());
    let (ok, so, se) = gh(&[
        "pr",
        "view",
        url,
        "--json",
        "url,state,headRefOid,title,isDraft,mergeable,statusCheckRollup,number",
    ]);
    let pr = if ok {
        serde_json::from_str::<Value>(&so)
            .ok()
            .filter(|v| super::common::is_set(Some(v)))
    } else {
        None
    };
    let Some(pr) = pr else {
        let why = if se.is_empty() {
            "no JSON from gh"
        } else {
            &se
        };
        return die(format!("gh pr view failed: {why}"));
    };
    let head = s(&pr, "headRefOid").to_string();
    if s(&pr, "state") != "OPEN" {
        return die(format!(
            "the PR is {}, not open",
            py_str(pr.get("state")).to_lowercase()
        ));
    }
    if !head.starts_with(sha) {
        return die(format!(
            "head moved: the PR is at {}, not {}",
            short(&head),
            short(sha)
        ));
    }
    if super::common::is_set(pr.get("isDraft")) {
        return die("the PR is a draft");
    }
    if s(&pr, "mergeable") == "CONFLICTING" {
        return die("the PR has conflicts");
    }
    let checks = latest_checks(pr.get("statusCheckRollup"));
    let (cleared, blocking): (Vec<&Value>, Vec<&Value>) = checks
        .iter()
        .copied()
        .filter(|c| RED.contains(&check_state(c).as_str()))
        .partition(|c| clears_on_approval(&clears, c));
    if !blocking.is_empty() {
        let names: Vec<String> = blocking.iter().map(|c| check_name(c)).collect();
        return die(format!("checks are red: {}", names.join(", ")));
    }
    let cleared: Vec<String> = cleared.iter().map(|c| check_name(c)).collect();
    let pending: Vec<String> = checks
        .iter()
        .filter(|c| PENDING.contains(&check_state(c).as_str()))
        .map(|c| check_name(c))
        .collect();
    let dom = domain_of(&actor).map(str::to_string).or(a.domain.clone());
    let repo_name = url.split('/').nth(4).unwrap_or("");
    let title = format!(
        "Merge {repo_name}#{}: {}",
        py_str(pr.get("number")),
        py_str(pr.get("title"))
    );
    let (id, merge, recorded) = super::write(ctx, |st, actor| {
        let mut merge = parse_merge(&format!("{url}@{head}"), &probe)?;
        let m = obj(&mut merge);
        if !pending.is_empty() {
            m.insert("when_green".into(), json!(true));
            m.insert(
                "pending".into(),
                json!(pending.iter().take(20).collect::<Vec<_>>()),
            );
        }
        if !a.approval_clears.is_empty() {
            m.insert("approval_clears".into(), json!(a.approval_clears));
        }
        if !cleared.is_empty() {
            m.insert("needs_approval".into(), json!(true));
            m.insert(
                "red".into(),
                json!(cleared.iter().take(20).collect::<Vec<_>>()),
            );
        }
        let found = st.list(Collection::Todos).iter().position(|x| {
            todo_open(x)
                && x.get("merge")
                    .and_then(|m| m.get("url"))
                    .and_then(Value::as_str)
                    == Some(url)
        });
        let i = if let Some(i) = found {
            guard_owner(actor, &st.list(Collection::Todos)[i], "todo")?;
            let t = &mut st.list_mut(Collection::Todos)[i];
            let old = t.get("merge").cloned().unwrap_or(Value::Null);
            let mut changes = vec![];
            for k in ["awaiting", "queued", "auto"] {
                let same = old
                    .get(k)
                    .and_then(|x| x.get("head"))
                    .and_then(Value::as_str)
                    == Some(head.as_str());
                if same {
                    obj(&mut merge).insert(k.into(), old[k].clone());
                }
            }
            let o = obj(t);
            if old.get("head").and_then(Value::as_str) != Some(head.as_str()) {
                changes.push(format!(
                    "re-pinned from {} to {}",
                    short(&py_str(old.get("head"))),
                    short(&head)
                ));
                o.shift_remove("merge_check");
            }
            if super::common::is_set(old.get("approve_only")) {
                changes.push("switched to merge".to_string());
                o.insert("title".into(), json!(title));
            }
            let edited = now();
            o.insert("merge".into(), merge.clone());
            o.insert("edited".into(), json!(edited));
            if !changes.is_empty() {
                let note = json!({"when": edited, "via": "ready", "text": changes.join("; ")});
                match o.get_mut("notes").and_then(Value::as_array_mut) {
                    Some(n) => n.push(note),
                    None => {
                        o.insert("notes".into(), json!([note]));
                    }
                }
            }
            if let Some(w) = a.why.as_deref().filter(|w| !w.is_empty()) {
                o.insert("why".into(), json!(w));
            }
            i
        } else {
            let mut t = Map::new();
            t.insert("id".into(), st.next_id().into());
            t.insert("title".into(), json!(title));
            t.insert("since".into(), json!(now()));
            t.insert("merge".into(), merge.clone());
            t.insert("size".into(), json!("1 tap"));
            if let Some(w) = a.why.as_deref().filter(|w| !w.is_empty()) {
                t.insert("why".into(), json!(w));
            }
            if let Some(d) = dom.as_deref().filter(|d| !d.is_empty()) {
                t.insert("domain".into(), json!(d));
            }
            let mut t = Value::Object(t);
            claim(actor, &mut t, "todo")?;
            st.list_mut(Collection::Todos).push(t);
            st.list(Collection::Todos).len() - 1
        };
        let id = st.list(Collection::Todos)[i]
            .get("id")
            .cloned()
            .unwrap_or(Value::Null);
        let given = a.domain.as_deref().filter(|d| !d.is_empty());
        if let (None, Some(d)) = (domain_of(actor), given) {
            find(st, Collection::Threads, "name", d, "thread")?;
        }
        let recorded =
            super::pr::record_unclassified(st, url, dom.as_deref().filter(|d| !d.is_empty()));
        Ok((id, merge, recorded))
    })?;
    let mut res = Map::new();
    res.insert("todo".into(), id);
    res.insert("merge".into(), merge);
    if recorded {
        res.insert("recorded".into(), json!(true));
    }
    let mut notes = Vec::new();
    if !cleared.is_empty() {
        res.insert("approval_cleared".into(), json!(cleared));
        notes.push(format!(
            "red until the user approves: {}; the user's Approve and merge approves it, then it merges when green",
            cleared.join(", ")
        ));
    }
    if !pending.is_empty() {
        notes.push(format!(
            "checks running: {}; the user's tap merges it when green",
            pending.join(", ")
        ));
    }
    if !notes.is_empty() {
        res.insert("note".into(), json!(notes.join("; ")));
    }
    out(&Value::Object(res));
    Ok(())
}
