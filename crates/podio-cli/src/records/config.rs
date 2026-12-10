use std::sync::LazyLock;

use podio_state::{Collection, State};
use regex::Regex;
use serde_json::{json, Map, Value};

use super::clock;
use super::common::{die, is_set, log_change, now, out, pairs, py_str, text, Res};
use super::derive::settled;
use crate::scope::Ctx;

const MERGE: [&str; 3] = ["person", "class", "auto"];
const DEPLOY: [&str; 2] = ["ask", "auto"];
const RELEASE: [&str; 2] = ["deploy", "domain"];
const WAKE_MODES: [&str; 3] = ["never", "urgent", "default"];
const PULL_MODES: [&str; 3] = ["ask", "hourly", "hourly-until-idle"];
const DEFAULTS: [&str; 4] = ["merge", "deploy", "release", "guard"];
const RETIRED: [&str; 3] = ["merge_owners", "accept_repos", "apply_repos"];
const LABEL: &str = ".podio/config.yml (or .orch/config.yml)";

static GH_LOGIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9-]{1,39}$").expect("pattern compiles"));
static OWNER_REPO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:\*|[\w.-]+/[\w.-]+)$").expect("pattern compiles"));
static DOMAIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]*$").expect("pattern compiles"));

#[derive(clap::Args)]
pub struct Config {
    /// key=value: title, timezone, answerers, github_logins, central_wake, central_pull, page_wake, pr_owners, merge, deploy, release, guard.
    fields: Vec<String>,
}

#[derive(clap::Args)]
pub struct Policy {
    /// Ask the person to confirm relaxed values on the page.
    #[arg(long)]
    confirm: bool,
}

fn looser(k: &str) -> &'static [&'static str] {
    match k {
        "merge" => &MERGE,
        "deploy" => &DEPLOY,
        _ => &RELEASE,
    }
}

fn tuple(items: &[&str]) -> String {
    let quoted: Vec<String> = items.iter().map(|i| format!("'{i}'")).collect();
    format!("({})", quoted.join(", "))
}

fn default_of(k: &str) -> Value {
    match k {
        "merge" => json!("class"),
        "deploy" => json!("ask"),
        "release" => json!("deploy"),
        _ => json!([]),
    }
}

fn current(meta: &Map<String, Value>, k: &str) -> Value {
    meta.get(k).cloned().unwrap_or_else(|| default_of(k))
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|x| py_str(Some(x)))
        .collect()
}

fn loosens(cur: &Value, k: &str, v: &Value) -> bool {
    if k == "guard" {
        let new = strings(v);
        return strings(cur).iter().any(|c| !new.contains(c));
    }
    let order = looser(k);
    let at = |x: &Value| x.as_str().and_then(|s| order.iter().position(|o| *o == s));
    match (at(v), at(cur)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn shown(k: &str, v: &Value) -> String {
    if k == "guard" {
        let s = strings(v).join(", ");
        if s.is_empty() {
            "none".into()
        } else {
            s
        }
    } else {
        py_str(Some(v))
    }
}

fn apply_policy(st: &mut State, k: &str, v: Value, via: &str, by: Option<&Value>) {
    let when = now();
    let line = format!("{k} policy set to {} (via {via}).", shown(k, &v));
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
    let apply = "apply";
    let other = format!(
        "{}{}",
        if confirming { "revert to " } else { "keep " },
        shown(k, &fallback)
    );
    let id = st.next_id();
    let (title, what) = if confirming {
        (
            format!("Confirm the {k} policy: {}", shown(k, &v)),
            format!(
                "{k} is {}, set before page confirmation existed.",
                shown(k, &v)
            ),
        )
    } else {
        (
            format!("Relax the {k} policy to {}", shown(k, &v)),
            format!(
                "Change {k} from {} to {}.",
                shown(k, &fallback),
                shown(k, &v)
            ),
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
    for k in DEFAULTS {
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
fn apply_page_policies(st: &mut State) -> Res<Vec<Value>> {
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
    DEFAULTS
        .into_iter()
        .filter(|k| {
            meta.get(*k).is_some_and(|v| loosens(&default_of(k), k, v))
                && meta
                    .get("policy_via")
                    .and_then(|p| p.get(*k))
                    .and_then(|p| p.get("via"))
                    .and_then(Value::as_str)
                    != Some("page")
        })
        .collect()
}

fn split_list(v: &str) -> Vec<String> {
    v.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

fn answerers_set(meta: &Map<String, Value>) -> bool {
    is_set(meta.get("answerers"))
}

fn set_field(st: &mut State, k: &str, v: &str, proposed: &mut Vec<Value>) -> Res {
    match k {
        "merge" | "deploy" | "release" | "guard" => {
            let v = if k == "guard" {
                json!(split_list(v))
            } else if looser(k).contains(&v) {
                json!(v)
            } else {
                return die(format!("{k}: one of {}", tuple(looser(k))));
            };
            let cur = current(&st.meta, k);
            if v == cur {
                return Ok(());
            }
            if !loosens(&cur, k, &v) {
                apply_policy(st, k, v, "chat", None);
                return Ok(());
            }
            if !answerers_set(&st.meta) {
                let named = if k == "guard" {
                    strings(&v).join(",")
                } else {
                    py_str(Some(&v))
                };
                return die(format!(
                    "{k}={named} relaxes the policy, which the user confirms on the status page; set who may answer there first: podio config answerers=<login>"
                ));
            }
            proposed.push(propose_policy(st, k, v, cur, false));
        }
        "central_wake" | "central_pull" => {
            let modes: &[&str] = if k == "central_wake" {
                &WAKE_MODES
            } else {
                &PULL_MODES
            };
            if !modes.contains(&v) {
                return die(format!("{k}: one of {}", tuple(modes)));
            }
            st.meta.insert(k.into(), json!(v));
            if k == "central_pull" {
                st.meta.remove("idle_since");
            }
            log_change(st, &format!("{k} set to {v}."));
        }
        "github_logins" => {
            let mut m = Map::new();
            st.meta.insert(k.into(), json!({}));
            for item in split_list(v) {
                let (ts, ghl) = item.rsplit_once('=').unwrap_or(("", ""));
                if !item.contains('=') || ts.is_empty() || !GH_LOGIN.is_match(ghl) {
                    return die("github_logins: comma-separated <tailscale login>=<github login>");
                }
                m.insert(ts.into(), json!(ghl));
            }
            st.meta.insert(k.into(), Value::Object(m));
        }
        "page_wake" => {
            if v != "always" && v != "follow" {
                return die("page_wake: always (every page action wakes the thread that owns it, central included) or follow (central follows central_wake)");
            }
            st.meta.insert(k.into(), json!(v));
            log_change(st, &format!("page_wake set to {v}."));
        }
        "pr_owners" => {
            let mut m = Map::new();
            for item in split_list(v) {
                let (repo, dom) = item.rsplit_once('=').unwrap_or(("", ""));
                if !item.contains('=') || !OWNER_REPO.is_match(repo) || !DOMAIN.is_match(dom) {
                    return die("pr_owners: comma-separated <owner/repo>=<domain>, or *=<domain> for every repo; empty to clear");
                }
                m.insert(repo.into(), json!(dom));
            }
            if m.is_empty() {
                st.meta.remove(k);
            } else {
                st.meta.insert(k.into(), Value::Object(m));
            }
            log_change(
                st,
                &format!(
                    "pr_owners set to {}.",
                    if v.is_empty() { "none" } else { v }
                ),
            );
        }
        _ if RETIRED.contains(&k) => {
            return die(format!(
                "{k} is gone: a repo turns the page's Merge, Accept and Apply buttons on in its own {LABEL}"
            ));
        }
        "title" | "timezone" => {
            st.meta.insert(k.into(), json!(v));
        }
        "answerers" => {
            st.meta.insert(k.into(), json!(split_list(v)));
        }
        _ => {
            return die("config keys: title, timezone, answerers (comma-separated Tailscale logins), github_logins (comma-separated <tailscale login>=<github login>), central_wake (never|urgent|default), pr_owners (comma-separated <owner/repo>=<domain> or *=<domain>: a domain that owns PR work), page_wake (always|follow), central_pull (ask|hourly|hourly-until-idle), merge (person|class|auto), deploy (ask|auto), release (deploy|domain), guard (comma-separated risk classes)");
        }
    }
    Ok(())
}

fn or_null(meta: &Map<String, Value>, k: &str) -> Value {
    meta.get(k).cloned().unwrap_or(Value::Null)
}

fn or_default(meta: &Map<String, Value>, k: &str, d: &str) -> Value {
    meta.get(k).cloned().unwrap_or_else(|| json!(d))
}

pub fn config(a: Config, ctx: &Ctx) -> Res {
    let fields = pairs(&a.fields)?;
    let (mut res, proposed) = super::write(ctx, |st, _| {
        let mut proposed = vec![];
        for (k, v) in &fields {
            set_field(st, k, v, &mut proposed)?;
        }
        for k in RETIRED {
            st.meta.remove(k);
        }
        let mut res = Map::new();
        for k in [
            "title",
            "timezone",
            "answerers",
            "github_logins",
            "pr_owners",
        ] {
            res.insert(k.into(), or_null(&st.meta, k));
        }
        res.insert(
            "central_wake".into(),
            or_default(&st.meta, "central_wake", "default"),
        );
        res.insert(
            "central_pull".into(),
            or_default(&st.meta, "central_pull", "ask"),
        );
        res.insert(
            "page_wake".into(),
            or_default(&st.meta, "page_wake", "follow"),
        );
        res.extend(policy_of(&st.meta));
        Ok((res, proposed))
    })?;
    if !proposed.is_empty() {
        res.insert("awaiting_page".into(), Value::Array(proposed));
        res.insert("next".into(), json!("Each relaxation waits for the user to tap apply on the status page; run `podio build` and give them the link."));
    }
    out(&Value::Object(res));
    Ok(())
}

pub fn policy(a: Policy, ctx: &Ctx) -> Res {
    let res = super::write(ctx, |st, _| {
        let applied = apply_page_policies(st)?;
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
            made.push(propose_policy(st, k, v, default_of(k), true));
        }
        Ok(json!({"awaiting_page": made}))
    })?;
    out(&res);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decision(id: i64, answer: &str, by: &str, at: &str) -> Value {
        json!({"id": id, "title": "Relax", "via": "page", "by": by, "answer": answer,
               "answered_at": at, "policy": {"key": "merge", "on": {"apply": "auto", "keep class": "class"}}})
    }

    #[test]
    fn a_page_answer_by_an_answerer_applies_once_and_a_later_chat_change_supersedes_it() {
        let mut st = State::default();
        st.meta.insert("answerers".into(), json!(["a@x"]));
        st.list_mut(Collection::Decisions).extend([
            decision(1, "apply", "a@x", "2026-12-01T10:00:00+00:00"),
            decision(2, "apply", "intruder", "2026-12-01T11:00:00+00:00"),
        ]);
        assert_eq!(apply_page_policies(&mut st).unwrap(), vec![json!(1)]);
        assert_eq!(st.meta["merge"], "auto");
        assert_eq!(st.meta["policy_via"]["merge"]["via"], "page");
        assert_eq!(st.meta["policy_via"]["merge"]["decision"], 1);
        assert!(unconfirmed(&st.meta).is_empty());
        assert!(apply_page_policies(&mut st).unwrap().is_empty());

        st.list_mut(Collection::Decisions).push(decision(
            3,
            "keep class",
            "a@x",
            "2000-01-01T00:00:00+00:00",
        ));
        assert!(apply_page_policies(&mut st).unwrap().is_empty());
        assert_eq!(st.list(Collection::Decisions)[2]["superseded"], true);
        assert_eq!(st.meta["merge"], "auto");
    }

    #[test]
    fn a_loosened_value_set_from_chat_is_unconfirmed_but_guard_never_is() {
        let mut meta = Map::new();
        meta.insert("merge".into(), json!("auto"));
        meta.insert("guard".into(), json!([]));
        meta.insert("release".into(), json!("deploy"));
        assert_eq!(unconfirmed(&meta), vec!["merge"]);
    }
}
