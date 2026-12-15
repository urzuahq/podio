use podio_state::State;
use serde_json::{json, Value};

use super::common::{is_set, text};
use super::derive::observe_report;

const POLICIES: [&str; 3] = ["merge", "deploy", "guard"];

/// Policy keys relaxed beyond the default without a confirmation from the page.
fn unconfirmed(st: &State) -> Vec<&'static str> {
    let loosened =
        |k: &str, v: &Value| matches!((k, v.as_str()), ("merge" | "deploy", Some("auto")));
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
pub(super) fn merged_by(st: &State, pr: &Value) -> &'static str {
    let merge = if unconfirmed(st).contains(&"merge") {
        "class"
    } else {
        st.meta
            .get("merge")
            .and_then(Value::as_str)
            .unwrap_or("class")
    };
    let class = text(pr, "class");
    let held = super::page::guarded(st);
    let guarded = ["class", "user_class"]
        .iter()
        .filter_map(|k| text(pr, k))
        .any(|c| held.iter().any(|g| g == c));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_and_protected_are_the_persons_even_when_the_gate_asks_no_approval() {
        let mut st = State::default();
        st.meta.insert("merge".into(), json!("auto"));
        st.meta
            .insert("policy_via".into(), json!({"merge": {"via": "page"}}));
        let pr = |class: &str| json!({"class": class, "garita": {"approvals": 0}});
        assert_eq!(merged_by(&st, &pr("guarded")), "user");
        assert_eq!(merged_by(&st, &pr("protected")), "user");
        assert_eq!(merged_by(&st, &pr("engine")), "domain");
        let marked =
            json!({"class": "engine", "user_class": "protected", "garita": {"approvals": 0}});
        assert_eq!(merged_by(&st, &marked), "user");
    }
}
