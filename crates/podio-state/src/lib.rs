//! podio's state store (state v1, `spec/state.md`): one `SQLite` file per scope holding meta,
//! records and the event log, shared with the running engine.

mod actor;
pub mod direct;
mod json;
mod owner;
pub mod remote;
pub mod schema;
mod store;
mod time;

use std::collections::BTreeMap;

use serde_json::{Map, Value};

pub use actor::Actor;
pub use store::{Event, EventFilter, LastEvent, Once, Reads, Relied, Store};
pub use time::now;

/// The store format this crate reads and writes.
pub const FORMAT: i64 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{field}: {message}")]
    Invalid { field: String, message: String },
    #[error("store format is {0}; this engine knows format {FORMAT} and won't write it")]
    Format(String),
    #[error("scope {0:?}: lowercase letters, digits and dashes, starting with a letter or digit, at most 41")]
    ScopeName(String),
    #[error("the store belongs to scope {stored:?}, not {opened:?}")]
    Scope { stored: String, opened: String },
    #[error("actor {0:?}: central, or domain/, task/, user/ or kit/ and a name")]
    Actor(String),
    #[error("duplicate {coll} key {key:?}")]
    Duplicate { coll: String, key: String },
    #[error("{actor} may not {what}")]
    Denied { actor: String, what: String },
}

impl Error {
    pub(crate) fn invalid(field: impl Into<String>, message: impl Into<String>) -> Self {
        Error::Invalid {
            field: field.into(),
            message: message.into(),
        }
    }

    pub(crate) fn denied(actor: &Actor, what: impl Into<String>) -> Self {
        Error::Denied {
            actor: actor.to_string(),
            what: what.into(),
        }
    }
}

/// A records collection state v1 defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Collection {
    Threads,
    Prs,
    Decisions,
    Todos,
    Risks,
    Deploys,
    Messages,
    Inbox,
    Spend,
    Changes,
    ObserveOff,
    Usage,
    Tasks,
}

impl Collection {
    pub const ALL: [Collection; 13] = [
        Collection::Threads,
        Collection::Prs,
        Collection::Decisions,
        Collection::Todos,
        Collection::Risks,
        Collection::Deploys,
        Collection::Messages,
        Collection::Inbox,
        Collection::Spend,
        Collection::Changes,
        Collection::ObserveOff,
        Collection::Usage,
        Collection::Tasks,
    ];

    /// The `coll` value in the records table.
    pub fn name(self) -> &'static str {
        match self {
            Collection::Threads => "threads",
            Collection::Prs => "prs",
            Collection::Decisions => "decisions",
            Collection::Todos => "todos",
            Collection::Risks => "risks",
            Collection::Deploys => "deploys",
            Collection::Messages => "messages",
            Collection::Inbox => "inbox",
            Collection::Spend => "spend",
            Collection::Changes => "changes",
            Collection::ObserveOff => "observe_off",
            Collection::Usage => "usage",
            Collection::Tasks => "tasks",
        }
    }

    pub fn from_name(name: &str) -> Option<Collection> {
        Collection::ALL.into_iter().find(|c| c.name() == name)
    }

    /// The doc field the key is taken from; `None` keys by position.
    pub fn key_field(self) -> Option<&'static str> {
        match self {
            Collection::Threads => Some("name"),
            Collection::Prs => Some("url"),
            Collection::Usage => Some("msg_id"),
            Collection::Spend | Collection::Changes | Collection::ObserveOff => None,
            _ => Some("id"),
        }
    }

    /// The doc's `$defs` entry in the state docs schema.
    pub fn def(self) -> &'static str {
        match self {
            Collection::Threads => "thread",
            Collection::Prs => "pr",
            Collection::Decisions => "decision",
            Collection::Todos => "todo",
            Collection::Risks => "risk",
            Collection::Deploys => "deploy",
            Collection::Messages => "message",
            Collection::Inbox => "inbox",
            Collection::Spend => "spend",
            Collection::Changes => "change",
            Collection::ObserveOff => "observe_off",
            Collection::Usage => "usage",
            Collection::Tasks => "task",
        }
    }

    /// The `<item>` in event kinds: the name less a final `s`.
    pub fn item(self) -> &'static str {
        let n = self.name();
        n.strip_suffix('s').unwrap_or(n)
    }

    /// A doc's key: its key field as a string, or `#<pos>`.
    pub fn key_of(self, doc: &Value, pos: usize) -> String {
        match self.key_field().and_then(|k| doc.get(k)) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => format!("#{pos}"),
            Some(v) => v.to_string(),
        }
    }

    /// Check a doc against its `$defs` entry.
    pub fn validate(self, doc: &Value) -> Result<(), Error> {
        schema::validate(self.def(), doc)
    }
}

/// A scope's meta and records, read in one transaction.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub meta: Map<String, Value>,
    colls: BTreeMap<Collection, Vec<Value>>,
    /// The `(key, pos)` each doc as read was stored under, parallel to the docs as read.
    stored: BTreeMap<Collection, Vec<(String, i64)>>,
    /// Events to log with the change, in its transaction.
    logged: Vec<(String, Option<String>, Value)>,
}

impl State {
    pub fn list(&self, coll: Collection) -> &[Value] {
        self.colls.get(&coll).map_or(&[], Vec::as_slice)
    }

    pub fn list_mut(&mut self, coll: Collection) -> &mut Vec<Value> {
        self.colls.entry(coll).or_default()
    }

    pub(crate) fn stored(&self, coll: Collection) -> &[(String, i64)] {
        self.stored.get(&coll).map_or(&[], Vec::as_slice)
    }

    /// Where the doc with `key` is in its list: a keyed doc by its own key, a keyless one by the
    /// key it was stored under.
    pub fn index_of(&self, coll: Collection, key: &str) -> Option<usize> {
        if coll.key_field().is_some() {
            return self
                .list(coll)
                .iter()
                .enumerate()
                .position(|(i, d)| coll.key_of(d, i) == key);
        }
        let mut stored = self.stored.get(&coll).map_or(&[][..], Vec::as_slice);
        // A list changed through list_mut no longer lines up with the keys it was read with.
        if stored.len() != self.list(coll).len() {
            stored = &[];
        }
        self.list(coll).iter().enumerate().position(|(i, d)| {
            stored
                .get(i)
                .map_or_else(|| coll.key_of(d, i), |(k, _)| k.clone())
                == key
        })
    }

    pub fn get(&self, coll: Collection, key: &str) -> Option<&Value> {
        self.index_of(coll, key).map(|i| &self.list(coll)[i])
    }

    pub fn get_mut(&mut self, coll: Collection, key: &str) -> Option<&mut Value> {
        let i = self.index_of(coll, key)?;
        self.list_mut(coll).get_mut(i)
    }

    /// Remove the doc with `key`; in a keyless collection the rest renumber on write.
    pub fn remove(&mut self, coll: Collection, key: &str) -> Option<Value> {
        let i = self.index_of(coll, key)?;
        if let Some(s) = self.stored.get_mut(&coll) {
            if i < s.len() {
                s.remove(i);
            }
        }
        Some(self.list_mut(coll).remove(i))
    }

    /// Logs an event with this change: both are written, or neither is.
    pub fn log_event(&mut self, kind: &str, key: Option<&str>, payload: Value) {
        self.logged
            .push((kind.into(), key.map(str::to_string), payload));
    }

    /// `meta.seq`, default 0.
    pub fn seq(&self) -> i64 {
        self.meta.get("seq").and_then(Value::as_i64).unwrap_or(0)
    }

    /// Take the next shared id: `seq + 1`, stored back as `seq`.
    pub fn next_id(&mut self) -> i64 {
        let id = self.seq() + 1;
        self.meta.insert("seq".into(), id.into());
        id
    }
}
