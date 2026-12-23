#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::{Actor, Store};
use serde_json::{json, Value};

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-notify-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["home", "state", "files"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let e = Env { dir };
        e.ok("central", &["note", "start"]);
        e
    }

    fn run(&self, actor: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env_clear()
            .env("HOME", self.dir.join("home"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_ACTOR", actor)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, actor: &str, args: &[&str]) -> Value {
        let o = self.run(actor, args);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
    }

    fn refused(&self, actor: &str, args: &[&str], code: i32) -> (Value, String) {
        let o = self.run(actor, args);
        assert_eq!(o.status.code(), Some(code), "{args:?}");
        (
            serde_json::from_slice(&o.stdout).unwrap_or(Value::Null),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    fn pull(&self) -> Vec<Value> {
        let o = self.run("central", &["pull"]);
        assert!(
            matches!(o.status.code(), Some(0 | 3)),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        let line = text
            .lines()
            .find_map(|l| l.strip_prefix("notify: "))
            .unwrap_or_else(|| panic!("no notify line in {text}"));
        serde_json::from_str::<Value>(line)
            .unwrap()
            .as_array()
            .unwrap()
            .clone()
    }

    fn emitted(&self) -> Vec<podio_state::Event> {
        Store::open(self.dir.join("state/t/state.db"), "t")
            .unwrap()
            .events(Some("notify.emitted"), 0)
            .unwrap()
    }

    fn meta(&self, key: &str, value: Value) {
        let mut store = Store::open(self.dir.join("state/t/state.db"), "t").unwrap();
        store
            .edit(&Actor::Central, |st| {
                st.meta.insert(key.into(), value);
                Ok(())
            })
            .unwrap();
    }

    fn file(&self, name: &str, text: &str) -> String {
        let p = self.dir.join("files").join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p.display().to_string()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn messages(entries: &[Value]) -> Vec<&str> {
    entries
        .iter()
        .map(|e| e["message"].as_str().unwrap())
        .collect()
}

#[test]
fn the_first_run_seeds_and_notifies_nothing_then_each_item_once() {
    let e = Env::new();
    e.ok(
        "central",
        &[
            "decision",
            "add",
            "--title",
            "Old one",
            "--what",
            "w",
            "--why",
            "y",
            "--recommend",
            "r",
            "--reply",
            "yes",
            "--urgent",
        ],
    );
    assert_eq!(e.pull(), Vec::<Value>::new());
    assert_eq!(e.pull(), Vec::<Value>::new());

    e.ok(
        "central",
        &[
            "decision",
            "add",
            "--title",
            "Ship it?",
            "--what",
            "w",
            "--why",
            "y",
            "--recommend",
            "r",
            "--reply",
            "yes",
            "--urgent",
        ],
    );
    let got = e.pull();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["urgency"], "urgent");
    assert_eq!(got[0]["title"], "Urgent: Needs you");
    assert_eq!(got[0]["message"], "Ship it?");
    assert_eq!(got[0]["key"], "d:2");
    assert_eq!(got[0]["skill"], Value::Null);
    assert_eq!(e.pull(), Vec::<Value>::new());
}

#[test]
fn the_level_filters_and_a_filtered_item_is_not_announced_later() {
    let e = Env::new();
    e.ok("central", &["config", "notify.level=urgent"]);
    e.ok("central", &["config", "notify.skill=pusher"]);
    e.pull();
    e.ok(
        "central",
        &[
            "decision",
            "add",
            "--title",
            "Calm one",
            "--what",
            "w",
            "--why",
            "y",
            "--recommend",
            "r",
            "--reply",
            "yes",
        ],
    );
    assert_eq!(e.pull(), Vec::<Value>::new(), "urgent level skips normal");
    e.ok("central", &["config", "notify.level=default"]);
    assert_eq!(e.pull(), Vec::<Value>::new(), "already seen");

    e.ok("central", &["todo", "add", "Do the thing"]);
    let got = e.pull();
    assert_eq!(messages(&got), ["Do the thing"]);
    assert_eq!(got[0]["urgency"], "normal");
    assert_eq!(got[0]["title"], "For you");
    assert_eq!(got[0]["key"], "t:2");
    assert_eq!(got[0]["skill"], "pusher");

    e.ok("central", &["config", "notify.level=never"]);
    e.ok(
        "central",
        &[
            "decision",
            "add",
            "--title",
            "Loud",
            "--what",
            "w",
            "--why",
            "y",
            "--recommend",
            "r",
            "--reply",
            "yes",
            "--urgent",
        ],
    );
    assert_eq!(e.pull(), Vec::<Value>::new());
    e.ok("central", &["config", "notify.level=default"]);
    assert_eq!(e.pull(), Vec::<Value>::new(), "marked while never");
}

#[test]
fn an_urgent_todo_notifies_at_the_urgent_level() {
    let e = Env::new();
    e.ok("central", &["config", "notify.level=urgent"]);
    e.pull();
    e.ok("central", &["todo", "add", "Plain"]);
    e.ok("central", &["todo", "add", "Sign now", "--urgent"]);
    let got = e.pull();
    assert_eq!(messages(&got), ["Sign now"]);
    assert_eq!(got[0]["title"], "Urgent: For you");
    assert_eq!(got[0]["key"], "t:2");
}

#[test]
fn more_than_three_new_items_make_one_summary() {
    let e = Env::new();
    e.ok("central", &["config", "notify.level=default"]);
    e.pull();
    for t in ["a", "b", "c"] {
        e.ok("central", &["todo", "add", t]);
    }
    assert_eq!(e.pull().len(), 3);
    for t in ["d", "e", "f", "g"] {
        e.ok("central", &["todo", "add", t]);
    }
    let got = e.pull();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["message"], "4 new items need you");
    assert_eq!(got[0]["urgency"], "normal");
    assert_eq!(got[0]["key"], Value::Null);
}

#[test]
fn the_legacy_notify_meta_key_is_the_level() {
    let e = Env::new();
    e.meta("notify", json!("never"));
    e.pull();
    let got = e.ok("central", &["config", "get", "notify.level"]);
    assert_eq!(got["value"], "never", "{got}");
    e.ok(
        "central",
        &[
            "decision",
            "add",
            "--title",
            "Loud",
            "--what",
            "w",
            "--why",
            "y",
            "--recommend",
            "r",
            "--reply",
            "yes",
            "--urgent",
        ],
    );
    assert_eq!(e.pull(), Vec::<Value>::new());

    e.meta("notify", json!("default"));
    e.meta("pushed", json!(["d:1"]));
    e.ok("central", &["todo", "add", "Plain"]);
    assert_eq!(messages(&e.pull()), ["Plain"]);

    e.ok("central", &["config", "notify.level=urgent"]);
    let got = e.ok("central", &["config", "get", "notify.level"]);
    assert_eq!(got["value"], "urgent", "{got}");
}

#[test]
fn the_notify_command_applies_the_level() {
    let e = Env::new();
    e.ok("central", &["config", "notify.level=urgent"]);
    e.ok("central", &["config", "notify.skill=pusher"]);
    let sent = e.ok("central", &["notify", "--title", "Done", "all clear"]);
    assert_eq!(sent["sent"], false, "{sent}");
    assert!(sent["reason"].as_str().unwrap().contains("urgent"));

    let sent = e.ok(
        "central",
        &[
            "notify",
            "--title",
            "Stuck",
            "--urgent",
            "--link",
            "http://x/y",
            "blocked",
        ],
    );
    assert_eq!(
        sent["notify"],
        json!({"skill": "pusher", "urgency": "urgent", "title": "Urgent: Stuck",
               "message": "blocked", "link": "http://x/y", "key": null})
    );

    e.ok("central", &["config", "notify.level=never"]);
    let sent = e.ok("central", &["notify", "--title", "T", "--urgent", "m"]);
    assert_eq!(sent["sent"], false);
    assert!(sent["reason"].as_str().unwrap().contains("never"));

    e.ok("central", &["config", "notify.level=default"]);
    let sent = e.ok("central", &["notify", "--title", "T", "m"]);
    assert_eq!(sent["notify"]["urgency"], "normal", "{sent}");
}

#[test]
fn a_domain_may_not_notify() {
    let e = Env::new();
    let (_, err) = e.refused("domain/api", &["notify", "--title", "T", "m"], 1);
    assert!(err.contains("only central notifies"), "{err}");
}

#[test]
fn a_pull_records_exactly_the_entries_it_printed() {
    let e = Env::new();
    e.ok("central", &["config", "notify.level=urgent"]);
    e.ok("central", &["config", "notify.skill=ntfy-sender"]);
    e.ok("central", &["todo", "add", "Seeded"]);
    assert!(e.pull().is_empty());
    assert!(e.emitted().is_empty(), "the seeding pull sent nothing");

    e.ok("central", &["todo", "add", "Plain"]);
    assert!(e.pull().is_empty(), "urgent level filters a plain todo");
    assert!(e.emitted().is_empty(), "a filtered item is not recorded");

    e.ok("central", &["todo", "add", "Sign now", "--urgent"]);
    let printed = e.pull();
    assert_eq!(messages(&printed), ["Sign now"]);
    let got = e.emitted();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        got[0].payload,
        json!({"key": "t:3", "urgency": "urgent", "title": "Urgent: For you", "message": "Sign now"})
    );
    assert_eq!(got[0].key.as_deref(), Some("t:3"));
    assert!(!got[0].ts.is_empty());
    assert!(!format!("{:?}", got[0]).contains("ntfy"), "{got:?}");
}

#[test]
fn a_summary_entry_is_recorded_once_without_a_key() {
    let e = Env::new();
    e.ok("central", &["config", "notify.level=default"]);
    e.pull();
    for t in ["a", "b", "c", "d"] {
        e.ok("central", &["todo", "add", t]);
    }
    assert_eq!(e.pull().len(), 1);
    let got = e.emitted();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].payload["message"], "4 new items need you");
    assert_eq!(got[0].key, None);
}

#[test]
fn the_policy_shows_the_level() {
    let e = Env::new();
    e.ok("central", &["config", "notify.level=default"]);
    let built = e.ok("central", &["build", "--print", "--no-hosts"]);
    assert_eq!(built["policy"]["notify"], "default", "{built}");
}

#[test]
fn publish_infers_the_type_and_picks_the_skill() {
    let e = Env::new();
    let page = e.file("report.html", "<p>hi</p>");
    let site = e.file("site/index.html", "<p>hi</p>");
    let site_dir = PathBuf::from(&site).parent().unwrap().display().to_string();
    let data = e.file("data.csv", "a,b");

    let (refused, _) = e.refused("central", &["publish", &page], 3);
    assert_eq!(refused["published"], false);
    assert!(refused["reason"]
        .as_str()
        .unwrap()
        .contains("no publish skill is set: podio config publish.skill=<skill>"));

    e.ok("central", &["config", "publish.skill=host"]);
    let got = e.ok("central", &["publish", &page]);
    assert_eq!(got["publish"]["type"], "page");
    assert_eq!(got["publish"]["skill"], "host");
    assert_eq!(
        got["publish"]["path"],
        fs::canonicalize(&page).unwrap().display().to_string()
    );
    assert_eq!(
        e.ok("central", &["publish", &site_dir])["publish"]["type"],
        "page"
    );
    assert_eq!(
        e.ok("central", &["publish", &data])["publish"]["type"],
        "file"
    );
    assert_eq!(
        e.ok("central", &["publish", &page, "--type", "file"])["publish"]["type"],
        "file"
    );

    e.ok("central", &["config", "publish.types.page.skill=pages"]);
    assert_eq!(
        e.ok("central", &["publish", &page])["publish"]["skill"],
        "pages"
    );
    assert_eq!(
        e.ok("central", &["publish", &data])["publish"]["skill"],
        "host"
    );
}

#[test]
fn publish_carries_expiry_and_visibility() {
    let e = Env::new();
    let page = e.file("a.html", "<p>x</p>");
    e.ok("central", &["config", "publish.skill=host"]);
    let got = e.ok("central", &["publish", &page]);
    assert_eq!(got["publish"]["expires"], "7d");
    assert_eq!(got["publish"]["visibility"], "private");

    let got = e.ok("central", &["publish", &page, "--expires", "30m"]);
    assert_eq!(got["publish"]["expires"], "30m");
    let got = e.ok("central", &["publish", &page, "--visibility", "public"]);
    assert_eq!(got["publish"]["visibility"], "public");
    assert_eq!(got["publish"]["expires"], "24h");
    let got = e.ok(
        "central",
        &[
            "publish",
            &page,
            "--visibility",
            "public",
            "--expires",
            "7d",
        ],
    );
    assert_eq!(got["publish"]["expires"], "7d");

    e.ok("central", &["config", "publish.expires=2d"]);
    e.ok("central", &["config", "publish.public_expires=1h"]);
    let got = e.ok("central", &["publish", &page]);
    assert_eq!(got["publish"]["expires"], "2d");
    let got = e.ok("central", &["publish", &page, "--visibility", "public"]);
    assert_eq!(got["publish"]["expires"], "1h");
    e.ok("central", &["config", "publish.visibility=public"]);
    let got = e.ok("central", &["publish", &page]);
    assert_eq!(got["publish"]["visibility"], "public");
    assert_eq!(got["publish"]["expires"], "1h");
    let got = e.ok("central", &["publish", &page, "--visibility", "private"]);
    assert_eq!(got["publish"]["expires"], "2d");
}

#[test]
fn publish_refuses_bad_durations_and_visibility() {
    let e = Env::new();
    let page = e.file("a.html", "<p>x</p>");
    e.ok("central", &["config", "publish.skill=host"]);
    for bad in ["soon", "0d", "-1h", "10", "10s", "1w", "1.5h", "d", ""] {
        let (r, _) = e.refused(
            "central",
            &["publish", &page, &format!("--expires={bad}")],
            3,
        );
        assert_eq!(r["published"], false, "{bad}");
        assert!(r["reason"].as_str().unwrap().contains("duration"), "{bad}");
    }
    let (_, err) = e.refused("central", &["publish", &page, "--visibility", "world"], 2);
    assert!(err.contains("world"), "{err}");
}

#[test]
fn publish_refuses_unknown_types_and_missing_paths() {
    let e = Env::new();
    let data = e.file("data.csv", "a");
    e.ok("central", &["config", "publish.skill=host"]);

    let (r, _) = e.refused("central", &["publish", &data, "--type", "deck"], 3);
    assert!(r["reason"]
        .as_str()
        .unwrap()
        .contains("unknown publish type deck"));
    e.ok("central", &["config", "publish.types.deck.skill=slides"]);
    let got = e.ok("central", &["publish", &data, "--type", "deck"]);
    assert_eq!(got["publish"]["skill"], "slides");
    assert_eq!(got["publish"]["type"], "deck");

    let (r, _) = e.refused("central", &["publish", "/nonexistent/x.html"], 3);
    assert!(r["reason"].as_str().unwrap().contains("doesn't exist"));
}

#[test]
fn the_new_keys_are_listed_and_validated() {
    let e = Env::new();
    let all = e.ok("central", &["config", "--defaults"]);
    let keys = all["keys"].as_array().unwrap();
    for k in [
        "notify.skill",
        "notify.level",
        "publish.skill",
        "publish.types.<type>.skill",
    ] {
        assert!(keys.iter().any(|x| x["key"] == k), "{k} missing");
    }
    let level = keys.iter().find(|x| x["key"] == "notify.level").unwrap();
    assert_eq!(
        level["default"], "default",
        "every new item, unless the scope asks for less"
    );
    let o = e.run("central", &["config", "notify.level=loud"]);
    assert!(!o.status.success());
}

#[test]
fn silence_is_reported_until_a_notification_goes_out() {
    let e = Env::new();
    e.ok("central", &["config", "notify.level=urgent"]);
    e.ok("central", &["config", "notify.skill=pusher"]);
    e.pull();
    for t in ["a", "b", "c", "d", "e"] {
        e.ok("central", &["todo", "add", t]);
    }
    e.pull();
    let said = || {
        let doctor = e.run("central", &["doctor"]);
        let build = e.ok("central", &["build", "--print", "--no-hosts"]);
        let want = "5 items for you in 3 days and no notification: notify.level is urgent";
        let doctor = String::from_utf8_lossy(&doctor.stdout).contains(want);
        assert_eq!(build.to_string().contains(want), doctor, "{build}");
        doctor
    };
    let backdate = |days: &str| {
        rusqlite::Connection::open(e.dir.join("state/t/state.db"))
            .unwrap()
            .execute(
                "UPDATE events SET ts = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?1) WHERE kind = 'todo.add'",
                [days],
            )
            .unwrap();
    };
    assert!(!said(), "they only just arrived");
    backdate("-4 days");
    assert!(!said(), "too long ago");
    backdate("-2 days");
    assert!(said());

    let done = |at: Option<String>| {
        let mut store = Store::open(e.dir.join("state/t/state.db"), "t").unwrap();
        store
            .edit(&Actor::Central, |st| {
                let todo = st.list_mut(podio_state::Collection::Todos)[0]
                    .as_object_mut()
                    .unwrap();
                match at {
                    Some(at) => todo.insert("done_at".into(), json!(at)),
                    None => todo.remove("done_at"),
                };
                Ok(())
            })
            .unwrap();
    };
    done(Some(arrived(&e)));
    assert!(!said(), "one was done as it arrived");
    done(None);
    assert!(said());

    e.ok("central", &["todo", "add", "Sign now", "--urgent"]);
    assert_eq!(e.pull().len(), 1);
    assert!(!said(), "one went out");
}

fn arrived(e: &Env) -> String {
    Store::open(e.dir.join("state/t/state.db"), "t")
        .unwrap()
        .events(Some("todo.add"), 0)
        .unwrap()[0]
        .ts
        .clone()
}

#[test]
fn doctor_notes_unset_skills() {
    let e = Env::new();
    let o = e.run("central", &["doctor"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("notify.skill isn't set in t"), "{text}");
    assert!(text.contains("publish.skill isn't set in t"), "{text}");
}
