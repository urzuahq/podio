#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

//! A store reached through a broker behaves as the store it reaches.

use std::sync::{Arc, Mutex};

use podio_state::remote::{serve, Remote};
use podio_state::{Actor, Collection, Error, EventFilter, Store};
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
