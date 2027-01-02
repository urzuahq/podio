//! What a signed page action covers (spec/page.md, The broker): the broker compares each write
//! made as a person with the action they signed, and takes none that does something else.

use podio_state::{Collection, State};
use serde_json::{Map, Value};

use super::broker::{names_task, APPROVALS, MERGES, RULES};
use super::merge::merge_todo;
use crate::records::common::{is_set, obj, py_str, text};
use crate::records::derive::{settled, todo_open};
use crate::records::page;

const DONE: &[&str] = &["done_at", "done_via", "done_by", "done_auth", "notes"];
const SKIPPED: &[&str] = &[
    "skipped_at",
    "skipped_via",
    "skipped",
    "skipped_by",
    "skipped_auth",
];
const ANSWERED: &[&str] = &[
    "answered_at",
    "answer",
    "via",
    "by",
    "auth",
    "stepup_passkey",
    "stepup_at",
    "free",
    "applied_at",
    "superseded",
    "ignored",
];
/// What a tap leaves on its card's `merge`: what podio or GitHub carries out later, and the notes a
/// hand-over to GitHub clears.
const KEPT: [&str; 4] = ["rate_limited", "awaiting", "queued", "auto"];
const CLEARED: [&str; 2] = ["queue_ejected", "auto_off"];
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

/// A person's action, as the broker checked it.
pub(super) struct Signed<'a> {
    pub login: &'a str,
    pub kind: &'a str,
    pub action: &'a Value,
    /// Whether it carries a passkey assertion that holds.
    pub asserted: bool,
    /// Whether the write is a later step the watch makes, not the action itself.
    pub later: bool,
}

type Change<'a> = (Option<&'a Value>, Option<&'a Value>);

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

    /// Checks what a patch makes of the store.
    pub(super) fn covers_patch(&self, before: &State, after: &State) -> Result<(), String> {
        for c in Collection::ALL {
            let (was, is) = (before.list(c), after.list(c));
            if was == is {
                continue;
            }
            match c {
                Collection::Changes if is.starts_with(was) => {}
                Collection::Inbox => {
                    for (w, i) in changed(before, after, c) {
                        let about = i.and_then(|i| text(i, "ref")).unwrap_or_default();
                        if w.is_some() || !self.about_ref(before, about) {
                            return refuse(format!("an inbox item about {about:?}"));
                        }
                    }
                }
                Collection::Todos => {
                    for (w, i) in changed(before, after, c) {
                        let (Some(w), Some(i)) = (w, i) else {
                            return refuse("adding or removing a task");
                        };
                        self.covers_task(before, w, i)?;
                    }
                }
                Collection::Decisions => {
                    for (w, i) in changed(before, after, c) {
                        let (Some(w), Some(i)) = (w, i) else {
                            return refuse("adding or removing a decision");
                        };
                        self.covers_answer(w, i)?;
                    }
                }
                _ => return refuse(format!("a change to {}", c.name())),
            }
        }
        covers_settings(before, after)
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

    fn covers_task(&self, st: &State, was: &Value, is: &Value) -> Result<(), String> {
        let id = py_str(was.get("id"));
        if !todo_open(was) || !self.about_task(st, &id) {
            return refuse(format!("task {id} as it is"));
        }
        let (own, by): (&[&str], _) = match text(self.action, "action") {
            Some("note") if self.kind == "todo" => (&["notes"], None),
            Some("skip") if self.kind == "todo" => (SKIPPED, is.get("skipped_by")),
            _ => (DONE, is.get("done_by")),
        };
        for f in fields(was, is) {
            if f == "merge" && self.is(APPROVALS) {
                self.covers_kept(&id, &was[f], &is[f])?;
            } else if !own.contains(&f) {
                return refuse(format!("{f} of task {id}"));
            }
        }
        if by.is_some_and(|b| *b != self.login) {
            return refuse(format!("task {id} settled as someone else"));
        }
        Ok(())
    }

    /// What a tap leaves on its card to be carried out later: at the head it names and as the person
    /// who made it, and from an approval only an approval.
    fn covers_kept(&self, id: &str, was: &Value, is: &Value) -> Result<(), String> {
        for f in fields(was, is) {
            let e = &is[f];
            let gone = e.is_null();
            let left = KEPT.contains(&f)
                && (gone
                    || e["by"] == self.login
                        && text(e, "head").is_some_and(|h| self.names_at(id, h))
                        && (self.is(MERGES) || f == "rate_limited" && e["action"] == "approve"));
            if !(left || gone && CLEARED.contains(&f)) {
                return refuse(format!("merge.{f} of task {id}"));
            }
        }
        Ok(())
    }

    fn covers_answer(&self, was: &Value, is: &Value) -> Result<(), String> {
        let id = py_str(was.get("id"));
        let free = self.action["free"] == true;
        let said = text(self.action, "reply").map(|r| if free { r.trim() } else { r });
        let it = self.kind == "answer"
            && !self.later
            && py_str(self.action.get("id")) == id
            && said.is_some_and(|r| is["answer"] == r)
            && is["by"] == self.login
            && is_set(is.get("free")) == free
            && !settled(was)
            && fields(was, is).iter().all(|f| ANSWERED.contains(f));
        if !it {
            return refuse(format!("that change to decision {id}"));
        }
        if is_set(was.get("policy")) && (free || !self.asserted) {
            return Err(
                "refused: a policy answer needs the person's passkey over that answer".into(),
            );
        }
        Ok(())
    }

    /// Checks an event the action logs: of a kind it logs, about what it names.
    pub(super) fn covers_event(
        &self,
        st: &State,
        kind: &str,
        key: Option<&str>,
        p: &Value,
    ) -> Result<(), String> {
        if p.get("by").is_some_and(|b| *b != self.login) {
            return refuse(format!("a {kind} event by someone else"));
        }
        let head = text(p, "head").unwrap_or_default();
        let id = py_str(p.get("todo"));
        let same = |k: &str| p[k] == self.action[k];
        let ok = match kind {
            "security.changed" => {
                self.is(RULES) && !self.later && self.action["key"].as_str() == key
            }
            "accept.run" => self.kind == "accept" && self.names_id(&id) && same("head"),
            "apply.done" | "apply.failed" => {
                self.kind == "apply" && self.names_id(&id) && same("head") && same("sha256")
            }
            "merge.batch" | "approve.batch" => {
                let results = p["results"].as_array();
                self.kind
                    == if kind == "merge.batch" {
                        "merge-batch"
                    } else {
                        "approve-batch"
                    }
                    && results.is_some_and(|rs| {
                        rs.iter().all(|r| {
                            let head = text(r, "head").unwrap_or_default();
                            self.names_at(&py_str(r.get("todo")), head)
                        })
                    })
            }
            "approve.done" | "approve.failed" if p.get("todo").is_none() => {
                key.is_some_and(|k| self.names_pr(k)) && same("head")
            }
            _ => {
                let logs = kind.starts_with("approve.")
                    || self.is(MERGES) && kind.starts_with("merge.")
                    || self.is(APPROVALS)
                        && matches!(kind, "merge.failed" | "merge.rate_limited" | "merge.done");
                // GitHub may have merged another head than the one approved, which the event says.
                let heads = [head, text(p, "approved_head").unwrap_or_default()];
                let t = task(st, &id).map_or(&Value::Null, |t| &t["merge"]);
                logs && (heads.iter().any(|h| self.names_at(&id, h)) || self.rules_on(st, &id))
                    && (t["head"] != head || t["url"].as_str() == key)
            }
        };
        if ok {
            Ok(())
        } else {
            refuse(format!("a {kind} event about {}", key.unwrap_or("nothing")))
        }
    }
}

/// The settings a policy answer applies: those its decision offers for the reply, and no other.
fn covers_settings(before: &State, after: &State) -> Result<(), String> {
    let keys: std::collections::BTreeSet<&String> =
        before.meta.keys().chain(after.meta.keys()).collect();
    let (mut want, mut key) = (before.meta.clone(), String::new());
    // `covers_patch` has checked that any decision changed is the one answered.
    if let Some((_, Some(d))) = changed(before, after, Collection::Decisions).first() {
        let chosen = text(d, "answer").and_then(|a| d["policy"]["on"].get(a));
        if let Some(v) = chosen {
            key = py_str(d["policy"].get("key"));
            crate::settings::put(&mut want, &key, v.clone());
        }
    }
    for k in keys {
        let is = after.meta.get(k);
        let same = is == before.meta.get(k)
            || k == "seq"
            || !key.is_empty()
                && (is == want.get(k)
                    || k == "policy_set"
                    || k == "policy_via" && {
                        let others = |v: Option<&Value>| {
                            let mut v = v.cloned().filter(Value::is_object).unwrap_or_default();
                            if v.is_object() {
                                obj(&mut v).shift_remove(&key);
                            }
                            Some(v).filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
                        };
                        others(is) == others(before.meta.get(k))
                    });
        if !same {
            return refuse(format!("the setting {k}"));
        }
    }
    Ok(())
}

fn task<'a>(st: &'a State, id: &str) -> Option<&'a Value> {
    st.list(Collection::Todos)
        .iter()
        .find(|t| py_str(t.get("id")) == id)
}
