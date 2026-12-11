//! Who may change what (spec/state.md, Actors and ownership), checked on the change itself.

use serde_json::Value;

use crate::store::{MetaChange, RecordChange};
use crate::{Actor, Collection, Error, State};

/// Thread fields a domain may set on its own roster entry; `updated` is the engine's stamp.
const DOMAIN_THREAD_FIELDS: [&str; 8] = [
    "state",
    "note",
    "outcome",
    "next",
    "parked_until",
    "waiting_on",
    "finished",
    "updated",
];
/// The `pr` fields that say what a PR waits for before it merges, and how GitHub took it (RFC-8).
const PR_WAITS: [&str; 3] = ["hold", "after", "handoff"];
/// Meta keys a domain's own writes touch: ids, and the wake state a message to central sets.
const DOMAIN_META: [&str; 3] = ["seq", "idle_since", "pull_needed_since"];
/// Meta keys the person changes from the page: policy.
const USER_META: [&str; 7] = [
    "seq",
    "merge",
    "deploy",
    "release",
    "guard",
    "policy_set",
    "policy_via",
];

/// Stamp decisions and todos a domain adds with its name as `domain` and `owner`.
pub(crate) fn stamp(actor: &Actor, before: &State, after: &mut State) -> Result<(), Error> {
    let Actor::Domain(dom) = actor else {
        return Ok(());
    };
    for coll in [Collection::Decisions, Collection::Todos] {
        let old: Vec<String> = before
            .list(coll)
            .iter()
            .enumerate()
            .map(|(i, d)| coll.key_of(d, i))
            .collect();
        for (i, item) in after.list_mut(coll).iter_mut().enumerate() {
            if old.contains(&coll.key_of(item, i)) {
                continue;
            }
            let Some(doc) = item.as_object_mut() else {
                continue;
            };
            match doc.get("domain") {
                None | Some(Value::Null) => {}
                Some(Value::String(d)) if d == dom => {}
                Some(other) => {
                    return Err(Error::denied(
                        actor,
                        format!("add a {} for {other}", coll.item()),
                    ))
                }
            }
            doc.insert("domain".into(), Value::String(dom.clone()));
            doc.insert("owner".into(), Value::String(dom.clone()));
        }
    }
    Ok(())
}

/// Event kinds the commands a domain or task runs write: gates, the guard, receipts, settlements,
/// audits, lessons and briefs (spec/state.md, Actors and ownership).
const AGENT_EVENTS: [&str; 19] = [
    "gate.state",
    "gate.triggered",
    "guard.denied",
    "guard.would_deny",
    "proof.receipt",
    "proof.verified",
    "proof.rejected",
    "settlement",
    "settlement.record",
    "task.refused",
    "audit.result",
    "audit.skipped",
    "audit.setup_failed",
    "audit.void",
    "domain.lesson",
    "steward.lesson",
    "brief",
    "pr.hold",
    "pr.after",
];

/// Whether `actor` may log an event of `kind` about `key` outside a record change.
pub(crate) fn check_event(actor: &Actor, kind: &str, key: Option<&str>) -> Result<(), Error> {
    let (Actor::Domain(_) | Actor::Task(_)) = actor else {
        return Ok(());
    };
    if !AGENT_EVENTS.contains(&kind) {
        return Err(Error::denied(actor, format!("log a {kind} event")));
    }
    match actor {
        Actor::Domain(dom) if kind.ends_with(".lesson") && key != Some(dom.as_str()) => Err(
            Error::denied(actor, format!("log a lesson for {}", key.unwrap_or("-"))),
        ),
        Actor::Domain(_) | Actor::Task(_)
            if kind == "brief" && key != Some(actor.to_string().as_str()) =>
        {
            Err(Error::denied(
                actor,
                format!("log a brief for {}", key.unwrap_or("-")),
            ))
        }
        _ => Ok(()),
    }
}

pub(crate) fn check(
    actor: &Actor,
    before: &State,
    metas: &[MetaChange<'_>],
    records: &[RecordChange<'_>],
) -> Result<(), Error> {
    if !matches!(actor, Actor::Central | Actor::Kit(_)) {
        if let Some(m) = metas.iter().find(|m| m.key == "seq") {
            let was = m.before.and_then(Value::as_i64).unwrap_or(0);
            if m.after.and_then(Value::as_i64).is_none_or(|now| now < was) {
                return Err(Error::denied(actor, "lower meta.seq"));
            }
        }
    }
    match actor {
        Actor::Central | Actor::Kit(_) => Ok(()),
        Actor::Task(_) => match (metas.first(), records.first()) {
            (Some(m), _) => Err(Error::denied(actor, format!("change meta.{}", m.key))),
            (_, Some(r)) => Err(Error::denied(
                actor,
                format!("change {} {}", r.coll.name(), r.key),
            )),
            _ => Ok(()),
        },
        Actor::User(login) => user(actor, login, before, metas, records),
        Actor::Domain(dom) => domain(actor, dom, before, metas, records),
    }
}

fn user(
    actor: &Actor,
    login: &str,
    before: &State,
    metas: &[MetaChange<'_>],
    records: &[RecordChange<'_>],
) -> Result<(), Error> {
    let answerer = before
        .meta
        .get("answerers")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(login)));
    if !answerer {
        return Err(Error::denied(actor, "act on the page: not in answerers"));
    }
    for m in metas {
        if !USER_META.contains(&m.key) {
            return Err(Error::denied(actor, format!("change meta.{}", m.key)));
        }
    }
    for r in records {
        let ok = match r.coll {
            Collection::Decisions | Collection::Todos => r.before.is_some() && r.after.is_some(),
            Collection::Changes => r.before.is_none(),
            Collection::Inbox => {
                r.before.is_none()
                    && r.after.and_then(|d| d.get("from")).and_then(Value::as_str)
                        == Some(format!("user (page, {login})").as_str())
            }
            _ => false,
        };
        if !ok {
            return Err(Error::denied(actor, what(r)));
        }
    }
    Ok(())
}

fn domain(
    actor: &Actor,
    dom: &str,
    before: &State,
    metas: &[MetaChange<'_>],
    records: &[RecordChange<'_>],
) -> Result<(), Error> {
    for m in metas {
        if !DOMAIN_META.contains(&m.key) {
            return Err(Error::denied(actor, format!("change meta.{}", m.key)));
        }
    }
    let is = |doc: Option<&Value>, field: &str| {
        doc.and_then(|d| d.get(field)).and_then(Value::as_str) == Some(dom)
    };
    for r in records {
        let ok = match r.coll {
            Collection::Threads => {
                r.before.is_some()
                    && r.after.is_some()
                    && is(r.before, "name")
                    && thread_fields_only(r)
            }
            Collection::Decisions | Collection::Todos => match (r.before, r.after) {
                (None, a) => is(a, "owner"),
                (b, None) => is(b, "owner"),
                (b, a) => is(b, "owner") && is(a, "owner") && same(b, a, "domain"),
            },
            Collection::Prs => pr(dom, before, r),
            Collection::Spend | Collection::Changes => {
                r.before.is_none() && (r.coll != Collection::Spend || is(r.after, "domain"))
            }
            Collection::Inbox => {
                r.before.is_none()
                    && r.after.and_then(|d| d.get("from")).and_then(Value::as_str)
                        == Some(actor.to_string().as_str())
            }
            Collection::Messages => {
                let field = |d: Option<&Value>, k: &str| {
                    d.and_then(|d| d.get(k))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                };
                let ask = |d: Option<&Value>| field(d, "kind").as_deref() == Some("ask");
                let me = actor.to_string();
                let to_central = |d: Option<&Value>| {
                    field(d, "to").is_some_and(|to| {
                        to == "central"
                            || before.list(Collection::Threads).iter().any(|t| {
                                t.get("name").and_then(Value::as_str) == Some(to.as_str())
                                    && t.get("tier").and_then(Value::as_str) == Some("central")
                            })
                    })
                };
                match (r.before, r.after) {
                    (_, None) => false,
                    (None, a) if ask(a) => field(a, "from").as_deref() == Some(me.as_str()),
                    (b, a) if ask(a) => {
                        ask(b)
                            && ["to", "from", "text", "summary", "sent"]
                                .iter()
                                .all(|k| field(b, k) == field(a, k))
                            && (field(b, "to").as_deref() == Some(dom)
                                || field(b, "from").as_deref() == Some(me.as_str()))
                    }
                    (b, a) => {
                        to_central(a) && b.is_none_or(|b| !ask(Some(b)) && to_central(Some(b)))
                    }
                }
            }
            Collection::Usage | Collection::Tasks | Collection::Deploys => {
                r.after.is_some()
                    && is(r.after, "domain")
                    && (r.before.is_none() || is(r.before, "domain"))
            }
            Collection::Risks | Collection::ObserveOff => false,
        };
        if !ok {
            return Err(Error::denied(actor, what(r)));
        }
    }
    Ok(())
}

fn pr(dom: &str, before: &State, r: &RecordChange<'_>) -> bool {
    let owner = |d: Option<&Value>| {
        d.and_then(|d| d.get("domain"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let mine_before = r
        .before
        .is_none_or(|b| owner(Some(b)).is_none_or(|o| o == dom));
    let Some(after) = r.after else {
        return r
            .before
            .is_some_and(|b| owner(Some(b)).as_deref() == Some(dom));
    };
    if let Some(b) = r.before {
        if b.get("handed_by").and_then(Value::as_str) == Some(dom)
            && only_changes(b, after, &PR_WAITS)
        {
            return true;
        }
    }
    if !mine_before {
        return false;
    }
    match owner(Some(after)) {
        Some(o) if o == dom => PR_WAITS.iter().all(|k| {
            r.before.and_then(|b| b.get(*k)) == after.get(*k)
                || after.get(*k).is_none_or(Value::is_null)
        }),
        Some(target) => {
            let repo = after
                .get("repo")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let owners = before.meta.get("pr_owners");
            let named = owners
                .and_then(|o| o.get(repo).or_else(|| o.get("*")))
                .and_then(Value::as_str);
            named == Some(target.as_str())
                && after.get("handed_by").and_then(Value::as_str) == Some(dom)
        }
        None => false,
    }
}

fn thread_fields_only(r: &RecordChange<'_>) -> bool {
    match (r.before, r.after) {
        (Some(b), Some(a)) => only_changes(b, a, &DOMAIN_THREAD_FIELDS),
        _ => false,
    }
}

/// Whether `a` differs from `b` only in `fields`.
fn only_changes(b: &Value, a: &Value, fields: &[&str]) -> bool {
    let (Some(b), Some(a)) = (b.as_object(), a.as_object()) else {
        return false;
    };
    let changed = a
        .iter()
        .filter(|(k, v)| b.get(*k) != Some(*v))
        .map(|(k, _)| k);
    let unset = b.keys().filter(|k| !a.contains_key(*k));
    changed.chain(unset).all(|k| fields.contains(&k.as_str()))
}

fn same(b: Option<&Value>, a: Option<&Value>, field: &str) -> bool {
    b.and_then(|d| d.get(field)) == a.and_then(|d| d.get(field))
}

fn what(r: &RecordChange<'_>) -> String {
    let verb = match (r.before, r.after) {
        (None, _) => "add",
        (_, None) => "remove",
        _ => "change",
    };
    format!("{verb} {} {}", r.coll.item(), r.key)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn add_inbox(actor: &Actor, item: &Value) -> Result<(), Error> {
        let r = RecordChange {
            coll: Collection::Inbox,
            key: "1".into(),
            before: None,
            after: Some(item),
        };
        check(actor, &State::default(), &[], &[r])
    }

    fn item(from: &str) -> Value {
        json!({"id": 1, "from": from, "kind": "fyi", "at": "2026-01-01T00:00:00Z", "summary": "s", "text": "t"})
    }

    #[test]
    fn domain_cannot_forge_a_kit_inbox_item() {
        let web = Actor::Domain("web".into());
        assert!(add_inbox(&web, &item("kit/messages")).is_err());
    }

    #[test]
    fn domain_cannot_forge_another_domains_inbox_item() {
        let web = Actor::Domain("web".into());
        assert!(add_inbox(&web, &item("domain/api")).is_err());
        assert!(add_inbox(&web, &json!({"id": 1, "kind": "fyi"})).is_err());
    }

    #[test]
    fn domain_adds_its_own_inbox_item() {
        let web = Actor::Domain("web".into());
        assert!(add_inbox(&web, &item("domain/web")).is_ok());
    }

    fn answerer(login: &str) -> State {
        let mut st = State::default();
        st.meta.insert("answerers".into(), json!([login]));
        st
    }

    #[test]
    fn user_adds_only_its_own_page_inbox_item() {
        let ann = Actor::User("ann".into());
        let add = |from: &str| {
            let it = item(from);
            let r = RecordChange {
                coll: Collection::Inbox,
                key: "1".into(),
                before: None,
                after: Some(&it),
            };
            check(&ann, &answerer("ann"), &[], &[r])
        };
        assert!(add("user (page, ann)").is_ok());
        for forged in ["kit/messages", "domain/web", "user (page, bob)", "user/ann"] {
            assert!(add(forged).is_err(), "{forged}");
        }
    }

    #[test]
    fn central_and_kit_add_any_inbox_item() {
        for actor in [Actor::Central, Actor::Kit("messages".into())] {
            assert!(add_inbox(&actor, &item("kit/messages")).is_ok());
            assert!(add_inbox(&actor, &item("domain/api")).is_ok());
        }
    }

    const URL: &str = "https://github.com/o/r/pull/41";

    fn handed() -> Value {
        json!({"url": URL, "repo": "o/r", "number": 41, "added": "2026-01-01T00:00:00Z",
               "class": "c", "domain": "prs", "handed_by": "web"})
    }

    fn change_pr(actor: &Actor, before: &Value, after: &Value) -> Result<(), Error> {
        let r = RecordChange {
            coll: Collection::Prs,
            key: URL.into(),
            before: Some(before),
            after: Some(after),
        };
        check(actor, &State::default(), &[], &[r])
    }

    fn with(base: &Value, k: &str, v: Value) -> Value {
        let mut d = base.clone();
        d[k] = v;
        d
    }

    fn without(base: &Value, k: &str) -> Value {
        let mut d = base.clone();
        d.as_object_mut().unwrap().remove(k);
        d
    }

    #[test]
    fn handing_domain_sets_and_clears_hold_and_after() {
        let web = Actor::Domain("web".into());
        let b = handed();
        let held = with(&b, "hold", json!({"until_pr": 39, "by": "domain/web"}));
        assert!(change_pr(&web, &b, &held).is_ok());
        assert!(change_pr(&web, &held, &b).is_ok());
        let after = with(&b, "after", json!([39, 40]));
        assert!(change_pr(&web, &b, &after).is_ok());
        assert!(change_pr(&web, &after, &b).is_ok());
    }

    #[test]
    fn handing_domain_writes_no_other_pr_field() {
        let web = Actor::Domain("web".into());
        let b = handed();
        for (k, v) in [
            ("class", json!("other")),
            ("domain", json!("web")),
            ("needs_person", json!(false)),
        ] {
            let mut a = with(
                &b,
                "hold",
                json!({"until": "2026-02-01T00:00:00Z", "by": "domain/web"}),
            );
            a[k] = v;
            assert!(change_pr(&web, &b, &a).is_err(), "{k}");
        }
        assert!(change_pr(&web, &b, &without(&b, "handed_by")).is_err());
    }

    #[test]
    fn another_domain_may_not_set_a_hold() {
        let api = Actor::Domain("api".into());
        let b = handed();
        assert!(change_pr(&api, &b, &with(&b, "after", json!([39]))).is_err());
    }

    #[test]
    fn pr_domain_clears_but_does_not_set_hold_or_after() {
        let prs = Actor::Domain("prs".into());
        let b = handed();
        let held = with(
            &with(&b, "hold", json!({"until_pr": 39, "by": "domain/web"})),
            "after",
            json!([39]),
        );
        assert!(change_pr(&prs, &held, &without(&held, "hold")).is_ok());
        assert!(change_pr(&prs, &held, &without(&held, "after")).is_ok());
        assert!(change_pr(&prs, &held, &with(&held, "title", json!("t"))).is_ok());
        assert!(change_pr(
            &prs,
            &b,
            &with(&b, "hold", json!({"until_pr": 1, "by": "domain/prs"}))
        )
        .is_err());
        assert!(change_pr(&prs, &held, &with(&held, "after", json!([39, 40]))).is_err());
        assert!(change_pr(
            &prs,
            &held,
            &with(&held, "hold", json!({"until_pr": 2, "by": "domain/prs"}))
        )
        .is_err());
    }

    #[test]
    fn central_sets_and_clears_hold_and_after() {
        let b = handed();
        let held = with(
            &with(&b, "hold", json!({"until_pr": 39, "by": "central"})),
            "after",
            json!([39]),
        );
        assert!(change_pr(&Actor::Central, &b, &held).is_ok());
        assert!(change_pr(&Actor::Central, &held, &b).is_ok());
    }

    #[test]
    fn domains_log_pr_hold_and_after_events() {
        let web = Actor::Domain("web".into());
        assert!(check_event(&web, "pr.hold", Some(URL)).is_ok());
        assert!(check_event(&web, "pr.after", Some(URL)).is_ok());
    }
}
