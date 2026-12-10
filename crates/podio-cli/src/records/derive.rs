use podio_state::{Collection, State};
use serde_json::{json, Value};

use super::common::{is_set, text};

const OBSERVE_TARGET: usize = 20;

pub(crate) fn settled(d: &Value) -> bool {
    is_set(d.get("answered_at")) || is_set(d.get("closed_at"))
}

pub(crate) fn todo_open(t: &Value) -> bool {
    !(is_set(t.get("done_at")) || is_set(t.get("skipped_at")))
}

/// A Merge card the merge queue ejected at its pinned head: the owning domain re-cards it.
fn with_domain(t: &Value) -> bool {
    let Some(m) = t.get("merge") else {
        return false;
    };
    match m.get("queue_ejected") {
        Some(q) if is_set(Some(q)) => q.get("head") == m.get("head"),
        _ => false,
    }
}

pub(super) fn for_user(t: &Value) -> bool {
    todo_open(t) && !with_domain(t)
}

pub(super) fn pr_open(p: &Value) -> bool {
    !matches!(text(p, "state"), Some("merged" | "closed"))
}

pub(super) fn has_card(st: &State, url: &Value) -> bool {
    st.list(Collection::Todos)
        .iter()
        .any(|t| for_user(t) && t.get("merge").and_then(|m| m.get("url")) == Some(url))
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
