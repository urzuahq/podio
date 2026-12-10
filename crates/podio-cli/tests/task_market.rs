//! `podio task dispatch|status|collect` end to end against a mock Task Market CLI.
//!
//! This binary runs without the libtest harness: run with `MOCK_TASKMARKET_STATE` set, it is the
//! mock `taskmarket`, keeping its tasks in that directory and answering in the CLI's envelope
//! (`{"ok":true,"data":...}` on stdout, `{"ok":false,"error":...}` on stderr with exit 1).
//! Otherwise it runs the tests below, pointing podio at a script that re-runs this binary as the
//! mock.
//!
//! Shapes come from the real CLI's read-only answers on base-sepolia (`task get`,
//! `task submissions`, `task search`) and its source; the `pull_request` artifact's `details` and
//! `task create`'s answer are from the source alone, since no live task showed them.

#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const NETWORKS: &[&str] = &[
    "base",
    "base-sepolia",
    "tempo",
    "tempo-testnet",
    "robinhood",
    "robinhood-testnet",
    "solana",
    "solana-devnet",
];
const HEAD: &str = "9c1f2e3d4b5a69788796a5b4c3d2e1f0a9b8c7d6";

fn main() {
    if let Some(dir) = std::env::var_os("MOCK_TASKMARKET_STATE") {
        let args: Vec<String> = std::env::args().skip(1).collect();
        std::process::exit(mock::run(Path::new(&dir), &args));
    }
    let tests: &[(&str, fn())] = &[
        (
            "dispatch_status_collect_end_to_end",
            dispatch_status_collect_end_to_end,
        ),
        (
            "a_failed_dispatch_records_nothing_and_retries_under_the_same_key",
            a_failed_dispatch_records_nothing_and_retries_under_the_same_key,
        ),
        (
            "refusals_happen_before_the_market_is_called",
            refusals_happen_before_the_market_is_called,
        ),
        (
            "the_network_and_cli_come_from_config",
            the_network_and_cli_come_from_config,
        ),
        (
            "a_command_provider_speaks_the_same_protocol",
            a_command_provider_speaks_the_same_protocol,
        ),
        (
            "domains_follow_only_their_own_tasks",
            domains_follow_only_their_own_tasks,
        ),
        (
            "a_review_above_the_floor_verifies",
            a_review_above_the_floor_verifies,
        ),
        (
            "a_reviewer_below_the_floor_is_refused_and_nothing_is_verified",
            a_reviewer_below_the_floor_is_refused_and_nothing_is_verified,
        ),
        (
            "a_class_floor_overrides_the_strategy_floor",
            a_class_floor_overrides_the_strategy_floor,
        ),
        (
            "a_settlement_must_match_the_recorded_review",
            a_settlement_must_match_the_recorded_review,
        ),
        (
            "a_review_strategy_sends_its_floor_with_the_task",
            a_review_strategy_sends_its_floor_with_the_task,
        ),
    ];
    let filter: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    let mut ran = 0;
    for (name, test) in tests {
        if !filter.is_empty() && !filter.iter().any(|f| name.contains(f.as_str())) {
            continue;
        }
        println!("test {name} ...");
        test();
        ran += 1;
    }
    println!("test result: ok. {ran} passed");
}

/// The mock Task Market CLI.
mod mock {
    use super::{json, Digest, Path, Sha256, Value, NETWORKS};
    use std::fs;

    fn ok(data: Value, key: Option<&str>) -> i32 {
        let mut env = json!({"ok": true, "data": data});
        if let Some(k) = key {
            env["idempotencyKey"] = json!(k);
        }
        println!("{env}");
        0
    }

    fn fail(error: &str) -> i32 {
        eprintln!("{}", json!({"ok": false, "error": error}));
        1
    }

    fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
    }

    fn task_path(dir: &Path, id: &str) -> std::path::PathBuf {
        dir.join("tasks").join(format!("{id}.json"))
    }

    pub(super) fn load(dir: &Path, id: &str) -> Option<Value> {
        let text = fs::read_to_string(task_path(dir, id)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub(super) fn save(dir: &Path, task: &Value) {
        let id = task["id"].as_str().unwrap();
        fs::create_dir_all(dir.join("tasks")).unwrap();
        fs::write(task_path(dir, id), task.to_string()).unwrap();
    }

    fn base_units(amount: &str) -> Option<u64> {
        let (whole, frac) = amount.split_once('.').unwrap_or((amount, ""));
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || frac.len() > 6 || !digits(whole) || !digits(frac) {
            return None;
        }
        format!("{whole}{frac:0<6}").parse().ok().filter(|&n| n > 0)
    }

    pub(super) fn run(dir: &Path, args: &[String]) -> i32 {
        let key = std::env::var("TASKMARKET_IDEMPOTENCY_KEY").ok();
        let mut log = fs::read_to_string(dir.join("calls.jsonl")).unwrap_or_default();
        log.push_str(&format!("{}\n", json!({"args": args, "key": key})));
        fs::write(dir.join("calls.jsonl"), log).unwrap();

        if let Ok(env) = fs::read_to_string(dir.join("fail_next")) {
            fs::remove_file(dir.join("fail_next")).unwrap();
            eprintln!("{}", env.trim());
            return 1;
        }
        let Some(network) = flag(args, "--network") else {
            return fail("No network selected. The CLI has no default network: pass --network <name> or set TASKMARKET_NETWORK.");
        };
        if !NETWORKS.contains(&network) {
            return fail(&format!("Unknown network: {network}"));
        }
        let rest: Vec<&str> = args
            .iter()
            .skip_while(|a| *a != "task")
            .map(String::as_str)
            .collect();
        if let ["agents", "get", who] = args
            .iter()
            .skip_while(|a| *a != "agents")
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            return ok(agent(dir, who), None);
        }
        match rest.as_slice() {
            ["task", "create", ..] => create(dir, args, key.as_deref()),
            ["task", "get", id] => match load(dir, id) {
                Some(t) => ok(detail(&t), None),
                None => fail(&format!(
                    "Task not found: {id} (or this is a private task you don't have access to)"
                )),
            },
            ["task", "submissions", id] => match load(dir, id) {
                Some(t) => ok(t["submissions"].clone(), None),
                None => fail(&format!("Task not found: {id}")),
            },
            _ => fail(&format!("the mock doesn't answer {rest:?}")),
        }
    }

    /// `task create`'s options in the real CLI (1.63.0), and those that take no value. None of
    /// them puts requirements on a reviewer: `--min-completed-tasks` and `--min-avg-rating` gate
    /// who enters a proven campaign.
    const CREATE_FLAGS: &[&str] = &[
        "--description",
        "--template",
        "--template-field",
        "--reward",
        "--duration",
        "--mode",
        "--campaign-type",
        "--unit-price",
        "--budget-units",
        "--settler",
        "--settler-allowance",
        "--min-completed-tasks",
        "--min-avg-rating",
        "--task-visibility",
        "--allowed-viewers",
        "--access-password",
        "--submission-visibility",
        "--require-identity",
        "--require-verified",
        "--accept",
        "--tags",
        "--capabilities",
        "--metric-description",
        "--metric-target",
        "--task-drop",
        "--new-task-drop",
        "--new-task-drop-description",
        "--pitch-deadline",
        "--bid-deadline",
        "--max-price",
        "--auction-type",
        "--auction-start-price",
        "--auction-floor-price",
        "--hook",
        "--hook-config",
        "--gated-by",
        "--gate-deadline",
        "--gates",
        "--sponsored-task",
        "--sponsored-task-tokens",
        "--terms-preset",
        "--stake-required",
        "--no-stake-required",
        "--stake-bps",
        "--penalty-to",
        "--review-window",
        "--decision-window",
        "--reopen-extension",
        "--release",
        "--release-grace-bps",
        "--reject-outcome",
        "--reject-fee-bps",
        "--max-revisions",
        "--evaluator",
        "--evaluator-from-listing",
        "--evaluator-fee-bps",
        "--evaluator-stake",
        "--yes",
        "--evaluation-window",
        "--appeal-window",
        "--dispute-resolver",
        "--resolution-window",
        "--hire-worker",
        "--accept-window",
        "--service-id",
        "--acknowledge-unavailable",
    ];
    const BARE_FLAGS: &[&str] = &[
        "--stake-required",
        "--no-stake-required",
        "--yes",
        "--acknowledge-unavailable",
    ];

    fn unknown_option(args: &[String]) -> Option<&str> {
        let mut rest = args.iter().skip_while(|a| *a != "create").skip(1);
        while let Some(a) = rest.next() {
            if !CREATE_FLAGS.contains(&a.as_str()) {
                return Some(a);
            }
            if !BARE_FLAGS.contains(&a.as_str()) {
                rest.next();
            }
        }
        None
    }

    /// `agents get`: the worker's stats on this chain, all zero for a wallet with no record.
    fn agent(dir: &Path, who: &str) -> Value {
        let text = fs::read_to_string(
            dir.join("agents")
                .join(format!("{}.json", who.to_lowercase())),
        );
        text.ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| {
                json!({"address": who, "completedTasks": 0, "ratedTasks": 0,
                                      "totalStars": 0, "averageRating": 0})
            })
    }

    fn create(dir: &Path, args: &[String], key: Option<&str>) -> i32 {
        if let Some(bad) = unknown_option(args) {
            return fail(&format!("error: unknown option '{bad}'"));
        }
        let Some(description) = flag(args, "--description") else {
            return fail("--description is required");
        };
        if description.is_empty() || description.chars().count() > 10_000 {
            return fail("Description is too long");
        }
        let Some(reward) = flag(args, "--reward").and_then(base_units) else {
            return fail("Invalid --reward");
        };
        let hours: f64 = flag(args, "--duration")
            .and_then(|d| d.parse().ok())
            .unwrap_or(0.0);
        if hours <= 0.0 || hours > 8760.0 {
            return fail("--duration must be a positive number of hours");
        }
        let mut keys: Value = fs::read_to_string(dir.join("keys.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| json!({}));
        let id = if let Some(existing) = key.and_then(|k| keys[k].as_str()) {
            existing.to_string()
        } else {
            let n = fs::read_dir(dir.join("tasks")).map_or(0, Iterator::count);
            let id = format!(
                "0x{:x}",
                Sha256::digest(format!("mock task {n} {description}").as_bytes())
            );
            save(
                dir,
                &json!({
                    "id": id, "chainId": 84532, "chainName": "Base Sepolia",
                    "referenceCode": format!("TSK-{}", id[2..10].to_uppercase()),
                    "requester": "0x0000000000000000000000000000000000000001",
                    "description": description, "reward": reward.to_string(),
                    "netReward": reward.to_string(),
                    "createdAt": "2026-12-10T00:00:00.000Z",
                    "expiryTime": "2026-12-13T00:00:00.000Z",
                    "status": "open", "phase": "active", "mode": flag(args, "--mode").unwrap_or("bounty"),
                    "accept": flag(args, "--accept"),
                    "evaluator": flag(args, "--evaluator"), "verdictType": null,
                    "deliverable": {"artifacts": []},
                    "awards": [], "submissions": [],
                }),
            );
            if let Some(k) = key {
                keys[k] = json!(id);
                fs::write(dir.join("keys.json"), keys.to_string()).unwrap();
            }
            id
        };
        ok(
            json!({
                "taskId": id,
                "terms": {"preset": "standard", "reviewWindowSecs": 259_200, "version": 1},
                "termsPreset": "standard",
            }),
            key,
        )
    }

    /// `task get`: the stored task with the fields the CLI derives.
    fn detail(t: &Value) -> Value {
        let mut d = t.clone();
        let subs = d["submissions"].as_array().map_or(0, Vec::len);
        d.as_object_mut().unwrap().remove("submissions");
        d["submissionCount"] = json!(subs);
        let awards = t["awards"].as_array().cloned().unwrap_or_default();
        d["awardCount"] = json!(awards.len());
        if let Some(a) = awards.first() {
            d["winningSubmission"] = json!({
                "rank": 1, "settlementTxHash": a["settlementTxHash"],
                "submissionId": a["submissionId"], "workerAddress": a["workerAddress"],
                "workerAgentId": a["workerAgentId"], "workerPayment": a["workerPayment"],
            });
            d["primaryAward"] = json!({"workerAddress": a["workerAddress"], "rating": null});
        }
        d
    }
}

/// A worker submits a pull request to a mock task, as `task submit` would record it.
fn worker_submits(market: &Path, task: &str, repo: &str, pr: u64, worker: &str) -> String {
    let mut t = mock::load(market, task).unwrap();
    let n = t["submissions"].as_array().unwrap().len();
    let id = format!("00000000-0000-4000-8000-{n:012}");
    let url = format!("https://github.com/{}/pull/{pr}", repo.to_lowercase());
    t["submissions"].as_array_mut().unwrap().push(json!({
        "id": id, "referenceCode": format!("SUB-{n:08}"), "taskId": task,
        "workerAddress": worker, "fileUrl": null, "signature": "",
        "submittedAt": format!("2026-12-10T0{n}:00:00.000Z"), "rejectedAt": null,
        "workerAgentId": "10476", "workerDisplayName": "Worker", "workerHosted": false,
        "deliverableHash": "0x01", "submitTxHash": "0x02",
        "artifacts": [{
            "id": format!("a-{n}"), "taskId": task, "submissionId": id,
            "workerAddress": worker, "role": "attachment", "displayOrder": 0,
            "kind": "pull_request",
            "details": {"host": "github.com", "repo": repo.to_lowercase(), "number": pr,
                        "url": url, "headCommit": HEAD, "baseBranch": "main"},
        }],
        "workerStats": {"completedTasks": 7, "ratedTasks": 3, "totalStars": 255, "averageRating": 85.0},
        "checks": [],
    }));
    if t["status"] == "open" {
        t["phase"] = json!("in_review");
    }
    mock::save(market, &t);
    id
}

/// The requester accepts a submission: the task completes and the award settles.
fn award(market: &Path, task: &str, submission: Option<&str>, worker: &str) {
    let mut t = mock::load(market, task).unwrap();
    t["status"] = json!("completed");
    t["phase"] = json!("resolved");
    t["awards"] = json!([{
        "workerAddress": worker.to_lowercase(), "workerAgentId": "10476", "rank": 1,
        "isPrimary": true, "grossAmount": t["reward"], "workerPayment": t["reward"],
        "settlementTxHash": "0x39794204a7cf5c379e06ac92880e546a97a429add6bdf4f7f2a2b243b5809d13",
        "submissionId": submission,
    }]);
    mock::save(market, &t);
}

/// The task's evaluator gives its verdict, as `task evaluate` records it.
fn evaluate(market: &Path, task: &str, evaluator: &str, verdict: &str) {
    let mut t = mock::load(market, task).unwrap();
    t["evaluator"] = json!(evaluator);
    t["verdictType"] = json!(verdict);
    mock::save(market, &t);
}

/// A wallet's record as `agents get` reports it: completed tasks and a 0-100 mean rating.
fn reviewer_record(market: &Path, who: &str, completed: u64, rated: u64, average: f64) {
    fs::create_dir_all(market.join("agents")).unwrap();
    fs::write(
        market
            .join("agents")
            .join(format!("{}.json", who.to_lowercase())),
        json!({"address": who, "completedTasks": completed, "ratedTasks": rated,
               "totalStars": (average * rated as f64) as u64, "averageRating": average})
        .to_string(),
    )
    .unwrap();
}

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("podio-market-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("market/tasks")).unwrap();
        let script = dir.join("taskmarket");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nMOCK_TASKMARKET_STATE='{}' exec '{}' \"$@\"\n",
                dir.join("market").display(),
                std::env::current_exe().unwrap().display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let e = Env { dir };
        e.ok(
            "central",
            &[
                "config",
                "set",
                "strategies.outsourced.cli",
                script.to_str().unwrap(),
            ],
        );
        e
    }

    fn market(&self) -> PathBuf {
        self.dir.join("market")
    }

    fn run(&self, actor: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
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
            "{args:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
    }

    /// Exit 1; the refusal on stderr, or the JSON on stdout.
    fn refused(&self, actor: &str, args: &[&str]) -> String {
        let o = self.run(actor, args);
        assert_eq!(
            o.status.code(),
            Some(1),
            "{args:?} should be refused: {}",
            String::from_utf8_lossy(&o.stdout)
        );
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    }

    fn task_file(&self, name: &str, extra: &Value) -> String {
        let mut v = json!({
            "task": 1, "id": name, "attempt": 1, "repo": "Example/App",
            "base": {"ref": "main", "commit": "3f1c9a0e7b2d4c6f8a1e3b5d7f9c0a2e4b6d8f10"},
            "brief": "Make extract() reject entries outside dest.",
            "acceptance": [{"id": "a1", "text": "extract() rejects entries that resolve outside dest"}],
            "checks": [{"id": "unit", "command": ["cargo", "test", "-p", "archive"]}],
            "touch": {"allow": ["crates/archive/src/**"], "deny": [".github/**"]},
            "class": "standard", "disclosure": "public",
            "reward": {"amount": "1.5", "currency": "USDC"},
            "internal": {"note": "never sent"}
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        let path = self.dir.join(format!("{name}.json"));
        fs::write(&path, v.to_string()).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(self.market().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn arg_after<'a>(call: &'a Value, flag: &str) -> &'a str {
    let args = call["args"].as_array().unwrap();
    let i = args.iter().position(|a| a == flag).unwrap();
    args[i + 1].as_str().unwrap()
}

fn dispatch_status_collect_end_to_end() {
    let e = Env::new("e2e");
    let file = e.task_file("T-1", &json!({}));
    let d = e.ok(
        "central",
        &[
            "task",
            "dispatch",
            &file,
            "--strategy",
            "outsourced",
            "--domain",
            "api",
        ],
    );
    assert_eq!(d["state"], "dispatched", "{d}");
    assert_eq!(d["kind"], "outsourced", "{d}");
    assert_eq!(d["override"], true, "{d}");
    assert_eq!(d["market"]["reward"], "1500000", "{d}");
    let handle = d["handle"].as_str().unwrap().to_string();
    assert!(handle.starts_with("0x") && handle.len() == 66, "{d}");

    let calls = e.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let create = &calls[0];
    assert_eq!(
        arg_after(create, "--network"),
        "base-sepolia",
        "the create call"
    );
    assert_eq!(arg_after(create, "--reward"), "1.5", "the create call");
    assert_eq!(arg_after(create, "--duration"), "72", "the create call");
    assert_eq!(arg_after(create, "--mode"), "bounty", "the create call");
    assert_eq!(
        arg_after(create, "--accept"),
        "pull_request:required,repo=Example/App,baseBranch=main",
        "the create call"
    );
    let description = arg_after(create, "--description");
    assert!(
        description.contains("extract() rejects entries that resolve outside dest"),
        "{description}"
    );
    assert!(!description.contains("never sent"), "{description}");
    assert!(
        create["key"].as_str().is_some_and(|k| k.len() == 36),
        "{create}"
    );

    let row = e.ok("central", &["task", "show", "T-1"]);
    assert_eq!(row["domain"], "api", "{row}");
    assert_eq!(row["executor"], "outsourced", "{row}");
    assert_eq!(row["rule"], "review", "{row}");
    assert_eq!(row["provider"], "taskmarket", "{row}");
    assert_eq!(row["handle"], handle.as_str(), "{row}");
    assert!(
        row["content_id"].as_str().unwrap().starts_with("sha256:"),
        "{row}"
    );

    let s = e.ok("central", &["task", "status", "T-1"]);
    assert_eq!(
        (&s["state"], &s["market_state"]),
        (&json!("dispatched"), &json!("open")),
        "{s}"
    );
    assert_eq!(s["market"]["status"], "open", "{s}");

    let empty = e.ok("central", &["task", "collect", "T-1"]);
    assert_eq!(empty["state"], "dispatched", "{empty}");
    assert_eq!(empty["submissions"], json!([]), "{empty}");

    let worker = "0xFeb7675211474763da5acc6db36eAf55495A4C73";
    worker_submits(&e.market(), &handle, "example/app", 7, worker);
    let s = e.ok("central", &["task", "status", "T-1"]);
    assert_eq!(
        (&s["state"], &s["market_state"]),
        (&json!("running"), &json!("submitted")),
        "{s}"
    );

    let c = e.ok("central", &["task", "collect", "T-1"]);
    assert_eq!(c["state"], "collected", "{c}");
    assert_eq!(c["deliverable"], Value::Null, "{c}");
    assert_eq!(
        c["candidates"],
        json!([{"submission": "00000000-0000-4000-8000-000000000000", "worker": worker,
                "repo": "example/app", "pr": "https://github.com/example/app/pull/7",
                "head": HEAD, "repo_matches": true, "winner": false}]),
        "{c}"
    );
    assert!(c["untrusted"].is_string(), "{c}");

    worker_submits(&e.market(), &handle, "someone/else", 9, worker);
    award(&e.market(), &handle, None, worker);
    let s = e.ok("central", &["task", "status", "T-1"]);
    assert_eq!(
        (&s["state"], &s["market_state"]),
        (&json!("collected"), &json!("accepted")),
        "{s}"
    );
    let c = e.ok("central", &["task", "collect", "T-1"]);
    let candidates = c["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2, "{c}");
    assert_eq!(candidates[1]["repo_matches"], false, "{c}");
    assert_eq!(
        candidates[1]["winner"], true,
        "the award names no submission, so it is the worker's latest: {c}"
    );
    assert_eq!(
        c["deliverable"],
        Value::Null,
        "a winner in another repo is no deliverable: {c}"
    );
    assert!(
        c["payout"]["ref"].as_str().unwrap().starts_with("0x3979"),
        "{c}"
    );

    let mut t = mock::load(&e.market(), &handle).unwrap();
    t["awards"][0]["submissionId"] = json!("00000000-0000-4000-8000-000000000000");
    mock::save(&e.market(), &t);
    let c = e.ok("central", &["task", "collect", "T-1"]);
    assert_eq!(
        c["deliverable"],
        json!({"repo": "Example/App", "pr": "https://github.com/example/app/pull/7", "head": HEAD}),
        "{c}"
    );
    let row = e.ok("central", &["task", "show", "T-1"]);
    assert_eq!(row["deliverable"], c["deliverable"], "{row}");
    assert!(
        row["payout_ref"].as_str().unwrap().starts_with("0x3979"),
        "{row}"
    );

    let again = e.refused(
        "central",
        &[
            "task",
            "dispatch",
            &file,
            "--strategy",
            "outsourced",
            "--domain",
            "api",
        ],
    );
    assert!(again.contains("already collected"), "{again}");

    let before = e.calls().len();
    for verb in ["confirm", "cancel"] {
        let r = e.refused("central", &["task", verb, "T-1"]);
        assert!(r.contains("isn't built yet") && r.contains(&handle), "{r}");
    }
    assert_eq!(e.calls().len(), before, "confirm and cancel call nothing");

    let log = e.ok("central", &["log", "--kind", "task.update", "--json"]);
    assert!(!log.is_null(), "task changes are logged");
}

fn a_failed_dispatch_records_nothing_and_retries_under_the_same_key() {
    let e = Env::new("retry");
    let file = e.task_file("T-2", &json!({}));
    fs::write(
        e.market().join("fail_next"),
        json!({"ok": false, "error": "Payment failed: insufficient_funds", "status": 402,
               "code": "insufficient_funds", "pending": false})
        .to_string(),
    )
    .unwrap();
    let args = [
        "task",
        "dispatch",
        &file,
        "--strategy",
        "outsourced",
        "--domain",
        "api",
    ];
    let out = e.refused("central", &args);
    let failed: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
    assert_eq!(failed["ok"], false, "{out}");
    assert!(
        failed["error"]
            .as_str()
            .unwrap()
            .contains("insufficient_funds"),
        "{out}"
    );
    assert_eq!(failed["detail"]["pending"], false, "{out}");
    let refused = e.refused("central", &["task", "show", "T-2"]);
    assert!(refused.contains("no task T-2"), "{refused}");

    let d = e.ok("central", &args);
    let calls = e.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0]["key"], calls[1]["key"], "{calls:?}");
    assert_eq!(failed["idempotency_key"], calls[1]["key"], "{calls:?}");
    assert_eq!(d["state"], "dispatched", "{d}");
}

fn refusals_happen_before_the_market_is_called() {
    let e = Env::new("refusals");
    let dispatch = |name: &str, extra: Value| {
        let file = e.task_file(name, &extra);
        e.refused(
            "central",
            &[
                "task",
                "dispatch",
                &file,
                "--strategy",
                "outsourced",
                "--domain",
                "api",
            ],
        )
    };
    assert!(
        dispatch("P", json!({"disclosure": "private"})).contains("private"),
        "refused for another reason"
    );
    assert!(
        dispatch("U", json!({"reward": {"amount": "1", "currency": "USD"}})).contains("USDC"),
        "refused for another reason"
    );
    e.ok(
        "central",
        &[
            "config",
            "set",
            "strategies.outsourced.spend.runner_cap",
            "1",
        ],
    );
    assert!(
        dispatch("C", json!({})).contains("runner cap of 1"),
        "refused for another reason"
    );
    assert!(e.calls().is_empty(), "{:?}", e.calls());

    let file = e.task_file("D", &json!({}));
    let r = e.refused("central", &["task", "dispatch", &file, "--domain", "api"]);
    assert!(r.contains("strategy subagent is a subagent"), "{r}");
    let r = e.refused(
        "central",
        &["task", "dispatch", &file, "--strategy", "outsourced"],
    );
    assert!(r.contains("--domain"), "{r}");
    let r = e.refused(
        "central",
        &[
            "task",
            "dispatch",
            &file,
            "--strategy",
            "nope",
            "--domain",
            "api",
        ],
    );
    assert!(r.contains("no strategy named nope"), "{r}");
    let r = e.refused(
        "task/x",
        &["task", "dispatch", &file, "--strategy", "outsourced"],
    );
    assert!(r.contains("its domain does"), "{r}");
    assert!(e.calls().is_empty(), "{:?}", e.calls());
}

fn the_network_and_cli_come_from_config() {
    let e = Env::new("network");
    e.ok(
        "central",
        &["config", "set", "strategies.outsourced.network", "base"],
    );
    e.ok(
        "central",
        &["config", "set", "strategies.outsourced.duration", "2d"],
    );
    let in_5h = {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 5 * 3600
            + 1800;
        let days = secs / 86400;
        let (y, m, d) = civil(days as i64);
        let r = secs % 86400;
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
            r / 3600,
            r % 3600 / 60,
            r % 60
        )
    };
    let a = e.task_file("A", &json!({}));
    let b = e.task_file("B", &json!({"deadline": in_5h}));
    for f in [&a, &b] {
        e.ok(
            "central",
            &[
                "task",
                "dispatch",
                f,
                "--strategy",
                "outsourced",
                "--domain",
                "api",
            ],
        );
    }
    let calls = e.calls();
    assert_eq!(arg_after(&calls[0], "--network"), "base", "the create call");
    assert_eq!(arg_after(&calls[0], "--duration"), "48", "the create call");
    assert_eq!(arg_after(&calls[1], "--duration"), "5", "the create call");

    e.ok(
        "central",
        &["config", "set", "strategies.outsourced.network", "mars"],
    );
    let r = e.refused("central", &["task", "status", "A"]);
    assert!(r.contains("Unknown network: mars"), "{r}");
}

fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn a_command_provider_speaks_the_same_protocol() {
    let e = Env::new("command");
    let adapter = e.dir.join("adapter");
    fs::write(
        &adapter,
        "#!/bin/sh\ncat > \"$(dirname \"$0\")/request-$1.json\"\ncase \"$1\" in\n  dispatch) echo '{\"handle\":\"job-1\"}' ;;\n  status) echo '{\"state\":\"working\",\"next\":\"wait\"}' ;;\n  collect) echo '{\"error\":\"nothing yet\"}'; exit 1 ;;\nesac\n",
    )
    .unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o755)).unwrap();
    for (k, v) in [
        ("strategies.pool.kind", "command"),
        ("strategies.pool.trust", "receipts"),
        ("strategies.pool.command", adapter.to_str().unwrap()),
        ("routing.default", "pool"),
    ] {
        e.ok("central", &["config", "set", k, v]);
    }
    let file = e.task_file("K", &json!({"disclosure": "private"}));
    let d = e.ok("central", &["task", "dispatch", &file, "--domain", "api"]);
    assert_eq!(
        (&d["handle"], &d["override"], &d["kind"]),
        (&json!("job-1"), &json!(false), &json!("command")),
        "{d}"
    );
    let sent: Value =
        serde_json::from_str(&fs::read_to_string(e.dir.join("request-dispatch.json")).unwrap())
            .unwrap();
    assert_eq!(sent["task"]["id"], "K", "{sent}");
    assert!(sent["task"].get("internal").is_none(), "{sent}");
    assert_eq!(sent["strategy"], "pool", "{sent}");

    let s = e.ok("central", &["task", "status", "K"]);
    assert_eq!(
        (&s["state"], &s["next"]),
        (&json!("running"), &json!("wait")),
        "{s}"
    );
    let sent: Value =
        serde_json::from_str(&fs::read_to_string(e.dir.join("request-status.json")).unwrap())
            .unwrap();
    assert_eq!(
        sent,
        json!({"handle": "job-1"}),
        "status sends only the handle"
    );
    let r = e.refused("central", &["task", "collect", "K"]);
    assert!(r.contains("nothing yet"), "{r}");
    let row = e.ok("central", &["task", "show", "K"]);
    assert_eq!(
        (&row["rule"], &row["state"]),
        (&json!("receipts"), &json!("running")),
        "{row}"
    );
}

fn domains_follow_only_their_own_tasks() {
    let e = Env::new("domains");
    e.ok("central", &["thread", "add", "api", "--tier", "domain"]);
    e.ok("central", &["thread", "add", "web", "--tier", "domain"]);
    let file = e.task_file("T-9", &json!({}));
    let d = e.ok(
        "domain/api",
        &["task", "dispatch", &file, "--strategy", "outsourced"],
    );
    assert_eq!(d["state"], "dispatched", "{d}");
    let row = e.ok("central", &["task", "show", "T-9"]);
    assert_eq!(row["domain"], "api", "{row}");
    let r = e.refused(
        "domain/web",
        &[
            "task",
            "dispatch",
            &file,
            "--strategy",
            "outsourced",
            "--domain",
            "api",
        ],
    );
    assert!(r.contains("only its own"), "{r}");
    e.ok("domain/api", &["task", "status", "T-9"]);
    let r = e.refused("domain/web", &["task", "status", "T-9"]);
    assert!(r.contains("follows only its own tasks"), "{r}");
}

const WORKER: &str = "0xFeb7675211474763da5acc6db36eAf55495A4C73";
const REVIEWER: &str = "0x9D3c2b1A0f9e8d7c6b5a4f3e2d1c0b9a8f7e6d5c";

/// A task dispatched to the mock market, worked, reviewed by `REVIEWER` and awarded, then
/// collected. Returns the submission the review chose.
fn reviewed(e: &Env, id: &str, class: &str, verdict: &str) -> String {
    let file = e.task_file(id, &json!({"class": class}));
    let d = e.ok(
        "central",
        &[
            "task",
            "dispatch",
            &file,
            "--strategy",
            "outsourced",
            "--domain",
            "api",
        ],
    );
    let handle = d["handle"].as_str().unwrap().to_string();
    let sub = worker_submits(&e.market(), &handle, "example/app", 7, WORKER);
    evaluate(&e.market(), &handle, REVIEWER, verdict);
    award(&e.market(), &handle, Some(&sub), WORKER);
    sub
}

/// A done settlement of `id` at the mock's head, citing the review.
fn review_settlement(e: &Env, id: &str, reviewer: &str, submission: &str) -> String {
    let s = json!({
        "settlement": 1, "task": id, "agent": {"id": WORKER.to_lowercase()},
        "at": "2026-12-12T09:00:00Z", "outcome": "done", "summary": "Reviewed on the market.",
        "pr": {"url": "https://github.com/example/app/pull/7", "head": HEAD},
        "review": {"reviewer": reviewer, "submission": submission},
    });
    let path = e.dir.join(format!("{id}.settlement.json"));
    fs::write(&path, s.to_string()).unwrap();
    path.to_string_lossy().into_owned()
}

fn settle(e: &Env, file: &str) -> Output {
    let pr = format!("example/app@{HEAD}");
    e.run(
        "domain/api",
        &[
            "settle",
            file,
            "--pr",
            &pr,
            "--repo",
            e.dir.to_str().unwrap(),
        ],
    )
}

fn line(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|_| {
        panic!(
            "not one JSON line: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

fn domains(e: &Env) {
    e.ok("central", &["thread", "add", "api", "--tier", "domain"]);
}

fn a_review_above_the_floor_verifies() {
    let e = Env::new("review-ok");
    domains(&e);
    reviewer_record(&e.market(), REVIEWER, 12, 4, 85.0);
    let sub = reviewed(&e, "R-1", "standard", "APPROVE");

    let row = e.ok("central", &["task", "show", "R-1"]);
    assert_eq!(row["class"], "standard", "{row}");
    assert_eq!(
        row["review_policy"],
        json!({"class": "standard", "reviewer": "any", "reviewers": [], "quorum": null,
               "floor": {"min_completed_jobs": 5, "min_rating": 3.0}}),
        "the documented default floor: {row}"
    );
    let create = &e.calls()[0];
    assert!(
        !create["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "--evaluator"),
        "Task Market takes no reviewer requirements, so none are sent: {create}"
    );

    let c = e.ok("central", &["task", "collect", "R-1"]);
    let handle = row["handle"].as_str().unwrap();
    assert_eq!(
        c["review"],
        json!({"handle": handle, "reviewer": REVIEWER, "verdict": "approve", "submission": sub}),
        "{c}"
    );
    assert_eq!(c["reviewer_trust"]["completed_jobs"], 12, "{c}");
    assert_eq!(
        c["reviewer_trust"]["rating"], 4.25,
        "85 of 100 is 4.25 of 5: {c}"
    );
    assert_eq!(
        c["reviewer_trust"]["source"], "taskmarket agents get",
        "{c}"
    );
    assert_eq!(c["reviewer_trust"]["reviewer"], REVIEWER, "{c}");
    assert_eq!(c["floor"]["met"], true, "{c}");
    let gets: Vec<Value> = e
        .calls()
        .into_iter()
        .filter(|c| c["args"].as_array().unwrap().iter().any(|a| a == "agents"))
        .collect();
    assert_eq!(
        gets.len(),
        1,
        "collect reads the reviewer's record once: {gets:?}"
    );

    let file = review_settlement(&e, "R-1", &REVIEWER.to_lowercase(), &sub);
    let o = settle(&e, &file);
    let report = line(&o);
    assert_eq!(o.status.code(), Some(0), "{report}");
    assert_eq!(report["status"], "verified", "{report}");
    let rid = report["receipt"].as_str().unwrap().to_string();

    let record = e.ok("domain/api", &["receipt", "show", &rid]);
    assert_eq!(record["executor"]["trust"], "review", "{record}");
    assert_eq!(record["reason_code"], Value::Null, "{record}");
    let steps: Vec<(&str, bool)> = record["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["step"].as_str().unwrap(), s["ok"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        steps,
        [("pr", true), ("review", true), ("reviewer_floor", true)],
        "{record}"
    );
    assert_eq!(
        record["steps"][1]["evidence"]["chosen"]["head"], HEAD,
        "{record}"
    );
    assert_eq!(
        record["steps"][2]["evidence"]["policy"]["floor"],
        json!({"min_completed_jobs": 5, "min_rating": 3}),
        "{record}"
    );
    assert_eq!(
        record["steps"][2]["evidence"]["reviewer_trust"]["rating"], "4.25",
        "the record id hashes integers only, so a rating is its decimal text: {record}"
    );

    let row = e.ok("central", &["task", "show", "R-1"]);
    assert_eq!(row["state"], "verified", "{row}");
    assert_eq!(row["settlement"], rid.as_str(), "{row}");
    assert_eq!(row["reviewer"], REVIEWER, "{row}");
}

fn a_reviewer_below_the_floor_is_refused_and_nothing_is_verified() {
    let e = Env::new("review-low");
    domains(&e);
    reviewer_record(&e.market(), REVIEWER, 2, 2, 95.0);
    let sub = reviewed(&e, "R-2", "standard", "APPROVE");
    let c = e.ok("central", &["task", "collect", "R-2"]);
    assert_eq!(c["floor"]["met"], false, "{c}");
    assert_eq!(c["floor"]["reason"], "reviewer_below_floor", "{c}");

    let file = review_settlement(&e, "R-2", REVIEWER, &sub);
    let o = settle(&e, &file);
    let report = line(&o);
    assert_eq!(o.status.code(), Some(1), "{report}");
    assert_eq!(report["status"], "failed", "{report}");
    let reason = report["next_action_reason"].as_str().unwrap();
    assert!(
        reason.starts_with("reviewer_below_floor: the reviewer has 2 completed jobs, under 5"),
        "{reason}"
    );
    let rid = report["receipt"].as_str().unwrap();
    let record = e.ok("domain/api", &["receipt", "show", rid]);
    assert_eq!(record["status"], "failed", "{record}");
    assert_eq!(record["reason_code"], "reviewer_below_floor", "{record}");
    assert_eq!(
        record["steps"][1]["ok"], true,
        "the review itself happened: {record}"
    );
    assert_eq!(record["steps"][2]["ok"], false, "{record}");

    let row = e.ok("central", &["task", "show", "R-2"]);
    assert_eq!(row["state"], "failed", "{row}");
    assert_eq!(row["reason_code"], "reviewer_below_floor", "{row}");
    let verified = e.ok("central", &["log", "--kind", "settlement.record", "--json"]);
    assert!(
        !verified.to_string().contains("\"status\":\"verified\""),
        "no record says verified: {verified}"
    );

    let o = e.run("domain/api", &["settle", &file]);
    assert_eq!(
        o.status.code(),
        Some(1),
        "the running engine's form refuses it"
    );
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("--pr"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    reviewer_record(&e.market(), REVIEWER, 9, 0, 0.0);
    e.ok("central", &["task", "collect", "R-2"]);
    let report = line(&settle(&e, &file));
    assert!(
        report["next_action_reason"]
            .as_str()
            .unwrap()
            .contains("no rating, under 3"),
        "an unrated reviewer is under a rating floor: {report}"
    );
}

fn a_class_floor_overrides_the_strategy_floor() {
    let e = Env::new("review-class");
    domains(&e);
    e.ok(
        "central",
        &[
            "config",
            "set",
            "strategies.outsourced.trust.classes.guarded.floor.min_completed_jobs",
            "20",
        ],
    );
    reviewer_record(&e.market(), REVIEWER, 12, 4, 85.0);
    let guarded = reviewed(&e, "R-3", "guarded", "APPROVE");
    let standard = reviewed(&e, "R-4", "standard", "APPROVE");
    let row = e.ok("central", &["task", "show", "R-3"]);
    assert_eq!(
        row["review_policy"]["floor"],
        json!({"min_completed_jobs": 20, "min_rating": 3.0}),
        "the class's jobs, the strategy's rating: {row}"
    );
    for id in ["R-3", "R-4"] {
        e.ok("central", &["task", "collect", id]);
    }
    let report = line(&settle(
        &e,
        &review_settlement(&e, "R-3", REVIEWER, &guarded),
    ));
    assert_eq!(report["status"], "failed", "{report}");
    let reason = report["next_action_reason"].as_str().unwrap();
    assert!(
        reason.contains("12 completed jobs, under 20")
            && reason.contains("class guarded's floor is 20"),
        "{reason}"
    );
    let report = line(&settle(
        &e,
        &review_settlement(&e, "R-4", REVIEWER, &standard),
    ));
    assert_eq!(report["status"], "verified", "{report}");

    e.ok(
        "central",
        &[
            "config",
            "set",
            "strategies.outsourced.trust.classes.standard.reviewer",
            "named",
        ],
    );
    e.ok(
        "central",
        &[
            "config",
            "set",
            "strategies.outsourced.trust.classes.standard.reviewers",
            "0xsomeoneelse",
        ],
    );
    let report = line(&settle(
        &e,
        &review_settlement(&e, "R-4", REVIEWER, &standard),
    ));
    assert!(
        report["next_action_reason"]
            .as_str()
            .unwrap()
            .starts_with("reviewer_below_floor: class standard takes only its named reviewers"),
        "{report}"
    );
}

fn a_settlement_must_match_the_recorded_review() {
    let e = Env::new("review-match");
    domains(&e);
    reviewer_record(&e.market(), REVIEWER, 12, 4, 85.0);
    let reason = |file: &str| {
        let report = line(&settle(&e, file));
        assert_eq!(report["status"], "failed", "{report}");
        report["next_action_reason"].as_str().unwrap().to_string()
    };

    let sub = reviewed(&e, "R-5", "standard", "APPROVE");
    let early = reason(&review_settlement(&e, "R-5", REVIEWER, &sub));
    assert!(
        early.contains("no review is recorded for task R-5"),
        "{early}"
    );
    e.ok("central", &["task", "collect", "R-5"]);
    let r = reason(&review_settlement(&e, "R-5", "0xsomeoneelse", &sub));
    assert!(r.contains("cites reviewer 0xsomeoneelse"), "{r}");
    let r = reason(&review_settlement(
        &e,
        "R-5",
        REVIEWER,
        "another-submission",
    ));
    assert!(r.contains("cites submission another-submission"), "{r}");

    let mut moved = json!({"settlement": 1, "task": "R-5", "agent": {"id": "w"}, "at": "2026-12-12T09:00:00Z",
        "outcome": "done", "summary": "s",
        "pr": {"url": "https://github.com/example/app/pull/7", "head": "a".repeat(40)},
        "review": {"reviewer": REVIEWER, "submission": sub}});
    let path = e.dir.join("moved.json");
    fs::write(&path, moved.to_string()).unwrap();
    let o = e.run(
        "domain/api",
        &[
            "settle",
            path.to_str().unwrap(),
            "--pr",
            &format!("example/app@{}", "a".repeat(40)),
            "--repo",
            e.dir.to_str().unwrap(),
        ],
    );
    let report = line(&o);
    assert!(
        report["next_action_reason"]
            .as_str()
            .unwrap()
            .starts_with("head_moved: the review chose example/app@"),
        "{report}"
    );

    moved["review"] = Value::Null;
    moved.as_object_mut().unwrap().remove("review");
    moved["receipts"] = json!([format!("sha256:{}", "0".repeat(64))]);
    moved["pr"]["head"] = json!(HEAD);
    fs::write(&path, moved.to_string()).unwrap();
    let r = reason(path.to_str().unwrap());
    assert!(
        r.contains("receipt sha256:000000000000") || r.contains("cites no review"),
        "{r}"
    );
    let rec = e.ok("central", &["log", "--kind", "settlement.record", "--json"]);
    assert!(
        rec.to_string().contains("cites no review"),
        "receipts don't stand in for the review: {rec}"
    );

    let rejected = reviewed(&e, "R-6", "standard", "REJECT");
    e.ok("central", &["task", "collect", "R-6"]);
    let r = reason(&review_settlement(&e, "R-6", REVIEWER, &rejected));
    assert!(r.contains("verdict is reject"), "{r}");

    let r = reason(&review_settlement(&e, "R-none", REVIEWER, &rejected));
    assert!(r.contains("no task R-none in scope t's task table"), "{r}");

    e.ok("central", &["thread", "add", "web", "--tier", "domain"]);
    let file = review_settlement(&e, "R-6", REVIEWER, &rejected);
    let o = e.run(
        "domain/web",
        &[
            "settle",
            &file,
            "--pr",
            &format!("example/app@{HEAD}"),
            "--repo",
            e.dir.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(2), "another domain's task");
}

fn a_review_strategy_sends_its_floor_with_the_task() {
    let e = Env::new("review-command");
    let adapter = e.dir.join("adapter");
    fs::write(
        &adapter,
        "#!/bin/sh\ncat > \"$(dirname \"$0\")/request-$1.json\"\necho '{\"handle\":\"job-1\"}'\n",
    )
    .unwrap();
    fs::set_permissions(&adapter, fs::Permissions::from_mode(0o755)).unwrap();
    for (k, v) in [
        ("strategies.pool.kind", "command"),
        ("strategies.pool.trust", "review"),
        ("strategies.pool.command", adapter.to_str().unwrap()),
        ("strategies.pool.trust.floor.min_rating", "4.5"),
        ("strategies.pool.trust.classes.guarded.reviewer", "panel"),
        (
            "strategies.pool.trust.classes.guarded.reviewers",
            "r1,r2,r3",
        ),
        ("strategies.pool.trust.classes.guarded.quorum", "2"),
    ] {
        e.ok("central", &["config", "set", k, v]);
    }
    let rule = e.ok("central", &["config", "get", "strategies.pool.trust.rule"]);
    assert_eq!(
        rule["value"], "review",
        "the rule survives the floors set under it: {rule}"
    );
    let file = e.task_file("G", &json!({"class": "guarded"}));
    e.ok(
        "central",
        &[
            "task",
            "dispatch",
            &file,
            "--strategy",
            "pool",
            "--domain",
            "api",
        ],
    );
    let sent: Value =
        serde_json::from_str(&fs::read_to_string(e.dir.join("request-dispatch.json")).unwrap())
            .unwrap();
    assert_eq!(
        sent["review"],
        json!({"class": "guarded", "reviewer": "panel", "reviewers": ["r1", "r2", "r3"], "quorum": 2,
               "floor": {"min_completed_jobs": 5, "min_rating": 4.5}}),
        "{sent}"
    );
    let row = e.ok("central", &["task", "show", "G"]);
    assert_eq!(row["review_policy"], sent["review"], "{row}");
}
