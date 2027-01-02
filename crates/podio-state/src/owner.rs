//! Who may change what (spec/state.md, Actors and ownership), checked on the change itself.

use serde_json::Value;

use crate::direct;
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
/// Meta keys a domain's own writes touch: ids, the wake state a message to central sets, and the
/// list [`withdrawn`] writes itself.
const DOMAIN_META: [&str; 4] = ["seq", "idle_since", "pull_needed_since", WITHDRAWN];
/// Meta keys the person changes from the page: policy, and the skill pins it confirms (RFC-9).
const USER_META: [&str; 8] = [
    "seq",
    "merge",
    "deploy",
    "release",
    "guard",
    "policy_set",
    "policy_via",
    "skills",
];

/// Stamp decisions and todos a domain adds with its name as `domain` and `owner`.
pub(crate) fn stamp(actor: &Actor, before: &State, after: &mut State) -> Result<(), Error> {
    withdrawn(actor, before, after);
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

/// The PR an open Merge or Approve card asks the person for.
fn card_url(t: &Value) -> Option<&str> {
    let settled = ["done_at", "skipped_at"]
        .iter()
        .any(|k| t.get(*k).is_some_and(|v| !v.is_null()));
    t.get("merge")
        .and_then(|m| m.get("url"))
        .and_then(Value::as_str)
        .filter(|_| !settled)
}

/// The store's own list of the PRs, open on GitHub, whose last open card a domain took away.
const WITHDRAWN: &str = "withdrawn";

/// Keeps `meta.withdrawn`, undoing what any write did to it. Another write than the person's drops
/// the PRs that ended or have an open card again.
fn withdrawn(actor: &Actor, before: &State, after: &mut State) {
    let was = before.meta.get(WITHDRAWN);
    let mut list: Vec<Value> = was.and_then(Value::as_array).cloned().unwrap_or_default();
    if let Actor::Domain(dom) = actor {
        for t in before.list(Collection::Todos) {
            let Some(url) = card_url(t) else { continue };
            let title = t.get("title").and_then(Value::as_str).unwrap_or("untitled");
            list.retain(|w| w.get("url").and_then(Value::as_str) != Some(url));
            list.push(
                serde_json::json!({"url": url, "domain": dom, "title": title,
                "at": crate::now()}),
            );
        }
    }
    if matches!(actor, Actor::Domain(_) | Actor::Central | Actor::Kit(_)) {
        list.retain(|w| {
            let url = w.get("url").and_then(Value::as_str).unwrap_or_default();
            let ended = after
                .get(Collection::Prs, url)
                .and_then(|p| p.get("state"))
                .and_then(Value::as_str)
                .is_some_and(|s| matches!(s, "merged" | "closed"));
            let carded = |t: &Value| card_url(t) == Some(url);
            !ended && !after.list(Collection::Todos).iter().any(carded)
        });
    }
    if list.is_empty() {
        after.meta.shift_remove(WITHDRAWN);
    } else {
        after.meta.insert(WITHDRAWN.into(), Value::Array(list));
    }
}

/// What the page and GitHub make of a card: a domain's re-card drops these, and it sets none.
const CARD_PROGRESS: [&str; 5] = [
    "queued",
    "auto",
    "awaiting",
    "rate_limited",
    "queue_ejected",
];

/// Whether a domain's change to a card leaves alone what the page and GitHub made of it.
fn keeps_progress(before: Option<&Value>, after: Option<&Value>) -> bool {
    let of = |d: Option<&Value>, k: &str| {
        d.and_then(|d| d.get("merge"))
            .and_then(|m| m.get(k))
            .cloned()
    };
    CARD_PROGRESS.iter().all(|k| {
        let now = of(after, k);
        now.is_none() || now == of(before, k)
    })
}

/// Event kinds the commands a domain or task runs write: gates, the guard, receipts, settlements,
/// audits, lessons, briefs and what a direct send was refused or would be (spec/state.md, Actors
/// and ownership).
const AGENT_EVENTS: [&str; 26] = [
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
    "pr.review",
    "pr.agent_merge",
    "message.refused",
    "message.escalated",
    "message.would_allow",
    "message.would_refuse",
    "message.would_route_around",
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

/// The domain an actor's name stands for: its own, a task's by the domain it works for.
fn acts_for<'a>(name: &'a str, st: &'a State) -> &'a str {
    let Some(task) = name.strip_prefix("task/") else {
        return name.strip_prefix("domain/").unwrap_or(name);
    };
    if st.get(Collection::Threads, task).is_some() {
        return task;
    }
    st.get(Collection::Tasks, task)
        .and_then(|t| t.get("domain"))
        .and_then(Value::as_str)
        .unwrap_or(task)
}

/// A receipt as the store first recorded it, and everyone who proved it, the first one first.
pub(crate) type Recorded = Option<(Vec<String>, Value)>;

/// Whether `copy` is the receipt `first`, its signature left out or the same.
pub(crate) fn same_receipt(first: &Value, copy: &Value) -> bool {
    let (Some(first), Some(copy)) = (first.as_object(), copy.as_object()) else {
        return false;
    };
    let keys = first.keys().chain(copy.keys());
    let same = |k: &String| first.get(k) == copy.get(k);
    keys.filter(|k| *k != "signature" || copy.contains_key(*k))
        .all(same)
}

/// Whether `actor` may log an event of `kind` about the receipt, settlement, task or PR `key`: a
/// domain or task only about its own. `first` gives a receipt's first record and its provers. Ownership is read
/// from the records and from who logged what; the payload only names more that must be owned.
pub(crate) fn check_about(
    actor: &Actor,
    (kind, key): (&str, Option<&str>),
    payload: &Value,
    st: &State,
    first: &dyn Fn(&str) -> Result<Recorded, Error>,
) -> Result<(), Error> {
    if !matches!(actor, Actor::Domain(_) | Actor::Task(_)) {
        return Ok(());
    }
    let name = actor.to_string();
    let me = acts_for(&name, st);
    let about = key.unwrap_or("-");
    let deny = |why: &str| {
        Err(Error::denied(
            actor,
            format!("log {kind} about {about}: {why}"),
        ))
    };
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let owns = |row: &Value| row.get("domain").and_then(Value::as_str) == Some(me);
    let proved = |by: &[String]| by.iter().any(|b| acts_for(b, st) == me);
    let may_use = |recorder: &str, receipt: &Value| {
        if acts_for(recorder, st) == me {
            return true;
        }
        let of = |k: &str| receipt.get(k).filter(|v| v.is_string());
        let central = recorder == "central";
        let by_pr = st.list(Collection::Prs).iter().any(|p| {
            let had = |d: &str| {
                p.get("handed_by").and_then(Value::as_str) == Some(d)
                    || p.get("past_owners")
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.iter().any(|o| o == d))
            };
            owns(p)
                && of("repo").is_some_and(|r| p.get("repo") == Some(r))
                && (if central {
                    of("commit").is_some_and(|c| p.get("head") == Some(c))
                } else {
                    had(acts_for(recorder, st))
                })
        });
        by_pr
            || central
                && st.list(Collection::Tasks).iter().any(|t| {
                    let d = t.get("deliverable");
                    owns(t)
                        && of("commit").is_some_and(|c| d.and_then(|d| d.get("head")) == Some(c))
                        && of("repo").is_some_and(|r| d.and_then(|d| d.get("repo")) == Some(r))
                })
    };
    let mine = |by: &[String], receipt: &Value| by.iter().any(|b| may_use(b, receipt));
    match kind {
        "audit.void" => deny("only central voids an audit"),
        "proof.receipt" => match first(about)? {
            Some((by, first))
                if !proved(&by)
                    && !same_receipt(&first, payload.get("receipt").unwrap_or(&Value::Null)) =>
            {
                deny(&format!("{} recorded it, and this copy differs", by[0]))
            }
            _ => Ok(()),
        },
        _ if kind.starts_with("audit.") || kind.starts_with("proof.") => {
            let Some((by, receipt)) = first(about)? else {
                return deny("no such receipt is recorded");
            };
            if !mine(&by, &receipt) {
                return deny(&format!(
                    "{} recorded it, and it is for no task or PR of {me}; prove it again at the PR's head",
                    by[0]
                ));
            }
            if text(payload, "receipt").is_some_and(|r| r != about) {
                return deny("its payload names another receipt");
            }
            if kind == "audit.result" && text(payload, "agent").is_some_and(|a| !by.contains(&a)) {
                return deny(&format!("{} recorded it, not the agent it names", by[0]));
            }
            Ok(())
        }
        "settlement" | "settlement.record" => {
            let settled = payload.get("settlement").unwrap_or(&Value::Null);
            let named = [text(payload, "task"), text(settled, "task")];
            if kind == "settlement" && named.iter().flatten().any(|t| t != about) {
                return deny("its payload names another task");
            }
            let mut own = false;
            for task in named.iter().flatten().map(String::as_str).chain([about]) {
                match st.get(Collection::Tasks, task) {
                    Some(row) if !owns(row) => {
                        return deny(&format!("task {task} is another domain's"));
                    }
                    row => own |= row.is_some(),
                }
            }
            if own {
                return Ok(());
            }
            let agents = [settled.get("agent"), payload.get("executor")];
            for id in agents.into_iter().flatten().filter_map(|a| text(a, "id")) {
                let mut parts = id.splitn(3, '/');
                let (tier, who) = (parts.next(), parts.next().unwrap_or_default());
                if !matches!(tier, Some("domain" | "task")) {
                    continue;
                }
                let of = format!("{}/{who}", tier.unwrap_or_default());
                let domain = acts_for(&of, st);
                if domain != me && st.get(Collection::Threads, domain).is_some() {
                    return deny(&format!("its agent {id} works for {domain}"));
                }
            }
            let cited = settled.get("receipts").and_then(Value::as_array);
            for id in cited.into_iter().flatten().filter_map(Value::as_str) {
                if let Some((by, receipt)) = first(id)? {
                    if !mine(&by, &receipt) {
                        return deny(&format!("it cites {id}, which {} recorded", by[0]));
                    }
                }
            }
            Ok(())
        }
        "task.refused" => match st.get(Collection::Tasks, about) {
            Some(row) if !owns(row) => deny("the task is another domain's"),
            _ => Ok(()),
        },
        "gate.state" | "gate.triggered" | "pr.agent_merge" | "pr.hold" | "pr.after" => {
            let waits = matches!(kind, "pr.hold" | "pr.after");
            let ok = st.get(Collection::Prs, about).is_some_and(|p| {
                owns(p) || waits && p.get("handed_by").and_then(Value::as_str) == Some(me)
            });
            if !ok {
                return deny(&format!("it is no tracked PR of {me}"));
            }
            if ["url", "pr"]
                .iter()
                .any(|k| text(payload, k).is_some_and(|u| u != about))
            {
                return deny("its payload names another PR");
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Whether `actor` may log `pr.review` for the PR `key`: only central or a domain other than the
/// PR's owner, an earlier one or the domain that handed it over, and nobody while the PR has no
/// owner. A task is its domain's worker, so it never reviews.
pub(crate) fn check_review(actor: &Actor, st: &State, key: Option<&str>) -> Result<(), Error> {
    let pr = st
        .list(Collection::Prs)
        .iter()
        .find(|p| key.is_some() && p.get("url").and_then(Value::as_str) == key);
    let field = |k: &str| {
        pr.and_then(|p| p.get(k))
            .and_then(Value::as_str)
            .filter(|d| !d.is_empty())
    };
    let owned = |d: &str| {
        pr.and_then(|p| p.get("past_owners"))
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|o| o == d))
    };
    let independent = match actor {
        Actor::Central => true,
        Actor::Domain(d) => {
            field("domain") != Some(d.as_str())
                && field("handed_by") != Some(d.as_str())
                && !owned(d)
        }
        _ => false,
    };
    if field("domain").is_some() && independent {
        Ok(())
    } else {
        Err(Error::denied(
            actor,
            format!(
                "review {}: not an independent reviewer of a tracked PR with an owner",
                key.unwrap_or("-")
            ),
        ))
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
        if m.key == "skills" && !raises_pins_only(m.before, m.after) {
            return Err(Error::denied(
                actor,
                "change meta.skills other than raising a pin's version",
            ));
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

/// Whether a change to `meta.skills` only sets `<name>.pin` entries to a higher version.
fn raises_pins_only(before: Option<&Value>, after: Option<&Value>) -> bool {
    let obj = |v: Option<&Value>| v.and_then(Value::as_object).cloned();
    let b = obj(before).unwrap_or_default();
    let Some(a) = obj(after) else {
        return false;
    };
    let names: std::collections::BTreeSet<String> = b.keys().chain(a.keys()).cloned().collect();
    names.iter().all(|n| {
        let (was, now) = (b.get(n), a.get(n));
        if was == now {
            return true;
        }
        let rest = |v: Option<&Value>| {
            let mut m = v.and_then(Value::as_object).cloned().unwrap_or_default();
            let pin = m.remove("pin");
            (m, pin)
        };
        let ((wr, wp), (nr, np)) = (rest(was), rest(now));
        let version = |p: &Option<Value>| {
            p.as_ref()
                .and_then(|p| p.get("version"))
                .and_then(Value::as_u64)
        };
        wr == nr && version(&np).is_some_and(|v| version(&wp).is_none_or(|w| v > w))
    })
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
            Collection::Decisions | Collection::Todos => {
                keeps_progress(r.before, r.after)
                    && match (r.before, r.after) {
                        (None, a) => is(a, "owner"),
                        (b, None) => is(b, "owner"),
                        (b, a) => {
                            is(b, "owner")
                                && (is(a, "owner") && same(b, a, "domain")
                                    || hands_card(r, records))
                        }
                    }
            }
            Collection::Prs => pr(dom, before, r),
            Collection::Spend | Collection::Changes => {
                r.before.is_none() && (r.coll != Collection::Spend || is(r.after, "domain"))
            }
            Collection::Inbox => {
                r.before.is_none()
                    && r.after.and_then(|d| d.get("from")).and_then(Value::as_str)
                        == Some(actor.to_string().as_str())
            }
            Collection::Messages => message(dom, &actor.to_string(), before, r),
            Collection::Tasks => {
                r.before.is_none_or(|b| is(Some(b), "domain"))
                    && r.after.is_none_or(|a| is(Some(a), "domain"))
                    && task(r.before, r.after)
            }
            Collection::Usage | Collection::Deploys => {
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

/// Whether a change only gives an open card the owner its PR gets in the same write, which is
/// checked as a change to the PR.
fn hands_card(r: &RecordChange<'_>, records: &[RecordChange<'_>]) -> bool {
    let (Some(b), Some(a)) = (r.before, r.after) else {
        return false;
    };
    let Some(url) = card_url(b) else {
        return false;
    };
    let pr = records
        .iter()
        .find(|p| p.coll == Collection::Prs && p.key == url);
    let owner = |p: Option<&Value>| p.and_then(|p| p.get("domain")).cloned();
    let Some((was, now)) = pr.map(|p| (owner(p.before), owner(p.after))) else {
        return false;
    };
    let mut want = b.clone();
    for k in ["domain", "owner"] {
        want[k] = now.clone().unwrap_or_default();
    }
    was != now && now.is_some_and(|n| n.is_string()) && *a == want
}

/// Fields fixed once a message is sent, beyond today's ask rule.
const SENT_FIELDS: [&str; 5] = ["chain", "depth", "reply_to", "woke", "wake_asked"];
/// What the addressee of a message may set on it: the answer, and reading it.
const ANSWER_FIELDS: [&str; 3] = ["replied_at", "reply_id", "read_at"];
/// What the sender of an undelivered message may set on it by resending it.
const RESEND_FIELDS: [&str; 5] = ["delivered", "delivered_at", "route", "error", "retry"];

fn message(dom: &str, me: &str, before: &State, r: &RecordChange<'_>) -> bool {
    fn field<'a>(d: Option<&'a Value>, k: &str) -> Option<&'a str> {
        d.and_then(|d| d.get(k)).and_then(Value::as_str)
    }
    let ask = |d: Option<&Value>| field(d, "kind") == Some("ask");
    let to_central =
        |d: Option<&Value>| field(d, "to").is_some_and(|to| direct::is_central(before, to));
    match (r.before, r.after) {
        (_, None) => false,
        (None, Some(a)) => {
            if (ask(Some(a)) || !to_central(Some(a)) || a.get("reply_to").is_some())
                && field(Some(a), "from") != Some(me)
            {
                return false;
            }
            if direct::CENTRAL_FIELDS.iter().any(|k| a.get(*k).is_some()) {
                return false;
            }
            let v = direct::judge(before, a, crate::time::secs());
            v.enforced(direct::mode(&before.meta)).is_ok()
        }
        (Some(b), Some(a)) => {
            let unchanged = |keys: &[&str]| keys.iter().all(|k| b.get(*k) == a.get(*k));
            if !unchanged(&SENT_FIELDS) || !unchanged(&direct::CENTRAL_FIELDS) {
                return false;
            }
            if ask(Some(a)) {
                return ask(Some(b))
                    && unchanged(&["to", "from", "text", "summary", "sent"])
                    && (field(Some(b), "to") == Some(dom) || field(Some(b), "from") == Some(me));
            }
            if ask(Some(b)) {
                return false;
            }
            if to_central(Some(a)) && to_central(Some(b)) {
                return true;
            }
            let (Some(bo), Some(ao)) = (b.as_object(), a.as_object()) else {
                return false;
            };
            let changed: Vec<&str> = ao
                .iter()
                .filter(|(k, v)| bo.get(*k) != Some(*v))
                .map(|(k, _)| k.as_str())
                .chain(
                    bo.keys()
                        .filter(|k| !ao.contains_key(*k))
                        .map(String::as_str),
                )
                .collect();
            let only = |allowed: &[&str]| changed.iter().all(|k| allowed.contains(k));
            (field(Some(b), "to") == Some(dom) && only(&ANSWER_FIELDS))
                || (field(Some(b), "from") == Some(me)
                    && b.get("delivered") == Some(&Value::Bool(false))
                    && only(&RESEND_FIELDS))
        }
    }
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
        return r.before.is_some_and(|b| {
            owner(Some(b)).as_deref() == Some(dom)
                && b.get("user_class").is_none_or(Value::is_null)
                && b.get("garita").and_then(|g| g.get("source")) != Some(&"recorded".into())
        });
    };
    if !keeps_verdict(r.before, after)
        || !keeps_facts(r.before, after)
        || !keeps_name(r.before, after)
    {
        return false;
    }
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
        Some(o) if o == dom => {
            same(r.before, Some(after), "handed_by")
                && PR_WAITS.iter().all(|k| {
                    same(r.before, Some(after), k) || after.get(*k).is_none_or(Value::is_null)
                })
        }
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

/// The `pr` fields that decide who merges it. Central, the page and the command that asks garita
/// write them; a domain's own row starts as the person's.
const PR_VERDICT: [&str; 6] = [
    "class",
    "user_class",
    "needs_person",
    "garita",
    "files",
    "overridden",
];

/// The `pr` fields read from GitHub, which decide what another PR's `after` or `hold` still waits
/// on, whether the PR is on the person's page and which receipts are for its head.
const PR_FACTS: [&str; 3] = ["state", "merged_at", "head"];

/// Puts in `garita.by` who gave a PR's verdict: the actor of the write that last changed it. The
/// page names itself there when it takes a verdict as its own, and any other `by` is undone.
pub(crate) fn verdict_by(actor: &Actor, was: Option<&Value>, pr: &mut Value) {
    let by = |p: Option<&Value>| p.and_then(|p| p.get("garita")?.get("by")).cloned();
    let core = |p: Option<&Value>| {
        let mut garita = p.and_then(|p| p.get("garita")).cloned();
        if let Some(Value::Object(g)) = &mut garita {
            g.shift_remove("by");
        }
        let of = |k: &str| p.and_then(|p| p.get(k)).cloned();
        (of("class"), of("needs_person"), garita)
    };
    let (old, given) = (by(was), by(Some(pr)));
    let page = matches!(actor, Actor::Kit(k) if k == "page");
    let own = Some(Value::String(actor.to_string()));
    let now = if page && given == own {
        own
    } else if page || was.is_some() && core(was) == core(Some(pr)) {
        old
    } else {
        own
    };
    let Some(g) = pr.get_mut("garita").and_then(Value::as_object_mut) else {
        return;
    };
    match now {
        Some(v) => g.insert("by".into(), v),
        None => g.shift_remove("by"),
    };
}

/// Whether a domain's change leaves what GitHub said alone.
fn keeps_facts(before: Option<&Value>, after: &Value) -> bool {
    let set =
        |d: Option<&Value>, k: &str| d.and_then(|d| d.get(k)).filter(|v| !v.is_null()).cloned();
    PR_FACTS
        .iter()
        .all(|k| set(before, k) == set(Some(after), k))
}

/// Whether a domain's change leaves which PR the row is: a row it adds is the PR its URL names.
fn keeps_name(before: Option<&Value>, after: &Value) -> bool {
    if before.is_some() {
        return ["repo", "number"]
            .iter()
            .all(|k| same(before, Some(after), k));
    }
    let text = |k: &str| after.get(k).and_then(Value::as_str).unwrap_or_default();
    let number = after.get("number").and_then(Value::as_u64).unwrap_or(0);
    text("url")
        .strip_prefix(&format!(
            "https://github.com/{}/pull/{number}",
            text("repo")
        ))
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// Whether a domain's change leaves the verdict alone, and skips no gate but by the gate's rule.
fn keeps_verdict(before: Option<&Value>, after: &Value) -> bool {
    let verdict = match before {
        Some(_) => PR_VERDICT.iter().all(|k| same(before, Some(after), k)),
        None => {
            after.get("class").and_then(Value::as_str) == Some("unknown")
                && after.get("needs_person") == Some(&Value::Bool(true))
                && PR_VERDICT
                    .iter()
                    .filter(|k| !["class", "needs_person"].contains(k))
                    .all(|k| after.get(*k).is_none())
        }
    };
    let gates = |d: Option<&Value>| {
        d.and_then(|d| d.get("gates"))
            .and_then(Value::as_object)
            .cloned()
    };
    let was = gates(before).unwrap_or_default();
    verdict
        && gates(Some(after)).unwrap_or_default().iter().all(|(n, g)| {
            let text = |k: &str| g.get(k).and_then(Value::as_str).unwrap_or_default();
            text("state") != "skipped"
                || was.get(n) == Some(g)
                || text("why").starts_with("by rule ")
        })
}

/// Whether a domain may make this change to its task. It may free a reserved price only when the
/// one try at posting it is its own, never count tries or earlier costs down: each would let it
/// spend a price that may already be out. Only central settles one with an id found by hand.
fn task(before: Option<&Value>, after: Option<&Value>) -> bool {
    let held = before.and_then(|b| b.get("reservation"));
    let tries = |r: &Value| r.get("tries").and_then(Value::as_u64).unwrap_or(0);
    let one_try = held.is_some_and(|r| tries(r) == 1 && r.get("posted").is_none());
    let replaced = held.and_then(|r| r.get("replaced"));
    let Some(a) = after else {
        return one_try && replaced.is_none();
    };
    if one_try && replaced == Some(a) {
        return true;
    }
    if a.get("found").is_some() && !same(before, after, "found") {
        return false;
    }
    // What a reservation puts back later is the row it replaces now, and no other.
    if held.is_none()
        && a.get("reservation")
            .is_some_and(|r| r.get("replaced") != before)
    {
        return false;
    }
    let Some(b) = before else {
        return true;
    };
    let costs = |d: &Value| -> Vec<Value> {
        d.get("earlier")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    if !costs(a).starts_with(&costs(b)) {
        return false;
    }
    let Some(held) = held else {
        return true;
    };
    match a.get("reservation") {
        Some(now) => {
            tries(now) >= tries(held)
                && (held.get("posted").is_none() || same(Some(held), Some(now), "posted"))
                && only_changes(held, now, &["tries", "posted"])
                && only_changes(b, a, &["reservation", "updated"])
        }
        None => {
            a.get("state").and_then(Value::as_str) == Some("dispatched")
                && a.get("handle")
                    .and_then(Value::as_str)
                    .is_some_and(|h| !h.is_empty())
                && ["attempt", "content_id", "executor", "network", "reward"]
                    .iter()
                    .all(|k| same(before, after, k))
        }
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

    #[test]
    fn the_page_may_only_raise_a_skill_pin() {
        let pin = |v: u64| json!({"version": v, "hash": "h"});
        let ok = |b: Value, a: Value| raises_pins_only(Some(&b), Some(&a));
        assert!(ok(json!({}), json!({"r": {"pin": pin(1)}})));
        assert!(ok(
            json!({"r": {"pin": pin(1), "nudge_after": "1h"}}),
            json!({"r": {"pin": pin(2), "nudge_after": "1h"}})
        ));
        assert!(raises_pins_only(None, Some(&json!({"r": {"pin": pin(1)}}))));
        assert!(!ok(
            json!({"r": {"pin": pin(2)}}),
            json!({"r": {"pin": pin(1)}})
        ));
        assert!(!ok(
            json!({"r": {"pin": pin(1)}}),
            json!({"r": {"pin": pin(1), "nudge_after": "1h"}})
        ));
        assert!(!ok(json!({"r": {"pin": pin(1)}}), json!({})));
        assert!(!raises_pins_only(
            Some(&json!({"r": {"pin": pin(1)}})),
            None
        ));
    }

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
    fn a_card_changes_owner_only_with_its_pr() {
        let mut before = State::default();
        before.meta.insert("pr_owners".into(), json!({"*": "prs"}));
        let row = json!({"url": URL, "repo": "o/r", "number": 7, "class": "c", "domain": "web"});
        let card = json!({"id": 1, "domain": "web", "owner": "web",
            "merge": {"url": URL, "head": "a"}});
        let given = |d: &Value, to: &str| with(&with(d, "domain", json!(to)), "owner", json!(to));
        let try_it = |row_to: &Value, card_to: &Value| {
            let card = RecordChange {
                coll: Collection::Todos,
                key: "1".into(),
                before: Some(&card),
                after: Some(card_to),
            };
            let pr = RecordChange {
                coll: Collection::Prs,
                key: URL.into(),
                before: Some(&row),
                after: Some(row_to),
            };
            let all = if *row_to == row {
                vec![card]
            } else {
                vec![pr, card]
            };
            check(&Actor::Domain("web".into()), &before, &[], &all).is_ok()
        };
        let handed = with(
            &with(&row, "domain", json!("prs")),
            "handed_by",
            json!("web"),
        );
        let moved = given(&card, "prs");
        assert!(try_it(&handed, &moved));
        assert!(!try_it(&row, &moved), "without the PR");
        assert!(!try_it(&handed, &given(&card, "docs")), "to another domain");
        let other = with(&moved, "merge", json!({"url": URL, "head": "b"}));
        assert!(!try_it(&handed, &other), "with another head");
        let done = with(&moved, "done_at", json!("2026-12-20T00:00:00+00:00"));
        assert!(!try_it(&handed, &done), "settled meanwhile");
    }

    #[test]
    fn only_an_independent_agent_logs_a_review_of_a_tracked_pr() {
        let mut st = State::default();
        st.list_mut(Collection::Prs)
            .push(serde_json::json!({"url": URL, "domain": "web", "handed_by": "api"}));
        let ok = |st: &State, a: Actor| check_review(&a, st, Some(URL)).is_ok();
        assert!(ok(&st, Actor::Domain("docs".into())));
        assert!(ok(&st, Actor::Central));
        assert!(!ok(&st, Actor::Domain("web".into())), "the owner");
        assert!(
            !ok(&st, Actor::Domain("api".into())),
            "the domain that handed it over"
        );
        assert!(!ok(&st, Actor::Task("r1".into())), "a domain's worker");
        assert!(check_review(
            &Actor::Domain("docs".into()),
            &st,
            Some("https://github.com/o/r/pull/9")
        )
        .is_err());
        st.list_mut(Collection::Prs)[0]["domain"] = serde_json::Value::Null;
        assert!(!ok(&st, Actor::Central), "central owns a PR with no domain");
    }

    #[test]
    fn domains_log_pr_hold_and_after_events() {
        let web = Actor::Domain("web".into());
        assert!(check_event(&web, "pr.hold", Some(URL)).is_ok());
        assert!(check_event(&web, "pr.agent_merge", Some(URL)).is_ok());
        assert!(check_event(&web, "pr.after", Some(URL)).is_ok());
    }

    fn scope(meta: Value, msgs: Vec<Value>) -> State {
        let mut st = State::default();
        if let Value::Object(o) = meta {
            st.meta = o;
        }
        st.list_mut(Collection::Threads).extend([
            json!({"name": "boss", "tier": "central"}),
            json!({"name": "web", "tier": "domain"}),
            json!({"name": "prs", "tier": "domain"}),
        ]);
        st.list_mut(Collection::Messages).extend(msgs);
        st
    }

    fn on(extra: Value) -> Value {
        let mut meta = json!({"messages": {"direct": {"mode": "on"}}, "pr_owners": {"*": "prs"}});
        if let (Some(m), Value::Object(x)) = (meta.as_object_mut(), extra) {
            m.extend(x);
        }
        meta
    }

    fn sent(id: i64, from: &str, to: &str, kind: &str, woke: bool) -> Value {
        json!({"id": id, "from": from, "to": to, "kind": kind, "sent": crate::now(),
               "needs_reply": false, "summary": "s", "woke": woke})
    }

    fn add_message(actor: &str, before: &State, m: &Value) -> Result<(), Error> {
        let r = RecordChange {
            coll: Collection::Messages,
            key: "9".into(),
            before: None,
            after: Some(m),
        };
        check(&Actor::parse(actor).unwrap(), before, &[], &[r])
    }

    #[test]
    fn the_store_refuses_a_direct_write_that_skips_send() {
        let st = scope(
            on(json!({})),
            vec![sent(1, "domain/web", "prs", "request", true)],
        );
        let mut reply = sent(9, "domain/prs", "web", "reply", true);
        reply["reply_to"] = 1.into();
        assert!(
            add_message("domain/prs", &st, &reply).is_err(),
            "no chain or depth"
        );
        reply["chain"] = 1.into();
        reply["depth"] = 1.into();
        assert!(add_message("domain/prs", &st, &reply).is_ok());
        let mut forged = reply.clone();
        forged["depth"] = 0.into();
        assert!(
            add_message("domain/prs", &st, &forged).is_err(),
            "forged depth"
        );
        forged["depth"] = 1.into();
        forged["chain"] = 7.into();
        assert!(
            add_message("domain/prs", &st, &forged).is_err(),
            "forged chain"
        );
        forged.as_object_mut().unwrap().remove("chain");
        assert!(
            add_message("domain/prs", &st, &forged).is_err(),
            "a reply that drops its chain starts a fresh one"
        );
        let mut old = reply.clone();
        old["sent"] = "2020-01-01T00:00:00Z".into();
        assert!(
            add_message("domain/prs", &st, &old).is_err(),
            "backdated past the caps"
        );
        let mut root = sent(9, "domain/web", "prs", "fyi", false);
        root["chain"] = 1.into();
        assert!(
            add_message("domain/web", &st, &root).is_err(),
            "a chain without --reply-to"
        );
        assert!(
            add_message(
                "domain/web",
                &st,
                &sent(9, "domain/web", "prs", "fyi", true)
            )
            .is_err(),
            "woke is derived"
        );
        assert!(add_message(
            "domain/web",
            &st,
            &sent(9, "domain/web", "prs", "request", true)
        )
        .is_ok());
        assert!(
            add_message(
                "domain/web",
                &st,
                &sent(9, "domain/prs", "web", "request", true)
            )
            .is_err(),
            "as another"
        );
        for field in ["held", "muted", "forward_of", "escalated_at"] {
            let mut m = sent(9, "domain/web", "prs", "request", true);
            m[field] = json!(1);
            assert!(
                add_message("domain/web", &st, &m).is_err(),
                "{field} is central's"
            );
        }
        let off = scope(json!({}), vec![]);
        assert!(
            add_message(
                "domain/web",
                &off,
                &sent(9, "domain/web", "prs", "request", true)
            )
            .is_err(),
            "off"
        );
        let stop = scope(json!({"messages": {"direct": "stop"}}), vec![]);
        assert!(
            add_message(
                "domain/web",
                &stop,
                &sent(9, "domain/web", "prs", "ask", true)
            )
            .is_err(),
            "stop"
        );
        assert!(add_message(
            "central",
            &stop,
            &sent(9, "central", "prs", "request", true)
        )
        .is_ok());
    }

    #[test]
    fn a_held_chain_and_a_muted_sender_are_refused_on_the_write() {
        let mut reply = sent(2, "domain/prs", "web", "reply", true);
        reply["reply_to"] = 1.into();
        reply["chain"] = 1.into();
        reply["depth"] = 1.into();
        let msgs = vec![sent(1, "domain/web", "prs", "request", true), reply];
        let held = scope(
            on(json!({"messages": {"direct": {"mode": "on", "max_rounds": 1}}})),
            msgs.clone(),
        );
        let mut next = sent(9, "domain/web", "prs", "request", true);
        next["reply_to"] = 2.into();
        next["chain"] = 1.into();
        next["depth"] = 2.into();
        assert!(add_message("domain/web", &held, &next).is_err(), "held");
        let mut released = held;
        released
            .meta
            .insert(direct::RELEASED.into(), json!({"1": 2}));
        assert!(add_message("domain/web", &released, &next).is_ok());
        let muted = scope(on(json!({"direct_muted": {"web": null}})), msgs);
        assert!(add_message(
            "domain/web",
            &muted,
            &sent(9, "domain/web", "prs", "ask", true)
        )
        .is_err());
        assert!(
            add_message(
                "domain/web",
                &muted,
                &sent(9, "domain/web", "boss", "fyi", true)
            )
            .is_ok(),
            "central still"
        );
        let all = json!({"web": null});
        let mute = MetaChange {
            key: direct::MUTED,
            before: None,
            after: Some(&all),
        };
        assert!(check(&Actor::Domain("api".into()), &muted, &[mute], &[]).is_err());
    }

    #[test]
    fn a_domain_changes_only_the_answer_or_its_own_resend() {
        let mut to_web = sent(1, "domain/prs", "web", "request", true);
        to_web["delivered"] = false.into();
        let st = scope(on(json!({})), vec![to_web.clone()]);
        let change = |actor: &str, f: &dyn Fn(&mut Value)| {
            let mut a = to_web.clone();
            f(&mut a);
            let r = RecordChange {
                coll: Collection::Messages,
                key: "1".into(),
                before: Some(&to_web),
                after: Some(&a),
            };
            check(&Actor::parse(actor).unwrap(), &st, &[], &[r])
        };
        assert!(change("domain/web", &|a| a["replied_at"] = json!(crate::now())).is_ok());
        assert!(change("domain/web", &|a| a["reply_id"] = json!(5)).is_ok());
        assert!(change("domain/web", &|a| a["summary"] = json!("x")).is_err());
        assert!(
            change("domain/web", &|a| a["delivered"] = json!(true)).is_err(),
            "not its message"
        );
        assert!(
            change("domain/prs", &|a| a["delivered"] = json!(true)).is_ok(),
            "its resend"
        );
        assert!(change("domain/prs", &|a| a["replied_at"] = json!(crate::now())).is_err());
        assert!(change("domain/prs", &|a| a["chain"] = json!(3)).is_err());
    }
}
