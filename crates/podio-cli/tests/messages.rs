use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::{Actor, Collection, Store};
use serde_json::{json, Value};

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-messages-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Root(dir)
    }

    fn store(&self) -> Store {
        Store::open(self.0.join("demo/state.db"), "demo").unwrap()
    }

    fn podio(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env("PODIO_STATE_ROOT", &self.0)
            .env_remove("PODIO_STATE_FILE")
            .env_remove("PODIO_FALLBACK")
            .env("PODIO_SCOPE", "demo")
            .env("PODIO_ACTOR", "central")
            .output()
            .unwrap()
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn seed(root: &Root) {
    let mut s = root.store();
    s.edit(&Actor::Central, |st| {
        for doc in [
            json!({"id": 1, "title": "Ship it?", "since": "2026-12-01T00:00:00+00:00", "urgent": true, "replies": ["yes", "no"]}),
            json!({"id": 2, "title": "Name", "since": "2026-12-02T00:00:00+00:00", "page": false}),
            json!({"id": 3, "title": "Done", "since": "2026-12-02T00:00:00+00:00", "answered_at": "2026-12-03T00:00:00+00:00"}),
        ] {
            st.list_mut(Collection::Decisions).push(doc);
        }
        st.list_mut(Collection::Todos).push(json!({"id": 4, "title": "Rotate", "since": "2026-12-02T00:00:00+00:00"}));
        st.list_mut(Collection::Messages).extend([
            json!({"id": 5, "to": "x", "kind": "fyi", "sent": "2026-12-02T00:00:00+00:00", "needs_reply": true, "summary": "owed"}),
            json!({"id": 6, "to": "x", "kind": "fyi", "sent": "2026-12-02T00:00:00+00:00", "needs_reply": true, "summary": "lost", "delivered": false}),
        ]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn waiting_block_and_line() {
    let root = Root::new();
    seed(&root);
    let o = root.podio(&["waiting"]);
    assert!(o.status.success());
    assert_eq!(
        stdout(&o),
        "**3 things need you:** 2 decisions, 1 task (the status page, under \"For you\")\n\
         - **1** (urgent) Ship it? · reply `yes` / `no`, or in your own words\n\
         - **2** Name · answer in its thread\n"
    );
    let o = root.podio(&["waiting", "--line", "--json"]);
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["count"], 3);
    assert_eq!(v["urgent"], json!([{"id": 1, "title": "Ship it?"}]));
    assert!(v["version"].as_i64().unwrap() >= 1);
    let o = root.podio(&["waiting", "--line"]);
    assert!(
        stdout(&o).starts_with("3 need you (1 urgent: Ship it?) · v"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn owed_and_undelivered() {
    let root = Root::new();
    seed(&root);
    let owed: Value = serde_json::from_str(&stdout(&root.podio(&["owed"]))).unwrap();
    let ids: Vec<&Value> = owed.as_array().unwrap().iter().map(|m| &m["id"]).collect();
    assert_eq!(ids, [&json!(5)]);
    assert!(owed[0]["waiting_hours"].is_f64());
    let lost: Value = serde_json::from_str(&stdout(&root.podio(&["undelivered"]))).unwrap();
    assert_eq!(lost[0]["id"], 6);
    assert_eq!(lost[0]["route"], Value::Null);
}

#[test]
fn inbox_peek_leaves_items_unread() {
    let root = Root::new();
    root.store()
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Inbox).push(json!({"id": 1, "from": "domain/a", "kind": "fyi", "at": "2026-12-02T00:00:00+00:00", "summary": "hi", "text": "hi"}));
            Ok(())
        })
        .unwrap();
    let o = root.podio(&["inbox", "--peek"]);
    assert_eq!(stdout(&o), "* #1 fyi domain/a -: hi\n");
    assert_eq!(
        stdout(&root.podio(&["inbox", "--peek"])),
        "* #1 fyi domain/a -: hi\n"
    );
    let o = root.podio(&["inbox", "7"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "podio: no inbox item '7'\n"
    );
}

#[test]
fn measures_a_transcript() {
    let root = Root::new();
    let t = format!(
        "{}/../../examples/conformance/transcript.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let o = root.podio(&["spend", "measure", "--session", &t]);
    assert!(o.status.success());
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["price_version"], "2026-12-09");
    assert_eq!(v["unpriced"], json!({"claude-mystery-1": 1}));
    assert_eq!(v["models"]["claude-sonnet-5-20261201"]["messages"], 1);
    assert_eq!(v["models"]["claude-sonnet-5-20261201"]["out"], 600);
}

#[test]
fn spend_report_counts_this_period() {
    let root = Root::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let when = format!("{}+00:00", {
        let secs = now - 60;
        let days = (secs / 86_400) as i64;
        let (y, m, d) = civil(days);
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
            secs % 86_400 / 3600,
            secs % 3600 / 60,
            secs % 60
        )
    });
    root.store()
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Threads).push(json!({"name": "api", "tier": "domain", "state": "moving", "added": "2026-12-01T00:00:00+00:00", "budget": 10.0, "period": "month"}));
            st.list_mut(Collection::Spend).extend([
                json!({"domain": "api", "amount": 2.5, "when": when}),
                json!({"domain": "api", "amount": 9.0, "when": "2020-01-01T00:00:00+00:00"}),
            ]);
            Ok(())
        })
        .unwrap();
    let o = root.podio(&["spend", "report"]);
    assert_eq!(
        stdout(&o),
        "[{\"domain\": \"api\", \"used\": 2.5, \"budget\": 10.0, \"period\": \"month\", \"percent\": 25}]\n"
    );
}

fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(unix)]
mod hand_off {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn engine(root: &Root) -> PathBuf {
        let path = root.0.join("engine.sh");
        std::fs::write(
            &path,
            "#!/bin/sh\necho \"scope=$PODIO_SCOPE actor=$PODIO_ACTOR args=$*\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn run(root: &Root, fallback: &std::path::Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env("PODIO_STATE_ROOT", &root.0)
            .env("PODIO_FALLBACK", fallback)
            .env("PODIO_SCOPE", "other")
            .env("PODIO_ACTOR", "central")
            .output()
            .unwrap()
    }

    #[test]
    fn leading_globals_become_variables_for_a_handed_off_command() {
        let root = Root::new();
        let out = run(
            &root,
            &engine(&root),
            &["--scope", "demo", "--as", "domain/api", "inbox"],
        );
        assert!(stdout(&out).contains("scope=demo actor=domain/api args=inbox"));
    }

    #[test]
    fn a_fallback_that_is_this_binary_is_refused() {
        let root = Root::new();
        let out = run(
            &root,
            std::path::Path::new(env!("CARGO_BIN_EXE_podio")),
            &["--scope", "demo", "inbox"],
        );
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("names this binary"));
    }
}
