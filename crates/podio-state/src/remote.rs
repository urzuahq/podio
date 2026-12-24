//! A store reached through another process (spec/page.md, The broker): the page never opens a
//! store file, and asks the broker, which owns the store, for each read and write.
//!
//! The wire is JSON. A read names its `op` and arguments. A write is a `patch`: each collection
//! and meta key the edit changed, with the SHA-256 of what it read, applied only while that is
//! still what the store holds.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::store::{Event, EventFilter, Reads, Relied};
use crate::{Actor, Collection, Error, State, Store};

/// The other end of a remote store: one request, one reply.
pub trait Remote: Send + Sync + std::fmt::Debug {
    /// Sends `req` and returns the reply's `ok` value, or the error it names.
    fn call(&self, req: Value) -> Result<Value, Error>;
}

#[derive(Debug, Clone)]
pub(crate) struct RemoteStore {
    pub r: Arc<dyn Remote>,
    pub read_only: bool,
    /// Held from a write's read to its patch.
    pub turn: Arc<Mutex<()>>,
}

/// The lock one process's writes to a scope take turns on: the broker refuses a patch when another
/// write came after its read, and a process shouldn't refuse its own.
pub(crate) fn turn_of(scope: &str) -> Arc<Mutex<()>> {
    static TURNS: Mutex<BTreeMap<String, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(turns.entry(scope.to_string()).or_default())
}

fn bad(message: impl Into<String>) -> Error {
    Error::Invalid {
        field: "broker".into(),
        message: message.into(),
    }
}

/// The SHA-256 of a value as serialized, hex.
fn digest(v: &Value) -> String {
    let bytes = serde_json::to_vec(v).unwrap_or_default();
    Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The digest of a meta key as it stands: absent and `null` differ.
fn meta_digest(v: Option<&Value>) -> String {
    digest(&json!({"present": v.is_some(), "value": v}))
}

/// The digest a whole-list patch names as its `before`.
pub fn list_digest(list: &[Value]) -> String {
    digest(&json!(list))
}

impl State {
    /// The state on the wire: meta, every collection, and the keys its docs were stored under.
    pub fn to_wire(&self) -> Value {
        let colls: Map<String, Value> = self
            .colls
            .iter()
            .map(|(c, docs)| (c.name().to_string(), Value::Array(docs.clone())))
            .collect();
        let stored: Map<String, Value> = self
            .stored
            .iter()
            .map(|(c, s)| (c.name().to_string(), json!(s)))
            .collect();
        json!({"meta": self.meta, "colls": colls, "stored": stored})
    }

    pub fn from_wire(v: &Value) -> Result<State, Error> {
        let mut st = State {
            meta: v["meta"].as_object().cloned().unwrap_or_default(),
            ..State::default()
        };
        for (name, docs) in v["colls"].as_object().into_iter().flatten() {
            let c = Collection::from_name(name).ok_or_else(|| bad(format!("collection {name}")))?;
            st.colls
                .insert(c, docs.as_array().cloned().unwrap_or_default());
        }
        for (name, s) in v["stored"].as_object().into_iter().flatten() {
            let c = Collection::from_name(name).ok_or_else(|| bad(format!("collection {name}")))?;
            st.stored.insert(c, serde_json::from_value(s.clone())?);
        }
        Ok(st)
    }
}

pub(crate) fn event_to_wire(e: &Event) -> Value {
    json!({"id": e.id, "ts": e.ts, "actor": e.actor, "kind": e.kind, "key": e.key, "payload": e.payload})
}

pub(crate) fn event_from_wire(v: &Value) -> Result<Event, Error> {
    let s = |k: &str| {
        v[k].as_str()
            .map(str::to_string)
            .ok_or_else(|| bad(format!("event {k}")))
    };
    Ok(Event {
        id: v["id"].as_i64().ok_or_else(|| bad("event id"))?,
        ts: s("ts")?,
        actor: s("actor")?,
        kind: s("kind")?,
        key: v["key"].as_str().map(str::to_string),
        payload: v["payload"].clone(),
    })
}

fn events_from_wire(v: &Value) -> Result<Vec<Event>, Error> {
    v.as_array()
        .ok_or_else(|| bad("events"))?
        .iter()
        .map(event_from_wire)
        .collect()
}

/// The keys of a keyed collection's docs, when every doc has its own and none repeats.
fn keys(c: Collection, docs: &[Value]) -> Option<Vec<String>> {
    let field = c.key_field()?;
    let mut seen = std::collections::BTreeSet::new();
    docs.iter()
        .map(|d| {
            let k = match d.get(field)? {
                Value::String(s) => s.clone(),
                Value::Null => return None,
                v => v.to_string(),
            };
            seen.insert(k.clone()).then_some(k)
        })
        .collect()
}

/// One collection's change. A keyed collection whose order holds sends each changed doc with
/// the digest of what was read, so a write elsewhere in it is no conflict; a keyless one that
/// only grew sends what it appended; anything else sends the whole list.
fn coll_patch(c: Collection, b: &[Value], a: &[Value]) -> Value {
    if let (Some(bk), Some(ak)) = (keys(c, b), keys(c, a)) {
        let kept_b: Vec<&String> = bk.iter().filter(|k| ak.contains(k)).collect();
        let kept_a: Vec<&String> = ak.iter().filter(|k| bk.contains(k)).collect();
        if kept_b == kept_a {
            let mut docs = Map::new();
            for (k, d) in bk.iter().zip(b) {
                match ak.iter().position(|x| x == k) {
                    Some(i) if a[i] == *d => {}
                    Some(i) => {
                        docs.insert(k.clone(), json!({"before": digest(d), "after": a[i]}));
                    }
                    None => {
                        docs.insert(k.clone(), json!({"before": digest(d), "gone": true}));
                    }
                }
            }
            for (k, d) in ak.iter().zip(a) {
                if !bk.contains(k) {
                    docs.insert(k.clone(), json!({"before": null, "after": d}));
                }
            }
            return json!({"docs": docs});
        }
    }
    if c.key_field().is_none() && a.len() >= b.len() && a[..b.len()] == *b {
        return json!({"append": &a[b.len()..]});
    }
    json!({"before": digest(&json!(b)), "after": a})
}

/// What an edit changed, from `before` to `after`.
pub(crate) fn patch(before: &State, after: &State) -> Value {
    let mut colls = Map::new();
    for c in Collection::ALL {
        let (b, a) = (before.list(c), after.list(c));
        if b != a {
            colls.insert(c.name().to_string(), coll_patch(c, b, a));
        }
    }
    let mut meta = Map::new();
    let keys: std::collections::BTreeSet<&String> =
        before.meta.keys().chain(after.meta.keys()).collect();
    for k in keys {
        let (b, a) = (before.meta.get(k), after.meta.get(k));
        if b != a {
            let mut p = json!({"before": meta_digest(b)});
            match a {
                Some(v) => p["after"] = v.clone(),
                None => p["gone"] = json!(true),
            }
            meta.insert(k.clone(), p);
        }
    }
    json!({"colls": colls, "meta": meta})
}

/// Applies `patch` to `st` when each part is still as the patch's writer read it.
fn apply(st: &mut State, patch: &Value) -> Result<(), Error> {
    let conflict = |what: &str| bad(format!("conflict: {what} changed since it was read"));
    for (name, p) in patch["colls"].as_object().into_iter().flatten() {
        let c = Collection::from_name(name).ok_or_else(|| bad(format!("collection {name}")))?;
        if let Some(docs) = p["docs"].as_object() {
            let field = c
                .key_field()
                .ok_or_else(|| bad(format!("{name} has no keys")))?;
            for (k, d) in docs {
                // The key as the writer made it: a doc's own text, or its other value as JSON.
                let key = serde_json::from_str::<Value>(k).unwrap_or(Value::Null);
                let at = st.list(c).iter().position(|x| match x.get(field) {
                    Some(Value::String(s)) => s == k,
                    Some(Value::Null) | None => false,
                    Some(v) => *v == key,
                });
                let now = at.map_or(Value::Null, |i| json!(digest(&st.list(c)[i])));
                let was = if d["before"].is_null() {
                    Value::Null
                } else {
                    d["before"].clone()
                };
                if now != was {
                    return Err(conflict(&format!("{name} {k}")));
                }
                let list = st.list_mut(c);
                match (at, d["gone"] == true) {
                    (Some(i), true) => {
                        list.remove(i);
                    }
                    (Some(i), false) => list[i] = d["after"].clone(),
                    (None, false) => list.push(d["after"].clone()),
                    (None, true) => {}
                }
            }
        } else if let Some(more) = p["append"].as_array() {
            st.list_mut(c).extend(more.iter().cloned());
        } else {
            if digest(&json!(st.list(c))) != p["before"].as_str().unwrap_or_default() {
                return Err(conflict(name));
            }
            *st.list_mut(c) = p["after"]
                .as_array()
                .cloned()
                .ok_or_else(|| bad(format!("{name}: no docs")))?;
        }
    }
    for (k, p) in patch["meta"].as_object().into_iter().flatten() {
        if meta_digest(st.meta.get(k)) != p["before"].as_str().unwrap_or_default() {
            return Err(conflict(&format!("meta {k}")));
        }
        if p["gone"] == true {
            st.meta.remove(k);
        } else {
            st.meta.insert(k.clone(), p["after"].clone());
        }
    }
    Ok(())
}

impl Relied {
    /// This, as a patch names it, with the digest of what `st` has there.
    pub fn to_wire(&self, st: &State) -> Value {
        let mut w = match self {
            Relied::Docs(c, at, is) => json!({"coll": c.name(), "at": at, "is": is}),
            Relied::Meta(k) => json!({"meta": k}),
        };
        w["digest"] = json!(relied_digest(st, &w));
        w
    }
}

fn relied_digest(st: &State, w: &Value) -> Option<String> {
    if let Some(k) = w["meta"].as_str() {
        return Some(meta_digest(st.meta.get(k)));
    }
    let (c, at) = (
        Collection::from_name(w["coll"].as_str()?)?,
        w["at"].as_str()?,
    );
    let docs: Vec<&Value> = st
        .list(c)
        .iter()
        .filter(|d| d.pointer(at) == Some(&w["is"]))
        .collect();
    Some(digest(&json!(docs)))
}

/// Refuses a patch whose writer decided on something that has changed since: an event that is no
/// longer the newest of its kind and key, or docs or meta it relied on.
fn still_so(seen: &Value, st: &State, reads: Reads<'_>) -> Result<(), Error> {
    for s in seen.as_array().into_iter().flatten() {
        if s.get("digest").is_some() {
            if relied_digest(st, s).as_deref() != s["digest"].as_str() {
                let what = s["coll"].as_str().or_else(|| s["meta"].as_str());
                return Err(bad(format!(
                    "conflict: {} changed since it was read",
                    what.unwrap_or("something relied on")
                )));
            }
            continue;
        }
        let (kind, key) = (s["kind"].as_str(), s["key"].as_str());
        let (Some(kind), Some(key)) = (kind, key) else {
            return Err(bad("seen: kind and key"));
        };
        if json!((reads.last_event)(kind, key)?.map(|e| e.id)) != s["id"] {
            return Err(bad(format!(
                "conflict: {kind} {key} changed since it was read"
            )));
        }
    }
    Ok(())
}

fn filter_to_wire(f: &EventFilter<'_>) -> Value {
    json!({"after": f.after, "since_ts": f.since_ts, "kind_like": f.kind_like,
        "actor": f.actor, "domain": f.domain})
}

/// One request a broker serves, on `store`. The caller checks who asks and what they may write.
pub fn serve(store: &mut Store, req: &Value) -> Result<Value, Error> {
    let s = |k: &str| req[k].as_str().ok_or_else(|| bad(format!("missing {k}")));
    let coll = || {
        let n = s("coll")?;
        Collection::from_name(n).ok_or_else(|| bad(format!("collection {n}")))
    };
    Ok(match s("op")? {
        "scope" => json!(store.scope()),
        "format" => store.format()?,
        "version" => json!(store.version()?),
        "last_event_id" => json!(store.last_event_id()?),
        "last_event" => store
            .last_event(s("kind")?, s("key")?)?
            .as_ref()
            .map_or(Value::Null, event_to_wire),
        "meta" => Value::Object(store.meta()?),
        "read" => store.read()?.to_wire(),
        "list" => Value::Array(store.list(coll()?)?),
        "get" => store.get(coll()?, s("key")?)?.unwrap_or(Value::Null),
        "events" => {
            let after = req["after"].as_i64().unwrap_or(0);
            Value::Array(
                store
                    .events(req["kind"].as_str(), after)?
                    .iter()
                    .map(event_to_wire)
                    .collect(),
            )
        }
        "events_tail" => {
            let f = &req["filter"];
            let filter = EventFilter {
                after: f["after"].as_i64().unwrap_or(0),
                since_ts: f["since_ts"].as_str(),
                kind_like: f["kind_like"].as_str(),
                actor: f["actor"].as_str(),
                domain: f["domain"].as_str(),
            };
            let limit = req["limit"].as_u64().and_then(|n| usize::try_from(n).ok());
            Value::Array(
                store
                    .events_tail(&filter, limit)?
                    .iter()
                    .map(event_to_wire)
                    .collect(),
            )
        }
        "marks" => {
            let items: Vec<String> = serde_json::from_value(req["items"].clone())?;
            let refs: Vec<&str> = items.iter().map(String::as_str).collect();
            json!(store.marks(&refs)?)
        }
        "patch" => {
            let actor = Actor::parse(s("actor")?)?;
            let p = req["patch"].clone();
            if req["dry_run"] == true {
                store.check_edit(&actor, |st| apply(st, &p))?;
            } else {
                store.edit_reading(&actor, |st, reads| {
                    still_so(&req["seen"], st, reads)?;
                    apply(st, &p)?;
                    for e in req["events"].as_array().into_iter().flatten() {
                        let kind = e["kind"].as_str().ok_or_else(|| bad("event kind"))?;
                        st.log_event(kind, e["key"].as_str(), e["payload"].clone());
                    }
                    Ok(())
                })?;
            }
            Value::Null
        }
        "event" => {
            let actor = Actor::parse(s("actor")?)?;
            json!(store.append_event(&actor, s("kind")?, req["key"].as_str(), &req["payload"])?)
        }
        op => return Err(bad(format!("unknown op {op}"))),
    })
}

/// The page's side: each store method as a request.
impl RemoteStore {
    fn call(&self, req: Value) -> Result<Value, Error> {
        self.r.call(req)
    }

    fn write(&self) -> Result<(), Error> {
        if self.read_only {
            return Err(bad("this store was opened read-only"));
        }
        Ok(())
    }

    pub(crate) fn format(&self) -> Result<Value, Error> {
        self.call(json!({"op": "format"}))
    }

    pub(crate) fn int(&self, op: &str) -> Result<i64, Error> {
        self.call(json!({"op": op}))?
            .as_i64()
            .ok_or_else(|| bad(format!("{op}: not a number")))
    }

    pub(crate) fn last_event(&self, kind: &str, key: &str) -> Result<Option<Event>, Error> {
        let v = self.call(json!({"op": "last_event", "kind": kind, "key": key}))?;
        if v.is_null() {
            return Ok(None);
        }
        event_from_wire(&v).map(Some)
    }

    pub(crate) fn meta(&self) -> Result<Map<String, Value>, Error> {
        self.call(json!({"op": "meta"}))?
            .as_object()
            .cloned()
            .ok_or_else(|| bad("meta"))
    }

    pub(crate) fn read(&self) -> Result<State, Error> {
        State::from_wire(&self.call(json!({"op": "read"}))?)
    }

    pub(crate) fn list(&self, coll: Collection) -> Result<Vec<Value>, Error> {
        self.call(json!({"op": "list", "coll": coll.name()}))?
            .as_array()
            .cloned()
            .ok_or_else(|| bad("list"))
    }

    pub(crate) fn get(&self, coll: Collection, key: &str) -> Result<Option<Value>, Error> {
        let v = self.call(json!({"op": "get", "coll": coll.name(), "key": key}))?;
        Ok((!v.is_null()).then_some(v))
    }

    /// Each event `f` reads, and all it relies on, goes with the patch, which the broker refuses
    /// unless all of it still stands when it writes.
    pub(crate) fn edit<T>(
        &self,
        actor: &Actor,
        f: impl FnOnce(&mut State, Reads<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.write()?;
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.read()?;
        let mut after = before.clone();
        let seen = std::cell::RefCell::new(Vec::new());
        let reads = Reads {
            last_event: &|kind, key| {
                let ev = self.last_event(kind, key)?;
                seen.borrow_mut()
                    .push(json!({"kind": kind, "key": key, "id": ev.as_ref().map(|e| e.id)}));
                Ok(ev)
            },
            rely: &|on| seen.borrow_mut().push(on.to_wire(&before)),
        };
        let out = f(&mut after, reads)?;
        self.send_patch(actor, &before, &after, &seen.into_inner(), false)?;
        Ok(out)
    }

    pub(crate) fn edit_then<T, U>(
        &self,
        actor: &Actor,
        decide: impl FnOnce(&mut State) -> Result<T, Error>,
        finish: impl FnOnce(T, &mut State) -> Result<U, Error>,
    ) -> Result<U, Error> {
        self.write()?;
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.read()?;
        let mut after = before.clone();
        let decided = decide(&mut after)?;
        // The broker checks the change as it stands before `finish` acts outside the store.
        self.send_patch(actor, &before, &after, &[], true)?;
        let out = finish(decided, &mut after)?;
        self.send_patch(actor, &before, &after, &[], false)?;
        Ok(out)
    }

    fn send_patch(
        &self,
        actor: &Actor,
        before: &State,
        after: &State,
        seen: &[Value],
        dry_run: bool,
    ) -> Result<(), Error> {
        let p = patch(before, after);
        // An empty write still goes to the broker, as a trial: the broker checks the store would
        // take a write at all, as a local edit does, and changes nothing.
        let empty = p["colls"].as_object().is_some_and(Map::is_empty)
            && p["meta"].as_object().is_some_and(Map::is_empty)
            && after.logged.is_empty();
        let dry_run = dry_run || empty;
        let events: Vec<Value> = after
            .logged
            .iter()
            .map(|(kind, key, payload)| json!({"kind": kind, "key": key, "payload": payload}))
            .collect();
        self.call(
            json!({"op": "patch", "actor": actor.to_string(), "patch": p, "seen": seen, "events": events, "dry_run": dry_run}),
        )
        .map(|_| ())
    }

    pub(crate) fn append_event(
        &self,
        actor: &Actor,
        kind: &str,
        key: Option<&str>,
        payload: &Value,
    ) -> Result<i64, Error> {
        self.write()?;
        self.call(json!({"op": "event", "actor": actor.to_string(), "kind": kind, "key": key, "payload": payload}))?
            .as_i64()
            .ok_or_else(|| bad("event: no id"))
    }

    pub(crate) fn marks(
        &self,
        items: &[&str],
    ) -> Result<Vec<(String, Option<String>, String)>, Error> {
        Ok(serde_json::from_value(
            self.call(json!({"op": "marks", "items": items}))?,
        )?)
    }

    pub(crate) fn events(&self, kind: Option<&str>, after: i64) -> Result<Vec<Event>, Error> {
        events_from_wire(&self.call(json!({"op": "events", "kind": kind, "after": after}))?)
    }

    pub(crate) fn events_tail(
        &self,
        f: &EventFilter<'_>,
        limit: Option<usize>,
    ) -> Result<Vec<Event>, Error> {
        events_from_wire(
            &self
                .call(json!({"op": "events_tail", "filter": filter_to_wire(f), "limit": limit}))?,
        )
    }
}

/// The docs a patch writes, by collection, for a broker deciding whether to allow it.
pub fn patch_touches(patch: &Value) -> BTreeMap<String, Vec<Value>> {
    patch["colls"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, p)| {
            let docs = if let Some(d) = p["docs"].as_object() {
                d.values()
                    .filter(|x| x["gone"] != true)
                    .map(|x| x["after"].clone())
                    .collect()
            } else if let Some(a) = p["append"].as_array() {
                a.clone()
            } else {
                p["after"].as_array().cloned().unwrap_or_default()
            };
            (k.clone(), docs)
        })
        .collect()
}
