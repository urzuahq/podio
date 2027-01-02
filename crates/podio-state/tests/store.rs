#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use podio_state::{schema, Actor, Collection, Error, EventFilter, Store};
use serde_json::{json, Value};

fn examples(dir: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/state")
        .join(dir)
}

fn example(dir: &str, name: &str) -> Value {
    let text = std::fs::read_to_string(examples(dir).join(name)).unwrap();
    serde_json::from_str(&text).unwrap()
}

struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Tmp {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-state-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Tmp(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("example").join("state.db")
    }

    fn open(&self) -> Store {
        Store::open(self.db(), "example").unwrap()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn central() -> Actor {
    Actor::Central
}

fn domain(n: &str) -> Actor {
    Actor::Domain(n.into())
}

fn raw(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

fn coll_of(file: &str) -> Collection {
    let def = file.trim_end_matches(".json");
    Collection::ALL
        .into_iter()
        .find(|c| c.def() == def)
        .unwrap()
}

#[test]
fn valid_examples_validate_and_invalid_ones_are_refused() {
    for entry in std::fs::read_dir(examples("valid")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let def = name.trim_end_matches(".json");
        schema::validate(def, &example("valid", &name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    for entry in std::fs::read_dir(examples("invalid")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let def = name.split('.').next().unwrap();
        assert!(
            schema::validate(def, &example("invalid", &name)).is_err(),
            "{name}"
        );
    }
}

#[test]
fn valid_docs_round_trip_through_the_store() {
    let t = Tmp::new();
    let mut s = t.open();
    let meta = example("valid", "meta.json");
    s.edit(&central(), |st| {
        for (k, v) in meta.as_object().unwrap() {
            if k != "format" && k != "version" {
                st.meta.insert(k.clone(), v.clone());
            }
        }
        Ok(())
    })
    .unwrap();
    for entry in std::fs::read_dir(examples("valid")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if name == "meta.json" {
            continue;
        }
        let coll = coll_of(&name);
        let doc = example("valid", &name);
        s.put(&central(), coll, doc.clone()).unwrap();
        let key = coll.key_of(&doc, 0);
        assert_eq!(s.get(coll, &key).unwrap().as_ref(), Some(&doc), "{name}");
        assert_eq!(s.list(coll).unwrap(), vec![doc.clone()], "{name}");
        let stored: String = raw(&t.db())
            .query_row(
                "SELECT doc FROM records WHERE coll = ? AND key = ?",
                [coll.name(), &key],
                |r| r.get(0),
            )
            .unwrap();
        let text = std::fs::read_to_string(examples("valid").join(&name)).unwrap();
        let first_key = text
            .trim_start()
            .trim_start_matches('{')
            .trim_start()
            .split(':')
            .next()
            .unwrap();
        if doc.is_object() {
            assert!(
                stored.starts_with(&format!("{{{first_key}: ")),
                "{name}: field order and spacing kept: {stored}"
            );
        }
    }
    let st = s.read().unwrap();
    for (k, v) in meta.as_object().unwrap() {
        // The store alone writes `withdrawn`.
        if k != "version" && k != "withdrawn" {
            assert_eq!(st.meta.get(k), Some(v), "meta.{k}");
        }
    }
}

#[test]
fn invalid_docs_are_refused_and_nothing_is_written() {
    let t = Tmp::new();
    let mut s = t.open();
    for name in [
        "message.unknown-field.json",
        "pr.bad-state.json",
        "task.zero-attempt.json",
    ] {
        let coll = coll_of(&format!("{}.json", name.split('.').next().unwrap()));
        let err = s
            .put(&central(), coll, example("invalid", name))
            .unwrap_err();
        assert!(matches!(err, Error::Invalid { .. }), "{name}: {err}");
    }
    let err = s
        .edit(&central(), |st| {
            st.meta.insert("central_wake".into(), json!("sometimes"));
            Ok(())
        })
        .unwrap_err();
    assert!(matches!(err, Error::Invalid { .. }));
    assert_eq!(s.version().unwrap(), 0);
    let rows: i64 = raw(&t.db())
        .query_row("SELECT COUNT(*) FROM records", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn creates_the_file_private_with_format_and_version_on_first_write() {
    let t = Tmp::new();
    let mut s = t.open();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(t.db()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let journal: String = raw(&t.db())
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal, "wal");
    assert_eq!(s.format().unwrap(), json!(1));
    s.edit(&central(), |st| {
        st.meta.insert("title".into(), json!("Example"));
        Ok(())
    })
    .unwrap();
    let st = s.read().unwrap();
    assert_eq!(st.meta["format"], json!(1));
    assert_eq!(st.meta["version"], json!(1));
    s.edit(&central(), |_| Ok(())).unwrap();
    assert_eq!(
        s.version().unwrap(),
        1,
        "a write that changes nothing keeps the version"
    );
    s.edit(&central(), |st| {
        st.next_id();
        Ok(())
    })
    .unwrap();
    assert_eq!(s.version().unwrap(), 2);
}

#[test]
fn version_without_meta_is_the_highest_event_id_and_rises_from_there() {
    let t = Tmp::new();
    let mut s = t.open();
    for _ in 0..5 {
        s.append_event(
            &central(),
            "domain.lesson",
            Some("app"),
            &json!({"topic": "ci", "text": "x"}),
        )
        .unwrap();
    }
    assert_eq!(s.version().unwrap(), 5);
    s.put(
        &central(),
        Collection::Changes,
        json!({"when": "2026-12-09T10:00:00+00:00", "text": "x"}),
    )
    .unwrap();
    assert_eq!(s.version().unwrap(), 6);
}

#[test]
fn version_keeps_rising_when_another_engine_only_logs_events() {
    let t = Tmp::new();
    let mut s = t.open();
    s.edit(&central(), |st| {
        st.meta.insert("title".into(), json!("Example"));
        Ok(())
    })
    .unwrap();
    let conn = raw(&t.db());
    for _ in 0..3 {
        conn.execute(
            "INSERT INTO events (ts, actor, kind, key, payload) VALUES ('2026-12-09T10:00:00+00:00', 'central', 'todo.add', '1', '{}')",
            [],
        )
        .unwrap();
    }
    assert_eq!(s.version().unwrap(), 4);
    s.edit(&central(), |st| {
        st.next_id();
        Ok(())
    })
    .unwrap();
    assert_eq!(s.version().unwrap(), 5);
}

#[test]
fn a_domain_cant_free_a_price_that_may_be_out() {
    let t = Tmp::new();
    let mut s = t.open();
    let api = Actor::Domain("api".into());
    let web = Actor::Domain("web".into());
    let cost = |n: u64| json!({"attempt": n, "strategy": "market", "network": null, "cost": "1.5", "currency": "USDC"});
    let row = json!({"id": "T-1", "attempt": 2, "domain": "api", "executor": "market",
        "state": "dispatched", "dispatched_at": "2026-12-30T00:00:00+00:00",
        "reward": {"amount": "1.5", "currency": "USDC"}, "earlier": [cost(1)]});
    let held = |tries: u64| {
        let mut r = row.clone();
        r["reservation"] = json!({"request": {"task": {}}, "tries": tries});
        r
    };
    let with = |mut r: Value, k: &str, v: Value| {
        r[k] = v;
        r
    };
    let mut set = |who: &Actor, to: Option<Value>| {
        s.edit(who, |st| {
            st.remove(Collection::Tasks, "T-1");
            st.list_mut(Collection::Tasks).extend(to);
            Ok(())
        })
    };
    let found = json!({"by": "domain/api", "at": "2026-12-30T00:00:00+00:00", "reason": "x"});
    let posted = with(row.clone(), "handle", json!("0x1"));

    set(&api, Some(held(1))).unwrap();
    set(&api, Some(held(2))).unwrap();
    let mut other_request = held(2);
    other_request["reservation"]["request"] = json!({"task": {"id": "x"}});
    for (why, to) in [
        ("removed with two tries on it", None),
        ("tries counted down", Some(held(1))),
        ("the reservation dropped, nothing posted", Some(row.clone())),
        ("another request", Some(other_request)),
        (
            "ended by hand",
            Some(with(held(2), "state", json!("cancelled"))),
        ),
        (
            "ended by hand, reservation dropped",
            Some(with(posted.clone(), "state", json!("cancelled"))),
        ),
        (
            "a lower price",
            Some(with(
                posted.clone(),
                "reward",
                json!({"amount": "0.1", "currency": "USDC"}),
            )),
        ),
        (
            "found by a domain",
            Some(with(posted.clone(), "found", found.clone())),
        ),
        (
            "earlier costs dropped",
            Some(with(posted.clone(), "earlier", json!([]))),
        ),
    ] {
        assert!(set(&api, to).is_err(), "{why}");
    }
    let mut taken = held(2);
    taken["reservation"]["posted"] = json!({"at": "2026-12-30T00:00:00+00:00", "why": "x"});
    set(&api, Some(taken)).unwrap();
    assert!(
        set(&api, Some(held(2))).is_err(),
        "the market has it, and that is forgotten"
    );
    set(&api, Some(posted.clone())).unwrap();
    for (why, to) in [
        ("a posted task removed", None),
        (
            "earlier costs dropped after the post",
            Some(with(posted.clone(), "earlier", json!([]))),
        ),
    ] {
        assert!(set(&api, to).is_err(), "{why}");
    }
    let more = json!([cost(1), cost(2)]);
    set(&api, Some(with(posted, "earlier", more))).unwrap();

    set(&central(), None).unwrap();
    set(&api, Some(held(1))).unwrap();
    assert!(set(&web, None).is_err(), "another domain's");
    set(&api, None).unwrap();

    for before in [row.clone(), with(row.clone(), "found", found)] {
        set(&central(), Some(before.clone())).unwrap();
        let mut second = held(1);
        assert!(
            set(&api, Some(second.clone())).is_err(),
            "the attempt before it isn't kept"
        );
        second["reservation"]["replaced"] = with(before.clone(), "earlier", json!([]));
        assert!(
            set(&api, Some(second.clone())).is_err(),
            "another row in its place"
        );
        second["reservation"]["replaced"] = before.clone();
        set(&api, Some(second)).unwrap();
        assert!(set(&api, None).is_err(), "the attempt before it is lost");
        set(&api, Some(before)).unwrap();
    }
}

#[test]
fn a_newer_format_is_read_but_not_written() {
    let t = Tmp::new();
    let s = t.open();
    raw(&t.db())
        .execute(
            "INSERT INTO meta VALUES ('format', '2'), ('title', '\"x\"')",
            [],
        )
        .unwrap();
    let mut s2 = t.open();
    assert_eq!(s.read().unwrap().meta["title"], json!("x"));
    let err = s2
        .put(&central(), Collection::ObserveOff, json!("example/app"))
        .unwrap_err();
    assert!(matches!(err, Error::Format(_)), "{err}");
    let err = s2
        .append_event(&central(), "domain.lesson", None, &json!({}))
        .unwrap_err();
    assert!(matches!(err, Error::Format(_)));
}

#[test]
fn scope_is_checked() {
    let t = Tmp::new();
    assert!(matches!(
        Store::open(t.db(), "Bad_Scope"),
        Err(Error::ScopeName(_))
    ));
    assert!(matches!(
        Store::open(t.db(), &"a".repeat(42)),
        Err(Error::ScopeName(_))
    ));
    t.open();
    raw(&t.db())
        .execute("INSERT INTO meta VALUES ('scope', '\"other\"')", [])
        .unwrap();
    assert!(matches!(
        Store::open(t.db(), "example"),
        Err(Error::Scope { .. })
    ));
}

#[test]
fn writes_log_events_as_the_spec_lists_them() {
    let t = Tmp::new();
    let mut s = t.open();
    let pr = example("valid", "pr.json");
    let url = pr["url"].as_str().unwrap().to_string();
    s.put(&central(), Collection::Prs, pr.clone()).unwrap();
    s.edit(&central(), |st| {
        let p = st.get_mut(Collection::Prs, &url).unwrap();
        p["checked"] = json!("2026-12-09T11:00:00+00:00");
        Ok(())
    })
    .unwrap();
    s.edit(&central(), |st| {
        let p = st.get_mut(Collection::Prs, &url).unwrap();
        p["state"] = json!("merged");
        p.as_object_mut().unwrap().remove("merged_at");
        st.next_id();
        st.meta.insert("headline".into(), json!("hi"));
        Ok(())
    })
    .unwrap();
    s.edit(&central(), |st| {
        st.meta.remove("headline");
        Ok(())
    })
    .unwrap();
    let removed = s
        .delete(&central(), Collection::Prs, &url)
        .unwrap()
        .unwrap();

    let ev = s.events(None, 0).unwrap();
    let kinds: Vec<&str> = ev.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["pr.add", "meta.set", "pr.update", "meta.unset", "pr.remove"]
    );
    assert_eq!(ev[0].payload, pr);
    assert_eq!(ev[0].key.as_deref(), Some(url.as_str()));
    assert_eq!(ev[1].payload, json!({"before": null, "after": "hi"}));
    assert_eq!(
        ev[2].payload,
        json!({"set": {"state": "merged"}, "unset": ["merged_at"]})
    );
    assert_eq!(ev[3].payload, json!({"before": "hi"}));
    assert_eq!(ev[4].payload, removed);
    assert!(ev.iter().all(|e| e.actor == "central"));
    let marks = s.marks(&["pr"]).unwrap();
    assert_eq!(
        marks
            .iter()
            .map(|(k, key, ts)| (k.as_str(), key.as_deref(), ts.as_str()))
            .collect::<Vec<_>>(),
        ev.iter()
            .filter(|e| e.kind.starts_with("pr."))
            .map(|e| (e.kind.as_str(), e.key.as_deref(), e.ts.as_str()))
            .collect::<Vec<_>>(),
        "marks are the pr events, in order, without their payloads"
    );
    assert!(s.marks(&[]).unwrap().is_empty());
    for (kind, key) in [
        ("prx.add", "a"),
        ("pr", "b"),
        ("PR.add", "c"),
        ("todo.add", "d"),
        ("p_.add", "e"),
    ] {
        s.append_event(&central(), kind, Some(key), &json!({}))
            .unwrap();
    }
    let keys: Vec<Option<String>> = s
        .marks(&["pr", "todo", "p_"])
        .unwrap()
        .into_iter()
        .filter(|(k, _, _)| !k.starts_with("pr."))
        .map(|(_, key, _)| key)
        .collect();
    assert_eq!(
        keys,
        [Some("d".to_string()), Some("e".to_string())],
        "an exact, case-sensitive prefix: no prx, bare pr or PR, and _ is literal"
    );
    let text: String = raw(&t.db())
        .query_row(
            "SELECT payload FROM events WHERE kind = 'meta.set'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(text, r#"{"before": null, "after": "hi"}"#);
}

#[test]
fn keyless_collections_key_by_position_and_renumber() {
    let t = Tmp::new();
    let mut s = t.open();
    for r in ["a/x", "b/x", "c/x"] {
        s.put(&central(), Collection::ObserveOff, json!(r)).unwrap();
    }
    s.delete(&central(), Collection::ObserveOff, "#0").unwrap();
    assert_eq!(
        s.list(Collection::ObserveOff).unwrap(),
        [json!("b/x"), json!("c/x")]
    );
    let keys: Vec<(String, i64)> = raw(&t.db())
        .prepare("SELECT key, pos FROM records WHERE coll = 'observe_off' ORDER BY pos")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(keys, [("#0".to_string(), 0), ("#1".to_string(), 1)]);
    let item = s.events(None, 0).unwrap().last().unwrap().kind.clone();
    assert_eq!(item, "observe_off.remove");
}

#[test]
fn duplicate_keys_and_failed_closures_roll_back() {
    let t = Tmp::new();
    let mut s = t.open();
    let risk = example("valid", "risk.json");
    let err = s
        .edit(&central(), |st| {
            st.next_id();
            st.list_mut(Collection::Risks).push(risk.clone());
            st.list_mut(Collection::Risks).push(risk.clone());
            Ok(())
        })
        .unwrap_err();
    assert!(matches!(err, Error::Duplicate { .. }));
    let err = s
        .edit(&central(), |st| {
            st.next_id();
            Err::<(), _>(Error::Invalid {
                field: "x".into(),
                message: "stop".into(),
            })
        })
        .unwrap_err();
    assert!(matches!(err, Error::Invalid { .. }));
    let st = s.read().unwrap();
    assert_eq!(st.seq(), 0);
    assert!(st.list(Collection::Risks).is_empty());
    assert!(s.events(None, 0).unwrap().is_empty());
}

#[test]
fn unknown_fields_meta_and_collections_are_kept() {
    let t = Tmp::new();
    let mut s = t.open();
    let db = raw(&t.db());
    db.execute_batch(
        r#"INSERT INTO meta VALUES ('future_key', '{"x": 1}'), ('migrated_from', '"/old/state.json"');
           INSERT INTO records VALUES ('widgets', 'w1', 0, '{"w": 1}');
           INSERT INTO records VALUES ('threads', 'app', 0, '{"name": "app", "tier": "domain", "state": "moving", "added": "2026-12-01T09:00:00+00:00", "future": [1, 2]}');"#,
    )
    .unwrap();
    s.edit(&central(), |st| {
        st.get_mut(Collection::Threads, "app").unwrap()["note"] = json!("hi");
        Ok(())
    })
    .unwrap();
    let doc = s.get(Collection::Threads, "app").unwrap().unwrap();
    assert_eq!(doc["future"], json!([1, 2]));
    assert_eq!(doc["note"], json!("hi"));
    let left: Vec<(String, String)> = db
        .prepare(
            "SELECT key, value FROM meta WHERE key IN ('future_key', 'migrated_from') ORDER BY key",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(left.len(), 2);
    let widget: String = db
        .query_row("SELECT doc FROM records WHERE coll = 'widgets'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(widget, r#"{"w": 1}"#);
}

#[test]
fn a_domain_sets_only_its_own_thread_fields() {
    let t = Tmp::new();
    let mut s = t.open();
    let mut thread = example("valid", "thread.json");
    s.put(&central(), Collection::Threads, thread.clone())
        .unwrap();
    let mut other = thread.clone();
    other["name"] = json!("web");
    s.put(&central(), Collection::Threads, other.clone())
        .unwrap();

    thread["note"] = json!("merging");
    thread["state"] = json!("waiting");
    s.put(&domain("app"), Collection::Threads, thread.clone())
        .unwrap();

    let mut t2 = thread.clone();
    t2["budget"] = json!(1000.0);
    assert!(matches!(
        s.put(&domain("app"), Collection::Threads, t2),
        Err(Error::Denied { .. })
    ));
    other["note"] = json!("x");
    assert!(matches!(
        s.put(&domain("app"), Collection::Threads, other),
        Err(Error::Denied { .. })
    ));
    let mut new = thread.clone();
    new["name"] = json!("new");
    assert!(matches!(
        s.put(&domain("app"), Collection::Threads, new),
        Err(Error::Denied { .. })
    ));
    let err = s.edit(&domain("app"), |st| {
        st.meta.insert("merge".into(), json!("auto"));
        Ok(())
    });
    assert!(matches!(err, Err(Error::Denied { .. })));
}

#[test]
fn a_domain_owns_the_decisions_and_todos_it_adds() {
    let t = Tmp::new();
    let mut s = t.open();
    s.edit(&domain("app"), |st| {
        let id = st.next_id();
        st.list_mut(Collection::Decisions)
            .push(json!({"id": id, "title": "q", "since": "2026-12-09T10:00:00+00:00"}));
        Ok(())
    })
    .unwrap();
    let d = s.get(Collection::Decisions, "1").unwrap().unwrap();
    assert_eq!(
        (d["domain"].clone(), d["owner"].clone()),
        (json!("app"), json!("app"))
    );

    let err = s.put(
        &domain("app"),
        Collection::Todos,
        json!({"id": 2, "title": "t", "since": "2026-12-09T10:00:00+00:00", "domain": "web"}),
    );
    assert!(matches!(err, Err(Error::Denied { .. })));

    s.put(
        &central(),
        Collection::Todos,
        json!({"id": 3, "title": "c", "since": "2026-12-09T10:00:00+00:00"}),
    )
    .unwrap();
    let mut todo = s.get(Collection::Todos, "3").unwrap().unwrap();
    todo["why"] = json!("x");
    assert!(matches!(
        s.put(&domain("app"), Collection::Todos, todo),
        Err(Error::Denied { .. })
    ));
    assert!(matches!(
        s.delete(&domain("web"), Collection::Decisions, "1"),
        Err(Error::Denied { .. })
    ));
    s.delete(&domain("app"), Collection::Decisions, "1")
        .unwrap();
}

#[test]
fn a_domain_records_its_own_prs_and_hands_them_to_the_named_owner() {
    let t = Tmp::new();
    let mut s = t.open();
    s.edit(&central(), |st| {
        st.meta
            .insert("pr_owners".into(), json!({"example/app": "prs"}));
        Ok(())
    })
    .unwrap();
    let mut pr = example("valid", "pr.json");
    pr["domain"] = json!("app");
    assert!(
        s.put(&domain("app"), Collection::Prs, pr.clone()).is_err(),
        "a domain's own row starts without a verdict"
    );
    for k in [
        "garita",
        "user_class",
        "files",
        "overridden",
        "gates",
        "state",
        "merged_at",
        "head",
    ] {
        pr.as_object_mut().unwrap().shift_remove(k);
    }
    pr["class"] = json!("unknown");
    pr["needs_person"] = json!(true);
    pr["domain"] = json!("web");
    assert!(matches!(
        s.put(&domain("app"), Collection::Prs, pr.clone()),
        Err(Error::Denied { .. })
    ));
    pr["domain"] = json!("app");
    s.put(&domain("app"), Collection::Prs, pr.clone()).unwrap();
    pr["domain"] = json!("prs");
    assert!(matches!(
        s.put(&domain("app"), Collection::Prs, pr.clone()),
        Err(Error::Denied { .. })
    ));
    pr["handed_by"] = json!("app");
    s.put(&domain("app"), Collection::Prs, pr.clone()).unwrap();
    pr["title"] = json!("taken back");
    assert!(matches!(
        s.put(&domain("app"), Collection::Prs, pr.clone()),
        Err(Error::Denied { .. })
    ));
    s.put(&domain("prs"), Collection::Prs, pr).unwrap();
}

#[test]
fn a_domain_adds_only_its_own_spend_and_messages_only_central() {
    let t = Tmp::new();
    let mut s = t.open();
    let mut spend = example("valid", "spend.json");
    s.put(&domain("app"), Collection::Spend, spend.clone())
        .unwrap();
    spend["domain"] = json!("web");
    assert!(matches!(
        s.put(&domain("app"), Collection::Spend, spend),
        Err(Error::Denied { .. })
    ));
    assert!(matches!(
        s.delete(&domain("app"), Collection::Spend, "#0"),
        Err(Error::Denied { .. })
    ));

    let mut msg = example("valid", "message.json");
    assert!(matches!(
        s.put(&domain("app"), Collection::Messages, msg.clone()),
        Err(Error::Denied { .. })
    ));
    msg["to"] = json!("central");
    s.put(&domain("app"), Collection::Messages, msg).unwrap();
    assert!(matches!(
        s.put(
            &domain("app"),
            Collection::Risks,
            example("valid", "risk.json")
        ),
        Err(Error::Denied { .. })
    ));
}

#[test]
fn the_person_acts_only_when_an_answerer() {
    let t = Tmp::new();
    let mut s = t.open();
    s.edit(&central(), |st| {
        st.meta
            .insert("answerers".into(), json!(["person@example.com"]));
        Ok(())
    })
    .unwrap();
    s.put(
        &central(),
        Collection::Decisions,
        json!({"id": 1, "title": "q", "since": "2026-12-09T10:00:00+00:00"}),
    )
    .unwrap();
    let answer = |st: &mut podio_state::State| {
        let d = st.get_mut(Collection::Decisions, "1").unwrap();
        d["answer"] = json!("yes");
        d["answered_at"] = json!("2026-12-09T10:05:00+00:00");
        st.meta.insert("merge".into(), json!("auto"));
        Ok(())
    };
    let stranger = Actor::User("other@example.com".into());
    assert!(matches!(
        s.edit(&stranger, answer),
        Err(Error::Denied { .. })
    ));
    let person = Actor::User("person@example.com".into());
    s.edit(&person, answer).unwrap();
    let err = s.edit(&person, |st| {
        st.meta.insert("answerers".into(), json!([]));
        Ok(())
    });
    assert!(matches!(err, Err(Error::Denied { .. })));
    assert!(matches!(
        s.put(
            &Actor::Task("app".into()),
            Collection::ObserveOff,
            json!("x/y")
        ),
        Err(Error::Denied { .. })
    ));
}

#[test]
fn older_lessons_read_as_domain_lessons() {
    let t = Tmp::new();
    let s = t.open();
    raw(&t.db())
        .execute(
            "INSERT INTO events (ts, actor, kind, key, payload) VALUES ('2026-01-01T00:00:00+00:00', 'steward/app', 'steward.lesson', 'app', '{\"topic\": \"ci\", \"text\": \"old\"}')",
            [],
        )
        .unwrap();
    s.append_event(
        &domain("app"),
        "domain.lesson",
        Some("app"),
        &json!({"topic": "ci", "text": "new"}),
    )
    .unwrap();
    s.append_event(&central(), "gate.state", Some("u"), &json!({}))
        .unwrap();
    let lessons = s.events(Some("domain.lesson"), 0).unwrap();
    assert_eq!(lessons.len(), 2);
    assert!(lessons.iter().all(|e| e.kind == "domain.lesson"));
    assert_eq!(
        s.events(Some("domain.lesson"), lessons[0].id)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_read_only_store_refuses_writes() {
    let t = Tmp::new();
    let mut w = t.open();
    w.put(&central(), Collection::ObserveOff, json!("a/b"))
        .unwrap();
    let mut r = Store::open_read_only(t.db(), "example").unwrap();
    assert_eq!(r.list(Collection::ObserveOff).unwrap(), [json!("a/b")]);
    assert!(r
        .put(&central(), Collection::ObserveOff, json!("c/d"))
        .is_err());
}

#[test]
fn several_processes_create_one_store_at_once() {
    const AT: &str = "PODIO_STATE_TEST_CREATE";
    if let Some(path) = std::env::var_os(AT) {
        Store::open(path, "example").unwrap();
        return;
    }
    for round in 0..40 {
        let t = Tmp::new();
        let made: Vec<_> = (0..8)
            .map(|_| {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "several_processes_create_one_store_at_once"])
                    .env(AT, t.db())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for one in made {
            let o = one.wait_with_output().unwrap();
            let said = String::from_utf8_lossy(&o.stdout);
            assert!(o.status.success(), "round {round}: {said}");
        }
        let mode: String = raw(&t.db())
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal", "round {round}");
    }
}

#[test]
fn a_store_that_stays_locked_while_it_is_made_is_an_error() {
    let t = Tmp::new();
    std::fs::create_dir_all(t.db().parent().unwrap()).unwrap();
    let holder = raw(&t.db());
    holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let busy = std::time::Duration::from_millis(100);
    let e = Store::open_waiting(t.db(), "example", busy).unwrap_err();
    assert!(e.to_string().contains("database is locked"), "{e}");
    holder.execute_batch("COMMIT").unwrap();
    Store::open_waiting(t.db(), "example", busy).unwrap();
}

#[test]
fn two_writers_share_the_file_without_losing_a_change() {
    let t = Tmp::new();
    t.open();
    let per = 50;
    let writers: Vec<_> = ["app", "web"]
        .into_iter()
        .map(|name| {
            let path = t.db();
            std::thread::spawn(move || {
                let mut s = Store::open(path, "example").unwrap();
                for _ in 0..per {
                    s.edit(&domain(name), |st| {
                        let id = st.next_id();
                        st.list_mut(Collection::Todos).push(
                            json!({"id": id, "title": name, "since": "2026-12-09T10:00:00+00:00"}),
                        );
                        Ok(())
                    })
                    .unwrap();
                }
            })
        })
        .collect();
    for w in writers {
        w.join().unwrap();
    }
    let s = t.open();
    let st = s.read().unwrap();
    assert_eq!(st.seq(), 2 * per);
    let mut ids: Vec<i64> = st
        .list(Collection::Todos)
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, (1..=2 * per).collect::<Vec<_>>());
    assert_eq!(s.version().unwrap(), 2 * per);
    assert_eq!(s.events(Some("todo.add"), 0).unwrap().len() as i64, 2 * per);
}

#[test]
fn removing_from_a_keyless_collection_logs_the_shifts_the_running_engine_logs() {
    let t = Tmp::new();
    let mut s = t.open();
    for r in ["a/x", "b/x", "c/x"] {
        s.put(&central(), Collection::ObserveOff, json!(r)).unwrap();
    }
    let seen = s.events(None, 0).unwrap().len();
    s.delete(&central(), Collection::ObserveOff, "#0").unwrap();
    let ev: Vec<_> = s
        .events(None, 0)
        .unwrap()
        .into_iter()
        .skip(seen)
        .map(|e| (e.kind, e.key.unwrap(), e.payload))
        .collect();
    assert_eq!(
        ev,
        [
            (
                "observe_off.update".to_string(),
                "#0".to_string(),
                json!({"before": "a/x", "after": "b/x"})
            ),
            (
                "observe_off.update".to_string(),
                "#1".to_string(),
                json!({"before": "b/x", "after": "c/x"})
            ),
            (
                "observe_off.remove".to_string(),
                "#2".to_string(),
                json!("c/x")
            ),
        ]
    );
}

#[test]
fn a_domain_or_user_cannot_lower_seq_but_can_raise_it() {
    let t = Tmp::new();
    let mut s = t.open();
    s.edit(&central(), |st| {
        st.meta.insert("seq".into(), json!(5));
        st.meta.insert("answerers".into(), json!(["bob"]));
        Ok(())
    })
    .unwrap();
    let bob = Actor::User("bob".into());
    for who in [domain("app"), bob] {
        let lower = s.edit(&who, |st| {
            st.meta.insert("seq".into(), json!(3));
            Ok(())
        });
        assert!(matches!(lower, Err(Error::Denied { .. })), "{who}");
        let unset = s.edit(&who, |st| {
            st.meta.remove("seq");
            Ok(())
        });
        assert!(matches!(unset, Err(Error::Denied { .. })), "{who}");
        s.edit(&who, |st| {
            st.next_id();
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(s.read().unwrap().seq(), 7);
    s.edit(&central(), |st| {
        st.meta.insert("seq".into(), json!(1));
        Ok(())
    })
    .unwrap();
    assert_eq!(s.read().unwrap().seq(), 1);
}

#[test]
fn a_domain_logs_only_its_own_lessons_and_no_security_events() {
    let t = Tmp::new();
    let s = t.open();
    let lesson = json!({"topic": "ci", "text": "x"});
    s.append_event(&domain("app"), "domain.lesson", Some("app"), &lesson)
        .unwrap();
    for (kind, key) in [
        ("domain.lesson", Some("other")),
        ("domain.lesson", None),
        ("security.changed", Some("merge")),
        ("merge.done", Some("u")),
        ("todo.add", Some("1")),
    ] {
        let r = s.append_event(&domain("app"), kind, key, &json!({}));
        assert!(matches!(r, Err(Error::Denied { .. })), "{kind} {key:?}");
    }
    let task = Actor::Task("t1".into());
    s.append_event(&task, "proof.receipt", Some("r1"), &json!({}))
        .unwrap();
    assert!(s
        .append_event(&task, "security.changed", Some("merge"), &json!({}))
        .is_err());
    s.append_event(&central(), "security.changed", Some("merge"), &json!({}))
        .unwrap();
    s.append_event(&domain("app"), "settlement", Some("t1"), &json!({}))
        .unwrap();
    assert_eq!(s.events(None, 0).unwrap().len(), 4);
}

#[test]
fn removing_a_quiet_meta_key_is_logged_as_the_running_engine_logs_it() {
    let t = Tmp::new();
    let mut s = t.open();
    s.edit(&central(), |st| {
        st.next_id();
        Ok(())
    })
    .unwrap();
    assert!(s.events(None, 0).unwrap().is_empty());
    s.edit(&central(), |st| {
        st.meta.remove("seq");
        Ok(())
    })
    .unwrap();
    let ev = s.events(None, 0).unwrap();
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].kind, "meta.unset");
    assert_eq!(ev[0].payload, json!({"before": 1}));
}

fn rows_of(t: &Tmp) -> Vec<(String, i64, String)> {
    raw(&t.db())
        .prepare("SELECT key, pos, doc FROM records ORDER BY pos")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_gap_in_pos_keeps_the_stored_keys_for_reads_and_deletes() {
    let t = Tmp::new();
    let mut s = t.open();
    s.put(&central(), Collection::ObserveOff, json!("seed"))
        .unwrap();
    {
        let db = raw(&t.db());
        db.execute("DELETE FROM records", []).unwrap();
        for (key, pos, doc) in [("#0", 0, "a/x"), ("#2", 2, "b/x"), ("#3", 3, "c/x")] {
            db.execute(
                "INSERT INTO records VALUES ('observe_off', ?, ?, ?)",
                rusqlite::params![key, pos, format!("\"{doc}\"")],
            )
            .unwrap();
        }
    }
    let before = rows_of(&t);
    let st = s.read().unwrap();
    assert_eq!(st.get(Collection::ObserveOff, "#2"), Some(&json!("b/x")));
    assert_eq!(st.get(Collection::ObserveOff, "#1"), None);

    let seen = s.events(None, 0).unwrap().len();
    s.edit(&central(), |_| Ok(())).unwrap();
    assert_eq!(rows_of(&t), before);
    assert_eq!(s.events(None, 0).unwrap().len(), seen);

    let gone = s.delete(&central(), Collection::ObserveOff, "#2").unwrap();
    assert_eq!(gone, Some(json!("b/x")));
    assert_eq!(
        s.list(Collection::ObserveOff).unwrap(),
        [json!("a/x"), json!("c/x")]
    );

    s.put(&central(), Collection::ObserveOff, json!("d/x"))
        .unwrap();
    let keys: Vec<String> = rows_of(&t).into_iter().map(|r| r.0).collect();
    assert_eq!(keys, ["#0", "#1", "#2"]);
}

#[test]
fn appending_to_a_gapped_keyless_collection_keeps_existing_rows() {
    let t = Tmp::new();
    let mut s = t.open();
    s.put(&central(), Collection::ObserveOff, json!("seed"))
        .unwrap();
    raw(&t.db())
        .execute("UPDATE records SET pos = 4, key = '#4'", [])
        .unwrap();
    s.put(&central(), Collection::ObserveOff, json!("new"))
        .unwrap();
    let rows: Vec<(String, i64)> = rows_of(&t).into_iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(rows, [("#4".to_string(), 4), ("#5".to_string(), 5)]);
    assert_eq!(
        s.list(Collection::ObserveOff).unwrap(),
        [json!("seed"), json!("new")]
    );
}

#[test]
fn floats_are_stored_in_the_running_engines_layout_and_non_finite_ones_read() {
    let t = Tmp::new();
    let mut s = t.open();
    s.put(
        &central(),
        Collection::Spend,
        json!({"domain": "app", "amount": 1e16, "what": "x", "when": "2026-12-09T10:00:00+00:00"}),
    )
    .unwrap();
    let text = rows_of(&t).remove(0).2;
    assert!(text.contains("\"amount\": 1e+16"), "{text}");

    raw(&t.db())
        .execute(
            "UPDATE records SET doc = '{\"domain\": \"app\", \"amount\": NaN, \"when\": \"2026-12-09T10:00:00+00:00\"}'",
            [],
        )
        .unwrap();
    let docs = s.list(Collection::Spend).unwrap();
    assert_eq!(docs[0]["amount"], Value::Null);
    assert_eq!(s.read().unwrap().list(Collection::Spend).len(), 1);
}

#[test]
fn keyed_lookups_survive_list_changes_inside_an_edit() {
    let t = Tmp::new();
    let mut s = t.open();
    let mut d = example("valid", "decision.json");
    d["id"] = json!(1);
    s.put(&central(), Collection::Decisions, d.clone()).unwrap();
    d["id"] = json!(2);
    s.put(&central(), Collection::Decisions, d).unwrap();
    s.edit(&central(), |st| {
        st.list_mut(Collection::Decisions).remove(0);
        assert!(st.get(Collection::Decisions, "1").is_none());
        assert_eq!(st.get(Collection::Decisions, "2").unwrap()["id"], json!(2));
        assert!(st.remove(Collection::Decisions, "1").is_none());
        Ok(())
    })
    .unwrap();
    let ids: Vec<Value> = s
        .list(Collection::Decisions)
        .unwrap()
        .iter()
        .map(|d| d["id"].clone())
        .collect();
    assert_eq!(ids, vec![json!(2)]);
}

#[test]
fn a_domain_messages_a_central_tier_thread_by_its_roster_name() {
    let t = Tmp::new();
    let mut s = t.open();
    let mut boss = example("valid", "thread.json");
    boss["name"] = json!("boss");
    boss["tier"] = json!("central");
    s.put(&central(), Collection::Threads, boss).unwrap();
    let mut other = example("valid", "thread.json");
    other["name"] = json!("peer");
    other["tier"] = json!("domain");
    s.put(&central(), Collection::Threads, other).unwrap();

    let mut msg = example("valid", "message.json");
    msg["to"] = json!("boss");
    s.put(&domain("app"), Collection::Messages, msg.clone())
        .unwrap();
    msg["to"] = json!("peer");
    assert!(matches!(
        s.put(&domain("app"), Collection::Messages, msg),
        Err(Error::Denied { .. })
    ));
}

#[test]
fn edit_then_finishes_only_a_change_the_actor_may_make() {
    let t = Tmp::new();
    let mut s = t.open();
    let mut msg = example("valid", "message.json");
    msg["to"] = json!("peer");
    let mut finished = false;
    let err = s.edit_then(
        &domain("app"),
        |st| {
            st.list_mut(Collection::Messages).push(msg.clone());
            Ok(())
        },
        |(), _| {
            finished = true;
            Ok(())
        },
    );
    assert!(matches!(err, Err(Error::Denied { .. })));
    assert!(!finished);
    assert!(s.list(Collection::Messages).unwrap().is_empty());

    msg["to"] = json!("central");
    s.edit_then(
        &domain("app"),
        |st| {
            st.list_mut(Collection::Messages).push(msg.clone());
            Ok(())
        },
        |(), st| {
            st.list_mut(Collection::Messages)[0]["delivered"] = json!(true);
            Ok(())
        },
    )
    .unwrap();
    let events = s.events(Some("message.add"), 0).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(s.version().unwrap(), 1);
    assert_eq!(s.list(Collection::Messages).unwrap()[0]["delivered"], true);
}

#[test]
fn meta_reads_without_the_records_and_hides_what_readers_skip() {
    let t = Tmp::new();
    let s = Store::open_waiting(t.db(), "demo", std::time::Duration::from_millis(500)).unwrap();
    raw(&t.db())
        .execute_batch(
            r#"INSERT INTO meta VALUES ('writes', '{"refuse_before": true}'), ('migrated_from', '"/old"');"#,
        )
        .unwrap();
    let meta = s.meta().unwrap();
    assert_eq!(meta["writes"], json!({"refuse_before": true}));
    assert!(!meta.contains_key("migrated_from"));
}

#[test]
fn events_tail_reads_old_lessons_as_domain_lessons_and_matches_kinds_without_case() {
    let t = Tmp::new();
    let s = t.open();
    s.append_event(&central(), "merge.done", None, &json!({}))
        .unwrap();
    raw(&t.db())
        .execute(
            "INSERT INTO events (ts, actor, kind, key, payload) VALUES ('2026-01-01T00:00:00+00:00', 'central', 'steward.lesson', NULL, '{}')",
            [],
        )
        .unwrap();
    let kinds = |p: &str| -> Vec<String> {
        let f = EventFilter {
            kind_like: Some(p),
            ..EventFilter::default()
        };
        s.events_tail(&f, None)
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect()
    };
    assert_eq!(kinds("domain.%"), ["domain.lesson"]);
    assert_eq!(kinds("MERGE%"), ["merge.done"]);
    assert_eq!(kinds("m_rge.%"), ["merge.done"]);
    assert!(kinds("steward.%").is_empty());
}

#[test]
fn a_domain_logs_events_only_about_what_it_owns() {
    let t = Tmp::new();
    let mut s = t.open();
    let pr = "https://github.com/o/r/pull/1";
    s.edit(&central(), |st| {
        for d in ["app", "web", "prs"] {
            st.list_mut(Collection::Threads)
                .push(json!({"name": d, "tier": "domain", "state": "moving",
                    "added": "2026-12-09T10:00:00+00:00"}));
        }
        st.list_mut(Collection::Prs).push(
            json!({"url": pr, "repo": "o/r", "number": 1, "domain": "prs",
                "added": "2026-12-09T10:00:00+00:00", "class": "c", "handed_by": "web",
                "head": "a".repeat(40)}),
        );
        Ok(())
    })
    .unwrap();
    let log = |who: &str, kind: &str, key: &str, p: &serde_json::Value| {
        s.append_event(&Actor::parse(who).unwrap(), kind, Some(key), p)
            .is_ok()
    };
    for (who, id, repo, commit) in [
        ("domain/web", "r-web", "o/r", "b"),
        ("domain/app", "r-app", "o/r", "a"),
        ("central", "r-central", "o/r", "a"),
        ("central", "r-earlier", "o/r", "b"),
        ("central", "r-else", "o/else", "a"),
    ] {
        let p = json!({"receipt": {"id": id, "repo": repo, "commit": commit.repeat(40)},
            "actor": "domain/prs"});
        assert!(log(who, "proof.receipt", id, &p), "{id}");
    }
    let none = json!({});
    for kind in [
        "audit.result",
        "audit.skipped",
        "audit.setup_failed",
        "proof.verified",
        "proof.rejected",
    ] {
        for (who, id, ok) in [
            ("domain/web", "r-web", true),
            ("task/web", "r-web", true),
            ("domain/prs", "r-web", true),
            ("domain/prs", "r-central", true),
            ("domain/prs", "r-earlier", false),
            ("domain/prs", "r-app", false),
            ("domain/prs", "r-else", false),
            ("domain/app", "r-web", false),
            ("domain/app", "r-central", false),
            ("domain/app", "r-none", false),
            ("kit/page", "r-web", true),
        ] {
            assert_eq!(log(who, kind, id, &none), ok, "{who} {kind} {id}");
        }
    }
    let other = json!({"receipt": "r-web"});
    assert!(!log("domain/app", "audit.result", "r-app", &other));
    let agent = json!({"agent": "domain/web"});
    assert!(!log("domain/app", "audit.result", "r-app", &agent));
    assert!(!log("domain/web", "audit.void", "r-web", &none));
    assert!(log("central", "audit.void", "r-web", &none));
    assert!(!log("domain/app", "proof.receipt", "r-web", &none));

    let earlier = json!({"receipt": {"id": "r-earlier", "repo": "o/r", "commit": "b".repeat(40)},
        "actor": "domain/web"});
    let with = |k: &str, v: Value| {
        let mut p = earlier.clone();
        p["receipt"][k] = v;
        p
    };
    for differs in [
        with("commit", json!("c".repeat(40))),
        with("signature", json!({"sig": "x"})),
    ] {
        assert!(
            !log("domain/app", "proof.receipt", "r-earlier", &differs),
            "{differs}"
        );
    }
    assert!(log("domain/app", "proof.receipt", "r-earlier", &earlier));
    for (who, ok) in [
        ("domain/app", true),
        ("domain/web", false),
        ("domain/prs", false),
    ] {
        assert_eq!(log(who, "proof.verified", "r-earlier", &none), ok, "{who}");
    }
    for (agent, ok) in [
        ("central", true),
        ("domain/app", true),
        ("domain/web", false),
    ] {
        let p = json!({"agent": agent});
        assert_eq!(
            log("domain/app", "audit.result", "r-earlier", &p),
            ok,
            "{agent}"
        );
    }

    for (agent, receipts, ok) in [
        ("domain/app", json!(["r-app"]), true),
        ("domain/app/worker-1", json!(["r-unrecorded"]), true),
        ("somebody", json!([]), true),
        ("domain/web/worker-1", json!([]), false),
        ("domain/app", json!(["r-web"]), false),
    ] {
        let p =
            json!({"settlement": {"agent": {"id": agent}, "receipts": receipts}, "task": "free"});
        assert_eq!(log("domain/app", "settlement", "free", &p), ok, "{p}");
        assert_eq!(log("domain/app", "settlement.record", "r_1", &p), ok, "{p}");
    }
    for kind in ["gate.state", "gate.triggered", "pr.agent_merge"] {
        assert!(log("domain/prs", kind, pr, &none), "{kind}");
        assert!(!log("domain/web", kind, pr, &none), "{kind}");
        assert!(!log(
            "domain/prs",
            kind,
            "https://github.com/o/r/pull/2",
            &none
        ));
    }
    assert!(log("domain/web", "pr.hold", pr, &none));
    assert!(!log("domain/app", "pr.hold", pr, &none));
}

#[test]
fn a_domain_never_writes_what_github_says_of_its_pr() {
    let t = Tmp::new();
    let mut s = t.open();
    let url = "https://github.com/o/r/pull/1";
    let row = json!({"url": url, "repo": "o/r", "number": 1, "domain": "app",
        "added": "2026-12-09T10:00:00+00:00", "class": "unknown", "needs_person": true});
    let set = |k: &str, v: Value| {
        let mut r = row.clone();
        r[k] = v;
        r
    };
    let facts = [
        ("state", json!("merged")),
        ("state", json!("closed")),
        ("state", json!("green")),
        ("merged_at", json!("2026-12-09T11:00:00+00:00")),
        ("head", json!("a".repeat(40))),
    ];
    for (k, v) in facts.clone() {
        let o = s.put(&domain("app"), Collection::Prs, set(k, v));
        assert!(matches!(o, Err(Error::Denied { .. })), "add with {k}");
    }
    s.put(&domain("app"), Collection::Prs, row.clone()).unwrap();
    for (k, v) in facts {
        let o = s.put(&domain("app"), Collection::Prs, set(k, v.clone()));
        assert!(matches!(o, Err(Error::Denied { .. })), "change {k}");
        let read = Actor::Kit("github".into());
        s.put(&read, Collection::Prs, set(k, v)).unwrap();
        let o = s.put(&domain("app"), Collection::Prs, row.clone());
        assert!(matches!(o, Err(Error::Denied { .. })), "unset {k}");
        s.put(&read, Collection::Prs, row.clone()).unwrap();
    }
    s.put(&domain("app"), Collection::Prs, set("title", json!("t")))
        .unwrap();
}

#[test]
fn a_domain_never_changes_which_pr_its_row_is_or_whose_it_was() {
    let t = Tmp::new();
    let mut s = t.open();
    let app = domain("app");
    let row = json!({"url": "https://github.com/o/r/pull/12", "repo": "o/r", "number": 12,
        "domain": "app", "added": "2026-12-09T10:00:00+00:00", "class": "unknown",
        "needs_person": true});
    let set = |k: &str, v: Value| {
        let mut r = row.clone();
        r[k] = v;
        r
    };
    let changes = [
        ("repo", json!("o/else")),
        ("number", json!(1)),
        ("number", json!(13)),
        ("handed_by", json!("web")),
    ];
    for (k, v) in changes.clone() {
        let o = s.put(&app, Collection::Prs, set(k, v));
        assert!(matches!(o, Err(Error::Denied { .. })), "add with {k}");
    }
    s.put(&app, Collection::Prs, row.clone()).unwrap();
    for (k, v) in changes {
        let o = s.put(&app, Collection::Prs, set(k, v));
        assert!(matches!(o, Err(Error::Denied { .. })), "change {k}");
    }

    let owners = |s: &Store| {
        s.list(Collection::Prs).unwrap()[0]
            .get("past_owners")
            .cloned()
    };
    s.put(&app, Collection::Prs, set("past_owners", json!(["web"])))
        .unwrap();
    assert_eq!(owners(&s), None);
    s.put(&central(), Collection::Prs, set("domain", json!("web")))
        .unwrap();
    assert_eq!(owners(&s), Some(json!(["app"])));
    for forged in [json!([]), json!(["docs"])] {
        let mut r = set("domain", json!("web"));
        r["past_owners"] = forged;
        s.put(&domain("web"), Collection::Prs, r).unwrap();
        assert_eq!(owners(&s), Some(json!(["app"])));
    }
}

#[test]
fn a_domains_event_names_no_other_domains_task_or_pr_anywhere() {
    let t = Tmp::new();
    let mut s = t.open();
    let (mine, other) = (
        "https://github.com/o/r/pull/1",
        "https://github.com/o/r/pull/2",
    );
    s.edit(&central(), |st| {
        for (url, n, d) in [(mine, 1, "app"), (other, 2, "web")] {
            st.list_mut(Collection::Prs)
                .push(json!({"url": url, "repo": "o/r", "number": n, "domain": d,
                    "added": "2026-12-09T10:00:00+00:00", "class": "c"}));
        }
        Ok(())
    })
    .unwrap();
    for (id, d) in [("app-1", "app"), ("web-1", "web")] {
        let mut task = example("valid", "task.json");
        task["id"] = json!(id);
        task["domain"] = json!(d);
        s.put(&central(), Collection::Tasks, task).unwrap();
    }
    let log = |kind: &str, key: &str, p: &Value| {
        s.append_event(&domain("app"), kind, Some(key), p).is_ok()
    };
    for (key, p, ok) in [
        ("r_1", json!({"task": "app-1"}), true),
        ("r_1", json!({"task": "free"}), true),
        ("r_1", json!({"task": "web-1"}), false),
        ("r_1", json!({"settlement": {"task": "web-1"}}), false),
        (
            "r_1",
            json!({"task": "app-1", "settlement": {"task": "web-1"}}),
            false,
        ),
        ("web-1", json!({"task": "app-1"}), false),
        ("web-1", json!({}), false),
    ] {
        assert_eq!(log("settlement.record", key, &p), ok, "{key} {p}");
    }
    let p = json!({"task": "app-1", "settlement": {"task": "web-1"}});
    assert!(!log("settlement", "app-1", &p));
    assert!(log(
        "settlement",
        "app-1",
        &json!({"settlement": {"task": "app-1"}})
    ));
    for kind in [
        "gate.state",
        "gate.triggered",
        "pr.agent_merge",
        "pr.hold",
        "pr.after",
    ] {
        for k in ["url", "pr"] {
            assert!(!log(kind, mine, &json!({k: other})), "{kind} {k}");
            assert!(log(kind, mine, &json!({k: mine})), "{kind} {k}");
        }
    }
}

#[test]
fn a_prs_verdict_names_the_actor_that_gave_it_whatever_a_write_says() {
    let t = Tmp::new();
    let mut s = t.open();
    let page = Actor::Kit("page".into());
    let command = Actor::Kit("garita".into());
    let row = |class: &str, by: Option<&str>| {
        let mut r = json!({"url": "https://github.com/o/r/pull/1", "repo": "o/r", "number": 1,
            "domain": "app", "added": "2026-12-09T10:00:00+00:00", "class": class,
            "needs_person": false, "garita": {"source": "matched", "head": "a".repeat(40)}});
        if let Some(by) = by {
            r["garita"]["by"] = json!(by);
        }
        r
    };
    for (who, class, said, by) in [
        (&command, "docs", Some("kit/page"), "kit/garita"),
        (&command, "docs", Some("kit/page"), "kit/garita"),
        (&central(), "docs", Some("kit/page"), "kit/garita"),
        (&domain("app"), "docs", Some("kit/page"), "kit/garita"),
        (&page, "docs", Some("kit/garita"), "kit/garita"),
        (&page, "docs", None, "kit/garita"),
        (&page, "docs", Some("kit/page"), "kit/page"),
        (&page, "docs", None, "kit/page"),
        (&command, "docs", None, "kit/page"),
        (&command, "docs", Some("kit/garita"), "kit/page"),
        (&command, "code", Some("kit/page"), "kit/garita"),
        (&page, "docs", None, "kit/garita"),
        (&page, "code", Some("kit/page"), "kit/page"),
        (&central(), "docs", Some("kit/page"), "central"),
    ] {
        s.put(who, Collection::Prs, row(class, said)).unwrap();
        let held = s.list(Collection::Prs).unwrap()[0]["garita"]["by"].clone();
        assert_eq!(held, by, "{who} {class} {said:?}");
    }
}

#[test]
fn a_verdict_that_names_no_actor_becomes_the_pages_only_when_the_page_says_so() {
    let t = Tmp::new();
    let mut s = t.open();
    let page = Actor::Kit("page".into());
    let command = Actor::Kit("garita".into());
    let claim = Some("kit/page");
    for (who, title, said, by) in [
        (&page, "a", None, None),
        (&page, "b", None, None),
        (&page, "b", Some("kit/garita"), None),
        (&command, "b", claim, None),
        (&central(), "b", claim, None),
        (&domain("app"), "b", claim, None),
        (&page, "b", claim, claim),
    ] {
        let mut row = json!({"url": "https://github.com/o/r/pull/1", "repo": "o/r", "number": 1,
            "domain": "app", "added": "2026-12-09T10:00:00+00:00", "class": "docs", "title": title,
            "needs_person": false, "garita": {"source": "matched", "head": "a".repeat(40)}});
        if let Some(said) = said {
            row["garita"]["by"] = json!(said);
        }
        s.put(who, Collection::Prs, row).unwrap();
        let held = s.list(Collection::Prs).unwrap()[0]["garita"]["by"].clone();
        assert_eq!(held.as_str(), by, "{who} {title} {said:?}");
    }
}

#[test]
fn only_the_store_lists_the_cards_a_domain_took_back() {
    let t = Tmp::new();
    let mut s = t.open();
    let app = domain("app");
    let url = |n: u64| format!("https://github.com/o/r/pull/{n}");
    let listed = |s: &Store| -> Vec<String> {
        let meta = s.meta().unwrap();
        let list = meta.get("withdrawn").and_then(Value::as_array);
        let urls = list
            .into_iter()
            .flatten()
            .map(|w| w["url"].as_str().unwrap().to_string());
        urls.collect()
    };
    let card = |s: &mut Store, n: u64| {
        s.edit(&app, |st| {
            let id = st.next_id();
            st.list_mut(Collection::Todos)
                .push(json!({"id": id, "title": format!("Merge {n}"),
                "since": "2026-12-09T10:00:00+00:00", "category": "merge",
                "merge": {"url": url(n), "head": "a".repeat(40)}}));
            Ok(())
        })
        .unwrap();
    };
    let take_back = |s: &mut Store| {
        s.edit(&app, |st| {
            st.list_mut(Collection::Todos).clear();
            Ok(())
        })
        .unwrap();
    };
    s.edit(&central(), |st| {
        st.list_mut(Collection::Prs)
            .push(json!({"url": url(1), "repo": "o/r", "number": 1,
            "domain": "app", "added": "2026-12-09T10:00:00+00:00", "class": "docs"}));
        Ok(())
    })
    .unwrap();
    card(&mut s, 1);
    take_back(&mut s);
    assert_eq!(listed(&s), [url(1)]);

    for n in 2..80 {
        card(&mut s, n);
    }
    take_back(&mut s);
    assert_eq!(listed(&s).len(), 79, "none is cut");
    assert_eq!(listed(&s)[0], url(1));

    for who in [&app, &central(), &Actor::Kit("page".into())] {
        for forged in [None, Some(json!([]))] {
            s.edit(who, |st| {
                match forged {
                    Some(v) => st.meta.insert("withdrawn".into(), v),
                    None => st.meta.shift_remove("withdrawn"),
                };
                Ok(())
            })
            .unwrap();
            assert_eq!(listed(&s).len(), 79, "{who}");
        }
    }

    card(&mut s, 2);
    assert!(!listed(&s).contains(&url(2)), "it has a card again");
    s.edit(&Actor::Kit("github".into()), |st| {
        st.list_mut(Collection::Prs)[0]["state"] = json!("merged");
        Ok(())
    })
    .unwrap();
    assert!(!listed(&s).contains(&url(1)), "it ended");
}
