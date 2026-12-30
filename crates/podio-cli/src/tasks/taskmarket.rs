//! The built-in Task Market provider: each adapter verb runs the Task Market CLI
//! (`<cli> --network <net> task ...`), which prints `{"ok":true,"data":...}` on stdout, or
//! `{"ok":false,"error":...}` on stderr and exits 1.

use std::process::Command;
use std::time::Duration;

use podio_contracts::task::Disclosure;
use podio_contracts::Task;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::adapter::{self, Refusal, Reply, Verb};
use super::strategy::TaskMarket;
use crate::messages::time;

mod workflow;

const DESCRIPTION_MAX: usize = 10_000;
const DECIMALS: usize = 6;
const MAX_HOURS: u64 = 365 * 24;

pub(crate) fn call(tm: &TaskMarket, verb: Verb, request: &Value, limit: Duration) -> Reply {
    // A project strategy's handle is its workflow run's id; a plain task's is the 0x task id.
    match (verb, run_of(request)) {
        (Verb::Dispatch, _)
            if tm.project.is_some() || request["posting"]["document"].is_object() =>
        {
            workflow::dispatch(tm, request, limit)
        }
        (Verb::Dispatch, _) => dispatch(tm, request, limit),
        (Verb::Status, Some(run)) => workflow::status(tm, run, request, limit),
        (Verb::Collect, Some(run)) => {
            workflow::collect(tm, run, request, limit).map_err(unreachable_at_collect)
        }
        (Verb::Confirm, Some(run)) => workflow::confirm(tm, run, request, limit),
        (Verb::Cancel, Some(run)) => workflow::cancel(tm, run, request, limit),
        (Verb::Revise, Some(_)) => Err(Refusal::new(
            "a project workflow's delivery is not sent back by podio; only a plain task's is",
        )),
        (Verb::AcceptReview, Some(run)) => workflow::accept_review(tm, run, request, limit),
        (Verb::Status, None) => status(tm, handle(request)?, limit),
        (Verb::Collect, None) => {
            collect(tm, handle(request)?, limit).map_err(unreachable_at_collect)
        }
        (Verb::Confirm, None) => confirm(tm, request, limit),
        (Verb::Cancel, None) => cancel(tm, request, limit),
        (Verb::Revise, None) => revise(tm, request, limit),
        (Verb::AcceptReview, None) => Err(Refusal::new(
            "only a project workflow's review step is accepted by podio; a plain task has none",
        )),
    }
}

/// A collect that couldn't reach the market after its retries, as a retryable refusal.
fn unreachable_at_collect(r: Refusal) -> Refusal {
    if !transient(&r) {
        return r;
    }
    Refusal {
        message: format!("the market couldn't be reached: {}", r.message),
        detail: with_reason(r.detail),
    }
}

fn with_reason(detail: Value) -> Value {
    let mut o = match detail {
        Value::Object(o) => o,
        Value::Null => Map::new(),
        body => Map::from_iter([("body".to_string(), body)]),
    };
    o.insert("reason".into(), json!(super::review::MARKET_UNREACHABLE));
    Value::Object(o)
}

fn run_of(request: &Value) -> Option<&str> {
    request["handle"].as_str().filter(|h| {
        h.len() == 36
            && h.bytes().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    })
}

fn handle(request: &Value) -> Result<&str, Refusal> {
    request
        .get("handle")
        .and_then(Value::as_str)
        .filter(|h| {
            h.starts_with("0x") && h.len() > 2 && h[2..].bytes().all(|b| b.is_ascii_hexdigit())
        })
        .ok_or_else(|| Refusal::new("a Task Market handle is a 0x task id"))
}

/// One CLI call: the envelope's `data`, or the failure envelope as the refusal.
fn cli(tm: &TaskMarket, args: &[&str], key: Option<&str>, limit: Duration) -> Reply {
    let (program, lead) = tm
        .cli
        .split_first()
        .ok_or_else(|| Refusal::new("strategies.<name>.cli is empty"))?;
    let mut cmd = Command::new(program);
    cmd.args(lead).args(["--network", &tm.network]).args(args);
    match key {
        Some(k) => cmd.env("TASKMARKET_IDEMPOTENCY_KEY", k),
        None => cmd.env_remove("TASKMARKET_IDEMPOTENCY_KEY"),
    };
    let what = format!(
        "taskmarket {}",
        args.iter().take(2).copied().collect::<Vec<_>>().join(" ")
    );
    let run = adapter::run(cmd, "", limit).map_err(|e| adapter::unrun(&what, &e))?;
    let envelope = |text: &str| {
        text.lines().rev().find_map(|l| {
            serde_json::from_str::<Value>(l.trim())
                .ok()
                .filter(Value::is_object)
        })
    };
    if let Some(ok) = envelope(&run.stdout).filter(|e| e["ok"] == true) {
        if run.success {
            return Ok(ok.get("data").cloned().unwrap_or(Value::Null));
        }
    }
    match envelope(&run.stderr).or_else(|| envelope(&run.stdout)) {
        Some(e) if e["ok"] == false => Err(Refusal {
            message: format!(
                "{what}: {}",
                e["error"].as_str().unwrap_or("failed without a message")
            ),
            detail: e,
        }),
        _ => Err(Refusal::new(format!(
            "{what} printed no result: {}",
            adapter::tail(if run.stderr.trim().is_empty() {
                &run.stdout
            } else {
                &run.stderr
            })
        ))),
    }
}

/// The payment token a Task Market network pays in; each has 6 decimals.
pub(crate) fn token(network: &str) -> Result<&'static str, Refusal> {
    match network {
        "base" | "base-sepolia" | "solana" | "solana-devnet" => Ok("USDC"),
        "tempo" | "tempo-testnet" => Ok("OUSD"),
        "robinhood" | "robinhood-testnet" => Ok("USDG"),
        other => Err(Refusal::new(format!(
            "podio doesn't know the payment token of Task Market network {other}"
        ))),
    }
}

/// `amount` in the payment token's base units, or None when it isn't a positive amount the token holds.
pub(crate) fn base_units(amount: &str) -> Option<u128> {
    let (whole, frac) = amount.split_once('.').unwrap_or((amount, ""));
    if whole.is_empty() || frac.len() > DECIMALS || !crate::settings::is_amount(amount) {
        return None;
    }
    let scaled = format!("{whole}{frac:0<DECIMALS$}");
    scaled.parse::<u128>().ok().filter(|&n| n > 0)
}

/// Payment-token base units as a decimal amount, without trailing zeros.
pub(crate) fn decimal(units: &str) -> Option<String> {
    if units.is_empty() || !units.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let padded = format!("{units:0>width$}", width = DECIMALS + 1);
    let (whole, frac) = padded.split_at(padded.len() - DECIMALS);
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let frac = frac.trim_end_matches('0');
    Some(if frac.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{frac}")
    })
}

fn shown(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:@+,".contains(&b))
    {
        arg.to_string()
    } else {
        Value::from(arg).to_string()
    }
}

/// The task as a worker reads it: the brief, then what it is judged against and how to deliver.
pub(crate) fn description(task: &Task) -> String {
    let mut d = format!("{}\n\n## Acceptance\n\n", task.brief.trim_end());
    for a in &task.acceptance {
        d.push_str(&format!("- {}: {}\n", a.id, a.text));
    }
    if !task.checks.is_empty() {
        d.push_str("\n## Checks\n\nEach must pass, run from the repo root unless a directory is named:\n\n");
        for c in &task.checks {
            let line: Vec<String> = c.command.iter().map(|a| shown(a)).collect();
            let at = c
                .cwd
                .as_ref()
                .map(|w| format!(" (in {w})"))
                .unwrap_or_default();
            d.push_str(&format!("- {}: `{}`{at}\n", c.id, line.join(" ")));
        }
    }
    d.push_str(&format!(
        "\n## Scope\n\nMay change: {}\n",
        task.touch.allow.join(", ")
    ));
    if !task.touch.deny.is_empty() {
        d.push_str(&format!(
            "Must not change: {}\n",
            task.touch.deny.join(", ")
        ));
    }
    d.push_str(&format!(
        "\n## Deliver\n\nOpen a pull request on https://github.com/{} against `{}`, starting from \
         commit {}, and submit it to this task as a pull_request artifact at its head commit.\n\n\
         podio task {} (attempt {})\n",
        task.repo, task.base.git_ref, task.base.commit, task.id, task.attempt
    ));
    d
}

fn hours(task: &Task, tm: &TaskMarket) -> Result<u64, Refusal> {
    let secs = match &task.deadline {
        Some(at) => {
            let left = time::parse(at)
                .ok_or_else(|| Refusal::new(format!("deadline {at} doesn't parse")))?
                - time::now();
            if left < 3600.0 {
                return Err(Refusal::new(format!(
                    "deadline {at} is less than an hour away; Task Market tasks run whole hours"
                )));
            }
            // Whole hours, rounded down, so the market closes before the deadline.
            (left / 3600.0).floor() as u64 * 3600
        }
        None => tm.duration,
    };
    let h = secs.div_ceil(3600).max(1);
    if h > MAX_HOURS {
        return Err(Refusal::new(format!(
            "a Task Market task runs at most {MAX_HOURS} hours"
        )));
    }
    Ok(h)
}

/// The line that ends a plain task's description and names the write that posted it. It is public,
/// so it holds a hash of the write key and not the key.
fn mark(task: &Task, key: &str) -> String {
    format!(
        "podio task {} (attempt {}), write {}\n",
        task.id,
        task.attempt,
        key_hash(key)
    )
}

fn key_hash(key: &str) -> String {
    let h = super::hex(&Sha256::digest(
        format!("podio write mark\n{key}").as_bytes(),
    ));
    h[..32].to_string()
}

/// Who a posting is from and where: the wallet the CLI signs with, and the network's chain.
fn poster(tm: &TaskMarket, limit: Duration) -> Result<Value, Refusal> {
    let b = read(tm, &["wallet", "balance"], limit)?;
    match (b["address"].as_str(), b["chainId"].as_u64()) {
        (Some(a), Some(c)) if !a.is_empty() => Ok(json!({"wallet": a, "chain": c})),
        _ => Err(Refusal::new(
            "taskmarket wallet balance answered without an address and a chain",
        )),
    }
}

fn same_wallet(a: &Value, b: &Value) -> bool {
    matches!((a.as_str(), b.as_str()), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
}

/// Refuses to act on an earlier posting under another wallet or chain than it was made with: the
/// market would take a repeat from another wallet for a new write, and its lists show no other's.
fn same_poster(tm: &TaskMarket, post: &Value, limit: Duration) -> Result<(), Refusal> {
    if !post["from"].is_object() {
        return Err(Refusal::new(
            "this reservation doesn't say which wallet posted it, so podio neither repeats it nor \
             looks for it",
        ));
    }
    let now = poster(tm, limit)?;
    if same_wallet(&now["wallet"], &post["from"]["wallet"]) && now["chain"] == post["from"]["chain"]
    {
        return Ok(());
    }
    Err(Refusal::new(format!(
        "it was posted by wallet {} on chain {}, and the Task Market CLI now uses {} on {}; \
         nothing was sent",
        post["from"]["wallet"].as_str().unwrap_or("?"),
        post["from"]["chain"],
        now["wallet"].as_str().unwrap_or("?"),
        now["chain"]
    )))
}

/// What one dispatch posts, checked before anything is sent.
struct Posting {
    task: Task,
    units: u128,
    text: String,
    hours: String,
}

fn posting(tm: &TaskMarket, request: &Value) -> Result<Posting, Refusal> {
    let task = Task::from_json(&request["task"].to_string())
        .map_err(|e| Refusal::new(format!("task: {e}")))?;
    if task.disclosure == Disclosure::Private {
        return Err(Refusal::new(
            "a private task never goes to an outsourced strategy (RFC-6 section 2)",
        ));
    }
    let reward = task
        .reward
        .as_ref()
        .ok_or_else(|| Refusal::new("a Task Market task needs a reward"))?;
    let paid_in = token(&tm.network)?;
    if reward.currency != paid_in {
        return Err(Refusal::new(format!(
            "Task Market on {} pays in {paid_in}; the task's reward is in {}",
            tm.network, reward.currency
        )));
    }
    let units = base_units(&reward.amount).ok_or_else(|| {
        Refusal::new(format!(
            "reward {}: a positive amount with at most {DECIMALS} decimals",
            reward.amount
        ))
    })?;
    if let Some(cap) = &tm.runner_cap {
        let cap_units = base_units(cap).unwrap_or(0);
        if units > cap_units {
            return Err(Refusal::new(format!(
                "reward {} {paid_in} is over the strategy's runner cap of {cap}",
                reward.amount
            )));
        }
    }
    if task.base.git_ref.contains([',', '=']) {
        return Err(Refusal::new("base.ref can't hold , or = on Task Market"));
    }
    let text = description(&task);
    if text.chars().count() > DESCRIPTION_MAX {
        return Err(Refusal::new(format!(
            "the rendered brief is over Task Market's {DESCRIPTION_MAX} characters; shorten it"
        )));
    }
    let hours = hours(&task, tm)?.to_string();
    Ok(Posting {
        task,
        units,
        text,
        hours,
    })
}

/// `task create`'s arguments for a plain task.
fn create_args(tm: &TaskMarket, request: &Value, post: &Posting) -> Vec<String> {
    let task = &post.task;
    let reward = task.reward.as_ref().expect("posting checks the reward");
    let accept = format!(
        "pull_request:required,repo={},baseBranch={}",
        task.repo, task.base.git_ref
    );
    let mut args: Vec<String> = [
        "task",
        "create",
        "--description",
        &post.text,
        "--reward",
        &reward.amount,
        "--duration",
        &post.hours,
        "--mode",
        "bounty",
        "--accept",
        &accept,
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    if let Some(e) = &tm.evaluator {
        args.extend(["--evaluator".to_string(), e.clone()]);
        if let Some(h) = &tm.appeal_window {
            args.extend(["--appeal-window".to_string(), h.clone()]);
        }
    }
    let floor = &request["review"]["track_record"];
    if let Some(n) = floor["minCompletedJobs"].as_u64() {
        args.extend(["--min-completed-jobs".to_string(), n.to_string()]);
    }
    if let Some(r) = floor["minRating"].as_f64() {
        args.extend(["--min-rating".to_string(), r.to_string()]);
    }
    args
}

/// What a dispatch would send, after every check it makes before sending, with nothing read from
/// or sent to the market.
pub(crate) fn dry_run(tm: &TaskMarket, request: &Value) -> Reply {
    if tm.project.is_some() {
        return workflow::dry_run(tm, request);
    }
    unranked(tm)?;
    let post = posting(tm, request)?;
    let command: Vec<String> = tm
        .cli
        .iter()
        .cloned()
        .chain(["--network".to_string(), tm.network.clone()])
        .chain(create_args(tm, request, &post))
        .collect();
    Ok(json!({
        "commands": [command], "network": tm.network, "project": null,
        "reward": decimal(&post.units.to_string()), "worst_case": decimal(&post.units.to_string()),
        "review_loop": null, "unchecked": [],
    }))
}

/// Refuses `entries` on a strategy that posts plain tasks: only a project run has steps to rank.
fn unranked(tm: &TaskMarket) -> Result<(), Refusal> {
    match tm.entries {
        Some(_) => Err(Refusal::new(
            "strategies.<name>.entries ranks competing entries in a project workflow run, and this \
             strategy's network names no project; set strategies.<name>.networks.<network>.project \
             or unset entries; nothing was posted",
        )),
        None => Ok(()),
    }
}

/// What a dispatch posts, after every check and market read it makes first and before any write.
/// A dispatch whose request carries it as `posting` sends exactly this.
pub(crate) fn plan(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    let mut post = unsigned(tm, request, limit)?;
    post["from"] = poster(tm, limit)?;
    Ok(post)
}

/// A posting without its poster.
fn unsigned(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    if tm.project.is_some() {
        return workflow::plan(tm, request, limit);
    }
    unranked(tm)?;
    let mut post = posting(tm, request)?;
    let mark = request["idempotency_key"]
        .as_str()
        .map(|k| mark(&post.task, k));
    if let Some(m) = &mark {
        marked(&mut post, m)?;
    }
    Ok(json!({
        "args": create_args(tm, request, &post),
        "units": post.units.to_string(), "hours": post.hours, "mark": mark,
    }))
}

/// Puts `mark` in place of the description's last line, which names the task and attempt.
fn marked(post: &mut Posting, mark: &str) -> Result<(), Refusal> {
    let end = post.text.trim_end().rfind('\n').map_or(0, |i| i + 1);
    post.text.truncate(end);
    post.text.push_str(mark);
    if post.text.chars().count() > DESCRIPTION_MAX {
        return Err(Refusal::new(format!(
            "the rendered brief is over Task Market's {DESCRIPTION_MAX} characters; shorten it"
        )));
    }
    Ok(())
}

/// The tasks `inbox` lists at most, newest first; it has no further page.
const INBOX_TASKS: usize = 50;
/// The waits between looks for a task the market has taken: it can take a moment to be listed.
const LISTED_BACKOFF: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(5)];

/// Whether the market refused a repeated write because the first one completed.
fn taken(r: &Refusal) -> bool {
    let d = &r.detail;
    d["status"] == 409
        && d["reason"] == "idempotency_key_reused"
        && d["intentStatus"] == "completed"
}

/// The tasks this posting made, by its poster and mark, among the wallet's newest, and whether the
/// list was full, so an older one may not be on it. The list covers every chain.
fn listed(
    tm: &TaskMarket,
    post: &Value,
    mark: &str,
    limit: Duration,
) -> Result<(Vec<String>, bool), Refusal> {
    same_poster(tm, post, limit)?;
    let most = INBOX_TASKS.to_string();
    let inbox = read(
        tm,
        &["inbox", "--tasks-sort", "newest", "--tasks-limit", &most],
        limit,
    )?;
    let tasks = inbox["asRequester"]
        .as_array()
        .ok_or_else(|| Refusal::new("taskmarket inbox answered without asRequester"))?;
    let mut ids: Vec<String> = tasks
        .iter()
        .filter(|t| {
            same_wallet(&t["requester"], &post["from"]["wallet"])
                && t["chainId"] == post["from"]["chain"]
                && ends_in(t, mark)
        })
        .filter_map(|t| t["id"].as_str().map(str::to_string))
        .collect();
    ids.sort();
    ids.dedup();
    Ok((ids, tasks.len() >= INBOX_TASKS))
}

fn ends_in(task: &Value, mark: &str) -> bool {
    task["description"]
        .as_str()
        .is_some_and(|d| d.lines().last() == Some(mark.trim_end()))
}

/// The id of the one task this posting made, or why podio doesn't have it: guessing between none
/// and several could follow another task.
fn find(tm: &TaskMarket, post: &Value, limit: Duration) -> Result<String, String> {
    let Some(mark) = post["mark"].as_str() else {
        return Err(
            "it was posted without podio's mark, so it has to be found by hand".to_string(),
        );
    };
    let mut waits = LISTED_BACKOFF.iter();
    loop {
        let (mut ids, full) = listed(tm, post, mark, limit)
            .map_err(|r| format!("this wallet's tasks can't be read: {}", r.message))?;
        match (ids.len(), waits.next()) {
            (1, _) => return Ok(ids.remove(0)),
            (0, Some(w)) => std::thread::sleep(*w),
            (0, None) => {
                return Err(format!(
                    "it isn't among the {}tasks this wallet posted{}",
                    if full { "50 newest " } else { "" },
                    if full {
                        "; an older one has to be found by hand"
                    } else {
                        " yet"
                    }
                ))
            }
            (n, _) => {
                return Err(format!(
                    "{n} tasks carry its mark ({}), and podio doesn't choose between them",
                    ids.join(", ")
                ))
            }
        }
    }
}

/// A posting too old to repeat, which podio looked for and doesn't have.
fn too_old(why: &str) -> Refusal {
    Refusal::new(format!(
        "podio first posted this too long ago to repeat it: the market may have forgotten the \
         write and would take a repeat for a second task. It only looked, and sent nothing: {why}"
    ))
}

/// What a dispatch answers for a plain task that is found rather than created.
fn posted_as(tm: &TaskMarket, post: &Value, handle: &str) -> Value {
    json!({
        "handle": handle, "state": "open",
        "market": {"network": tm.network, "reward": post["units"], "hours": post["hours"], "terms": null},
    })
}

/// What a dispatch answers for `handle`, once the market shows that this posting made it: the same
/// poster and reward, and podio's mark. A posting without a mark passes only when `vouched`.
pub(crate) fn verified(
    tm: &TaskMarket,
    post: &Value,
    handle: &str,
    vouched: bool,
    limit: Duration,
) -> Reply {
    let not = |why: String| Refusal::new(format!("{handle} isn't this task: {why}"));
    let from = if post["from"].is_object() {
        post["from"].clone()
    } else {
        poster(tm, limit)?
    };
    let mark = post["mark"].as_str();
    if mark.is_none() && !vouched {
        return Err(Refusal::new(
            "this task was posted without podio's mark, so podio can't tell it from another; pass \
             --reason with how you know",
        ));
    }
    if post["document"].is_object() {
        return workflow::verified(tm, post, handle, &from, limit);
    }
    let task = read(tm, &["task", "get", handle], limit)?;
    if !same_wallet(&task["requester"], &from["wallet"]) || task["chainId"] != from["chain"] {
        return Err(not(format!(
            "it was posted by {} on chain {}",
            task["requester"].as_str().unwrap_or("nobody"),
            task["chainId"]
        )));
    }
    if task["reward"] != post["units"] {
        return Err(not("its reward is another".into()));
    }
    if mark.is_some_and(|m| !ends_in(&task, m)) {
        return Err(not("its description doesn't end in podio's mark".into()));
    }
    // The market also takes a short code; what follows the task needs the id itself.
    let id = task["id"]
        .as_str()
        .filter(|i| i.starts_with("0x"))
        .ok_or_else(|| not("the market answers without its id".into()))?;
    Ok(json!({
        "handle": id, "state": state_of(&task)?,
        "market": {"network": tm.network, "reward": post["units"], "hours": post["hours"], "terms": null},
    }))
}

/// The posting a request carries, or the one planned for it now.
fn planned(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    match request.get("posting") {
        Some(p) if p.is_object() => Ok(p.clone()),
        _ => unsigned(tm, request, limit),
    }
}

fn dispatch(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    let mut post = planned(tm, request, limit)?;
    if request["repeat"] == true {
        same_poster(tm, &post, limit)?;
    }
    if request["look_only"] == true {
        let handle = find(tm, &post, limit).map_err(|why| too_old(&why))?;
        return Ok(posted_as(tm, &post, &handle));
    }
    let args: Vec<&str> = post["args"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let key = request["idempotency_key"].as_str();
    let sent = cli(tm, &args, key, limit);
    if let Err(r) = &sent {
        if taken(r) {
            if !request["posting"].is_object() {
                post["from"] = poster(tm, limit)?;
            }
            let handle = find(tm, &post, limit).map_err(|why| Refusal {
                message: format!("the market has already taken this task, but {why}"),
                detail: json!({"posted": true}),
            })?;
            return Ok(posted_as(tm, &post, &handle));
        }
    }
    let data = sent.map_err(|mut r| {
        if ["'--min-completed-jobs'", "'--min-rating'"]
            .iter()
            .any(|f| r.message.contains(&format!("unknown option {f}")))
        {
            r.message = format!(
                "this Task Market CLI can't set the worker's track-record floor \
                 (--min-completed-jobs, --min-rating), so nothing was posted; update the CLI, \
                 or unset the strategy's trust.worker_floor ({})",
                r.message
            );
            r.detail = json!({"sent": false});
        }
        r
    })?;
    let handle = data["taskId"]
        .as_str()
        .ok_or_else(|| Refusal {
            message: "taskmarket task create answered without a taskId".into(),
            detail: data.clone(),
        })?
        .to_string();
    Ok(json!({
        "handle": handle,
        "state": "open",
        "market": {"network": tm.network, "reward": post["units"], "hours": post["hours"], "terms": data["termsPreset"]},
    }))
}

fn count(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// The adapter state for a Task Market status (`TaskStatus` in its shared schemas).
fn state_of(task: &Value) -> Result<&'static str, Refusal> {
    let any_in = count(task, "submissionCount") > 0;
    Ok(match task["status"].as_str().unwrap_or("") {
        "open" | "claimed" | "worker_selected" if any_in => "submitted",
        "open" => "open",
        "claimed" | "worker_selected" => "working",
        "pending_approval" | "review" | "appealing" | "disputed" => "submitted",
        "completed" => "accepted",
        "expired" => "expired",
        "cancelled" => "cancelled",
        other => {
            return Err(Refusal {
                message: format!("Task Market status {other:?} isn't one podio knows"),
                detail: task.clone(),
            })
        }
    })
}

fn next(state: &str) -> &'static str {
    match state {
        "open" => "posted; waiting for a worker",
        "working" => "a worker is on it",
        "submitted" => "work is in; collect reads it",
        "accepted" => "a winner was chosen; collect reads the deliverable",
        "expired" => "the deadline passed; dispatch it again as the next attempt",
        _ => "cancelled; nothing more comes",
    }
}

fn market(task: &Value) -> Value {
    json!({
        "status": task["status"],
        "phase": task["phase"],
        "submissions": count(task, "submissionCount"),
        "expires": task["expiryTime"],
        "reference": task["referenceCode"],
        "reward": task["reward"],
    })
}

fn status(tm: &TaskMarket, handle: &str, limit: Duration) -> Reply {
    let task = read(tm, &["task", "get", handle], limit)?;
    let state = state_of(&task)?;
    Ok(json!({"state": state, "next": next(state), "market": market(&task)}))
}

fn pull_request(submission: &Value) -> Value {
    submission["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["kind"] == "pull_request")
        .find_map(|a| {
            let d = &a["details"];
            let repo = d["repo"].as_str()?;
            let url = d["url"].as_str()?;
            let head = d["headCommit"].as_str()?;
            let pr = json!({"repo": repo, "pr": url, "head": head});
            adapter::deliverable_ok(&pr).then_some(pr)
        })
        .unwrap_or(Value::Null)
}

fn lower(v: &Value) -> Option<String> {
    v.as_str().map(str::to_ascii_lowercase)
}

/// The winning submission's id: the primary award's, or else the latest from its worker.
fn winner(task: &Value, subs: &[Value]) -> Option<String> {
    let win = &task["winningSubmission"];
    if win.is_null() {
        return None;
    }
    if let Some(id) = win["submissionId"].as_str() {
        return Some(id.to_string());
    }
    let worker = lower(&win["workerAddress"])?;
    subs.iter()
        .filter(|s| lower(&s["workerAddress"]).as_deref() == Some(worker.as_str()))
        .filter(|s| s["rejectedAt"].is_null())
        .max_by(|a, b| a["submittedAt"].as_str().cmp(&b["submittedAt"].as_str()))
        .and_then(|s| s["id"].as_str().map(str::to_string))
}

/// The task's evaluator wallet, when one is assigned (the zero address is none).
fn evaluator(task: &Value) -> Option<&str> {
    named_evaluator(&task["evaluator"])
}

fn named_evaluator(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|e| !e.is_empty() && !e.trim_start_matches("0x").bytes().all(|b| b == b'0'))
}

/// Who gave the verdict: the market clears a task's evaluator once a rejection is final, and keeps it
/// in the verdict record.
fn effective_evaluator(task: &Value) -> Option<&str> {
    evaluator(task)
        .or_else(|| named_evaluator(&task["verdictRecord"]["evaluator"]))
        .or_else(|| named_evaluator(&task["strategy"]["evaluator"]))
}

/// Task Market's review step is the task's evaluator: its verdict, and the submission the award
/// chose. None until the evaluator has given a verdict.
fn review_of(task: &Value, won: Option<&str>) -> Value {
    match (effective_evaluator(task), task["verdictType"].as_str()) {
        (Some(reviewer), Some(verdict)) => json!({
            "reviewer": reviewer,
            "verdict": verdict.to_ascii_lowercase(),
            "submission": won,
        }),
        _ => Value::Null,
    }
}

/// Whether an evaluator's verdict is final, from `task get`: the market gives the appeal deadline
/// (`appealDeadline`) and window (`appealWindow`, seconds) but no verdict time, so the verdict
/// time is derived as their difference. The market finalizes a verdict by paying the award, so
/// the task is finalized once it is `completed` and `resolved` with a primary award settled
/// (`settlementTxHash`), at that award's `settledAt`. Final once finalized and the deadline has
/// passed; null with no verdict.
fn finality(task: &Value) -> Value {
    if effective_evaluator(task).is_none() || task["verdictType"].is_null() {
        return Value::Null;
    }
    let clock = |s: &str| crate::records::clock::parse(s);
    let deadline = task["appealDeadline"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            task["verdictRecord"]["appealDeadline"]
                .as_str()
                .filter(|s| !s.is_empty())
        });
    let window = task["appealWindow"].as_i64();
    let verdict_at = deadline
        .and_then(clock)
        .zip(window)
        .map(|(d, w)| crate::records::clock::iso(d - w));
    let award = task["awards"].as_array().and_then(|a| {
        a.iter()
            .find(|x| x["isPrimary"] == true)
            .or_else(|| a.first())
    });
    let settled = award.filter(|a| {
        a["settlementTxHash"]
            .as_str()
            .is_some_and(|h| !h.is_empty())
    });
    let finalized =
        (task["status"] == "completed" && task["phase"] == "resolved" && settled.is_some())
            || (task["status"] == "cancelled"
                && task["phase"] == "resolved"
                && task["verdictType"] == "REJECT");
    let passed = deadline
        .and_then(clock)
        .is_some_and(|d| crate::records::clock::now_secs() >= d);
    let seen = &task["workerVisibility"];
    json!({
        "final": finalized && passed,
        "verdict_at_derived": verdict_at, "appeal_window_secs": window,
        "appeal_deadline": deadline,
        "finalized": finalized,
        "finalized_at": settled.and_then(|a| a["settledAt"].as_str()).filter(|_| finalized),
        "appealPossible": seen["appealPossible"].as_bool().unwrap_or(false),
        "appeal_unavailable_reason": seen["appealUnavailableReason"],
        "submission_count": task["submissionCount"],
    })
}

/// The reviewer's record as Task Market counts it for track-record floors: `agents get`'s
/// `trackRecord`, rating out of 5 and null while too few requesters rated it. Null when the
/// market reports no `trackRecord`, so the floor isn't shown to be met.
fn trust_of(tm: &TaskMarket, reviewer: &str, limit: Duration) -> Reply {
    let stats = read(tm, &["agents", "get", reviewer], limit)?;
    let record = &stats["trackRecord"];
    let Some(completed_jobs) = record["completedJobs"].as_u64() else {
        return Ok(Value::Null);
    };
    let rating = record["rating"]
        .as_f64()
        .filter(|r| (0.0..=crate::settings::RATING_MAX).contains(r));
    Ok(json!({
        "completed_jobs": completed_jobs,
        "rating": rating,
        "source": "taskmarket agents get trackRecord",
        "market": {
            "trackRecord": record,
            "completedTasks": stats["completedTasks"],
            "averageRating": stats["averageRating"],
        },
    }))
}

/// The waits between the three tries of a market read.
const MARKET_READ_BACKOFF: [Duration; 2] = [Duration::from_millis(250), Duration::from_millis(750)];

/// The commands that only read the market; anything else is never tried again.
const READS: [&[&str]; 11] = [
    &["workflow", "list"],
    &["workflow", "runs"],
    &["wallet", "balance"],
    &["inbox"],
    &["workflow", "show"],
    &["agents", "get"],
    &["task", "get"],
    &["task", "submissions"],
    &["workflow", "status"],
    &["workflow", "payout", "list"],
    &["task", "download"],
];

fn is_read(args: &[&str]) -> bool {
    READS.iter().any(|r| args.starts_with(r))
}

/// One market read, tried again while the market can't be reached; a write runs once.
fn read(tm: &TaskMarket, args: &[&str], limit: Duration) -> Reply {
    if !is_read(args) {
        return cli(tm, args, None, limit);
    }
    retried(&MARKET_READ_BACKOFF, || cli(tm, args, None, limit))
}

/// `read`, tried again after each wait in `backoff` while the market can't be reached; a timeout
/// isn't tried again, so a stats read never waits more than one limit.
fn retried(backoff: &[Duration], mut read: impl FnMut() -> Reply) -> Reply {
    let mut waits = backoff.iter();
    loop {
        match read() {
            Err(r) if unreachable(&r) => match waits.next() {
                Some(w) => std::thread::sleep(*w),
                None => return Err(r),
            },
            done => return done,
        }
    }
}

/// A transport error or a 5xx: `detail.status`, or a status in an anchored form such as
/// `(502)`, `status 502` or `"code":502`, never a bare number that could be an amount or an
/// address.
fn unreachable(r: &Refusal) -> bool {
    static STATUS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#"(?i)(failed \((5\d\d|429)\)|status(?: code)?:? (5\d\d|429)\b|"code":\s*(5\d\d|429)\b)"#,
        )
            .expect("a valid pattern")
    });
    let m = r.message.to_ascii_lowercase();
    r.detail["status"]
        .as_u64()
        .is_some_and(|s| s == 429 || (500..600).contains(&s))
        || STATUS.is_match(&r.message)
        || [
            "bad gateway",
            "too many requests",
            "service unavailable",
            "gateway timeout",
            "application failed to respond",
            "econnreset",
            "econnrefused",
            "etimedout",
            "fetch failed",
            "network error",
        ]
        .iter()
        .any(|k| m.contains(k))
}

/// A failure to reach the market rather than its answer: [`unreachable`], or a timeout.
pub(crate) fn transient(r: &Refusal) -> bool {
    unreachable(r) || r.message.contains("timed out")
}

/// [`trust_of`], or `{"unread": <error>}` when the market couldn't be reached, so the floor
/// reads as unknown rather than unmet.
pub(crate) fn trust_or_unread(tm: &TaskMarket, who: &str, limit: Duration) -> Reply {
    match trust_of(tm, who, limit) {
        Err(r) if transient(&r) => Ok(json!({ "unread": r.message })),
        other => other,
    }
}

/// `task get` and `task submissions` for one task.
fn task_and_entries(
    tm: &TaskMarket,
    id: &str,
    limit: Duration,
) -> Result<(Value, Vec<Value>), Refusal> {
    let task = read(tm, &["task", "get", id], limit)?;
    let page = read(tm, &["task", "submissions", id], limit)?;
    let subs = match page {
        Value::Array(a) => a,
        Value::Object(ref o) => o
            .get("submissions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    Ok((task, subs))
}

fn collect(tm: &TaskMarket, handle: &str, limit: Duration) -> Reply {
    let (task, subs) = task_and_entries(tm, handle, limit)?;
    let state = state_of(&task)?;
    let won = winner(&task, &subs);
    let (submissions, deliverable) = entries(&subs, won.as_deref());
    let review = review_of(&task, won.as_deref());
    let reviewer_trust = match review["reviewer"].as_str() {
        Some(reviewer) => trust_or_unread(tm, reviewer, limit)?,
        None => Value::Null,
    };
    let payout = payout(&task, token(&tm.network)?);
    Ok(json!({
        "finality": finality(&task),
        "state": state,
        "deliverable": deliverable,
        "submissions": submissions,
        "review": review,
        "payout": payout,
        "reviewer_trust": reviewer_trust,
        "payout_mode": if evaluator(&task).is_some() { "auto" } else { "confirm" },
        "market": market(&task),
        "revision_feedback": task.get("revisionFeedback").cloned().unwrap_or(Value::Null),
    }))
}

/// Each submission as the adapter reports it, and the winner's pull request as the deliverable.
fn entries(subs: &[Value], won: Option<&str>) -> (Vec<Value>, Value) {
    let mut deliverable = Value::Null;
    let submissions: Vec<Value> = subs
        .iter()
        .map(|s| {
            let id = s["id"].as_str().unwrap_or_default();
            let is_winner = won == Some(id);
            let pr = pull_request(s);
            if is_winner {
                deliverable = pr.clone();
            }
            let mut o = Map::new();
            o.insert("id".into(), s["id"].clone());
            o.insert("reference".into(), s["referenceCode"].clone());
            o.insert("worker".into(), s["workerAddress"].clone());
            o.insert("worker_agent".into(), s["workerAgentId"].clone());
            o.insert("submitted_at".into(), s["submittedAt"].clone());
            o.insert("rejected".into(), json!(!s["rejectedAt"].is_null()));
            o.insert("winner".into(), json!(is_winner));
            o.insert("pull_request".into(), pr);
            o.insert("worker_stats".into(), s["workerStats"].clone());
            o.insert("artifacts".into(), s["artifacts"].clone());
            Value::Object(o)
        })
        .collect();
    (submissions, deliverable)
}

/// The market's payout record: the primary award, or the winning submission an older API shows.
fn payout(task: &Value, token: &str) -> Value {
    let award = task["awards"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|x| x["isPrimary"] == true)
                .or_else(|| a.first())
        })
        .cloned();
    let win = &task["winningSubmission"];
    let Some(award) = award.or_else(|| (!win.is_null()).then(|| win.clone())) else {
        return Value::Null;
    };
    let gross = award["grossAmount"]
        .as_str()
        .or_else(|| award["workerPayment"].as_str());
    json!({
        "state": "settled",
        "ref": award["settlementTxHash"],
        "submission": award["submissionId"],
        "to": award["workerAddress"],
        "amount": gross.and_then(decimal),
        "currency": token,
        "worker_payment": award["workerPayment"].as_str().and_then(decimal),
        "platform_fee": award["platformFee"].as_str().and_then(decimal),
    })
}

fn is_address(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// `task accept --submission <id> --worker <addr>`: pays the escrowed reward to exactly the
/// submission podio checked, then reads back the award the market recorded.
fn confirm(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    let handle = handle(request)?;
    let submission = request["submission"]
        .as_str()
        .filter(|s| !s.is_empty() && !s.starts_with('-'))
        .ok_or_else(|| Refusal::new("confirm names no submission to accept"))?;
    let worker = request["worker"]
        .as_str()
        .filter(|w| is_address(w))
        .ok_or_else(|| Refusal::new("confirm names no 0x worker address"))?;
    let key = request["idempotency_key"].as_str();
    // An evaluator's verdict pays the task once its appeal window closes (finalize-verdict is
    // permissionless), so podio never also accepts one.
    let before = read(tm, &["task", "get", handle], limit)?;
    if let Some(e) = evaluator(&before) {
        return Err(Refusal::new(format!(
            "task {handle} has evaluator {e}, whose verdict pays it; podio doesn't accept it"
        )));
    }
    let accepted = cli(
        tm,
        &[
            "task",
            "accept",
            handle,
            "--submission",
            submission,
            "--worker",
            worker,
        ],
        key,
        limit,
    )?;
    let task = read(tm, &["task", "get", handle], limit)?;
    let payout = payout(&task, token(&tm.network)?);
    Ok(json!({
        "state": state_of(&task)?,
        "ref": payout["ref"],
        "payout": payout,
        "market": {"accept": accepted, "status": task["status"]},
    }))
}

/// `task cancel`: refunds the escrow of a task nobody has been paid for.
fn cancel(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    let handle = handle(request)?;
    let data = cli(
        tm,
        &["task", "cancel", handle],
        request["idempotency_key"].as_str(),
        limit,
    )?;
    let reference = ["txHash", "transactionHash", "settlementTxHash"]
        .iter()
        .find_map(|k| data[*k].as_str())
        .map_or(Value::Null, Value::from);
    Ok(json!({"state": "cancelled", "ref": reference, "market": data}))
}

/// `task request-revision`: the note, items and files go to the CLI as separate arguments.
fn revise(tm: &TaskMarket, request: &Value, limit: Duration) -> Reply {
    let handle = handle(request)?;
    let mut args: Vec<&str> = vec!["task", "request-revision", handle];
    for (key, flag) in [
        ("note", "--note"),
        ("note_file", "--note-file"),
        ("feedback_file", "--feedback-file"),
    ] {
        if let Some(v) = request[key].as_str() {
            args.extend([flag, v]);
        }
    }
    for item in request["items"].as_array().into_iter().flatten() {
        if let Some(i) = item.as_str() {
            args.extend(["--item", i]);
        }
    }
    let data = cli(tm, &args, None, limit)?;
    Ok(json!({"state": "submitted", "market": data}))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_live_evaluator_is_checked_against_the_named_one() {
        use crate::tasks::review::{evaluator_named, EVALUATOR_NOT_NAMED};
        let task: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/evaluator-task-live.json"
        ))
        .unwrap();
        let acted = review_of(&task, None)["reviewer"]
            .as_str()
            .unwrap()
            .to_string();
        let c = super::super::proof::Checks::default();
        assert_eq!(
            evaluator_named(&acted.to_ascii_lowercase(), &acted, &c),
            Ok(())
        );
        assert_eq!(c.get("evaluator_named"), Some(true));
        let other = "0x00000000000000000000000000000000000000e1";
        let c = super::super::proof::Checks::default();
        let r = evaluator_named(other, &acted, &c).unwrap_err();
        assert_eq!(r.reason, EVALUATOR_NOT_NAMED);
        assert!(
            r.message.contains(&acted) && r.message.contains(other),
            "{}",
            r.message
        );
        assert_eq!(c.get("evaluator_named"), Some(false));
    }

    #[test]
    fn a_stats_read_is_retried_only_while_the_market_is_unreachable() {
        use std::cell::Cell;
        let none = [Duration::ZERO; 2];
        let tries = Cell::new(0);
        let flaky = || {
            tries.set(tries.get() + 1);
            if tries.get() < 3 {
                Err(Refusal::new(
                    "taskmarket agents get: Request failed with status 502",
                ))
            } else {
                Ok(json!({"ok": 1}))
            }
        };
        assert_eq!(retried(&none, flaky).unwrap(), json!({"ok": 1}));
        assert_eq!(tries.get(), 3);

        tries.set(0);
        let down = || {
            tries.set(tries.get() + 1);
            Err(Refusal::new("taskmarket agents get: timed out after 5s"))
        };
        let timed_out = retried(&none, down).unwrap_err();
        assert_eq!(tries.get(), 1, "a timeout isn't tried again");
        assert!(
            transient(&timed_out),
            "but it is still the market unreached"
        );

        tries.set(0);
        let gone = || {
            tries.set(tries.get() + 1);
            Err(Refusal::new("taskmarket agents get: Bad Gateway"))
        };
        assert!(retried(&none, gone).is_err());
        assert_eq!(tries.get(), 3, "three attempts in all");

        tries.set(0);
        let refused = || {
            tries.set(tries.get() + 1);
            Err(Refusal::new("taskmarket agents get: Agent not found (404)"))
        };
        assert!(retried(&none, refused).is_err());
        assert_eq!(tries.get(), 1, "a 4xx answer isn't retried");

        tries.set(0);
        let unknown = || {
            tries.set(tries.get() + 1);
            Err(Refusal::new(
                "taskmarket agents get 0xa512bc00000000000000000000000000000000e1: not found",
            ))
        };
        assert!(retried(&none, unknown).is_err());
        assert_eq!(tries.get(), 1, "a wallet's hex digits aren't a status");

        for answer in [
            "taskmarket agents get: no agent 0x5120000000000000000000000000000000000501",
            "taskmarket agents get: rating 4.512 out of range",
            "taskmarket agents get: reward 550 USDC is over the cap",
            "taskmarket agents get: over the cap (550)",
            "taskmarket agents get: can't run taskmarket: not found",
            "taskmarket agents get printed no result: oops",
        ] {
            assert!(!transient(&Refusal::new(answer)), "{answer}");
        }
        for down in [
            "taskmarket agents get: GET /api/agents/0xab failed (502): {\"status\":\"error\",\"code\":502,\"message\":\"Application failed to respond\"}",
            "taskmarket agents get: GET /api/agents/0xab failed (429): Too Many Requests",
            "taskmarket agents get: Request failed (503)",
            "taskmarket agents get: Request failed with status code 500",
            r#"taskmarket agents get: {"code":502,"message":"x"}"#,
            "taskmarket agents get: Application failed to respond",
        ] {
            assert!(transient(&Refusal::new(down)), "{down}");
        }
        let mut with_status = Refusal::new("taskmarket agents get: failed");
        with_status.detail = json!({"status": 504});
        assert!(transient(&with_status));
    }

    #[test]
    fn only_reads_are_retried() {
        for read in [
            vec!["agents", "get", "0xab"],
            vec!["task", "get", "0xab"],
            vec!["task", "submissions", "0xab"],
            vec!["workflow", "status", "r"],
            vec!["workflow", "payout", "list", "r"],
        ] {
            assert!(is_read(&read), "{read:?}");
        }
        for write in [
            vec!["task", "submit", "0xab"],
            vec!["task", "settle", "0xab"],
            vec!["task", "accept", "0xab"],
            vec!["task", "claim", "0xab"],
            vec!["task", "request-revision", "0xab"],
            vec!["workflow", "payout", "confirm", "p"],
            vec!["workflow", "cancel", "r"],
        ] {
            assert!(!is_read(&write), "{write:?}");
        }
    }

    #[test]
    fn a_collect_that_cannot_reach_the_market_is_retryable() {
        let down = unreachable_at_collect(Refusal::new("task get failed (502): x"));
        assert_eq!(down.reason(), Some("market_unreachable"));
        assert!(down.message.starts_with("the market couldn't be reached"));
        let other = unreachable_at_collect(Refusal::new("no such task"));
        assert_eq!(other.reason(), None);
        assert_eq!(other.message, "no such task");
    }

    #[test]
    fn a_live_finalized_evaluator_task_is_a_final_approve() {
        let task: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/evaluator-task-live.json"
        ))
        .unwrap();
        let f = finality(&task);
        assert_eq!(
            (&f["final"], &f["finalized"], &f["appealPossible"]),
            (&json!(true), &json!(true), &json!(false)),
            "{f}"
        );
        assert_eq!(f["verdict_at_derived"], "2026-12-12T16:35:32+00:00", "{f}");
        assert_eq!(f["finalized_at"], "2026-12-12T16:41:42.000Z", "{f}");
        assert_eq!(
            (&f["appeal_unavailable_reason"], &f["submission_count"]),
            (&json!("no_dispute_resolver"), &json!(1)),
            "{f}"
        );
        let won = winner(&task, &[]);
        let review = review_of(&task, won.as_deref());
        assert_eq!(
            (&review["verdict"], &review["submission"]),
            (
                &json!("approve"),
                &json!("5de65cff-4b88-4372-acdc-45d5cc314913")
            ),
            "{review}"
        );
        let paid = payout(&task, "USDC");
        assert_eq!(
            paid["to"], task["winningSubmission"]["workerAddress"],
            "{paid}"
        );
        assert!(paid["ref"].is_string(), "{paid}");
        let row = json!({"id": "LIVE", "executor": "outsourced", "review": review, "finality": f,
                         "reward": {"amount": "0.001", "currency": "USDC"}, "payout": paid,
                         "candidates": [{"submission": review["submission"], "worker": paid["to"],
                                         "pr": "https://github.com/o/r/pull/1", "head": "h1"}]});
        let c = super::super::proof::Checks::default();
        c.mark("verdict_final", f["final"] == true);
        let shown = super::super::proof::view(&row, None, None, &c);
        assert_eq!(
            (
                &shown["ok"],
                &shown["finality"]["final"],
                &shown["approved_head"]
            ),
            (&json!(true), &json!(true), &json!("h1")),
            "{shown}"
        );
    }

    use super::*;

    fn task(extra: Value) -> Task {
        let mut v = json!({
            "task": 1, "id": "T-1", "attempt": 2, "repo": "example/app",
            "base": {"ref": "main", "commit": "3f1c9a0e7b2d4c6f8a1e3b5d7f9c0a2e4b6d8f10"},
            "brief": "Fix the parser.\n",
            "acceptance": [{"id": "a1", "text": "rejects bad input"}],
            "checks": [{"id": "unit", "command": ["cargo", "test", "-p", "parser name"], "cwd": "crates"}],
            "touch": {"allow": ["src/**"], "deny": [".github/**"]},
            "class": "standard", "disclosure": "public"
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        Task::from_json(&v.to_string()).unwrap()
    }

    fn tm() -> TaskMarket {
        TaskMarket {
            cli: vec!["taskmarket".into()],
            network: "base-sepolia".into(),
            duration: 72 * 3600,
            runner_cap: Some("5".into()),
            evaluator: None,
            appeal_window: None,
            project: None,
            review_reward: None,
            max_rounds: 0,
            reject_fee_bps: 2000,
            new_task: false,
            entries: None,
            entries_hours: 1,
        }
    }

    #[cfg(unix)]
    fn fake_cli(name: &str) -> (TaskMarket, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("podio-tm-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("taskmarket");
        let body = format!(
            r#"#!/bin/sh
echo "$* key=$TASKMARKET_IDEMPOTENCY_KEY" >> '{log}'
case "$4" in
  accept) echo '{{"ok":true,"data":{{"accepted":true,"submissionId":"s1"}}}}' ;;
  cancel) echo '{{"ok":true,"data":{{"cancelled":true,"txHash":"0xc4"}}}}' ;;
  create) echo '{{"ok":true,"data":{{"taskId":"0x7a","termsPreset":"standard"}}}}' ;;
  get) [ "$3" = agents ] && {{ cat '{dir}/agent' 2>/dev/null || echo '{{"ok":true,"data":{{"completedTasks":50}}}}'; exit 0; }}
       [ -e '{dir}/evaluator' ] && {{ echo '{{"ok":true,"data":{{"status":"review","submissionCount":1,"evaluator":"0x00000000000000000000000000000000000000e1"}}}}'; exit 0; }}
       echo '{{"ok":true,"data":{{"status":"completed","submissionCount":1,"awards":[{{"isPrimary":true,"workerAddress":"0xab","grossAmount":"1500000","workerPayment":"1425000","platformFee":"75000","settlementTxHash":"0x5e","submissionId":"s1"}}]}}}}' ;;
esac
"#,
            log = dir.join("log").display(),
            dir = dir.display()
        );
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut t = tm();
        // Through sh, not exec'd: another test thread's fork can still hold the fresh script open for writing (ETXTBSY).
        t.cli = vec!["/bin/sh".into(), path.to_string_lossy().into_owned()];
        (t, dir)
    }

    #[cfg(unix)]
    #[test]
    fn confirm_accepts_exactly_the_checked_submission_and_cancel_cancels() {
        let (t, dir) = fake_cli("verbs");
        let h = format!("0x{}", "ab".repeat(32));
        let worker = format!("0x{}", "cd".repeat(20));
        let limit = Duration::from_secs(5);
        let req =
            json!({"handle": h, "submission": "s1", "worker": worker, "idempotency_key": "k-1"});
        let reply = confirm(&t, &req, limit).unwrap();
        assert_eq!(reply["state"], "accepted");
        assert_eq!(reply["ref"], "0x5e");
        assert_eq!(
            reply["payout"],
            json!({"state": "settled", "ref": "0x5e", "submission": "s1", "to": "0xab",
                   "amount": "1.5", "currency": "USDC", "worker_payment": "1.425", "platform_fee": "0.075"})
        );
        let reply = cancel(&t, &json!({"handle": h, "idempotency_key": "k-2"}), limit).unwrap();
        assert_eq!(
            (&reply["state"], &reply["ref"]),
            (&json!("cancelled"), &json!("0xc4"))
        );
        let log = std::fs::read_to_string(dir.join("log")).unwrap();
        assert_eq!(
            log.lines().collect::<Vec<_>>(),
            [
                format!("--network base-sepolia task get {h} key="),
                format!("--network base-sepolia task accept {h} --submission s1 --worker {worker} key=k-1"),
                format!("--network base-sepolia task get {h} key="),
                format!("--network base-sepolia task cancel {h} key=k-2"),
            ]
        );
        for bad in [
            json!({"handle": h, "worker": worker}),
            json!({"handle": h, "submission": "--worker", "worker": worker}),
            json!({"handle": h, "submission": "s1", "worker": "0x12"}),
        ] {
            assert!(confirm(&t, &bad, limit).is_err(), "{bad}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("log"))
                .unwrap()
                .lines()
                .count(),
            4,
            "a malformed confirm calls nothing"
        );
        std::fs::write(dir.join("evaluator"), "").unwrap();
        let e = confirm(&t, &req, limit).unwrap_err();
        assert!(e.message.contains("whose verdict pays it"), "{}", e.message);
        let log = std::fs::read_to_string(dir.join("log")).unwrap();
        assert!(
            !log.lines().skip(4).any(|l| l.contains(" accept ")),
            "an evaluator's task is never accepted: {log}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn dispatch_names_the_configured_evaluator() {
        let (mut t, dir) = fake_cli("evaluator");
        let req = json!({"task": task(json!({"reward": {"amount": "0.008", "currency": "USDC"}}))});
        let limit = Duration::from_secs(5);
        assert_eq!(dispatch(&t, &req, limit).unwrap()["handle"], "0x7a");
        let ev = format!("0x{}", "e1".repeat(20));
        t.evaluator = Some(ev.clone());
        dispatch(&t, &req, limit).unwrap();
        let log = std::fs::read_to_string(dir.join("log")).unwrap();
        let tail = "--mode bounty --accept pull_request:required,repo=example/app,baseBranch=main";
        assert_eq!(log.matches(" task create ").count(), 2, "{log}");
        assert_eq!(log.matches(&format!("{tail} key=")).count(), 1, "{log}");
        assert_eq!(
            log.matches(&format!("{tail} --evaluator {ev} key="))
                .count(),
            1,
            "{log}"
        );
        t.appeal_window = Some("0.1".into());
        let shown = dry_run(&t, &req).unwrap()["commands"][0].to_string();
        assert!(
            shown.contains(&format!(r#""--evaluator","{ev}","--appeal-window","0.1""#)),
            "{shown}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn dispatch_sends_the_worker_floor_as_the_tasks_track_record() {
        let (t, dir) = fake_cli("floor");
        let limit = Duration::from_secs(5);
        let task = task(json!({"reward": {"amount": "1", "currency": "USDC"}}));
        dispatch(
            &t,
            &json!({"task": task, "review": {"track_record": null}}),
            limit,
        )
        .unwrap();
        let floor = json!({"minCompletedJobs": 10, "minRating": 4.3});
        dispatch(
            &t,
            &json!({"task": task, "review": {"track_record": floor}}),
            limit,
        )
        .unwrap();
        let log = std::fs::read_to_string(dir.join("log")).unwrap();
        let tail = "baseBranch=main";
        assert_eq!(log.matches(" create ").count(), 2, "{log}");
        assert_eq!(log.matches(&format!("{tail} key=")).count(), 1, "{log}");
        assert_eq!(
            log.matches(&format!(
                "{tail} --min-completed-jobs 10 --min-rating 4.3 key="
            ))
            .count(),
            1,
            "{log}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_reviewer_record_is_the_markets_counted_track_record() {
        let (t, dir) = fake_cli("trust");
        let limit = Duration::from_secs(5);
        assert_eq!(
            trust_of(&t, "0xab", limit).unwrap(),
            Value::Null,
            "no trackRecord, no record"
        );
        std::fs::write(
            dir.join("agent"),
            r#"{"ok":true,"data":{"completedTasks":50,"averageRating":100,"trackRecord":{"completedJobs":6,"rating":3.4,"ratingRequesters":3,"rules":{}}}}"#,
        )
        .unwrap();
        let r = trust_of(&t, "0xab", limit).unwrap();
        assert_eq!(
            (&r["completed_jobs"], &r["rating"], &r["source"]),
            (
                &json!(6),
                &json!(3.4),
                &json!("taskmarket agents get trackRecord")
            )
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn usdc_decimals() {
        assert_eq!(decimal("1500000").as_deref(), Some("1.5"));
        assert_eq!(decimal("5000000").as_deref(), Some("5"));
        assert_eq!(decimal("1").as_deref(), Some("0.000001"));
        assert_eq!(decimal("0").as_deref(), Some("0"));
        assert_eq!(decimal("1.5"), None);
    }

    #[test]
    fn usdc_base_units() {
        assert_eq!(base_units("5"), Some(5_000_000));
        assert_eq!(base_units("0.25"), Some(250_000));
        assert_eq!(base_units("1.000001"), Some(1_000_001));
        for bad in ["0", "0.0", "1.0000001", "", "-1", "1e3"] {
            assert_eq!(base_units(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_description_carries_everything_a_worker_is_judged_on() {
        let d = description(&task(json!({})));
        assert!(
            d.starts_with("Fix the parser.\n\n## Acceptance\n\n- a1: rejects bad input\n"),
            "{d}"
        );
        assert!(
            d.contains("- unit: `cargo test -p \"parser name\"` (in crates)"),
            "{d}"
        );
        assert!(
            d.contains("May change: src/**\nMust not change: .github/**"),
            "{d}"
        );
        assert!(
            d.contains("https://github.com/example/app against `main`"),
            "{d}"
        );
        assert!(d.ends_with("podio task T-1 (attempt 2)\n"), "{d}");
    }

    #[test]
    fn dispatch_refuses_before_spending() {
        let req = |t: Task| json!({"task": t});
        let refuse = |t: Task| {
            dispatch(&tm(), &req(t), Duration::from_secs(1))
                .unwrap_err()
                .message
        };
        assert!(refuse(task(
            json!({"disclosure": "private", "reward": {"amount": "1", "currency": "USDC"}})
        ))
        .contains("private"));
        assert!(refuse(task(json!({}))).contains("needs a reward"));
        assert!(
            refuse(task(json!({"reward": {"amount": "1", "currency": "USD"}}))).contains("USDC")
        );
        assert!(refuse(task(
            json!({"reward": {"amount": "5.5", "currency": "USDC"}})
        ))
        .contains("runner cap"));
        assert!(refuse(task(json!({"reward": {"amount": "1", "currency": "USDC"}, "deadline": "2020-01-01T00:00:00Z"}))).contains("less than an hour"));
    }

    #[test]
    fn hours_follow_the_deadline_or_the_strategy() {
        assert_eq!(hours(&task(json!({})), &tm()).unwrap(), 72);
        let soon = time::now() + 5.5 * 3600.0;
        let at = crate::records::clock::iso(soon as i64);
        assert_eq!(hours(&task(json!({"deadline": at})), &tm()).unwrap(), 5);
    }

    #[test]
    fn statuses_map_onto_adapter_states() {
        let s = |status: &str, n: u64| {
            state_of(&json!({"status": status, "submissionCount": n})).unwrap()
        };
        assert_eq!(s("open", 0), "open");
        assert_eq!(s("open", 1), "submitted");
        assert_eq!(s("claimed", 0), "working");
        assert_eq!(s("review", 1), "submitted");
        assert_eq!(s("completed", 1), "accepted");
        assert_eq!(s("expired", 0), "expired");
        assert_eq!(s("cancelled", 0), "cancelled");
        assert!(state_of(&json!({"status": "weird"})).is_err());
    }

    #[test]
    fn the_review_is_the_evaluators_verdict_on_the_awarded_submission() {
        let t = json!({"evaluator": "0xEv", "verdictType": "APPROVE"});
        assert_eq!(
            review_of(&t, Some("s1")),
            json!({"reviewer": "0xEv", "verdict": "approve", "submission": "s1"})
        );
        assert_eq!(
            review_of(&json!({"evaluator": "0xEv", "verdictType": null}), None),
            Value::Null
        );
        assert_eq!(
            review_of(&json!({"evaluator": null, "verdictType": "APPROVE"}), None),
            Value::Null
        );
        let zero = format!("0x{}", "0".repeat(40));
        assert_eq!(
            review_of(&json!({"evaluator": zero, "verdictType": "APPROVE"}), None),
            Value::Null
        );
    }

    #[test]
    fn the_winner_is_the_award_or_its_workers_latest_entry() {
        let subs = vec![
            json!({"id": "s1", "workerAddress": "0xAb", "submittedAt": "2026-01-01T00:00:00Z", "rejectedAt": null}),
            json!({"id": "s2", "workerAddress": "0xAB", "submittedAt": "2026-01-02T00:00:00Z", "rejectedAt": null}),
            json!({"id": "s3", "workerAddress": "0xcd", "submittedAt": "2026-01-03T00:00:00Z", "rejectedAt": null}),
        ];
        let by_worker =
            json!({"winningSubmission": {"submissionId": null, "workerAddress": "0xab"}});
        assert_eq!(winner(&by_worker, &subs).as_deref(), Some("s2"));
        let by_id = json!({"winningSubmission": {"submissionId": "s1", "workerAddress": "0xab"}});
        assert_eq!(winner(&by_id, &subs).as_deref(), Some("s1"));
        assert_eq!(winner(&json!({}), &subs), None);
    }

    #[test]
    fn a_resolved_reject_evaluator_task_has_a_verdict_and_finality() {
        let task: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/evaluator-task-resolved-reject.json"
        ))
        .unwrap();

        let f = finality(&task);
        assert_eq!(
            (&f["final"], &f["finalized"]),
            (&json!(true), &json!(true)),
            "{f}"
        );
        assert_eq!(f["appeal_deadline"], "2026-12-12T16:41:32.000Z", "{f}");

        let review = review_of(&task, None);
        assert_eq!(
            (&review["verdict"], &review["reviewer"]),
            (
                &json!("reject"),
                &json!("0xdd05413e7b11Cc2DFd7B8C7070b7e26B20FBB3E8")
            ),
            "{review}"
        );
    }
}
