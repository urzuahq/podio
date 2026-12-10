//! `podio task records` against fixture stores: counts, paid totals, refusal tallies, filters and
//! an empty store.

#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use podio_state::{Actor, Collection, Store};
use serde_json::{json, Value};

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let dir =
            std::env::temp_dir().join(format!("podio-task-records-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Fixture { dir }
    }

    fn store(&self) -> Store {
        let path = self.dir.join("state").join("t").join("state.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        Store::open(path, "t").unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(["task", "records"])
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.dir.join("home"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_SCOPE", "t")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn records(&self, args: &[&str]) -> Value {
        let o = self.run(args);
        assert!(
            o.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(o.stderr.is_empty(), "stderr: {:?}", o.stderr);
        serde_json::from_slice(&o.stdout).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(Path::new(&self.dir));
    }
}

fn candidate(worker: &str, winner: bool) -> Value {
    json!({"submission": format!("s-{worker}"), "worker": worker, "repo": "o/r", "pr": "https://github.com/o/r/pull/1",
        "head": "9c1f2e3d4b5a69788796a5b4c3d2e1f0a9b8c7d6", "repo_matches": true, "winner": winner})
}

fn task(id: &str, strategy: &str, at: &str, state: &str, market: Value, extra: Value) -> Value {
    let mut r = json!({
        "id": id, "attempt": 1, "domain": "d", "executor": strategy, "state": state,
        "repo": "o/r", "market": market, "dispatched_at": at, "updated": at,
    });
    for (k, v) in extra.as_object().unwrap() {
        r[k] = v.clone();
    }
    r
}

fn seeded(name: &str) -> Fixture {
    let f = Fixture::new(name);
    let mut st = f.store();
    let rows = [
        task(
            "t-a",
            "market",
            "2026-12-01T00:00:00+00:00",
            "running",
            json!({"state": "accepted", "reward": "5000000", "checked": "2026-12-01T02:00:00+00:00"}),
            json!({"candidates": [candidate("0xAA", true), candidate("0xBB", false)],
                "reviewer": "rv1", "payout_ref": "0xpay"}),
        ),
        task(
            "t-b",
            "market",
            "2026-12-02T00:00:00+00:00",
            "failed",
            json!({"state": "expired"}),
            json!({"candidates": [candidate("0xBB", false)]}),
        ),
        task(
            "t-c",
            "market",
            "2026-12-03T00:00:00+00:00",
            "cancelled",
            json!({"state": "cancelled"}),
            json!({}),
        ),
        task(
            "t-d",
            "bazaar",
            "2026-12-04T00:00:00+00:00",
            "collected",
            json!({"state": "submitted"}),
            json!({"candidates": [candidate("0xaa", false)], "reviewer": "rv2"}),
        ),
        task(
            "t-e",
            "market",
            "2026-12-05T00:00:00+00:00",
            "collected",
            json!({"state": "submitted"}),
            json!({"candidates": [candidate("0xBB", true)], "reviewer": "rv1"}),
        ),
        task(
            "t-old",
            "market",
            "2026-11-01T00:00:00+00:00",
            "running",
            json!({"state": "accepted", "reward": "1000000", "checked": "2026-11-01T01:00:00+00:00"}),
            json!({"candidates": [candidate("0xAA", true)], "reviewer": "rv1", "payout_ref": "0xold"}),
        ),
    ];
    for row in rows {
        st.put(&Actor::Central, Collection::Tasks, row).unwrap();
    }
    for (id, reason) in [
        ("t-d", "reviewer_below_floor"),
        ("t-e", "payout_mismatch"),
        ("t-e", "head_moved"),
    ] {
        st.append_event(
            &Actor::Central,
            "task.refused",
            Some(id),
            &json!({"reason": reason}),
        )
        .unwrap();
    }
    f
}

#[test]
fn counts_paid_totals_and_refusals_per_strategy() {
    let f = seeded("strategy");
    let r = f.records(&[]);
    assert_eq!(r["ok"], true);
    assert_eq!(r["scope"], "t");
    assert_eq!(r["attempts"], 6);
    let m = &r["strategies"]["market"];
    assert_eq!(m["dispatched"], 5);
    assert_eq!(m["submitted"], 4);
    assert_eq!(m["accepted"], 2);
    assert_eq!(m["expired"], 1);
    assert_eq!(m["cancelled"], 1);
    assert_eq!(m["paid"], json!({"tasks": 2, "reward_units": "6000000"}));
    assert_eq!(
        m["refused"],
        json!({"total": 2, "by_reason": {"head_moved": 1, "payout_mismatch": 1}})
    );
    assert!(m["median_secs_to_accepted"].is_number());
    assert!(m["last_seen"].is_string());
    let b = &r["strategies"]["bazaar"];
    assert_eq!(b["dispatched"], 1);
    assert_eq!(b["submitted"], 1);
    assert_eq!(b["accepted"], 0);
    assert_eq!(b["paid"], json!({"tasks": 0, "reward_units": "0"}));
    assert_eq!(
        b["refused"],
        json!({"total": 1, "by_reason": {"reviewer_below_floor": 1}})
    );
    assert!(b["median_secs_to_accepted"].is_null());
}

#[test]
fn workers_are_credited_only_for_what_they_won() {
    let r = seeded("workers").records(&[]);
    let aa = &r["workers"]["0xaa"];
    assert_eq!(aa["dispatched"], 3);
    assert_eq!(aa["submitted"], 3);
    assert_eq!(aa["accepted"], 2);
    assert_eq!(aa["paid"], json!({"tasks": 2, "reward_units": "6000000"}));
    assert_eq!(
        aa["refused"]["by_reason"],
        json!({"reviewer_below_floor": 1})
    );
    let bb = &r["workers"]["0xbb"];
    assert_eq!(bb["dispatched"], 3);
    assert_eq!(bb["accepted"], 0);
    assert_eq!(bb["expired"], 1);
    assert_eq!(bb["paid"]["tasks"], 0);
    assert_eq!(bb["refused"]["total"], 2);
}

#[test]
fn reviewers_carry_their_tasks_outcomes_and_refusals() {
    let r = seeded("reviewers").records(&[]);
    let rv1 = &r["reviewers"]["rv1"];
    assert_eq!(rv1["dispatched"], 3);
    assert_eq!(rv1["accepted"], 2);
    assert_eq!(rv1["paid"], json!({"tasks": 2, "reward_units": "6000000"}));
    assert_eq!(rv1["refused"]["total"], 2);
    let rv2 = &r["reviewers"]["rv2"];
    assert_eq!(rv2["dispatched"], 1);
    assert_eq!(
        rv2["refused"]["by_reason"],
        json!({"reviewer_below_floor": 1})
    );
}

#[test]
fn filters_narrow_the_attempts_every_group_is_counted_from() {
    let f = seeded("filters");
    let by_strategy = f.records(&["--strategy", "bazaar"]);
    assert_eq!(by_strategy["attempts"], 1);
    assert_eq!(by_strategy["filter"]["strategy"], "bazaar");
    assert_eq!(by_strategy["strategies"].as_object().unwrap().len(), 1);
    assert_eq!(by_strategy["workers"].as_object().unwrap().len(), 1);
    assert_eq!(by_strategy["reviewers"].as_object().unwrap().len(), 1);

    let by_worker = f.records(&["--worker", "0xAA"]);
    assert_eq!(by_worker["attempts"], 3);
    assert_eq!(by_worker["workers"].as_object().unwrap().len(), 1);
    assert_eq!(by_worker["strategies"]["market"]["dispatched"], 2);
    assert_eq!(by_worker["strategies"]["bazaar"]["dispatched"], 1);

    let by_date = f.records(&["--since", "2026-11-15"]);
    assert_eq!(by_date["attempts"], 5);
    assert_eq!(by_date["strategies"]["market"]["dispatched"], 4);
    assert_eq!(
        by_date["strategies"]["market"]["paid"],
        json!({"tasks": 1, "reward_units": "5000000"})
    );

    let by_age = f.records(&["--since", "1s"]);
    assert_eq!(by_age["attempts"], 0);
    assert_eq!(by_age["strategies"], json!({}));

    let both = f.records(&[
        "--strategy",
        "market",
        "--worker",
        "0xbb",
        "--since",
        "2026-12-04",
    ]);
    assert_eq!(both["attempts"], 1);
    assert_eq!(both["workers"]["0xbb"]["dispatched"], 1);
}

#[test]
fn a_bad_since_is_refused() {
    let f = seeded("badsince");
    let o = f.run(&["--since", "last week"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).starts_with("podio: --since"));
}

#[test]
fn an_empty_store_and_a_missing_one_print_empty_records() {
    let missing = Fixture::new("missing");
    let r = missing.records(&[]);
    assert_eq!(
        (
            r["attempts"].clone(),
            r["strategies"].clone(),
            r["workers"].clone(),
            r["reviewers"].clone()
        ),
        (json!(0), json!({}), json!({}), json!({}))
    );

    let empty = Fixture::new("empty");
    drop(empty.store());
    let r = empty.records(&["--strategy", "market", "--since", "7d"]);
    assert_eq!(r["attempts"], 0);
    assert_eq!(r["reviewers"], json!({}));
}

#[test]
fn a_redispatched_task_counts_each_attempt_from_the_event_log() {
    let f = Fixture::new("attempts");
    let mut st = f.store();
    let first = task(
        "t-1",
        "market",
        "2026-12-01T00:00:00+00:00",
        "dispatched",
        json!({"state": "open"}),
        json!({}),
    );
    st.put(&Actor::Central, Collection::Tasks, first.clone())
        .unwrap();
    let mut failed = first;
    failed["state"] = json!("failed");
    failed["market"] = json!({"state": "expired"});
    st.put(&Actor::Central, Collection::Tasks, failed.clone())
        .unwrap();
    let mut second = failed;
    second["attempt"] = json!(2);
    second["state"] = json!("dispatched");
    second["market"] = json!({"state": "open"});
    st.put(&Actor::Central, Collection::Tasks, second).unwrap();
    let m = &f.records(&[])["strategies"]["market"];
    assert_eq!(m["dispatched"], 2);
    assert_eq!(m["expired"], 1);
    assert_eq!(m["accepted"], 0);
}
