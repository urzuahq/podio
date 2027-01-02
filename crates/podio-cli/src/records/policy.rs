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

/// Who merges a PR at `head` under the scope's policy: `domain`, or `user` with the page's Merge
/// button. Without a verdict for that head it is the person's.
pub(super) fn merged_by(st: &State, pr: &Value, head: Option<&str>) -> &'static str {
    if !head.is_some_and(|h| super::verdict::counts(pr, h)) {
        return "user";
    }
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
    if merge == "person" {
        return "user";
    }
    if guarded {
        return if carved_out(st, pr) { "domain" } else { "user" };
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

/// Whether a changed path is one an agent may merge under the carve-out: a GitHub Actions
/// workflow, or an agent-rules doc (`AGENTS.md` or `CLAUDE.md` at any depth).
pub(crate) fn agent_rules_path(path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    if path.is_empty()
        || path.starts_with('/')
        || segments
            .iter()
            .any(|s| s.is_empty() || *s == "." || *s == "..")
    {
        return false;
    }
    let workflow = segments.len() > 2 && segments[0] == ".github" && segments[1] == "workflows";
    (workflow && !release_named(path))
        || matches!(segments.last(), Some(&("AGENTS.md" | "CLAUDE.md")))
}

/// Whether a path is a GitHub Actions workflow.
pub(crate) fn workflow_path(path: &str) -> bool {
    path.starts_with(".github/workflows/")
}

/// A workflow whose file name says it cuts or publishes a release stays the person's.
fn release_named(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    name.contains("release") || name.contains("publish")
}

/// Whether a workflow's text runs on a release, a tag push, a ref creation, or as a reusable or
/// chained workflow, the triggers that cut or publish releases. Text that doesn't parse counts as one.
pub(crate) fn release_triggered(text: &str) -> bool {
    let Ok(doc) = yaml_serde::from_str::<Value>(text) else {
        return true;
    };
    // A YAML 1.1 reader turns the bare key `on` into `true`.
    let on = doc.get("on").or_else(|| doc.get("true"));
    // A push with no branch filter also fires on tags; it releases when its jobs test for one.
    let tag_gated = ["refs/tags", "ref_type"].iter().any(|k| text.contains(k));
    let releasing = |name: &str, body: Option<&Value>| match name {
        // A reusable or chained workflow may be the publishing half of a release one.
        "release" | "create" | "workflow_call" | "workflow_run" => true,
        "push" => {
            let has = |k: &str| body.is_some_and(|b| b.get(k).is_some());
            has("tags")
                || has("tags-ignore")
                || (tag_gated && !has("branches") && !has("branches-ignore"))
        }
        _ => false,
    };
    match on {
        Some(Value::String(n)) => releasing(n, None),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .any(|n| releasing(n, None)),
        Some(Value::Object(m)) => m.iter().any(|(n, b)| releasing(n, Some(b))),
        _ => false,
    }
}

/// What a carve-out PR's files are: `workflows`, `agent-rules`, or both joined by `+`.
pub(crate) fn files_class(paths: &[String]) -> String {
    let wf = paths.iter().any(|p| p.starts_with(".github/workflows/"));
    let rules = paths.iter().any(|p| !p.starts_with(".github/workflows/"));
    match (wf, rules) {
        (true, true) => "workflows+agent-rules",
        (true, false) => "workflows",
        _ => "agent-rules",
    }
    .to_string()
}

/// Whether the PR's classes allow an agent merge: `protected` among them and no other guarded
/// class, known, not `unknown`, and the scope's merge policy isn't `person`. Any other PR merges
/// under the normal policy, never through the carve-out.
pub(crate) fn agent_mergeable_classes(st: &State, pr: &Value) -> bool {
    let merge = st.meta.get("merge").and_then(Value::as_str);
    let classes: Vec<&str> = ["class", "user_class"]
        .iter()
        .filter_map(|k| text(pr, k))
        .filter(|c| !c.is_empty())
        .collect();
    let held = super::page::guarded(st);
    merge != Some("person")
        && classes.contains(&"protected")
        && text(pr, "class").is_some_and(|c| !c.is_empty() && c != "unknown")
        && !classes.contains(&"unknown")
        && classes
            .iter()
            .all(|c| *c == "protected" || !held.iter().any(|g| g == c))
}

/// Whether a guarded PR is one agents merge: its classes allow it and every file it changes, as
/// recorded on the PR, is a workflow or an agent-rules doc. No recorded file list is no carve-out.
pub(crate) fn carved_out(st: &State, pr: &Value) -> bool {
    let files: Option<Vec<&str>> = pr
        .get("files")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .and_then(|a| a.iter().map(Value::as_str).collect());
    agent_mergeable_classes(st, pr) && files.is_some_and(|f| f.iter().all(|p| agent_rules_path(p)))
}

/// Why `reviewer` can't give the independent review of `pr`, or None: only central or a domain
/// may, and not a domain that owns or has owned the PR, or the one that handed it over. While nobody owns it,
/// nobody may: its author could review it and then take it over. A task is its domain's worker, so
/// it never reviews.
pub(crate) fn not_independent(reviewer: &str, pr: &Value) -> Option<String> {
    if !(reviewer == "central" || reviewer.starts_with("domain/")) {
        return Some(format!("{reviewer} isn't central or a domain"));
    }
    let Some(owner) = text(pr, "domain").filter(|d| !d.is_empty()) else {
        return Some("nobody owns this PR yet; its domain, or central, records that first: podio pr add <url> --domain <owner>".into());
    };
    let owner = format!("domain/{owner}");
    let handed = text(pr, "handed_by").map(|d| format!("domain/{d}"));
    let owned = pr
        .get("past_owners")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|d| reviewer.strip_prefix("domain/") == Some(d));
    (reviewer == owner || handed.as_deref() == Some(reviewer) || owned)
        .then(|| format!("{reviewer} owns, owned or wrote this PR"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged_by(st: &State, pr: &Value) -> &'static str {
        let mut pr = pr.clone();
        assert_eq!(super::merged_by(st, &pr, Some("h")), "user", "no head");
        pr["garita"]["head"] = json!("h");
        assert_eq!(super::merged_by(st, &pr, Some("i")), "user", "another head");
        super::merged_by(st, &pr, Some("h"))
    }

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
        let hooks = json!({"class": "protected", "files": [".githooks/pre-commit"]});
        assert_eq!(merged_by(&st, &hooks), "user");
    }

    fn with_files(class: &str, files: &[&str]) -> Value {
        json!({"class": class, "files": files, "garita": {"approvals": 1}})
    }

    #[test]
    fn release_workflows_stay_the_persons() {
        assert!(!agent_rules_path(".github/workflows/release.yml"));
        assert!(!agent_rules_path(".github/workflows/Publish-crate.yaml"));
        assert!(agent_rules_path(".github/workflows/ci.yml"));
        for t in [
            "on: release",
            "on: [push, release]",
            "on:\n  push:\n    tags: ['v*']",
            "on:\n  create: {}",
            "on: [",
            "on: workflow_call",
            "on:\n  workflow_run:\n    workflows: [ci]",
            "on: [push, pull_request]\njobs:\n  x:\n    if: startsWith(github.ref, 'refs/tags/')",
            "on: push\njobs:\n  x:\n    if: github.ref_type == 'tag'",
        ] {
            assert!(release_triggered(t), "{t}");
        }
        for t in [
            "on: [push, pull_request]",
            "on:\n  push:\n    branches: [main]",
            "on:\n  push:\n    branches: [main]\njobs:\n  x:\n    if: github.ref_type == 'tag'",
            "name: ci",
        ] {
            assert!(!release_triggered(t), "{t}");
        }
    }

    #[test]
    fn protected_workflow_and_agent_rules_prs_are_the_agents() {
        let st = State::default();
        let by = |class: &str, files: &[&str]| merged_by(&st, &with_files(class, files));
        assert_eq!(by("protected", &[".github/workflows/ci.yml"]), "domain");
        assert_eq!(by("protected", &["AGENTS.md"]), "domain");
        assert_eq!(
            by("protected", &["crates/x/CLAUDE.md", "AGENTS.md"]),
            "domain"
        );
        assert_eq!(
            by(
                "protected",
                &[".github/workflows/ci.yml", ".githooks/pre-push"]
            ),
            "user"
        );
        assert_eq!(
            by("protected", &[".github/workflows/ci.yml", "LICENSE"]),
            "user"
        );
        assert_eq!(
            by(
                "protected",
                &[".github/workflows/ci.yml", "docs/decisions/0001-x.md"]
            ),
            "user"
        );
        assert_eq!(by("protected", &[".github/CODEOWNERS"]), "user");
        assert_eq!(
            by("protected", &[".github/workflows/../CODEOWNERS"]),
            "user"
        );
        assert_eq!(by("protected", &["AGENTS.md.bak"]), "user");
        assert_eq!(by("protected", &[]), "user");
        assert_eq!(merged_by(&st, &json!({"class": "protected"})), "user");
        assert_eq!(by("guarded", &[".github/workflows/ci.yml"]), "user");
        assert!(
            !agent_mergeable_classes(&st, &with_files("engine", &[".github/workflows/ci.yml"])),
            "a PR outside the guarded classes merges under the normal policy, not the carve-out"
        );
        let both = json!({"class": "protected", "user_class": "guarded",
            "files": [".github/workflows/ci.yml"]});
        assert_eq!(merged_by(&st, &both), "user");
        let mut person = State::default();
        person.meta.insert("merge".into(), json!("person"));
        assert_eq!(
            merged_by(&person, &with_files("protected", &["AGENTS.md"])),
            "user"
        );
        let mut extra = State::default();
        extra.meta.insert("guard".into(), json!(["infra"]));
        let infra = json!({"class": "protected", "user_class": "infra", "files": ["AGENTS.md"]});
        assert_eq!(merged_by(&extra, &infra), "user");
    }

    #[test]
    fn the_review_must_come_from_an_agent_other_than_the_prs_owner() {
        let pr = json!({"domain": "web", "handed_by": "api", "past_owners": ["ops"]});
        assert!(not_independent("domain/ops", &pr).is_some());
        assert!(not_independent("domain/docs", &pr).is_none());
        assert!(not_independent("task/r1", &pr).is_some());
        assert!(not_independent("central", &pr).is_none());
        assert!(not_independent("domain/web", &pr).is_some());
        assert!(not_independent("domain/api", &pr).is_some());
        assert!(not_independent("user/me", &pr).is_some());
        assert!(not_independent("kit/page", &pr).is_some());
        for reviewer in ["central", "domain/docs"] {
            let why = not_independent(reviewer, &json!({"domain": null})).unwrap();
            assert!(why.contains("--domain <owner>"), "{why}");
        }
    }

    #[test]
    fn files_class_names_what_the_carve_out_changed() {
        let f = |p: &[&str]| files_class(&p.iter().map(|s| (*s).to_string()).collect::<Vec<_>>());
        assert_eq!(f(&[".github/workflows/a.yml"]), "workflows");
        assert_eq!(f(&["AGENTS.md"]), "agent-rules");
        assert_eq!(
            f(&["AGENTS.md", ".github/workflows/a.yml"]),
            "workflows+agent-rules"
        );
    }
}
