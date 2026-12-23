use podio_state::{Collection, State};
use serde_json::{json, Value};

use super::clock;
use super::common::{is_set, text};

const OBSERVE_TARGET: usize = 20;

pub(crate) fn settled(d: &Value) -> bool {
    is_set(d.get("answered_at")) || is_set(d.get("closed_at"))
}

pub(crate) fn todo_open(t: &Value) -> bool {
    !(is_set(t.get("done_at")) || is_set(t.get("skipped_at")))
}

/// A Merge card the merge queue ejected at its pinned head: the owning domain re-cards it.
pub(crate) fn with_domain(t: &Value) -> bool {
    let Some(m) = t.get("merge") else {
        return false;
    };
    match m.get("queue_ejected") {
        Some(q) if is_set(Some(q)) => q.get("head") == m.get("head"),
        _ => false,
    }
}

/// A Merge card the person has acted on at its pinned head, which podio or GitHub now finishes. One
/// that failed since is the person's again.
fn landing(t: &Value) -> bool {
    let Some(m) = t.get("merge").filter(|m| m.is_object()) else {
        return false;
    };
    ["queued", "auto", "awaiting", "rate_limited"]
        .iter()
        .any(|k| {
            m.get(*k).is_some_and(|x| {
                x.is_object() && x.get("head") == m.get("head") && !is_set(x.get("failed"))
            })
        })
}

/// An open todo that waits on the person: not one its domain must re-card, nor one already
/// approved.
pub(crate) fn for_user(t: &Value) -> bool {
    todo_open(t) && !with_domain(t) && !landing(t)
}

pub(super) fn pr_open(p: &Value) -> bool {
    !matches!(text(p, "state"), Some("merged" | "closed"))
}

/// What the tracked PR `url` still waits on before it may merge, from its `hold` and `after`;
/// empty when nothing holds it. A listed PR the store doesn't track counts as not merged.
pub(crate) fn waits_on(st: &State, url: &str, now: i64) -> Vec<String> {
    let prs = st.list(Collection::Prs);
    let Some(pr) = prs.iter().find(|p| text(p, "url") == Some(url)) else {
        return Vec::new();
    };
    let repo = text(pr, "repo").unwrap_or_default();
    let ended = |n: i64, closed_too: bool| {
        prs.iter()
            .find(|p| {
                text(p, "repo") == Some(repo) && p.get("number").and_then(Value::as_i64) == Some(n)
            })
            .is_some_and(|p| match text(p, "state") {
                Some("merged") => true,
                Some("closed") => closed_too,
                _ => is_set(p.get("merged_at")),
            })
    };
    let mut out = Vec::new();
    if let Some(h) = pr.get("hold").filter(|h| h.is_object()) {
        let by = text(h, "by").unwrap_or("someone");
        if let Some(n) = h.get("until_pr").and_then(Value::as_i64) {
            if !ended(n, false) {
                out.push(format!("{repo}#{n} to merge (hold by {by})"));
            }
        }
        if let Some(t) = text(h, "until") {
            if clock::parse(t).is_none_or(|t| now < t) {
                out.push(format!("{t} to pass (hold by {by})"));
            }
        }
    }
    for n in pr
        .get("after")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let n = n.as_i64().unwrap_or(0);
        if !ended(n, true) {
            out.push(format!("{repo}#{n} to merge first"));
        }
    }
    let handoff = pr.get("handoff").unwrap_or(&Value::Null);
    if !out.is_empty() && text(handoff, "state") == Some("unknown") {
        out.push(format!(
            "GitHub's auto-merge or queue not confirmed off ({})",
            text(handoff, "why").unwrap_or("no answer")
        ));
    }
    out
}

pub(super) fn has_card(st: &State, url: &Value) -> bool {
    st.list(Collection::Todos).iter().any(|t| {
        todo_open(t) && !with_domain(t) && t.get("merge").and_then(|m| m.get("url")) == Some(url)
    })
}

pub(super) fn uncovered_prs(st: &State) -> Vec<&Value> {
    st.list(Collection::Prs)
        .iter()
        .filter(|p| pr_open(p) && !p.get("url").is_some_and(|u| has_card(st, u)))
        .collect()
}

/// Open Merge and Approve cards whose PR has no row in the pr table: `(todo id, url)`.
pub(crate) fn unrecorded_merge_cards(st: &State) -> Vec<(Value, String)> {
    st.list(Collection::Todos)
        .iter()
        .filter(|t| todo_open(t))
        .filter_map(|t| {
            let url = t.get("merge").and_then(|m| text(m, "url"))?;
            let recorded = st
                .list(Collection::Prs)
                .iter()
                .any(|p| text(p, "url") == Some(url));
            (!recorded).then(|| (t.get("id").cloned().unwrap_or(Value::Null), url.to_string()))
        })
        .collect()
}

pub(super) fn observe_report(st: &State, repo: &str) -> Value {
    let judged: Vec<&Value> = st
        .list(Collection::Prs)
        .iter()
        .filter(|p| text(p, "repo") == Some(repo) && is_set(p.get("user_class")))
        .collect();
    let matched = judged
        .iter()
        .filter(|p| p.get("class") == p.get("user_class"))
        .count();
    let off = st
        .list(Collection::ObserveOff)
        .iter()
        .any(|r| r.as_str() == Some(repo));
    json!({
        "repo": repo,
        "matched": matched,
        "total": judged.len(),
        "mode": if off { "enforcing" } else { "observing" },
        "ready_to_review": !off && judged.len() >= OBSERVE_TARGET,
        "mismatches": judged
            .iter()
            .filter(|p| p.get("class") != p.get("user_class"))
            .map(|p| p.get("url").cloned().unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
    })
}

pub(super) fn undelivered(st: &State) -> Vec<&Value> {
    st.list(Collection::Messages)
        .iter()
        .filter(|m| m.get("delivered") == Some(&Value::Bool(false)))
        .collect()
}

pub(super) fn owed(st: &State) -> Vec<&Value> {
    st.list(Collection::Messages)
        .iter()
        .filter(|m| {
            is_set(m.get("needs_reply"))
                && !is_set(m.get("replied_at"))
                && m.get("delivered") != Some(&Value::Bool(false))
        })
        .collect()
}

pub(super) fn live_domain(st: &State, name: Option<&str>) -> bool {
    st.list(Collection::Threads).iter().any(|t| {
        name.is_some()
            && text(t, "name") == name
            && text(t, "tier") == Some("domain")
            && text(t, "state") != Some("done")
    })
}
