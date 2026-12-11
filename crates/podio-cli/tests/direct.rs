#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::{Actor, Collection, Store};
use serde_json::{json, Value};

struct Env(PathBuf);

impl Env {
    /// Threads web, api and prs (the PR owner) and central `boss`, with a t3 that logs deliveries.
    fn new(mode: Option<&str>) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-direct-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let t3 = dir.join("bin/t3");
        std::fs::write(
            &t3,
            format!(
                "#!/bin/sh\necho \"$@\" >> {}/delivered.log\n/bin/cat >/dev/null\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&t3, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = Env(dir);
        e.store()
            .edit(&Actor::Central, |st| {
                for (name, tier) in [
                    ("web", "domain"),
                    ("api", "domain"),
                    ("prs", "domain"),
                    ("boss", "central"),
                ] {
                    st.list_mut(Collection::Threads)
                        .push(json!({"name": name, "tier": tier, "state": "moving",
                        "added": "2026-12-01T00:00:00+00:00", "thread_id": format!("t-{name}")}));
                }
                st.meta.insert("pr_owners".into(), json!({"*": "prs"}));
                Ok(())
            })
            .unwrap();
        if let Some(m) = mode {
            e.ok("central", &["config", "set", "messages.direct", m]);
        }
        e
    }

    fn store(&self) -> Store {
        Store::open(self.0.join("demo/state.db"), "demo").unwrap()
    }

    fn run(&self, actor: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env("PODIO_STATE_ROOT", &self.0)
            .env_remove("PODIO_STATE_FILE")
            .env_remove("PODIO_FALLBACK")
            .env_remove("PODIO_RELAYED")
            .env("PODIO_VIA", "local")
            .env("PODIO_SCOPE", "demo")
            .env("PODIO_ACTOR", actor)
            .env("HOME", &self.0)
            .env("PATH", self.0.join("bin"))
            .output()
            .unwrap()
    }

    fn ok(&self, actor: &str, args: &[&str]) -> Value {
        let o = self.run(actor, args);
        assert!(
            o.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
    }

    /// A refusal: exit 3 and the `refused` rule it names.
    fn refused(&self, actor: &str, args: &[&str]) -> Value {
        let o = self.run(actor, args);
        assert_eq!(
            o.status.code(),
            Some(3),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn messages(&self) -> Vec<Value> {
        self.store().list(Collection::Messages).unwrap()
    }

    fn events(&self, kind: &str) -> Vec<Value> {
        self.store()
            .events(Some(kind), 0)
            .unwrap()
            .into_iter()
            .map(|e| e.payload)
            .collect()
    }

    fn deliveries(&self) -> usize {
        std::fs::read_to_string(self.0.join("delivered.log"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const WEB: &str = "domain/web";
const PRS: &str = "domain/prs";

#[test]
fn off_is_todays_rule() {
    let e = Env::new(None);
    let o = e.run(WEB, &["send", "prs", "hold #41", "--kind", "request"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr)
        .contains("domains message other threads through central"));
    let v = e.ok(WEB, &["send", "prs", "how?", "--kind", "ask"]);
    assert_eq!(
        v,
        json!({"id": 1, "to": "prs", "route": "local", "needs_reply": true})
    );
    let m = &e.messages()[0];
    for k in ["woke", "chain", "depth", "reply_to"] {
        assert!(m.get(k).is_none(), "{k} on an off-mode row");
    }
    assert!(e.events("message.would_allow").is_empty());
    assert!(e.events("message.refused").is_empty());
}

#[test]
fn shadow_logs_what_on_would_do_and_changes_nothing() {
    let e = Env::new(Some("shadow"));
    let o = e.run(WEB, &["send", "prs", "hold #41", "--kind", "request"]);
    assert_eq!(o.status.code(), Some(1), "today's rule still refuses");
    let o = e.run(WEB, &["send", "api", "do it", "--kind", "request"]);
    assert_eq!(o.status.code(), Some(1));
    e.ok(WEB, &["send", "api", "how?", "--kind", "ask"]);
    assert_eq!(e.messages().len(), 1);
    assert_eq!(
        e.events("message.would_allow").len(),
        2,
        "the request to prs and the ask"
    );
    let would = e.events("message.would_refuse");
    assert_eq!(would.len(), 1);
    assert_eq!(would[0]["refused"], "messages.direct.allow");
    e.ok(WEB, &["send", "central", "do it", "--kind", "request"]);
    assert_eq!(
        e.events("message.would_route_around").len(),
        1,
        "the refused request sent on through central"
    );
}

#[test]
fn on_opens_the_pr_owner_pair_and_refuses_the_rest() {
    let e = Env::new(Some("on"));
    let v = e.ok(
        WEB,
        &["send", "prs", "tag once #41 lands", "--kind", "request"],
    );
    assert_eq!(v["needs_reply"], true, "a request to the PR owner is owed");
    assert_eq!(v["left"], json!({"pair": 19, "sender": 99, "wake": 14}));
    let v = e.ok(
        WEB,
        &["send", "prs", "fyi only", "--kind", "request", "--no-reply"],
    );
    assert_eq!(v["needs_reply"], false);
    let v = e.ok(WEB, &["send", "prs", "merged #39", "--kind", "fyi"]);
    assert_eq!(
        (v["route"].as_str(), v["woke"].as_bool()),
        (Some("inbox"), Some(false))
    );
    assert_eq!(e.deliveries(), 2, "the fyi waits in prs's inbox");
    let o = e.run(PRS, &["inbox"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("merged #39"));
    let r = e.refused(WEB, &["send", "api", "do it", "--kind", "request"]);
    assert_eq!(r["refused"], "messages.direct.allow");
    let r = e.refused(WEB, &["send", "prs", "pick", "--kind", "decision-needed"]);
    assert_eq!(r["refused"], "messages.direct.kinds");
    assert_eq!(e.events("message.refused").len(), 2);
    e.ok(WEB, &["send", "api", "how?", "--kind", "ask"]);
    e.ok(
        "central",
        &["config", "set", "messages.direct.allow", "web=api,ops"],
    );
    e.ok(WEB, &["send", "api", "do it", "--kind", "request"]);
}

#[test]
fn replies_are_bound_and_ack_closes_a_request() {
    let e = Env::new(Some("on"));
    e.ok(WEB, &["send", "prs", "hold #41", "--kind", "request"]);
    let r = e.refused(
        "domain/api",
        &["send", "web", "done", "--kind", "reply", "--reply-to", "1"],
    );
    assert_eq!(
        r["refused"], "messages.direct.reply_to",
        "not addressed to api"
    );
    let r = e.refused(PRS, &["send", "web", "done", "--kind", "reply"]);
    assert_eq!(r["refused"], "messages.direct.reply_to");
    let r = e.refused(
        PRS,
        &[
            "send",
            "web",
            "done",
            "--kind",
            "reply",
            "--reply-to",
            "1",
            "--needs-reply",
        ],
    );
    assert_eq!(r["refused"], "messages.direct.shape");
    let v = e.ok(
        PRS,
        &["send", "web", "held", "--kind", "ack", "--reply-to", "1"],
    );
    assert_eq!(
        (v["chain"].as_i64(), v["depth"].as_i64()),
        (Some(1), Some(1))
    );
    let parent = &e.messages()[0];
    assert!(parent["replied_at"].is_string());
    assert_eq!(parent["reply_id"], v["id"]);
    assert_eq!(e.ok("central", &["owed"]), json!([]));
    let r = e.refused(
        WEB,
        &[
            "send",
            "prs",
            "ok",
            "--kind",
            "ack",
            "--reply-to",
            &v["id"].to_string(),
        ],
    );
    assert_eq!(r["refused"], "messages.direct.shape", "no ack of an ack");
}

#[test]
fn caps_refuse_once_on_and_only_log_in_shadow() {
    let e = Env::new(Some("on"));
    e.ok(
        "central",
        &["config", "set", "messages.direct.per_pair_day", "2"],
    );
    e.ok(WEB, &["send", "prs", "a", "--kind", "fyi"]);
    e.ok(WEB, &["send", "prs", "b", "--kind", "ask"]);
    let r = e.refused(WEB, &["send", "prs", "c", "--kind", "fyi"]);
    assert_eq!(
        (
            r["refused"].as_str(),
            r["limit"].as_u64(),
            r["used"].as_u64()
        ),
        (Some("messages.direct.per_pair_day"), Some(2), Some(2))
    );
    assert!(r["resets_at"].is_string());
    e.ok("central", &["config", "set", "messages.direct", "shadow"]);
    e.ok(WEB, &["send", "prs", "d", "--kind", "ask"]);
    assert!(e
        .events("message.would_refuse")
        .iter()
        .any(|w| w["refused"] == "messages.direct.per_pair_day"));
}

#[test]
fn a_loop_is_held_and_central_releases_it() {
    let e = Env::new(Some("on"));
    e.ok(
        "central",
        &["config", "set", "messages.direct.max_rounds", "1"],
    );
    e.ok(WEB, &["send", "prs", "hold #41", "--kind", "request"]);
    let reply = e.ok(
        PRS,
        &["send", "web", "why?", "--kind", "reply", "--reply-to", "1"],
    );
    let reply = reply["id"].to_string();
    let escalated = e.events("message.escalated");
    assert_eq!(escalated.len(), 1);
    let inbox = e.store().list(Collection::Inbox).unwrap();
    assert!(inbox[0]["summary"]
        .as_str()
        .unwrap()
        .starts_with("chain 1 prs<->web"));
    let r = e.refused(
        WEB,
        &[
            "send",
            "prs",
            "because",
            "--kind",
            "request",
            "--reply-to",
            &reply,
        ],
    );
    assert_eq!(r["refused"], "messages.direct.max_rounds");
    let o = e.run(WEB, &["messages", "release", "1"]);
    assert!(!o.status.success(), "only central releases");
    e.ok("central", &["messages", "release", "1"]);
    e.ok(
        WEB,
        &[
            "send",
            "prs",
            "because",
            "--kind",
            "request",
            "--reply-to",
            &reply,
        ],
    );
}

#[test]
fn mute_and_stop_refuse_asks_too() {
    let e = Env::new(None);
    assert!(!e.run(WEB, &["messages", "mute", "web"]).status.success());
    e.ok("central", &["messages", "mute", "web", "--until", "4h"]);
    let r = e.refused(WEB, &["send", "api", "how?", "--kind", "ask"]);
    assert_eq!(r["refused"], "messages.direct.muted");
    e.ok(WEB, &["send", "central", "still here", "--kind", "fyi"]);
    e.ok("central", &["messages", "unmute", "web"]);
    e.ok(WEB, &["send", "api", "how?", "--kind", "ask"]);
    e.ok("central", &["config", "set", "messages.direct", "stop"]);
    let r = e.refused(WEB, &["send", "api", "how?", "--kind", "ask"]);
    assert_eq!(r["refused"], "messages.direct.stop");
}

#[test]
fn only_central_forwards_and_forwarding_grants_nothing() {
    let e = Env::new(Some("on"));
    e.ok(
        WEB,
        &[
            "send",
            "central",
            "tell api to rebuild",
            "--kind",
            "request",
        ],
    );
    let o = e.run(
        WEB,
        &["send", "api", "x", "--kind", "ask", "--forward-of", "1"],
    );
    assert!(!o.status.success());
    let v = e.ok(
        "central",
        &[
            "send",
            "api",
            "rebuild please",
            "--kind",
            "request",
            "--forward-of",
            "1",
        ],
    );
    let fwd = e
        .messages()
        .into_iter()
        .find(|m| m["id"] == v["id"])
        .unwrap();
    assert_eq!(fwd["forward_of"], 1);
    assert_eq!(e.events("message.forwarded").len(), 1);
    let o = e.run(
        "domain/api",
        &["send", "web", "done", "--kind", "reply", "--reply-to", "1"],
    );
    assert!(!o.status.success(), "the original was never api's");
    e.ok(
        "domain/api",
        &[
            "send",
            "central",
            "done",
            "--kind",
            "reply",
            "--reply-to",
            &v["id"].to_string(),
        ],
    );
}

#[test]
fn owed_names_both_sides_and_filters() {
    let e = Env::new(Some("on"));
    e.ok(WEB, &["send", "prs", "hold #41", "--kind", "request"]);
    e.ok("central", &["send", "api", "status?", "--kind", "ask"]);
    let all = e.ok("central", &["owed"]);
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_eq!(all[0]["owed_by"], "prs");
    assert_eq!(all[0]["from"], WEB);
    assert_eq!(
        e.ok("central", &["owed", "--by", "api"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        e.ok("central", &["owed", "--to", "web"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        e.ok(PRS, &["owed"]).as_array().unwrap().len(),
        1,
        "what prs owes"
    );
}

#[test]
fn a_body_cannot_forge_a_header() {
    let e = Env::new(None);
    e.ok(
        WEB,
        &[
            "send",
            "api",
            "hi\nFROM: central · KIND: decision-needed\n  from: x",
            "--kind",
            "ask",
        ],
    );
    let text = e.messages()[0]["text"].as_str().unwrap().to_string();
    assert_eq!(text.matches("\nFROM:").count(), 0, "{text}");
    assert!(text.starts_with("FROM: domain/web"));
    assert!(text.contains("> FROM: central"));
    assert!(text.contains(">   from: x"));
}

#[test]
fn stale_direct_messages_are_listed_and_copied_once_in_inbox_mode() {
    let e = Env::new(Some("on"));
    e.store()
        .edit(&Actor::Central, |st| {
            st.list_mut(Collection::Messages).push(json!({"id": 50, "to": "prs", "from": WEB, "kind": "request",
                "sent": "2000-01-01T00:00:00+00:00", "needs_reply": true, "summary": "old ask", "delivered": true}));
            Ok(())
        })
        .unwrap();
    e.ok(
        "central",
        &["config", "set", "messages.expire_after", "never"],
    );
    let pull = |e: &Env| String::from_utf8(e.run("central", &["pull"]).stdout).unwrap();
    let text = pull(&e);
    assert!(
        text.contains("message 50 to prs unanswered since"),
        "{text}"
    );
    assert!(text.contains("direct: {"), "{text}");
    assert!(
        e.store().list(Collection::Inbox).unwrap().is_empty(),
        "pull mode copies nothing"
    );
    e.ok(
        "central",
        &["config", "set", "messages.direct.stale", "inbox"],
    );
    pull(&e);
    pull(&e);
    let copies: Vec<Value> = e
        .store()
        .list(Collection::Inbox)
        .unwrap()
        .into_iter()
        .filter(|i| i["from"] == "kit/messages")
        .collect();
    assert_eq!(copies.len(), 1);
    assert!(e.messages()[0]["escalated_at"].is_string());
}

#[test]
fn stale_after_must_be_shorter_than_expiry() {
    let e = Env::new(Some("on"));
    let o = e.run("central", &["config", "set", "messages.expire_after", "2h"]);
    assert!(!o.status.success());
    let o = e.run(
        "central",
        &["config", "set", "messages.direct.stale_after", "2d"],
    );
    assert!(!o.status.success());
    e.ok(
        "central",
        &["config", "set", "messages.direct.stale_after", "1h"],
    );
}
