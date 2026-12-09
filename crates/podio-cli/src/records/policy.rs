use podio_state::State;
use serde_json::{json, Value};

use super::common::{is_set, text};
use super::derive::observe_report;

const POLICIES: [&str; 4] = ["merge", "deploy", "release", "guard"];

/// Policy keys relaxed beyond the default without a confirmation from the page.
fn unconfirmed(st: &State) -> Vec<&'static str> {
    let loosened = |k: &str, v: &Value| {
        matches!(
            (k, v.as_str()),
            ("merge", Some("auto")) | ("deploy", Some("auto")) | ("release", Some("domain"))
        )
    };
    POLICIES
        .into_iter()
        .filter(|k| {
            st.meta.get(*k).is_some_and(|v| loosened(k, v))
                && st
                    .meta
                    .get("policy_via")
                    .and_then(|p| p.get(*k))
                    .and_then(|p| p.get("via"))
                    .and_then(Value::as_str)
                    != Some("page")
        })
        .collect()
}

/// Who merges a PR under the scope's policy: `domain`, or `user` with the page's Merge button.
pub fn merged_by(st: &State, pr: &Value) -> &'static str {
    let merge = if unconfirmed(st).contains(&"merge") {
        "class"
    } else {
        st.meta
            .get("merge")
            .and_then(Value::as_str)
            .unwrap_or("class")
    };
    let class = text(pr, "class");
    let guarded = st
        .meta
        .get("guard")
        .and_then(Value::as_array)
        .is_some_and(|g| g.iter().any(|c| c.as_str() == class));
    if guarded || merge == "person" {
        return "user";
    }
    if merge == "auto" {
        let approvals = pr
            .get("garita")
            .and_then(|g| g.get("approvals"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        return if approvals > 0.0 || class == Some("unknown") {
            "user"
        } else {
            "domain"
        };
    }
    let enforcing = text(pr, "repo")
        .is_some_and(|r| observe_report(st, r).get("mode") == Some(&json!("enforcing")));
    let needs_no_person = pr.get("needs_person").is_some_and(|v| !is_set(Some(v)));
    if enforcing && needs_no_person {
        "domain"
    } else {
        "user"
    }
}
