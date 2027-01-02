use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use regex::Regex;
use rusqlite::{params, Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};

use crate::json::{dumps, loads};
use crate::{owner, schema, Actor, Collection, Error, State, FORMAT};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS records (coll TEXT NOT NULL, key TEXT NOT NULL, pos INTEGER NOT NULL, doc TEXT NOT NULL,
                                    PRIMARY KEY (coll, key));
CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT NOT NULL, actor TEXT NOT NULL,
                                   kind TEXT NOT NULL, key TEXT, payload TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS events_kind ON events (kind, id);
CREATE TABLE IF NOT EXISTS page_writes (nonce TEXT PRIMARY KEY, at INTEGER NOT NULL, request TEXT NOT NULL,
                                        reply TEXT NOT NULL);
";

const BUSY_TIMEOUT: Duration = Duration::from_secs(120);
/// How long an open retries the switch to WAL while another process makes it.
const WAL_WAIT: Duration = Duration::from_secs(10);

/// Meta keys whose changes are not logged.
const QUIET_META: [&str; 4] = ["seq", "reported", "last_build", "last_pull"];
/// Meta keys the store itself maintains on every write.
const ENGINE_META: [&str; 2] = ["format", "version"];
/// Doc fields refreshed often enough that an update setting only these is not logged.
const VOLATILE: [&str; 2] = ["checked", "merge_check"];
/// Meta keys readers skip and writers leave alone.
const HIDDEN_META: [&str; 1] = ["migrated_from"];

// SQLite refuses two switches at once without calling the busy handler, so the timeout doesn't apply.
fn use_wal(conn: &Connection, wait: Duration) -> Result<(), rusqlite::Error> {
    let start = Instant::now();
    loop {
        match conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(())) {
            Err(e)
                if e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && start.elapsed() < wait =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            done => return done,
        }
    }
}

/// One row of the event log.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: i64,
    pub ts: String,
    pub actor: String,
    pub kind: String,
    pub key: Option<String>,
    pub payload: Value,
}

/// Reads the newest event of a kind about a key, as a write's transaction has it.
pub type LastEvent<'a> = &'a dyn Fn(&str, &str) -> Result<Option<Event>, Error>;

/// Something a write's decision depended on that the write doesn't itself change.
#[derive(Debug, Clone, PartialEq)]
pub enum Relied {
    /// The docs of a collection whose value at a JSON pointer is this one, however many.
    Docs(Collection, &'static str, Value),
    /// A meta key.
    Meta(&'static str),
}

/// What a write reads beside the state it was given.
#[derive(Clone, Copy)]
#[expect(missing_debug_implementations, reason = "it holds only functions")]
pub struct Reads<'a> {
    pub last_event: LastEvent<'a>,
    /// Says the decision depended on this. A write in this process holds the store, so nothing it
    /// read can change under it; one through a broker is refused if any of this has.
    pub rely: &'a dyn Fn(Relied),
}

impl<'a> Reads<'a> {
    /// Reads outside a write, which rely on nothing.
    pub fn outside(last_event: LastEvent<'a>) -> Self {
        Reads {
            last_event,
            rely: &|_| {},
        }
    }
}

/// Filters for [`Store::events_tail`]; `kind_like` is a SQL `LIKE` pattern.
#[derive(Debug, Default)]
pub struct EventFilter<'a> {
    pub after: i64,
    /// Only events with a smaller id.
    pub before: Option<i64>,
    pub since_ts: Option<&'a str>,
    /// Only events earlier than this time.
    pub until_ts: Option<&'a str>,
    pub kind_like: Option<&'a str>,
    pub actor: Option<&'a str>,
    pub domain: Option<&'a str>,
}

/// A signed request a write is made for, recorded with the write or not at all.
#[derive(Debug, Clone, Copy)]
pub struct Once<'a> {
    pub nonce: &'a str,
    /// The request, as a digest tells it from any other.
    pub request: &'a str,
    /// The time now, in seconds.
    pub at: i64,
    /// Requests recorded before this are forgotten.
    pub since: i64,
}

/// An open scope store.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
    scope: String,
    /// Set for a store reached through a broker: every method goes there, and `conn` is unused.
    remote: Option<crate::remote::RemoteStore>,
}

pub(crate) struct RecordChange<'a> {
    pub coll: Collection,
    pub key: String,
    pub before: Option<&'a Value>,
    pub after: Option<&'a Value>,
}

pub(crate) struct MetaChange<'a> {
    pub key: &'a str,
    pub before: Option<&'a Value>,
    pub after: Option<&'a Value>,
}

impl Store {
    /// Open the store at `path` for `scope`, creating it (mode 0600) and its tables if absent.
    pub fn open(path: impl AsRef<Path>, scope: &str) -> Result<Store, Error> {
        Store::open_waiting(path, scope, BUSY_TIMEOUT)
    }

    /// As [`Store::open`], waiting at most `busy` for another writer's lock.
    pub fn open_waiting(
        path: impl AsRef<Path>,
        scope: &str,
        busy: Duration,
    ) -> Result<Store, Error> {
        check_scope_name(scope)?;
        let path = path.as_ref();
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let fresh = !path.exists();
        let conn = Connection::open(path)?;
        if fresh {
            restrict(path)?;
        }
        conn.busy_timeout(busy)?;
        use_wal(&conn, busy.min(WAL_WAIT))?;
        conn.execute_batch("PRAGMA synchronous=NORMAL;")?;
        conn.execute_batch(SCHEMA)?;
        Store::checked(conn, scope)
    }

    /// Open an existing store read-only; every write through it fails.
    pub fn open_read_only(path: impl AsRef<Path>, scope: &str) -> Result<Store, Error> {
        Store::open_read_only_waiting(path, scope, BUSY_TIMEOUT)
    }

    /// As [`Store::open_read_only`], waiting at most `busy` for a lock.
    pub fn open_read_only_waiting(
        path: impl AsRef<Path>,
        scope: &str,
        busy: Duration,
    ) -> Result<Store, Error> {
        check_scope_name(scope)?;
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(busy)?;
        Store::checked(conn, scope)
    }

    fn checked(conn: Connection, scope: &str) -> Result<Store, Error> {
        let stored: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'scope'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(stored) = stored {
            let stored = loads(&stored)?;
            if stored.as_str() != Some(scope) {
                return Err(Error::Scope {
                    stored: stored
                        .as_str()
                        .map_or_else(|| stored.to_string(), str::to_string),
                    opened: scope.to_string(),
                });
            }
        }
        Ok(Store {
            conn,
            scope: scope.to_string(),
            remote: None,
        })
    }

    /// A store reached through `remote` (spec/page.md, The broker). With `read_only`, every write
    /// fails here, before it is sent.
    pub fn remote(
        remote: std::sync::Arc<dyn crate::remote::Remote>,
        scope: &str,
        read_only: bool,
    ) -> Result<Store, Error> {
        check_scope_name(scope)?;
        let r = crate::remote::RemoteStore {
            r: remote,
            read_only,
            turn: crate::remote::turn_of(scope),
        };
        let served = r.r.call(json!({"op": "scope"}))?;
        if served.as_str() != Some(scope) {
            return Err(Error::Scope {
                stored: served.as_str().unwrap_or_default().to_string(),
                opened: scope.to_string(),
            });
        }
        Ok(Store {
            conn: Connection::open_in_memory()?,
            scope: scope.to_string(),
            remote: Some(r),
        })
    }

    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// `meta.format`, or 1 for a store without it.
    pub fn format(&self) -> Result<Value, Error> {
        if let Some(r) = &self.remote {
            return r.format();
        }
        Ok(meta_value(&self.conn, "format")?.unwrap_or(json!(FORMAT)))
    }

    /// The larger of `meta.version` and the highest event id.
    pub fn version(&self) -> Result<i64, Error> {
        if let Some(r) = &self.remote {
            return r.int("version");
        }
        version(&self.conn)
    }

    /// The highest id among events that are not briefs, 0 for none.
    pub fn last_event_id(&self) -> Result<i64, Error> {
        if let Some(r) = &self.remote {
            return r.int("last_event_id");
        }
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM events WHERE kind != 'brief'",
            [],
            |r| r.get(0),
        )?)
    }

    /// The newest event of `kind` about `key`.
    pub fn last_event(&self, kind: &str, key: &str) -> Result<Option<Event>, Error> {
        if let Some(r) = &self.remote {
            return r.last_event(kind, key);
        }
        last_event(&self.conn, kind, key)
    }

    /// Meta alone, without the records.
    pub fn meta(&self) -> Result<Map<String, Value>, Error> {
        if let Some(r) = &self.remote {
            return r.meta();
        }
        let mut meta = Map::new();
        let mut q = self.conn.prepare("SELECT key, value FROM meta")?;
        for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (k, v) = row?;
            if !HIDDEN_META.contains(&k.as_str()) {
                meta.insert(k, loads(&v)?);
            }
        }
        Ok(meta)
    }

    /// Meta and every known collection, from one read transaction.
    pub fn read(&self) -> Result<State, Error> {
        if let Some(r) = &self.remote {
            return r.read();
        }
        let tx = self.conn.unchecked_transaction()?;
        let st = read_state(&tx)?;
        tx.finish()?;
        Ok(st)
    }

    pub fn list(&self, coll: Collection) -> Result<Vec<Value>, Error> {
        if let Some(r) = &self.remote {
            return r.list(coll);
        }
        let mut q = self
            .conn
            .prepare_cached("SELECT doc FROM records WHERE coll = ? ORDER BY pos")?;
        let rows = q.query_map([coll.name()], |r| r.get::<_, String>(0))?;
        rows.map(|d| loads(&d?)).collect()
    }

    pub fn get(&self, coll: Collection, key: &str) -> Result<Option<Value>, Error> {
        if let Some(r) = &self.remote {
            return r.get(coll, key);
        }
        let doc: Option<String> = self
            .conn
            .query_row(
                "SELECT doc FROM records WHERE coll = ? AND key = ?",
                params![coll.name(), key],
                |r| r.get(0),
            )
            .optional()?;
        doc.map(|d| loads(&d)).transpose()
    }

    pub fn get_as<T: DeserializeOwned>(
        &self,
        coll: Collection,
        key: &str,
    ) -> Result<Option<T>, Error> {
        Ok(self
            .get(coll, key)?
            .map(serde_json::from_value)
            .transpose()?)
    }

    /// Add a doc, or replace the one with its key. A keyless collection always appends.
    pub fn put(&mut self, actor: &Actor, coll: Collection, doc: Value) -> Result<(), Error> {
        self.edit(actor, |st| {
            let key = coll.key_of(&doc, st.list(coll).len());
            let at = coll.key_field().and_then(|_| st.index_of(coll, &key));
            let items = st.list_mut(coll);
            match at {
                Some(i) => items[i] = doc,
                None => items.push(doc),
            }
            Ok(())
        })
    }

    /// Remove the doc with `key`, returning it. In a keyless collection the rest renumber.
    pub fn delete(
        &mut self,
        actor: &Actor,
        coll: Collection,
        key: &str,
    ) -> Result<Option<Value>, Error> {
        self.edit(actor, |st| Ok(st.remove(coll, key)))
    }

    /// Change the store in one `BEGIN IMMEDIATE` transaction: read, apply `f`, check the
    /// actor may make the change, write only what differs with its events, commit.
    /// An error from `f` or from any check rolls the whole change back.
    pub fn edit<T>(
        &mut self,
        actor: &Actor,
        f: impl FnOnce(&mut State) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.edit_reading(actor, |st, _| f(st))
    }

    /// The request recorded for `nonce`, and the reply it got.
    pub fn answered(&self, nonce: &str) -> Result<Option<(String, Value)>, Error> {
        let row = self
            .conn
            .query_row(
                "SELECT request, reply FROM page_writes WHERE nonce = ?",
                [nonce],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        row.map(|(request, reply)| Ok((request, loads(&reply)?)))
            .transpose()
    }

    /// `edit` for a change that depends on more than what it changes: `f` reads events from the
    /// transaction it writes in and says what else it relied on, so nothing else is opened and
    /// nothing can come between.
    pub fn edit_reading<T>(
        &mut self,
        actor: &Actor,
        f: impl FnOnce(&mut State, Reads<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if let Some(r) = &self.remote {
            return r.edit(actor, f);
        }
        self.edit_once(actor, None, f)
    }

    /// `edit_reading` in a store of this process, for the request `once` when given.
    pub(crate) fn edit_once<T>(
        &mut self,
        actor: &Actor,
        once: Option<&Once<'_>>,
        f: impl FnOnce(&mut State, Reads<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        writable(&tx)?;
        let before = read_state(&tx)?;
        let mut after = before.clone();
        let out = f(
            &mut after,
            Reads::outside(&|kind, key| last_event(&tx, kind, key)),
        )?;
        stamp(&tx, actor, &before, &mut after)?;
        write(&tx, actor, &before, &after)?;
        log_all(&tx, actor, &after)?;
        record_once(&tx, once, &Value::Null)?;
        tx.commit()?;
        Ok(out)
    }

    /// Like `edit`, for a change that needs an outside effect (a message to deliver) which must
    /// not happen unless the write is allowed: `decide` makes the change, which is validated and
    /// checked as it stands; only then does `finish` run, with `decide`'s result, to complete the
    /// records before they are written and committed once.
    pub fn edit_then<T, U>(
        &mut self,
        actor: &Actor,
        decide: impl FnOnce(&mut State) -> Result<T, Error>,
        finish: impl FnOnce(T, &mut State) -> Result<U, Error>,
    ) -> Result<U, Error> {
        if let Some(r) = &self.remote {
            return r.edit_then(actor, decide, finish);
        }
        let mut tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        writable(&tx)?;
        let before = read_state(&tx)?;
        let mut after = before.clone();
        let decided = decide(&mut after)?;
        stamp(&tx, actor, &before, &mut after)?;
        {
            let mut trial = tx.savepoint()?;
            // The write's own error first: one that aborted the transaction also fails the rollback.
            write(&trial, actor, &before, &after)?;
            // Explicit, so a failed rollback stops here instead of leaving the trial's rows and events.
            trial.rollback()?;
            trial.commit()?;
        }
        let out = finish(decided, &mut after)?;
        stamp(&tx, actor, &before, &mut after)?;
        write(&tx, actor, &before, &after)?;
        log_all(&tx, actor, &after)?;
        tx.commit()?;
        Ok(out)
    }

    /// Checks the change `f` makes as `edit` would (the actor may make it, and it writes), then
    /// rolls it back: nothing is written.
    pub fn check_edit(
        &mut self,
        actor: &Actor,
        f: impl FnOnce(&mut State) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.remote.is_some() {
            return Err(Error::Invalid {
                field: "broker".into(),
                message: "a broker store checks its own edits".into(),
            });
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        writable(&tx)?;
        let before = read_state(&tx)?;
        let mut after = before.clone();
        f(&mut after)?;
        stamp(&tx, actor, &before, &mut after)?;
        write(&tx, actor, &before, &after)?;
        tx.rollback()?;
        Ok(())
    }

    /// Log an event that happened outside the records, as a single insert. Returns its id.
    pub fn append_event(
        &self,
        actor: &Actor,
        kind: &str,
        key: Option<&str>,
        payload: &Value,
    ) -> Result<i64, Error> {
        if let Some(r) = &self.remote {
            return r.append_event(actor, kind, key, payload);
        }
        self.append_event_once(actor, (kind, key), payload, None)
    }

    /// `append_event` in a store of this process, for the request `once` when given.
    pub(crate) fn append_event_once(
        &self,
        actor: &Actor,
        (kind, key): (&str, Option<&str>),
        payload: &Value,
        once: Option<&Once<'_>>,
    ) -> Result<i64, Error> {
        // Whose a receipt is depends on who logged it first, so no writer comes in between.
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        writable(&self.conn)?;
        check_logged(&self.conn, actor, (kind, key), payload, None)?;
        if kind == "pr.review" {
            owner::check_review(actor, &read_state(&self.conn)?, key)?;
        }
        self.conn.execute(
            "INSERT INTO events (ts, actor, kind, key, payload) VALUES (?, ?, ?, ?, ?)",
            params![crate::now(), actor.to_string(), kind, key, dumps(payload)],
        )?;
        let id = self.conn.last_insert_rowid();
        record_once(&tx, once, &json!(id))?;
        tx.commit()?;
        Ok(id)
    }

    /// Whether `append_event` would take this event, for a command to ask before slow work. A
    /// remote store answers only when it is logged.
    pub fn may_log(
        &self,
        actor: &Actor,
        kind: &str,
        key: &str,
        payload: &Value,
    ) -> Result<(), Error> {
        if self.remote.is_some() {
            return Ok(());
        }
        check_logged(&self.conn, actor, (kind, Some(key)), payload, None)
    }

    /// Each event whose kind is `<item>.*` for one of `items`, oldest first, as `(kind, key, ts)`
    /// without its payload, which can be large.
    pub fn marks(&self, items: &[&str]) -> Result<Vec<(String, Option<String>, String)>, Error> {
        if let Some(r) = &self.remote {
            return r.marks(items);
        }
        if items.is_empty() {
            return Ok(Vec::new());
        }
        // A range on `kind` is an exact prefix match that can use the kind index; LIKE is neither.
        let clauses = vec!["(kind >= ? || '.' AND kind < ? || '/')"; items.len()].join(" OR ");
        let sql = format!("SELECT kind, key, ts FROM events WHERE {clauses} ORDER BY id");
        let args: Vec<&dyn rusqlite::ToSql> = items
            .iter()
            .flat_map(|k| [k as &dyn rusqlite::ToSql, k as &dyn rusqlite::ToSql])
            .collect();
        let mut q = self.conn.prepare(&sql)?;
        let rows = q.query_map(args.as_slice(), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<_, _>>().map_err(Into::into)
    }

    /// Events with id above `after`, oldest first, optionally of one kind.
    /// An older store's `steward.lesson` reads as `domain.lesson`.
    pub fn events(&self, kind: Option<&str>, after: i64) -> Result<Vec<Event>, Error> {
        if let Some(r) = &self.remote {
            return r.events(kind, after);
        }
        let kinds: Vec<&str> = match kind {
            Some("domain.lesson") => vec!["domain.lesson", "steward.lesson"],
            Some(k) => vec![k],
            None => vec![],
        };
        let sql = if kinds.is_empty() {
            "SELECT id, ts, actor, kind, key, payload FROM events WHERE id > ?1 ORDER BY id"
                .to_string()
        } else {
            let marks = vec!["?"; kinds.len()].join(", ");
            format!("SELECT id, ts, actor, kind, key, payload FROM events WHERE id > ? AND kind IN ({marks}) ORDER BY id")
        };
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![&after];
        args.extend(kinds.iter().map(|k| k as &dyn rusqlite::ToSql));
        let mut q = self.conn.prepare(&sql)?;
        let rows = q.query_map(args.as_slice(), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        rows.map(|row| {
            let (id, ts, actor, kind, key, payload) = row?;
            Ok(Event {
                id,
                ts,
                actor,
                kind: if kind == "steward.lesson" {
                    "domain.lesson".into()
                } else {
                    kind
                },
                key,
                payload: loads(&payload)?,
            })
        })
        .collect()
    }
    /// The newest `limit` events (all when `None`) passing the filters, oldest first, with the
    /// older store's `steward.lesson` read as `domain.lesson`. Filters and limit run in SQL, so
    /// only the returned rows are read.
    pub fn events_tail(
        &self,
        f: &EventFilter<'_>,
        limit: Option<usize>,
    ) -> Result<Vec<Event>, Error> {
        let mut out = Vec::new();
        self.each_event(f, limit, |e| {
            out.push(e);
            Ok(())
        })?;
        Ok(out)
    }

    /// Hands `each` the events [`Store::events_tail`] returns, one at a time as they are read, and
    /// stops at its first error. A broker answers in one piece, so there they are all read first.
    pub fn each_event(
        &self,
        f: &EventFilter<'_>,
        limit: Option<usize>,
        mut each: impl FnMut(Event) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if let Some(r) = &self.remote {
            return r.events_tail(f, limit)?.into_iter().try_for_each(each);
        }
        let mut clauses = vec!["id > ?".to_string()];
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(f.after)];
        if let Some(id) = f.before {
            clauses.push("id < ?".into());
            args.push(Box::new(id));
        }
        if let Some(ts) = f.since_ts {
            clauses.push("ts >= ?".into());
            args.push(Box::new(ts.to_string()));
        }
        if let Some(ts) = f.until_ts {
            clauses.push("ts < ?".into());
            args.push(Box::new(ts.to_string()));
        }
        if let Some(p) = f.kind_like {
            clauses.push(
                "(CASE WHEN kind = 'steward.lesson' THEN 'domain.lesson' ELSE kind END) LIKE ?"
                    .into(),
            );
            args.push(Box::new(p.to_string()));
        }
        if let Some(a) = f.actor {
            clauses.push("actor = ?".into());
            args.push(Box::new(a.to_string()));
        }
        if let Some(d) = f.domain {
            clauses.push("(key = ? OR actor = ?)".into());
            args.push(Box::new(d.to_string()));
            args.push(Box::new(format!("domain/{d}")));
        }
        let limit = limit.map_or(-1, |n| i64::try_from(n).unwrap_or(i64::MAX));
        args.push(Box::new(limit));
        let sql = format!(
            "SELECT id, ts, actor, kind, key, payload FROM events WHERE id IN \
             (SELECT id FROM events WHERE {} ORDER BY id DESC LIMIT ?) ORDER BY id",
            clauses.join(" AND ")
        );
        let mut q = self.conn.prepare(&sql)?;
        let rows = q.query_map(
            rusqlite::params_from_iter(args.iter().map(AsRef::as_ref)),
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )?;
        for row in rows {
            let (id, ts, actor, kind, key, payload) = row?;
            each(Event {
                id,
                ts,
                actor,
                kind: if kind == "steward.lesson" {
                    "domain.lesson".into()
                } else {
                    kind
                },
                key,
                payload: loads(&payload)?,
            })?;
        }
        Ok(())
    }
}

/// What the store itself sets in a change: a domain's name on what it adds, who gave a PR's
/// verdict, and its earlier owners.
fn stamp(conn: &Connection, actor: &Actor, before: &State, after: &mut State) -> Result<(), Error> {
    owner::stamp(actor, before, after)?;
    let url = |p: &Value| p.get("url").and_then(Value::as_str).map(str::to_string);
    for pr in after.list_mut(Collection::Prs) {
        let key = url(pr);
        let was = before.list(Collection::Prs).iter().find(|p| url(p) == key);
        owner::verdict_by(actor, was, pr);
        let same = |k: &str| was.is_some_and(|b| b.get(k) == pr.get(k));
        if same("domain") && same("past_owners") {
            continue;
        }
        let domain = pr.get("domain").and_then(Value::as_str).unwrap_or_default();
        if domain == "central" && !same("domain") {
            return Err(Error::invalid(
                "prs.domain",
                "a domain owns a PR, never central",
            ));
        }
        let past = owners_logged(conn, key.as_deref().unwrap_or_default())?;
        let past: Vec<Value> = past
            .into_iter()
            .filter(|d| d != domain)
            .map(Value::from)
            .collect();
        if let Some(doc) = pr.as_object_mut() {
            if past.is_empty() {
                doc.shift_remove("past_owners");
            } else {
                doc.insert("past_owners".into(), Value::Array(past));
            }
        }
    }
    Ok(())
}

/// Every domain that has owned the PR `url`, from the event log, which a removed row stays in.
fn owners_logged(conn: &Connection, url: &str) -> Result<Vec<String>, Error> {
    let mut q = conn.prepare(
        "SELECT payload FROM events WHERE kind IN ('pr.add', 'pr.update') AND key = ? ORDER BY id",
    )?;
    let mut owners: Vec<String> = Vec::new();
    for payload in q.query_map([url], |r| r.get::<_, String>(0))? {
        let payload = loads(&payload?)?;
        let row = payload.get("set").unwrap_or(&payload);
        let domain = row.get("domain").and_then(Value::as_str);
        if let Some(d) = domain.filter(|d| !d.is_empty()) {
            if !owners.iter().any(|o| o == d) {
                owners.push(d.to_string());
            }
        }
    }
    Ok(owners)
}

/// Records the request a write was made for; an error, which undoes the write, when its nonce was
/// used before.
fn record_once(conn: &Connection, once: Option<&Once<'_>>, reply: &Value) -> Result<(), Error> {
    let Some(o) = once else { return Ok(()) };
    conn.execute("DELETE FROM page_writes WHERE at < ?", [o.since])?;
    conn.execute(
        "INSERT INTO page_writes (nonce, at, request, reply) VALUES (?, ?, ?, ?)",
        params![o.nonce, o.at, o.request, dumps(reply)],
    )?;
    Ok(())
}

fn last_event(conn: &Connection, kind: &str, key: &str) -> Result<Option<Event>, Error> {
    let row = conn
        .query_row(
            "SELECT id, ts, actor, kind, key, payload FROM events WHERE kind = ? AND key = ? ORDER BY id DESC LIMIT 1",
                [kind, key],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;
    row.map(|(id, ts, actor, kind, key, payload)| {
        Ok(Event {
            id,
            ts,
            actor,
            kind,
            key,
            payload: loads(&payload)?,
        })
    })
    .transpose()
}

fn check_scope_name(scope: &str) -> Result<(), Error> {
    let re = Regex::new("^[a-z0-9][a-z0-9-]{0,40}$").expect("scope pattern compiles");
    if re.is_match(scope) {
        Ok(())
    } else {
        Err(Error::ScopeName(scope.to_string()))
    }
}

#[cfg(unix)]
fn restrict(path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict(_: &Path) -> Result<(), Error> {
    Ok(())
}

fn meta_value(conn: &Connection, key: &str) -> Result<Option<Value>, Error> {
    let v: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?", [key], |r| r.get(0))
        .optional()?;
    v.map(|v| loads(&v)).transpose()
}

fn writable(conn: &Connection) -> Result<(), Error> {
    match meta_value(conn, "format")? {
        None => Ok(()),
        Some(v) if v.as_i64() == Some(FORMAT) => Ok(()),
        Some(v) => Err(Error::Format(v.to_string())),
    }
}

// The running engine logs events but never raises meta.version, so the larger of the two is current.
fn version(conn: &Connection) -> Result<i64, Error> {
    let stored = meta_value(conn, "version")?
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let last: i64 = conn.query_row("SELECT COALESCE(MAX(id), 0) FROM events", [], |r| r.get(0))?;
    Ok(stored.max(last))
}

fn read_state(conn: &Connection) -> Result<State, Error> {
    let mut st = State::default();
    let mut q = conn.prepare("SELECT key, value FROM meta")?;
    for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (k, v) = row?;
        if !HIDDEN_META.contains(&k.as_str()) {
            st.meta.insert(k, loads(&v)?);
        }
    }
    let mut q = conn.prepare("SELECT coll, key, pos, doc FROM records ORDER BY coll, pos")?;
    let rows = q.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (coll, key, pos, doc) = row?;
        if let Some(c) = Collection::from_name(&coll) {
            st.list_mut(c).push(loads(&doc)?);
            st.stored.entry(c).or_default().push((key, pos));
        }
    }
    Ok(st)
}

struct Row<'a> {
    key: String,
    pos: i64,
    doc: &'a Value,
}

fn unique(coll: Collection, rows: Vec<Row<'_>>) -> Result<Vec<Row<'_>>, Error> {
    let mut seen = std::collections::BTreeSet::new();
    for r in &rows {
        if !seen.insert(r.key.as_str()) {
            return Err(Error::Duplicate {
                coll: coll.name().to_string(),
                key: r.key.clone(),
            });
        }
    }
    Ok(rows)
}

/// The rows as stored when the state was read.
fn old_rows(coll: Collection, st: &State) -> Result<Vec<Row<'_>>, Error> {
    let stored = st.stored(coll);
    let rows = st
        .list(coll)
        .iter()
        .enumerate()
        .map(|(i, doc)| match stored.get(i) {
            Some((key, pos)) => Row {
                key: key.clone(),
                pos: *pos,
                doc,
            },
            None => Row {
                key: coll.key_of(doc, i),
                pos: i as i64,
                doc,
            },
        })
        .collect();
    unique(coll, rows)
}

/// The rows to store for `after`. Keyed docs sit at their list position. A keyless collection
/// that only grew keeps the rows it had and gives new ones `#<pos>`; any other change renumbers.
fn new_rows<'a>(
    coll: Collection,
    old: &[Row<'_>],
    before: &State,
    after: &'a State,
) -> Result<Vec<Row<'a>>, Error> {
    let docs = after.list(coll);
    let rows = if coll.key_field().is_some() {
        docs.iter()
            .enumerate()
            .map(|(i, doc)| Row {
                key: coll.key_of(doc, i),
                pos: i as i64,
                doc,
            })
            .collect()
    } else {
        let kept = if docs.len() >= old.len() && docs[..old.len()] == *before.list(coll) {
            old.len()
        } else {
            0
        };
        let mut next = old[..kept].last().map_or(0, |r| r.pos + 1);
        docs.iter()
            .enumerate()
            .map(|(i, doc)| {
                if i < kept {
                    return Row {
                        key: old[i].key.clone(),
                        pos: old[i].pos,
                        doc,
                    };
                }
                let pos = if kept == 0 {
                    i as i64
                } else {
                    next.max(i as i64)
                };
                next = pos + 1;
                Row {
                    key: format!("#{pos}"),
                    pos,
                    doc,
                }
            })
            .collect()
    };
    unique(coll, rows)
}

fn diff_fields(before: &Value, after: &Value) -> Value {
    let (Some(b), Some(a)) = (before.as_object(), after.as_object()) else {
        return json!({"before": before, "after": after});
    };
    let set: Map<String, Value> = a
        .iter()
        .filter(|(k, v)| b.get(*k) != Some(*v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let unset: Vec<Value> = b
        .keys()
        .filter(|k| !a.contains_key(*k))
        .map(|k| Value::String(k.clone()))
        .collect();
    let mut out = Map::new();
    if !set.is_empty() {
        out.insert("set".into(), Value::Object(set));
    }
    if !unset.is_empty() {
        out.insert("unset".into(), Value::Array(unset));
    }
    Value::Object(out)
}

fn volatile_only(change: &Value) -> bool {
    change.get("unset").is_none()
        && change
            .get("set")
            .and_then(Value::as_object)
            .is_some_and(|s| s.keys().all(|k| VOLATILE.contains(&k.as_str())))
}

fn check_logged(
    conn: &Connection,
    actor: &Actor,
    what: (&str, Option<&str>),
    payload: &Value,
    st: Option<&State>,
) -> Result<(), Error> {
    owner::check_event(actor, what.0, what.1)?;
    if !matches!(actor, Actor::Domain(_) | Actor::Task(_)) {
        return Ok(());
    }
    let first = |id: &str| -> Result<owner::Recorded, Error> {
        let mut q = conn.prepare(
            "SELECT actor, payload FROM events WHERE kind = 'proof.receipt' AND key = ? ORDER BY id",
        )?;
        let mut rows = q.query([id])?;
        let mut held: owner::Recorded = None;
        while let Some(row) = rows.next()? {
            let (by, payload): (String, String) = (row.get(0)?, row.get(1)?);
            let doc = loads(&payload)?
                .get("receipt")
                .cloned()
                .unwrap_or(Value::Null);
            match &mut held {
                None => held = Some((vec![by], doc)),
                Some((provers, first)) => {
                    if !provers.contains(&by) && owner::same_receipt(first, &doc) {
                        provers.push(by);
                    }
                }
            }
        }
        Ok(held)
    };
    match st {
        Some(st) => owner::check_about(actor, what, payload, st, &first),
        None => owner::check_about(actor, what, payload, &read_state(conn)?, &first),
    }
}

/// Writes the events a change logs with it.
fn log_all(conn: &Connection, actor: &Actor, after: &State) -> Result<(), Error> {
    for (kind, key, payload) in &after.logged {
        if kind == "pr.review" {
            return Err(Error::denied(actor, "log a review with another change"));
        }
        check_logged(conn, actor, (kind, key.as_deref()), payload, Some(after))?;
        conn.execute(
            "INSERT INTO events (ts, actor, kind, key, payload) VALUES (?, ?, ?, ?, ?)",
            params![crate::now(), actor.to_string(), kind, key, dumps(payload)],
        )?;
    }
    Ok(())
}

fn write(conn: &Connection, actor: &Actor, before: &State, after: &State) -> Result<(), Error> {
    for k in ENGINE_META {
        if before.meta.get(k) != after.meta.get(k) {
            return Err(Error::invalid(
                format!("meta.{k}"),
                "is kept by the store, not set",
            ));
        }
    }
    for k in HIDDEN_META {
        if after.meta.contains_key(k) {
            return Err(Error::invalid(
                format!("meta.{k}"),
                "is not written by this engine",
            ));
        }
    }

    let mut metas = Vec::new();
    let keys: std::collections::BTreeSet<&String> =
        before.meta.keys().chain(after.meta.keys()).collect();
    for k in keys {
        let (b, a) = (before.meta.get(k), after.meta.get(k));
        if b != a {
            if let Some(a) = a {
                schema::validate_meta(k, a)?;
            }
            metas.push(MetaChange {
                key: k,
                before: b,
                after: a,
            });
        }
    }

    let mut records = Vec::new();
    let mut rows = Vec::new();
    for coll in Collection::ALL {
        let old = old_rows(coll, before)?;
        let new = new_rows(coll, &old, before, after)?;
        let by_key: BTreeMap<&str, &Row<'_>> = old.iter().map(|r| (r.key.as_str(), r)).collect();
        for r in &new {
            let prev = by_key.get(r.key.as_str());
            if prev.is_some_and(|p| p.pos == r.pos && p.doc == r.doc) {
                continue;
            }
            rows.push((coll, r.key.clone(), Some((r.pos, r.doc))));
            if prev.map(|p| p.doc) != Some(r.doc) {
                coll.validate(r.doc)?;
                records.push(RecordChange {
                    coll,
                    key: r.key.clone(),
                    before: prev.map(|p| p.doc),
                    after: Some(r.doc),
                });
            }
        }
        let kept: std::collections::BTreeSet<&str> = new.iter().map(|r| r.key.as_str()).collect();
        for r in &old {
            if !kept.contains(r.key.as_str()) {
                rows.push((coll, r.key.clone(), None));
                records.push(RecordChange {
                    coll,
                    key: r.key.clone(),
                    before: Some(r.doc),
                    after: None,
                });
            }
        }
    }

    owner::check(actor, before, &metas, &records)?;
    if metas.is_empty() && rows.is_empty() {
        return Ok(());
    }

    let mut events: Vec<(String, String, Value)> = Vec::new();
    for m in &metas {
        if let Some(a) = m.after {
            conn.execute(
                "INSERT INTO meta VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![m.key, dumps(a)],
            )?;
            if !QUIET_META.contains(&m.key) {
                let b = m.before.cloned().unwrap_or(Value::Null);
                events.push((
                    "meta.set".into(),
                    m.key.to_string(),
                    json!({"before": b, "after": a}),
                ));
            }
        } else {
            conn.execute("DELETE FROM meta WHERE key = ?", [m.key])?;
            events.push((
                "meta.unset".into(),
                m.key.to_string(),
                json!({"before": m.before}),
            ));
        }
    }
    // Deletes go first: a renumbered keyless collection reuses keys that are being removed.
    for (coll, key, row) in &rows {
        if row.is_none() {
            conn.execute(
                "DELETE FROM records WHERE coll = ? AND key = ?",
                params![coll.name(), key],
            )?;
        }
    }
    for (coll, key, row) in &rows {
        if let Some((pos, doc)) = row {
            conn.execute(
                "INSERT INTO records VALUES (?, ?, ?, ?) ON CONFLICT(coll, key) DO UPDATE SET pos = excluded.pos, doc = excluded.doc",
                params![coll.name(), key, *pos, dumps(doc)],
            )?;
        }
    }
    for r in &records {
        let item = r.coll.item();
        match (r.before, r.after) {
            (None, Some(a)) => events.push((format!("{item}.add"), r.key.clone(), a.clone())),
            (Some(b), Some(a)) => {
                let change = diff_fields(b, a);
                if !volatile_only(&change) {
                    events.push((format!("{item}.update"), r.key.clone(), change));
                }
            }
            (Some(b), None) => events.push((format!("{item}.remove"), r.key.clone(), b.clone())),
            (None, None) => {}
        }
    }

    let next = version(conn)? + 1;
    let mut bump = vec![("version", json!(next))];
    if !before.meta.contains_key("format") {
        bump.push(("format", json!(FORMAT)));
    }
    for (k, v) in bump {
        conn.execute(
            "INSERT INTO meta VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![k, dumps(&v)],
        )?;
    }

    let ts = crate::now();
    let who = actor.to_string();
    let mut q = conn.prepare_cached(
        "INSERT INTO events (ts, actor, kind, key, payload) VALUES (?, ?, ?, ?, ?)",
    )?;
    for (kind, key, payload) in events {
        q.execute(params![ts, who, kind, key, dumps(&payload)])?;
    }
    Ok(())
}
