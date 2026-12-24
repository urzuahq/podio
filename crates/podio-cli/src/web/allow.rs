//! "Always allow": the page-set rules `approvals.allow.<kind>.<class>` and what they do. A rule
//! is saved only from the page with a fresh step-up bound to its exact text, and revoked there
//! with a session. While one stands, the merge watch approves each new Approve card of its class
//! through Approve's own path, at the pinned head, and never merges.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use podio_state::{Actor, State};
use serde_json::{json, Value};

use super::actions::{no, step_up_required, Outcome};
use super::auth::StepUp;
use super::merge::{self, Auth};
use super::merge_gh as gh;
use super::App;
use crate::machine::security::{self, Change, ALLOW_PREFIX};
use crate::records::clock;
use crate::records::common::{is_set, now, py_str, text};
use crate::records::page::{self, Github};

/// The one kind a rule may allow: approving an Approve card at its pinned head, which never merges.
const KINDS: [&str; 1] = ["approve"];

/// Approve cards the watch already acted on under a rule, by scope, todo and head.
static TRIED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// `(kind, class)` of a rule's key, when it names a kind rules may allow.
fn parse_key(key: &str) -> Option<(&str, &str)> {
    let (kind, class) = key.strip_prefix(ALLOW_PREFIX)?.split_once('.')?;
    let well_formed = (1..=40).contains(&class.len())
        && class
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c));
    (KINDS.contains(&kind) && well_formed).then_some((kind, class))
}

/// Why a class may never have a rule: one that needs a person, or that podio can't name.
fn refused_class(st: &State, class: &str) -> Option<String> {
    if matches!(class, "unknown" | "unclassified") {
        return Some(format!(
            "class {class} needs a person; it can't be always allowed"
        ));
    }
    page::guarded(st)
        .iter()
        .any(|g| g == class)
        .then(|| format!("class {class} is guarded; only the person approves it, one at a time"))
}

/// The exact rule the page shows before saving it, and stores.
pub(super) fn rule_text(class: &str, gh_login: &str) -> String {
    format!(
        "Always approve class {class} PRs at their pinned head as {gh_login}; never merges; revoke under Security settings"
    )
}

fn stamp(key: &str) -> String {
    format!("policy:{key}")
}

/// Whether this `/security/set` body saves a rule, which always needs a fresh step-up.
pub(super) fn saves(body: &Value) -> bool {
    text(body, "key").is_some_and(|k| k.starts_with(ALLOW_PREFIX))
        && body.get("value") != Some(&json!("off"))
}

/// `POST /security/set {key: approvals.allow.<kind>.<class>, value: on|off, rule?}`. Saving
/// (`on`) needs the step-up `stepped` made for this exact body, whose `rule` must be the text the
/// server would store; revoking (`off`) needs only a session.
pub(super) fn set(
    app: &App,
    login: &str,
    body: &Value,
    has_session: bool,
    stepped: Option<&StepUp>,
) -> Outcome {
    let key = text(body, "key").unwrap_or_default();
    if !has_session {
        return (
            401,
            json!({"error": "sign in with your passkey", "auth": "required"}),
        );
    }
    let Some((_, class)) = parse_key(key) else {
        return (
            403,
            json!({"error": format!("{key}: name approvals.allow.approve.<class>"), "auth": "failed"}),
        );
    };
    let rule = &key[ALLOW_PREFIX.len()..];
    let scope = app.scope.as_str();
    let (old, new, auth) = match body.get("value").and_then(Value::as_str) {
        Some("off") => match security::put_allow(scope, rule, None) {
            Ok(old) => (old, Value::Null, "passkey"),
            Err(e) => return no(500, e),
        },
        Some("on") => {
            let Some(su) = stepped.filter(|s| s.window_at.is_none()) else {
                return step_up_required("an always-allow rule is saved only with your passkey");
            };
            let st = match merge::read(app) {
                Ok(s) => s,
                Err(o) => return o,
            };
            if let Some(why) = refused_class(&st, class) {
                return (403, json!({"error": why, "auth": "failed"}));
            }
            let me = match merge::answering_as_central(&st, login) {
                Ok(m) => m,
                Err(o) => return o,
            };
            let want = rule_text(class, &me);
            if text(body, "rule") != Some(want.as_str()) {
                return (
                    409,
                    json!({"error": "the rule changed; reload the page", "rule": want}),
                );
            }
            let mut record = json!({"kind": "approve", "class": class, "rule": want, "by": login,
                                "as": me, "at": now(), "auth": su.auth(),
                                "stepup_passkey": su.credential});
            super::broker::hold(&mut record);
            match security::put_allow(scope, rule, Some(record.clone())) {
                Ok(old) => (old, record, su.auth()),
                Err(e) => return no(500, e),
            }
        }
        _ => {
            return (
                403,
                json!({"error": format!("{key}: on or off"), "auth": "failed"}),
            )
        }
    };
    if old != new {
        let change = Change {
            key,
            old: &old,
            new: &new,
            scope: Some(scope),
            via: "page",
            auth,
            passkey: stepped.map(|s| s.credential.as_str()),
        };
        security::log_as(&app.ctx, &Actor::User(login.to_string()), &change);
    }
    (
        200,
        json!({"key": key, "from": old, "to": new, "scope": scope, "auth": auth}),
    )
}

/// The scope's rules as the settings panel lists them, each with its key.
pub(super) fn listed(app: &App) -> Value {
    Value::Array(
        security::allow_rules(&app.scope)
            .into_iter()
            .map(|(k, mut r)| {
                r["key"] = json!(format!("{ALLOW_PREFIX}{k}"));
                r
            })
            .collect(),
    )
}

/// Adds `allow: {key, rule}` to each Approve card whose class may have a rule and has none yet.
pub(super) fn add(app: &App, doc: &mut Value) {
    let Some(me) = gh::gh_login() else { return };
    let Ok(st) = merge::read(app) else { return };
    let rules = security::allow_rules(&app.scope);
    let Some(cards) = doc.get_mut("cards").and_then(Value::as_array_mut) else {
        return;
    };
    for c in cards.iter_mut() {
        if c["kind"] != "merge" || !is_set(c["merge"].get("approve_only")) {
            continue;
        }
        let Some(class) = text(c, "class").map(str::to_string) else {
            continue;
        };
        let key = format!("{ALLOW_PREFIX}approve.{class}");
        if c["override_ok"] != true
            || parse_key(&key).is_none()
            || refused_class(&st, &class).is_some()
            || rules.contains_key(&format!("approve.{class}"))
        {
            continue;
        }
        c["allow"] = json!({"key": key, "rule": rule_text(&class, &me)});
    }
}

/// Approves each open Approve card a standing rule covers, as the rule's setter through
/// Approve's own path: GitHub read fresh at the pinned head, nothing red, blocked or unread,
/// no gate blocking, and once per todo and head.
pub(super) fn watch(app: &App, did: &mut Vec<Value>) {
    if security::allow_rules(&app.scope).is_empty() {
        return;
    }
    let Ok(store) = app.ctx.open_read_only() else {
        return;
    };
    let Ok(doc) = page::build(&store, clock::now_secs(), Github::Off) else {
        return;
    };
    let Ok(st) = merge::read(app) else { return };
    for c in doc["cards"].as_array().into_iter().flatten() {
        let m = &c["merge"];
        if c["kind"] != "merge"
            || !is_set(m.get("approve_only"))
            || c["override_ok"] != true
            || merge::rate_held(m).is_some()
            || super::fell::over_at_head(m)
            || is_set(c.get("waits_on"))
        {
            continue;
        }
        let Some(class) = text(c, "class") else {
            continue;
        };
        if refused_class(&st, class).is_some() {
            continue;
        }
        let id = py_str(c.get("todo"));
        let (Some(url), Some(head)) = (text(m, "url"), text(m, "head")) else {
            continue;
        };
        let tried = merge::scoped(app, &format!("{id}@{head}"));
        if TRIED.lock().map_or(true, |t| t.contains(&tried)) {
            continue;
        }
        // Re-read each time so a revoke stops the very next approval.
        let rules = security::allow_rules(&app.scope);
        let Some(rule) = rules.get(&format!("approve.{class}")) else {
            continue;
        };
        if !merge::due(
            merge::scoped(app, &format!("allow:{id}")),
            merge::await_every(),
        ) {
            continue;
        }
        let check = merge::check_of(m, &gh::requirements(url, head), &app.scope);
        let unread = check["checks_running"]
            .as_array()
            .is_some_and(|r| r.iter().any(|x| py_str(Some(x)).ends_with("(unread)")));
        if merge::red_or_blocked(&check) || unread {
            continue;
        }
        // A rule approves only as the gh login it names; another login means asking again.
        if text(rule, "as") != gh::gh_login().as_deref() {
            continue;
        }
        let by = py_str(rule.get("by"));
        let key = format!("{ALLOW_PREFIX}approve.{class}");
        // The person signed this very rule: its class's key, turned on.
        let signed = |a: &Value| a["key"] == key.as_str() && a["value"] == "on";
        let expect = super::broker::Expect {
            scope: &app.scope,
            kinds: super::broker::RULES,
            task: None,
            action: &signed,
        };
        let _on = match super::broker::on_behalf(rule, &by, &expect) {
            Ok(g) => g,
            Err(why) => {
                eprintln!("podio serve: not approving task {id} by rule: {why}");
                continue;
            }
        };
        let stamp = stamp(&key);
        // An attempt that didn't approve is retried every 4 watch periods (two minutes live).
        if !merge::due(
            merge::scoped(app, &format!("allow-try:{id}@{head}")),
            merge::await_every() * 4,
        ) {
            continue;
        }
        // The GitHub reads above take seconds; a revoke or change made meanwhile wins.
        if security::allow_rules(&app.scope).get(&format!("approve.{class}")) != Some(rule) {
            continue;
        }
        let Ok(kept) = merge::merge_todo(&st, &id).map(|mt| merge::Given::now(&mt)) else {
            continue;
        };
        if (kept.url.as_str(), kept.head.as_str(), kept.class.as_str()) != (url, head, class) {
            continue;
        }
        let tap = merge::Tap {
            id: &id,
            bound: merge::Bound::Given(&kept),
            head: Some(head),
        };
        let out = merge::approve_todo_now(app, &tap, &by, &[], &Auth::policy(&stamp));
        if out.0 != 200 {
            continue;
        }
        if let Ok(mut t) = TRIED.lock() {
            t.insert(tried);
        }
        did.push(json!({"todo": c["todo"], "allowed": key, "status": out.0}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_names_the_approve_kind_and_a_plain_class() {
        assert_eq!(
            parse_key("approvals.allow.approve.standard"),
            Some(("approve", "standard"))
        );
        assert!(parse_key("approvals.allow.merge.standard").is_none());
        assert!(parse_key("approvals.allow.approve.").is_none());
        assert!(parse_key("approvals.allow.approve.Std x").is_none());
        assert!(parse_key("approvals.allow.approve.a.b").is_none());
        assert!(parse_key("page_auth").is_none());
    }

    #[test]
    fn guarded_unknown_and_unclassified_classes_are_refused() {
        let st = State::default();
        for c in ["protected", "guarded", "unknown", "unclassified"] {
            assert!(refused_class(&st, c).is_some(), "{c}");
        }
        assert!(refused_class(&st, "standard").is_none());
    }

    #[test]
    fn saving_is_told_apart_from_revoking() {
        let k = "approvals.allow.approve.standard";
        assert!(saves(&json!({"key": k, "value": "on"})));
        assert!(!saves(&json!({"key": k, "value": "off"})));
        assert!(!saves(&json!({"key": "page_auth", "value": "off"})));
    }
}
