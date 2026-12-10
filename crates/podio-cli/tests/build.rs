#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::{Actor, Collection, Store};
use serde_json::{json, Value};

struct Root(PathBuf);

impl Root {
    fn new() -> Root {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-build-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        Root(dir)
    }

    fn store(&self) -> Store {
        Store::open(self.0.join("demo/state.db"), "demo").unwrap()
    }

    fn podio(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env("HOME", self.0.join("home"))
            .env("PATH", self.0.join("no-tools"))
            .env("PODIO_STATE_ROOT", &self.0)
            .env("PODIO_VIA", "local")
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

fn json_of(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)))
}

fn seed(root: &Root) {
    root.store()
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Threads).extend([
                json!({"name": "central", "tier": "central", "state": "moving", "added": podio_state::now()}),
                json!({"name": "api", "tier": "domain", "state": "blocked", "next": "ship", "added": podio_state::now()}),
                json!({"name": "steward/api-2", "tier": "legacy", "state": "moving", "added": podio_state::now()}),
            ]);
            st.list_mut(Collection::Decisions).push(
                json!({"id": 1, "title": "Ship it?", "since": podio_state::now(), "urgent": true, "page": false}),
            );
            st.list_mut(Collection::Prs).push(json!({"url": "https://github.com/o/r/pull/3", "repo": "o/r", "number": 3, "domain": "api", "class": "routine", "added": podio_state::now()}));
            Ok(())
        })
        .unwrap();
}

#[test]
fn build_writes_the_status_page_from_state() {
    let root = Root::new();
    seed(&root);
    let o = root.podio(&["build", "--local", "--no-hosts"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v = json_of(&o);
    assert_eq!(v["headline"], "Urgent: Ship it?");
    assert_eq!(v["needs_you"], 1);
    assert_eq!(v["since_last_build"], json!([]));
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(root.0.join("demo/status.json")).unwrap())
            .unwrap();
    assert_eq!(doc["scope"], "demo");
    assert_eq!(doc["needs_you"][0]["page"], false, "page: false is kept");
    assert_eq!(doc["domains"][0]["name"], "api");
    assert_eq!(doc["domains"][0]["prs"][0]["uncovered"], true);
    assert!(doc.get("bypass").is_none(), "an empty list is dropped");
    let printed = root.podio(&["build", "--local", "--no-hosts", "--print"]);
    assert_eq!(json_of(&printed)["headline"], "Urgent: Ship it?");
}

#[test]
fn answers_since_the_last_build_are_reported_once() {
    let root = Root::new();
    seed(&root);
    assert!(root
        .podio(&["build", "--local", "--no-hosts"])
        .status
        .success());
    root.store()
        .edit(&Actor::Central, |st| {
            let d = &mut st.list_mut(Collection::Decisions)[0];
            d["answered_at"] = json!(podio_state::now());
            d["answer"] = json!("yes");
            d["via"] = json!("chat");
            Ok(())
        })
        .unwrap();
    let first = json_of(&root.podio(&["build", "--local", "--no-hosts"]));
    assert_eq!(
        first["since_last_build"],
        json!([{"decision": 1, "title": "Ship it?", "via": "chat", "answer": "yes"}])
    );
    let again = json_of(&root.podio(&["build", "--local", "--no-hosts"]));
    assert_eq!(again["since_last_build"], json!([]));
}

#[test]
fn a_pull_with_nothing_new_exits_3_and_goes_idle_under_hourly_until_idle() {
    let root = Root::new();
    seed(&root);
    root.store()
        .edit(&Actor::Central, |st| {
            st.meta
                .insert("central_pull".into(), json!("hourly-until-idle"));
            st.list_mut(Collection::Threads)[1]["next"] = json!("ship");
            Ok(())
        })
        .unwrap();
    let first = root.podio(&["pull"]);
    let text = String::from_utf8(first.stdout).unwrap();
    assert!(
        text.starts_with("pull demo: Urgent: Ship it? (previous pull never)\n"),
        "{text}"
    );
    let o = root.podio(&["pull"]);
    let text = String::from_utf8(o.stdout.clone()).unwrap();
    assert_eq!(o.status.code(), Some(3), "{text}");
    assert!(
        text.ends_with("nothing new since the last pull\n"),
        "{text}"
    );
    assert!(text.contains("so pause the schedule"), "{text}");
    let status = json_of(&root.podio(&["pull", "--status"]));
    assert_eq!(status["idle"], true);
    let resumed = root.podio(&["pull", "--resume"]);
    assert_eq!(resumed.status.code(), Some(0));
    assert_eq!(json_of(&root.podio(&["pull", "--status"]))["idle"], false);
}

#[test]
fn retire_stewards_marks_them_done() {
    let root = Root::new();
    seed(&root);
    let dry = json_of(&root.podio(&["thread", "retire-stewards", "--dry-run"]));
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["retired"][0]["name"], "steward/api-2");
    assert_eq!(dry["retired"][0]["domain"], "api");
    let done = json_of(&root.podio(&["thread", "retire-stewards"]));
    assert_eq!(done["told"], json!([]), "no PRs to hand back");
    let st = root.store().read().unwrap();
    let t = st
        .list(Collection::Threads)
        .iter()
        .find(|t| t["name"] == "steward/api-2")
        .unwrap();
    assert_eq!(t["state"], "done");
    assert_eq!(
        t["note"],
        "steward retired (decision 2140): PRs are back with api"
    );
}
