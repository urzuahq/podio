//! A project strategy posts each task as a Task Market workflow run on its project: a `work` step,
//! the task as a bounty whose payout the `review` step gates (`payoutGate.gatedBy`), and a
//! `review` step taken by an eligible reviewer the market holds to the class's floor
//! (`requireTrackRecord`), accepted by the owner (`reviewAccept: owner`) and paid out only when the
//! owner confirms the review's proposal (`payout: confirm`). The owner is podio: it accepts the
//! review and confirms the payout only after its own checks. A panel class's review step is
//! instead a verifier panel the market's runner accepts once a quorum agrees (`reviewAccept:
//! auto`); podio checks each member and the agreement itself before it confirms the payout.

use std::time::Duration;

use serde_json::{json, Value};

use super::super::adapter::{Refusal, Reply, PAYOUT_MISMATCH};
use super::super::review::{Floor, ReviewerTrust, REVIEWER_BELOW_FLOOR};
use super::super::strategy::{TaskMarket, ROUNDS_PER_TASK};
use super::{
    base_units, cli, decimal, entries, lower, market, payout, posting, read, state_of,
    task_and_entries, token, transient, trust_of, trust_or_unread, Posting, DESCRIPTION_MAX,
};

mod ranked;

use ranked::Ranked;

const WORK: &str = "work";
const REVIEW: &str = "review";
/// The file a gating review delivers its recommendation in.
const RECOMMENDATION: &str = "payout-recommendation.json";
const FULL_SHARE: u64 = 10_000;

/// The key of one of a dispatch's writes, derived from the dispatch's own.
fn key_for(key: Option<&str>, write: &str) -> Option<String> {
    key.map(|k| super::super::write_key(write, k, "", ""))
}

fn below(message: String, detail: Value) -> Refusal {
    let mut detail = detail;
    detail["reason"] = json!(REVIEWER_BELOW_FLOOR);
    Refusal { message, detail }
}

const PANEL_MIN: usize = 2;
const PANEL_MAX: usize = 10;

/// A panel class's wallets and quorum, as Task Market takes them: 2 to 10 distinct wallets and
/// a quorum from a majority up to all of them (unset is all of them).
fn panel_shape(policy: &Value) -> Result<(Vec<String>, u64), Refusal> {
    let class = policy["class"].as_str().unwrap_or_default();
    let listed = policy["reviewers"].as_array().cloned().unwrap_or_default();
    let wallets = listed
        .iter()
        .map(|w| w.as_str().map(str::to_string))
        .collect::<Option<Vec<String>>>()
        .ok_or_else(|| {
            Refusal::new(format!(
                "class {class}'s panel lists a reviewer that isn't a wallet address string"
            ))
        })?;
    let n = wallets.len();
    if !(PANEL_MIN..=PANEL_MAX).contains(&n) {
        return Err(Refusal::new(format!(
            "class {class}'s panel has {n} reviewers; Task Market takes {PANEL_MIN} to {PANEL_MAX}"
        )));
    }
    if let Some(w) = wallets.iter().find(|w| !super::is_address(w)) {
        return Err(Refusal::new(format!(
            "class {class}'s panel names {w}, not a 0x wallet address"
        )));
    }
    let mut seen: Vec<String> = wallets.iter().map(|w| w.to_ascii_lowercase()).collect();
    seen.sort();
    seen.dedup();
    if seen.len() != n {
        return Err(Refusal::new(format!(
            "class {class}'s panel names a wallet twice"
        )));
    }
    let quorum = match &policy["quorum"] {
        Value::Null => n as u64,
        q => q.as_u64().filter(|&q| q > 0).ok_or_else(|| {
            Refusal::new(format!(
                "class {class}'s quorum is {q}, not a positive whole number"
            ))
        })?,
    };
    let least = (n / 2 + 1) as u64;
    if !(least..=n as u64).contains(&quorum) {
        return Err(Refusal::new(format!(
            "class {class}'s quorum is {quorum}; for a panel of {n} Task Market takes {least} to {n}"
        )));
    }
    Ok((wallets, quorum))
}

/// A panel review step's reviewer, once every listed wallet meets the class's floor on its
/// counted record; the market doesn't hold a panel to `requireTrackRecord`.
fn panel(tm: &TaskMarket, policy: &Value, limit: Duration) -> Result<Value, Refusal> {
    let (wallets, quorum) = panel_shape(policy)?;
    all_meet_floor(tm, policy, &wallets, "panel member", limit)?;
    Ok(json!({"kind": "panel", "wallets": wallets, "quorum": quorum}))
}

/// Every one of `wallets` meets the class's floor on its counted record, read from the market.
fn all_meet_floor(
    tm: &TaskMarket,
    policy: &Value,
    wallets: &[String],
    who: &str,
    limit: Duration,
) -> Result<(), Refusal> {
    let f = &policy["floor"];
    let (Some(min_completed_jobs), Some(min_rating)) =
        (f["min_completed_jobs"].as_u64(), f["min_rating"].as_f64())
    else {
        return Err(below(
            format!(
                "the dispatch carries no reviewer floor to hold each {who} to; nothing was posted"
            ),
            json!({"floor": f}),
        ));
    };
    let floor = Floor {
        min_completed_jobs,
        min_rating,
    };
    let mut records = Vec::new();
    let mut short = Vec::new();
    for w in wallets {
        let record = trust_of(tm, w, limit)?;
        match ReviewerTrust::from_value(&record) {
            Ok(t) => {
                if let Err(r) = floor.admits(&t) {
                    short.push(format!("{w}: {}", r.message));
                }
            }
            Err(_) => short.push(format!("{w}: no counted track record")),
        }
        records.push(json!({"reviewer": w, "reviewer_trust": record}));
    }
    if !short.is_empty() {
        return Err(below(
            format!(
                "every {who} must meet class {}'s floor of {} completed jobs and a rating of {}, \
                 and {}; nothing was posted",
                policy["class"].as_str().unwrap_or_default(),
                floor.min_completed_jobs,
                floor.min_rating,
                short.join("; ")
            ),
            json!({"floor": policy["floor"], "panel": records}),
        ));
    }
    Ok(())
}

/// The review step's reviewer: a panel for a panel class, else an eligible one, held by the
/// market to the class's floor. Refused for a named class, or when the floor the document
/// carries is under podio's.
fn reviewer(tm: &TaskMarket, policy: &Value, limit: Duration) -> Result<Value, Refusal> {
    match policy["reviewer"].as_str().unwrap_or("any") {
        "any" => eligible(policy),
        "panel" => panel(tm, policy, limit),
        kind => Err(Refusal::new(format!(
            "class {} names {kind} reviewers; a project workflow's review step takes an eligible \
             reviewer or a panel, so set the class's reviewer to any or panel",
            policy["class"].as_str().unwrap_or_default()
        ))),
    }
}

fn eligible(policy: &Value) -> Result<Value, Refusal> {
    let required = &policy["require_track_record"];
    let floor = &policy["floor"];
    let detail = json!({"floor": floor, "require_track_record": required});
    if !required.is_object() {
        return Err(below(
            "the class's reviewer floor sets no track record, and the review step's eligible \
             reviewer needs one; nothing was posted"
                .into(),
            detail,
        ));
    }
    let jobs = floor["min_completed_jobs"].as_u64().unwrap_or(0);
    let rating = floor["min_rating"].as_f64().unwrap_or(0.0);
    let sent_jobs = required["minCompletedJobs"].as_u64().unwrap_or(0);
    let sent_rating = required["minRating"].as_f64().unwrap_or(0.0);
    if sent_jobs < jobs || sent_rating < rating {
        return Err(below(
            format!(
                "the review step would admit reviewers with {sent_jobs} jobs and a rating of \
                 {sent_rating}, under the class's floor of {jobs} and {rating}; nothing was posted"
            ),
            detail,
        ));
    }
    Ok(json!({"kind": "eligible", "requireTrackRecord": required}))
}

fn review_brief(post: &Posting, rounds: Option<&Loop>) -> String {
    review_brief_of(post, rounds, WORK)
}

fn review_brief_of(post: &Posting, rounds: Option<&Loop>, step: &str) -> String {
    let ask = match rounds {
        None => format!(
            "deliver `{RECOMMENDATION}` in your submission: `payout` names exactly one entry, the \
             one whose pull request meets every acceptance criterion and passes every check, as \
             `{{\"submissionId\": \"<id>\", \"share\": {FULL_SHARE}}}`, with every entry in \
             `ranking`; or `payout` is empty, with a `rationale`, when none does."
        ),
        Some(l) => format!(
            "deliver `{RECOMMENDATION}` in your submission. When the pull request meets every \
             acceptance criterion and passes every check, `payout` names it as \
             `{{\"submissionId\": \"<id>\", \"share\": {FULL_SHARE}}}` with `\"verdict\": \
             \"accept\"`. When it falls short in ways the worker can fix, `payout` is empty, with a \
             `rationale`, `\"verdict\": \"revise\"` and `findings`, each `{{\"id\", \"level\": \
             \"must\" or \"should\", \"text\"}}` with at least one `must`: the worker is sent them \
             and delivers again, for at most {} review rounds in all. Name the ids of earlier \
             findings the delivery fixed in `resolved`. When it can't be fixed, `payout` is empty, \
             with a `rationale` and `\"verdict\": \"reject\"`, and the task is refunded.",
            l.rounds
        ),
    };
    format!(
        "Review the entries to the `{step}` step of this workflow run against the task below. \
         Read each entry's pull request at the head commit it submitted, and {ask}\n\n---\n\n{}",
        post.text
    )
}

/// The longest review window, and the longest a loop may run, on Task Market: 30 days.
const WINDOW_MAX_HOURS: u64 = 720;
/// The `standard` terms' review window, the least a round's window is.
const WINDOW_STANDARD_HOURS: u64 = 72;
/// Room past the review's own hours for the runner's sweep and the owner's confirm.
const WINDOW_MARGIN_HOURS: u64 = 36;
/// The accept window the market requires of a step that hires one wallet, as a chained task does.
pub(super) const HIRE_MIN_HOURS: u64 = 72;

/// A project run's review loop: up to `rounds` reviews, each failing round a revision of the work
/// task, each round's delivery held for `window` hours. With `new_task`, a work task whose
/// revisions run out is refunded and a fresh one takes the next rounds; the worst case then counts
/// `rewards`, one per round, as the market does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Loop {
    rounds: u64,
    fee_bps: u64,
    window: u64,
    new_task: bool,
    rewards: u64,
}

/// The strategy's loop for a run whose work and review each take `hours`, or None when it runs
/// one review. Refused when a round's window or the whole loop would pass the market's 30 days.
fn review_loop(tm: &TaskMarket, hours: u64) -> Result<Option<Loop>, Refusal> {
    if tm.max_rounds == 0 {
        return Ok(None);
    }
    let window = (hours + WINDOW_MARGIN_HOURS).max(WINDOW_STANDARD_HOURS);
    if window > WINDOW_MAX_HOURS {
        return Err(Refusal::new(format!(
            "each review round holds the delivery for {window} hours (the review's {hours} and \
             {WINDOW_MARGIN_HOURS} more), over Task Market's {WINDOW_MAX_HOURS}-hour maximum; \
             shorten the task's deadline or strategies.<name>.duration; nothing was posted"
        )));
    }
    if !tm.new_task && tm.max_rounds > ROUNDS_PER_TASK {
        return Err(Refusal::new(format!(
            "{} review rounds need {} revisions of one work task, and Task Market allows 2; \
             lower strategies.<name>.review_loop.max_rounds to {ROUNDS_PER_TASK} or set \
             strategies.<name>.review_loop.on_exhausted to new_task; nothing was posted",
            tm.max_rounds,
            tm.max_rounds - 1
        )));
    }
    // Each chained work task runs its own rounds, so the 30 days bound one task, not the chain.
    let per_task = tm.max_rounds.min(ROUNDS_PER_TASK);
    let work = if tm.new_task {
        hours.max(HIRE_MIN_HOURS)
    } else {
        hours
    };
    let span = work + per_task * window;
    if span > WINDOW_MAX_HOURS {
        return Err(Refusal::new(format!(
            "{per_task} review rounds of {window} hours after {work} hours of work could run \
             {span} hours, past Task Market's {WINDOW_MAX_HOURS}-hour maximum; lower \
             strategies.<name>.review_loop.max_rounds or the task's hours; nothing was posted"
        )));
    }
    Ok(Some(Loop {
        rounds: tm.max_rounds,
        fee_bps: tm.reject_fee_bps,
        window,
        new_task: tm.new_task,
        rewards: tm.rewards(),
    }))
}

/// The workflow document: the task, gated by its review. A panel's review is a bounty its
/// members each enter, accepted by the market's runner once a quorum agrees. In a loop the work
/// is one worker's (`claim`), since only that can be sent back for revision, and the runner
/// accepts each round's review and acts on its verdict.
fn document(
    post: &Posting,
    review_units: u128,
    reviewer: Value,
    worker_floor: &Value,
    rounds: Option<&Loop>,
) -> Value {
    let (accept, mode) = match (reviewer["kind"] == "panel", rounds) {
        (true, _) => ("auto", "bounty"),
        (false, Some(_)) => ("auto", "claim"),
        (false, None) => ("owner", "claim"),
    };
    let hours = post.hours.parse::<u64>().unwrap_or(1);
    let mut work = json!({
        "description": post.text, "reward": post.units.to_string(),
        "duration": if rounds.is_some_and(|l| l.new_task) { hours.max(HIRE_MIN_HOURS) } else { hours },
        "mode": if rounds.is_some() { "claim" } else { "bounty" },
        "payoutGate": {"gatedBy": REVIEW},
    });
    if worker_floor.is_object() {
        work["trackRecord"] = worker_floor.clone();
    }
    let mut review = json!({
        "id": REVIEW,
        "task": {
            "description": review_brief(post, rounds), "reward": review_units.to_string(),
            "duration": hours, "mode": mode,
        },
        "reviewer": reviewer, "reviewAccept": accept, "payout": "confirm",
    });
    let steps = match rounds {
        None => {
            review["startWhen"] = json!("closed");
            json!({"pattern": "sequence", "steps": [{"id": WORK, "task": work}, review]})
        }
        Some(l) => {
            let mut steps = json!({
                "pattern": "reviewLoop", "id": "loop", "maxRounds": l.rounds,
                "verdicts": ["accept", "revise", "reject"], "onRevise": "revision",
                "onReject": "refund", "onExhausted": "refund",
                "rejectFeeBps": l.fee_bps, "reviewWindowHours": l.window,
                "work": {"id": WORK, "task": work}, "review": review,
            });
            if l.new_task {
                steps["onExhausted"] = json!("newTask");
                // Named so the chained task goes to the worker who holds the findings, whatever
                // the market's default.
                steps["newTaskWorker"] = json!("same");
            }
            steps
        }
    };
    json!({
        "name": format!("podio {} attempt {}", post.task.id, post.task.attempt),
        "description": format!("podio task {} (attempt {}) on {}", post.task.id, post.task.attempt, post.task.repo),
        "steps": steps,
    })
}

fn first_text<'a>(v: &'a Value, paths: &[&[&str]]) -> Option<&'a str> {
    paths.iter().find_map(|p| {
        p.iter()
            .try_fold(v, |at, k| at.get(*k))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    })
}

/// A dispatch checked and its document built, before anything is sent.
struct Prepared {
    project: String,
    post: Posting,
    review_units: u128,
    rounds: Option<Loop>,
    ranked: Option<Ranked>,
    doc: Value,
}

impl Prepared {
    /// The most the run can spend: the reward (once per round for a chaining
    /// loop, as the market counts it) and every round's review. A reject fee is paid out of the escrowed reward, so it is inside this.
    fn worst_case(&self) -> u128 {
        let rounds = self.rounds.map_or(1, |l| u128::from(l.rounds));
        let rewards = self.rounds.map_or(1, |l| u128::from(l.rewards));
        let looped = self
            .post
            .units
            .saturating_mul(rewards)
            .saturating_add(self.review_units.saturating_mul(rounds));
        // A ranked run also pays the entries bounty to rank 1 and its ranking review.
        match self.ranked {
            Some(_) => looped
                .saturating_add(self.post.units)
                .saturating_add(self.review_units),
            None => looped,
        }
    }

    /// What the dispatch records of its loop, or null.
    fn loop_record(&self) -> Value {
        self.rounds.map_or(Value::Null, |l| {
            let mut r = json!({
                "max_rounds": l.rounds, "reject_fee_bps": l.fee_bps, "window_hours": l.window,
                "worst_case": decimal(&self.worst_case().to_string()),
            });
            if l.new_task {
                r["on_exhausted"] = json!("new_task");
                r["rewards"] = json!(l.rewards);
            }
            if let Some(rk) = &self.ranked {
                r["ranked"] = rk.record();
            }
            r
        })
    }

    fn reject_fee(&self) -> Value {
        self.rounds.map_or(Value::Null, |l| {
            let (full, bps) = (u128::from(FULL_SHARE), u128::from(l.fee_bps));
            let fee = self.post.units / full * bps + self.post.units % full * bps / full;
            json!(decimal(&fee.to_string()))
        })
    }
}

/// Every check a dispatch makes before it writes, and the document. `read` is false for a dry
/// run, which reads nothing from the market and so leaves a panel's records unchecked.
fn prepare(
    tm: &TaskMarket,
    request: &Value,
    limit: Duration,
    read: bool,
) -> Result<Prepared, Refusal> {
    let project = tm.project.expect("a project strategy").to_string();
    let post = posting(tm, request)?;
    let review_units = tm
        .review_reward
        .as_deref()
        .and_then(base_units)
        .ok_or_else(|| {
            Refusal::new(
                "a project strategy needs strategies.<name>.review_reward, what its review step pays",
            )
        })?;
    if let Some(cap) = &tm.runner_cap {
        if review_units > base_units(cap).unwrap_or(0) {
            return Err(Refusal::new(format!(
                "review reward {} is over the strategy's runner cap of {cap}",
                tm.review_reward.as_deref().unwrap_or_default()
            )));
        }
    }
    let hours = post.hours.parse::<u64>().unwrap_or(1);
    let rounds = review_loop(tm, hours)?;
    let ranked = Ranked::of(tm, rounds.is_some())?;
    let policy = &request["review"];
    let reviewer = if ranked.is_some() {
        ranked::reviewer(tm, policy, limit, read)?
    } else if read || policy["reviewer"] != "panel" {
        reviewer(tm, policy, limit)?
    } else {
        let (wallets, quorum) = panel_shape(policy)?;
        json!({"kind": "panel", "wallets": wallets, "quorum": quorum})
    };
    let briefs = match &ranked {
        Some(rk) => rk.briefs(&post, rounds.as_ref()),
        None => vec![("review", review_brief(&post, rounds.as_ref()))],
    };
    if let Some((step, _)) = briefs
        .iter()
        .find(|(_, b)| b.chars().count() > DESCRIPTION_MAX)
    {
        return Err(Refusal::new(format!(
            "the {step} step's brief is over Task Market's {DESCRIPTION_MAX} characters; shorten the task's brief"
        )));
    }
    let doc = match (&ranked, &rounds) {
        (Some(rk), Some(l)) => {
            rk.document(&post, review_units, reviewer, &policy["track_record"], l)
        }
        _ => document(
            &post,
            review_units,
            reviewer,
            &policy["track_record"],
            rounds.as_ref(),
        ),
    };
    let prepared = Prepared {
        project,
        post,
        review_units,
        rounds,
        ranked,
        doc,
    };
    if let (Some(cap), Some(l)) = (&tm.runner_cap, prepared.rounds) {
        let worst = prepared.worst_case();
        if worst > base_units(cap).unwrap_or(0) {
            return Err(Refusal {
                message: format!(
                    "{}{} reward and {} rounds of review come to {}, over the strategy's runner \
                     cap of {cap}; nothing was posted",
                    if prepared.ranked.is_some() {
                        "the entries reward, its ranking review, "
                    } else {
                        ""
                    },
                    if l.rewards > 1 {
                        format!("{} rewards'", l.rewards)
                    } else {
                        "the".into()
                    },
                    l.rounds,
                    decimal(&worst.to_string()).unwrap_or_default()
                ),
                detail: json!({"reason": "over_cap", "review_loop": prepared.loop_record()}),
            });
        }
    }
    Ok(prepared)
}

/// What a dispatch would post, every local check made, with nothing read from or sent to the
/// market.
pub(super) fn dry_run(tm: &TaskMarket, request: &Value) -> Reply {
    let p = prepare(tm, request, Duration::ZERO, false)?;
    let file = "<the document>";
    let command = |args: &[&str]| -> Value {
        json!(tm
            .cli
            .iter()
            .map(String::as_str)
            .chain(["--network", tm.network.as_str()])
            .chain(args.iter().copied())
            .collect::<Vec<_>>())
    };
    let commands = [
        command(&[
            "workflow",
            "validate",
            "--project",
            &p.project,
            "--file",
            file,
        ]),
        command(&["workflow", "create", &p.project, "--file", file]),
        command(&["workflow", "run", "<the workflow id create answers>"]),
    ];
    let unchecked: Vec<&str> = if request["review"]["reviewer"] == "panel" {
        vec!["each panel member's counted record against the class floor (a market read)"]
    } else if p.ranked.is_some() {
        vec!["the nominated reviewer's counted record against the class floor (a market read)"]
    } else {
        Vec::new()
    };
    Ok(json!({
        "document": p.doc, "commands": commands,
        "network": tm.network, "project": tm.project,
        "reward": decimal(&p.post.units.to_string()),
        "review_reward": decimal(&p.review_units.to_string()),
        "worst_case": decimal(&p.worst_case().to_string()),
        "review_loop": p.loop_record(), "reject_fee": p.reject_fee(),
        "unchecked": unchecked,
    }))
}

/// What a dispatch posts, as [`super::plan`]: the document, its project and what the row records.
pub(super) fn plan(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    let mut p = prepare(tm, request, limit, true)?;
    let mark = request["idempotency_key"].as_str().map(|k| {
        let d = p.doc["description"].as_str().unwrap_or_default();
        format!("{d}, write {}", super::key_hash(k))
    });
    if let Some(m) = &mark {
        p.doc["description"] = json!(m);
    }
    let mut market = json!({
        "project": tm.project, "reward": p.post.units.to_string(),
        "review_reward": p.review_units.to_string(), "hours": p.post.hours,
    });
    let record = p.loop_record();
    if !record.is_null() {
        market["review_loop"] = record;
    }
    Ok(json!({"project": p.project, "document": p.doc, "market": market, "mark": mark}))
}

/// The workflow this wallet made on the project from a posting, by the mark in its description,
/// and its runs. None when there is none; two are refused as `posted`, never chosen between.
pub(super) fn listed(
    tm: &TaskMarket,
    post: &Value,
    limit: Duration,
) -> Result<Option<(String, Vec<String>)>, Refusal> {
    let (Some(mark), Some(project)) = (post["mark"].as_str(), post["project"].as_str()) else {
        return Ok(None);
    };
    super::same_poster(tm, post, limit)?;
    // The market holds at most 50 workflows to a project, so one page is all of them.
    let list = super::read(tm, &["workflow", "list", project, "--limit", "100"], limit)?;
    let all = list["workflows"]
        .as_array()
        .ok_or_else(|| Refusal::new("taskmarket workflow list answered without workflows"))?;
    let mut ids = all
        .iter()
        .filter(|w| {
            super::same_wallet(&w["owner"], &post["from"]["wallet"])
                && w["document"]["description"] == mark
        })
        .filter_map(|w| w["workflowId"].as_str());
    let two = |what: &str| Refusal {
        message: format!(
            "the market has already taken this task, but two {what} carry its mark, and podio \
             doesn't choose between them"
        ),
        detail: json!({"posted": true}),
    };
    let Some(id) = ids.next() else {
        return Ok(None);
    };
    if ids.next().is_some() {
        return Err(two("workflows"));
    }
    let runs = super::read(tm, &["workflow", "runs", id, "--limit", "100"], limit)?;
    let runs: Vec<String> = runs["runs"]
        .as_array()
        .ok_or_else(|| Refusal::new("taskmarket workflow runs answered without runs"))?
        .iter()
        .filter_map(|r| r["runId"].as_str().map(str::to_string))
        .collect();
    if runs.len() > 1 {
        return Err(two("runs"));
    }
    Ok(Some((id.to_string(), runs)))
}

/// As [`super::verified`], for a run.
pub(super) fn verified(
    tm: &TaskMarket,
    post: &Value,
    run: &str,
    from: &Value,
    limit: Duration,
) -> Reply {
    let not = |why: &str| Refusal::new(format!("{run} isn't this task's run: {why}"));
    let view = super::read(tm, &["workflow", "status", run], limit)?;
    let id = view["run"]["workflowId"]
        .as_str()
        .filter(|w| !w.is_empty() && !w.starts_with('-'))
        .ok_or_else(|| not("the market names no workflow for it"))?;
    let show = super::read(tm, &["workflow", "show", id], limit)?;
    let w = &show["workflow"];
    if !super::same_wallet(&w["owner"], &from["wallet"]) || w["chainId"] != from["chain"] {
        return Err(not("another wallet made its workflow, or on another chain"));
    }
    if w["projectId"].as_u64() != post["project"].as_str().and_then(|p| p.parse().ok()) {
        return Err(not("its workflow is another project's"));
    }
    // The document holds every reward, and with a mark the write too.
    if w["document"]["description"] != post["document"]["description"] {
        return Err(not("its workflow's description is another"));
    }
    let run = view["run"]["runId"]
        .as_str()
        .filter(|r| !r.is_empty())
        .ok_or_else(|| not("the market answers without its id"))?;
    Ok(started(tm, post, id, run))
}

/// What a dispatch answers for its run.
fn started(tm: &TaskMarket, p: &Value, workflow: &str, run: &str) -> Value {
    let mut market = p["market"].clone();
    market["network"] = json!(tm.network);
    market["workflow"] = json!(workflow);
    market["run"] = json!(run);
    json!({"handle": run, "state": "open", "market": market})
}

/// Validates the document against the project, creates the workflow and starts one run, each
/// write under its own key derived from the dispatch's.
pub(super) fn dispatch(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    let p = super::planned(tm, request, limit)?;
    let project = p["project"].as_str().unwrap_or_default();
    let doc = &p["document"];
    let key = request["idempotency_key"].as_str();
    // The market checks the project's count of workflows, and it may check its budget, before it
    // recognises a repeat, and the first try may have used up either: a repeat looks first.
    let mut made = None;
    if request["repeat"] == true {
        super::same_poster(tm, &p, limit)?;
        match listed(tm, &p, limit) {
            Ok(Some((workflow, runs))) => match runs.first() {
                Some(run) => return Ok(started(tm, &p, &workflow, run)),
                None => made = Some(workflow),
            },
            Err(r) if r.detail["posted"] == true => return Err(r),
            Err(r) if request["look_only"] == true => {
                return Err(super::too_old(&format!(
                    "the project's workflows can't be read: {}",
                    r.message
                )))
            }
            _ => {}
        }
        if request["look_only"] == true {
            return Err(super::too_old("the project has no run of it"));
        }
    }
    let path = std::env::temp_dir().join(format!(
        "podio-workflow-{}-{}.json",
        std::process::id(),
        key.unwrap_or("unkeyed")
    ));
    // create_new: never write through a file or link someone else left at that path.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, doc.to_string().as_bytes()))
        .map_err(|e| Refusal::new(format!("can't write the workflow document: {e}")))?;
    let file = path.to_string_lossy().into_owned();
    let create = || -> Result<String, Refusal> {
        cli(
            tm,
            &[
                "workflow",
                "validate",
                "--project",
                project,
                "--file",
                &file,
            ],
            None,
            limit,
        )?;
        let created = cli(
            tm,
            &["workflow", "create", project, "--file", &file],
            key_for(key, "workflow create").as_deref(),
            limit,
        )?;
        first_text(
            &created,
            &[
                &["workflow", "workflowId"],
                &["workflow", "id"],
                &["workflowId"],
                &["id"],
            ],
        )
        .map(str::to_string)
        .ok_or_else(|| Refusal {
            message: "taskmarket workflow create answered without a workflow id".into(),
            detail: created.clone(),
        })
    };
    let posted = (|| {
        let workflow = made.map_or_else(create, Ok)?;
        let begun = cli(
            tm,
            &["workflow", "run", &workflow],
            key_for(key, "workflow run").as_deref(),
            limit,
        )?;
        let run = first_text(
            &begun,
            &[&["run", "runId"], &["runId"], &["run", "id"], &["id"]],
        )
        .ok_or_else(|| Refusal {
            message: "taskmarket workflow run answered without a run id".into(),
            detail: begun.clone(),
        })?
        .to_string();
        Ok((workflow, run))
    })();
    let _ = std::fs::remove_file(&path);
    let (workflow, run) = posted?;
    Ok(started(tm, &p, &workflow, &run))
}

/// The run as `workflow status` shows it, and the newest task of each step.
struct Run {
    view: Value,
    work: Option<String>,
    review: Option<String>,
    /// Every work task in chain order, root first, each continuing the one before it.
    works: Vec<String>,
    /// The review steps in the order they opened.
    reviews: Vec<Value>,
}

fn id_of(step: &Value, field: &str) -> Option<String> {
    step[field]
        .as_str()
        .filter(|t| !t.is_empty() && !t.starts_with('-'))
        .map(str::to_ascii_lowercase)
}

/// The run's work tasks as one chain, followed by `parentTaskId` from the root. A step without a
/// parent says nothing about it, and a task naming itself is read as naming none. Refused when
/// they aren't one linear chain: a task with two different parents, two roots, a fork or a cycle.
fn work_chain(view: &Value, step_id: &str) -> Result<Vec<String>, Refusal> {
    let refuse = |why: String| Refusal {
        message: format!("the run's work tasks aren't one chain ({why}); nothing was sent"),
        detail: json!({"steps": view["steps"]}),
    };
    let mut parent_of: Vec<(String, Option<String>)> = Vec::new();
    for step in view["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["stepId"] == step_id)
    {
        let Some(task) = id_of(step, "taskId") else {
            continue;
        };
        let parent = id_of(step, "parentTaskId").filter(|p| *p != task);
        match parent_of.iter_mut().find(|(t, _)| *t == task) {
            Some((_, Some(p))) if parent.as_ref().is_some_and(|q| q != p) => {
                return Err(refuse(format!("{task} names two parents")));
            }
            Some((_, p)) => {
                if p.is_none() {
                    *p = parent;
                }
            }
            None => parent_of.push((task, parent)),
        }
    }
    let known = |t: &Option<String>| {
        t.as_ref()
            .is_some_and(|t| parent_of.iter().any(|(x, _)| x == t))
    };
    let roots: Vec<&String> = parent_of
        .iter()
        .filter(|(_, p)| !known(p))
        .map(|(t, _)| t)
        .collect();
    let Some(root) = (match roots.as_slice() {
        [] if parent_of.is_empty() => None,
        [r] => Some((*r).clone()),
        _ => return Err(refuse(format!("{} roots", roots.len()))),
    }) else {
        return Ok(Vec::new());
    };
    let mut chain = vec![root];
    loop {
        let last = chain.last().cloned();
        let next: Vec<&String> = parent_of
            .iter()
            .filter(|(_, p)| *p == last)
            .map(|(t, _)| t)
            .collect();
        match next.as_slice() {
            [] => break,
            [n] if !chain.contains(n) => chain.push((*n).clone()),
            [n] => return Err(refuse(format!("{n} continues itself"))),
            _ => return Err(refuse(format!("{} continue one task", next.len()))),
        }
    }
    if let Some((t, _)) = parent_of.iter().find(|(t, _)| !chain.contains(t)) {
        return Err(refuse(format!("{t} isn't in the chain")));
    }
    Ok(chain)
}

/// Whether the request's row posted a loop that chains work tasks.
fn chaining(request: &Value) -> bool {
    request["review_loop"]["on_exhausted"] == "new_task"
}

/// Every work task the run lists, each once, in listing order: the run of a loop that never
/// chains has one.
fn listed_works(view: &Value, step_id: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for t in view["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["stepId"] == step_id)
        .filter_map(|s| s["taskId"].as_str())
        .filter(|t| !t.starts_with('-'))
    {
        if !seen.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            seen.push(t.to_string());
        }
    }
    seen
}

fn read_run(tm: &TaskMarket, run: &str, request: &Value, limit: Duration) -> Result<Run, Refusal> {
    run_of_view(read(tm, &["workflow", "status", run], limit)?, request)
}

fn run_of_view(view: Value, request: &Value) -> Result<Run, Refusal> {
    let step = ranked::work_step(request);
    let works = if chaining(request) {
        work_chain(&view, step)?
    } else {
        listed_works(&view, step)
    };
    let mut reviews: Vec<Value> = view["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["stepId"] == REVIEW)
        .cloned()
        .collect();
    // The listing order isn't the opening order; a market that restarts rounds per work task
    // leaves no global round to sort by either.
    if reviews.iter().all(|s| s["openedAt"].is_string()) {
        reviews.sort_by(|a, b| a["openedAt"].as_str().cmp(&b["openedAt"].as_str()));
    }
    Ok(Run {
        work: works.last().cloned(),
        review: reviews.iter().rev().find_map(|s| id_of(s, "taskId")),
        works,
        reviews,
        view,
    })
}

fn run_market(run: &Run) -> Value {
    let mut m = json!({
        "run": run.view["run"]["runId"], "run_status": run.view["run"]["status"],
        "next": run.view["nextAction"]["message"],
        "work_task": run.work, "review_task": run.review, "work_tasks": run.works,
    });
    if let Some(l) = loop_state(&run.view) {
        m["loop"] = l;
    }
    m
}

/// The outline marks a parent failed when any child round failed, so a live chained loop reads failed.
fn loop_state(view: &Value) -> Option<Value> {
    let outline = view["outline"]
        .as_array()?
        .iter()
        .find(|s| s["stepId"] == "loop" && s["pattern"] == "reviewLoop")?;
    let mut steps: Vec<&Value> = view["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["status"] == "failed")
        .collect();
    let field = ["endedAt", "decidedAt", "openedAt"]
        .into_iter()
        .find(|f| steps.iter().all(|s| s[*f].is_string()));
    let ordered = field.is_some();
    if let Some(f) = field {
        steps.sort_by_key(|s| s[f].as_str().map(str::to_string));
    }
    let failed: Vec<Value> = steps
        .iter()
        .map(|s| json!({"key": s["key"], "task": s["taskId"], "verdict": s["verdict"], "reason": s["reason"]}))
        .collect();
    let run_status = view["run"]["status"].as_str().unwrap_or_default();
    let outline_status = outline["status"].as_str().unwrap_or_default();
    let state = match (run_status, outline_status) {
        ("failed", "failed") => "loop_failed",
        ("failed", _) => "run_failed",
        (_, "failed") => "round_failed",
        (_, s) => s,
    };
    let reason = view["run"]["reason"]
        .as_str()
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .or_else(|| {
            failed
                .last()
                .filter(|_| ordered)
                .and_then(|f| f["reason"].as_str())
                .map(str::to_string)
        })
        .filter(|_| matches!(state, "loop_failed" | "run_failed" | "round_failed"));
    let note = match state {
        "round_failed" if RUN_LIVE.contains(&run_status) => {
            json!("the outline counts an ended round as failed; the run is still running")
        }
        "round_failed" => json!(format!(
            "the outline counts an ended round as failed; the run itself ended {run_status}"
        )),
        "loop_failed" | "run_failed" => {
            json!("the run ended failed; the owner decides between cancel and acting on the market")
        }
        _ => Value::Null,
    };
    Some(json!({
        "state": state, "outline_status": outline["status"], "reason": reason, "note": note,
        "failed_steps": failed, "next": view["nextAction"]["message"], "trust": "untrusted_data",
    }))
}

/// The run statuses of a run still going.
const RUN_LIVE: [&str; 2] = ["running", "pending"];
/// The run statuses of a run that ended.
const RUN_ENDED: [&str; 3] = ["completed", "failed", "cancelled"];

/// The state the last work task reports. A chaining loop's runner rejects an exhausted task's
/// delivery before it opens the next, so between them the last listed task reads ended while the
/// run goes on: that is still work under way, not a cancelled task.
fn work_state(task: &Value, r: &Run, request: &Value) -> Result<&'static str, Refusal> {
    let state = state_of(task)?;
    let l = &request["review_loop"];
    if state != "cancelled" || !chaining(request) {
        return Ok(state);
    }
    let rounds_left = (r.reviews.len() as u64) < l["max_rounds"].as_u64().unwrap_or(0);
    match r.view["run"]["status"].as_str() {
        Some(s) if RUN_LIVE.contains(&s) && rounds_left => Ok("working"),
        Some(s) if RUN_LIVE.contains(&s) || RUN_ENDED.contains(&s) => Ok(state),
        other => Err(Refusal::new(format!(
            "unknown run status {}; nothing was sent",
            other.map_or_else(|| "(none)".to_string(), str::to_string)
        ))),
    }
}

/// Each work task of the run that still holds its reward, with the reward and whether podio can
/// settle it now: a cancelled run's chain may still hold one the cancel couldn't settle yet.
fn held_rewards(
    tm: &TaskMarket,
    run: &str,
    r: &Run,
    limit: Duration,
) -> Result<Vec<Value>, Refusal> {
    let mut held = Vec::new();
    for work in &r.works {
        let task = read(tm, &["task", "get", work], limit)?;
        if TASK_ENDED.contains(&task["status"].as_str().unwrap_or_default()) {
            continue;
        }
        let blocked = plan_tasks(tm, run, [work], limit).err().map(|e| e.message);
        held.push(json!({
            "task": work, "reward": task["reward"].as_str().and_then(decimal),
            "settleable": blocked.is_none(), "reason": blocked,
        }));
    }
    Ok(held)
}

pub(super) fn status(tm: &TaskMarket, run: &str, request: &Value, limit: Duration) -> Reply {
    let r = read_run(tm, run, request, limit)?;
    let mut m = run_market(&r);
    let held = if chaining(request) && r.view["run"]["status"] == "cancelled" {
        held_rewards(tm, run, &r, limit)?
    } else {
        Vec::new()
    };
    if !held.is_empty() {
        m["held"] = json!(held);
    }
    // A held reward podio can't settle waits on the market, not on another cancel; the protocol's
    // state stays working, and the row records the market state as cancel_pending.
    if held.iter().any(|h| h["settleable"] == false) {
        m["cancel_pending"] = json!(true);
    }
    let state = match (&r.work, r.view["run"]["status"].as_str()) {
        (_, Some("cancelled")) if !held.is_empty() => "working",
        (_, Some("cancelled")) => "cancelled",
        (None, _) => "open",
        (Some(work), _) => {
            let task = read(tm, &["task", "get", work], limit)?;
            m["work"] = market(&task);
            work_state(&task, &r, request)?
        }
    };
    Ok(
        json!({"state": state, "next": m["next"].as_str().unwrap_or("the workflow run is under way"), "market": m}),
    )
}

/// The run's payout proposal for the work task, newest last.
fn proposal(tm: &TaskMarket, run: &str, work: &str, limit: Duration) -> Result<Value, Refusal> {
    let list = read(tm, &["workflow", "payout", "list", run], limit)?;
    let all = list
        .as_array()
        .or_else(|| list["payouts"].as_array())
        .cloned()
        .unwrap_or_default();
    let work = Some(work.to_ascii_lowercase());
    Ok(all
        .into_iter()
        .rfind(|p| lower(&p["taskId"]) == work || lower(&p["refund"]["taskId"]) == work)
        .unwrap_or(Value::Null))
}

/// The one winner a payout proposal names with the whole reward, if it names exactly that.
fn sole_winner(p: &Value) -> Option<&Value> {
    let winners = p["accept"]["winners"].as_array()?;
    match winners.as_slice() {
        [w] if w["share"].as_u64() == Some(FULL_SHARE) => Some(w),
        _ => None,
    }
}

/// The review the proposal carries: approve with its one winner, reject for a refund, partial
/// for a split; none while the review isn't accepted or its recommendation is unavailable.
fn review_of(p: &Value, reviewer: Option<&str>) -> Value {
    let Some(reviewer) = reviewer else {
        return Value::Null;
    };
    if p.is_null() || p["status"] == "unavailable" {
        return Value::Null;
    }
    let (verdict, submission) = if p["kind"] == "refund" {
        ("reject", Value::Null)
    } else if let Some(w) = sole_winner(p) {
        ("approve", w["submissionId"].clone())
    } else {
        ("partial", Value::Null)
    };
    json!({"reviewer": reviewer, "verdict": verdict, "submission": submission})
}

/// A proposal the market holds for the work task but hasn't paid, as collect reports it. It names
/// no `to` and no `ref`, so confirm never reads it as a settled payout.
fn proposed(p: &Value) -> Value {
    let pair = |x: &Value| json!({"worker": x["worker"], "submission": x["submissionId"]});
    let winners: Vec<Value> = p["accept"]["winners"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| {
            let mut v = pair(w);
            v["share"] = w["share"].clone();
            v
        })
        .collect();
    let rejects: Vec<Value> = p["refund"]["rejects"]
        .as_array()
        .into_iter()
        .flatten()
        .map(pair)
        .collect();
    json!({
        "state": "proposed", "proposal": p["proposalId"], "kind": p["kind"], "status": p["status"],
        "mode": p["mode"], "task": p["taskId"], "review_submission": p["reviewSubmissionId"],
        "winners": winners, "rejects": rejects,
    })
}

fn live(subs: &[Value]) -> Option<&Value> {
    subs.iter()
        .filter(|s| s["rejectedAt"].is_null())
        .max_by(|a, b| a["submittedAt"].as_str().cmp(&b["submittedAt"].as_str()))
}

type Pairs = Vec<(String, u64)>;

/// A recommendation file's text as its `payout` pairs of submission and share, in order.
fn payout_pairs(content: &str) -> Result<Pairs, String> {
    let doc: Value =
        serde_json::from_str(content).map_err(|e| format!("{RECOMMENDATION} isn't JSON: {e}"))?;
    let mut pairs = doc["payout"]
        .as_array()
        .ok_or(format!("{RECOMMENDATION} has no payout list"))?
        .iter()
        .map(|p| {
            Some((
                p["submissionId"].as_str()?.to_string(),
                p["share"].as_u64()?,
            ))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(format!(
            "{RECOMMENDATION} has a payout entry without a submissionId and a whole share"
        ))?;
    pairs.sort();
    let total: u64 = pairs.iter().map(|(_, s)| s).sum();
    if total != FULL_SHARE && !pairs.is_empty() {
        return Err(format!(
            "{RECOMMENDATION}'s shares total {total}, not {FULL_SHARE}"
        ));
    }
    Ok(pairs)
}

/// Why a downloaded recommendation can't be read: the market couldn't be reached, which
/// collect refuses on, or the market's own answer, which says why no vote is cast.
pub(super) enum Unread {
    Down(Refusal),
    Said(String),
}

impl From<String> for Unread {
    fn from(why: String) -> Self {
        Unread::Said(why)
    }
}

impl Unread {
    /// The reason text, or the transient refusal to pass up.
    pub(super) fn said(self) -> Result<String, Refusal> {
        match self {
            Unread::Said(why) => Ok(why),
            Unread::Down(r) => Err(r),
        }
    }
}

/// A member's `payout-recommendation.json`, downloaded from its review submission (a read), as
/// its payout pairs; Err says why it casts no vote.
fn recommendation(
    tm: &TaskMarket,
    review_task: &str,
    sub: &Value,
    limit: Duration,
) -> Result<Pairs, Unread> {
    Ok(payout_pairs(&download(tm, review_task, sub, limit)?)?)
}

/// The text of a review submission's `payout-recommendation.json` (a read).
fn download(
    tm: &TaskMarket,
    review_task: &str,
    sub: &Value,
    limit: Duration,
) -> Result<String, Unread> {
    let artifact = sub["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["fileName"] == RECOMMENDATION && a["kind"] == "file")
        .ok_or_else(|| Unread::Said(format!("its submission carries no {RECOMMENDATION}")))?;
    fn safe(v: &Value) -> Option<&str> {
        v.as_str().filter(|s| !s.is_empty() && !s.starts_with('-'))
    }
    let (Some(sub_id), Some(artifact_id)) = (safe(&sub["id"]), safe(&artifact["id"])) else {
        return Err(format!("its {RECOMMENDATION} has no usable ids").into());
    };
    let got = read(
        tm,
        &[
            "task",
            "download",
            review_task,
            "--submission",
            sub_id,
            "--artifact",
            artifact_id,
        ],
        limit,
    )
    .map_err(|r| {
        if transient(&r) {
            Unread::Down(r)
        } else {
            Unread::Said(format!(
                "downloading {RECOMMENDATION} failed: {}",
                r.message
            ))
        }
    })?;
    got["content"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| Unread::Said(format!("the download of {RECOMMENDATION} has no content")))
}

/// One round's recommendation as the loop reads it: its verdict (stated, or a full payout's
/// accept and an empty one's reject), findings, resolved ids and rationale. The reviewer wrote
/// every field.
fn round_entry(
    tm: &TaskMarket,
    review_task: &str,
    sub: &Value,
    limit: Duration,
) -> Result<Value, Refusal> {
    let mut entry = json!({"reviewer": sub["workerAddress"], "review_submission": sub["id"]});
    let read = match download(tm, review_task, sub, limit) {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .map_err(|e| format!("{RECOMMENDATION} isn't JSON: {e}")),
        Err(u) => Err(u.said()?),
    };
    match read {
        Ok(doc) => {
            let paid = doc["payout"].as_array().is_some_and(|p| !p.is_empty());
            entry["verdict"] = match doc["verdict"].as_str() {
                Some(v) => json!(v),
                None => json!(if paid { "accept" } else { "reject" }),
            };
            for k in ["findings", "resolved", "rationale"] {
                entry[k] = doc.get(k).cloned().unwrap_or(Value::Null);
            }
        }
        Err(why) => entry["unread"] = json!(why),
    }
    Ok(entry)
}

/// A delivery's `revision_response` artifact, the worker's reply item by item to the findings it
/// answers, or null.
fn reply_of(sub: &Value) -> Value {
    sub["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["kind"] == "revision_response")
        .map_or(
            Value::Null,
            |a| json!({"submission": sub["id"], "items": a["details"]["items"]}),
        )
}

/// Each review round of a loop, as `workflow status` lists its review steps, with what every
/// live review submission of that round recommended and, as `worker_reply`, the worker's reply
/// to its findings: the reply on the delivery after the round's, deliveries taken in order.
fn loop_rounds(
    tm: &TaskMarket,
    r: &Run,
    work_subs: &[Value],
    limit: Duration,
) -> Result<Vec<Value>, Refusal> {
    let last = r.work.as_deref().unwrap_or_default();
    let mut deliveries: Vec<(String, Value)> = Vec::new();
    for t in &r.works {
        let mut subs = if t == last {
            work_subs.to_vec()
        } else {
            task_and_entries(tm, t, limit)?.1
        };
        subs.sort_by(|a, b| a["submittedAt"].as_str().cmp(&b["submittedAt"].as_str()));
        deliveries.extend(subs.into_iter().map(|s| (t.clone(), s)));
    }
    let mut rounds = Vec::new();
    for (i, step) in r.reviews.iter().enumerate() {
        let task = step["taskId"].as_str().filter(|t| !t.starts_with('-'));
        let mut reviews = Vec::new();
        if let Some(t) = task {
            let (_, subs) = task_and_entries(tm, t, limit)?;
            for sub in subs.iter().filter(|s| s["rejectedAt"].is_null()) {
                reviews.push(round_entry(tm, t, sub, limit)?);
            }
        }
        let reviewed = deliveries.get(i);
        let next = deliveries.get(i + 1);
        rounds.push(json!({
            "round": i + 1, "market_round": step["round"], "review_task": task,
            "status": step["status"], "step_verdict": step["verdict"],
            "auto_accept": step.get("autoAccept"),
            "work_task": reviewed.map(|(t, _)| t),
            "head": reviewed.map_or(Value::Null, |(_, s)| super::pull_request(s)["head"].clone()),
            "reviews": reviews, "worker_reply": next.map_or(Value::Null, |(_, s)| reply_of(s)),
        }));
    }
    Ok(rounds)
}

/// The worker's reply, item by item, to the last revision's findings: the `revision_response`
/// artifact of its latest live entry, or null.
fn revision_response(subs: &[Value]) -> Value {
    live(subs).map_or(Value::Null, reply_of)
}

/// What collect adds for a loop: every round, the work task's revision feedback and the
/// worker's reply to it.
fn loop_view(
    tm: &TaskMarket,
    r: &Run,
    task: &Value,
    subs: &[Value],
    limit: Duration,
) -> Result<Value, Refusal> {
    Ok(json!({
        "review_rounds": loop_rounds(tm, r, subs, limit)?,
        "revision_feedback": task.get("revisionFeedback").cloned().unwrap_or(Value::Null),
        "revision_response": revision_response(subs),
    }))
}

fn with_loop(mut reply: Value, extra: Option<Value>) -> Value {
    if let Some(Value::Object(o)) = extra {
        for (k, v) in o {
            reply[k] = v;
        }
    }
    reply
}

/// A recommendation as a review: no winner is a reject, one with the whole reward an approve of
/// it, anything else a split.
fn verdict_of(pairs: &[(String, u64)]) -> (&'static str, Value) {
    match pairs {
        [] => ("reject", Value::Null),
        [(s, FULL_SHARE)] => ("approve", json!(s)),
        _ => ("partial", Value::Null),
    }
}

/// The panel's review: each listed member's latest recommendation, whether it entered the work,
/// and its counted record; and the agreement of at least `quorum` members who didn't enter the
/// work on the same winners and shares, if there is one.
fn panel_review(
    tm: &TaskMarket,
    policy: &Value,
    r: &Run,
    work_subs: &[Value],
    review_subs: &[Value],
    p: &Value,
    limit: Duration,
) -> Result<Value, Refusal> {
    let wallets: Vec<&str> = policy["reviewers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let quorum = policy["quorum"].as_u64().unwrap_or(wallets.len() as u64);
    let worker_of = |sub: &str| {
        work_subs
            .iter()
            .find(|s| s["id"] == sub)
            .map_or(Value::Null, |s| s["workerAddress"].clone())
    };
    let winners = |pairs: &[(String, u64)]| -> Value {
        pairs
            .iter()
            .map(|(s, share)| json!({"submission": s, "worker": worker_of(s), "share": share}))
            .collect()
    };
    let mine = |w: &str, s: &Value| lower(&s["workerAddress"]).as_deref() == Some(w);
    let mut members = Vec::new();
    let mut votes: Vec<(String, Vec<(String, u64)>)> = Vec::new();
    for wallet in &wallets {
        let w = wallet.to_ascii_lowercase();
        let latest = review_subs
            .iter()
            .filter(|s| mine(&w, s) && s["rejectedAt"].is_null())
            .max_by(|a, b| a["submittedAt"].as_str().cmp(&b["submittedAt"].as_str()));
        // Any entry, rejected or not, disqualifies, as for a single reviewer.
        let entered = work_subs.iter().any(|s| mine(&w, s));
        let read = match (latest, r.review.as_deref()) {
            (Some(s), Some(task)) => match recommendation(tm, task, s, limit) {
                Err(u) => Err(u.said()?),
                Ok(p) => match p
                    .iter()
                    .find(|(id, _)| !work_subs.iter().any(|s| s["id"] == id.as_str()))
                {
                    Some((id, _)) => {
                        Err(format!("it names {id}, which isn't an entry on the work"))
                    }
                    None => Ok(p),
                },
            },
            _ => Err("it delivered no review".to_string()),
        };
        let (pairs, no_vote) = match read {
            Ok(p) => (Some(p), None),
            Err(why) => (None, Some(why)),
        };
        let (verdict, submission) = pairs.as_deref().map_or(("none", Value::Null), verdict_of);
        if let (Some(pairs), false) = (&pairs, entered) {
            votes.push(((*wallet).to_string(), pairs.clone()));
        }
        members.push(json!({
            "reviewer": wallet, "review_submission": latest.map(|s| s["id"].clone()),
            "verdict": verdict, "submission": submission, "no_vote": no_vote,
            "winners": pairs.as_deref().map(winners), "entered": entered,
            "trust": trust_or_unread(tm, wallet, limit)?,
        }));
    }
    let agreement = votes
        .iter()
        .map(|(_, pairs)| {
            let who: Vec<&str> = votes
                .iter()
                .filter(|(_, other)| other == pairs)
                .map(|(w, _)| w.as_str())
                .collect();
            (pairs, who)
        })
        .filter(|(_, who)| who.len() as u64 >= quorum)
        .max_by_key(|(_, who)| who.len())
        .map_or(Value::Null, |(pairs, who)| {
            let (verdict, submission) = verdict_of(pairs);
            json!({"members": who, "verdict": verdict, "submission": submission,
                   "winners": winners(pairs)})
        });
    let auto_accept = r
        .reviews
        .last()
        .map_or(Value::Null, |s| s["autoAccept"].clone());
    Ok(json!({
        "quorum": quorum, "wallets": wallets, "auto_accept": auto_accept,
        "proposal": if p.is_null() { Value::Null } else { json!({"id": p["proposalId"], "status": p["status"]}) },
        "members": members, "agreement": agreement,
    }))
}

fn collect_panel(
    tm: &TaskMarket,
    run: &str,
    r: Run,
    request: &Value,
    looping: bool,
    limit: Duration,
) -> Reply {
    let mut m = run_market(&r);
    let Some(work) = r.work.clone() else {
        return Ok(json!({
            "state": "open", "deliverable": null, "submissions": [], "review": null,
            "payout": null, "reviewer_trust": null, "payout_mode": "confirm", "market": m,
        }));
    };
    let (task, subs) = task_and_entries(tm, &work, limit)?;
    let p = proposal(tm, run, &work, limit)?;
    let review_subs = match &r.review {
        Some(id) => task_and_entries(tm, id, limit)?.1,
        None => Vec::new(),
    };
    let panel = panel_review(tm, &request["review"], &r, &subs, &review_subs, &p, limit)?;
    let looped = if looping {
        Some(loop_view(tm, &r, &task, &subs, limit)?)
    } else {
        None
    };
    let won = panel["agreement"]["submission"]
        .as_str()
        .map(str::to_string)
        .or_else(|| super::winner(&task, &subs));
    let (submissions, deliverable) = entries(&subs, won.as_deref());
    m["work"] = market(&task);
    if !p.is_null() {
        m["proposal"] = json!({"id": p["proposalId"], "status": p["status"], "kind": p["kind"],
                               "task": p["taskId"], "winners": p["accept"]["winners"],
                               "reason": p["reason"]});
    }
    let mut paid = payout(&task, token(&tm.network)?);
    if paid.is_null() && p.is_object() {
        paid = proposed(&p);
    }
    Ok(with_loop(
        json!({
            "state": work_state(&task, &r, request)?,
            "deliverable": deliverable,
            "submissions": submissions,
            "review": null,
            "panel": panel,
            "payout": paid,
            "reviewer_trust": null,
            "payout_mode": "confirm",
            "market": m,
        }),
        looped,
    ))
}

/// Only the work task's state and payout, for confirm to verify a payout it sent.
fn collect_payout(tm: &TaskMarket, r: &Run, limit: Duration) -> Reply {
    let m = run_market(r);
    let Some(work) = &r.work else {
        return Err(Refusal::new("the workflow run has no work task"));
    };
    let task = read(tm, &["task", "get", work], limit)?;
    Ok(json!({
        "state": state_of(&task)?, "deliverable": null, "submissions": [], "review": null,
        "payout": payout(&task, token(&tm.network)?), "reviewer_trust": null,
        "payout_mode": "confirm", "market": m,
    }))
}

pub(super) fn collect(tm: &TaskMarket, run: &str, request: &Value, limit: Duration) -> Reply {
    let r = read_run(tm, run, request, limit)?;
    if request["payout_only"] == true {
        return collect_payout(tm, &r, limit);
    }
    let ranking = if ranked::is_ranked(request) {
        Some(ranked::view(tm, run, &r, &request["review"], limit)?)
    } else {
        None
    };
    let mut reply = collect_work(tm, run, r, request, limit)?;
    if let Some(rk) = ranking {
        reply["ranking"] = rk;
    }
    Ok(reply)
}

fn collect_work(tm: &TaskMarket, run: &str, r: Run, request: &Value, limit: Duration) -> Reply {
    let policy = &request["review"];
    // The runner accepts a loop's reviews, so a delivered one is never offered to podio.
    let looping = request["review_loop"].is_object();
    if policy["reviewer"] == "panel" {
        return collect_panel(tm, run, r, request, looping, limit);
    }
    let mut m = run_market(&r);
    let Some(work) = r.work.clone() else {
        return Ok(json!({
            "state": "open", "deliverable": null, "submissions": [], "review": null,
            "payout": null, "reviewer_trust": null, "payout_mode": "confirm", "market": m,
        }));
    };
    let (task, subs) = task_and_entries(tm, &work, limit)?;
    let p = proposal(tm, run, &work, limit)?;
    let (review_task, review_subs) = match &r.review {
        Some(id) => {
            let (t, s) = task_and_entries(tm, id, limit)?;
            (t, s)
        }
        None => (Value::Null, Vec::new()),
    };
    let by_id = |id: &str| review_subs.iter().find(|s| s["id"] == id);
    let reviewer = p["reviewSubmissionId"]
        .as_str()
        .and_then(by_id)
        .and_then(|s| s["workerAddress"].as_str())
        .or_else(|| review_task["winningSubmission"]["workerAddress"].as_str())
        .filter(|_| !p.is_null())
        .map(str::to_string);
    let review = review_of(&p, reviewer.as_deref());
    let delivered = if p.is_null() && review_task["status"] != "completed" && !looping {
        live(&review_subs)
    } else {
        None
    };
    if let (Some(s), Some(id)) = (delivered, &r.review) {
        m["review_delivered"] =
            json!({"task": id, "submission": s["id"], "worker": s["workerAddress"]});
    }
    let read = reviewer.or_else(|| {
        delivered
            .and_then(|s| s["workerAddress"].as_str())
            .map(str::to_string)
    });
    let reviewer_trust = match read {
        Some(rv) => trust_or_unread(tm, &rv, limit)?,
        None => Value::Null,
    };
    let won = review["submission"]
        .as_str()
        .map(str::to_string)
        .or_else(|| super::winner(&task, &subs));
    let (submissions, deliverable) = entries(&subs, won.as_deref());
    m["work"] = market(&task);
    if !p.is_null() {
        m["proposal"] = json!({"id": p["proposalId"], "status": p["status"], "kind": p["kind"],
                               "task": p["taskId"], "winners": p["accept"]["winners"],
                               "reason": p["reason"]});
    }
    let mut paid = payout(&task, token(&tm.network)?);
    if paid.is_null() && p.is_object() {
        paid = proposed(&p);
    }
    let looped = if looping {
        Some(loop_view(tm, &r, &task, &subs, limit)?)
    } else {
        None
    };
    Ok(with_loop(
        json!({
            "state": work_state(&task, &r, request)?,
            "deliverable": deliverable,
            "submissions": submissions,
            "review": review,
            "payout": paid,
            "reviewer_trust": reviewer_trust,
            "payout_mode": "confirm",
            "market": m,
        }),
        looped,
    ))
}

fn mismatch(message: String, detail: Value) -> Refusal {
    let mut detail = detail;
    detail["reason"] = json!(PAYOUT_MISMATCH);
    Refusal { message, detail }
}

/// Confirms the run's payout proposal, as the project owner, once it is exactly the accept podio
/// checked: the whole reward to the reviewed submission's worker.
pub(super) fn confirm(tm: &TaskMarket, run: &str, request: &Value, limit: Duration) -> Reply {
    let r = read_run(tm, run, request, limit)?;
    if request["settle_chain"] == true {
        return Ok(settle_chain(tm, run, &r, request, limit));
    }
    if request["entries_payout"] == true {
        return ranked::confirm_payout(tm, run, &r, request, limit);
    }
    let work = r
        .work
        .ok_or_else(|| Refusal::new("the workflow run has no work task yet; nothing was sent"))?;
    let p = proposal(tm, run, &work, limit)?;
    let id = p["proposalId"].as_str().unwrap_or_default().to_string();
    let mut confirmed = Value::Null;
    match p["status"].as_str() {
        Some("confirmed" | "auto_paid" | "accepted_by_owner") => {}
        Some("pending") => {
            let ok = p["kind"] == "payout"
                && lower(&p["accept"]["taskId"]).as_deref()
                    == Some(work.to_ascii_lowercase().as_str())
                && sole_winner(&p).is_some_and(|w| {
                    w["submissionId"] == request["submission"]
                        && lower(&w["worker"]) == lower(&request["worker"])
                });
            if !ok {
                return Err(mismatch(
                    format!(
                        "payout proposal {id} would send {}, not the whole reward to submission {} \
                         of {}; nothing was sent",
                        p["accept"], request["submission"], request["worker"]
                    ),
                    json!({"proposal": p}),
                ));
            }
            confirmed = cli(
                tm,
                &["workflow", "payout", "confirm", &id],
                request["idempotency_key"].as_str(),
                limit,
            )?;
        }
        other => {
            return Err(Refusal {
                message: format!(
                "the run has no pending payout proposal for its work task ({}); nothing was sent",
                other.unwrap_or("none")
            ),
                detail: p,
            })
        }
    }
    let task = read(tm, &["task", "get", &work], limit)?;
    let paid = payout(&task, token(&tm.network)?);
    Ok(json!({
        "state": state_of(&task)?,
        "ref": paid["ref"],
        "payout": paid,
        "market": {"proposal": id, "confirm": confirmed, "status": task["status"]},
    }))
}

/// Settles the reward each earlier work task of a paid chain still holds, never touching the
/// paid last task: each write under a key derived from the request's and the task, so a retry
/// repeats none and skips a task already settled. A task that can't be settled is reported in
/// `unsettled`, and the rest are still sent.
fn settle_chain(tm: &TaskMarket, run: &str, r: &Run, request: &Value, limit: Duration) -> Value {
    let key = request["idempotency_key"].as_str();
    let mut chained = Vec::new();
    let mut unsettled = Vec::new();
    for work in r.works.iter().filter(|t| Some(*t) != r.work.as_ref()) {
        let settled = plan_tasks(tm, run, [work], limit)
            .and_then(|plan| settle_earlier(tm, &plan, key, limit));
        match settled {
            Ok(done) => chained.extend(done),
            Err(e) => unsettled.push(json!({"task": work, "error": e.message, "detail": e.detail})),
        }
    }
    json!({"state": "accepted", "chained": chained, "unsettled": unsettled})
}

/// Accepts the review step's delivered submission, as the project owner: the reviewer is paid
/// and the market turns its recommendation into the work task's payout proposal.
pub(super) fn accept_review(tm: &TaskMarket, run: &str, request: &Value, limit: Duration) -> Reply {
    let r = read_run(tm, run, request, limit)?;
    let review = r
        .review
        .ok_or_else(|| Refusal::new("the workflow run has no review task yet; nothing was sent"))?;
    let (_, subs) = task_and_entries(tm, &review, limit)?;
    let sub = request["submission"].as_str().unwrap_or_default();
    let worker = request["worker"].as_str().unwrap_or_default();
    let delivered = live(&subs).filter(|s| {
        s["id"] == sub
            && lower(&s["workerAddress"]).as_deref() == Some(worker.to_ascii_lowercase().as_str())
    });
    if delivered.is_none() || sub.starts_with('-') || worker.starts_with('-') {
        return Err(Refusal::new(format!(
            "review submission {sub} by {worker} isn't the review task's live entry; nothing was sent"
        )));
    }
    let accepted = cli(
        tm,
        &[
            "task",
            "accept",
            &review,
            "--submission",
            sub,
            "--worker",
            worker,
        ],
        request["idempotency_key"].as_str(),
        limit,
    )?;
    Ok(
        json!({"state": "accepted", "ref": accepted["txHash"], "market": {"review_task": review, "accept": accepted}}),
    )
}

/// The run's pending refund of the work task, when it rejects exactly the live entries.
fn refund_of(
    tm: &TaskMarket,
    run: &str,
    work: &str,
    live: &[&Value],
    limit: Duration,
) -> Result<Value, Refusal> {
    let p = proposal(tm, run, work, limit)?;
    let id = p["proposalId"].as_str().unwrap_or_default();
    if p["kind"] != "refund" || p["status"] != "pending" || id.is_empty() || id.starts_with('-') {
        return Err(Refusal {
            message: format!(
                "the review rejects work task {work}, but the run has no pending refund for it; \
                 nothing was sent"
            ),
            detail: json!({"proposal": p}),
        });
    }
    let pair = |worker: &Value, sub: &Value| (lower(worker), sub.as_str().map(str::to_string));
    let mut want: Vec<_> = live
        .iter()
        .map(|s| pair(&s["workerAddress"], &s["id"]))
        .collect();
    let mut got: Vec<_> = p["refund"]["rejects"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| pair(&x["worker"], &x["submissionId"]))
        .collect();
    want.sort();
    got.sort();
    let ours = lower(&p["refund"]["taskId"]).as_deref() == Some(work.to_ascii_lowercase().as_str());
    if !ours || want != got || got.iter().any(|(w, s)| w.is_none() || s.is_none()) {
        return Err(mismatch(
            format!(
                "refund proposal {id} rejects {}, not the live entries of work task {work}; \
                 nothing was sent",
                p["refund"]
            ),
            json!({"proposal": p}),
        ));
    }
    Ok(p)
}

/// How a work task a loop chained past is settled while it still holds the reward: refunded
/// through the run's refund proposal for it when it holds live entries, else cancelled.
enum Earlier {
    Refund(String, String),
    Cancel(String),
}

/// A work task's statuses that hold no reward any more.
const TASK_ENDED: [&str; 3] = ["completed", "cancelled", "expired"];

/// What settles each of `works` that still holds its reward, checked before anything is sent.
fn plan_tasks<'a>(
    tm: &TaskMarket,
    run: &str,
    works: impl IntoIterator<Item = &'a String>,
    limit: Duration,
) -> Result<Vec<Earlier>, Refusal> {
    let mut plan = Vec::new();
    for work in works {
        let (task, subs) = task_and_entries(tm, work, limit)?;
        if TASK_ENDED.contains(&task["status"].as_str().unwrap_or_default()) {
            continue;
        }
        let live: Vec<&Value> = subs.iter().filter(|s| s["rejectedAt"].is_null()).collect();
        if live.is_empty() {
            plan.push(Earlier::Cancel(work.clone()));
        } else {
            let p = refund_of(tm, run, work, &live, limit).map_err(|e| {
                if e.detail["reason"].is_string() {
                    return e;
                }
                Refusal {
                    message: format!(
                        "work task {work} holds a live delivery and the run has no pending refund \
                         for it, so podio can't refund it: it must be settled on the market first \
                         (the delivery accepted or rejected there); nothing was sent"
                    ),
                    detail: e.detail,
                }
            })?;
            let id = p["proposalId"].as_str().unwrap_or_default().to_string();
            plan.push(Earlier::Refund(work.clone(), id));
        }
    }
    Ok(plan)
}

/// What settles each work task before the run's last.
fn earlier_tasks(
    tm: &TaskMarket,
    run: &str,
    r: &Run,
    limit: Duration,
) -> Result<Vec<Earlier>, Refusal> {
    plan_tasks(
        tm,
        run,
        r.works.iter().filter(|t| Some(*t) != r.work.as_ref()),
        limit,
    )
}

/// Settles the chained work tasks `plan` names, each write under its own key derived from `key`
/// and the task, so a retry repeats none.
fn settle_earlier(
    tm: &TaskMarket,
    plan: &[Earlier],
    key: Option<&str>,
    limit: Duration,
) -> Result<Vec<Value>, Refusal> {
    plan.iter()
        .map(|e| match e {
            Earlier::Refund(work, id) => {
                let sent = cli(
                    tm,
                    &["workflow", "payout", "confirm", id],
                    key_for(key, &format!("work refund {work}")).as_deref(),
                    limit,
                )?;
                Ok(json!({"task": work, "proposal": id, "refund": sent}))
            }
            Earlier::Cancel(work) => {
                let sent = cli(
                    tm,
                    &["task", "cancel", work],
                    key_for(key, &format!("work cancel {work}")).as_deref(),
                    limit,
                )?;
                Ok(json!({"task": work, "cancel": sent}))
            }
        })
        .collect()
}

/// Cancels the run, then refunds its work task while it is still open. An open work task with
/// live entries is refunded only by confirming the run's refund proposal, after a reject review.
/// A loop that chained work tasks has each earlier one still holding its reward refunded too,
/// every check made before the first write; and since the runner may have chained another task
/// before it saw the cancel, the run is read again after it and any task that appeared is settled
/// as well.
pub(super) fn cancel(tm: &TaskMarket, run: &str, request: &Value, limit: Duration) -> Reply {
    let key = request["idempotency_key"].as_str();
    let r = read_run(tm, run, request, limit)?;
    if r.view["run"]["status"] == "cancelled" {
        let plan = plan_tasks(tm, run, &r.works, limit)?;
        let chained = settle_earlier(tm, &plan, key, limit)?;
        let reference = chained
            .iter()
            .rev()
            .find_map(|c| {
                c["refund"]["txHash"]
                    .as_str()
                    .or(c["cancel"]["txHash"].as_str())
            })
            .map(str::to_string);
        return Ok(json!({"state": "cancelled", "ref": reference,
                         "market": {"run": "already cancelled", "chained": chained}}));
    }
    let plan = earlier_tasks(tm, run, &r, limit)?;
    let mut open_work = false;
    let mut final_refund = None;
    if let Some(work) = &r.work {
        let (task, subs) = task_and_entries(tm, work, limit)?;
        let live: Vec<&Value> = subs.iter().filter(|s| s["rejectedAt"].is_null()).collect();
        let open = !TASK_ENDED.contains(&task["status"].as_str().unwrap_or_default());
        if !live.is_empty() && open && request["review"]["verdict"] == "reject" {
            let p = refund_of(tm, run, work, &live, limit)?;
            final_refund = Some(p["proposalId"].as_str().unwrap_or_default().to_string());
        } else if !live.is_empty() && open {
            return Err(Refusal::new(format!(
                "work task {work} has {} live entries, and the market refunds it only once \
                 they are settled or rejected; nothing was sent",
                live.len()
            )));
        }
        open_work = open;
    }
    let mut chained = settle_earlier(tm, &plan, key, limit)?;
    if let Some(id) = final_refund {
        let refunded = cli(
            tm,
            &["workflow", "payout", "confirm", &id],
            key_for(
                key,
                &format!("work refund {}", r.work.as_deref().unwrap_or_default()),
            )
            .as_deref(),
            limit,
        )?;
        let mut market = json!({"proposal": id, "refund": refunded});
        if !chained.is_empty() {
            market["chained"] = json!(chained);
        }
        return Ok(json!({"state": "cancelled", "ref": refunded["txHash"], "market": market}));
    }
    let stopped = cli(tm, &["workflow", "cancel", run], key, limit)?;
    let mut refund = Value::Null;
    if let Some(work) = &r.work {
        if open_work {
            refund = cli(
                tm,
                &["task", "cancel", work],
                key_for(key, &format!("work cancel {work}")).as_deref(),
                limit,
            )?;
        }
    }
    let after = run_of_view(cli(tm, &["workflow", "status", run], None, limit)?, request)?;
    let fresh: Vec<&String> = after
        .works
        .iter()
        .filter(|t| !r.works.contains(t))
        .collect();
    if !fresh.is_empty() {
        let names = fresh
            .iter()
            .map(|t| t.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let late = plan_tasks(tm, run, fresh, limit).map_err(|e| Refusal {
            message: format!(
                "the run was cancelled, but it had chained work task {names}, which can't be \
                 settled yet: {}; run cancel again once it can",
                e.message
            ),
            detail: e.detail,
        })?;
        chained.extend(settle_earlier(tm, &late, key, limit)?);
    }
    let reference = refund["txHash"].as_str().or(stopped["txHash"].as_str());
    let mut market = json!({"run": stopped, "work": refund});
    if !chained.is_empty() {
        market["chained"] = json!(chained);
    }
    Ok(json!({"state": "cancelled", "ref": reference, "market": market}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(extra: Value) -> Value {
        let mut p = json!({"class": "standard", "reviewer": "any",
            "floor": {"min_completed_jobs": 5, "min_rating": 3.0},
            "require_track_record": {"minCompletedJobs": 5, "minRating": 3.0}});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    }

    #[test]
    fn the_review_step_takes_an_eligible_reviewer_at_the_class_floor() {
        assert_eq!(
            eligible(&policy(json!({}))).unwrap(),
            json!({"kind": "eligible", "requireTrackRecord": {"minCompletedJobs": 5, "minRating": 3.0}})
        );
        let under = eligible(&policy(
            json!({"require_track_record": {"minCompletedJobs": 4, "minRating": 3.0}}),
        ))
        .unwrap_err();
        assert_eq!(under.detail["reason"], REVIEWER_BELOW_FLOOR, "{under:?}");
        let none = eligible(&policy(json!({"require_track_record": null}))).unwrap_err();
        assert_eq!(none.detail["reason"], REVIEWER_BELOW_FLOOR, "{none:?}");
    }

    #[test]
    fn a_panel_is_sized_as_the_market_takes_it() {
        let w = |n: u8| format!("0x{n:040x}");
        let panel = |wallets: Vec<String>, quorum: Value| {
            panel_shape(&policy(
                json!({"reviewer": "panel", "reviewers": wallets, "quorum": quorum}),
            ))
        };
        assert_eq!(
            panel(vec![w(1), w(2), w(3)], json!(2)).unwrap(),
            (vec![w(1), w(2), w(3)], 2)
        );
        assert_eq!(panel(vec![w(1), w(2), w(3)], Value::Null).unwrap().1, 3);
        let low = panel(vec![w(1), w(2), w(3)], json!(1)).unwrap_err();
        assert!(low.message.contains("takes 2 to 3"), "{}", low.message);
        let even = panel(vec![w(1), w(2), w(3), w(4)], json!(2)).unwrap_err();
        assert!(even.message.contains("takes 3 to 4"), "{}", even.message);
        let one = panel(vec![w(1)], json!(1)).unwrap_err();
        assert!(one.message.contains("takes 2 to 10"), "{}", one.message);
        let many = panel((1..=11).map(w).collect(), json!(6)).unwrap_err();
        assert!(many.message.contains("has 11"), "{}", many.message);
        let twice = panel(
            vec![w(1), w(1).to_uppercase().replace("0X", "0x")],
            json!(2),
        );
        assert!(twice.unwrap_err().message.contains("twice"));
        let odd = panel_shape(&policy(
            json!({"reviewer": "panel", "reviewers": [w(1), 7, w(3)], "quorum": 2}),
        ))
        .unwrap_err();
        assert!(odd.message.contains("isn't a wallet"), "{}", odd.message);
        for q in [json!(0), json!("2"), json!(2.5), json!(-1)] {
            let e = panel(vec![w(1), w(2), w(3)], q.clone()).unwrap_err();
            assert!(e.message.contains("positive whole"), "{q}: {}", e.message);
        }
        let bad = panel(vec![w(1), "alice".into()], json!(2)).unwrap_err();
        assert!(bad.message.contains("not a 0x wallet"), "{}", bad.message);
    }

    #[test]
    fn a_recommendation_reads_its_payout_in_order() {
        let doc = json!({"payout": [{"submissionId": "s2", "share": 4000},
                                    {"submissionId": "s1", "share": 6000}], "ranking": ["s1"]});
        let pairs = vec![("s1".to_string(), 6000), ("s2".to_string(), 4000)];
        assert_eq!(payout_pairs(&doc.to_string()), Ok(pairs));
        assert_eq!(payout_pairs(r#"{"payout": []}"#), Ok(vec![]));
        assert!(payout_pairs(r#"{"payout": [{"share": 1}]}"#).is_err());
        assert!(payout_pairs("not json").unwrap_err().contains("isn't JSON"));
        assert!(payout_pairs("{}").unwrap_err().contains("no payout"));
        let short = payout_pairs(r#"{"payout": [{"submissionId": "s1", "share": 9000}]}"#);
        assert!(short.unwrap_err().contains("total 9000"));
        assert_eq!(
            verdict_of(&[("s1".into(), FULL_SHARE)]),
            ("approve", json!("s1"))
        );
        assert_eq!(verdict_of(&[]).0, "reject");
        assert_eq!(verdict_of(&[("s1".into(), 5000)]).0, "partial");
    }

    #[test]
    fn a_proposal_is_a_review_only_with_one_whole_winner() {
        let p = |winners: Value, kind: &str| json!({"status": "pending", "kind": kind, "accept": {"winners": winners}});
        let one = p(
            json!([{"submissionId": "s1", "worker": "0xa", "share": 10000}]),
            "payout",
        );
        assert_eq!(review_of(&one, Some("0xr"))["verdict"], "approve");
        assert_eq!(review_of(&one, Some("0xr"))["submission"], "s1");
        let split = p(
            json!([{"submissionId": "s1", "share": 5000}, {"submissionId": "s2", "share": 5000}]),
            "payout",
        );
        assert_eq!(review_of(&split, Some("0xr"))["verdict"], "partial");
        assert_eq!(
            review_of(&p(json!([]), "refund"), Some("0xr"))["verdict"],
            "reject"
        );
        assert_eq!(review_of(&one, None), Value::Null);
        assert_eq!(
            review_of(&json!({"status": "unavailable"}), Some("0xr")),
            Value::Null
        );
    }
}
