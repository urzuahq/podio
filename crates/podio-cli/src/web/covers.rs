//! What a signed page action covers (spec/page.md, The broker). The broker makes each write a
//! person's action makes again, from that action and the store, and takes only the same one. What it
//! can't know before, such as a merge's commit or GitHub's words, each has a check of its own.

use std::path::Path;

use podio_state::{Collection, State};
use serde_json::{json, Map, Value};

use super::actions::{self, Answering, Settling};
use super::auth::{short, STEP_UP_AUTH};
use super::broker::{names_task, seal_holds, APPROVALS, MERGES, RULES};
use super::envelope::Public;
use super::merge::{merge_todo, stored_clears, LIMIT_WINDOW};
use crate::machine::security;
use crate::records::clock;
use crate::records::common::{is_set, obj, offered_replies, py_str, text};
use crate::records::derive::{settled, todo_open};
use crate::records::page;

/// What a tap leaves on its card's `merge` for podio or GitHub to carry out later.
const KEPT: [&str; 4] = ["rate_limited", "awaiting", "queued", "auto"];
/// The settings a policy answer changes, and those that say who may give one.
const POLICY: [&str; 9] = [
    "merge",
    "deploy",
    "release",
    "guard",
    "skills",
    "policy_set",
    "policy_via",
    "answerers",
    "github_logins",
];
/// How far a time a write sets may be from the broker's clock, in seconds.
const NEAR: i64 = 300;

/// A person's action, as the broker checked it.
pub(super) struct Signed<'a> {
    /// The envelope that carries it.
    pub env: &'a Value,
    pub login: &'a str,
    pub kind: &'a str,
    pub action: &'a Value,
    /// Whether it carries a passkey assertion that holds.
    pub asserted: bool,
    /// Whether the write is a later step the watch makes, not the action itself.
    pub later: bool,
    pub public: &'a Public,
}

type Change<'a> = (Option<&'a Value>, Option<&'a Value>);
/// A field and whether it is what the write may say there.
type Field<'a> = (&'a str, bool);

fn refuse<T>(why: impl std::fmt::Display) -> Result<T, String> {
    Err(format!("refused: the signed action doesn't cover {why}"))
}

/// Each doc of a keyed collection that differs, as it was and as it is.
fn changed<'a>(before: &'a State, after: &'a State, c: Collection) -> Vec<Change<'a>> {
    let (was, is) = (before.list(c), after.list(c));
    let same = |a: &Value, b: &Value| a["id"] == b["id"];
    let kept = was
        .iter()
        .map(|w| (Some(w), is.iter().find(|i| same(w, i))))
        .filter(|(w, i)| w != i);
    let made = is.iter().filter(|i| !was.iter().any(|w| same(w, i)));
    kept.chain(made.map(|i| (None, Some(i)))).collect()
}

/// The fields in which two objects differ.
fn fields<'a>(was: &'a Value, is: &'a Value) -> Vec<&'a str> {
    let keys = |v: &'a Value| v.as_object().into_iter().flat_map(Map::keys);
    let all = keys(was).chain(keys(is).filter(|k| was.get(*k).is_none()));
    all.filter(|k| was.get(*k) != is.get(*k))
        .map(String::as_str)
        .collect()
}

/// Whether a patch as the page itself changes what only a person's answer does.
pub(super) fn sets_policy(before: &State, after: &State) -> bool {
    POLICY
        .iter()
        .any(|k| before.meta.get(*k) != after.meta.get(*k))
}

fn near(v: &Value) -> bool {
    v.as_str()
        .and_then(clock::parse)
        .is_some_and(|t| (clock::now_secs() - t).abs() <= NEAR)
}

fn is_sha(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The commit a merge made, which GitHub may leave unsaid.
fn is_merged(v: &Value) -> bool {
    is_sha(v) || v == "unknown"
}

fn is_names(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
}

fn is_via(v: &Value) -> bool {
    v.is_null() || ["queue", "auto-merge", "watch"].iter().any(|via| v == *via)
}

/// Where `is` isn't `want`, which was made from `was` a moment after it. A time `want` sets is taken
/// when it is close to this clock.
fn differs(was: Option<&Value>, want: &Value, is: &Value, at: &str) -> Option<String> {
    if want == is {
        return None;
    }
    match (want, is) {
        (Value::Object(a), Value::Object(b)) => a
            .keys()
            .chain(b.keys().filter(|k| !a.contains_key(*k)))
            .find_map(|k| {
                let at = format!("{at}.{k}");
                match (a.get(k), b.get(k)) {
                    (Some(x), Some(y)) => differs(was.and_then(|w| w.get(k)), x, y, &at),
                    _ => Some(at),
                }
            }),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            a.iter().zip(b).enumerate().find_map(|(n, (x, y))| {
                let at = format!("{at}[{n}]");
                differs(was.and_then(|w| w.get(n)), x, y, &at)
            })
        }
        _ if was != Some(want) && near(want) && near(is) => None,
        _ => Some(at.to_string()),
    }
}

/// The first field of `p` that isn't one of `all`, or isn't what it may be.
fn wrong(p: &Value, all: &[Field<'_>]) -> Option<String> {
    let Some(o) = p.as_object() else {
        return Some("payload".into());
    };
    let bad = all.iter().find(|(_, ok)| !ok).map(|(k, _)| *k);
    let other = || o.keys().find(|k| !all.iter().any(|(f, _)| f == k));
    bad.or_else(|| other().map(String::as_str))
        .map(str::to_string)
}

impl Signed<'_> {
    fn is(&self, kinds: &[&str]) -> bool {
        kinds.contains(&self.kind)
    }

    /// The tasks an Accept, an Apply or a task button names.
    fn names_id(&self, id: &str) -> bool {
        self.is(&["todo", "accept", "apply"]) && py_str(self.action.get("id")) == id
    }

    /// Whether it names task `id` at `head`. A tap that sent no head names it in its card's id.
    fn names_at(&self, id: &str, head: &str) -> bool {
        let in_card = !self.later
            && head.len() == 40
            && self.action["head"].is_null()
            && py_str(self.action.get("todo")) == id
            && text(self.action, "card").is_some_and(|c| c.contains(&format!(":{head}:")));
        self.is(APPROVALS) && (names_task(self.action, id, head) || in_card)
    }

    /// Whether it is a standing rule that approves the card of task `id`.
    fn rules_on(&self, st: &State, id: &str) -> bool {
        self.later
            && self.is(RULES)
            && self.action["value"] == "on"
            && merge_todo(st, id).is_ok_and(|mt| {
                let class = page::class_of(st, &mt.url, &mt.head);
                mt.approve_only()
                    && self.action["key"] == format!("approvals.allow.approve.{class}")
            })
    }

    /// Whether it is about task `id` as `st` has it: at its head, or the head of what a tap left
    /// on it.
    fn about_task(&self, st: &State, id: &str) -> bool {
        let t = task(st, id);
        let m = t.map_or(&Value::Null, |t| &t["merge"]);
        let heads = std::iter::once(&m["head"]).chain(KEPT.iter().map(|k| &m[*k]["head"]));
        self.names_id(id)
            || self.rules_on(st, id)
            || heads
                .filter_map(Value::as_str)
                .any(|h| self.names_at(id, h))
    }

    /// The passkey that signed it, as the store names one.
    fn passkey(&self) -> Option<String> {
        let id = text(&self.env["assertion"], "credential");
        id.filter(|_| self.asserted).map(short)
    }

    /// How a write says the person was checked. Only the page knows whether an action without a
    /// passkey came from a signed-in session, so there `said` counts, as one of those two.
    fn auth(&self, said: &Value) -> Option<String> {
        if self.later && self.is(RULES) {
            return Some(format!("policy:{}", py_str(self.action.get("key"))));
        }
        if self.asserted {
            return Some(STEP_UP_AUTH.into());
        }
        said.as_str()
            .filter(|s| matches!(*s, "passkey" | "none"))
            .map(str::to_string)
    }

    /// `auth` and `stepup_passkey` of an event. A later step may leave the passkey out.
    fn stamped(&self, p: &Value) -> [Field<'static>; 2] {
        let named = match (p.get("stepup_passkey"), self.passkey()) {
            (Some(said), Some(key)) => *said == key,
            (None, key) => self.later || key.is_none(),
            (Some(_), None) => false,
        };
        let auth = self.auth(&p["auth"]).is_some_and(|a| p["auth"] == a);
        [("auth", auth), ("stepup_passkey", named)]
    }

    /// What a merge signed to go past: whether anything, what is unmet and which checks are red.
    fn over(&self) -> [Value; 3] {
        let (unmet, red) = (&self.action["override_unmet"], &self.action["override_red"]);
        if self.kind != "merge" || (self.action["override"] != true && red.is_null()) {
            return [json!(false), Value::Null, Value::Null];
        }
        let unmet = if unmet.is_null() { &json!([]) } else { unmet };
        [json!(true), unmet.clone(), red.clone()]
    }

    /// Checks what a patch makes of the store.
    pub(super) fn covers_patch(&self, before: &State, after: &State) -> Result<(), String> {
        let mut want = before.clone();
        let keyed = [Collection::Decisions, Collection::Todos, Collection::Inbox];
        let wrote: Vec<_> = keyed
            .into_iter()
            .flat_map(|c| changed(before, after, c).into_iter().map(move |w| (c, w)))
            .collect();
        match wrote[..] {
            [] => {}
            [(Collection::Inbox, (None, Some(is)))] => self.tells(&mut want, is)?,
            [(Collection::Decisions, (Some(_), Some(is)))] => self.answers(&mut want, is)?,
            [(Collection::Todos, (Some(was), Some(is)))] => {
                let id = py_str(was.get("id"));
                if !todo_open(was) || !self.about_task(before, &id) {
                    return refuse(format!("task {id} as it is"));
                }
                if fields(was, is) == ["merge"] {
                    self.covers_kept(before, &id, &was["merge"], &is["merge"])?;
                    set_merge(&mut want, &id, &is["merge"]);
                } else {
                    self.settles(&mut want, &id, was, is)?;
                }
            }
            _ => return refuse("a change to those records"),
        }
        let meta = |st: &State| Value::Object(st.meta.clone());
        if let Some(at) = differs(Some(&meta(before)), &meta(&want), &meta(after), "setting") {
            return refuse(at);
        }
        for c in Collection::ALL {
            if want.list(c) == after.list(c) {
                continue;
            }
            let all = |st: &State| Value::Array(st.list(c).to_vec());
            if let Some(at) = differs(Some(&all(before)), &all(&want), &all(after), c.name()) {
                return refuse(at);
            }
        }
        Ok(())
    }

    /// Word to central about what it names. Its words are the page's.
    fn tells(&self, want: &mut State, is: &Value) -> Result<(), String> {
        let about = text(is, "ref").unwrap_or_default();
        let (Some(summary), Some(said), true) = (
            text(is, "summary"),
            text(is, "text"),
            self.about_ref(want, about),
        ) else {
            return refuse(format!("an inbox item about {about:?}"));
        };
        actions::write_inbox(
            want,
            &actions::from_person(self.login),
            about,
            summary,
            said,
        );
        Ok(())
    }

    fn about_ref(&self, st: &State, about: &str) -> bool {
        if let Some(id) = about.strip_prefix("decision ") {
            return self.kind == "answer" && py_str(self.action.get("id")) == id;
        }
        if let Some(id) = about.strip_prefix("task ") {
            return self.about_task(st, id);
        }
        self.names_pr(about)
    }

    /// Whether it approves the PR at `url` from its gate card.
    fn names_pr(&self, url: &str) -> bool {
        self.kind == "approve"
            && !self.later
            && self.action["todo"].is_null()
            && text(self.action, "subject") == Some(page::pr_subject(url).as_str())
    }

    /// Done, Not doing or a note. What a merge, an approval, an Accept or an Apply notes on its task
    /// says what GitHub or git did, so those words are the page's.
    fn settles(&self, want: &mut State, id: &str, was: &Value, is: &Value) -> Result<(), String> {
        let notes = |t: &Value| t["notes"].as_array().map_or(0, Vec::len);
        let added = is["notes"]
            .as_array()
            .and_then(|n| n.last())
            .filter(|_| notes(is) == notes(was) + 1);
        let (action, note) = if self.kind == "todo" {
            let action = text(self.action, "action").unwrap_or_default();
            (action, actions::note_of(self.action))
        } else {
            let Some(said) = added.and_then(|n| text(n, "text")) else {
                return refuse(format!("task {id} without a note of what was done"));
            };
            ("done", Some(said.to_string()))
        };
        let said = match action {
            "done" => &is["done_auth"],
            "skip" => &is["skipped_auth"],
            "note" if note.is_some() => added.map_or(&Value::Null, |n| &n["auth"]),
            _ => return refuse(format!("that change to task {id}")),
        };
        let Some(auth) = self.auth(said) else {
            return refuse(format!("how task {id} says the person was checked"));
        };
        let Some(i) = actions::find(want, Collection::Todos, id) else {
            return refuse(format!("task {id}"));
        };
        let what = Settling {
            login: self.login,
            id,
            action,
            note: note.as_deref(),
            auth: &auth,
            event: None,
        };
        actions::write_settled(want, i, &what);
        Ok(())
    }

    /// What a tap leaves on its card to be carried out later: one entry, for the card as the store
    /// has it, and nothing else but what that entry takes the place of.
    fn covers_kept(&self, st: &State, id: &str, was: &Value, is: &Value) -> Result<(), String> {
        let all = fields(was, is);
        let mut set = all.iter().copied().filter(|f| is.get(f).is_some());
        let (Some(kind), None) = (set.next(), set.next()) else {
            return refuse(format!("merge of task {id}"));
        };
        let ends: &[&str] = match kind {
            "queued" => &["awaiting", "queue_ejected"],
            "auto" => &["awaiting", "auto_off"],
            _ => &[],
        };
        if let Some(f) = all.iter().find(|f| **f != kind && !ends.contains(f)) {
            return refuse(format!("merge.{f} of task {id}"));
        }
        match self.wrong_kept(st, id, kind, &was[kind], &is[kind]) {
            Some(f) => refuse(format!("merge.{kind}.{f} of task {id}")),
            None => Ok(()),
        }
    }

    /// The first field of a kept entry `e` the tap didn't put there. `was` is the entry it takes the
    /// place of, from which a second tap goes on.
    fn wrong_kept(
        &self,
        st: &State,
        id: &str,
        kind: &str,
        was: &Value,
        e: &Value,
    ) -> Option<String> {
        let Ok(mt) = merge_todo(st, id) else {
            return Some("url".into());
        };
        let goes_on = |k: &str| e.get(k).is_some() && e.get(k) == was.get(k);
        let time = |k: &str| near(&e[k]) || goes_on(k);
        let absent = |k: &str| e.get(k).is_none();
        let tapped = if self.later {
            KEPT.iter().any(|k| mt.m[*k]["tapped_at"] == e["tapped_at"])
        } else {
            near(&e["tapped_at"])
        };
        let kept_over = || KEPT.iter().any(|k| mt.m[*k]["over"] == e["over"]);
        let over = !self.later && is_names(&self.action["override_unmet"]) || kept_over();
        let mut all = vec![
            ("by", e["by"] == self.login),
            (
                "head",
                e["head"] == mt.head.as_str() && self.names_at(id, &mt.head),
            ),
            ("url", e["url"] == mt.url.as_str()),
            ("class", e["class"] == mt.class.as_str()),
            ("clears", e["clears"] == json!(stored_clears(&mt.m))),
            ("title", e["title"] == mt.t["title"] || goes_on("title")),
            ("tapped_at", tapped),
            ("over", absent("over") || is_names(&e["over"]) && over),
            (
                "envelope",
                e["envelope"] == *self.env || goes_on("envelope"),
            ),
            (
                "seal",
                seal_holds(
                    self.env["scope"].as_str().unwrap_or_default(),
                    id,
                    e,
                    self.public,
                ),
            ),
        ];
        let auth = e["auth"] == STEP_UP_AUTH;
        match kind {
            "rate_limited" => {
                let [over, unmet, _] = self.over();
                let first = e["at"].as_str().and_then(clock::parse);
                let retry = e["retry_at"].as_str().and_then(clock::parse);
                let in_time = first.zip(retry).is_some_and(|(first, retry)| {
                    clock::now_secs() - NEAR <= retry && retry - first <= LIMIT_WINDOW
                });
                let tries = was["attempts"].as_u64().filter(|_| self.later).unwrap_or(0);
                all.extend([
                    ("action", self.acts().iter().any(|a| e["action"] == *a)),
                    ("auth", auth),
                    ("passkey", self.passkey().is_some_and(|k| e["passkey"] == k)),
                    ("override", e["override"] == over),
                    ("override_unmet", e["override_unmet"] == unmet),
                    ("at", near(&e["at"]) || self.later && goes_on("at")),
                    ("tried_at", near(&e["tried_at"])),
                    ("retry_at", in_time),
                    ("reason", e["reason"].is_string()),
                    ("attempts", e["attempts"] == tries + 1),
                ]);
            }
            "awaiting" => {
                all.extend([
                    ("merge", self.is(MERGES)),
                    ("as", e["as"].is_string() || e["as"].is_null()),
                    ("approved_at", time("approved_at")),
                    ("reruns", is_names(&e["reruns"])),
                    ("red", is_names(&e["red"])),
                    ("via", e["via"] == "watch"),
                    ("auth", absent("auth") || auth),
                    ("stacked", absent("stacked") || e["stacked"].is_string()),
                    ("paused_at", absent("paused_at") || time("paused_at")),
                    ("fallback", absent("fallback") || e["fallback"].is_string()),
                    (
                        "rerun_errors",
                        absent("rerun_errors") || is_names(&e["rerun_errors"]),
                    ),
                ]);
                // The watch's own notes on an approval it already holds stay on it.
                let own = e.as_object().into_iter().flat_map(Map::keys);
                let noted: Vec<&str> = own
                    .map(String::as_str)
                    .filter(|k| goes_on(k) && !all.iter().any(|(f, _)| f == k))
                    .collect();
                all.extend(noted.into_iter().map(|k| (k, true)));
            }
            "queued" | "auto" => all.extend([
                ("merge", self.is(MERGES)),
                ("at", near(&e["at"])),
                ("via", is_via(&e["via"])),
            ]),
            _ => return Some("kind".into()),
        }
        wrong(e, &all)
    }

    /// The steps it may leave behind a GitHub limit.
    fn acts(&self) -> &'static [&'static str] {
        match self.kind {
            "merge" => &["merge"],
            "approve-merge" => &["approve-merge"],
            "merge-batch" => &["merge", "approve-merge"],
            "approve" | "approve-batch" => &["approve"],
            _ => &[],
        }
    }

    fn answers(&self, want: &mut State, is: &Value) -> Result<(), String> {
        let id = py_str(is.get("id"));
        let free = self.action["free"] == true;
        let said = text(self.action, "reply").map(|r| if free { r.trim() } else { r });
        let (Some(i), Some(reply)) = (actions::find(want, Collection::Decisions, &id), said) else {
            return refuse(format!("that change to decision {id}"));
        };
        let was = &want.list(Collection::Decisions)[i];
        let it = self.kind == "answer"
            && !self.later
            && py_str(self.action.get("id")) == id
            && !settled(was)
            && was["page"] != false
            && if free {
                (1..=actions::FREE_MAX).contains(&reply.chars().count())
            } else {
                offered_replies(was).iter().any(|r| r == reply)
            };
        if !it {
            return refuse(format!("that change to decision {id}"));
        }
        if is_set(was.get("policy")) && (free || !self.asserted) {
            return Err(
                "refused: a policy answer needs the person's passkey over that answer".into(),
            );
        }
        let Some(auth) = self.auth(&is["auth"]) else {
            return refuse(format!("how decision {id} says the person was checked"));
        };
        let passkey = self.passkey();
        let what = Answering {
            login: self.login,
            reply,
            free,
            auth: &auth,
            passkey: passkey.as_deref(),
            at: None,
        };
        // A page served through the broker has no state folder, so it finds no skill snapshot.
        let nowhere = Path::new("/dev/null");
        actions::write_answer(want, i, &what, nowhere, true)
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// Checks an event the action logs: of a kind it logs, about what it names, and with what that
    /// kind says and no more.
    pub(super) fn covers_event(
        &self,
        st: &State,
        kind: &str,
        key: Option<&str>,
        p: &Value,
    ) -> Result<(), String> {
        let about = key.unwrap_or("nothing");
        let bad = match kind {
            "security.changed" => self.wrong_setting(key, p),
            "accept.run" | "apply.done" | "apply.failed" => self.wrong_push(st, kind, key, p),
            "merge.batch" | "approve.batch" => self.wrong_batch(kind, key, p),
            "approve.done" | "approve.failed" if p.get("todo").is_none() => {
                if !key.is_some_and(|k| self.names_pr(k)) {
                    return refuse(format!("a {kind} event about {about}"));
                }
                let head = ("head", p["head"] == self.action["head"]);
                self.wrong_approval(st, kind, head, p)
            }
            _ => {
                let id = py_str(p.get("todo"));
                // Whichever head it says, it is about the PR of the task it names.
                let t = task(st, &id)
                    .filter(|t| key.is_some_and(|k| !k.is_empty() && t["merge"]["url"] == k));
                match t {
                    Some(t) => self.wrong_merge(st, kind, t, p),
                    None => return refuse(format!("a {kind} event about {about}")),
                }
            }
        };
        match bad {
            Some(f) => refuse(format!("{f} of a {kind} event about {about}")),
            None => Ok(()),
        }
    }

    /// The GitHub login the person's page login stands for.
    fn github(&self, st: &State) -> Option<String> {
        actions::github_login(&st.meta, self.login)
    }

    fn wrong_approval(&self, st: &State, kind: &str, head: Field<'_>, p: &Value) -> Option<String> {
        let me = self.github(st).map(|g| g.to_lowercase());
        let said = if kind == "approve.done" {
            ("already", p["already"].is_boolean())
        } else {
            ("error", p["error"].is_string())
        };
        let [auth, passkey] = self.stamped(p);
        let all = [
            ("by", p["by"] == self.login),
            ("as", me.is_some_and(|me| p["as"] == me)),
            ("todo", true),
            head,
            said,
            auth,
            passkey,
        ];
        wrong(p, &all)
    }

    /// The first wrong field of an event about the merge or approval of task `t`.
    fn wrong_merge(&self, st: &State, kind: &str, t: &Value, p: &Value) -> Option<String> {
        let id = py_str(t.get("id"));
        let m = &t["merge"];
        let is = |k: &str| p.get(k).is_some();
        let absent = |k: &str| !is(k);
        let names = |v: &Value| v.as_str().is_some_and(|h| self.names_at(&id, h));
        let (head, by) = (("head", names(&p["head"])), ("by", p["by"] == self.login));
        let mut all = vec![("todo", true), head];
        let [over, unmet, red] = self.over();
        // A merge the watch makes of an approval goes past nothing.
        let went = |k: &str, v: &Value| p[k] == *v || self.later && p["override"] == false;
        let plain = |k: &str| p[k].is_null() || p["override"] != false;
        match kind {
            "approve.done" | "approve.failed" => {
                let ruled = self.rules_on(st, &id) && p["head"] == m["head"];
                let tapped = self.is(&["approve", "approve-batch"]) && head.1;
                return self.wrong_approval(st, kind, ("head", ruled || tapped), p);
            }
            "merge.done" if self.is(APPROVALS) => {
                all.extend([by, ("merged", is_merged(&p["merged"]))]);
                if is("auth") {
                    all.extend(self.stamped(p));
                    all.push(("merge", self.is(MERGES)));
                    all.push(if is("override") {
                        ("override", went("override", &over))
                    } else {
                        ("via", is("via") && is_via(&p["via"]))
                    });
                } else {
                    // The watch found it merged, maybe at another head, which GitHub alone knows.
                    if is("approved_head") {
                        all[1].1 = is_sha(&p["head"]) && p["head"] != p["approved_head"];
                        all.push(("approved_head", names(&p["approved_head"])));
                    }
                    all.extend([("auth", self.later), ("via", is_via(&p["via"]))]);
                    let how = ["queued", "auto", "after_failure", "after_approval"];
                    all.extend(how.map(|k| (k, absent(k) || p[k] == true)));
                }
            }
            "merge.failed" if self.is(APPROVALS) => {
                let steps = ["card", "checks", "approve"];
                let step = steps.iter().chain(self.acts()).any(|s| p["step"] == *s);
                all.extend([
                    by,
                    ("step", step),
                    ("error", p["error"].is_string()),
                    ("approved", absent("approved") || p["approved"] == true),
                    (
                        "rate_limited",
                        absent("rate_limited") || p["rate_limited"] == true,
                    ),
                    ("then", absent("then") || p["then"] == "watch"),
                ]);
                if is("override") {
                    all.extend([
                        ("override", went("override", &over)),
                        (
                            "override_unmet",
                            went("override_unmet", &unmet) && plain("override_unmet"),
                        ),
                        (
                            "override_red",
                            went("override_red", &red) && plain("override_red"),
                        ),
                    ]);
                }
            }
            "merge.rate_limited" if self.is(APPROVALS) => {
                let kept = &m["rate_limited"];
                all.push(by);
                all.extend(
                    ["action", "retry_at", "reason", "attempts"]
                        .map(|k| (k, is(k) && p[k] == kept[k])),
                );
            }
            "merge.approved" if self.is(MERGES) => {
                all.extend(self.stamped(p));
                all.extend([
                    by,
                    ("as", p["as"].is_string() || p["as"].is_null()),
                    ("already", p["already"].is_boolean()),
                    ("via", absent("via") || is_via(&p["via"])),
                ]);
            }
            "merge.override" if over == true => {
                all.extend(self.stamped(p));
                all.extend([
                    by,
                    ("unmet", is_names(&p["unmet"])),
                    ("merged", p["merged"].is_boolean()),
                    (
                        "error",
                        is("error") && (p["error"].is_null() || p["error"].is_string()),
                    ),
                    (
                        "red",
                        is("red") != red.is_null() && (absent("red") || is_names(&p["red"])),
                    ),
                    (
                        "changes_by",
                        absent("changes_by") || is_names(&p["changes_by"]),
                    ),
                ]);
            }
            "merge.awaiting" if self.is(MERGES) => all.extend([
                ("via", absent("via") || p["via"] == "watch"),
                (
                    "reruns",
                    absent("reruns") || p["reruns"] == m["awaiting"]["reruns"],
                ),
                (
                    "rerun_errors",
                    absent("rerun_errors") || is_names(&p["rerun_errors"]),
                ),
            ]),
            "merge.stacked" if self.is(MERGES) => {
                all.push(("base", is("base") && p["base"] == m["awaiting"]["stacked"]));
            }
            "merge.strategy_fallback" if self.is(MERGES) => all.extend([
                ("via", is("via") && is_via(&p["via"])),
                ("to", p["to"] == "watch"),
                ("why", p["why"].is_string()),
            ]),
            "merge.queued" | "merge.auto_on" if self.is(MERGES) => {
                all.extend([by, ("via", is("via") && is_via(&p["via"]))]);
            }
            _ => return Some("kind".into()),
        }
        wrong(p, &all)
    }

    /// A batch says what became of each item it names, in their order.
    fn wrong_batch(&self, kind: &str, key: Option<&str>, p: &Value) -> Option<String> {
        let merges = kind == "merge.batch";
        let its = if merges {
            "merge-batch"
        } else {
            "approve-batch"
        };
        let items = self.action["items"].as_array();
        let error = |r: &Value, k: &str| r[k].is_null() || r[k].is_string();
        let result = |(r, it): (&Value, &Value)| {
            let mut all = vec![
                ("todo", py_str(r.get("todo")) == py_str(it.get(0))),
                ("head", r["head"] == it[1]),
                ("status", r["status"].is_u64()),
                (
                    "approved",
                    r["approved"].is_null() || r["approved"] == it[1],
                ),
                ("error", error(r, "error")),
            ];
            if merges {
                let steps = ["skip", "approve", "merge"];
                all.extend([
                    ("step", steps.iter().any(|s| r["step"] == *s)),
                    ("merged", r["merged"].is_null() || is_merged(&r["merged"])),
                    ("skipped", error(r, "skipped")),
                ]);
            } else {
                all.push(("warning", error(r, "warning")));
            }
            wrong(r, &all).is_none()
        };
        let results = p["results"]
            .as_array()
            .zip(items)
            .is_some_and(|(rs, its)| rs.len() == its.len() && rs.iter().zip(its).all(result));
        let [auth, passkey] = self.stamped(p);
        let mut all = vec![
            ("kind", self.kind == its && !self.later),
            ("key", key == Some("page")),
            ("by", p["by"] == self.login),
            ("results", results),
            auth,
            passkey,
        ];
        if !merges {
            all.push(("policy", p["policy"] == self.action["policy"]));
        }
        wrong(p, &all)
    }

    /// An Accept's or an Apply's run on the branch its task names.
    fn wrong_push(&self, st: &State, kind: &str, key: Option<&str>, p: &Value) -> Option<String> {
        let id = py_str(p.get("todo"));
        let its = if kind == "accept.run" {
            "accept"
        } else {
            "apply"
        };
        let Some(t) = task(st, &id).filter(|t| t[its].is_object()) else {
            return Some("todo".into());
        };
        let at = |k: &str| py_str(t[its].get(k));
        let same = |k: &str| p[k].is_string() && p[k] == self.action[k];
        let card = text(self.action, "card").map(|c| c.split_once('~').map_or(c, |(_, id)| id));
        let github = self.github(st);
        let me = |k: &str| github.as_deref().is_some_and(|g| p[k] == g);
        let pushed = is_sha(&p["commit"]) && p.get("error") == Some(&Value::Null);
        let failed = p.get("commit") == Some(&Value::Null) && p["error"].is_string();
        let [auth, passkey] = self.stamped(p);
        let mut all = vec![
            (
                "todo",
                self.kind == its && !self.later && self.names_id(&id),
            ),
            ("by", p["by"] == self.login),
            ("head", same("head")),
            ("card", card.is_some_and(|c| p["card"] == c)),
            auth,
            passkey,
        ];
        let branch = format!("{}:{}", at("repo"), at("branch"));
        if its == "accept" {
            let on = format!("{branch}:{}", at("record"));
            all.extend([
                ("key", key == Some(on.as_str())),
                ("decider", me("decider")),
                ("commit", pushed || failed),
                ("error", true),
            ]);
        } else {
            let ended = if kind == "apply.done" { pushed } else { failed };
            all.extend([
                ("key", key == Some(branch.as_str())),
                ("as", me("as")),
                ("via", p["via"] == "page"),
                ("sha256", same("sha256")),
                ("files", p["files"] == t["apply"]["files"]),
                ("commit", ended),
                ("error", true),
            ]);
        }
        wrong(p, &all)
    }

    /// A security setting's change, to the value signed. The rule it replaced is in the page's own
    /// file, so only its shape and class are checked.
    fn wrong_setting(&self, key: Option<&str>, p: &Value) -> Option<String> {
        let a = self.action;
        let name = text(a, "key").unwrap_or_default();
        let here = self.env["scope"].as_str().unwrap_or_default();
        let [auth, passkey] = self.stamped(p);
        let (from, to, scope) = if let Some(rule) = name.strip_prefix(security::ALLOW_PREFIX) {
            let class = rule.strip_prefix("approve.").unwrap_or_default();
            let of_class = |r: &Value| r["kind"] == "approve" && r["class"] == class;
            let to = if a["value"] == "on" {
                let n = &p["to"];
                let all = [
                    ("kind", of_class(n)),
                    ("class", true),
                    ("rule", n["rule"].is_string() && n["rule"] == a["rule"]),
                    ("by", n["by"] == self.login),
                    ("as", n["as"].is_string()),
                    ("at", near(&n["at"])),
                    ("auth", self.asserted && n["auth"] == STEP_UP_AUTH),
                    (
                        "stepup_passkey",
                        self.passkey().is_some_and(|k| n["stepup_passkey"] == k),
                    ),
                    ("envelope", n["envelope"] == *self.env),
                ];
                wrong(n, &all).is_none()
            } else {
                a["value"] == "off" && p.get("to") == Some(&Value::Null)
            };
            let from = p["from"].is_null() && a["value"] == "on" || of_class(&p["from"]);
            (from, to, here)
        } else {
            let own = a["scope_only"] == true;
            let shown = p["from"] == a["from"] || !own && p["from"] == a["from_machine"];
            let to = security::page_value(name, &a["value"]).is_some_and(|v| p["to"] == v);
            (
                shown && p.get("from").is_some(),
                to,
                if own { here } else { "machine" },
            )
        };
        let all = [
            ("kind", self.is(RULES) && !self.later),
            ("key", key == Some(name) && p["key"] == name),
            ("from", from),
            ("to", to),
            ("scope", p["scope"] == scope),
            ("via", p["via"] == "page"),
            auth,
            passkey,
        ];
        wrong(p, &all)
    }
}

fn set_merge(st: &mut State, id: &str, merge: &Value) {
    if let Some(i) = actions::find(st, Collection::Todos, id) {
        obj(&mut st.list_mut(Collection::Todos)[i]).insert("merge".into(), merge.clone());
    }
}

fn task<'a>(st: &'a State, id: &str) -> Option<&'a Value> {
    st.list(Collection::Todos)
        .iter()
        .find(|t| py_str(t.get("id")) == id)
}
