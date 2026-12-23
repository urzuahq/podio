use std::process::ExitCode;

use podio_state::{Collection, State};
use serde_json::{json, Map, Value};

use super::clock;
use super::common::{die, is_set, log_change, now, out, pairs, py_str, text, Res};
use super::derive::settled;
use crate::scope::Ctx;
use crate::settings::{self, Where, POLICY_DEPLOY};

/// Tightening applies at once; loosening waits for the person on the page.
const POLICIES: [&str; 1] = ["deploy"];
/// Merge policy is the repo's CI gate's (RFC-5 section 3).
const MERGE_POLICY: [&str; 2] = ["merge", "guard"];
const RETIRED: [&str; 3] = ["merge_owners", "accept_repos", "apply_repos"];
const LABEL: &str = ".podio/config.yml (or .orch/config.yml)";
const SHOWN: [&str; 9] = [
    "title",
    "timezone",
    "answerers",
    "github_logins",
    "pr_owners",
    "central_wake",
    "central_pull",
    "page_wake",
    "deploy",
];

#[derive(clap::Args)]
pub(crate) struct Policy {
    /// Ask the person to confirm relaxed values on the page.
    #[arg(long)]
    confirm: bool,
}

fn order(_k: &str) -> &'static [&'static str] {
    POLICY_DEPLOY
}

fn current(meta: &Map<String, Value>, k: &str) -> Value {
    meta.get(k)
        .cloned()
        .unwrap_or_else(|| settings::default_value(k))
}

fn loosens(cur: &Value, k: &str, v: &Value) -> bool {
    let at = |x: &Value| {
        x.as_str()
            .and_then(|s| order(k).iter().position(|o| *o == s))
    };
    match (at(v), at(cur)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn apply_policy(st: &mut State, k: &str, v: Value, via: &str, by: Option<&Value>) {
    let when = now();
    let line = format!("{k} policy set to {} (via {via}).", py_str(Some(&v)));
    st.meta.insert(k.into(), v);
    st.meta.insert("policy_set".into(), json!(when));
    let mut entry = Map::new();
    entry.insert("via".into(), json!(via));
    if let Some(b) = by.filter(|b| is_set(Some(b))) {
        entry.insert("by".into(), b.clone());
    }
    entry.insert("when".into(), json!(when));
    let pv = st.meta.entry("policy_via").or_insert_with(|| json!({}));
    if !pv.is_object() {
        *pv = json!({});
    }
    pv.as_object_mut()
        .expect("an object")
        .insert(k.into(), Value::Object(entry));
    log_change(st, &line);
}

fn propose_policy(st: &mut State, k: &str, v: Value, fallback: Value, confirming: bool) -> Value {
    let (new, old) = (py_str(Some(&v)), py_str(Some(&fallback)));
    let apply = "apply";
    let other = format!("{}{old}", if confirming { "revert to " } else { "keep " });
    let id = st.next_id();
    let (title, what) = if confirming {
        (
            format!("Confirm the {k} policy: {new}"),
            format!("{k} is {new}, set before page confirmation existed."),
        )
    } else {
        (
            format!("Relax the {k} policy to {new}"),
            format!("Change {k} from {old} to {new}."),
        )
    };
    let mut on = Map::new();
    on.insert(apply.into(), v.clone());
    on.insert(other.clone(), fallback);
    st.list_mut(Collection::Decisions).push(json!({
        "id": id,
        "title": title,
        "what": what,
        "why": "A relaxed policy counts only once you confirm it on this page, so no thread can relax it by mistake.",
        "recommendation": "Apply it if you asked for this",
        "replies": [apply, other],
        "urgent": false,
        "since": now(),
        "page": true,
        "links": [],
        "policy": {"key": k, "on": on},
    }));
    let mut r = Map::new();
    r.insert("decision".into(), id.into());
    r.insert(k.into(), v);
    Value::Object(r)
}

fn policy_of(meta: &Map<String, Value>) -> Map<String, Value> {
    let mut m = Map::new();
    for k in POLICIES {
        m.insert(k.into(), current(meta, k));
    }
    m.insert(
        "policy_set".into(),
        meta.get("policy_set").cloned().unwrap_or(Value::Null),
    );
    m.insert(
        "via".into(),
        meta.get("policy_via").cloned().unwrap_or_else(|| json!({})),
    );
    m
}

/// Applies every policy decision an answerer answered on the page and that isn't applied yet.
/// The page server runs it in the transaction that records an answer; `podio policy` and
/// `podio build` run it too, so an answer another server recorded still takes effect.
pub(crate) fn apply_page_policies(st: &mut State, scope_dir: &std::path::Path) -> Res<Vec<Value>> {
    apply_page_policies_of(st, scope_dir, None)
}

/// As `apply_page_policies`, for the decision `only` alone when given: a page served through
/// the broker applies just the answer the person signed, never one it finds in the store.
pub(crate) fn apply_page_policies_of(
    st: &mut State,
    scope_dir: &std::path::Path,
    only: Option<&Value>,
) -> Res<Vec<Value>> {
    let allowed = st.meta.get("answerers").cloned().unwrap_or(json!([]));
    let allowed = allowed.as_array().cloned().unwrap_or_default();
    let mut due: Vec<(String, Value)> = st
        .list(Collection::Decisions)
        .iter()
        .filter(|x| {
            is_set(x.get("policy"))
                && text(x, "via") == Some("page")
                && !is_set(x.get("free"))
                && !is_set(x.get("applied_at"))
                && allowed.contains(x.get("by").unwrap_or(&Value::Null))
                && only.is_none_or(|o| x.get("id") == Some(o))
        })
        .map(|x| {
            (
                text(x, "answered_at").unwrap_or("").to_string(),
                x.get("id").cloned().unwrap_or(Value::Null),
            )
        })
        .collect();
    due.sort_by(|a, b| a.0.cmp(&b.0));
    let mut done = vec![];
    for (answered_at, id) in due {
        let Some(i) = st
            .list(Collection::Decisions)
            .iter()
            .position(|d| d.get("id") == Some(&id))
        else {
            continue;
        };
        let d = st.list(Collection::Decisions)[i].clone();
        let k = py_str(d.get("policy").and_then(|p| p.get("key")));
        if k.starts_with("skills.") {
            let chosen = d
                .get("policy")
                .and_then(|p| p.get("on"))
                .and_then(|o| o.get(py_str(d.get("answer"))));
            if chosen.is_some() {
                let ignored = crate::skill::apply_answered(st, &k, &d, scope_dir).err();
                if let Some(why) = &ignored {
                    log_change(
                        st,
                        &format!("Ignored the page's answer to {}: {why}.", py_str(Some(&id))),
                    );
                }
                let o = super::common::obj(&mut st.list_mut(Collection::Decisions)[i]);
                o.insert("applied_at".into(), json!(now()));
                if let Some(why) = ignored {
                    o.insert("ignored".into(), json!(why));
                }
                done.push(id);
            }
            continue;
        }
        if !POLICIES.contains(&k.as_str()) {
            let o = super::common::obj(&mut st.list_mut(Collection::Decisions)[i]);
            o.insert("applied_at".into(), json!(now()));
            o.insert("superseded".into(), json!(true));
            continue;
        }
        let answer = py_str(d.get("answer"));
        let Some(chosen) = d
            .get("policy")
            .and_then(|p| p.get("on"))
            .and_then(|o| o.get(&answer))
            .filter(|_| d.get("answer").is_some_and(Value::is_string))
            .cloned()
        else {
            continue;
        };
        let later = st
            .meta
            .get("policy_via")
            .and_then(|p| p.get(&k))
            .and_then(|p| p.get("when"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(later) = later {
            let (Some(l), Some(a)) = (clock::parse(&later), clock::parse(&answered_at)) else {
                return die(format!(
                    "invalid isoformat string: {}",
                    super::common::repr(&later)
                ));
            };
            if l > a {
                let o = super::common::obj(&mut st.list_mut(Collection::Decisions)[i]);
                o.insert("applied_at".into(), json!(now()));
                o.insert("superseded".into(), json!(true));
                continue;
            }
        }
        apply_policy(st, &k, chosen, "page", d.get("by"));
        if let Some(e) = st
            .meta
            .get_mut("policy_via")
            .and_then(|p| p.get_mut(&k))
            .and_then(Value::as_object_mut)
        {
            e.insert("decision".into(), id.clone());
        }
        let o = super::common::obj(&mut st.list_mut(Collection::Decisions)[i]);
        o.insert("applied_at".into(), json!(now()));
        done.push(id);
    }
    Ok(done)
}

/// Policy keys relaxed beyond the default without a page confirmation.
fn unconfirmed(meta: &Map<String, Value>) -> Vec<&'static str> {
    POLICIES
        .into_iter()
        .filter(|k| {
            meta.get(*k)
                .is_some_and(|v| loosens(&settings::default_value(k), k, v))
                && meta
                    .get("policy_via")
                    .and_then(|p| p.get(*k))
                    .and_then(|p| p.get("via"))
                    .and_then(Value::as_str)
                    != Some("page")
        })
        .collect()
}

fn answerers_set(meta: &Map<String, Value>) -> bool {
    is_set(meta.get("answerers"))
}

/// Stores a validated value at its key's path, with what the key does on a change.
pub(crate) fn assign(st: &mut State, path: &str, v: Value, proposed: &mut Vec<Value>) -> Res {
    match path {
        "deploy" => {
            let cur = current(&st.meta, path);
            if v == cur {
                return Ok(());
            }
            if !loosens(&cur, path, &v) {
                apply_policy(st, path, v, "chat", None);
                return Ok(());
            }
            if !answerers_set(&st.meta) {
                return die(format!(
                    "{path}={} relaxes the policy, which the user confirms on the status page; set who may answer there first: podio config answerers=<login>",
                    py_str(Some(&v))
                ));
            }
            proposed.push(propose_policy(st, path, v, cur, false));
        }
        "central_wake" | "central_pull" | "page_wake" => {
            let line = format!("{path} set to {}.", py_str(Some(&v)));
            st.meta.insert(path.into(), v);
            if path == "central_pull" {
                st.meta.remove("idle_since");
            }
            log_change(st, &line);
        }
        "pr_owners" => {
            let pairs: Vec<String> = v
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, d)| format!("{k}={}", py_str(Some(d))))
                .collect();
            if pairs.is_empty() {
                st.meta.remove(path);
            } else {
                st.meta.insert(path.into(), v);
            }
            let shown = if pairs.is_empty() {
                "none".to_string()
            } else {
                pairs.join(",")
            };
            log_change(st, &format!("pr_owners set to {shown}."));
        }
        _ => settings::put(&mut st.meta, path, v),
    }
    Ok(())
}

/// `config` with `key=value` fields, or none: sets each through the registry and prints the scope's settings.
pub(crate) fn run(fields: &[String], ctx: &Ctx) -> ExitCode {
    super::finish(ctx, |ctx| config(fields, ctx))
}

fn config(fields: &[String], ctx: &Ctx) -> Res {
    let mut parsed = vec![];
    for (k, v) in pairs(fields)? {
        if MERGE_POLICY.contains(&k.as_str()) {
            return die(format!(
                "{k} is gone: merging reads the repo's CI gate verdict on the PR head, so set merge rules in the repo's gate config"
            ));
        }
        if RETIRED.contains(&k.as_str()) {
            return die(format!(
                "{k} is gone: a repo turns the page's Merge, Accept and Apply buttons on in its own {LABEL}"
            ));
        }
        let Some(key) = settings::find(&k) else {
            return die(format!(
                "unknown key {k}; `podio config --defaults` lists the keys"
            ));
        };
        if key.wher == Where::Repo {
            return die(format!(
                "{} is repo config: set it in .podio/config.yml",
                key.name
            ));
        }
        if let Some(why) = settings::not_settable(key) {
            return die(why);
        }
        let path = settings::concrete(key, &k);
        let v = settings::parse_input(key, &v).or_else(die)?;
        crate::guard::unsettable(&path, &v).or_else(die)?;
        parsed.push((path, v));
    }
    let (mut res, proposed) = super::write(ctx, |st, _| {
        let mut proposed = vec![];
        for (path, v) in parsed {
            assign(st, &path, v, &mut proposed)?;
        }
        for k in RETIRED {
            st.meta.remove(k);
        }
        let mut res = Map::new();
        for k in SHOWN {
            res.insert(k.into(), current(&st.meta, k));
        }
        res.extend(policy_of(&st.meta));
        let old = settings::deprecated(&st.meta);
        if !old.is_empty() {
            res.insert("deprecated".into(), Value::Array(old));
        }
        Ok((res, proposed))
    })?;
    if !proposed.is_empty() {
        res.insert("awaiting_page".into(), Value::Array(proposed));
        res.insert("next".into(), json!("Each relaxation waits for the user to tap apply on the status page; run `podio build` and give them the link."));
    }
    out(&Value::Object(res));
    Ok(())
}

pub(super) fn policy(a: Policy, ctx: &Ctx) -> Res {
    let scope_dir = crate::skill::scope_dir(ctx).or_else(die)?;
    let res = super::write(ctx, |st, _| {
        let applied = apply_page_policies(st, &scope_dir)?;
        if !a.confirm {
            let mut res = policy_of(&st.meta);
            res.insert("unconfirmed".into(), json!(unconfirmed(&st.meta)));
            if !applied.is_empty() {
                res.insert("applied".into(), Value::Array(applied));
            }
            return Ok(Value::Object(res));
        }
        if !answerers_set(&st.meta) {
            return die(
                "set who may answer on the status page first: podio config answerers=<login>",
            );
        }
        let pending: Vec<String> = st
            .list(Collection::Decisions)
            .iter()
            .filter(|d| is_set(d.get("policy")) && !settled(d))
            .map(|d| py_str(d.get("policy").and_then(|p| p.get("key"))))
            .collect();
        let mut made = vec![];
        for k in unconfirmed(&st.meta) {
            if pending.iter().any(|p| p == k) {
                continue;
            }
            let v = current(&st.meta, k);
            made.push(propose_policy(st, k, v, settings::default_value(k), true));
        }
        Ok(json!({"awaiting_page": made}))
    })?;
    out(&res);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decision(id: i64, key: &str, answer: &str, by: &str, at: &str) -> Value {
        json!({"id": id, "title": "Relax", "via": "page", "by": by, "answer": answer,
               "answered_at": at, "policy": {"key": key, "on": {"apply": "auto", "keep ask": "ask"}}})
    }

    #[test]
    fn a_page_answer_by_an_answerer_applies_once_and_a_later_chat_change_supersedes_it() {
        let mut st = State::default();
        st.meta.insert("answerers".into(), json!(["a@x"]));
        st.list_mut(Collection::Decisions).extend([
            decision(1, "deploy", "apply", "a@x", "2026-12-01T10:00:00+00:00"),
            decision(
                2,
                "deploy",
                "apply",
                "intruder",
                "2026-12-01T11:00:00+00:00",
            ),
        ]);
        assert_eq!(
            apply_page_policies(&mut st, std::path::Path::new("/nonexistent")).unwrap(),
            vec![json!(1)]
        );
        assert_eq!(st.meta["deploy"], "auto");
        assert_eq!(st.meta["policy_via"]["deploy"]["via"], "page");
        assert_eq!(st.meta["policy_via"]["deploy"]["decision"], 1);
        assert!(unconfirmed(&st.meta).is_empty());
        assert!(
            apply_page_policies(&mut st, std::path::Path::new("/nonexistent"))
                .unwrap()
                .is_empty()
        );

        st.list_mut(Collection::Decisions).push(decision(
            3,
            "deploy",
            "keep ask",
            "a@x",
            "2000-01-01T00:00:00+00:00",
        ));
        assert!(
            apply_page_policies(&mut st, std::path::Path::new("/nonexistent"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(st.list(Collection::Decisions)[2]["superseded"], true);
        assert_eq!(st.meta["deploy"], "auto");
    }

    #[test]
    fn a_page_answer_on_a_merge_policy_is_superseded_not_applied() {
        let mut st = State::default();
        st.meta.insert("answerers".into(), json!(["a@x"]));
        st.list_mut(Collection::Decisions).push(decision(
            1,
            "merge",
            "apply",
            "a@x",
            "2026-12-01T10:00:00+00:00",
        ));
        assert!(
            apply_page_policies(&mut st, std::path::Path::new("/nonexistent"))
                .unwrap()
                .is_empty()
        );
        assert!(!st.meta.contains_key("merge"));
        assert_eq!(st.list(Collection::Decisions)[0]["superseded"], true);
    }

    #[test]
    fn a_loosened_value_set_from_chat_is_unconfirmed() {
        let mut meta = Map::new();
        meta.insert("deploy".into(), json!("auto"));
        meta.insert("merge".into(), json!("auto"));
        assert_eq!(unconfirmed(&meta), vec!["deploy"]);
    }
}
