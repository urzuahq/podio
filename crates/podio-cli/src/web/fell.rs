//! Tells a task's owner, and central, when something the person tapped ends without a merge after
//! they left the page. It is read off the change to the card itself, in the write that makes it, so
//! no path can end one untold, and only the write that ended it tells. The messages are stored in
//! that same write, due at once, and delivered by whatever retries messages.

use std::collections::BTreeMap;

use podio_state::{Collection, State};
use serde_json::{json, Value};

use super::actions::owner_of;
use crate::messages::{queue, tell_central, to_inbox, Outgoing};
use crate::outside::{self, quote};
use crate::prompt::defang;
use crate::records::clock;
use crate::records::common::{is_set, now, py_str, text};
use crate::records::derive::{todo_open, waits_on};

/// What podio or GitHub still finishes for a tap.
const KEPT: [&str; 4] = ["queued", "auto", "awaiting", "rate_limited"];
/// How old a reset by `podio ready` may be and still be news.
const RESET_NEWS: i64 = 24 * 3600;
/// How long GitHub may leave a card unread before its owner hears of it.
fn outage_after() -> i64 {
    seconds("PODIO_TEST_OUTAGE", 20 * 60)
}
/// How long a kept approval may wait on checks or on GitHub after the tap, whatever else is counted.
pub(super) const LAST: i64 = 24 * 3600;

/// `normal`, or what a debug build's tests set in `var`.
pub(super) fn seconds(var: &str, normal: i64) -> i64 {
    if cfg!(debug_assertions) {
        if let Some(n) = std::env::var(var).ok().and_then(|v| v.parse().ok()) {
            return n;
        }
    }
    normal
}

/// Why a tap came to nothing. It is set where that is found out and kept beside the words for it
/// (`cause`), and it alone decides whose move it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cause {
    /// The card, or what the approval covered, is another by now.
    Changed,
    SignIn,
    Reviews,
    Checks,
    NotGreen,
    Conflicts,
    Refused,
    /// The merge failed and the PR couldn't be read after it, so it may have merged.
    Unsure,
    Closed,
    Moved,
    /// The PR it was stacked on closed.
    Base,
    Queue,
    AutoOff,
    Limit,
    /// GitHub gave no answer.
    Unread,
    /// GitHub answered that the PR isn't there, or that podio's login may not read it.
    NoAccess,
    /// It waited a day, for whatever reason.
    Expired,
    /// The approval went through and the rest didn't.
    Partial,
    Gate,
    Held,
}

impl Cause {
    const ALL: [Cause; 20] = [
        Cause::Changed,
        Cause::SignIn,
        Cause::Reviews,
        Cause::Checks,
        Cause::NotGreen,
        Cause::Conflicts,
        Cause::Refused,
        Cause::Unsure,
        Cause::Closed,
        Cause::Moved,
        Cause::Base,
        Cause::Queue,
        Cause::AutoOff,
        Cause::Limit,
        Cause::Unread,
        Cause::NoAccess,
        Cause::Expired,
        Cause::Partial,
        Cause::Gate,
        Cause::Held,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Cause::Changed => "changed",
            Cause::SignIn => "sign-in",
            Cause::Reviews => "reviews",
            Cause::Checks => "checks",
            Cause::NotGreen => "not-green",
            Cause::Conflicts => "conflicts",
            Cause::Refused => "refused",
            Cause::Unsure => "unsure",
            Cause::Closed => "closed",
            Cause::Moved => "moved",
            Cause::Base => "base",
            Cause::Queue => "queue",
            Cause::AutoOff => "auto-off",
            Cause::Limit => "limit",
            Cause::Unread => "unread",
            Cause::NoAccess => "no-access",
            Cause::Expired => "expired",
            Cause::Partial => "partial",
            Cause::Gate => "gate",
            Cause::Held => "held",
        }
    }

    /// The `cause` of an entry or of an action's answer.
    pub(super) fn of(v: &Value) -> Option<Cause> {
        let name = text(v, "cause")?;
        Cause::ALL.into_iter().find(|c| c.name() == name)
    }

    /// Whether a failure for this cause is the same however its words differ, as the hour does.
    fn one_kind(self) -> bool {
        matches!(self, Cause::Limit | Cause::Unread)
    }

    /// Whose move it is now.
    fn next(self, url: &str) -> String {
        let ready = "run `podio ready <pr url>@<new head>` to re-card it";
        match self {
            Cause::Changed | Cause::SignIn => {
                "The card asks the user again; nothing for you to fix.".into()
            }
            Cause::Reviews => format!(
                "It is yours: answer the review. If that takes a new version, push it and {ready}; once the reviewer approves, or the review is dismissed, the user can tap again."
            ),
            Cause::Checks => {
                format!("It is yours to fix: find out why, push the fix, and {ready}.")
            }
            Cause::NotGreen => "It is yours: find out what the checks wait for and get them green. The same version is still good, and the card asks the user again.".into(),
            Cause::Conflicts | Cause::Queue => format!(
                "It is yours to fix: rebase it on its base branch, push, and {ready}."
            ),
            Cause::Base => {
                format!("It is yours to fix: retarget or rebase it, push, and {ready}.")
            }
            Cause::Closed => format!(
                "If it was closed on purpose, settle the task; else reopen {url}, and the user can tap again."
            ),
            Cause::Moved => format!("Once the new version is ready, {ready}, so the user can tap again."),
            Cause::Refused => format!(
                "It is yours to look into: GitHub said no. If it takes a new version, push it and {ready}; else the user can tap again."
            ),
            Cause::Unsure => format!(
                "Look at {url} first. If it merged, the task settles by itself; else it is yours to find out why, and the user can tap again."
            ),
            Cause::AutoOff => "If nobody meant to turn it off, the user can tap again on the card.".into(),
            Cause::Limit | Cause::Unread => "There is nothing to fix in the PR, and don't push for this: the user can tap again on the card.".into(),
            Cause::NoAccess => "It is yours to look into: GitHub answered that the PR is gone or that podio's login may not read it. Pushing doesn't help; once podio can read it, the user can tap again on the card.".into(),
            Cause::Expired => "It is yours: find out what held it up for a day, and fix that. The same version is still good, and the card asks the user again.".into(),
            Cause::Partial => "The approval stands on GitHub and nothing is queued: look what stopped the merge; the user can tap again on the card.".into(),
            Cause::Gate => "It is yours: answer the gate, then the user can tap again on the card.".into(),
            Cause::Held => "Once the hold or order is met, the user can tap again on the card.".into(),
        }
    }
}

/// `entry` ended for `cause`, in the words `why`.
pub(super) fn failed(entry: &Value, cause: Option<Cause>, why: &str) -> Value {
    let mut e = entry.clone();
    e["failed"] = json!(why);
    match cause {
        Some(c) => e["cause"] = json!(c.name()),
        None => {
            if let Some(o) = e.as_object_mut() {
                o.shift_remove("cause");
            }
        }
    }
    e
}

/// How an older podio marked an approval a hold refused. It told nobody, and it means the approval
/// waits, so the watch takes it back.
const REFUSED_HELD: &str = "merge refused after approval: held: ";

/// Whether a kept entry an older podio wrote only waits out a hold.
pub(super) fn waits_out_hold(entry: &Value) -> bool {
    !is_set(entry.get("cause"))
        && !is_set(entry.get("told"))
        && text(entry, "failed").is_some_and(|f| f.starts_with(REFUSED_HELD))
}

/// Whether a kept entry ended: it failed, and the card or a message said so. Only a new tap goes on
/// from there, whatever the words of the failure.
pub(super) fn over(entry: &Value) -> bool {
    is_set(entry.get("failed")) && !waits_out_hold(entry)
}

/// Whether a write of the watch's would bring back a kept entry that is over, or say it ended for
/// something else than was told.
fn reopens(before: &Value, after: &Value) -> bool {
    KEPT.iter().any(|k| {
        let (was, is) = (&before[*k], &after[*k]);
        over(was) && ["failed", "cause"].iter().any(|f| was[*f] != is[*f])
    })
}

/// Puts the whole todo back as it was `before` a write of the watch's that `reopens` something; true
/// when it did, and nothing of that write is left.
pub(super) fn put_back(t: &mut Value, before: &Value) -> bool {
    let refused = reopens(&before["merge"], &t["merge"]);
    if refused {
        *t = before.clone();
    }
    refused
}

/// The kept entries of a card that are over at its head and that podio itself, not GitHub, waited on.
pub(super) fn over_here(m: &Value) -> Option<&Value> {
    ["awaiting", "rate_limited"]
        .iter()
        .map(|k| &m[*k])
        .find(|e| over(e) && e["head"] == m["head"])
}

/// Whether a tap kept for the card at its head is over, with nothing tapped since.
pub(super) fn over_at_head(m: &Value) -> bool {
    let at_head = KEPT.iter().map(|k| &m[*k]);
    let mut kept = at_head
        .filter(|e| e.is_object() && e["head"] == m["head"])
        .peekable();
    kept.peek().is_some() && kept.all(over)
}

fn live(entry: &Value) -> bool {
    entry.is_object() && !is_set(entry.get("failed"))
}

/// How a tap ended: what was kept for it, and why it came to nothing.
struct End {
    kind: &'static str,
    was: Value,
    cause: Option<Cause>,
    why: String,
}

impl End {
    /// Whether this very failure was told already: podio tried again and it failed the same way.
    fn told(&self) -> bool {
        let told = &self.was["told"];
        let cause = self.cause.map(Cause::name);
        if self.cause == Some(Cause::Unread) && is_set(self.was.get("outage_told")) {
            return true;
        }
        told.is_object()
            && text(told, "cause") == cause
            && (text(told, "why") == Some(&self.why) || self.cause.is_some_and(Cause::one_kind))
    }
}

fn ended(before: &Value, after: &Value) -> Option<End> {
    let end = |kind, was: &Value, cause, why: &str| {
        Some(End {
            kind,
            was: was.clone(),
            cause,
            why: why.to_string(),
        })
    };
    let replaced = "a new version replaced the one they approved";
    for kind in KEPT {
        let (was, is) = (&before[kind], &after[kind]);
        if !live(was) {
            continue;
        }
        if is_set(is.get("failed")) {
            return end(kind, was, Cause::of(is), &py_str(is.get("failed")));
        }
        if is.is_object() || KEPT.iter().any(|k| live(&after[*k])) {
            continue;
        }
        let gone = match kind {
            "queued" => &after["queue_ejected"],
            "auto" => &after["auto_off"],
            _ => &Value::Null,
        };
        if let Some(why) = text(gone, "why") {
            return end(kind, was, Cause::of(gone), why);
        }
        if after["reset"].is_object() && after["reset"]["head"] == was["head"] {
            return end(kind, was, Some(Cause::Moved), replaced);
        }
        let part = "it went through only in part, and nothing more is queued";
        return end(kind, was, Some(Cause::Partial), part);
    }
    let (was, is) = (&before["reset"], &after["reset"]);
    if was.is_object() && !is_set(was.get("told")) && is_set(is.get("told")) {
        return end("reset", was, Some(Cause::Changed), replaced);
    }
    None
}

/// Whether GitHub let go of the merge at the card's head and the person hasn't tapped again.
pub(super) fn let_go(m: &Value) -> bool {
    let at_head = |k: &str| m[k].is_object() && m[k]["head"] == m["head"];
    ["queue_ejected", "auto_off"].iter().any(|k| at_head(k))
        && !KEPT.iter().any(|k| at_head(k) && live(&m[*k]))
}

/// Whether `podio ready` just undid an approval nobody has been told of. `merge::watch_awaiting`
/// then marks the reset told, which tells it.
pub(super) fn reset_untold(t: &Value) -> bool {
    let r = &t["merge"]["reset"];
    let at = text(r, "at").and_then(clock::parse);
    todo_open(t)
        && r.is_object()
        && !is_set(r.get("told"))
        && at.is_some_and(|a| clock::now_secs() - a < RESET_NEWS)
}

/// Tells of what the change from `before` to todo `i`'s merge now ended, if it ended anything.
pub(super) fn tell(st: &mut State, i: usize, before: &Value) {
    let t = &mut st.list_mut(Collection::Todos)[i];
    if !todo_open(t) {
        return;
    }
    // A pass that read the card before it was told writes its own copy back.
    for k in KEPT {
        let (was, is) = (&before[k], &t["merge"][k]);
        let same = was["at"] == is["at"] && was["approved_at"] == is["approved_at"];
        if is.is_object() && same && is_set(was.get("told")) {
            t["merge"][k]["told"] = was["told"].clone();
        }
    }
    let Some(end) = ended(before, &t["merge"]) else {
        return;
    };
    let known = end.told();
    let End {
        kind,
        was,
        cause,
        why,
    } = end;
    for k in [kind, "reset"] {
        if t["merge"][k].is_object() {
            t["merge"][k]["told"] =
                json!({"at": now(), "cause": cause.map(Cause::name), "why": why});
        }
    }
    if known {
        return;
    }
    let t = t.clone();
    let url = py_str(t["merge"].get("url"));
    let id = py_str(t.get("id"));
    let head: String = py_str(was.get("head")).chars().take(7).collect();
    let did = match text(&was, "action") {
        Some("merge") => "tapped Merge on",
        _ => "approved",
    };
    let next = match cause {
        _ if kind == "reset" => {
            "The new version is on the card, which asks the user again; nothing for you to fix."
                .into()
        }
        Some(c) => c.next(&url),
        None => "Look at the card and find out why; it has its buttons back for the user.".into(),
    };
    let why = quote(&why);
    let came = match cause {
        Some(Cause::Unsure) => "podio can't tell whether it merged",
        _ => "it didn't merge",
    };
    let body = format!("The user {did} {url} at {head}, and {came}. The card says: {why}. {next}");
    let m = Said {
        reference: format!("task {id}"),
        summary: format!("The user {did} {url}, and {came}: {why}"),
        body,
    };
    if kind == "reset" {
        // Whoever ran `podio ready` knows, and the card already asks the user again.
        to_inbox(st, &m.to("central", ""));
        return;
    }
    let owner = owner_of(&t).map(str::to_string);
    let tail = tell_owner(st, owner.as_deref(), &m);
    tell_central(st, &m.to("central", &tail));
}

/// A message of the page's own.
struct Said {
    reference: String,
    summary: String,
    body: String,
}

impl Said {
    fn to(&self, to: &str, tail: &str) -> Outgoing {
        let text = format!(
            "FROM: status page · KIND: task · REF: {}\n\n{}{tail}\n",
            self.reference, self.body
        );
        Outgoing {
            to: to.to_string(),
            from: "kit/page".into(),
            kind: "fyi".into(),
            reference: Some(self.reference.clone()),
            summary: defang(&outside::one_line(&self.summary, 120)),
            text: outside::message(&defang(&text)),
            needs_reply: false,
        }
    }
}

fn is_central(st: &State, name: &str) -> bool {
    name == "central"
        || st
            .list(Collection::Threads)
            .iter()
            .any(|t| text(t, "tier") == Some("central") && text(t, "name") == Some(name))
}

/// Stores the owner's message, unless central owns it, and returns what central's says of that.
fn tell_owner(st: &mut State, owner: Option<&str>, m: &Said) -> String {
    match owner {
        Some(o) if is_central(st, o) => String::new(),
        Some(o) => match queue(st, &m.to(o, "")) {
            Ok(()) => format!(
                "\n\npodio is sending this to {o} too, who owns it, and tells you if it can't."
            ),
            Err(e) => format!(
                "\n\nNot delivered to {o}, who owns it: {}. Relay it.",
                quote(&e)
            ),
        },
        None => "\n\nNobody owns the task; relay it to whoever owns the PR.".into(),
    }
}

/// The live entries of open tasks that podio itself, not GitHub, waits on and that waited a day since
/// the tap: the todo's id and the entry's name. A stacked PR, and one a hold or an order stops, may
/// wait longer; their day goes on when that is over.
pub(super) fn expired(st: &State) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    for t in st.list(Collection::Todos).iter().filter(|t| todo_open(t)) {
        let m = &t["merge"];
        let url = text(m, "url").unwrap_or_default();
        for (k, since) in [("awaiting", "approved_at"), ("rate_limited", "at")] {
            let e = &m[k];
            if !live(e) || is_set(e.get("stacked")) || is_set(e.get("held")) {
                continue;
            }
            let tap = text(e, "tapped_at").or_else(|| text(e, since));
            let waited = tap.and_then(clock::parse).map(|at| clock::now_secs() - at);
            if waited.is_some_and(|w| w > LAST) && waits_on(st, url, clock::now_secs()).is_empty() {
                out.push((py_str(t.get("id")), k));
            }
        }
    }
    out
}

/// Runs `f` on every live entry GitHub gave no answer about; true when it changed one.
pub(super) fn each_unread(st: &mut State, mut f: impl FnMut(&mut Value) -> bool) -> bool {
    let mut changed = false;
    for t in st.list_mut(Collection::Todos) {
        if !todo_open(t) {
            continue;
        }
        for k in KEPT {
            let e = t.get_mut("merge").and_then(|m| m.get_mut(k));
            if let Some(e) = e.filter(|e| live(e) && is_set(e.get("unread_at"))) {
                changed |= f(e);
            }
        }
    }
    changed
}

/// Takes the note of GitHub giving no answer off a kept entry; true when there was one.
pub(super) fn drop_unread(e: &mut Value) -> bool {
    let had = is_set(e.get("unread_at"));
    if let Some(e) = e.as_object_mut() {
        for k in ["unread_at", "unread_last", "outage_told"] {
            e.shift_remove(k);
        }
    }
    had
}

/// The entries podio keeps itself, whose PR it reads only once a hold or an order lets it.
const OURS: [&str; 2] = ["awaiting", "rate_limited"];

fn on_hold(st: &State, t: &Value) -> bool {
    let url = text(&t["merge"], "url").unwrap_or_default();
    !waits_on(st, url, clock::now_secs()).is_empty()
}

/// Takes that note off what a hold or an order stops, which nobody asks GitHub about meanwhile;
/// true when it changed one.
pub(super) fn drop_unread_on_hold(st: &mut State) -> bool {
    let noted = |t: &Value| {
        let set = |k: &&str| is_set(t["merge"][*k].get("unread_at"));
        OURS.iter().any(set)
    };
    let todos = st.list(Collection::Todos).iter().enumerate();
    let held: Vec<usize> = todos
        .filter(|(_, t)| todo_open(t) && noted(t) && on_hold(st, t))
        .map(|(i, _)| i)
        .collect();
    let mut changed = false;
    for i in held {
        for k in OURS {
            let t = &mut st.list_mut(Collection::Todos)[i];
            let e = t.get_mut("merge").and_then(|m| m.get_mut(k));
            if let Some(e) = e.filter(|e| live(e)) {
                changed |= drop_unread(e);
            }
        }
    }
    changed
}

/// The kept entries GitHub gave no answer about that nobody was told of: the todo's place, the
/// entry's name, and for how long.
fn unanswered(st: &State) -> Vec<(usize, &'static str, i64)> {
    let mut out = Vec::new();
    for (i, t) in st.list(Collection::Todos).iter().enumerate() {
        for k in KEPT {
            let e = &t["merge"][k];
            let since = text(e, "unread_at").and_then(clock::parse);
            if let Some(at) = since.filter(|_| todo_open(t) && live(e)) {
                let held = OURS.contains(&k) && on_hold(st, t);
                if !held && !is_set(e.get("outage_told")) {
                    out.push((i, k, clock::now_secs() - at));
                }
            }
        }
    }
    out
}

pub(super) fn outage_due(st: &State) -> bool {
    unanswered(st)
        .iter()
        .any(|(_, _, secs)| *secs > outage_after())
}

/// Tells of GitHub giving no answer, once for all the cards it holds up: each owner of theirs, and
/// central of every one.
pub(super) fn tell_outage(st: &mut State) {
    if !outage_due(st) {
        return;
    }
    let mut lines: Vec<(Option<String>, &'static str, String)> = Vec::new();
    for (i, k, _) in unanswered(st) {
        let t = &mut st.list_mut(Collection::Todos)[i];
        t["merge"][k]["outage_told"] = json!(now());
        let line = format!(
            "- task {}: {}",
            py_str(t.get("id")),
            py_str(t["merge"].get("url"))
        );
        lines.push((owner_of(t).map(str::to_string), k, line));
    }
    let said = |of: &[(&'static str, &str)]| {
        let names: Vec<&str> = of.iter().map(|(_, l)| *l).collect();
        // GitHub finishes a queued or auto-merged PR by itself; podio drops only what it waits on.
        let held = |k: &str| matches!(k, "queued" | "auto");
        let mut then = String::new();
        if of.iter().any(|(k, _)| !held(k)) {
            then.push_str(" An approval podio waits on is dropped once GitHub has given no answer for 3 hours, and its card asks the user again.");
        }
        if of.iter().any(|(k, _)| held(k)) {
            then.push_str(
                " One in GitHub's merge queue or on auto-merge stays there, and GitHub merges it by itself.",
            );
        }
        Said {
            reference: "GitHub".into(),
            summary: format!(
                "GitHub hasn't answered podio about {} PR(s) the user approved",
                of.len()
            ),
            body: format!(
                "GitHub hasn't answered podio for over {} minutes about these PRs the user approved, so podio can't tell how they stand:\n\n{}\n\npodio keeps trying; there is nothing to fix and nothing to push.{then} podio says this once.",
                outage_after() / 60,
                names.join("\n")
            ),
        }
    };
    let mut by: BTreeMap<Option<String>, Vec<(&'static str, &str)>> = BTreeMap::new();
    for (owner, k, line) in &lines {
        by.entry(owner.clone()).or_default().push((k, line));
    }
    let mut tail = String::new();
    for (owner, mine) in &by {
        tail.push_str(&tell_owner(st, owner.as_deref(), &said(mine)));
    }
    let all: Vec<(&'static str, &str)> = lines.iter().map(|(_, k, l)| (*k, l.as_str())).collect();
    tell_central(st, &said(&all).to("central", &tail));
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/o/r/pull/7";

    fn store(owner: &str, merge: &Value) -> State {
        let mut st = State::default();
        for (name, tier) in [("central", "central"), ("api", "domain")] {
            st.list_mut(Collection::Threads).push(
                json!({"name": name, "tier": tier, "thread_id": format!("t-{name}"), "env": "here"}),
            );
        }
        let mut m = json!({"url": URL, "head": "a".repeat(40)});
        for (k, v) in merge.as_object().unwrap() {
            m[k] = v.clone();
        }
        st.list_mut(Collection::Todos)
            .push(json!({"id": 1, "title": "T", "owner": owner, "merge": m}));
        st
    }

    /// Makes the change `f` twice, as two servers would, and returns who was sent what.
    fn change(st: &mut State, f: impl Fn(&mut Value)) -> Vec<(String, String)> {
        for _ in 0..2 {
            let before = st.list(Collection::Todos)[0]["merge"].clone();
            f(&mut st.list_mut(Collection::Todos)[0]["merge"]);
            tell(st, 0, &before);
        }
        st.list(Collection::Messages)
            .iter()
            .map(|m| (py_str(m.get("to")), py_str(m.get("text"))))
            .collect()
    }

    fn kept() -> Value {
        json!({"by": "me@github", "head": "a".repeat(40), "at": "t", "approved_at": "t"})
    }

    fn end(m: &mut Value, kind: &str, cause: Cause, why: &str) {
        m[kind] = failed(&m[kind], Some(cause), why);
    }

    #[test]
    fn every_way_a_tap_ends_tells_the_owner_and_central_once() {
        type Change = fn(&mut Value);
        let cases: [(&str, Change, &str); 5] = [
            (
                "awaiting",
                |m| end(m, "awaiting", Cause::Checks, "ci (failure) still red"),
                "push the fix",
            ),
            (
                "awaiting",
                |m| {
                    m["reset"] = json!({"by": "me@github", "head": "a".repeat(40)});
                    m.as_object_mut().unwrap().shift_remove("awaiting");
                },
                "a new version replaced",
            ),
            (
                "rate_limited",
                |m| {
                    m.as_object_mut().unwrap().shift_remove("rate_limited");
                },
                "only in part",
            ),
            (
                "queued",
                |m| {
                    m["queue_ejected"] =
                        json!({"why": "the merge queue removed it", "cause": "queue"});
                    m.as_object_mut().unwrap().shift_remove("queued");
                },
                "rebase it on its base branch",
            ),
            (
                "auto",
                |m| {
                    m["auto_off"] = json!({"why": "the PR is closed", "cause": "closed"});
                    m.as_object_mut().unwrap().shift_remove("auto");
                },
                "reopen",
            ),
        ];
        for (kind, f, says) in cases {
            let mut st = store("api", &json!({kind: kept()}));
            let sent = change(&mut st, f);
            let to: Vec<&str> = sent.iter().map(|(t, _)| t.as_str()).collect();
            assert_eq!(to, ["api", "central"], "{kind}: {sent:?}");
            assert!(
                sent.iter().all(|(_, t)| t.contains(says)),
                "{kind}: {sent:?}"
            );
            assert!(sent[1].1.contains("podio is sending this to api too"));
            assert!(st.list(Collection::Inbox).is_empty(), "{kind}");
        }
    }

    #[test]
    fn nothing_the_watch_writes_brings_back_an_entry_that_is_over() {
        for kind in KEPT {
            let ended = json!({kind: failed(&kept(), Some(Cause::Checks), "red")});
            assert!(over(&ended[kind]), "{kind}");
            let older = json!({kind: {"failed": "still computing"}});
            assert!(
                reopens(&older, &json!({kind: kept()})),
                "{kind}, an older podio's"
            );
            assert!(reopens(&ended, &json!({kind: kept()})), "{kind}");
            assert!(reopens(&ended, &json!({})), "{kind}, taken off");
            let otherwise = json!({kind: failed(&ended[kind], Some(Cause::Changed), "red")});
            assert!(reopens(&ended, &otherwise), "{kind}, for another cause");
            assert!(!reopens(&ended, &ended), "{kind}, as it was");
            assert!(!reopens(&json!({kind: kept()}), &json!({})), "{kind}, live");
        }
        let held = json!({"failed": "merge refused after approval: held: a hold"});
        assert!(!over(&held), "an older podio's hold");
        let told = failed(
            &kept(),
            Some(Cause::Held),
            "merge refused after approval: held: a hold",
        );
        assert!(over(&told), "the same words, told");
    }

    #[test]
    fn a_refused_write_leaves_nothing_of_itself() {
        let before = json!({"id": 1, "notes": [], "merge":
            {"awaiting": failed(&kept(), Some(Cause::Checks), "red")}});
        let mut t = before.clone();
        t["done_at"] = json!("t");
        t["notes"] = json!([{"text": "n"}]);
        t["merge"]["awaiting"] = kept();
        assert!(put_back(&mut t, &before));
        assert_eq!(t, before);
        t["notes"] = json!([{"text": "n"}]);
        assert!(!put_back(&mut t, &before));
        assert_eq!(t["notes"][0]["text"], "n");
    }

    #[test]
    fn whose_move_it_is_follows_the_cause_and_never_the_words() {
        let words = "e2e / confirm-deploy tap again: head moved, the PR is closed, GitHub limit";
        for cause in Cause::ALL {
            assert_eq!(Cause::of(&json!({"cause": cause.name()})), Some(cause));
            let mut st = store("api", &json!({"awaiting": kept()}));
            let sent = change(&mut st, |m| end(m, "awaiting", cause, words));
            assert!(sent[0].1.ends_with(&format!("{}\n", cause.next(URL))));
        }
        let fix = |c: Cause| c.next(URL).contains("push the fix");
        assert!(fix(Cause::Checks));
        for c in [
            Cause::Reviews,
            Cause::Unread,
            Cause::Closed,
            Cause::NotGreen,
        ] {
            assert!(!fix(c), "{c:?}");
        }
        assert!(!Cause::Reviews.next(URL).contains("nothing for you"));
    }

    #[test]
    fn a_card_its_owner_re_pinned_is_only_a_line_in_centrals_inbox() {
        for owner in ["api", "central"] {
            let mut st = store(owner, &json!({"reset": kept()}));
            let sent = change(&mut st, |m| m["reset"]["told"] = json!("t"));
            assert!(sent.is_empty(), "{owner}: {sent:?}");
            let inbox = st.list(Collection::Inbox);
            assert_eq!(inbox.len(), 1, "{owner}: {inbox:?}");
            assert!(py_str(inbox[0].get("text")).contains("asks the user again"));
        }
    }

    #[test]
    fn what_goes_on_or_is_settled_tells_nobody() {
        let mut st = store("api", &json!({"auto": kept()}));
        let sent = change(&mut st, |m| {
            m["awaiting"] = kept();
            m.as_object_mut().unwrap().shift_remove("auto");
        });
        assert!(sent.is_empty(), "handed to the watch: {sent:?}");
        let mut st = store("api", &json!({"awaiting": kept()}));
        st.list_mut(Collection::Todos)[0]["done_at"] = json!("t");
        let sent = change(&mut st, |m| {
            m.as_object_mut().unwrap().shift_remove("awaiting");
        });
        assert!(sent.is_empty(), "merged: {sent:?}");
    }

    #[test]
    fn a_failure_that_repeats_is_told_once_and_another_one_again() {
        let mut st = store("api", &json!({"awaiting": kept()}));
        let retry = |m: &mut Value| {
            m["awaiting"]
                .as_object_mut()
                .unwrap()
                .shift_remove("failed");
        };
        let sent = change(&mut st, |m| end(m, "awaiting", Cause::Refused, "no"));
        assert_eq!(sent.len(), 2, "{sent:?}");
        for (cause, why, n) in [
            (Cause::Refused, "no", 2),
            (Cause::Checks, "ci red", 4),
            (Cause::Checks, "lint red", 6),
            (Cause::Limit, "until 10:00", 8),
            (Cause::Limit, "until 11:00", 8),
        ] {
            change(&mut st, retry);
            let sent = change(&mut st, |m| end(m, "awaiting", cause, why));
            assert_eq!(sent.len(), n, "{cause:?} {why}: {sent:?}");
        }
    }

    #[test]
    fn an_outage_says_what_happens_to_each_kind_of_card() {
        for (kind, dropped, by_itself) in [
            ("awaiting", true, false),
            ("rate_limited", true, false),
            ("queued", false, true),
            ("auto", false, true),
        ] {
            let mut st = store("api", &json!({kind: kept()}));
            let at = clock::iso(clock::now_secs() - 30 * 60);
            st.list_mut(Collection::Todos)[0]["merge"][kind]["unread_at"] = json!(at);
            tell_outage(&mut st);
            let said = py_str(st.list(Collection::Messages)[0].get("text"));
            assert_eq!(said.contains("is dropped"), dropped, "{kind}: {said}");
            assert_eq!(
                said.contains("merges it by itself"),
                by_itself,
                "{kind}: {said}"
            );
        }
    }

    #[test]
    fn a_reset_is_news_for_a_day() {
        for (hours, news) in [(0, true), (5, true), (30, false)] {
            let at = clock::iso(clock::now_secs() - hours * 3600);
            let t = json!({"merge": {"reset": {"head": "a", "at": at}}});
            assert_eq!(reset_untold(&t), news, "{hours}");
        }
    }

    #[test]
    fn an_outage_is_one_message_naming_every_card() {
        let ago = |m: i64| clock::iso(clock::now_secs() - m * 60);
        let mut st = store("api", &json!({"awaiting": kept()}));
        for (id, owner) in [(2, "api"), (3, "central"), (4, "web")] {
            let mut t = st.list(Collection::Todos)[0].clone();
            t["id"] = json!(id);
            t["owner"] = json!(owner);
            st.list_mut(Collection::Todos).push(t);
        }
        for t in st.list_mut(Collection::Todos) {
            t["merge"]["awaiting"]["unread_at"] = json!(ago(5));
        }
        tell_outage(&mut st);
        assert!(st.list(Collection::Messages).is_empty(), "too soon");
        st.list_mut(Collection::Todos)[0]["merge"]["awaiting"]["unread_at"] = json!(ago(30));
        tell_outage(&mut st);
        tell_outage(&mut st);
        let sent: Vec<(String, usize)> = st
            .list(Collection::Messages)
            .iter()
            .map(|m| {
                (
                    py_str(m.get("to")),
                    py_str(m.get("text")).matches("\n- task ").count(),
                )
            })
            .collect();
        assert_eq!(sent, [("api".to_string(), 2), ("central".to_string(), 4)]);
        let said = py_str(st.list(Collection::Messages)[1].get("text"));
        assert!(said.contains("Not delivered to web"), "{said}");
        // The end it foretold is not said again.
        let sent = change(&mut st, |m| end(m, "awaiting", Cause::Unread, "no answer"));
        assert_eq!(sent.len(), 2, "{sent:?}");
    }

    #[test]
    fn who_is_told_follows_the_owner_and_central_wake() {
        let fail = |m: &mut Value| end(m, "awaiting", Cause::Checks, "red");
        let entry = json!({"awaiting": kept()});
        let mut st = store("central", &entry);
        let sent = change(&mut st, fail);
        assert_eq!(sent.len(), 1, "central owns it: {sent:?}");
        assert_eq!(sent[0].0, "central");

        let mut st = store("web", &entry);
        let sent = change(&mut st, fail);
        assert_eq!(sent.len(), 1, "the owner has no thread: {sent:?}");
        assert!(sent[0].1.contains("Not delivered to web"), "{sent:?}");

        for (wake, owner, to) in [
            ("default", "api", vec!["api", "central"]),
            ("default", "central", vec!["central"]),
            ("urgent", "api", vec!["api", "central"]),
            ("urgent", "central", vec!["central"]),
            ("never", "api", vec!["api"]),
            ("never", "central", vec![]),
        ] {
            let mut st = store(owner, &entry);
            st.meta.insert("central_wake".into(), json!(wake));
            let sent = change(&mut st, fail);
            let got: Vec<&str> = sent.iter().map(|(t, _)| t.as_str()).collect();
            assert_eq!(got, to, "{owner}, {wake}");
            let lines = usize::from(wake == "never");
            assert_eq!(st.list(Collection::Inbox).len(), lines, "{owner}, {wake}");
        }

        let mut st = store("api", &entry);
        st.list_mut(Collection::Threads)[0]["thread_id"] = Value::Null;
        let sent = change(&mut st, fail);
        assert_eq!(sent.len(), 1, "central has no thread: {sent:?}");
        assert_eq!(st.list(Collection::Inbox).len(), 1);
    }
}
