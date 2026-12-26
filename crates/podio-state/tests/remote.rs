#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

//! A store reached through a broker behaves as the store it reaches.

use std::sync::{Arc, Mutex};

use podio_state::remote::{digest, serve, Remote};
use podio_state::{Actor, Collection, Error, EventFilter, Relied, State, Store};
use serde_json::{json, Value};

type Hook = Box<dyn FnOnce(&mut Store) + Send>;

/// A broker in the same process, with a hook to change the store between a read and a write.
struct Local {
    store: Mutex<Store>,
    before_patch: Mutex<Option<Hook>>,
}

impl std::fmt::Debug for Local {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Local")
    }
}

impl Remote for Local {
    fn call(&self, req: Value) -> Result<Value, Error> {
        let mut store = self.store.lock().unwrap();
        if req["op"] == "patch" {
            if let Some(hook) = self.before_patch.lock().unwrap().take() {
                hook(&mut store);
            }
        }
        // Over the wire and back, as a real broker would.
        let req: Value = serde_json::from_str(&req.to_string()).unwrap();
        serve(&mut store, &req)
    }
}

fn setup(tag: &str) -> (Arc<Local>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("podio-remote-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open(dir.join("orch.db"), "s").unwrap();
    store
        .edit(&Actor::Central, |st| {
            st.meta.insert("answerers".into(), json!(["person"]));
            Ok(())
        })
        .unwrap();
    (
        Arc::new(Local {
            store: Mutex::new(store),
            before_patch: Mutex::new(None),
        }),
        dir,
    )
}

#[test]
fn a_remote_store_reads_and_writes_the_store_it_reaches() {
    let (local, dir) = setup("rw");
    let mut remote = Store::remote(Arc::<Local>::clone(&local), "s", false).unwrap();
    let actor = Actor::Central;
    remote
        .edit(&actor, |st| {
            st.meta.insert("note".into(), json!("hi"));
            st.list_mut(Collection::Inbox)
                .push(json!({"id": 1, "from": "user", "kind": "fyi", "at": "2026-12-17T00:00:00+00:00", "summary": "one", "text": "one"}));
            Ok(())
        })
        .unwrap();
    let id = remote
        .append_event(&actor, "page.action", Some("n1"), &json!({"x": 1}))
        .unwrap();
    assert!(id > 0);

    let direct = Store::open(dir.join("orch.db"), "s").unwrap();
    let st = direct.read().unwrap();
    assert_eq!(st.meta["note"], "hi");
    assert_eq!(st.list(Collection::Inbox).len(), 1);
    assert_eq!(
        remote.read().unwrap().list(Collection::Inbox),
        st.list(Collection::Inbox)
    );
    assert_eq!(remote.version().unwrap(), direct.version().unwrap());
    let tail = remote
        .events_tail(
            &EventFilter {
                kind_like: Some("page.%"),
                ..Default::default()
            },
            Some(5),
        )
        .unwrap();
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0].payload, json!({"x": 1}));
    assert_eq!(
        remote.last_event("page.action", "n1").unwrap().unwrap().id,
        id
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_write_over_a_change_made_since_the_read_is_refused() {
    let (local, dir) = setup("conflict");
    let mut remote = Store::remote(Arc::<Local>::clone(&local), "s", false).unwrap();
    let actor = Actor::Central;
    *local.before_patch.lock().unwrap() = Some(Box::new(|s: &mut Store| {
        s.edit(&Actor::Central, |st| {
            st.meta.insert("note".into(), json!("theirs"));
            Ok(())
        })
        .unwrap();
    }));
    let e = remote
        .edit(&actor, |st| {
            st.meta.insert("note".into(), json!("mine"));
            Ok(())
        })
        .unwrap_err();
    assert!(e.to_string().contains("conflict"), "{e}");
    assert_eq!(remote.meta().unwrap()["note"], "theirs");
    // A change to something else since the read is no conflict.
    *local.before_patch.lock().unwrap() = Some(Box::new(|s: &mut Store| {
        s.edit(&Actor::Central, |st| {
            st.meta.insert("other".into(), json!(1));
            Ok(())
        })
        .unwrap();
    }));
    remote
        .edit(&actor, |st| {
            st.meta.insert("note".into(), json!("mine"));
            Ok(())
        })
        .unwrap();
    assert_eq!(remote.meta().unwrap()["note"], "mine");
    // A key set to null since the read is a change: absent and null differ.
    *local.before_patch.lock().unwrap() = Some(Box::new(|s: &mut Store| {
        s.edit(&Actor::Central, |st| {
            st.meta.insert("fresh".into(), Value::Null);
            Ok(())
        })
        .unwrap();
    }));
    let e = remote
        .edit(&actor, |st| {
            st.meta.insert("fresh".into(), json!("mine"));
            Ok(())
        })
        .unwrap_err();
    assert!(e.to_string().contains("conflict"), "{e}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_read_only_remote_store_sends_no_write_and_the_scope_must_match() {
    let (local, dir) = setup("ro");
    let mut remote = Store::remote(Arc::<Local>::clone(&local), "s", true).unwrap();
    assert!(remote
        .edit(&Actor::Central, |st| {
            st.meta.insert("x".into(), json!(1));
            Ok(())
        })
        .is_err());
    assert!(remote
        .append_event(&Actor::Central, "k", None, &json!({}))
        .is_err());
    assert!(Store::remote(local, "other", false).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn edit_then_checks_first_and_writes_once() {
    let (local, dir) = setup("then");
    let mut remote = Store::remote(Arc::<Local>::clone(&local), "s", false).unwrap();
    let before = remote.version().unwrap();
    remote
        .edit_then(
            &Actor::Central,
            |st| {
                st.meta.insert("note".into(), json!(1));
                Ok(())
            },
            |(), st| {
                st.meta.insert("note".into(), json!(2));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(remote.meta().unwrap()["note"], 2);
    // The check wrote nothing: one write, one version step.
    assert_eq!(remote.version().unwrap(), before + 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn writes_to_other_docs_or_appends_meanwhile_are_no_conflict_but_the_same_doc_is() {
    let (local, dir) = setup("docs");
    let mut remote = Store::remote(Arc::<Local>::clone(&local), "s", false).unwrap();
    let thread = |name: &str, state: &str| json!({"name": name, "tier": "domain", "env": "here", "state": state, "added": "2026-12-17T00:00:00+00:00"});
    remote
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Threads).push(thread("a", "idle"));
            st.list_mut(Collection::Threads).push(thread("b", "idle"));
            Ok(())
        })
        .unwrap();
    // Another writer changes b while the page changes a: both land.
    *local.before_patch.lock().unwrap() = Some(Box::new(move |s: &mut Store| {
        s.edit(&Actor::Central, |st| {
            st.list_mut(Collection::Threads)[1]["state"] = json!("moving");
            Ok(())
        })
        .unwrap();
    }));
    remote
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Threads)[0]["state"] = json!("waiting");
            Ok(())
        })
        .unwrap();
    let st = remote.read().unwrap();
    let states: Vec<&Value> = st
        .list(Collection::Threads)
        .iter()
        .map(|t| &t["state"])
        .collect();
    assert_eq!(states, [&json!("waiting"), &json!("moving")]);
    // The same doc changed meanwhile is a conflict.
    *local.before_patch.lock().unwrap() = Some(Box::new(move |s: &mut Store| {
        s.edit(&Actor::Central, |st| {
            st.list_mut(Collection::Threads)[0]["state"] = json!("idle");
            Ok(())
        })
        .unwrap();
    }));
    let e = remote
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Threads)[0]["state"] = json!("blocked");
            Ok(())
        })
        .unwrap_err();
    assert!(e.to_string().contains("conflict"), "{e}");
    // Appends to a keyless list from both sides both land; a meta key set to null stays.
    *local.before_patch.lock().unwrap() = Some(Box::new(move |s: &mut Store| {
        s.edit(&Actor::Central, |st| {
            st.list_mut(Collection::Changes)
                .push(json!({"when": "2026-12-17T00:00:00+00:00", "text": "theirs"}));
            Ok(())
        })
        .unwrap();
    }));
    remote
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Changes)
                .push(json!({"when": "2026-12-17T00:00:01+00:00", "text": "mine"}));
            st.meta.insert("nothing".into(), Value::Null);
            Ok(())
        })
        .unwrap();
    let st = remote.read().unwrap();
    assert_eq!(st.list(Collection::Changes).len(), 2);
    assert!(st.meta.contains_key("nothing"));
    let _ = std::fs::remove_dir_all(dir);
}

fn note(store: &Store, n: i64) -> i64 {
    let p = json!({"n": n});
    store
        .append_event(&Actor::Central, "page.action", Some("k"), &p)
        .unwrap()
}

#[test]
fn a_remote_write_is_refused_when_an_event_it_read_is_no_longer_the_newest() {
    let (local, dir) = setup("seen");
    let mut remote = Store::remote(Arc::<Local>::clone(&local), "s", false).unwrap();
    let write = |remote: &mut Store, key: &'static str| {
        remote.edit_reading(&Actor::Central, |st, reads| {
            let seen = (reads.last_event)("page.action", key)?.map(|e| e.payload["n"].clone());
            st.meta.insert("seen".into(), json!(seen));
            let turn = st.meta.get("turn").and_then(Value::as_i64).unwrap_or(0);
            st.meta.insert("turn".into(), json!(turn + 1));
            Ok(())
        })
    };
    let later = |n| -> Hook {
        Box::new(move |s: &mut Store| {
            note(s, n);
        })
    };
    // None yet, then one lands between the read and the write.
    *local.before_patch.lock().unwrap() = Some(later(1));
    let e = write(&mut remote, "k").unwrap_err().to_string();
    assert!(e.contains("conflict: page.action k"), "{e}");
    assert!(
        remote.meta().unwrap().get("seen").is_none(),
        "nothing written"
    );
    write(&mut remote, "k").unwrap();
    assert_eq!(remote.meta().unwrap()["seen"], 1);
    *local.before_patch.lock().unwrap() = Some(later(2));
    assert!(write(&mut remote, "k").is_err());
    assert_eq!(remote.meta().unwrap()["seen"], 1);
    // One about something else is no conflict.
    *local.before_patch.lock().unwrap() = Some(later(3));
    write(&mut remote, "other").unwrap();
    assert!(remote.meta().unwrap()["seen"].is_null());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_write_reads_events_as_its_own_transaction_has_them_while_others_wait() {
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};
    let (_, dir) = setup("tx");
    let path = dir.join("orch.db");
    let mut store = Store::open(&path, "s").unwrap();
    note(&store, 1);
    let (inside, entered) = channel();
    let (sent, landed) = channel();
    let other = std::thread::spawn({
        move || {
            let s = Store::open(path, "s").unwrap();
            entered.recv().unwrap();
            note(&s, 2);
            sent.send(()).unwrap();
        }
    });
    let began = Instant::now();
    let seen = store
        .edit_reading(&Actor::Central, |st, reads| {
            let first = (reads.last_event)("page.action", "k")?.unwrap().payload;
            inside.send(()).unwrap();
            // The other writer can't finish until this write is done.
            assert!(landed.recv_timeout(Duration::from_millis(500)).is_err());
            let again = (reads.last_event)("page.action", "k")?.unwrap().payload;
            st.meta.insert("seen".into(), again["n"].clone());
            Ok((first, again))
        })
        .unwrap();
    assert_eq!(seen.0, seen.1);
    landed.recv_timeout(Duration::from_secs(30)).unwrap();
    other.join().unwrap();
    assert!(began.elapsed() < Duration::from_secs(30));
    assert_eq!(store.meta().unwrap()["seen"], 1);
    let now = store.last_event("page.action", "k").unwrap().unwrap();
    assert_eq!(now.payload["n"], 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_remote_write_is_refused_when_anything_it_relied_on_has_changed() {
    let (local, dir) = setup("relied");
    let doc = |id: i64, url: &str| json!({"id": id, "title": "t", "since": "2026-12-17T00:00:00+00:00", "merge": {"url": url, "head": "a".repeat(40)}});
    local
        .store
        .lock()
        .unwrap()
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Todos)
                .push(doc(1, "https://github.com/o/r/pull/1"));
            Ok(())
        })
        .unwrap();
    let mut remote = Store::remote(Arc::<Local>::clone(&local), "s", false).unwrap();
    let write = |remote: &mut Store| {
        remote.edit_reading(&Actor::Central, |st, reads| {
            (reads.rely)(Relied::Docs(
                Collection::Todos,
                "/merge/url",
                json!("https://github.com/o/r/pull/1"),
            ));
            (reads.rely)(Relied::Meta("domains"));
            let n = st.meta.get("n").and_then(Value::as_i64).unwrap_or(0);
            st.meta.insert("n".into(), json!(n + 1));
            st.log_event("page.note", Some("k"), json!({"n": n}));
            Ok(())
        })
    };
    let changes: Vec<(bool, Hook)> = vec![
        (false, Box::new(|_| {})),
        (
            true,
            edit_with(|st| st.list_mut(Collection::Todos)[0]["title"] = json!("u")),
        ),
        (
            true,
            edit_with(move |st| {
                st.list_mut(Collection::Todos)
                    .push(doc(2, "https://github.com/o/r/pull/1"));
            }),
        ),
        (
            false,
            edit_with(move |st| {
                st.list_mut(Collection::Todos)
                    .push(doc(3, "https://github.com/o/r/pull/2"));
            }),
        ),
        (
            true,
            edit_with(|st| {
                st.meta.insert("domains".into(), json!({"api": {}}));
            }),
        ),
    ];
    let mut wrote = 0;
    for (i, (refused, change)) in changes.into_iter().enumerate() {
        *local.before_patch.lock().unwrap() = Some(change);
        let r = write(&mut remote);
        if refused {
            assert!(r.unwrap_err().to_string().contains("conflict: "), "{i}");
        } else {
            r.unwrap();
            wrote += 1;
        }
        assert_eq!(remote.meta().unwrap()["n"], wrote, "{i}");
        let logged = remote.events(Some("page.note"), 0).unwrap().len();
        assert_eq!(
            logged, wrote,
            "{i}: an event is written with its change or not at all"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn edit_with(f: impl FnOnce(&mut State) + Send + 'static) -> Hook {
    Box::new(move |s: &mut Store| {
        s.edit(&Actor::Central, |st| {
            f(st);
            Ok(())
        })
        .unwrap();
    })
}

#[test]
fn an_event_the_actor_may_not_log_undoes_the_change_it_came_with() {
    let (local, dir) = setup("logged");
    let mut store = local.store.lock().unwrap();
    let meta = store.meta().unwrap();
    let refused = store.edit(&Actor::Central, |st| {
        st.meta.insert("n".into(), json!(1));
        st.log_event("pr.review", Some("k"), json!({}));
        Ok(())
    });
    assert!(refused.is_err());
    assert_eq!(store.meta().unwrap(), meta);
    assert!(store.events(Some("pr.review"), 0).unwrap().is_empty());
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn writes_of_one_process_to_a_scope_take_turns() {
    let (local, dir) = setup("turns");
    let (reading, read) = std::sync::mpsc::channel();
    let add = move |st: &mut State| {
        let n = st.meta.get("n").and_then(Value::as_i64).unwrap_or(0);
        st.meta.insert("n".into(), json!(n + 1));
    };
    let open = || Store::remote(Arc::<Local>::clone(&local), "s", false).unwrap();
    let (mut one, mut two) = (open(), open());
    std::thread::scope(|s| {
        s.spawn(|| {
            one.edit(&Actor::Central, |st| {
                reading.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(300));
                add(st);
                Ok(())
            })
            .unwrap();
        });
        read.recv().unwrap();
        two.edit(&Actor::Central, |st| {
            add(st);
            Ok(())
        })
        .unwrap();
    });
    assert_eq!(two.meta().unwrap()["n"], 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_patch_that_doesnt_say_what_it_relied_on_or_changes_is_an_error() {
    let (local, dir) = setup("malformed");
    let mut store = local.store.lock().unwrap();
    store
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Todos).extend(
                [1, 2].map(
                    |id| json!({"id": id, "title": "t", "since": "2026-12-17T00:00:00+00:00"}),
                ),
            );
            Ok(())
        })
        .unwrap();
    let st = store.read().unwrap();
    let docs = Relied::Docs(Collection::Todos, "/id", json!(1)).to_wire(&st);
    let meta = Relied::Meta("domains").to_wire(&st);
    assert!(docs["digest"].is_string() && meta["digest"].is_string());
    let with = |base: &Value, k: &str, v: Value| {
        let mut b = base.clone();
        b[k] = v;
        b
    };
    let without = |base: &Value, k: &str| {
        let mut b = base.clone();
        b.as_object_mut().unwrap().remove(k);
        b
    };
    let empty = json!({"colls": {}, "meta": {}});
    let ask = |seen: Value, patch: Value, events: Value| json!({"op": "patch", "actor": "central", "seen": seen, "patch": patch, "events": events});
    let good = ask(json!([docs, meta]), empty.clone(), json!([]));
    serve(&mut store, &good).unwrap();

    let last = json!({"kind": "page.action", "key": "k", "id": null});
    let bad_seen = [
        Value::Null,
        json!({}),
        json!("x"),
        json!([null]),
        json!([{}]),
        json!([{"digest": null}]),
        json!([{"coll": "nope", "at": "/x", "is": 1, "digest": null}]),
        json!([with(&docs, "coll", json!("nope"))]),
        json!([with(&docs, "coll", Value::Null)]),
        json!([with(&docs, "digest", Value::Null)]),
        json!([with(&docs, "digest", json!(1))]),
        json!([with(&docs, "digest", json!("other"))]),
        json!([without(&docs, "digest")]),
        json!([without(&docs, "at")]),
        json!([with(&docs, "at", json!("id"))]),
        json!([without(&docs, "is")]),
        json!([with(&meta, "meta", Value::Null)]),
        json!([with(&meta, "digest", Value::Null)]),
        json!([without(&meta, "digest")]),
        json!([without(&last, "id")]),
        json!([without(&last, "key")]),
        json!([with(&last, "id", json!(7))]),
    ];
    serve(&mut store, &ask(json!([last]), empty.clone(), json!([]))).unwrap();
    let todo = |k: &str, d: Value| json!({"colls": {"todos": {"docs": {k: d}}}, "meta": {}});
    let new = json!({"id": 9, "title": "t", "since": "2026-12-17T00:00:00+00:00"});
    let bad_patches = [
        Value::Null,
        json!({"meta": {}}),
        json!({"colls": {}}),
        json!({"colls": [], "meta": {}}),
        todo("9", json!({"after": new})),
        todo("9", json!({"before": null})),
        // Another doc's key, whose own digest would go unchecked.
        todo(
            "9",
            json!({"before": null, "after": with(&new, "id", json!(1))}),
        ),
        json!({"colls": {"todos": {"docs": null}}, "meta": {}}),
        json!({"colls": {"todos": {"append": [new]}}, "meta": {}}),
        json!({"colls": {"spend": {"append": {}}}, "meta": {}}),
        json!({"colls": {"todos": {}}, "meta": {}}),
        json!({"colls": {}, "meta": {"n": {"after": 1}}}),
        json!({"colls": {}, "meta": {"n": {"before": meta["digest"]}}}),
    ];
    let event = json!({"kind": "page.note", "key": "k", "payload": {}});
    let bad_events = [
        Value::Null,
        json!({}),
        json!([with(&event, "kind", Value::Null)]),
        json!([with(&event, "key", json!(1))]),
        json!([without(&event, "key")]),
        json!([without(&event, "payload")]),
    ];
    let version = store.version().unwrap();
    let asks = (bad_seen.into_iter())
        .map(|s| ask(s, empty.clone(), json!([])))
        .chain(
            bad_patches
                .into_iter()
                .map(|p| ask(json!([]), p, json!([]))),
        )
        .chain(
            bad_events
                .into_iter()
                .map(|e| ask(json!([]), empty.clone(), e)),
        );
    for req in asks {
        assert!(serve(&mut store, &req).is_err(), "{req}");
    }
    assert_eq!(store.version().unwrap(), version, "nothing was written");
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_patch_says_each_change_in_one_form_and_under_the_docs_own_key() {
    let (local, dir) = setup("one-form");
    let mut store = local.store.lock().unwrap();
    let doc = |id: i64, title: &str| json!({"id": id, "title": title, "since": "2026-12-17T00:00:00+00:00"});
    store
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Todos)
                .extend([doc(1, "a"), doc(2, "b")]);
            Ok(())
        })
        .unwrap();
    let now = store.list(Collection::Todos).unwrap();
    let ask = |todos: Value| {
        json!({"op": "patch", "actor": "central", "seen": [], "events": [],
        "patch": {"colls": {"todos": todos}, "meta": {}}})
    };
    let one = json!({"before": digest(&now[0]), "after": doc(1, "c")});
    let whole = json!({"before": digest(&json!(now)), "after": [doc(1, "c"), now[1]]});
    let with = |base: &Value, k: &str, v: Value| {
        let mut b = base.clone();
        b[k] = v;
        b
    };
    let docs = json!({"docs": {"1": one}});
    for todos in [
        with(&docs, "append", json!([])),
        with(&docs, "after", json!([])),
        with(&docs, "before", whole["before"].clone()),
        with(&docs, "note", json!("x")),
        with(&whole, "append", json!([])),
        json!({"docs": {" 1": one}}),
        json!({"docs": {"1 ": one}}),
        json!({"docs": {"1": with(&one, "gone", json!(false))}}),
        json!({"docs": {"1": with(&one, "gone", json!(true))}}),
        json!({"docs": {"1": with(&one, "note", json!("x"))}}),
    ] {
        assert!(serve(&mut store, &ask(todos.clone())).is_err(), "{todos}");
        assert_eq!(store.list(Collection::Todos).unwrap(), now, "{todos}");
    }
    serve(&mut store, &ask(docs)).unwrap();
    assert_eq!(store.list(Collection::Todos).unwrap()[0]["title"], "c");
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}
