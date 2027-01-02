//! The Merge card's actions: merge (or merge anyway, overriding what GitHub lets an admin
//! override), approve and merge when green, approve only, merge all ready cards, and the diff at
//! the pinned head. Each re-reads the todo and refuses unless it is still open at the head the
//! card showed, its repo lets the page merge, and its gates don't block. A watch merges approved
//! cards once GitHub is green and settles the ones GitHub holds once they merge.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use podio_state::{Actor, Collection, State};
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};

use super::actions::{
    self, card_named, changed, find, id_of, log_event, no, now_seen, report_task, settle, writing,
    Note, Outcome, Settling,
};
use super::auth::{StepUp, STEP_UP_AUTH};
use super::fell::{failed, Cause};
use super::merge_gh::{self as gh, Handoff, Req, MERGE_URL, SHA40};
use super::App;
use crate::machine::security;
use crate::outside::{quote_all, quote_some};
use crate::records::clock;
use crate::records::common::{is_set, now, obj, py_str, text};
use crate::records::derive::{todo_open, waits_on};
use crate::records::gate::{self, Gates};
use crate::records::github::{approval_checks, merge_enabled, merge_page};
use crate::records::page::{self, class_needs_person, Github, Prs, Seen};
use crate::records::ratelimit;
use crate::records::tz::Zone;
use crate::records::verdict;

const BATCH_MAX: usize = 20;
const LIMIT_TRIES: u64 = 8;
pub(super) const LIMIT_WINDOW: i64 = 2 * 3600;
const AWAIT_LIMIT: i64 = 3 * 3600;
/// How long a queued action waits after GitHub gave no answer.
const UNREAD_RETRY: i64 = 60;
/// Time in which no watch ran, the page being down say, isn't time without an answer: past this long
/// without a sign of one (`beat`), the count starts again.
fn unread_gap() -> i64 {
    super::fell::seconds("PODIO_TEST_UNREAD_GAP", 10 * 60)
}
/// How long GitHub may give no answer before an approval ends for it.
fn no_answer_limit() -> i64 {
    super::fell::seconds("PODIO_TEST_NO_ANSWER_LIMIT", AWAIT_LIMIT)
}
const NO_ANSWER: &str = "GitHub gave no answer about it for 3 hours; confirm it again";
const AWAIT_SETTLE: i64 = 90;
/// How long an approved PR may sit unmerged before its owner hears of it, whatever the cause.
const AWAIT_LATE: i64 = 20 * 60;
const DIFFS_KEPT: usize = 50;

static TRANSIENT: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(
        r"base branch policy prohibits|required status check|is not mergeable: the merge commit cannot|still computing|checks running|can't read required checks|can't read the PR's base|reviews couldn't be read|can't read \S+'s default branch",
    )
    .case_insensitive(true)
    .build()
    .expect("pattern compiles")
});

/// A Merge card's last GitHub check, kept for `page.github_every` per todo and head.
struct Check {
    head: String,
    at: i64,
    found: Value,
    gates: Option<Value>,
}

static CHECKS: LazyLock<Mutex<HashMap<String, Check>>> = LazyLock::new(Mutex::default);
/// A diff kept per PR URL and head.
type KeptDiff = ((String, String), Value);

static DIFFS: LazyLock<Mutex<Vec<KeptDiff>>> = LazyLock::new(Mutex::default);
static SEEN: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(Mutex::default);

/// A todo's key in the process-wide caches: todo ids repeat across the scopes one page serves.
pub(super) fn scoped(app: &App, id: &str) -> String {
    format!("{}\n{id}", app.scope)
}

fn forget_check(app: &App, id: &str) {
    if let Ok(mut m) = CHECKS.lock() {
        m.remove(&scoped(app, id));
    }
}

fn cached_check(app: &App, id: &str) -> Option<Value> {
    CHECKS
        .lock()
        .ok()
        .and_then(|m| m.get(&scoped(app, id)).map(|c| c.found.clone()))
}

fn page_actor() -> Actor {
    Actor::Kit("page".into())
}

pub(super) fn read(app: &App) -> Result<State, Outcome> {
    app.ctx
        .open_read_only()
        .and_then(|s| s.read().map_err(|e| e.to_string()))
        .map_err(|e| no(500, e))
}

/// The open todo `id` and its merge as the store has it now.
pub(super) struct MergeTodo {
    pub t: Value,
    pub m: Value,
    pub url: String,
    pub head: String,
    repo: String,
    pub class: String,
}

impl MergeTodo {
    pub(super) fn approve_only(&self) -> bool {
        is_set(self.m.get("approve_only"))
    }
}

pub(super) fn merge_todo(st: &State, id: &str) -> Result<MergeTodo, Outcome> {
    let Some(i) = find(st, Collection::Todos, id) else {
        return Err(no(404, "no such task"));
    };
    let t = st.list(Collection::Todos)[i].clone();
    if !todo_open(&t) {
        return Err(no(409, "already settled"));
    }
    let m = t.get("merge").cloned().unwrap_or_else(|| json!({}));
    let url = text(&m, "url").unwrap_or_default().to_string();
    let head = text(&m, "head").unwrap_or_default().to_string();
    let Some((repo, _)) = gh::repo_of(&url).filter(|_| SHA40.is_match(&head)) else {
        return Err(no(400, "this task has no merge"));
    };
    let class = page::class_of(st, &url, &head).to_string();
    Ok(MergeTodo {
        t,
        m,
        url,
        head,
        repo,
        class,
    })
}

/// Whether GitHub holds the merge of this card's pinned head: queued, or auto-merge on.
fn handed_off(m: &Value) -> bool {
    ["queued", "auto"].iter().any(|k| {
        m.get(*k)
            .and_then(|q| q.get("head"))
            .is_some_and(|h| *h == m["head"])
    })
}

/// What an approval podio keeps for later was given for. New words on the card don't undo it; a
/// change to any of these does.
#[derive(Debug, PartialEq)]
pub(super) struct Given {
    pub url: String,
    pub head: String,
    pub class: String,
    /// The red checks the approval clears (`ready --approval-clears`).
    pub clears: Vec<String>,
    /// The requests for changes it was given over, by GitHub's review id.
    pub over: Vec<String>,
    /// When the person tapped, or when the hold or base PR it waited on was over; it lasts a day
    /// from there (`fell::LAST`).
    pub tapped_at: String,
}

impl Given {
    pub(super) fn now(mt: &MergeTodo) -> Self {
        Given {
            url: mt.url.clone(),
            head: mt.head.clone(),
            class: mt.class.clone(),
            clears: stored_clears(&mt.m),
            over: Vec::new(),
            tapped_at: now(),
        }
    }

    /// Writes it on a kept entry beside its `head`.
    fn put(self, entry: &mut Value) {
        entry["url"] = json!(self.url);
        entry["class"] = json!(self.class);
        entry["clears"] = json!(self.clears);
        entry["tapped_at"] = json!(self.tapped_at);
        if !self.over.is_empty() {
            entry["over"] = json!(self.over);
        }
    }

    /// What a kept entry says it was given for; None when an older podio kept it without saying.
    fn of(entry: &Value) -> Option<Self> {
        let field = |k| text(entry, k).map(str::to_string);
        Some(Given {
            url: field("url")?,
            head: field("head")?,
            class: field("class")?,
            clears: serde_json::from_value(entry.get("clears")?.clone()).ok()?,
            over: match entry.get("over") {
                Some(o) => serde_json::from_value(o.clone()).ok()?,
                None => Vec::new(),
            },
            tapped_at: field("tapped_at")
                .or_else(|| field("approved_at"))
                .or_else(|| field("at"))?,
        })
    }

    /// Why it no longer covers `now`; None while it does.
    fn differs(&self, now: &Given) -> Option<String> {
        let what = if self.url != now.url {
            "the PR"
        } else if self.head != now.head {
            "the PR's head"
        } else if self.class != now.class {
            "the PR's class"
        } else if self.clears != now.clears {
            "the checks your approval clears"
        } else {
            return None;
        };
        Some(format!(
            "{what} changed after you confirmed; confirm it again"
        ))
    }
}

/// Makes `entry` one podio acts on later: what it was given for, the person's envelope, and the
/// page's signature over both.
fn keep(app: &App, mt: &MergeTodo, given: Given, entry: &mut Value) {
    entry["title"] = mt.t["title"].clone();
    given.put(entry);
    super::broker::hold(entry);
    super::broker::seal(&app.scope, &py_str(mt.t.get("id")), entry);
}

/// What an approval's day has left at least when a hold, an order or a base PR it waited on is over;
/// given once, so waits in a row can't keep it alive.
const LEFT: i64 = 3600;

/// Notes when a wait begins that the approval's day doesn't count: a hold, an order or a base PR.
fn pause(entry: &mut Value) {
    if !is_set(entry.get("paused_at")) {
        entry["paused_at"] = json!(now());
    }
}

/// Since when this process watches a scope, and when another last did before it.
type Watched = (i64, Option<i64>);
static WATCHED: LazyLock<Mutex<HashMap<String, Watched>>> = LazyLock::new(Mutex::default);
/// The waits a pass of this process found standing.
static STANDING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

fn note_watching(app: &App) {
    if let Ok(mut w) = WATCHED.lock() {
        w.entry(app.scope.clone())
            .or_insert_with(|| (clock::now_secs(), gh::last_ran(&app.scope)));
    }
    gh::note_ran(&app.scope);
}

fn wait_of(app: &App, id: &str, entry: &Value) -> String {
    format!("{}\n{}", scoped(app, id), entry["paused_at"])
}

fn still_waits(app: &App, id: &str, entry: &Value) {
    if let Ok(mut s) = STANDING.lock() {
        s.insert(wait_of(app, id, entry));
    }
}

/// Until when an entry's wait that is over now is known to have lasted. One that ended while no page
/// server ran counts only until the last one did, since nobody saw when it ended.
fn waited_until(app: &App, id: &str, entry: &Value, now_s: i64) -> i64 {
    let Some(paused) = text(entry, "paused_at").and_then(clock::parse) else {
        return now_s;
    };
    let seen = STANDING
        .lock()
        .is_ok_and(|mut s| s.remove(&wait_of(app, id, entry)));
    let watched = WATCHED.lock().ok().and_then(|w| w.get(&app.scope).copied());
    match watched {
        Some((since, before)) if !seen && paused < since => before.unwrap_or(paused),
        _ => now_s,
    }
}

/// `entry` once what it waited on is over, at `until` at the latest: its day goes on from where it
/// stopped. An entry with no time gets none.
fn resumed(entry: &Value, now_s: i64, until: i64) -> Value {
    let at = |k| text(entry, k).and_then(clock::parse);
    let mut e = entry.clone();
    let paused = at("paused_at");
    obj(&mut e).shift_remove("paused_at");
    let Some(tap) = at("tapped_at").or_else(|| at("approved_at")) else {
        return e;
    };
    let tap = tap.min(now_s);
    let mut tap = tap + paused.map_or(0, |p| (until.min(now_s) - p.clamp(tap, now_s)).max(0));
    if super::fell::LAST - (now_s - tap) < LEFT && !is_set(e.get("hour_given")) {
        tap = now_s - super::fell::LAST + LEFT;
        e["hour_given"] = json!(clock::iso(now_s));
    }
    e["approved_at"] = json!(clock::iso(now_s));
    e["tapped_at"] = json!(clock::iso(tap));
    e
}

/// `resumed`, noted under `why`. The page signs the time of the tap, so it signs the entry again, but
/// only one it had signed as it was.
fn go_on(app: &App, id: &str, entry: &Value, why: &str) -> Value {
    let signed = super::broker::sealed(&app.scope, id, entry);
    let now_s = clock::now_secs();
    let mut e = resumed(entry, now_s, waited_until(app, id, entry, now_s));
    e[why] = json!(now());
    if signed {
        super::broker::seal(&app.scope, id, &mut e);
    }
    e
}

/// What a kept entry was given for, while that is still what the task has.
fn kept_still(app: &App, entry: &Value, mt: &MergeTodo) -> Result<Given, String> {
    let kept =
        Given::of(entry).ok_or("it doesn't say all it was given for, or when; confirm it again")?;
    if !super::broker::sealed(&app.scope, &py_str(mt.t.get("id")), entry) {
        return Err("the page didn't sign what it was given for; confirm it again".into());
    }
    match kept.differs(&Given::now(mt)) {
        Some(why) => Err(why),
        None => Ok(kept),
    }
}

/// An answer with why it is one, as a value for what ends later (`fell`).
fn because((status, mut out): Outcome, cause: Cause) -> Outcome {
    if out.get("cause").is_none() {
        out["cause"] = json!(cause.name());
    }
    (status, out)
}

/// What an action must still find: the card the page showed, or what a kept approval was for.
#[derive(Clone, Copy)]
pub(super) enum Bound<'a> {
    Card(&'a str),
    Given(&'a Given),
}

/// What a click, or a step kept from one, acts on: the todo, what it is bound to, and the head it
/// named.
#[derive(Clone, Copy)]
pub(super) struct Tap<'a> {
    pub id: &'a str,
    pub bound: Bound<'a>,
    pub head: Option<&'a str>,
}

impl Tap<'_> {
    /// The requests for changes a kept approval was given over; none for a tap.
    fn given_over(&self) -> &[String] {
        match self.bound {
            Bound::Given(kept) => &kept.over,
            Bound::Card(_) => &[],
        }
    }

    /// When the person tapped: now, or for a step kept from a tap, when that was.
    fn tapped_at(&self) -> String {
        match self.bound {
            Bound::Card(_) => now(),
            Bound::Given(kept) => kept.tapped_at.clone(),
        }
    }

    /// What this tap is for on `mt` as it is now.
    fn given(&self, mt: &MergeTodo) -> Given {
        Given {
            tapped_at: self.tapped_at(),
            ..Given::now(mt)
        }
    }

    /// Refuses unless `seen` still has what this is bound to. With `Prs::Any`, for keeping an
    /// approval GitHub already has, a kept one needs only its PR and head.
    fn still(&self, app: &App, seen: &Seen<'_>, prs: Prs) -> Result<(), Outcome> {
        match self.bound {
            Bound::Card(card) => card_in(app, seen, self.id, card, prs),
            Bound::Given(kept) => {
                let mt = merge_todo(seen.st, self.id)?;
                let done = kept.url == mt.url && kept.head == mt.head;
                // Another pass may have ended it, and said so, since this one read it.
                if super::fell::over_at_head(&mt.m) {
                    return Err(no(409, "the approval is over; tap again"));
                }
                match kept.differs(&Given::now(&mt)) {
                    Some(why) if prs == Prs::Open || !done => Err(no(409, why)),
                    _ => Ok(()),
                }
            }
        }
    }

    /// Refuses unless the task still has the PR and head GitHub just merged or approved for it,
    /// whatever its card says by now: the card decides only what GitHub is asked.
    fn landed(&self, seen: &Seen<'_>, mt: &MergeTodo) -> Result<(), Outcome> {
        match merge_todo(seen.st, self.id) {
            Ok(now) if now.url == mt.url && now.head == mt.head => Ok(()),
            _ => Err(no(409, "the task names another PR or head by now")),
        }
    }

    /// `still` in the store as it is now, for right before a call to GitHub.
    fn still_now(&self, app: &App) -> Result<(), Outcome> {
        now_seen(app, |now| self.still(app, now, Prs::Open)).map_err(|o| because(o, Cause::Changed))
    }

    /// The store as it is now, when it still has what this is bound to.
    fn state_now(&self, app: &App) -> Result<State, Outcome> {
        now_seen(app, |now| {
            self.still(app, now, Prs::Open)?;
            Ok(now.st.clone())
        })
        .map_err(|o| because(o, Cause::Changed))
    }

    /// `still_now` for a merge, which a hold or an order set meanwhile also stops.
    fn may_merge_now(&self, app: &App, mt: &MergeTodo) -> Result<(), Outcome> {
        held(&self.state_now(app)?, mt)
    }
}

/// Refuses unless `card` is still the id of todo `id`'s Merge card.
pub(super) fn card_in(
    app: &App,
    seen: &Seen<'_>,
    id: &str,
    card: &str,
    prs: Prs,
) -> Result<(), Outcome> {
    match actions::card_in(app, seen, &format!("todo:{id}"), prs)? {
        None => Err(no(409, "this is no longer a card for you; reload the page")),
        Some(c) if c["kind"] != "merge" => Err(no(403, "this card has no merge button")),
        Some(c) if c["id"] != card => Err(changed()),
        Some(_) => Ok(()),
    }
}

/// The answer when GitHub has the person's approval but nothing more came of it: what was done,
/// and in `warning` why it stops there.
fn only_approved(mt: &MergeTodo, why: &str) -> Outcome {
    (
        200,
        json!({"id": mt.t["id"], "approved": mt.head,
               "warning": format!("approved at {} on GitHub, but not kept for merging: {why}", &mt.head[..7])}),
    )
}

/// An action's error once GitHub has the person's approval: the approval stands though the merge
/// failed, or GitHub didn't say whether it did.
fn approved_but(mt: &MergeTodo, why: &str) -> String {
    let at = &mt.head[..7];
    if why.starts_with(gh::MERGE_UNSURE) {
        format!("approved at {at} on GitHub, and {why}")
    } else {
        format!("approved at {at} on GitHub, but not merged: {why}")
    }
}

/// Whether the log has this merge of the task at the head `p` names.
fn merge_logged(app: &App, mt: &MergeTodo, p: &Value) -> bool {
    app.ctx
        .open_read_only()
        .ok()
        .and_then(|s| s.events(Some("merge.done"), 0).ok())
        .is_some_and(|evs| {
            evs.iter().any(|e| {
                e.key.as_deref() == Some(mt.url.as_str())
                    && e.payload["todo"] == mt.t["id"]
                    && e.payload["head"] == p["head"]
            })
        })
}

/// Logs that a PR merged, once per task and head however often the page comes back to it.
fn log_merged(app: &App, login: &str, mt: &MergeTodo, p: &Value) {
    if !merge_logged(app, mt, p) {
        log_event(app, login, "merge.done", &mt.url, p);
    }
}

fn head_of(body: &Value) -> Result<Option<String>, Outcome> {
    match body.get("head") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(h)) => Ok(Some(h.clone())),
        Some(_) => Err(no(400, "bad request")),
    }
}

/// Refuses while the PR's `hold` or `after` is unmet, naming what it waits on.
fn held(st: &State, mt: &MergeTodo) -> Result<(), Outcome> {
    let waits = waits_on(st, &mt.url, clock::now_secs());
    if waits.is_empty() {
        Ok(())
    } else {
        Err((
            409,
            json!({"error": format!("held: {}", waits.join("; ")), "held": waits,
                   "cause": Cause::Held.name()}),
        ))
    }
}

fn gates_of(app: &App, mt: &MergeTodo) -> Result<Gates, Outcome> {
    gate::refresh(&app.ctx, &page_actor(), &mt.url, &mt.head).map_err(|e| {
        let cause = gh::read_failed(&e);
        because(no(409, format!("gates: {e}")), cause)
    })
}

fn blocked_by(g: &Gates) -> Result<(), Outcome> {
    if g.blocking.is_empty() {
        Ok(())
    } else {
        let why = format!("waiting on gates: {}", gate::next_steps(g).join("; "));
        Err(because(no(409, why), Cause::Gate))
    }
}

/// Stores a refreshed gate list on the todo, so the card shows it before the next check.
fn keep_gates(app: &App, id: &str, g: &Gates) {
    if g.gates.is_empty() {
        return;
    }
    let gates = Value::Object(g.gates.clone());
    edit_todo(app, &page_actor(), id, |t| {
        obj(t).insert("gates".into(), gates);
        true
    });
}

/// Edits the todo `id` in place with `f`; true when `f` said it changed it.
fn edit_todo(app: &App, actor: &Actor, id: &str, f: impl FnOnce(&mut Value) -> bool) -> bool {
    edit_if(app, actor, id, |_| true, f)
}

/// `edit_todo` for what a tap leaves on its card: nothing is written unless the card is still the
/// one the page showed.
fn edit_shown(app: &App, actor: &Actor, tap: &Tap<'_>, f: impl FnOnce(&mut Value) -> bool) -> bool {
    let still = |now: &Seen<'_>| tap.still(app, now, Prs::Any).is_ok();
    edit_if(app, actor, tap.id, still, f)
}

fn edit_if(
    app: &App,
    actor: &Actor,
    id: &str,
    still: impl Fn(&Seen<'_>) -> bool,
    f: impl FnOnce(&mut Value) -> bool,
) -> bool {
    let res = app.ctx.open().and_then(|mut s| {
        s.edit_reading(actor, |st, reads| {
            let Some(i) = find(st, Collection::Todos, id) else {
                return Ok(false);
            };
            let before = st.list(Collection::Todos)[i].clone();
            let changed = writing(st, reads, &still) && f(&mut st.list_mut(Collection::Todos)[i]);
            let t = &mut st.list_mut(Collection::Todos)[i];
            if matches!(actor, Actor::Kit(_)) && super::fell::put_back(t, &before) {
                return Ok(false);
            }
            // What a person's own write ends, they are answered at once.
            if changed && matches!(actor, Actor::Kit(_)) {
                super::fell::tell(st, i, &before["merge"]);
            }
            Ok(changed)
        })
        .map_err(|e| e.to_string())
    });
    match res {
        Ok(b) => b,
        Err(e) => {
            eprintln!("podio serve: can't update task {id}: {e}");
            false
        }
    }
}

/// `(central's gh login, None)`, unless `login` isn't mapped to central's gh login.
pub(super) fn answering_as_central(st: &State, login: &str) -> Result<String, Outcome> {
    let me = gh::gh_login();
    if me.is_none() {
        if let Some(l) = ratelimit::blocked("user", false) {
            return Err(no(503, l.message()));
        }
    }
    let mine = actions::github_login(&st.meta, login);
    match (&me, &mine) {
        (Some(m), Some(g)) if g.to_lowercase() == *m => Ok(m.clone()),
        _ => Err(no(
            403,
            format!(
                "approving uses central's gh login ({}), so only {} may click it; you are {}",
                me.as_deref().unwrap_or("unknown"),
                me.as_deref().unwrap_or("that account"),
                mine.as_deref().unwrap_or("not mapped to a GitHub login")
            ),
        )),
    }
}

/// How the person was checked for an action, as the store records it.
pub(super) struct Auth<'a> {
    stamp: &'a str,
    passkey: Option<&'a str>,
    at: Option<String>,
}

impl<'a> Auth<'a> {
    /// An action a page-set rule took on its own, stamped with the rule's key.
    pub(super) fn policy(stamp: &'a str) -> Self {
        Auth {
            stamp,
            passkey: None,
            at: None,
        }
    }

    fn of(su: &'a StepUp) -> Self {
        Auth {
            stamp: su.auth(),
            passkey: Some(&su.credential),
            at: su.at(),
        }
    }

    fn put(&self, payload: &mut Value) {
        payload["auth"] = json!(self.stamp);
        if let Some(p) = self.passkey {
            payload["stepup_passkey"] = json!(p);
        }
        if let Some(at) = &self.at {
            payload["stepup_at"] = json!(at);
        }
    }
}

/// The names an override's body confirms under `key`: None when absent, an error when it isn't a
/// non-empty list of names.
fn confirmed(body: &Value, key: &str) -> Result<Option<Vec<String>>, Outcome> {
    let Some(v) = body.get(key) else {
        return Ok(None);
    };
    let names: Option<Vec<String>> = v.as_array().and_then(|a| {
        a.iter()
            .map(|x| x.as_str().filter(|n| !n.is_empty()).map(str::to_string))
            .collect()
    });
    match names.filter(|n| !n.is_empty()) {
        Some(n) => Ok(Some(n)),
        None => Err(no(400, format!("{key} names what to merge past"))),
    }
}

/// Whether a merge's or an approval's body goes past something unmet, which needs a step-up made
/// for that very body.
pub(super) fn overrides(body: &Value) -> bool {
    ["override_red", "override_unmet"]
        .iter()
        .any(|k| body.get(k).is_some())
        || body.get("override") == Some(&Value::Bool(true))
}

/// What an approval's button said it goes over; empty when it named nothing.
fn said_over(body: &Value, su: &StepUp) -> Result<Vec<String>, Outcome> {
    let named = confirmed(body, "override_unmet")?;
    if named.is_some() && su.window_at.is_some() {
        return Err(actions::step_up_required(
            "approving over changes requested needs your passkey for this tap",
        ));
    }
    Ok(named.unwrap_or_default())
}

/// `POST /merge {todo, override?, override_unmet?, override_red?, head?, card}`. An override names
/// all its button said is unmet (`override_unmet`), and red (`override_red`), and needs `head` and a
/// step-up made for this request, never the window. One past red checks is never queued behind a
/// GitHub limit.
pub(super) fn merge(app: &App, login: &str, body: &Value, su: &StepUp) -> Outcome {
    let Some(id) = id_of(body, "todo") else {
        return no(404, "no such task");
    };
    let head = match head_of(body) {
        Ok(h) => h,
        Err(o) => return o,
    };
    let card = match card_named(body) {
        Ok(c) => c,
        Err(o) => return o,
    };
    let tap = Tap {
        id: &id,
        bound: Bound::Card(&card),
        head: head.as_deref(),
    };
    if let Err(o) = tap.still_now(app) {
        return o;
    }
    let past_red = match confirmed(body, "override_red") {
        Ok(p) => p,
        Err(o) => return o,
    };
    // A page drawn before the button named what is unmet sends no list. It confirmed nothing, so
    // the merge is refused once GitHub's own refusals had their say.
    let over = match confirmed(body, "override_unmet") {
        Ok(u) => (past_red.is_some() || body.get("override") == Some(&Value::Bool(true)))
            .then(|| u.unwrap_or_default()),
        Err(o) => return o,
    };
    if overrides(body) {
        if head.is_none() {
            return no(400, "an override names the head");
        }
        if su.window_at.is_some() {
            return actions::step_up_required("an override needs your passkey for this tap");
        }
    }
    if let Err(o) = not_rate_held(app, &id) {
        return o;
    }
    let auth = Auth::of(su);
    let over = over.as_deref();
    let out = merge_todo_now(app, &tap, login, over, past_red.as_deref(), &auth);
    if past_red.is_some() || over.is_some_and(<[String]>::is_empty) {
        return out;
    }
    hold_if_limited(app, &tap, login, "merge", over, &auth, None, out)
}

fn merge_todo_now(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    over: Option<&[String]>,
    past_red: Option<&[String]>,
    auth: &Auth<'_>,
) -> Outcome {
    let (id, head) = (tap.id, tap.head);
    let st = match tap.state_now(app) {
        Ok(s) => s,
        Err(o) => return o,
    };
    let mt = match merge_todo(&st, id) {
        Ok(m) => m,
        Err(o) => return o,
    };
    if is_set(mt.m.get("approve_only")) {
        return no(400, "this card only approves; it never merges");
    }
    if head.is_some_and(|h| h != mt.head) {
        return no(409, "the card is for another head; reload the page");
    }
    if handed_off(&mt.m) {
        return no(
            409,
            "already handed to GitHub; the card settles when it merges",
        );
    }
    if let Err(o) = held(&st, &mt) {
        return o;
    }
    let scope = app.scope.as_str();
    let named = over;
    let over = over.is_some() || past_red.is_some();
    if over && security::setting("override_person_classes", Some(scope)) == json!("refuse") {
        let rec = st
            .list(Collection::Prs)
            .iter()
            .find(|p| text(p, "url") == Some(mt.url.as_str()));
        if class_needs_person(&st, rec, &mt.head) {
            return no(403, "override refused: this PR's class needs a person, so it merges only once GitHub's checks and review pass");
        }
    }
    let page_cfg = match merge_page(&mt.repo) {
        Ok(p) => p,
        Err(why) => return no(403, why),
    };
    let gates = match gates_of(app, &mt) {
        Ok(g) => g,
        Err(o) => return o,
    };
    keep_gates(app, id, &gates);
    if let Err(o) = blocked_by(&gates) {
        return o;
    }
    let Some(busy) = app.claim(&format!("merge:{id}")) else {
        return no(409, "a merge for this task is already running");
    };
    let done = gh::run_merge(
        &mt.url,
        &mt.head,
        &gh::Past {
            over: named,
            red: past_red,
            given_over: tap.given_over(),
        },
        &page_cfg,
        &stored_clears(&mt.m),
        &|| tap.may_merge_now(app, &mt),
    );
    drop(busy);
    forget_check(app, id);
    if done.approved && done.sha.is_none() {
        let mut p = json!({"todo": mt.t["id"], "head": mt.head, "by": login, "as": gh::gh_login(),
                           "already": false});
        auth.put(&mut p);
        log_event(app, login, "merge.approved", &mt.url, &p);
    }
    if let Some(base) = &done.stacked {
        return hold_stacked(app, tap, login, &mt, base, auth.stamp);
    }
    if let Some((status, o)) = done.changed {
        log_event(
            app,
            login,
            "merge.failed",
            &mt.url,
            &json!({"todo": mt.t["id"], "head": mt.head, "by": login, "step": "card",
                    "error": o["error"]}),
        );
        if done.approved {
            let mut out = only_approved(&mt, &py_str(o.get("error")));
            if !o["held"].is_null() {
                out.1["held"] = o["held"].clone();
            }
            return out;
        }
        return (status, o);
    }
    if done.checks_refused {
        let err = done.error.unwrap_or_default();
        if done.approved && ratelimit::names_recorded_limit(&err) {
            // The rest are queued behind the limit, which logs it.
            if past_red.is_some()
                || named.is_some_and(<[String]>::is_empty)
                || crate::records::github::person_apart()
            {
                log_event(
                    app,
                    login,
                    "merge.failed",
                    &mt.url,
                    &json!({"todo": mt.t["id"], "head": mt.head, "by": login, "override": over,
                            "override_unmet": named, "override_red": past_red, "step": "checks",
                            "approved": true, "rate_limited": true, "error": err}),
                );
            }
            return (
                502,
                json!({"error": approved_but(&mt, &err), "approved": mt.head,
                       "cause": done.cause.map(Cause::name)}),
            );
        }
        // Neither is a refusal, so the approval isn't lost to it. A retry of a queued merge that got
        // no answer stays queued instead.
        let waits = match done.cause {
            Some(Cause::NotGreen) => Some("merging when checks are green"),
            Some(Cause::Unread) if matches!(tap.bound, Bound::Card(_)) => {
                Some("GitHub didn't answer after that, so podio merges it once it does")
            }
            _ => None,
        };
        let waits = waits.filter(|_| {
            done.approved
                && !over
                && !crate::records::github::person_apart()
                && leave_to_watch(app, tap, login, &mt, None, auth.stamp)
        });
        let mut p = json!({"todo": mt.t["id"], "head": mt.head, "by": login, "override": over,
                    "override_unmet": named, "override_red": past_red, "step": "checks", "error": err});
        if waits.is_some() {
            p["then"] = json!("watch");
        }
        log_event(app, login, "merge.failed", &mt.url, &p);
        if let Some(what) = waits {
            log_event(
                app,
                login,
                "merge.awaiting",
                &mt.url,
                &json!({"todo": mt.t["id"], "head": mt.head}),
            );
            return (
                202,
                json!({"id": mt.t["id"], "approved": mt.head, "via": "watch",
                       "message": format!("approved; {what}")}),
            );
        }
        if done.approved {
            let mut out = only_approved(&mt, &err);
            out.1["cause"] = json!(done.cause.map(Cause::name));
            return out;
        }
        return (
            409,
            json!({"error": err, "waiting": done.req.waiting, "failing": done.req.failing,
                   "blocked": done.req.blocked, "checks_refused": true,
                   "cause": done.cause.map(Cause::name)}),
        );
    }
    let unmet = done.req.unmet();
    if past_red.is_some() || (over && !unmet.is_empty() && done.req.blocked.is_empty()) {
        let mut p = json!({"todo": mt.t["id"], "head": mt.head, "by": login, "unmet": unmet,
                           "merged": done.sha.is_some(), "error": done.error});
        if past_red.is_some() {
            p["red"] = json!(done.past_red);
        }
        let asked = done.req.asked_changes();
        if !asked.is_empty() {
            p["changes_by"] = json!(asked);
        }
        auth.put(&mut p);
        log_event(app, login, "merge.override", &mt.url, &p);
    }
    if let Some(err) = &done.error {
        let refused =
            done.sha.is_none() && (!done.req.blocked.is_empty() || (!unmet.is_empty() && !over));
        let mut out = json!({"error": err, "waiting": done.req.waiting,
                             "failing": done.req.failing, "blocked": done.req.blocked,
                             "cause": done.cause.map(Cause::name)});
        if done.approved {
            out["approved"] = json!(mt.head);
            out["error"] = json!(approved_but(&mt, err));
        }
        return (if refused { 409 } else { 502 }, out);
    }
    if done.sha.is_none() && (done.queued || done.auto || done.fallback.is_some()) {
        let res = if let Some(f) = done.fallback {
            Handoff::Refused(f)
        } else if done.queued {
            Handoff::Queued
        } else {
            Handoff::Auto
        };
        return record_handoff(
            app,
            tap,
            login,
            &mt,
            done.via.as_deref(),
            res,
            done.approved,
        );
    }
    let sha = done.sha.unwrap_or_else(|| "unknown".into());
    let mut p =
        json!({"todo": mt.t["id"], "head": mt.head, "by": login, "merged": sha, "override": over});
    auth.put(&mut p);
    let past = done.req.by_name(done.req.past(&done.past_red));
    if past_red.is_some() || (over && !past.is_empty()) {
        record_overridden(app, login, &mt, &done.past_red, &past);
    }
    let first = if done.approved {
        "; approved it first"
    } else {
        ""
    };
    let overriding = if past_red.is_some() {
        Some(format!(
            "overridden by {login} past {}{first}",
            quote_all(&past)
        ))
    } else {
        (over && !unmet.is_empty()).then(|| {
            let past = done.req.by_name(unmet);
            format!("overriding: {}{first}", quote_all(&past))
        })
    };
    settle_merged(app, tap, login, &mt, p, overriding.as_deref(), auth)
}

/// A page action a GitHub rate limit held back, waiting for the watch to retry it at the head.
pub(super) fn rate_held(m: &Value) -> Option<&Value> {
    let l = &m["rate_limited"];
    (l.is_object() && l["head"] == m["head"] && !is_set(l.get("failed"))).then_some(l)
}

/// Refuses an action on a card whose earlier action waits out a GitHub rate limit.
fn not_rate_held(app: &App, id: &str) -> Result<(), Outcome> {
    let st = read(app)?;
    let Some(i) = find(&st, Collection::Todos, id) else {
        return Ok(());
    };
    match rate_held(&st.list(Collection::Todos)[i]["merge"]) {
        Some(l) => Err(no(
            409,
            format!(
                "already queued behind a GitHub limit; retrying at {}",
                hhmm(l)
            ),
        )),
        None => Ok(()),
    }
}

/// `HH:MM` of a held action's `retry_at`, in the scope's zone it was stored in.
fn hhmm(l: &Value) -> String {
    text(l, "retry_at")
        .and_then(|t| t.get(11..16))
        .unwrap_or("?")
        .to_string()
}

/// Turns an action GitHub's rate limit refused into one the watch retries at `retry_at`, stored on
/// the todo with who asked, how they were checked and what it was for; anything else passes
/// through. `prev` is the held action being retried. Gives up, logging `merge.failed`, after
/// `LIMIT_TRIES` tries or once retrying would run past `LIMIT_WINDOW` from the first.
#[expect(clippy::too_many_arguments, reason = "the action as it was asked")]
fn hold_if_limited(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    act: &str,
    over: Option<&[String]>,
    auth: &Auth<'_>,
    prev: Option<&Value>,
    out: Outcome,
) -> Outcome {
    let id = tap.id;
    // A retry runs on the machine's login, so an action of someone else is theirs to tap again.
    if (200..300).contains(&out.0) || crate::records::github::person_apart() {
        return out;
    }
    let now_s = clock::now_secs();
    let Some(l) = ratelimit::in_value(&out.1, now_s) else {
        return out;
    };
    let Ok(st) = read(app) else { return out };
    let Ok(mt) = merge_todo(&st, id) else {
        return out;
    };
    if prev.is_some_and(|p| p["head"] != mt.head.as_str()) {
        return out;
    }
    let tries = prev.and_then(|p| p["attempts"].as_u64()).unwrap_or(0) + 1;
    let first = prev
        .and_then(|p| text(p, "at"))
        .and_then(clock::parse)
        .unwrap_or(now_s);
    let wait = match tries {
        1 => 0,
        n => ratelimit::backoff(u32::try_from(n - 2).unwrap_or(u32::MAX)),
    };
    let retry_at = l.retry_at.max(now_s + wait);
    let zone = Zone::of(&st);
    let head = mt.head.as_str();
    let tid = mt.t["id"].clone();
    if tries > LIMIT_TRIES || retry_at - first > LIMIT_WINDOW {
        let why = format!(
            "GitHub limit: gave up after {tries} {}: {}",
            if tries == 1 { "try" } else { "tries" },
            l.reason
        );
        log_event(
            app,
            login,
            "merge.failed",
            &mt.url,
            &json!({"todo": tid, "head": head, "by": login, "step": act, "error": why,
                    "rate_limited": true}),
        );
        if let Some(p) = prev {
            let failed = with(
                &failed(p, Some(Cause::Limit), &why),
                json!({"tried_at": now()}),
            );
            edit_todo(app, &page_actor(), id, |t| {
                if t["merge"]["head"] != head {
                    return false;
                }
                obj(&mut t["merge"]).insert("rate_limited".into(), failed);
                true
            });
        }
        let mut gave_up = json!({"error": why, "rate_limited": true});
        if out.1["approved"].is_string() {
            gave_up["approved"] = out.1["approved"].clone();
            gave_up["error"] = json!(approved_but(&mt, &why));
        }
        return (503, gave_up);
    }
    let mut held = json!({"action": act, "head": head, "by": login, "auth": auth.stamp,
                      "passkey": auth.passkey, "override": over.is_some(),
                      "at": prev.and_then(|p| p.get("at")).cloned().unwrap_or_else(|| json!(now())),
                      "tried_at": now(), "retry_at": zone.iso(retry_at), "reason": l.reason,
                      "attempts": tries});
    if let Some(names) = over {
        held["override_unmet"] = json!(names);
    }
    keep(app, &mt, tap.given(&mt), &mut held);
    let set = edit_shown(app, &Actor::User(login.to_string()), tap, |t| {
        if !todo_open(t) || t["merge"]["head"] != head {
            return false;
        }
        obj(&mut t["merge"]).insert("rate_limited".into(), held.clone());
        true
    });
    if !set {
        return out;
    }
    log_event(
        app,
        login,
        "merge.rate_limited",
        &mt.url,
        &json!({"todo": tid, "head": head, "by": login, "action": act, "retry_at": held["retry_at"],
                "reason": l.reason, "attempts": tries}),
    );
    let mut queued = json!({"id": tid, "rate_limited": true, "retry_at": held["retry_at"],
                            "message": format!("Queued: GitHub limit, retrying at {}", hhmm(&held))});
    if out.1["approved"].is_string() {
        queued["approved"] = out.1["approved"].clone();
        queued["message"] = json!(format!(
            "Approved; the merge is queued: GitHub limit, retrying at {}",
            hhmm(&held)
        ));
    }
    (202, queued)
}

/// Retries each held action whose `retry_at` came, as the person asked it: the same PR, head and
/// class (`Given`), still open, every check the action makes run again before it writes.
fn watch_rate_held(app: &App, did: &mut Vec<Value>) {
    let Ok(st) = read(app) else { return };
    let now_s = clock::now_secs();
    for t in st.list(Collection::Todos) {
        let m = &t["merge"];
        let Some(l) = rate_held(m) else {
            if m["rate_limited"].is_object()
                && !is_set(m["rate_limited"].get("failed"))
                && todo_open(t)
            {
                let id = py_str(t.get("id"));
                log_event(
                    app,
                    "page",
                    "merge.failed",
                    &py_str(m.get("url")),
                    &json!({"todo": t["id"], "head": m["rate_limited"]["head"],
                            "error": "head moved while queued", "rate_limited": true}),
                );
                let p = failed(
                    &m["rate_limited"],
                    Some(Cause::Moved),
                    "head moved while queued",
                );
                edit_todo(app, &page_actor(), &id, |t2| {
                    obj(&mut t2["merge"]).insert("rate_limited".into(), p);
                    true
                });
                did.push(json!({"todo": t["id"], "failed": "head moved while queued"}));
            }
            continue;
        };
        if !todo_open(t) {
            continue;
        }
        let due_at = text(l, "retry_at").and_then(clock::parse).unwrap_or(0);
        if now_s < due_at {
            continue;
        }
        let id = py_str(t.get("id"));
        let by = py_str(l.get("by"));
        let head = py_str(l.get("head"));
        let act = text(l, "action").unwrap_or_default();
        let kinds = match act {
            "merge" => super::broker::MERGES,
            "approve-merge" => &["approve-merge"][..],
            _ => super::broker::APPROVALS,
        };
        // An override is retried only as the person signed it, with the names they confirmed.
        let overridden = l["override"] == true;
        let signed = |a: &Value| {
            !overridden || a["override"] == true && a["override_unmet"] == l["override_unmet"]
        };
        let expect = super::broker::Expect {
            scope: &app.scope,
            kinds,
            task: Some((&id, &head)),
            action: &signed,
        };
        let _on = match super::broker::on_behalf(l, &by, &expect) {
            Ok(g) => g,
            Err(why) => {
                eprintln!("podio serve: not retrying task {id}: {why}");
                continue;
            }
        };
        let Some(stamp) = text(l, "auth") else {
            log_event(
                app,
                "page",
                "merge.failed",
                &py_str(m.get("url")),
                &json!({"todo": t["id"], "head": head, "error": "queued action has no auth stamp",
                        "rate_limited": true}),
            );
            let p = failed(l, Some(Cause::Changed), "queued action has no auth stamp");
            edit_todo(app, &page_actor(), &id, |t2| {
                obj(&mut t2["merge"]).insert("rate_limited".into(), p);
                true
            });
            did.push(json!({"todo": t["id"], "failed": "queued action has no auth stamp"}));
            continue;
        };
        let auth = Auth {
            stamp,
            passkey: text(l, "passkey"),
            at: None,
        };
        let names = confirmed(l, "override_unmet").ok().flatten();
        let kept = merge_todo(&st, &id)
            .map_err(|(_, o)| py_str(o.get("error")))
            .and_then(|mt| kept_still(app, l, &mt))
            .and_then(|k| {
                if overridden && names.is_none() {
                    return Err("the override didn't name what it merges past; tap again".into());
                }
                Ok(k)
            });
        let kept = match kept {
            Ok(k) => k,
            Err(why) => {
                log_event(
                    app,
                    "page",
                    "merge.failed",
                    &py_str(m.get("url")),
                    &json!({"todo": t["id"], "head": head, "by": by, "step": act, "error": why,
                            "after_rate_limit": true}),
                );
                let p = with(
                    &failed(l, Some(Cause::Changed), &why),
                    json!({"tried_at": now()}),
                );
                edit_todo(app, &page_actor(), &id, |t2| {
                    obj(&mut t2["merge"]).insert("rate_limited".into(), p);
                    true
                });
                did.push(json!({"todo": t["id"], "failed": why}));
                continue;
            }
        };
        let tap = Tap {
            id: &id,
            bound: Bound::Given(&kept),
            head: Some(&head),
        };
        let over = names.as_deref().filter(|_| overridden);
        let out = match act {
            "merge" => merge_todo_now(app, &tap, &by, over, None, &auth),
            "approve-merge" => approve_merge_now(app, &tap, &by, &[], &auth),
            "approve" => approve_todo_now(app, &tap, &by, &[], &auth),
            _ => no(400, "unknown held action"),
        };
        if out.0 == 409 && py_str(out.1.get("error")).contains("already running") {
            continue;
        }
        let out = hold_if_limited(app, &tap, &by, act, over, &auth, Some(l), out);
        if out.1["rate_limited"] == true && out.0 == 202 {
            did.push(json!({"todo": t["id"], "rate_limited": out.1["retry_at"]}));
            continue;
        }
        if out.1["rate_limited"] == true {
            did.push(json!({"todo": t["id"], "failed": out.1["error"]}));
            continue;
        }
        // An approval that went through while nothing more could is not what was asked for.
        let half = out.0 == 200 && out.1["warning"].is_string() && {
            let open = |st: State| {
                find(&st, Collection::Todos, &id)
                    .is_some_and(|i| todo_open(&st.list(Collection::Todos)[i]))
            };
            read(app).is_ok_and(open)
        };
        let ok = (200..300).contains(&out.0) && !half;
        let err = py_str(out.1.get(if half { "warning" } else { "error" }));
        let cause = Cause::of(&out.1).or(half.then_some(Cause::Partial));
        // No answer isn't one: the action stays queued and is tried again.
        if !ok
            && cause == Some(Cause::Unread)
            && blind_now(app, &id, "rate_limited") <= no_answer_limit()
        {
            let retry_at = Zone::of(&st).iso(clock::now_secs() + UNREAD_RETRY);
            edit_todo(app, &page_actor(), &id, |t2| {
                let cur = &mut t2["merge"]["rate_limited"];
                if !cur.is_object() {
                    return false;
                }
                *cur = with(
                    &no_answer(cur),
                    json!({"retry_at": retry_at, "tried_at": now()}),
                );
                true
            });
            continue;
        }
        if !ok {
            log_event(
                app,
                "page",
                "merge.failed",
                &py_str(m.get("url")),
                &json!({"todo": t["id"], "head": head, "by": by, "step": act, "error": err,
                        "after_rate_limit": true}),
            );
        }
        edit_todo(app, &page_actor(), &id, |t2| {
            let mm = obj(&mut t2["merge"]);
            if ok {
                mm.shift_remove("rate_limited").is_some()
            } else if let Some(cur) = mm.get_mut("rate_limited") {
                *cur = with(&failed(cur, cause, &err), json!({"tried_at": now()}));
                true
            } else {
                false
            }
        });
        let mut d = json!({"todo": t["id"], "retried": act, "status": out.0});
        if half {
            d["failed"] = json!(err);
        }
        did.push(d);
    }
}

/// The red-check patterns `podio ready --approval-clears` stored on the todo.
pub(super) fn stored_clears(m: &Value) -> Vec<String> {
    m["approval_clears"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

fn stacked_why(base: &str) -> String {
    format!("stacked on {base}; merges after its base PR merges and GitHub retargets it")
}

/// Keeps the tap's merge for the watch, `stacked` on a base when it waits for one; false when the
/// card changed. An approval the watch already holds at the head is kept.
fn leave_to_watch(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    mt: &MergeTodo,
    stacked: Option<&str>,
    auth: &str,
) -> bool {
    let head = mt.head.clone();
    let mut fresh = json!({"by": login, "as": gh::gh_login(), "approved_at": now(), "head": head,
                       "reruns": [], "red": [], "via": "watch", "auth": auth});
    super::broker::hold(&mut fresh);
    fresh["title"] = mt.t["title"].clone();
    let kept = tap.given(mt);
    let task = py_str(mt.t.get("id"));
    edit_shown(app, &Actor::User(login.to_string()), tap, |t| {
        if t["merge"]["head"] != head.as_str() {
            return false;
        }
        let m = obj(&mut t["merge"]);
        let mut aw = m
            .get("awaiting")
            .filter(|a| a["head"] == head.as_str() && !is_set(a.get("failed")))
            .filter(|a| super::broker::sealed(&app.scope, &task, a))
            .cloned()
            .unwrap_or(fresh);
        if let Some(base) = stacked {
            aw["stacked"] = json!(base);
            pause(&mut aw);
        }
        kept.put(&mut aw);
        super::broker::seal(&app.scope, &task, &mut aw);
        m.insert("awaiting".into(), aw);
        true
    })
}

/// Holds a PR whose base isn't the default branch for the watch, which merges it once GitHub
/// retargets it there.
fn hold_stacked(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    mt: &MergeTodo,
    base: &str,
    auth: &str,
) -> Outcome {
    let head = mt.head.as_str();
    if !leave_to_watch(app, tap, login, mt, Some(base), auth) {
        return no(409, "the card changed while merging; reload the page");
    }
    log_event(
        app,
        login,
        "merge.stacked",
        &mt.url,
        &json!({"todo": mt.t["id"], "head": head, "base": base}),
    );
    (
        202,
        json!({"id": mt.t["id"], "stacked": base, "via": "watch", "message": stacked_why(base)}),
    )
}

/// Records what happened after asking GitHub to merge: queued, auto-merge on, or refused, in which
/// case the watch merges it once green. `approved` when GitHub has the person's approval by now.
fn record_handoff(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    mt: &MergeTodo,
    via: Option<&str>,
    res: Handoff,
    approved: bool,
) -> Outcome {
    let id = tap.id;
    let user = Actor::User(login.to_string());
    let head = mt.head.clone();
    let tid = mt.t["id"].clone();
    // What kept the merge from GitHub: its own refusal, or something podio saw before it asked.
    let not_handed = |why: &str| {
        let via = via.unwrap_or_default();
        if matches!(res, Handoff::NotAsked(_)) {
            format!("{via} not asked for: {why}")
        } else {
            format!("{via} refused: {why}")
        }
    };
    match &res {
        // The watch merges on the machine's login, which was just told it may not finish this.
        Handoff::Refused(f) if crate::records::github::person_refused() && approved => {
            (502, json!({"error": approved_but(mt, f), "approved": head}))
        }
        Handoff::Refused(f) if crate::records::github::person_refused() => no(502, f),
        Handoff::Refused(f) | Handoff::NotAsked(f) => {
            let why = (!gh::CLEAN_STATUS.is_match(f)).then(|| {
                f.lines()
                    .last()
                    .unwrap_or_default()
                    .chars()
                    .take(300)
                    .collect::<String>()
            });
            if let Some(w) = &why {
                log_event(
                    app,
                    login,
                    "merge.strategy_fallback",
                    &mt.url,
                    &json!({"todo": tid, "head": head, "via": via, "to": "watch", "why": w}),
                );
            }
            let mut aw = json!({"by": login, "as": gh::gh_login(), "approved_at": now(), "head": head,
                                "reruns": [], "red": [], "via": "watch"});
            let mut given = tap.given(mt);
            given.over = tap.given_over().to_vec();
            keep(app, mt, given, &mut aw);
            if let Some(w) = &why {
                aw["fallback"] = json!(not_handed(w));
            }
            let set = edit_shown(app, &user, tap, |t| {
                if t["merge"]["head"] != head.as_str() {
                    return false;
                }
                obj(&mut t["merge"]).insert("awaiting".into(), aw);
                true
            });
            if !set && approved {
                return only_approved(mt, "the card changed; reload the page");
            }
            if !set {
                return no(409, "the card changed while merging; reload the page");
            }
            log_event(
                app,
                login,
                "merge.awaiting",
                &mt.url,
                &json!({"todo": tid, "head": head, "via": "watch"}),
            );
            let tail = why
                .map(|w| format!(" ({})", not_handed(&w)))
                .unwrap_or_default();
            (
                202,
                json!({"id": tid, "approved": head, "via": "watch",
                       "message": format!("approved; podio merges it when its checks are green{tail}")}),
            )
        }
        Handoff::Queued | Handoff::Auto | Handoff::Merged(_) => {
            let queued = matches!(res, Handoff::Queued);
            let kind = if queued { "queued" } else { "auto" };
            let mut stamp = json!({"by": login, "at": now(), "head": head, "via": via});
            keep(app, mt, tap.given(mt), &mut stamp);
            // GitHub holds the merge by now, so the card says so whatever else changed on it.
            edit_todo(app, &user, id, |t| {
                if t["merge"]["head"] != head.as_str() {
                    return false;
                }
                let m = obj(&mut t["merge"]);
                m.insert(kind.into(), stamp);
                m.shift_remove(if queued { "queue_ejected" } else { "auto_off" });
                m.shift_remove("awaiting");
                true
            });
            log_event(
                app,
                login,
                if queued {
                    "merge.queued"
                } else {
                    "merge.auto_on"
                },
                &mt.url,
                &json!({"todo": tid, "head": head, "by": login, "via": via}),
            );
            if queued {
                (
                    202,
                    json!({"id": tid, "queued": true, "via": via,
                           "message": "in the merge queue; the card settles when GitHub merges it"}),
                )
            } else {
                (
                    202,
                    json!({"id": tid, "auto": true, "via": via,
                           "message": "auto-merge on: GitHub merges when requirements pass"}),
                )
            }
        }
    }
}

/// Stamps the PR's row with who merged it past what, red checks and all else, for the merged list
/// and digest.
fn record_overridden(app: &App, login: &str, mt: &MergeTodo, red: &[String], past: &[String]) {
    let stamp = json!({"by": login, "red": red, "past": past, "head": mt.head, "at": now()});
    let res = app.ctx.open().and_then(|mut s| {
        s.edit(&page_actor(), |st| {
            let rows = st.list_mut(Collection::Prs);
            let Some(p) = rows
                .iter_mut()
                .find(|p| text(p, "url") == Some(mt.url.as_str()))
            else {
                return Ok(false);
            };
            p["overridden"] = stamp;
            Ok(true)
        })
        .map_err(|e| e.to_string())
    });
    if let Err(e) = res {
        eprintln!("podio serve: can't record the override on {}: {e}", mt.url);
    }
}

/// Settles the task of a merge a tap just made. It merged whatever became of the task, so a task
/// that isn't settled is a warning, and the merge is logged by itself.
fn settle_merged(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    mt: &MergeTodo,
    done: Value,
    overriding: Option<&str>,
    auth: &Auth<'_>,
) -> Outcome {
    match settle_as_merged(app, tap, login, mt, &done, overriding, auth) {
        Ok(out) => (200, out),
        Err((_, e)) => {
            log_merged(app, login, mt, &done);
            (
                200,
                json!({"id": mt.t["id"], "merged": done["merged"],
                       "warning": format!("merged, but the task was not settled: {}", py_str(e.get("error")))}),
            )
        }
    }
}

/// Settles the task of a merge, logging `done`, its `merge.done`, in the same write.
fn settle_as_merged(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    mt: &MergeTodo,
    done: &Value,
    overriding: Option<&str>,
    auth: &Auth<'_>,
) -> Result<Value, Outcome> {
    let sha = py_str(done.get("merged"));
    let short: String = sha.chars().take(7).collect();
    let text = format!(
        "merged as {short}{}",
        overriding.map(|o| format!(", {o}")).unwrap_or_default()
    );
    let still = |now: &Seen<'_>| tap.landed(now, mt);
    let what = Settling {
        login,
        id: tap.id,
        action: "done",
        note: Some(&text),
        auth: auth.stamp,
        event: (!merge_logged(app, mt, done))
            .then(|| ("merge.done", mt.url.as_str(), done.clone())),
    };
    let (t, line) = settle(app, what, &still)?;
    let mut out = json!({"id": t["id"], "merged": sha});
    report_task(
        app,
        login,
        &t,
        &format!("The user merged {} from the page: {line}: {text}", mt.url),
        false,
    )
    .put(&mut out);
    out["delivered_to_central"] = json!(out["delivered_to"] == "central");
    Ok(out)
}

/// Settles the task of a merge the watch finds done on GitHub, by its PR and head whatever its card
/// says now, and logs it at the head GitHub merged; until then the next pass tries again.
fn settle_found_merged(
    app: &App,
    mt: &MergeTodo,
    entry: &Value,
    ms: &gh::MergeState,
    more: Value,
) -> Option<Value> {
    let by = py_str(entry.get("by"));
    let id = py_str(mt.t.get("id"));
    let auth = Auth {
        stamp: text(entry, "auth").unwrap_or(STEP_UP_AUTH),
        passkey: None,
        at: None,
    };
    let kept = Given::now(mt);
    let tap = Tap {
        id: &id,
        bound: Bound::Given(&kept),
        head: None,
    };
    let sha = ms.sha.as_deref();
    let approved = text(entry, "head").unwrap_or(&mt.head);
    let merged = ms.head.as_deref().unwrap_or(approved);
    let mut p = with(
        &json!({"todo": mt.t["id"], "head": merged, "by": by, "via": entry.get("via"),
                "merged": sha.unwrap_or("unknown")}),
        more,
    );
    let short = |h: &str| h.chars().take(7).collect::<String>();
    let other = (merged != approved).then(|| {
        p["approved_head"] = json!(approved);
        format!(
            "at {}, not the {} you approved",
            short(merged),
            short(approved)
        )
    });
    if let Err((_, e)) = settle_as_merged(app, &tap, &by, mt, &p, other.as_deref(), &auth) {
        let why = py_str(e.get("error"));
        eprintln!(
            "podio serve: {} merged, but task {id} isn't settled yet: {why}",
            mt.url
        );
        return None;
    }
    Some(json!({"todo": mt.t["id"], "merged": sha}))
}

/// `POST /approve-merge {todo, head?, card}`: approve at the pinned head and leave the merge to
/// GitHub (queue, auto-merge) or the watch once checks are green. Never merges on red. With
/// `override_unmet` naming changes requested it approves over them, and isn't queued behind a limit.
pub(super) fn approve_merge(app: &App, login: &str, body: &Value, su: &StepUp) -> Outcome {
    let Some(id) = id_of(body, "todo") else {
        return no(404, "no such task");
    };
    let head = match head_of(body) {
        Ok(h) => h,
        Err(o) => return o,
    };
    let card = match card_named(body) {
        Ok(c) => c,
        Err(o) => return o,
    };
    let tap = Tap {
        id: &id,
        bound: Bound::Card(&card),
        head: head.as_deref(),
    };
    if let Err(o) = tap.still_now(app) {
        return o;
    }
    if let Err(o) = not_rate_held(app, &id) {
        return o;
    }
    let over = match said_over(body, su) {
        Ok(o) => o,
        Err(o) => return o,
    };
    let auth = Auth::of(su);
    let out = approve_merge_now(app, &tap, login, &over, &auth);
    if !over.is_empty() {
        return out;
    }
    hold_if_limited(app, &tap, login, "approve-merge", None, &auth, None, out)
}

fn approve_merge_now(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    over: &[String],
    auth: &Auth<'_>,
) -> Outcome {
    let (id, head) = (tap.id, tap.head);
    let st = match tap.state_now(app) {
        Ok(s) => s,
        Err(o) => return o,
    };
    let mt = match merge_todo(&st, id) {
        Ok(m) => m,
        Err(o) => return o,
    };
    if is_set(mt.m.get("approve_only")) {
        return no(400, "this card only approves; it never merges");
    }
    if head.is_some_and(|h| h != mt.head) {
        return no(409, "the card is for another head; reload the page");
    }
    let aw = &mt.m["awaiting"];
    if aw["head"] == mt.head.as_str() && !is_set(aw.get("failed")) {
        return match text(aw, "stacked") {
            Some(b) => no(409, format!("already held: {}", stacked_why(b))),
            None => no(409, "already approved; it merges when its checks are green"),
        };
    }
    if handed_off(&mt.m) {
        return no(
            409,
            "already handed to GitHub; the card settles when it merges",
        );
    }
    if let Err(o) = held(&st, &mt) {
        return o;
    }
    let me = match answering_as_central(&st, login) {
        Ok(m) => m,
        Err(o) => return o,
    };
    let page_cfg = match merge_page(&mt.repo) {
        Ok(p) => p,
        Err(why) => return no(403, why),
    };
    let gates = match gates_of(app, &mt) {
        Ok(g) => g,
        Err(o) => return o,
    };
    if let Err(o) = blocked_by(&gates) {
        return o;
    }
    let Some(busy) = app.claim(&format!("merge:{id}")) else {
        return no(409, "an approval or merge for this task is already running");
    };
    let mut clears = approval_checks(&page_cfg);
    clears.extend(stored_clears(&mt.m));
    let still = || tap.may_merge_now(app, &mt);
    let (status, body) =
        gh::approve_and_rerun(&mt.url, &mt.head, &me, false, &clears, over, &still);
    let (status, body) = match text(&body, "unsaid") {
        Some(why) if status == 200 => (409, json!({"error": why})),
        _ => (status, body),
    };
    let mut handed = None;
    // GitHub would merge past a request it doesn't count that came after these; the watch won't.
    let over_some = body["over"].as_array().is_some_and(|o| !o.is_empty());
    let stacked = gh::stacked_base(&mt.repo, text(&body, "base"));
    if status == 200 && matches!(stacked, Ok(None)) {
        let (via, _) = gh::merge_via(&mt.repo, text(&body, "base"), &page_cfg);
        if !over_some && matches!(via.as_str(), "queue" | "auto-merge") {
            let req = gh::requirements(&mt.url, &mt.head);
            let clears = gh::approval_clears(&mt.url, &req, &stored_clears(&mt.m));
            let unread = |b: &&String| b.starts_with(page::REVIEWS_UNREAD);
            let late = if req.requests.is_empty() {
                req.blocked.iter().find(unread).cloned()
            } else {
                Some("changes were requested meanwhile".into())
            };
            let refused = req.checks.refusal(&clears, true);
            let res = match (refused.or(late), gh::merge_method(&mt.repo)) {
                (Some(why), _) => {
                    log_event(
                        app,
                        login,
                        "merge.failed",
                        &mt.url,
                        &json!({"todo": mt.t["id"], "head": mt.head, "by": login,
                                "step": "checks", "error": why, "then": "watch"}),
                    );
                    Handoff::NotAsked(why)
                }
                (None, Ok(flag)) => match still() {
                    Ok(()) => gh::hand_off(&mt.url, &mt.head, &via, flag),
                    // Kept for the watch only if the card is unchanged, which the write checks.
                    Err((_, o)) => Handoff::NotAsked(py_str(o.get("error"))),
                },
                (None, Err(e)) => Handoff::NotAsked(e),
            };
            handed = Some((via, res));
        }
    }
    drop(busy);
    forget_check(app, id);
    let tid = mt.t["id"].clone();
    if let Some((via, res)) = handed {
        let mut p = json!({"todo": tid, "head": mt.head, "by": login, "as": me,
                           "already": body["already"], "via": via});
        auth.put(&mut p);
        log_event(app, login, "merge.approved", &mt.url, &p);
        if let Handoff::Merged(sha) = res {
            let mut p =
                json!({"todo": tid, "head": mt.head, "by": login, "merged": sha, "via": via});
            auth.put(&mut p);
            return settle_merged(app, tap, login, &mt, p, None, auth);
        }
        let (status, mut out) = record_handoff(app, tap, login, &mt, Some(&via), res, true);
        for kind in ["queued", "auto"] {
            if out[kind] == true {
                if let Some(names) = rerun_cleared(app, id, &mt, kind) {
                    let said = py_str(out.get("message"));
                    out["message"] = json!(format!("{said}; re-running {}", names.join(", ")));
                }
            }
        }
        return (status, out);
    }
    if status != 200 {
        log_event(
            app,
            login,
            "merge.failed",
            &mt.url,
            &json!({"todo": tid, "head": mt.head, "by": login, "step": "approve", "error": body["error"]}),
        );
        return (status, body);
    }
    let errors = body["rerun_errors"].as_array().cloned().unwrap_or_default();
    let mut aw = json!({"by": login, "as": me, "approved_at": now(), "head": mt.head,
                        "reruns": body["reruns"], "red": body["red"], "via": "watch", "auth": auth.stamp});
    let mut given = tap.given(&mt);
    given.over = serde_json::from_value(body["over"].clone()).unwrap_or_default();
    keep(app, &mt, given, &mut aw);
    if !errors.is_empty() {
        aw["rerun_errors"] = json!(errors);
    }
    let unread = stacked.as_ref().err().cloned();
    let stacked = stacked.ok().flatten();
    if let Some(b) = &stacked {
        aw["stacked"] = json!(b);
        pause(&mut aw);
    }
    let user = Actor::User(login.to_string());
    let head = mt.head.clone();
    // The approval is on GitHub by now, whatever became of the card.
    let mut p =
        json!({"todo": tid, "head": mt.head, "by": login, "as": me, "already": body["already"]});
    auth.put(&mut p);
    log_event(app, login, "merge.approved", &mt.url, &p);
    let set = edit_shown(app, &user, tap, |t| {
        if t["merge"]["head"] != head.as_str() {
            return false;
        }
        obj(&mut t["merge"]).insert("awaiting".into(), aw);
        true
    });
    if !set {
        return only_approved(&mt, "the card changed; reload the page");
    }
    log_event(
        app,
        login,
        "merge.awaiting",
        &mt.url,
        &json!({"todo": tid, "head": mt.head, "reruns": body["reruns"], "rerun_errors": errors}),
    );
    let mut out = json!({"id": tid, "approved": mt.head, "reruns": body["reruns"],
                         "message": "approved; merging when checks are green"});
    if let Some(b) = &stacked {
        out["stacked"] = json!(b);
        out["message"] = json!(format!("approved; {}", stacked_why(b)));
    }
    if let Some(by) = body["held_by"].as_array().filter(|b| !b.is_empty()) {
        let by: Vec<String> = by.iter().map(|l| py_str(Some(l))).collect();
        out["message"] = json!(format!(
            "approved over changes requested; GitHub's rules hold the merge until {} approves or the review is dismissed",
            by.join(", ")
        ));
    }
    if let Some(e) = &unread {
        out["message"] = json!(format!(
            "approved; {e}, so it isn't merged until the watch can read it"
        ));
    }
    if !errors.is_empty() {
        let e: Vec<String> = errors.iter().map(|x| py_str(Some(x))).collect();
        out["warning"] = json!(e.join("; "));
    }
    (202, out)
}

/// `POST /approve {todo, head?, card}` for an Approve card: approve as central's gh login, only
/// while the PR is at the pinned head. Never merges.
pub(super) fn approve_todo(app: &App, login: &str, body: &Value, su: &StepUp) -> Outcome {
    let Some(id) = id_of(body, "todo") else {
        return no(404, "no such task");
    };
    let head = match head_of(body) {
        Ok(h) => h,
        Err(o) => return o,
    };
    let card = match card_named(body) {
        Ok(c) => c,
        Err(o) => return o,
    };
    let tap = Tap {
        id: &id,
        bound: Bound::Card(&card),
        head: head.as_deref(),
    };
    if let Err(o) = tap.still_now(app) {
        return o;
    }
    if let Err(o) = not_rate_held(app, &id) {
        return o;
    }
    let over = match said_over(body, su) {
        Ok(o) => o,
        Err(o) => return o,
    };
    let auth = Auth::of(su);
    let out = approve_todo_now(app, &tap, login, &over, &auth);
    if !over.is_empty() {
        return out;
    }
    hold_if_limited(app, &tap, login, "approve", None, &auth, None, out)
}

pub(super) fn approve_todo_now(
    app: &App,
    tap: &Tap<'_>,
    login: &str,
    over: &[String],
    auth: &Auth<'_>,
) -> Outcome {
    let (id, head) = (tap.id.to_string(), tap.head);
    let st = match tap.state_now(app) {
        Ok(s) => s,
        Err(o) => return o,
    };
    let mt = match merge_todo(&st, &id) {
        Ok(m) if is_set(m.m.get("approve_only")) => m,
        Ok(_) | Err((400, _)) => return no(400, "this task has no Approve button"),
        Err(o) => return o,
    };
    if head.is_some_and(|h| h != mt.head) {
        return no(409, "the card is for another head; reload the page");
    }
    let me = match answering_as_central(&st, login) {
        Ok(m) => m,
        Err(o) => return o,
    };
    if let Some(why) = merge_enabled(&mt.repo) {
        return no(403, why);
    }
    let gates = match gates_of(app, &mt) {
        Ok(g) => g,
        Err(o) => return o,
    };
    if let Err(o) = blocked_by(&gates) {
        return o;
    }
    let Some(busy) = app.claim(&format!("merge:{id}")) else {
        return no(409, "an approval or merge for this task is already running");
    };
    let (status, body) = gh::approve_and_rerun(&mt.url, &mt.head, &me, false, &[], over, &|| {
        tap.still_now(app)
    });
    drop(busy);
    forget_check(app, &id);
    let tid = mt.t["id"].clone();
    let mut p = json!({"todo": tid, "head": mt.head, "by": login, "as": me});
    if status == 200 {
        p["already"] = body["already"].clone();
    } else {
        p["error"] = body["error"].clone();
    }
    auth.put(&mut p);
    log_event(
        app,
        login,
        if status == 200 {
            "approve.done"
        } else {
            "approve.failed"
        },
        &mt.url,
        &p,
    );
    if status != 200 {
        return (status, body);
    }
    let already = body["already"] == true;
    let note = format!(
        "{}approved at {} as {me}; not merged",
        if already { "already " } else { "" },
        &mt.head[..7]
    );
    let still = |now: &Seen<'_>| {
        tap.landed(now, &mt)?;
        let asks = merge_todo(now.st, &id)?;
        if is_set(asks.m.get("approve_only")) {
            Ok(())
        } else {
            Err(no(409, "it asks for the merge too by now"))
        }
    };
    let what = Settling {
        login,
        id: &id,
        action: "done",
        note: Some(&note),
        auth: auth.stamp,
        event: None,
    };
    match settle(app, what, &still) {
        Ok((t, line)) => {
            let mut out =
                json!({"id": t["id"], "approved": mt.head, "already": already, "auth": auth.stamp});
            report_task(
                app,
                login,
                &t,
                &match auth.stamp.strip_prefix("policy:") {
                    Some(rule) => format!(
                        "The user's standing rule {rule} approved {}: {line}: {note}",
                        mt.url
                    ),
                    None => format!("The user approved {} from the page: {line}: {note}", mt.url),
                },
                auth.stamp.starts_with("policy:"),
            )
            .put(&mut out);
            out["delivered_to_central"] = json!(out["delivered_to"] == "central");
            (200, out)
        }
        Err((_, e)) => (
            200,
            json!({"id": tid, "approved": mt.head,
                   "warning": format!("approved, but the task was not settled: {}", py_str(e.get("error")))}),
        ),
    }
}

/// The Merge-all bar's id: what the button does, so a step-up binds to exactly these cards.
pub(super) fn batch_card(items: &Value) -> String {
    use sha2::{Digest as _, Sha256};
    let d = Sha256::digest(items.to_string().as_bytes());
    let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
    format!("batch@{hex}")
}

/// Whether a card still merges when green. `ready` stores `when_green` and `pending` while CI
/// runs; once GitHub was read for the card only that read counts: it holds while the read still
/// waits on something, or while the watch holds an approval at the head.
pub(super) fn when_green(m: &Value, check: Option<&Value>) -> bool {
    if !is_set(m.get("when_green")) {
        return false;
    }
    let Some(c) = check.filter(|c| c.get("ok").is_some_and(Value::is_boolean)) else {
        return true;
    };
    c["waiting"].as_array().is_some_and(|w| !w.is_empty())
        || (m["awaiting"].is_object() && m["awaiting"]["head"] == m["head"])
}

/// Whether a card is red only until the person approves, or still waits on checks: then a batch
/// approves it and the watch merges it once green.
fn wants_approval(t: Option<&Value>, check: Option<&Value>) -> bool {
    let m = t.and_then(|t| t.get("merge")).unwrap_or(&Value::Null);
    is_set(m.get("needs_approval"))
        || when_green(m, check)
        || check.is_some_and(|c| c["needs_approval"] == true)
}

/// `POST /merge-batch {items: [[todo, head, card], ...], card}`: each in order, merge it (no
/// override), or for a card red only until approval, approve it and let the watch merge it once
/// green. An item whose card changed is refused, and the rest go on.
pub(super) fn merge_batch(app: &App, login: &str, body: &Value, su: &StepUp) -> Outcome {
    // A page opened before the items named their cards posts pairs: it shows an older list.
    let pair = |x: &Value| x.as_array().is_some_and(|p| p.len() == 2);
    if body["items"].as_array().is_some_and(|l| l.iter().any(pair)) {
        return no(409, "the list changed; reload the page");
    }
    let Some(items) = batch_items(body.get("items")) else {
        return no(
            400,
            format!("expected a list of up to {BATCH_MAX} [task id, head sha, card] items"),
        );
    };
    let mut ids: Vec<&String> = items.iter().map(|(i, _, _)| i).collect();
    ids.sort();
    ids.dedup();
    if ids.len() != items.len() {
        return no(400, "a task is listed twice");
    }
    let Some(card) = text(body, "card").filter(|c| !c.is_empty()) else {
        return no(400, "name the card this acts on");
    };
    if card != batch_card(&body["items"]) {
        return no(409, "the list changed; reload the page");
    }
    let auth = Auth::of(su);
    let mut results = Vec::new();
    for (id, head, item_card) in &items {
        let tap = Tap {
            id,
            bound: Bound::Card(item_card),
            head: Some(head),
        };
        let st = read(app).ok();
        let t = st.as_ref().and_then(|st| {
            find(st, Collection::Todos, id).map(|i| st.list(Collection::Todos)[i].clone())
        });
        let m = t.as_ref().map_or(&Value::Null, |t| &t["merge"]);
        let waits = match (&st, text(m, "url")) {
            (Some(st), Some(url)) => waits_on(st, url, clock::now_secs()),
            _ => Vec::new(),
        };
        if !waits.is_empty() {
            let why = format!("held: {}", waits.join("; "));
            results.push(
                json!({"todo": id, "head": head, "status": 409, "step": "skip",
                                "error": format!("skipped, {why}"), "skipped": why, "held": waits}),
            );
            continue;
        }
        // A failed merge drops the kept check; read a fresh one so a green card still merges.
        let check = cached_check(app, id).or_else(|| {
            let url = text(m, "url").filter(|_| is_set(m.get("when_green")))?;
            Some(check_of(m, &gh::requirements(url, head), &app.scope))
        });
        let approve = wants_approval(t.as_ref(), check.as_ref());
        let checked = tap.still_now(app).and_then(|()| not_rate_held(app, id));
        let (status, out) = if let Err(o) = checked {
            o
        } else if approve {
            let o = approve_merge_now(app, &tap, login, &[], &auth);
            hold_if_limited(app, &tap, login, "approve-merge", None, &auth, None, o)
        } else {
            let o = merge_todo_now(app, &tap, login, None, None, &auth);
            hold_if_limited(app, &tap, login, "merge", None, &auth, None, o)
        };
        let mut r = json!({"todo": id, "head": head, "status": status,
                           "step": if approve { "approve" } else { "merge" }});
        if let Some(o) = out.as_object() {
            for (k, v) in o {
                r[k] = v.clone();
            }
        }
        // The page's line for an item that didn't merge is its error.
        if status == 200 && r["merged"].is_null() {
            r["error"] = r["warning"].clone();
        }
        results.push(r);
    }
    let logged: Vec<Value> = results
        .iter()
        .map(|r| {
            json!({"todo": r["todo"], "head": r["head"], "step": r["step"], "status": r["status"],
                   "merged": r.get("merged"), "approved": r.get("approved"), "error": r.get("error"),
                   "skipped": r.get("skipped")})
        })
        .collect();
    let mut p = json!({"by": login, "results": logged});
    auth.put(&mut p);
    log_event(app, login, "merge.batch", "page", &p);
    (200, json!({"results": results}))
}

/// The policy an Approve card is approved under: its PR's class, which the repo's gate config
/// maps to who must approve. Cards under one policy share an Approve-all bar.
pub(super) fn approve_policy(c: &Value) -> String {
    let class = text(c, "class")
        .filter(|x| !x.is_empty())
        .unwrap_or("unclassified");
    format!("class {class}: approve at the pinned head as central's gh login; never merges")
}

/// Whether the Approve-all bar takes this card: an Approve card GitHub was read for, with no
/// changes requested, no red or blocked check, no blocking gate and no action queued behind a rate limit.
pub(super) fn approve_ready(c: &Value) -> bool {
    let m = &c["merge"];
    if c["kind"] != "merge" || !is_set(m.get("approve_only")) || rate_held(m).is_some() {
        return false;
    }
    let Some(check) = c.get("merge_check").filter(|x| x.is_object()) else {
        return false;
    };
    let gated = c["gates"]
        .as_object()
        .is_some_and(|g| g.values().any(|x| x["blocks"] == true));
    !gated && !red_or_blocked(check)
}

pub(super) fn red_or_blocked(check: &Value) -> bool {
    check["blocked"].as_array().is_some_and(|b| !b.is_empty())
        || is_set(check.get("checks_red"))
        || is_set(check.get("changes_requested"))
}

/// The Approve-all bar's id: a digest of its policy and items, so a step-up binds to exactly
/// these cards under that policy.
pub(super) fn approve_batch_card(policy: &str, items: &Value) -> String {
    use sha2::{Digest as _, Sha256};
    let d = Sha256::digest(
        json!({"policy": policy, "items": items})
            .to_string()
            .as_bytes(),
    );
    let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
    format!("approve-batch@{hex}")
}

/// One Approve-all bar per policy that two or more ready Approve cards share.
fn approve_groups(cards: &[Value]) -> Vec<Value> {
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for c in cards.iter().filter(|c| approve_ready(c)) {
        let policy = approve_policy(c);
        let item = json!([c["todo"], c["merge"]["head"], c["id"]]);
        match groups.iter_mut().find(|(p, _)| *p == policy) {
            Some((_, items)) => items.push(item),
            None => groups.push((policy, vec![item])),
        }
    }
    groups
        .into_iter()
        .filter(|(_, items)| items.len() >= 2)
        .map(|(policy, items)| {
            let items = Value::Array(items);
            json!({"card": approve_batch_card(&policy, &items), "policy": policy, "items": items})
        })
        .collect()
}

fn batch_items(items: Option<&Value>) -> Option<Vec<(String, String, String)>> {
    let list = items?.as_array()?;
    if list.is_empty() || list.len() > BATCH_MAX {
        return None;
    }
    list.iter()
        .map(|x| {
            let t = x.as_array().filter(|p| p.len() == 3)?;
            let id = match &t[0] {
                Value::String(s) if !s.is_empty() && s.len() <= 40 => s.clone(),
                Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
                _ => return None,
            };
            let head = t[1].as_str().filter(|h| SHA40.is_match(h))?;
            let card = t[2]
                .as_str()
                .filter(|c| !c.is_empty() && c.len() <= actions::CARD_MAX)?;
            Some((id, head.to_string(), card.to_string()))
        })
        .collect()
}

/// Refuses an item of the Approve-all bar whose card is no longer an Approve card under the
/// policy the bar showed, or whose checks are red or blocked at its head.
fn approve_item_ok(app: &App, id: &str, head: &str, policy: &str) -> Result<(), Outcome> {
    let store = app.ctx.open_read_only().map_err(|e| no(500, e))?;
    let doc =
        page::build(&store, clock::now_secs(), Github::Off).map_err(|e| no(500, e.to_string()))?;
    let subject = format!("todo:{id}");
    let c = doc["cards"]
        .as_array()
        .and_then(|cs| cs.iter().find(|c| c["subject"] == subject.as_str()))
        .ok_or_else(|| no(409, "this is no longer a card for you; reload the page"))?;
    if !is_set(c["merge"].get("approve_only")) {
        return Err(no(400, "this task has no Approve button"));
    }
    if approve_policy(c) != policy {
        return Err(no(409, "its policy changed; reload the page"));
    }
    let m = &c["merge"];
    let url = text(m, "url").unwrap_or_default();
    let check = check_of(m, &gh::requirements(url, head), &app.scope);
    if red_or_blocked(&check) {
        // The card says why from its next draw on.
        forget_check(app, id);
        let mut why: Vec<String> = Vec::new();
        if let Some(red) = check["checks_red"].as_array().filter(|r| !r.is_empty()) {
            let names: Vec<String> = red.iter().map(|r| py_str(Some(r))).collect();
            why.push(format!("checks red: {}", names.join(", ")));
        }
        for b in check["blocked"].as_array().into_iter().flatten() {
            why.push(py_str(Some(b)));
        }
        if is_set(check.get("changes_requested")) {
            why.push(gh::OVER_CHANGES.into());
        }
        return Err(no(409, why.join("; ")));
    }
    Ok(())
}

/// `POST /approve-batch {items: [[todo, head, card], ...], policy, card}`: approves each Approve
/// card in order through the same guarded path as its own Approve button, under one fresh
/// step-up for this exact list and policy.
pub(super) fn approve_batch(app: &App, login: &str, body: &Value, su: &StepUp) -> Outcome {
    let Some(items) = batch_items(body.get("items")) else {
        return no(
            400,
            format!("expected a list of up to {BATCH_MAX} [task id, head sha, card] items"),
        );
    };
    let mut ids: Vec<&String> = items.iter().map(|(i, _, _)| i).collect();
    ids.sort();
    ids.dedup();
    if ids.len() != items.len() {
        return no(400, "a task is listed twice");
    }
    let Some(policy) = text(body, "policy").filter(|p| !p.is_empty()) else {
        return no(400, "name the policy the bar showed");
    };
    let Some(card) = text(body, "card").filter(|c| !c.is_empty()) else {
        return no(400, "name the card this acts on");
    };
    if card != approve_batch_card(policy, &body["items"]) {
        return no(409, "the list changed; reload the page");
    }
    let auth = Auth::of(su);
    let mut results = Vec::new();
    for (id, head, item_card) in &items {
        let tap = Tap {
            id,
            bound: Bound::Card(item_card),
            head: Some(head),
        };
        let checked = tap
            .still_now(app)
            .and_then(|()| approve_item_ok(app, id, head, policy))
            .and_then(|()| not_rate_held(app, id));
        let (status, out) = if let Err(o) = checked {
            o
        } else {
            let o = approve_todo_now(app, &tap, login, &[], &auth);
            hold_if_limited(app, &tap, login, "approve", None, &auth, None, o)
        };
        let mut r = json!({"todo": id, "head": head, "status": status, "step": "approve"});
        if let Some(o) = out.as_object() {
            for (k, v) in o {
                r[k] = v.clone();
            }
        }
        results.push(r);
    }
    let logged: Vec<Value> = results
        .iter()
        .map(|r| {
            json!({"todo": r["todo"], "head": r["head"], "status": r["status"],
                   "approved": r.get("approved"), "error": r.get("error"),
                   "warning": r.get("warning")})
        })
        .collect();
    let mut p = json!({"by": login, "policy": policy, "results": logged});
    auth.put(&mut p);
    log_event(app, login, "approve.batch", "page", &p);
    (200, json!({"policy": policy, "results": results}))
}

/// `GET /diff?todo=`: the unified diff of an open Merge card's PR at its pinned head, capped,
/// kept per PR and head.
pub(super) fn diff(app: &App, id: &str) -> Outcome {
    let st = match read(app) {
        Ok(s) => s,
        Err(o) => return o,
    };
    let Ok(mt) = merge_todo(&st, id) else {
        return no(404, "no open merge task with that id");
    };
    let key = (mt.url.clone(), mt.head.clone());
    if let Some(hit) = DIFFS
        .lock()
        .ok()
        .and_then(|d| d.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()))
    {
        return (200, hit);
    }
    let (status, body) = gh::diff(&mt.url, &mt.head);
    if status == 200 {
        if let Ok(mut d) = DIFFS.lock() {
            if d.len() >= DIFFS_KEPT {
                d.remove(0);
            }
            d.push((key, body.clone()));
        }
    }
    (status, body)
}

/// What the page shows about a merge todo: GitHub's requirements, and the PR's size and files at
/// the pinned head, who can bypass the repo's rules, and the merge strategy last used.
pub(super) fn check_of(m: &Value, req: &Req, scope: &str) -> Value {
    let head = text(m, "head").unwrap_or_default();
    let mut check = json!({"blocked": req.blocked, "waiting": req.waiting, "failing": req.failing,
                           "ok": req.ok, "at": now()});
    let url = text(m, "url").unwrap_or_default();
    let pr = &req.pr;
    let at_head = pr["headRefOid"] == head;
    let approves = !is_set(m.get("approve_only")) && at_head;
    let owes = approves && gh::needs_user_approval(pr, head, gh::gh_login().as_deref());
    let mut clears = gh::approval_clears(url, req, &stored_clears(m));
    // `ready` vetted `red` as cleared by approval; only the card shows it so, not the merge guard.
    if owes && is_set(m.get("needs_approval")) {
        clears.extend(
            m["red"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string)),
        );
    }
    if !req.requests.is_empty() {
        let named = req.requests.iter().map(page::Request::named);
        let asked: Vec<String> = [gh::CHANGES.to_string()].into_iter().chain(named).collect();
        check["changes_requested"] = json!(asked);
        let by: Vec<&str> = req.requests.iter().map(|r| r.login.as_str()).collect();
        check["changes_by"] = json!(by);
        let held = req.held_by(gh::gh_login().as_deref());
        if !held.is_empty() {
            check["changes_held"] = json!(held);
        }
    }
    let unmet = req.to_name(head);
    if !unmet.is_empty() {
        check["unmet"] = json!(unmet);
    }
    let red = req.checks.red_names(&clears);
    if !red.is_empty() {
        check["checks_red"] = json!(red);
        check["past"] = json!(req.past(&red));
    }
    let mut running = req.checks.running.clone();
    running.extend(req.checks.unread.iter().map(|u| format!("{u} (unread)")));
    if !running.is_empty() {
        check["checks_running"] = json!(running);
    }
    if owes || (approves && !req.until_approval.is_empty()) {
        check["needs_approval"] = json!(true);
        let mut until = req.until_approval.clone();
        if owes {
            // The approval answers red checks it clears, never someone's request for changes.
            let (asked, red): (Vec<_>, Vec<_>) =
                req.failing.iter().cloned().partition(|f| f == gh::CHANGES);
            until.extend(red);
            check["failing"] = json!(asked);
        }
        if !until.is_empty() {
            check["until_approval"] = json!(until);
        }
    } else if !req.until_approval.is_empty() {
        let red: Vec<&String> = req.failing.iter().chain(&req.until_approval).collect();
        check["failing"] = json!(red);
    }
    if at_head && pr.get("additions").is_some() {
        let files: Vec<Value> = pr["files"]
            .as_array()
            .into_iter()
            .flatten()
            .take(gh::FILES_SHOWN)
            .map(|f| {
                json!({"path": f.get("path"), "additions": f["additions"].as_i64().unwrap_or(0),
                       "deletions": f["deletions"].as_i64().unwrap_or(0)})
            })
            .collect();
        let n = pr["files"].as_array().map_or(0, Vec::len);
        check["detail"] = json!({"additions": pr["additions"], "deletions": pr["deletions"].as_i64().unwrap_or(0),
                                 "changed_files": pr["changedFiles"].as_i64().unwrap_or(i64::try_from(n).unwrap_or(0)),
                                 "files": files});
    }
    let repo = text(m, "url")
        .and_then(gh::repo_of)
        .map(|r| r.0)
        .unwrap_or_default();
    let level = security::setting("bypass_warning", Some(scope));
    if level != json!("off") {
        if let Some(mut by) = gh::repo_bypass(&repo, false) {
            by["level"] = level;
            check["bypass"] = by;
        }
    }
    if let Some(via) = gh::shown_via(&repo) {
        check["via"] = via;
    }
    if let Ok(Some(base)) = gh::stacked_on(pr) {
        check["stacked"] = json!(base);
    }
    check
}

/// Adds `merge_check` (and refreshed `gates`) to each Merge card, read from GitHub at most once
/// per `every` seconds per todo and head, and the deduplicated bypass lines to the document.
pub(super) fn add_checks(app: &App, doc: &mut Value, now_s: i64, every: i64, paused: bool) {
    let Some(cards) = doc.get_mut("cards").and_then(Value::as_array_mut) else {
        return;
    };
    let mut live = Vec::new();
    let mut bypass: Vec<Value> = Vec::new();
    for c in cards.iter_mut().filter(|c| c["kind"] == "merge") {
        let id = py_str(c.get("todo"));
        let m = c["merge"].clone();
        let (Some(url), Some(head)) = (text(&m, "url"), text(&m, "head")) else {
            continue;
        };
        if !MERGE_URL.is_match(url) {
            continue;
        }
        let key = scoped(app, &id);
        live.push(key.clone());
        let fresh = CHECKS.lock().ok().and_then(|ch| {
            ch.get(&key)
                .filter(|k| k.head == head && (paused || now_s - k.at < every))
                .map(|k| (k.found.clone(), k.gates.clone()))
        });
        let fresh = fresh.or_else(|| {
            paused.then(|| {
                let blocked = json!({"blocked": ["GitHub reads are paused: the rate limit is under build.github_reserve_percent"]});
                (blocked, None)
            })
        });
        let (check, gates) = fresh.unwrap_or_else(|| {
            let req = gh::requirements(url, head);
            let check = check_of(&m, &req, &app.scope);
            let gates = gate::refresh(&app.ctx, &page_actor(), url, head)
                .ok()
                .filter(|g| !g.gates.is_empty())
                .map(|g| Value::Object(g.gates));
            if let Ok(mut ch) = CHECKS.lock() {
                ch.insert(
                    key.clone(),
                    Check {
                        head: head.to_string(),
                        at: now_s,
                        found: check.clone(),
                        gates: gates.clone(),
                    },
                );
            }
            (check, gates)
        });
        if let Some(b) = check.get("bypass").filter(|b| b.is_object()) {
            if !bypass.iter().any(|x| x["repo"] == b["repo"]) {
                bypass.push(b.clone());
            }
        }
        let note = page::moved_note(&check);
        c["merge_check"] = check;
        if let Some(note) = note {
            c["merge_check"]["verdict_note"] = json!(note);
        }
        if let Some(g) = gates {
            c["gates"] = g;
        }
    }
    if let Ok(mut ch) = CHECKS.lock() {
        let mine = scoped(app, "");
        ch.retain(|k, _| !k.starts_with(&mine) || live.contains(k));
    }
    let ready: Vec<Value> = cards
        .iter()
        .filter(|c| ready_step(c).is_some())
        .map(|c| json!([c["todo"], c["merge"]["head"], c["id"]]))
        .collect();
    let approve = approve_groups(cards);
    if !bypass.is_empty() {
        doc["bypass"] = json!(bypass);
    }
    if ready.len() >= 2 {
        let items = Value::Array(ready);
        doc["merge_all"] = json!({"card": batch_card(&items), "items": items});
    }
    if !approve.is_empty() {
        doc["approve_all"] = Value::Array(approve);
    }
}

/// What the Merge-all bar would do for a card: `merge`, `approve`, or nothing.
pub(super) fn ready_step(c: &Value) -> Option<&'static str> {
    if c["kind"] != "merge" {
        return None;
    }
    let m = &c["merge"];
    let check = c.get("merge_check").filter(|x| x.is_object())?;
    let held = |k: &str| m[k].is_object() && m[k]["head"] == m["head"];
    if held("queued")
        || held("auto")
        || rate_held(m).is_some()
        || is_set(m.get("approve_only"))
        || is_set(c.get("waits_on"))
    {
        return None;
    }
    if held("awaiting")
        && is_set(m["awaiting"].get("stacked"))
        && !is_set(m["awaiting"].get("failed"))
    {
        return None;
    }
    if red_or_blocked(check) {
        return None;
    }
    let gated = c["gates"]
        .as_object()
        .is_some_and(|g| g.values().any(|x| x["blocks"] == true));
    if gated {
        return None;
    }
    if is_set(m.get("needs_approval"))
        || when_green(m, Some(check))
        || check["needs_approval"] == true
    {
        let aw = &m["awaiting"];
        return if aw["head"] == m["head"] && !is_set(aw.get("failed")) {
            None
        } else {
            Some("approve")
        };
    }
    (check["ok"] == true).then_some("merge")
}

/// The watch's period in seconds: `PODIO_MERGE_WATCH_EVERY`, else 30.
pub(super) fn await_every() -> i64 {
    std::env::var("PODIO_MERGE_WATCH_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(30)
}

pub(super) fn due(key: String, every: i64) -> bool {
    let now_s = clock::now_secs();
    let Ok(mut seen) = SEEN.lock() else {
        return false;
    };
    if seen.get(&key).is_some_and(|t| now_s - t < every) {
        return false;
    }
    seen.insert(key, now_s);
    true
}

fn age(stamp: &Value) -> i64 {
    stamp
        .as_str()
        .and_then(clock::parse)
        .map_or(i64::MAX, |t| clock::now_secs() - t)
}

/// Re-runs the red checks the approval clears on a PR GitHub holds, once, and notes it on the card;
/// their names, or None when there was nothing to re-run. They read the approval when they run, so
/// GitHub would otherwise wait on their old answer for ever.
fn rerun_cleared(app: &App, id: &str, mt: &MergeTodo, kind: &str) -> Option<Vec<String>> {
    let clears = stored_or_repo_clears(mt);
    if clears.is_empty() {
        return None;
    }
    let (names, runs) = gh::cleared_red(&mt.url, &clears)?;
    if names.is_empty() {
        return None;
    }
    // A red check that is no Actions run can't be re-run, but is noted, so the watch goes on to say so.
    let errors = gh::rerun_runs(&mt.url, &runs);
    let mut note = json!({"reran": now(), "reruns": &runs, "rerun_checks": &names});
    if !errors.is_empty() {
        note["rerun_errors"] = json!(errors);
    }
    held_note(app, id, kind, &note);
    log_event(
        app,
        "page",
        "merge.rerun",
        &mt.url,
        &json!({"todo": mt.t["id"], "head": mt.head, "checks": &names, "reruns": &runs, "errors": errors}),
    );
    (!runs.is_empty()).then_some(names)
}

fn held_note(app: &App, id: &str, kind: &str, note: &Value) {
    edit_todo(app, &page_actor(), id, |t| {
        let held = &mut t["merge"][kind];
        if !held.is_object() {
            return false;
        }
        *held = with(held, note.clone());
        true
    });
}

/// How often a job GitHub left out of a re-run is asked for again.
const LEFT_OUT_TRIES: u64 = 2;

/// Re-runs the red checks that the last re-run left out, and what to note on the card; None when it
/// left none, or has been asked often enough. `held` is the card's `auto`, `queued` or `awaiting`.
fn rerun_left_out(
    app: &App,
    mt: &MergeTodo,
    held: &Value,
    counts: &dyn Fn(&Value) -> bool,
) -> Option<Value> {
    let tries = held["left_out"].as_u64().unwrap_or(0);
    if tries >= LEFT_OUT_TRIES {
        return None;
    }
    let person = super::github_app::later(app, &py_str(held.get("by")));
    let found = gh::rerun_left_out(&mt.url, text(held, "reran")?, counts);
    drop(person);
    let (names, errors) = found?;
    log_event(
        app,
        "page",
        "merge.rerun",
        &mt.url,
        &json!({"todo": mt.t["id"], "head": mt.head, "checks": &names, "left_out": true, "errors": &errors}),
    );
    let mut note = json!({"reran": now(), "left_out": tries + 1, "rerun_checks": names});
    if !errors.is_empty() {
        note["rerun_errors"] = json!(errors);
    }
    Some(note)
}

/// Re-runs, once, the cancelled or red runs a newer green one hides from podio but not from GitHub;
/// what to note on the card.
fn unblock(app: &App, mt: &MergeTodo, held: &Value, pr: &Value, since: i64) -> Option<Value> {
    if since <= AWAIT_SETTLE || is_set(held.get("unblocked")) {
        return None;
    }
    let (names, jobs) = gh::superseded(pr)?;
    let person = super::github_app::later(app, &py_str(held.get("by")));
    let errors = gh::rerun_jobs(&mt.url, &jobs);
    let runs: Vec<&String> = jobs.keys().collect();
    drop(person);
    log_event(
        app,
        "page",
        "merge.rerun",
        &mt.url,
        &json!({"todo": mt.t["id"], "head": mt.head, "checks": &names, "reruns": &runs, "superseded": true, "errors": &errors}),
    );
    let mut note = json!({"unblocked": now(), "rerun_checks": names});
    if !errors.is_empty() {
        note["rerun_errors"] = json!(errors);
    }
    Some(note)
}

/// Tells the owner, once, that a PR the person approved is still not merged after `AWAIT_LATE`, and
/// what it waits on; what to note on the card.
fn tell_late(
    app: &App,
    t: &Value,
    mt: &MergeTodo,
    held: &Value,
    since: i64,
    waits: &[String],
) -> Option<Value> {
    if since <= AWAIT_LATE || is_set(held.get("late")) || is_set(held.get("stuck")) {
        return None;
    }
    let id = py_str(t.get("id"));
    let why = if waits.is_empty() {
        "GitHub gives no reason".to_string()
    } else {
        format!("it waits on {}", quote_some(waits))
    };
    log_event(
        app,
        "page",
        "merge.late",
        &mt.url,
        &json!({"todo": t["id"], "head": mt.head, "why": why}),
    );
    let mins = since / 60;
    let note = Note {
        kind: "fyi",
        reference: format!("task {id}"),
        summary: format!("{} is approved and has waited {mins} minutes to merge: {why}", mt.url),
        text: format!(
            "FROM: status page · KIND: task · REF: task {id}\n\nThe user approved {}, and it has waited {mins} minutes and still isn't merged: {why}. Find out why and fix it; the user has nothing left to tap. podio keeps trying, and says this once.\n",
            mt.url
        ),
        by_page: true,
    };
    actions::tell_owner(app, &py_str(held.get("by")), actions::owner_of(t), &note);
    Some(json!({"late": now()}))
}

/// The two above, for a PR GitHub holds, looked at every tenth pass.
fn nudge_blocked(
    app: &App,
    t: &Value,
    id: &str,
    mt: &MergeTodo,
    kind: &str,
    q: &Value,
) -> Option<Value> {
    let since = age(&q["at"]);
    if since <= AWAIT_SETTLE || !due(format!("{} blocked", scoped(app, id)), await_every() * 10) {
        return None;
    }
    let req = gh::requirements(&mt.url, &mt.head);
    if req.cause == Some(Cause::Unread) {
        return None;
    }
    let note = unblock(app, mt, q, &req.pr, since)
        .or_else(|| tell_late(app, t, mt, q, since, &waits_of(&req)))?;
    held_note(app, id, kind, &note);
    Some(json!({"todo": t["id"], "noted": note}))
}

fn waits_of(req: &gh::Req) -> Vec<String> {
    let unmet = req.by_name(req.unmet());
    req.blocked.iter().cloned().chain(unmet).collect()
}

/// Keeps a PR GitHub holds from waiting on a check nobody re-runs: re-runs what the approval clears
/// once, and tells the owner when it is red again after that.
fn nudge_held(
    app: &App,
    t: &Value,
    id: &str,
    mt: &MergeTodo,
    kind: &str,
    q: &Value,
) -> Option<Value> {
    if is_set(q.get("stuck")) || age(q.get("reran").unwrap_or(&q["at"])) <= AWAIT_SETTLE {
        return None;
    }
    if !is_set(q.get("reran")) {
        let person = super::github_app::later(app, &py_str(q.get("by")));
        let names = rerun_cleared(app, id, mt, kind);
        drop(person);
        return names.map(|n| json!({"todo": t["id"], "reran": n}));
    }
    let clears = stored_or_repo_clears(mt);
    let counts = |c: &Value| crate::records::ready::clears_on_approval(&clears, c);
    if let Some(note) = rerun_left_out(app, mt, q, &counts) {
        held_note(app, id, kind, &note);
        return Some(json!({"todo": t["id"], "reran": note["rerun_checks"]}));
    }
    let (names, _) = gh::cleared_red(&mt.url, &clears)?;
    if names.is_empty() {
        return None;
    }
    let why = format!(
        "{} still red after approval{}",
        names.join(", "),
        if q["reruns"].as_array().is_some_and(|r| !r.is_empty()) {
            " and one re-run"
        } else {
            ", with no Actions run to re-run"
        }
    );
    held_note(app, id, kind, &json!({"stuck": why}));
    log_event(
        app,
        "page",
        "merge.stuck",
        &mt.url,
        &json!({"todo": t["id"], "head": mt.head, "error": why}),
    );
    let why_said = why.replacen(&names.join(", "), &quote_some(&names), 1);
    let note = Note {
        kind: "fyi",
        reference: format!("task {id}"),
        summary: format!("{} is approved but can't merge: {why_said}", mt.url),
        text: format!(
            "FROM: status page · KIND: task · REF: task {id}\n\nThe user approved {} and GitHub is set to merge it, but {why_said}. It is yours to fix: the user has nothing left to tap.\n",
            mt.url
        ),
        by_page: true,
    };
    actions::tell_owner(app, &py_str(q.get("by")), actions::owner_of(t), &note);
    Some(json!({"todo": t["id"], "stuck": why}))
}

fn stored_or_repo_clears(mt: &MergeTodo) -> Vec<String> {
    let mut c = gh::repo_approval_checks(&mt.url);
    c.extend(stored_clears(&mt.m));
    c
}

/// Settles cards GitHub holds (queued, or auto-merge on) once merged; returns them to the person
/// when GitHub let go.
fn watch_held(app: &App, did: &mut Vec<Value>) {
    let Ok(st) = read(app) else { return };
    for t in st.list(Collection::Todos) {
        let m = &t["merge"];
        let kind = if is_set(m.get("queued")) {
            "queued"
        } else if is_set(m.get("auto")) {
            "auto"
        } else {
            continue;
        };
        if !todo_open(t) {
            continue;
        }
        let id = py_str(t.get("id"));
        if !due(format!("{} {kind}", scoped(app, &id)), await_every()) {
            continue;
        }
        let Ok(mt) = merge_todo(&st, &id) else {
            continue;
        };
        let q = m[kind].clone();
        let by = py_str(q.get("by"));
        let qhead = py_str(q.get("head"));
        let expect = super::broker::Expect {
            scope: &app.scope,
            kinds: super::broker::MERGES,
            task: Some((&id, &qhead)),
            action: &super::broker::any_action,
        };
        let _on = match super::broker::on_behalf(&q, &by, &expect) {
            Ok(g) => g,
            Err(why) => {
                eprintln!("podio serve: not settling task {id}: {why}");
                continue;
            }
        };
        let ms = gh::merge_state(&mt.url);
        if let Some(said) = &ms.no_access {
            answered(app, &id, kind, &q);
            // GitHub may still merge it, so it stays held; the owner looks into what it said.
            let waits = [format!("GitHub: {said}")];
            if let Some(note) = tell_late(app, t, &mt, &q, age(&q["at"]), &waits) {
                held_note(app, &id, kind, &note);
                did.push(json!({"todo": t["id"], "noted": note}));
            }
            continue;
        }
        let Some(state) = ms.state.as_deref() else {
            unread(app, &id, kind, &q);
            continue;
        };
        answered(app, &id, kind, &q);
        if state == "MERGED" {
            let more = json!({kind: true});
            did.extend(settle_found_merged(app, &mt, &q, &ms, more));
            continue;
        }
        if super::fell::over(&q) {
            continue;
        }
        let same_head = ms.head.as_deref() == q["head"].as_str();
        if state == "OPEN" && same_head && (ms.queued || ms.auto) {
            let base = gh::base_now(&mt.url).and_then(|pr| gh::stacked_on(&pr).ok().flatten());
            if let Some(base) = base {
                unhand_stacked(app, &id, &mt, kind, &q, &base, did);
            } else {
                did.extend(match kept_still(app, &q, &mt) {
                    Ok(_) => nudge_held(app, t, &id, &mt, kind, &q)
                        .or_else(|| nudge_blocked(app, t, &id, &mt, kind, &q)),
                    Err(why) => let_go(app, &id, &mt, kind, &q, &why),
                });
            }
            continue;
        }
        let cause = match (state, kind) {
            ("OPEN", _) if !same_head => Cause::Moved,
            ("OPEN", "queued") => Cause::Queue,
            ("OPEN", _) => Cause::AutoOff,
            _ => Cause::Closed,
        };
        let why = if state != "OPEN" {
            format!("the PR is {}", state.to_lowercase())
        } else if kind == "queued" {
            if same_head {
                format!(
                    "the merge queue removed it{}",
                    gh::queue_removal_reason(&mt.url)
                        .map(|r| format!(": {r}"))
                        .unwrap_or_default()
                )
            } else {
                "head moved while queued".into()
            }
        } else if same_head {
            "auto-merge was turned off on GitHub".into()
        } else {
            "head moved, which turns auto-merge off".into()
        };
        let gone = if kind == "queued" {
            "queue_ejected"
        } else {
            "auto_off"
        };
        if !un_hold(app, &id, kind, gone, (cause, &why), &q["head"]) {
            continue;
        }
        log_event(
            app,
            "page",
            if kind == "queued" {
                "merge.ejected"
            } else {
                "merge.auto_off"
            },
            &mt.url,
            &json!({"todo": t["id"], "head": q["head"], "why": why}),
        );
        let mut d = json!({"todo": t["id"]});
        d[if kind == "queued" {
            "ejected"
        } else {
            "auto_off"
        }] = json!(why);
        did.push(d);
    }
}

/// For how long GitHub has given no answer about a kept entry while a watch ran.
fn blind_for(entry: &Value) -> i64 {
    if is_set(entry.get("unread_at")) && age(&entry["unread_last"]) <= unread_gap() {
        age(&entry["unread_at"])
    } else {
        0
    }
}

/// `entry` while GitHub still gives no answer.
fn no_answer(entry: &Value) -> Value {
    let mut e = entry.clone();
    if blind_for(entry) == 0 {
        e["unread_at"] = json!(now());
        obj(&mut e).shift_remove("outage_told");
    }
    e["unread_last"] = json!(now());
    e
}

/// A card's kept entry as the store has it now: a pass can take long enough for its own copy to be
/// old.
fn kept_now(app: &App, id: &str, kind: &str) -> Value {
    let st = read(app).ok();
    st.and_then(|st| {
        let i = find(&st, Collection::Todos, id)?;
        Some(st.list(Collection::Todos)[i]["merge"][kind].clone())
    })
    .unwrap_or_default()
}

fn blind_now(app: &App, id: &str, kind: &str) -> i64 {
    blind_for(&kept_now(app, id, kind))
}

/// Notes on a card's kept entry since when GitHub gives no answer about it; for how long. `beat`
/// keeps the count going.
fn unread(app: &App, id: &str, kind: &str, entry: &Value) -> i64 {
    let mut now = kept_now(app, id, kind);
    if now["head"] != entry["head"] {
        return 0;
    }
    if blind_for(&now) == 0 {
        edit_todo(app, &page_actor(), id, |t| {
            let e = &mut t["merge"][kind];
            if !e.is_object() || e["head"] != entry["head"] {
                return false;
            }
            *e = no_answer(e);
            now = e.clone();
            true
        });
    }
    blind_for(&now)
}

/// Ends each approval that waited a day, whatever GitHub does or is asked.
fn end_expired(app: &App) -> bool {
    let Ok(st) = read(app) else { return false };
    let mut any = false;
    for (id, kind) in super::fell::expired(&st) {
        let why = "it wasn't merged within 24 hours of the tap; confirm it again";
        let mut ended = Value::Null;
        let todos = st.list(Collection::Todos);
        let url = find(&st, Collection::Todos, &id)
            .map(|i| py_str(todos[i]["merge"].get("url")))
            .unwrap_or_default();
        let done = edit_if(
            app,
            &page_actor(),
            &id,
            |now| {
                now.rely_on_pr(&url);
                super::fell::expired(now.st).contains(&(id.clone(), kind))
            },
            |t| {
                let e = &mut t["merge"][kind];
                *e = failed(e, Some(Cause::Expired), why);
                ended = t.clone();
                true
            },
        );
        if done {
            log_event(
                app,
                "page",
                "merge.failed",
                &py_str(ended["merge"].get("url")),
                &json!({"todo": ended["id"], "head": ended["merge"][kind]["head"],
                        "by": ended["merge"][kind]["by"], "expired": true, "error": why}),
            );
        }
        any |= done;
    }
    any
}

/// What must not wait for a pass of the watch, which takes as long as GitHub lets it: ending what
/// waited a day, keeping the count of the time without an answer, and saying so. True when it
/// changed a card.
fn beat(app: &App) -> bool {
    note_watching(app);
    let ended = end_expired(app);
    let count = |st: &mut State| {
        let held = super::fell::drop_unread_on_hold(st);
        let counted = super::fell::each_unread(st, |e| {
            let stale = age(&e["unread_last"]) > unread_gap() / 5;
            if stale {
                *e = no_answer(e);
            }
            stale
        });
        held || counted
    };
    if read(app).is_ok_and(|mut st| count(&mut st)) {
        let res = app.ctx.open().and_then(|mut s| {
            s.edit(&page_actor(), |st| {
                count(st);
                Ok(())
            })
            .map_err(|e| e.to_string())
        });
        if let Err(e) = res {
            eprintln!("podio serve: can't count the time without an answer: {e}");
        }
    }
    tell_outage(app);
    ended
}

/// Takes `unread`'s note off again, once GitHub answered.
fn answered(app: &App, id: &str, kind: &str, entry: &Value) {
    if !is_set(entry.get("unread_at")) {
        return;
    }
    edit_todo(app, &page_actor(), id, |t| {
        let e = &mut t["merge"][kind];
        super::fell::drop_unread(e)
    });
}

/// Takes `kind` (`queued` or `auto`) off a card GitHub no longer holds and says why under `gone`;
/// false when it wasn't there to take.
fn un_hold(
    app: &App,
    id: &str,
    kind: &str,
    gone: &str,
    (cause, why): (Cause, &str),
    head: &Value,
) -> bool {
    edit_todo(app, &page_actor(), id, |t| {
        if !is_set(t["merge"].get(kind)) {
            return false;
        }
        let m = obj(&mut t["merge"]);
        m.shift_remove(kind);
        m.insert(
            gone.into(),
            json!({"at": now(), "why": why, "head": head, "cause": cause.name()}),
        );
        true
    })
}

/// A PR GitHub holds on an approval that no longer covers what the card has. GitHub may still merge
/// the head it was given, but podio does nothing more on that approval: where it would re-run a
/// check for it, it takes the PR back from GitHub instead, and the card asks again.
fn let_go(app: &App, id: &str, mt: &MergeTodo, kind: &str, q: &Value, why: &str) -> Option<Value> {
    if age(&q["at"]) <= AWAIT_SETTLE
        || !due(format!("{} let go", scoped(app, id)), await_every() * 10)
    {
        return None;
    }
    let clears = stored_or_repo_clears(mt);
    let (red, _) = gh::cleared_red(&mt.url, &clears)?;
    if red.is_empty() {
        return None;
    }
    match gh::withdraw_handoff(&mt.url) {
        gh::Withdrawn::Off => {}
        gh::Withdrawn::Merged(_) => return None,
        gh::Withdrawn::Unknown(e) => {
            eprintln!("podio serve: can't take {} back from GitHub: {e}", mt.url);
            return None;
        }
    }
    if !un_hold(app, id, kind, "auto_off", (Cause::Changed, why), &q["head"]) {
        return None;
    }
    log_event(
        app,
        "page",
        "merge.auto_off",
        &mt.url,
        &json!({"todo": mt.t["id"], "head": q["head"], "why": why}),
    );
    Some(json!({"todo": mt.t["id"], "auto_off": why}))
}

/// Takes a PR GitHub would merge into a branch other than the default one back from GitHub, and
/// holds it for the watch like a stacked merge.
fn unhand_stacked(
    app: &App,
    id: &str,
    mt: &MergeTodo,
    kind: &str,
    q: &Value,
    base: &str,
    did: &mut Vec<Value>,
) {
    match gh::withdraw_handoff(&mt.url) {
        gh::Withdrawn::Off => {}
        gh::Withdrawn::Merged(_) => return,
        gh::Withdrawn::Unknown(e) => {
            eprintln!("podio serve: can't take {} back from GitHub: {e}", mt.url);
            return;
        }
    }
    let head = q["head"].as_str().unwrap_or(&mt.head).to_string();
    let mut aw = json!({"by": q.get("by"), "as": gh::gh_login(), "approved_at": now(), "head": head,
                    "reruns": [], "red": [], "via": "watch", "auth": q.get("auth"), "stacked": base});
    // The person's request travels with the merge it was for, and with what it was given for.
    for k in [
        "envelope",
        "url",
        "class",
        "clears",
        "over",
        "tapped_at",
        "seal",
        "title",
    ] {
        if let Some(v) = q.get(k) {
            aw[k] = v.clone();
        }
    }
    pause(&mut aw);
    let set = edit_todo(app, &page_actor(), id, |t| {
        if t["merge"]["head"] != head.as_str() {
            return false;
        }
        let m = obj(&mut t["merge"]);
        m.shift_remove(kind);
        m.insert("awaiting".into(), aw);
        true
    });
    if !set {
        eprintln!(
            "podio serve: took {} back from GitHub but the card changed; not held",
            mt.url
        );
        return;
    }
    log_event(
        app,
        "page",
        "merge.stacked",
        &mt.url,
        &json!({"todo": mt.t["id"], "head": head, "base": base, "from": kind}),
    );
    did.push(json!({"todo": mt.t["id"], "stacked": base}));
}

/// Why a held stacked PR's hold ends: its base PR closed without merging. None while it waits.
fn stacked_release(repo: &str, base: &str) -> Option<String> {
    let (url, state) = gh::pr_from(repo, base)?;
    (state == "CLOSED").then(|| {
        format!("its base PR {url} closed without merging, so it is still stacked on {base}; not merged")
    })
}

/// Puts `aw` for the approval `was` that a pass of the watch read, or takes it off. A card re-pinned
/// since has another one or none, and keeps that.
fn await_update(
    app: &App,
    id: &str,
    url: &str,
    was: &Value,
    aw: Option<Value>,
    cleared: Option<&str>,
) -> Value {
    let failed = aw.as_ref().and_then(|a| a.get("failed").cloned());
    edit_todo(app, &page_actor(), id, |t| {
        let now = &t["merge"]["awaiting"];
        if t["merge"]["url"] != url || !now.is_object() || now["head"] != was["head"] {
            return false;
        }
        if let Some(a) = aw {
            obj(&mut t["merge"]).insert("awaiting".into(), a);
            return true;
        }
        if cleared.is_some_and(|c| c.starts_with("head moved")) {
            if let Some(r) = crate::records::ready::reset_of(&t["merge"]) {
                obj(&mut t["merge"]).insert("reset".into(), r);
            }
        }
        obj(&mut t["merge"]).shift_remove("awaiting");
        true
    });
    if let Some(c) = cleared {
        log_event(
            app,
            "page",
            "merge.awaiting",
            url,
            &json!({"todo": id, "cleared": c}),
        );
    }
    match failed {
        Some(f) => json!({"todo": id, "failed": f}),
        None => json!({"todo": id, "cleared": cleared}),
    }
}

fn with(aw: &Value, extra: Value) -> Value {
    let mut a = aw.clone();
    if let (Some(o), Some(e)) = (a.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            o.insert(k.clone(), v.clone());
        }
    }
    a
}

/// Logs a stacked hold that ended unmerged.
fn release_stacked(app: &App, t: &Value, mt: &MergeTodo, why: &str) {
    log_event(
        app,
        "page",
        "merge.failed",
        &mt.url,
        &json!({"todo": t["id"], "head": mt.head, "error": why}),
    );
}

/// Settles a task whose approval is over once its PR is merged all the same, by hand say. Looked at
/// every tenth pass, since nothing else is done on it.
fn watch_over(app: &App, did: &mut Vec<Value>) {
    let Ok(st) = read(app) else { return };
    for t in st.list(Collection::Todos) {
        let m = &t["merge"];
        let Some(entry) = super::fell::over_here(m).filter(|_| todo_open(t)) else {
            continue;
        };
        // Whatever else is kept for the card has a watch of its own.
        if !super::fell::over_at_head(m) {
            continue;
        }
        let id = py_str(t.get("id"));
        let Ok(mt) = merge_todo(&st, &id) else {
            continue;
        };
        if !due(format!("{} over", scoped(app, &id)), await_every() * 10) {
            continue;
        }
        let expect = super::broker::Expect {
            scope: &app.scope,
            kinds: super::broker::APPROVALS,
            task: Some((&id, &mt.head)),
            action: &super::broker::any_action,
        };
        let by = py_str(entry.get("by"));
        let Ok(_on) = super::broker::on_behalf(entry, &by, &expect) else {
            continue;
        };
        let ms = gh::merge_state(&mt.url);
        if ms.state.as_deref() == Some("MERGED") && ms.head.as_deref() == Some(&mt.head) {
            let more = json!({"after_failure": true});
            did.extend(settle_found_merged(app, &mt, entry, &ms, more));
        }
    }
}

/// Whether an open card at `head` still needs the page's own verdict on the PR at `url`. A card the
/// person already approved keeps the class they saw.
fn unjudged(st: &State, url: &str, head: &str) -> bool {
    let row = st
        .list(Collection::Prs)
        .iter()
        .find(|p| text(p, "url") == Some(url));
    row.is_some_and(|p| !verdict::by_page(p, head))
        && st.list(Collection::Todos).iter().any(|t| {
            let m = &t["merge"];
            todo_open(t)
                && text(m, "url") == Some(url)
                && text(m, "head") == Some(head)
                && !["awaiting", "queued", "auto", "rate_limited"]
                    .iter()
                    .any(|k| is_set(m.get(*k)))
        })
}

/// The next open card's PR and head to ask garita about, each head at most every 20 watch periods.
fn next_unjudged(app: &App) -> Option<(String, String)> {
    let st = read(app).ok()?;
    st.list(Collection::Todos)
        .iter()
        .filter_map(|t| {
            let m = &t["merge"];
            Some((text(m, "url")?.to_string(), text(m, "head")?.to_string()))
        })
        .find(|(url, head)| {
            unjudged(&st, url, head)
                && due(
                    scoped(app, &format!("verdict:{url}@{head}")),
                    await_every() * 20,
                )
        })
}

/// Asks garita about each open card without a verdict of the page's own, for as long as the server
/// runs: one at a time over all the scopes, and apart from the watch, which reads the recorded
/// answer and so never waits for a garita that hangs.
pub(super) fn watch_verdicts(app: &Arc<App>) {
    static ASKING: Mutex<()> = Mutex::new(());
    let app = Arc::clone(app);
    std::thread::spawn(move || loop {
        while let Some((url, _)) = next_unjudged(&app) {
            let _one = ASKING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let moved = |st: &State, head: &str| !unjudged(st, &url, head);
            if let Err(e) = verdict::refresh(&app.ctx, &page_actor(), &url, moved) {
                eprintln!("podio serve: {url}'s verdict wasn't recorded: {e}");
            }
        }
        std::thread::sleep(Duration::from_secs(
            u64::try_from(await_every()).unwrap_or(30),
        ));
    });
}

/// Merges each approved card whose checks turned green; marks it failed if they stay red.
pub(super) fn watch_awaiting(app: &App) -> Vec<Value> {
    let mut did = Vec::new();
    if end_expired(app) {
        did.push(json!({"expired": true}));
    }
    watch_held(app, &mut did);
    watch_rate_held(app, &mut did);
    watch_over(app, &mut did);
    super::allow::watch(app, &mut did);
    let Ok(st) = read(app) else { return did };
    let limited = ratelimit::names_recorded_limit;
    for t in st.list(Collection::Todos) {
        if super::fell::reset_untold(t) {
            edit_todo(app, &page_actor(), &py_str(t.get("id")), |t| {
                let untold = super::fell::reset_untold(t);
                if untold {
                    t["merge"]["reset"]["told"] = json!(now());
                }
                untold
            });
        }
        let m = &t["merge"];
        if is_set(m.get("queued")) || is_set(m.get("auto")) {
            continue;
        }
        let aw = &m["awaiting"];
        if !todo_open(t) || !aw.is_object() {
            continue;
        }
        if super::fell::over(aw) {
            continue;
        }
        let id = py_str(t.get("id"));
        if !due(scoped(app, &id), await_every()) {
            continue;
        }
        let url = py_str(m.get("url"));
        if aw["head"] != m["head"] {
            did.push(await_update(app, &id, &url, aw, None, Some("head moved")));
            continue;
        }
        // A hold or an order is temporary, so the approval waits it out: it is neither refused nor
        // timed out meanwhile, and its clock goes on when the hold is met.
        let waits = waits_on(&st, &url, clock::now_secs());
        let refused = super::fell::waits_out_hold(aw);
        if !waits.is_empty() {
            still_waits(app, &id, aw);
        }
        if !waits.is_empty() || refused || is_set(aw.get("held")) {
            if refused || aw["held"] != json!(waits) {
                let mut a = if !waits.is_empty() {
                    let mut a = with(aw, json!({"held": waits}));
                    pause(&mut a);
                    a
                } else if is_set(aw.get("stacked")) {
                    with(aw, json!({"released_at": now()}))
                } else {
                    go_on(app, &id, aw, "released_at")
                };
                super::fell::drop_unread(&mut a);
                if let Some(o) = a.as_object_mut() {
                    o.remove("failed");
                    if waits.is_empty() {
                        o.remove("held");
                    }
                }
                did.push(await_update(app, &id, &url, aw, Some(a), None));
            }
            continue;
        }
        let Ok(mt) = merge_todo(&st, &id) else {
            continue;
        };
        let by = py_str(aw.get("by"));
        let awhead = py_str(aw.get("head"));
        let expect = super::broker::Expect {
            scope: &app.scope,
            kinds: super::broker::MERGES,
            task: Some((&id, &awhead)),
            action: &super::broker::any_action,
        };
        let _on = match super::broker::on_behalf(aw, &by, &expect) {
            Ok(g) => g,
            Err(why) => {
                eprintln!("podio serve: not merging task {id}: {why}");
                continue;
            }
        };
        let req = gh::requirements(&mt.url, &mt.head);
        if req.pr["state"] == "MERGED" && req.pr["headRefOid"] == mt.head.as_str() {
            let ms = gh::merge_state(&mt.url);
            let more = json!({"after_approval": true});
            did.extend(settle_found_merged(app, &mt, aw, &ms, more));
            continue;
        }
        let refused_read = match (req.cause, &req.blocked[..]) {
            (Some(Cause::NoAccess), [said, ..]) => Some(said.clone()),
            _ => None,
        };
        let limit_hit = req.blocked.iter().any(|b| limited(b));
        let base = if req.blocked.is_empty() {
            gh::stacked_on(&req.pr)
        } else {
            Ok(None)
        };
        let base_refused = base.as_ref().err();
        let base_refused = base_refused.filter(|e| gh::read_failed(e) == Cause::NoAccess);
        if let Some(said) = refused_read.as_ref().or(base_refused) {
            let why = format!("can't merge: {said}");
            log_event(
                app,
                "page",
                "merge.failed",
                &mt.url,
                &json!({"todo": t["id"], "head": mt.head, "by": by, "after_approval": true, "error": why}),
            );
            let a = failed(aw, Some(Cause::NoAccess), &why);
            did.push(await_update(app, &id, &url, aw, Some(a), None));
            continue;
        }
        if (req.cause == Some(Cause::Unread) && !limit_hit) || base.is_err() {
            // Only the time without an answer counts, however old the approval is.
            let blind = unread(app, &id, "awaiting", aw);
            if blind > no_answer_limit() {
                let why = NO_ANSWER;
                log_event(
                    app,
                    "page",
                    "merge.failed",
                    &mt.url,
                    &json!({"todo": t["id"], "head": mt.head, "by": by, "after_approval": true, "error": why}),
                );
                let a = failed(aw, Some(Cause::Unread), why);
                did.push(await_update(app, &id, &url, aw, Some(a), None));
            }
            continue;
        }
        // A merge below may still get no answer, so a card about to merge keeps its note until then.
        if !req.ok || matches!(base, Ok(Some(_))) {
            answered(app, &id, "awaiting", aw);
        }
        let noted = aw;
        let mut read = aw.clone();
        super::fell::drop_unread(&mut read);
        let aw = &read;
        let kept = match kept_still(app, aw, &mt) {
            Ok(k) => k,
            Err(why) => {
                log_event(
                    app,
                    "page",
                    "merge.failed",
                    &mt.url,
                    &json!({"todo": t["id"], "head": mt.head, "by": by, "after_approval": true, "error": why}),
                );
                let a = failed(aw, Some(Cause::Changed), &why);
                did.push(await_update(app, &id, &url, aw, Some(a), None));
                continue;
            }
        };
        if let Some(b) = req.blocked.iter().find(|b| b.starts_with("head moved")) {
            did.push(await_update(app, &id, &url, aw, None, Some(b)));
            continue;
        }
        if let Some(b) = req.blocked.iter().find(|b| limited(b)) {
            if aw.get("last_error").and_then(Value::as_str) != Some(b.as_str()) {
                let a = with(aw, json!({"last_error": b, "last_try": now()}));
                did.push(await_update(app, &id, &url, aw, Some(a), None));
            }
            continue;
        }
        if req.blocked.is_empty() {
            match base {
                Err(_) => continue,
                Ok(Some(base)) => {
                    if let Some(f) = stacked_release(&mt.repo, &base) {
                        release_stacked(app, t, &mt, &f);
                        let a = with(&failed(aw, Some(Cause::Base), &f), json!({"stacked": base}));
                        did.push(await_update(app, &id, &url, aw, Some(a), None));
                    } else if aw["stacked"] == base.as_str() {
                        still_waits(app, &id, aw);
                    } else {
                        let mut a = with(aw, json!({"stacked": base}));
                        pause(&mut a);
                        did.push(await_update(app, &id, &url, aw, Some(a), None));
                    }
                    continue;
                }
                Ok(None) if is_set(aw.get("stacked")) => {
                    let mut a = go_on(app, &id, aw, "retargeted_at");
                    if let Some(o) = a.as_object_mut() {
                        o.remove("stacked");
                    }
                    did.push(await_update(app, &id, &url, aw, Some(a), Some("stacked")));
                    continue;
                }
                Ok(None) => {}
            }
        }
        let req = req.given_over(&kept.over);
        let new = |r: &&page::Request| !kept.over.contains(&r.id);
        if let Some(r) = req.requests.iter().find(new) {
            let why = format!(
                "{} asked for changes your approval wasn't given over; confirm it again",
                r.login
            );
            log_event(
                app,
                "page",
                "merge.failed",
                &mt.url,
                &json!({"todo": t["id"], "head": mt.head, "by": by, "after_approval": true, "error": why}),
            );
            let a = failed(aw, Some(Cause::Reviews), &why);
            did.push(await_update(app, &id, &url, aw, Some(a), None));
            continue;
        }
        let since = age(&aw["approved_at"]);
        if req.ok {
            let auth = Auth {
                stamp: text(aw, "auth").unwrap_or(STEP_UP_AUTH),
                passkey: None,
                at: None,
            };
            let person = super::github_app::later(app, &by);
            if person.is_none() && super::github_app::needs_them_again(app, &by) {
                let f = "your GitHub sign-in locked again before the checks passed, and this machine isn't signed in as you: confirm once more with your passkey";
                log_event(
                    app,
                    "page",
                    "merge.failed",
                    &mt.url,
                    &json!({"todo": t["id"], "head": mt.head, "by": by, "after_approval": true, "error": f}),
                );
                let a = failed(aw, Some(Cause::SignIn), f);
                did.push(await_update(app, &id, &url, aw, Some(a), None));
                continue;
            }
            let tap = Tap {
                id: &id,
                bound: Bound::Given(&kept),
                head: Some(&mt.head),
            };
            let (status, body) = merge_todo_now(app, &tap, &by, None, None, &auth);
            if let Some(why) = crate::records::github::fell_back() {
                eprintln!(
                    "podio serve: merging {} for {by} on this machine's GitHub login: {why}",
                    mt.url
                );
            }
            drop(person);
            let err = py_str(body.get("error"));
            let cause = Cause::of(&body);
            let blind = cause == Some(Cause::Unread);
            // No answer is timed by itself; anything else by the approval.
            let in_time = if blind {
                blind_now(app, &id, "awaiting") <= no_answer_limit()
            } else {
                since <= AWAIT_LIMIT
            };
            let later = blind || cause == Some(Cause::NotGreen);
            if !blind {
                answered(app, &id, "awaiting", noted);
            }
            // A merge under way, a hold set meanwhile, or an approval alone: the next pass looks again.
            if status == 409 && (err.contains("already running") || body["held"].is_array())
                || status == 200 && body["merged"].is_null()
            {
                continue;
            }
            if status == 202 {
                let key = if body.get("stacked").is_some() {
                    "stacked"
                } else {
                    "handed_off"
                };
                did.push(json!({"todo": t["id"], key: body.get(key).or(body.get("via"))}));
                continue;
            }
            if status != 200 {
                log_event(
                    app,
                    "page",
                    "merge.failed",
                    &mt.url,
                    &json!({"todo": t["id"], "head": mt.head, "by": by, "after_approval": true, "error": err}),
                );
            }
            if status != 200 && (later || TRANSIENT.is_match(&err) || limited(&err)) && in_time {
                let mut a = with(aw, json!({"last_error": err, "last_try": now()}));
                if blind {
                    let n = no_answer(&kept_now(app, &id, "awaiting"));
                    for k in ["unread_at", "unread_last", "outage_told"] {
                        if let Some(v) = n.get(k) {
                            a[k] = v.clone();
                        }
                    }
                } else if let Some(note) = tell_late(app, t, &mt, aw, since, &[err]) {
                    a = with(&a, note);
                }
                did.push(await_update(app, &id, &url, aw, Some(a), None));
            } else if status != 200 {
                let why = if blind {
                    NO_ANSWER.to_string()
                } else if cause == Some(Cause::Unsure) {
                    format!("after your approval: {err}")
                } else {
                    format!("merge refused after approval: {err}")
                };
                let a = failed(aw, cause, &why);
                did.push(await_update(app, &id, &url, aw, Some(a), None));
            } else {
                did.push(json!({"todo": t["id"], "merged": body["merged"]}));
            }
            continue;
        }
        let noted = unblock(app, &mt, aw, &req.pr, since)
            .or_else(|| tell_late(app, t, &mt, aw, since, &waits_of(&req)));
        if let Some(note) = noted {
            did.push(await_update(app, &id, &url, aw, Some(with(aw, note)), None));
            continue;
        }
        let red_only = !req.failing.is_empty() && req.waiting.is_empty();
        let ended = if !req.blocked.is_empty() {
            Some((
                req.cause,
                format!("can't merge: {}", req.blocked.join(", ")),
            ))
        } else if red_only && since > AWAIT_SETTLE && !is_set(aw.get("reran")) {
            let person = super::github_app::later(app, &by);
            let (runs, errors) = gh::rerun_red(&mt.url);
            drop(person);
            let mut extra = json!({"reran": now(), "reruns": runs});
            if !errors.is_empty() {
                extra["rerun_errors"] = json!(errors);
            }
            did.push(await_update(
                app,
                &id,
                &url,
                aw,
                Some(with(aw, extra)),
                None,
            ));
            continue;
        } else if red_only && is_set(aw.get("reran")) && age(&aw["reran"]) > AWAIT_SETTLE {
            if let Some(note) = rerun_left_out(app, &mt, aw, &|_| true) {
                did.push(await_update(app, &id, &url, aw, Some(with(aw, note)), None));
                continue;
            }
            let why = format!(
                "{} still red after approval and one re-run",
                req.failing.join(", ")
            );
            Some((Some(req.unmet_cause()), why))
        } else if since > AWAIT_LIMIT {
            let why = format!(
                "{} still not green 3 hours after approval",
                req.unmet().join(", ")
            );
            Some((Some(req.unmet_cause()), why))
        } else {
            None
        };
        if let Some((cause, f)) = ended {
            log_event(
                app,
                "page",
                "merge.failed",
                &mt.url,
                &json!({"todo": t["id"], "head": mt.head, "error": f}),
            );
            did.push(await_update(
                app,
                &id,
                &url,
                aw,
                Some(failed(aw, cause, &f)),
                None,
            ));
        }
    }
    tell_outage(app);
    did
}

/// Says once that GitHub gives no answer, for all the cards it holds up.
fn tell_outage(app: &App) {
    if !read(app).is_ok_and(|st| super::fell::outage_due(&st)) {
        return;
    }
    let res = app.ctx.open().and_then(|mut s| {
        s.edit(&page_actor(), |st| {
            super::fell::tell_outage(st);
            Ok(())
        })
        .map_err(|e| e.to_string())
    });
    if let Err(e) = res {
        eprintln!("podio serve: can't say that GitHub doesn't answer: {e}");
    }
}

/// Runs `beat` for as long as the server runs, from before its first build, which can take as long as
/// a pass of the watch when GitHub hangs.
pub(super) fn watch_time(app: &Arc<App>) {
    let beating = Arc::clone(app);
    std::thread::spawn(move || loop {
        if beat(&beating) {
            beating.rebuild(true);
        }
        std::thread::sleep(Duration::from_secs(
            u64::try_from(await_every()).unwrap_or(30).min(30),
        ));
    });
}

/// Runs `watch_awaiting` every half minute for as long as the server runs.
pub(super) fn watch(app: &Arc<App>) {
    let app = Arc::clone(app);
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(
            u64::try_from(await_every()).unwrap_or(30),
        ));
        super::github_app::relock(&app, clock::now_secs());
        if !watch_awaiting(&app).is_empty() {
            app.rebuild(true);
        }
    });
}

/// The merge cards' gates and checks, refreshed for one todo after a gate changed.
pub(super) fn refresh_gates(app: &App, id: &str, url: &str, head: &str) -> Result<(), String> {
    let g = gate::refresh(&app.ctx, &page_actor(), url, head)?;
    let gates = Value::Object(g.gates);
    edit_todo(app, &page_actor(), id, |t| {
        obj(t).insert("gates".into(), gates);
        true
    });
    forget_check(app, id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_doesnt_count_and_an_hour_is_given_once() {
        let day = super::super::fell::LAST;
        let now_s = 1_800_000_000;
        let at = |s: i64| json!(clock::iso(now_s - s));
        let left = |e: &Value| {
            let tap = text(e, "tapped_at").and_then(clock::parse).unwrap();
            day - (now_s - tap)
        };
        let hour = LEFT;
        for (tapped, paused, had, is) in [
            (10 * hour, Some(4 * hour), false, 18 * hour),
            (10 * hour, None, false, 14 * hour),
            (90 * hour, Some(80 * hour), false, 14 * hour),
            (day - 60, Some(3), false, LEFT),
            (day - 60, Some(3), true, 63),
            (30 * hour, None, false, LEFT),
            (30 * hour, None, true, day - 30 * hour),
            // Nothing is won by a wait said to be older than the tap.
            (2 * hour, Some(50 * hour), false, day),
        ] {
            let mut e = json!({"tapped_at": at(tapped), "approved_at": at(tapped)});
            if let Some(p) = paused {
                e["paused_at"] = at(p);
            }
            if had {
                e["hour_given"] = at(0);
            }
            let r = resumed(&e, now_s, now_s);
            assert_eq!(left(&r), is, "{e}");
            assert!(r.get("paused_at").is_none(), "{r}");
            assert_eq!(is_set(r.get("hour_given")), had || is == LEFT, "{r}");
        }
        let e = json!({"paused_at": at(9)});
        assert_eq!(resumed(&e, now_s, now_s), json!({}), "no time is made up");
        // A wait known to have lasted until then only.
        let e = json!({"tapped_at": at(20 * hour), "paused_at": at(12 * hour)});
        assert_eq!(left(&resumed(&e, now_s, now_s - 9 * hour)), 7 * hour);
        assert_eq!(left(&resumed(&e, now_s, now_s - 15 * hour)), 4 * hour);
    }

    #[test]
    fn a_kept_entry_with_no_time_says_nothing_it_was_given_for() {
        let mut e = json!({"url": "u", "head": "h", "class": "standard", "clears": []});
        assert!(Given::of(&e).is_none());
        e["at"] = json!("2026-12-24T00:00:00+00:00");
        assert_eq!(
            Given::of(&e).unwrap().tapped_at,
            "2026-12-24T00:00:00+00:00"
        );
    }

    const H: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn only_an_unreadable_default_branch_is_transient() {
        assert!(TRANSIENT.is_match("can't read o/r's default branch"));
        assert!(!TRANSIENT.is_match("the default branch is protected"));
    }

    fn stored() -> Value {
        json!({"head": H, "when_green": true, "pending": ["ci"]})
    }

    #[test]
    fn when_green_follows_the_live_check_once_github_was_read() {
        let m = stored();
        assert!(when_green(&m, None), "nothing read yet");
        let paused = json!({"blocked": ["GitHub reads are paused"]});
        assert!(when_green(&m, Some(&paused)), "a pause is no read");
        let running =
            json!({"ok": false, "waiting": ["ci (pending)"], "failing": [], "blocked": []});
        assert!(when_green(&m, Some(&running)));
        let green = json!({"ok": true, "waiting": [], "failing": [], "blocked": []});
        assert!(!when_green(&m, Some(&green)), "stored pending is stale");
        let red = json!({"ok": false, "waiting": [], "failing": ["ci (failure)"], "blocked": []});
        assert!(!when_green(&m, Some(&red)));
        assert!(!when_green(&json!({"head": H}), Some(&running)));
    }

    #[test]
    fn an_approval_the_watch_holds_keeps_when_green() {
        let mut m = stored();
        m["awaiting"] = json!({"head": H, "by": "me"});
        let green = json!({"ok": true, "waiting": [], "failing": [], "blocked": []});
        assert!(when_green(&m, Some(&green)));
        m["awaiting"]["head"] = json!("b".repeat(40));
        assert!(!when_green(&m, Some(&green)));
    }

    #[test]
    fn merge_all_merges_a_when_green_card_whose_checks_are_green() {
        let green = json!({"ok": true, "waiting": [], "failing": [], "blocked": []});
        let card = json!({"kind": "merge", "merge": stored(), "merge_check": green});
        assert_eq!(ready_step(&card), Some("merge"));
        let running =
            json!({"ok": false, "waiting": ["ci (pending)"], "failing": [], "blocked": []});
        let card = json!({"kind": "merge", "merge": stored(), "merge_check": running});
        assert_eq!(ready_step(&card), Some("approve"));
    }
}
