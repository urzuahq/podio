//! `podio task confirm` and `podio task cancel` (RFC-4 section 4, RFC-6 sections 3 and 4).
//!
//! Confirm pays a worker. It sends the market one write, and only after every check passed:
//! `podio settle` verified the task by its review, the review chose the pinned submission and
//! no other is the winner, the reviewer meets the class's floor (on the row, then re-read from
//! the market), GitHub still shows the pinned head, and the reward fits the runner cap and the
//! strategy's budget. Any failed check is a refusal with a reason code, and nothing is sent.

use std::time::Duration;

use podio_state::{Collection, State};
use serde_json::{json, Map, Value};

use super::adapter::{self, Verb};
use super::proof::{self, Checks};
use super::review::{self, ReviewerKind, ReviewerTrust, HEAD_MOVED, REVIEWER_BELOW_FLOOR};
use super::strategy::Strategy;
use super::{followed, out, said, update, write_key, Failure, ACTIVE};
use crate::scope::Ctx;

pub(super) const NOT_READY: &str = "not_ready";
pub(super) const PAYOUT_MISMATCH: &str = "payout_mismatch";
pub(super) const REVIEWER_DROPPED: &str = "reviewer_dropped";
pub(super) const OVER_CAP: &str = "over_cap";
pub(super) const OVER_BUDGET: &str = "over_budget";
pub(super) const ALREADY_PAID: &str = "already_paid";
pub(super) const ALREADY_ACCEPTED: &str = "already_accepted";
pub(super) const NO_QUORUM: &str = "no_quorum";
pub(super) const ATTEMPT_CHANGED: &str = "attempt_changed";

/// Decimal places amounts are compared at; a task's reward has at most this many.
pub(super) const SCALE: usize = 18;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Refusal {
    pub reason: &'static str,
    pub message: String,
    pub detail: Value,
}

impl Refusal {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Refusal {
            reason,
            message: message.into(),
            detail: Value::Null,
        }
    }

    fn with(mut self, detail: Value) -> Self {
        self.detail = detail;
        self
    }
}

impl From<review::Refusal> for Refusal {
    fn from(r: review::Refusal) -> Self {
        Refusal::new(r.reason, r.message)
    }
}

/// What podio pays for: the reviewed submission's pinned pull request head, and the reward.
#[derive(Debug, Clone, PartialEq)]
struct Pinned {
    repo: String,
    pr: String,
    head: String,
    submission: String,
    worker: String,
    amount: String,
    currency: String,
}

/// `amount` scaled to `SCALE` decimals, or None when it isn't a plain decimal that fits.
pub(super) fn units(amount: &str) -> Option<u128> {
    let (whole, frac) = amount.split_once('.').unwrap_or((amount, ""));
    if whole.is_empty()
        || frac.len() > SCALE
        || amount.ends_with('.')
        || !crate::settings::is_amount(amount)
    {
        return None;
    }
    let scaled = format!("{whole}{frac:0<SCALE$}");
    scaled.parse::<u128>().ok()
}

fn shown(units: u128) -> String {
    let s = format!("{units:0>width$}", width = SCALE + 1);
    let (whole, frac) = s.split_at(s.len() - SCALE);
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{frac}")
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn same_address(a: &str, b: &str) -> bool {
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// The submission an approving review chose, or why there is none to pay.
fn approved(review: &Value) -> Result<&str, Refusal> {
    if !review.is_object()
        || (text(review, "reviewer").is_empty() && review::panel_members(review).is_empty())
    {
        return Err(Refusal::new(
            PAYOUT_MISMATCH,
            "no review is recorded, so nothing it chose can be paid",
        ));
    }
    if text(review, "verdict") != "approve" {
        return Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!(
                "the review's verdict is {}, not approve",
                text(review, "verdict")
            ),
        ));
    }
    let sub = text(review, "submission");
    if sub.is_empty() {
        return Err(Refusal::new(
            PAYOUT_MISMATCH,
            "the review chose no submission",
        ));
    }
    Ok(sub)
}

/// `podio settle` verified the task by its review.
fn settled_by_review(row: &Value) -> Result<(), Refusal> {
    let state = text(row, "state");
    if state != "verified" || text(row, "rule") != "review" || text(row, "settlement").is_empty() {
        return Err(Refusal::new(
            NOT_READY,
            format!(
                "task is {state}; confirm pays only a task podio settle verified by its review \
                 (podio settle FILE --pr OWNER/REPO@<head>)"
            ),
        ));
    }
    Ok(())
}

/// The task podio settled by its review: the submission the review chose, the pull request head
/// that submission pins, and the reward. A winner or deliverable other than the review's choice
/// is a mismatch.
fn pinned(row: &Value) -> Result<Pinned, Refusal> {
    settled_by_review(row)?;
    let review = &row["review"];
    let sub = approved(review)?;
    if text(review, "handle") != text(row, "handle") {
        return Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!(
                "the review recorded is for {}, not this attempt's {}",
                text(review, "handle"),
                text(row, "handle")
            ),
        ));
    }
    let repo = text(row, "repo");
    let candidates: Vec<&Value> = row["candidates"].as_array().into_iter().flatten().collect();
    let chosen = candidates
        .iter()
        .find(|c| text(c, "submission") == sub && c["repo_matches"] == true)
        .ok_or_else(|| {
            Refusal::new(
                PAYOUT_MISMATCH,
                format!("the review's submission {sub} pins no pull request in {repo}"),
            )
        })?;
    if let Some(w) = candidates
        .iter()
        .find(|c| c["winner"] == true && text(c, "submission") != sub)
    {
        return Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!(
                "the market's winner is submission {}, not {sub}, the one the review chose",
                text(w, "submission")
            ),
        )
        .with(json!({"review": review, "winner": w})));
    }
    let d = &row["deliverable"];
    if !d.is_null() && (d["pr"] != chosen["pr"] || d["head"] != chosen["head"]) {
        return Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!(
                "the deliverable is {}@{}, not the reviewed {}@{}",
                text(d, "pr"),
                text(d, "head"),
                text(chosen, "pr"),
                text(chosen, "head")
            ),
        ));
    }
    let worker = text(chosen, "worker");
    if worker.is_empty() {
        return Err(Refusal::new(
            NOT_READY,
            format!("submission {sub} names no worker to pay"),
        ));
    }
    let reward = &row["reward"];
    let (amount, currency) = (text(reward, "amount"), text(reward, "currency"));
    if units(amount).is_none_or(|u| u == 0) || currency.is_empty() {
        return Err(Refusal::new(
            NOT_READY,
            "the task row holds no reward; dispatch records it",
        ));
    }
    Ok(Pinned {
        repo: repo.to_string(),
        pr: text(chosen, "pr").to_string(),
        head: text(chosen, "head").to_string(),
        submission: sub.to_string(),
        worker: worker.to_string(),
        amount: amount.to_string(),
        currency: currency.to_string(),
    })
}

/// The market's copy of the review still chooses the pinned submission.
fn review_matches(review: &Value, p: &Pinned) -> Result<(), Refusal> {
    let sub = approved(review)?;
    if sub != p.submission {
        return Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!(
                "the review chose submission {sub}, not {}, the one podio settled",
                p.submission
            ),
        )
        .with(json!({"review": review, "pinned": p.submission})));
    }
    Ok(())
}

/// The class's review policy and floor (RFC-6 section 4) for `reviewer`, on its record `trust`.
fn admitted(
    strategy: &Strategy,
    class: &str,
    reviewer: &str,
    trust: &Value,
    c: &Checks,
) -> Result<(), Refusal> {
    c.note(
        "reviewer_named",
        review::policy_for(strategy, class).allows(reviewer),
    )?;
    c.note("floor_cleared", floor_met(strategy, class, reviewer, trust))
}

/// The class's floor for `reviewer`, on its record `trust`.
fn floor_met(
    strategy: &Strategy,
    class: &str,
    reviewer: &str,
    trust: &Value,
) -> Result<(), Refusal> {
    let policy = review::policy_for(strategy, class);
    let whose = text(trust, "reviewer");
    if !whose.is_empty() && !same_address(whose, reviewer) {
        return Err(Refusal::new(
            REVIEWER_BELOW_FLOOR,
            format!("the reviewer record read is {whose}'s, not {reviewer}'s"),
        ));
    }
    if let Some(e) = ReviewerTrust::unread(trust) {
        return Err(Refusal::new(
            review::FLOOR_UNKNOWN,
            format!(
                "the floor couldn't be checked: reviewer {reviewer}'s record couldn't be read: {e}"
            ),
        ));
    }
    let record = ReviewerTrust::from_value(trust).map_err(|e| {
        Refusal::new(
            REVIEWER_BELOW_FLOOR,
            format!("no usable record of reviewer {reviewer}: {e}"),
        )
    })?;
    review::floor_for(strategy, class)
        .admits(&record)
        .map_err(|r| {
            Refusal::from(r)
                .with(json!({"reviewer_trust": trust, "floor": policy.floor.to_value()}))
        })
}

/// Whether a verifier panel reviews the task: its review is a panel's, or it runs through a
/// project and the policy dispatch sent, or the class's now, is a panel.
fn by_panel(strategy: &Strategy, row: &Value) -> bool {
    row["review"]["panel"].is_array()
        || (!row["project"].is_null()
            && (row["review_policy"]["reviewer"] == "panel"
                || review::policy_for(strategy, text(row, "class")).reviewer
                    == ReviewerKind::Panel))
}

/// The agreement in a `collect` reply's `panel`, as a review.
fn panel_agreement(panel: &Value) -> Value {
    let a = &panel["agreement"];
    if !a.is_object() {
        return Value::Null;
    }
    json!({"panel": a["members"], "verdict": a["verdict"], "submission": a["submission"],
           "winners": a["winners"]})
}

/// The class's panel and floor for the members of `review` who agreed: each is on the panel,
/// they reach its quorum, none entered the work, and each meets the floor on its record in
/// `panel`.
fn panel_admitted(
    strategy: &Strategy,
    class: &str,
    review: &Value,
    panel: &Value,
    c: &Checks,
) -> Result<(), Refusal> {
    let members = review::panel_members(review);
    let policy = review::policy_for(strategy, class);
    c.note("reviewer_named", policy.panel_named(&members))?;
    c.note("quorum_met", policy.quorum_met(&members))?;
    c.note(
        "floor_cleared",
        members_floor(strategy, class, &members, panel),
    )
}

/// Each of `members` didn't enter the work and meets the floor on its record in `panel`.
fn members_floor(
    strategy: &Strategy,
    class: &str,
    members: &[&str],
    panel: &Value,
) -> Result<(), Refusal> {
    let mut unknown = None;
    for &m in members {
        let record = panel["members"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|x| same_address(text(x, "reviewer"), m))
            .cloned()
            .unwrap_or(Value::Null);
        if record["entered"] == true {
            return Err(Refusal::new(
                REVIEWER_BELOW_FLOOR,
                format!("panel member {m} also entered the work it reviewed"),
            ));
        }
        match floor_met(strategy, class, m, &record["trust"]) {
            Err(r) if r.reason == review::FLOOR_UNKNOWN => unknown = unknown.or(Some(r)),
            other => other?,
        }
    }
    unknown.map_or(Ok(()), Err)
}

/// The market reached a quorum: a panel whose runner refused the review has an unavailable
/// payout proposal, and nothing can be confirmed.
fn quorum_reached(fresh: &Value) -> Result<(), Refusal> {
    let panel = &fresh["panel"];
    let result = text(&panel["auto_accept"], "result");
    let unavailable = panel["proposal"]["status"] == "unavailable";
    if unavailable || result.starts_with("refused:") {
        return Err(Refusal::new(
            NO_QUORUM,
            format!(
                "the panel reached no quorum ({}), so the market's payout proposal is {}; nothing \
                 was sent",
                if result.is_empty() {
                    "no result recorded"
                } else {
                    result
                },
                panel["proposal"]["status"].as_str().unwrap_or("missing")
            ),
        )
        .with(json!({"auto_accept": panel["auto_accept"], "proposal": panel["proposal"]})));
    }
    Ok(())
}

/// The market's pending proposal names exactly the winners and shares the panel agreed on.
fn proposal_agrees(fresh: &Value) -> Result<(), Refusal> {
    let paid = &fresh["payout"];
    if text(paid, "state") != "proposed" {
        return Ok(());
    }
    let set = |v: &Value| {
        let mut s: Vec<(String, String, u64)> = v
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| {
                (
                    text(w, "submission").to_string(),
                    text(w, "worker").to_ascii_lowercase(),
                    w["share"].as_u64().unwrap_or(0),
                )
            })
            .collect();
        s.sort();
        s
    };
    let agreed = &fresh["panel"]["agreement"]["winners"];
    if set(&paid["winners"]) != set(agreed) {
        return Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!(
                "the market's payout proposal names {}, not the winners the panel agreed on, {}; \
                 nothing was sent",
                paid["winners"], agreed
            ),
        )
        .with(json!({"proposal": paid, "agreed": agreed})));
    }
    Ok(())
}

fn payout_read(strategy: &Strategy, row: &Value) -> Value {
    payout_request(by_panel(strategy, row), row)
}

/// The read confirm verifies a payout with: a panel's only the work task's payout, which still
/// needs the row's loop to find the last task of a chain.
fn payout_request(panel: bool, row: &Value) -> Value {
    let handle = text(row, "handle");
    if !panel {
        return adapter::collect_request(handle, row);
    }
    let mut r = json!({"handle": handle, "payout_only": true});
    if row["review_loop"].is_object() {
        r["review_loop"] = row["review_loop"].clone();
    }
    r
}

/// A panel's pending payout proposal, which confirm needs before it claims the payout.
fn proposal_pending(fresh: &Value) -> Result<(), Refusal> {
    let p = &fresh["payout"];
    if text(p, "state") == "proposed" && text(p, "status") == "pending" {
        return Ok(());
    }
    Err(Refusal::new(
        NOT_READY,
        format!(
            "the market lists no pending payout proposal for the panel's agreement yet ({}); \
             nothing was sent",
            p["status"].as_str().unwrap_or("none")
        ),
    ))
}

/// Money podio may already have moved on a row: a payout it started, or one the market reported.
fn committed(row: &Value) -> bool {
    !row["payout"].is_null() || row["payout_ref"].as_str().is_some_and(|r| !r.is_empty())
}

/// The runner cap and the strategy's budget (RFC-4 section 3), on the task's own network: a
/// Task Market strategy's limits and spent total are each network's.
fn within_spend(st: &State, id: &str, s: &Strategy, p: &Pinned) -> Result<(), Refusal> {
    spend_fits(st, id, s, &p.amount, &p.currency, None)
}

/// Whether the market may still hold or pay a row's reward: from its dispatch until the market
/// says it expired or was cancelled, whatever podio made of the work.
pub(super) fn in_flight(row: &Value) -> bool {
    match text(&row["market"], "state") {
        "expired" | "cancelled" => false,
        "cancel_pending" => true,
        _ => text(row, "state") != "cancelled",
    }
}

/// Whether a row's reward may still go out: in flight, with no payout recorded for it.
pub(super) fn unpaid_in_flight(row: &Value) -> bool {
    !row["reward"].is_null() && in_flight(row) && text(row, "payout_ref").is_empty()
}

/// What a project row's reviews cost: `setting` for each when the row didn't record its reward.
fn review_cost(row: &Value, setting: u128) -> u128 {
    if row["project"].is_null() {
        return 0;
    }
    let one = match row.get("review_reward") {
        Some(Value::String(r)) => units(r).unwrap_or(u128::MAX),
        _ => setting,
    };
    // A review loop is priced at its worst case: every round's review is paid, and a ranked
    // run's ranking review besides.
    let rounds = row["review_loop"]["max_rounds"]
        .as_u64()
        .unwrap_or(1)
        .max(1)
        + u64::from(review::is_ranked(row));
    one.saturating_mul(u128::from(rounds))
}

/// The rewards past the first: a chaining loop is priced at the reward once per round, as the
/// market prices it, and a ranked run at one more for its entries bounty.
fn chain_cost(row: &Value, reward: u128) -> u128 {
    let rewards = row["review_loop"]["rewards"].as_u64().unwrap_or(1).max(1)
        + u64::from(review::is_ranked(row));
    reward.saturating_mul(u128::from(rewards - 1))
}

/// What a row counts against its strategy's budget: what it paid or may have paid, and when
/// `flying`, what it may still pay.
fn counted(row: &Value, setting: u128, flying: bool) -> u128 {
    // A released reservation was never posted.
    if row["released"].is_object() {
        return 0;
    }
    let committed = committed(row);
    let flying = flying && in_flight(row);
    // A loop's reviews are paid by the market's runner before any work payout starts.
    let looped = !row["review_loop"].is_null() && !row["project"].is_null();
    let reviews = review_cost(row, setting);
    if !committed && !flying && !looped {
        // A single review was paid for once it is in, whatever became of the work.
        return if row["review"].is_object() {
            reviews
        } else {
            0
        };
    }
    let reward = units(text(&row["reward"], "amount")).unwrap_or(u128::MAX);
    // A cancelled chain still paid the reject fee of every work task it refunded: at most one per
    // task it could open, each out of that task's reward.
    let fees = || -> u128 {
        let l = &row["review_loop"];
        if l["on_exhausted"] != "new_task" {
            return 0;
        }
        let fee = reject_fee(reward, l["reject_fee_bps"].as_u64().unwrap_or(0));
        let tasks = l["max_rounds"]
            .as_u64()
            .unwrap_or(1)
            .div_ceil(super::strategy::ROUNDS_PER_TASK)
            .max(1);
        fee.saturating_mul(u128::from(tasks))
    };
    // A ranked run's entries payout, once the market paid it, is spent whatever follows.
    let entries = || {
        if !review::is_ranked(row) {
            return 0;
        }
        [
            &row["entries_payout"]["paid"],
            &row["ranking"]["payout"]["paid"],
        ]
        .into_iter()
        .find(|p| !text(p, "to").is_empty())
        .map_or(0, |p| units(text(p, "amount")).unwrap_or(u128::MAX))
    };
    if looped && !committed && row["market"]["state"] == "cancel_pending" {
        // A cancel the market must finish holds only the rewards it names, besides the reviews.
        let held: u128 = row["market"]["held"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| h["reward"].as_str().and_then(units).unwrap_or(u128::MAX))
            .fold(0, u128::saturating_add);
        return reviews
            .saturating_add(fees())
            .saturating_add(held)
            .saturating_add(entries());
    }
    if looped && !committed && text(row, "state") == "cancelled" {
        return reviews.saturating_add(fees()).saturating_add(entries());
    }
    reward
        .saturating_add(chain_cost(row, reward))
        .saturating_add(reviews)
}

/// What the attempts before a new one cost, for its row to carry: `row`'s own cost after those
/// it carries already. The new row replaces it, and the budget must still see them.
pub(super) fn carried(st: &State, row: &Value) -> Vec<Value> {
    let mut all: Vec<Value> = row["earlier"].as_array().cloned().unwrap_or_default();
    let strategy = text(row, "executor");
    let network = super::strategy::pinned_network(row, &st.meta);
    let setting =
        super::strategy::per_network(&st.meta, strategy, network.as_deref(), "review_reward")
            .ok()
            .and_then(|v| v.as_str().and_then(units))
            .unwrap_or(0);
    let cost = counted(row, setting, true);
    if cost > 0 {
        all.push(json!({
            "attempt": row["attempt"], "strategy": strategy, "network": network,
            "cost": shown(cost), "currency": row["reward"]["currency"],
        }));
    }
    all
}

/// Where the strategy's budget is set: its network's block, or the flat key while it has none.
pub(super) fn budget_key(meta: &Map<String, Value>, name: &str, network: Option<&str>) -> String {
    let networks = &meta.get("strategies").unwrap_or(&Value::Null)[name]["networks"];
    match network.filter(|n| networks[*n].is_object()) {
        Some(n) => format!("strategies.{name}.networks.{n}.spend.budget"),
        None => format!("strategies.{name}.spend.budget"),
    }
}

/// Whether the strategy has a budget on its network, which a dispatch must then fit.
pub(super) fn has_budget(meta: &Map<String, Value>, s: &Strategy) -> Result<bool, String> {
    let network = match &s.provider {
        Some(super::strategy::Provider::TaskMarket(tm)) => Some(tm.network.as_str()),
        _ => None,
    };
    let v = super::strategy::per_network(meta, &s.name, network, "spend.budget")?;
    Ok(!v.is_null())
}

/// The budget check for a task about to be dispatched, priced as its row will be: the reward and
/// every round's review, on top of what the strategy has committed and what its tasks in flight
/// may still cost.
pub(super) fn dispatch_fits(
    st: &State,
    id: &str,
    s: &Strategy,
    row: &Value,
) -> Result<(), (&'static str, String, Value)> {
    spend_fits(
        st,
        id,
        s,
        text(&row["reward"], "amount"),
        text(&row["reward"], "currency"),
        Some(row),
    )
    .map_err(|r| (r.reason, r.message, r.detail))
}

/// The runner cap and the budget for `amount`, with the review rewards of `planned`, or else of
/// the task's stored row.
fn spend_fits(
    st: &State,
    id: &str,
    s: &Strategy,
    amount: &str,
    currency: &str,
    planned: Option<&Value>,
) -> Result<(), Refusal> {
    let p = (amount, currency);
    let strategy = s.name.as_str();
    let network = match &s.provider {
        Some(super::strategy::Provider::TaskMarket(tm)) => Some(tm.network.as_str()),
        _ => None,
    };
    let reward = units(p.0).unwrap_or(u128::MAX);
    let has_block = network.is_some_and(|n| {
        st.meta
            .get("strategies")
            .and_then(|v| v.get(strategy))
            .and_then(|v| v.get("networks"))
            .and_then(|v| v.get(n))
            .is_some_and(Value::is_object)
    });
    let key_of = |field: &str| match network {
        Some(n) if has_block => format!("strategies.{strategy}.networks.{n}.{field}"),
        _ => format!("strategies.{strategy}.{field}"),
    };
    let amount_setting = |field: &str| -> Result<Option<u128>, Refusal> {
        let v = super::strategy::per_network(&st.meta, strategy, network, field)
            .map_err(|e| Refusal::new(OVER_CAP, format!("{}: {e}", key_of(field))))?;
        match v.as_str() {
            None => Ok(None),
            Some(s) => units(s).map(Some).ok_or_else(|| {
                Refusal::new(OVER_CAP, format!("{} {s:?} isn't an amount", key_of(field)))
            }),
        }
    };
    if let Some(cap) = amount_setting("spend.runner_cap")? {
        if reward > cap {
            return Err(Refusal::new(
                OVER_CAP,
                format!(
                    "reward {} {} is over {} of {}",
                    p.0,
                    p.1,
                    key_of("spend.runner_cap"),
                    shown(cap)
                ),
            ));
        }
    }
    let Some(budget) = amount_setting("spend.budget")? else {
        return Ok(());
    };
    // A project run also spends its review step's reward (a panel's total) from the budget.
    let setting_now = amount_setting("review_reward")?.unwrap_or(0);
    let mut spent: u128 = 0;
    for row in st.list(Collection::Tasks) {
        for e in row["earlier"].as_array().into_iter().flatten() {
            if text(e, "strategy") == strategy
                && text(e, "currency") == p.1
                && (network.is_none() || e["network"].as_str() == network)
            {
                spent = spent.saturating_add(units(text(e, "cost")).unwrap_or(u128::MAX));
            }
        }
        // A task's own row counts beside a planned one: it is the attempt before it.
        if (text(row, "id") == id && planned.is_none())
            || text(row, "executor") != strategy
            || text(&row["reward"], "currency") != p.1
        {
            continue;
        }
        if network.is_some() && super::strategy::pinned_network(row, &st.meta).as_deref() != network
        {
            continue;
        }
        spent = spent.saturating_add(counted(row, setting_now, planned.is_some()));
    }
    let this_row = planned.or(st.get(Collection::Tasks, id));
    let this = this_row.map_or(0, |row| review_cost(row, setting_now));
    let chain = this_row.map_or(0, |row| chain_cost(row, reward));
    let after = spent
        .saturating_add(reward)
        .saturating_add(chain)
        .saturating_add(this);
    if after > budget {
        let mut with_review = if this > 0 {
            format!(" and its review reward of {}", shown(this))
        } else {
            String::new()
        };
        if chain > 0 {
            with_review.push_str(&format!(
                " and {} for the further rewards its chaining loop counts",
                shown(chain)
            ));
        }
        return Err(Refusal::new(
            OVER_BUDGET,
            format!(
                "{} {} already spent{} under {strategy}{}, plus this reward of {}{with_review}, is over {} of {}",
                shown(spent),
                p.1,
                if planned.is_some() { " or held by tasks in flight" } else { "" },
                network.map(|n| format!(" on {n}")).unwrap_or_default(),
                p.0,
                key_of("spend.budget"),
                shown(budget)
            ),
        )
        .with(json!({"spent": shown(spent), "reward": p.0, "review_reward": shown(this),
                     "budget": shown(budget), "key": key_of("spend.budget")})));
    }
    Ok(())
}

/// RFC-4 check 4: GitHub still shows the head the review accepted.
fn head_unmoved(p: &Pinned) -> Result<Result<(), Refusal>, String> {
    let (ok, so, se) = crate::records::github::gh(&["pr", "view", &p.pr, "--json", "headRefOid"]);
    let head = ok
        .then(|| serde_json::from_str::<Value>(&so).ok())
        .flatten()
        .and_then(|v| v["headRefOid"].as_str().map(str::to_string))
        .ok_or_else(|| {
            format!(
                "can't read the head of {} from GitHub ({}); nothing was sent",
                p.pr,
                if se.is_empty() {
                    "no JSON from gh"
                } else {
                    &se
                }
            )
        })?;
    Ok(if head == p.head {
        Ok(())
    } else {
        Err(Refusal::new(
            HEAD_MOVED,
            format!(
                "{} is at {head}, not {}, the head the review accepted",
                p.pr, p.head
            ),
        )
        .with(json!({"pinned": p.head, "now": head})))
    })
}

/// RFC-4 check 3 after paying: the market paid the reviewed submission's worker the reward.
fn payout_matches(paid: &Value, p: &Pinned) -> Result<(), Refusal> {
    let mismatch = |why: String| Err(Refusal::new(PAYOUT_MISMATCH, why).with(paid.clone()));
    let to = text(paid, "to");
    if !same_address(to, &p.worker) {
        return mismatch(format!("the market paid {to:?}, not {}", p.worker));
    }
    let sub = text(paid, "submission");
    if !sub.is_empty() && sub != p.submission {
        return mismatch(format!(
            "the market paid submission {sub}, not {}",
            p.submission
        ));
    }
    let currency = text(paid, "currency");
    if !currency.is_empty() && currency != p.currency {
        return mismatch(format!("the market paid in {currency}, not {}", p.currency));
    }
    let amount = text(paid, "amount");
    if units(amount).is_none() || units(amount) != units(&p.amount) {
        return mismatch(format!(
            "the market paid {amount:?}, not the reward of {} {}",
            p.amount, p.currency
        ));
    }
    Ok(())
}

/// The payout a caller expects: an amount, and a currency when given.
#[derive(Debug, Clone, Copy)]
pub(super) struct Expect<'a> {
    pub amount: &'a str,
    pub currency: Option<&'a str>,
}

impl Expect<'_> {
    /// `amount` in `currency` is the payout expected, in exact decimal units.
    pub(super) fn check(&self, amount: &str, currency: &str) -> Result<(), Refusal> {
        let amount_ok = units(amount).is_some() && units(amount) == units(self.amount);
        let currency_ok = self
            .currency
            .is_none_or(|c| !currency.is_empty() && c.eq_ignore_ascii_case(currency));
        if amount_ok && currency_ok {
            return Ok(());
        }
        let expected = match self.currency {
            Some(c) => format!("{} {c}", self.amount),
            None => self.amount.to_string(),
        };
        Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!("the reward to pay is {amount} {currency}, not the expected {expected}"),
        )
        .with(json!({
            "expected": {"amount": self.amount, "currency": self.currency},
            "actual": {"amount": amount, "currency": currency},
        })))
    }

    /// The task's reward, what accept is about to pay, is the payout expected.
    pub(super) fn of_row(&self, row: &Value) -> Result<(), Refusal> {
        let reward = &row["reward"];
        self.check(text(reward, "amount"), text(reward, "currency"))
    }
}

/// The attempt a caller collected, and the payout it expects, that a payout must still match
/// when the stored row is read again.
#[derive(Debug, Clone)]
pub(super) struct Bound<'a> {
    pub handle: Value,
    pub attempt: Value,
    pub content_id: Value,
    pub expect: Option<Expect<'a>>,
}

impl<'a> Bound<'a> {
    pub(super) fn of(row: &Value, expect: Option<Expect<'a>>) -> Self {
        Bound {
            handle: row["handle"].clone(),
            attempt: row["attempt"].clone(),
            content_id: row["content_id"].clone(),
            expect,
        }
    }

    /// `row` is the same attempt, and its reward the payout expected.
    fn check(&self, row: &Value, checks: &Checks) -> Result<(), Refusal> {
        let same = row["handle"] == self.handle
            && row["attempt"] == self.attempt
            && row["content_id"] == self.content_id;
        let attempt = if same {
            Ok(())
        } else {
            Err(Refusal::new(
                ATTEMPT_CHANGED,
                format!(
                    "the stored task is attempt {} ({}), not attempt {} ({}) that was collected; \
                     nothing was sent",
                    row["attempt"], row["handle"], self.attempt, self.handle
                ),
            ))
        };
        match &self.expect {
            Some(e) => {
                checks.note("attempt_unchanged", attempt)?;
                checks.note("payout_expected", e.of_row(row))
            }
            // Without an expectation the proof stays as it was unless the attempt changed.
            None => attempt.inspect_err(|_| checks.mark("attempt_unchanged", false)),
        }
    }
}

/// The pauses before each read of the payout after the market accepts a confirm.
const READ_BACK: [Duration; 6] = [
    Duration::ZERO,
    Duration::from_secs(2),
    Duration::from_secs(2),
    Duration::from_secs(2),
    Duration::from_secs(2),
    Duration::from_secs(2),
];

/// The market's payout record from a `collect` reply, when it shows one.
fn settled(reply: &Value) -> Option<&Value> {
    let p = &reply["payout"];
    (p.is_object() && !text(p, "to").is_empty()).then_some(p)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Confirm,
    Auto,
}

struct Run<'a> {
    ctx: &'a Ctx,
    id: &'a str,
    by: String,
    strategy: Strategy,
    handle: String,
    domain: String,
    attempt: u64,
    /// The `collect` request that re-reads the task.
    collect: Value,
    /// The `collect` request that reads back a payout podio sent: a panel's skips its ballots
    /// and records, which the payout no longer depends on.
    payout_read: Value,
    /// The row confirm started from, for `--proof`; None prints the full output.
    proof: Option<Value>,
    checks: &'a Checks,
}

impl Run<'_> {
    fn provider(&self) -> &super::strategy::Provider {
        self.strategy
            .provider
            .as_ref()
            .expect("followed checks the provider")
    }

    fn call(&self, verb: Verb, request: &Value) -> Result<Value, adapter::Refusal> {
        adapter::call(self.provider(), verb, request, self.strategy.timeout)
    }

    /// Settles the reward each earlier work task of a paid chain still holds, as its own step after
    /// the payout, and records it on the row as `chain_settle`. A chain left with a task unsettled
    /// keeps `settled: false`, and confirm on the paid row runs this step again under the same keys.
    fn settle_chain(&self, row: &Value) -> Result<Value, Failure> {
        let was = &row["chain_settle"];
        if row["review_loop"]["on_exhausted"] != "new_task" || was["settled"] == true {
            return Ok(was.clone());
        }
        let key = write_key(
            "chain settle",
            self.ctx.scope().unwrap_or_default(),
            &self.strategy.name,
            &format!("{}\n{}", text(row, "content_id"), row["attempt"]),
        );
        let request = json!({"handle": self.handle, "settle_chain": true, "idempotency_key": key,
                             "review_loop": row["review_loop"]});
        let (chained, unsettled) = match self.call(Verb::Confirm, &request) {
            Ok(reply) => (
                reply["chained"].as_array().cloned().unwrap_or_default(),
                reply["unsettled"].as_array().cloned().unwrap_or_default(),
            ),
            Err(r) => (
                Vec::new(),
                vec![json!({"error": r.message, "detail": r.detail})],
            ),
        };
        let mut all = was["chained"].as_array().cloned().unwrap_or_default();
        // A replayed reply under the same key lists a task again; its first record stands.
        for c in chained {
            if !all.iter().any(|x| x["task"] == c["task"]) {
                all.push(c);
            }
        }
        let record = json!({"settled": unsettled.is_empty(), "chained": all,
                            "unsettled": unsettled, "key": key, "at": podio_state::now()});
        update(self.ctx, self.id, |r| {
            r.insert("chain_settle".into(), record.clone());
        })?;
        if !unsettled.is_empty() {
            eprintln!(
                "podio: task {} is paid, but an earlier work task of its chain still holds its reward; \
                 re-run podio task confirm {} to settle it.",
                self.id, self.id
            );
        }
        Ok(record)
    }

    /// Logs a refusal as a `task.refused` event keyed by the task id.
    fn log(&self, verb: &str, r: &Refusal, paid: bool) {
        let mut payload = Map::new();
        payload.insert("reason".into(), json!(r.reason));
        payload.insert("verb".into(), json!(verb));
        payload.insert("error".into(), json!(r.message));
        payload.insert("paid".into(), json!(paid));
        match &r.detail {
            Value::Object(d) => {
                for (k, v) in d {
                    payload.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }
            Value::Null => {}
            d => {
                payload.insert("detail".into(), d.clone());
            }
        }
        let logged = crate::records::actor(self.ctx)
            .map_err(|e| Failure::from(e).text())
            .and_then(|actor| {
                self.ctx
                    .open()?
                    .append_event(
                        &actor,
                        "task.refused",
                        Some(self.id),
                        &Value::Object(payload),
                    )
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = logged {
            eprintln!("podio: the refusal wasn't logged: {e}");
        }
    }

    /// Prints the refusal and logs it; nothing goes to the market.
    fn refused(&self, verb: &str, r: &Refusal) -> Failure {
        self.checks.fail_unnamed(r.reason, true);
        let mut o = Map::new();
        o.insert("ok".into(), json!(false));
        o.insert("id".into(), json!(self.id));
        o.insert("reason".into(), json!(r.reason));
        o.insert("error".into(), json!(r.message));
        if !r.detail.is_null() {
            o.insert("detail".into(), r.detail.clone());
        }
        o.insert("sent".into(), json!(false));
        if let Some(row) = &self.proof {
            o.insert("proof".into(), self.proof_of(row));
        }
        out(&Value::Object(o));
        self.log(verb, r, false);
        Failure::Said
    }

    fn proof_of(&self, row: &Value) -> Value {
        proof::view(row, Some(&self.strategy), None, self.checks)
    }

    /// Re-reads the task from the market: its review, the reviewer's record and any payout.
    fn reread(&self) -> Result<Value, Failure> {
        self.call(Verb::Collect, &self.collect).map_err(|r| {
            said(
                "re-reading the task from the market failed; nothing was sent",
                &r,
                json!({"id": self.id, "handle": self.handle, "sent": false}),
            )
        })
    }

    /// Reads back the payout the market recorded for the task.
    fn read_payout(&self) -> Result<Value, adapter::Refusal> {
        self.call(Verb::Collect, &self.payout_read)
    }

    fn record_payout(&self, payout: Value, payout_ref: Option<&str>) -> Result<Value, Failure> {
        update(self.ctx, self.id, |row| {
            if let Some(r) = payout_ref.filter(|r| !r.is_empty()) {
                row.insert("payout_ref".into(), json!(r));
            }
            row.insert("payout".into(), payout);
        })
    }

    /// Files the Merge card pinned to the reviewed head, and records its id on the row. A card
    /// that can't be filed is said, not fatal: the payout it follows is already verified.
    fn merge_card(&self, p: &Pinned) -> Value {
        let filed = crate::records::todo::merge_card(
            self.ctx,
            self.id,
            self.attempt,
            &self.domain,
            &p.pr,
            &p.head,
        );
        match filed {
            Ok(card) => {
                let todo = card["id"].clone();
                if let Err(e) = update(self.ctx, self.id, |r| {
                    r.insert("merge_todo".into(), todo);
                }) {
                    eprintln!(
                        "podio: merge card filed but not recorded on the task: {}",
                        e.text()
                    );
                }
                card
            }
            Err(e) => {
                let e = Failure::from(e).text();
                eprintln!("podio: no merge card for task {}: {e}", self.id);
                json!({"filed": false, "error": e})
            }
        }
    }

    /// Records what the market paid, checked against the review; a mismatch is loud.
    fn verify(
        &self,
        paid: &Value,
        p: &Pinned,
        mode: Mode,
        key: &str,
        sent: bool,
        failed: Option<Refusal>,
    ) -> Result<(), Failure> {
        let check = failed.map_or_else(
            || self.checks.note("payout_matches", payout_matches(paid, p)),
            Err,
        );
        let reference = paid["ref"].as_str();
        let mut payout = json!({
            "state": if check.is_ok() { "verified" } else { "mismatch" },
            "mode": if mode == Mode::Auto { "auto" } else { "confirm" },
            "submission": p.submission, "worker": p.worker,
            "amount": p.amount, "currency": p.currency, "ref": reference,
            "market": paid, "key": key, "by": self.by, "at": podio_state::now(),
        });
        if let Err(r) = &check {
            payout["reason"] = json!(r.reason);
            payout["error"] = json!(r.message);
        }
        let row = self.record_payout(payout, reference)?;
        match check {
            Ok(()) => {
                let card = self.merge_card(p);
                // The payout is verified: a settle step that can't be recorded is a warning on it.
                let chain = self
                    .settle_chain(&row)
                    .unwrap_or_else(|e| json!({"settled": false, "warning": e.text()}));
                if self.proof.is_some() {
                    out(
                        &json!({"ok": true, "id": self.id, "paid": true, "sent": sent,
                                "proof": self.proof_of(&row)}),
                    );
                    return Ok(());
                }
                out(&json!({
                    "ok": true, "id": self.id, "strategy": self.strategy.name, "handle": self.handle,
                    "paid": true, "sent": sent, "payout": row["payout"], "payout_ref": row["payout_ref"],
                    "merge_card": card, "chain_settle": chain,
                }));
                Ok(())
            }
            Err(r) => {
                self.log("confirm", &r, true);
                eprintln!(
                    "podio: PAYOUT MISMATCH on task {}: {}. The money has moved; raise it with the market.",
                    self.id, r.message
                );
                let mut said = json!({
                    "ok": false, "id": self.id, "reason": r.reason, "error": r.message,
                    "paid": true, "sent": sent, "payout": row["payout"],
                });
                if self.proof.is_some() {
                    self.checks.fail_unnamed(r.reason, true);
                    said["proof"] = self.proof_of(&row);
                }
                out(&said);
                Err(Failure::Said)
            }
        }
    }
}

fn mode_of(meta: &Map<String, Value>, strategy: &str) -> Result<Mode, String> {
    Ok(
        match super::strategy::value(meta, strategy, "payout")?.as_str() {
            Some("auto") => Mode::Auto,
            _ => Mode::Confirm,
        },
    )
}

/// The checks on the row, the config and GitHub. `spend` is false for a payout already made.
fn local_checks(
    st: &State,
    row: &Value,
    run: &Run<'_>,
    p: &Pinned,
    spend: bool,
) -> Result<Result<(), Refusal>, String> {
    let class = text(row, "class");
    let c = &run.checks;
    let first = if by_panel(&run.strategy, row) {
        panel_admitted(&run.strategy, class, &row["review"], &row["panel"], c)
    } else {
        admitted(
            &run.strategy,
            class,
            text(&row["review"], "reviewer"),
            &row["reviewer_trust"],
            c,
        )
    };
    let first = first.and_then(|()| ranking_held(&run.strategy, row, &row["ranking"], p, c));
    let first = first.and_then(|()| {
        if row["finality"].is_object() {
            review::named_for_row(row, Ok(&run.strategy))
                .map_err(|e| review::Refusal {
                    reason: review::EVALUATOR_NOT_NAMED,
                    message: e,
                })
                .and_then(|n| match n.wallet {
                    Some(w) => review::evaluator_named(&w, text(&row["review"], "reviewer"), c),
                    None => Ok(()),
                })
                .and_then(|()| review::verdict_final(row, c))
                .map_err(Refusal::from)
        } else {
            Ok(())
        }
    });
    let first = first.and_then(|()| {
        if spend {
            c.note("within_spend", within_spend(st, run.id, &run.strategy, p))
        } else {
            Ok(())
        }
    });
    if first.is_err() {
        return Ok(first);
    }
    Ok(c.note("head_unmoved", head_unmoved(p)?))
}

/// The backstop just before paying (RFC-4 section 4): the market's own copy of the review, the
/// head and the reviewer's record, re-read now.
fn backstop(
    fresh: &Value,
    p: &Pinned,
    row: &Value,
    strategy: &Strategy,
    c: &Checks,
) -> Result<(), Refusal> {
    let panel = by_panel(strategy, row);
    let review = if panel {
        c.note("quorum_met", quorum_reached(fresh))?;
        panel_agreement(&fresh["panel"])
    } else {
        fresh["review"].clone()
    };
    c.note("review_approves_head", review_matches(&review, p))?;
    if panel {
        c.note("proposal_agrees", proposal_agrees(fresh))?;
    }
    c.note("head_unmoved", market_head(fresh, p))?;
    let class = text(row, "class");
    let met = if panel {
        panel_admitted(strategy, class, &review, &fresh["panel"], c)
    } else {
        admitted(
            strategy,
            class,
            text(&review, "reviewer"),
            &fresh["reviewer_trust"],
            c,
        )
    };
    met.map_err(|r| Refusal {
        reason: if r.reason == review::FLOOR_UNKNOWN {
            review::FLOOR_UNKNOWN
        } else {
            REVIEWER_DROPPED
        },
        message: format!("re-read just before paying: {}", r.message),
        detail: r.detail,
    })?;
    if review::is_ranked(row) {
        ranking_held(strategy, row, &fresh["ranking"], p, c)?;
        c.note("payout_matches", entries_paid(row, &fresh["ranking"]))?;
    }
    Ok(())
}

/// A ranked row's ranking, as `ranking` reports it, holds: see [`review::ranking_holds`]. The
/// approved build must be the rank-1 entrant's.
fn ranking_held(
    strategy: &Strategy,
    row: &Value,
    ranking: &Value,
    p: &Pinned,
    c: &Checks,
) -> Result<(), Refusal> {
    if !review::is_ranked(row) {
        return Ok(());
    }
    let policy = review::policy_for(strategy, text(row, "class"));
    review::ranking_holds(ranking, &policy, true, Some(&p.worker), c).map_err(Refusal::from)
}

/// The entries bounty paid rank 1: its award is the winner's submission and worker, for the
/// whole reward. A payout still proposed is not ready, with what releases it.
fn entries_paid(row: &Value, ranking: &Value) -> Result<(), Refusal> {
    let id = text(row, "id");
    let w = &ranking["winner"];
    let pay = &ranking["payout"];
    let paid = &pay["paid"];
    if text(paid, "to").is_empty() {
        let held = match pay["hold_until"].as_str() {
            Some(t) => format!(", held until {t}"),
            None => String::new(),
        };
        return Err(Refusal::new(
            NOT_READY,
            if pay["status"] == "pending" {
                format!(
                    "the entries bounty's payout to rank 1 is proposed{held}; podio task \
                     confirm-payout {id} releases it, then confirm again; nothing was sent"
                )
            } else {
                format!(
                    "the market shows no payout of the entries bounty to rank 1 ({}); nothing was \
                     sent",
                    pay["status"].as_str().unwrap_or("no proposal")
                )
            },
        )
        .with(json!({"entries_payout": pay})));
    }
    let reward = &row["reward"];
    let to = text(paid, "to");
    let sub = text(paid, "submission");
    let why = if !same_address(to, text(w, "worker")) {
        Some(format!("paid {to}, not rank 1's {}", text(w, "worker")))
    } else if !sub.is_empty() && sub != text(w, "submission") {
        Some(format!(
            "paid submission {sub}, not rank 1's {}",
            text(w, "submission")
        ))
    } else if units(text(paid, "amount")).is_none()
        || units(text(paid, "amount")) != units(text(reward, "amount"))
    {
        Some(format!(
            "paid {:?}, not the entries reward of {}",
            text(paid, "amount"),
            text(reward, "amount")
        ))
    } else {
        None
    };
    match why {
        Some(why) => Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!("the entries bounty {why}; nothing was sent"),
        )
        .with(json!({"entries_payout": pay, "winner": w}))),
        None => Ok(()),
    }
}

/// `podio task confirm-payout`: releases a ranked run's entries payout to rank 1, which the market
/// otherwise holds 24 hours, as the project owner, once the ranking is final and holds (its
/// reviewer or panel is the class's and meets the floor, a panel reached its quorum) and the
/// market's proposal pays exactly rank 1's submission and worker. The build hire is not checked:
/// the entries are paid for the ranking, whoever builds.
pub(super) fn confirm_payout(id: &str, ctx: &Ctx) -> Result<(), Failure> {
    confirm_payout_noting(id, ctx, &Checks::default(), None)
}

/// [`confirm_payout`], noting its checks in `checks`.
pub(super) fn confirm_payout_noting(
    id: &str,
    ctx: &Ctx,
    checks: &Checks,
    bound: Option<&Bound<'_>>,
) -> Result<(), Failure> {
    let (row, strategy, handle) = followed(id, ctx)?;
    if !review::is_ranked(&row) {
        return Err(format!(
            "task {id} isn't a ranked run; confirm-payout releases only a ranked run's entries \
             payout (strategies.<name>.entries)"
        )
        .into());
    }
    let run = Run {
        ctx,
        id,
        by: crate::records::actor(ctx)?.to_string(),
        handle,
        domain: text(&row, "domain").to_string(),
        attempt: row["attempt"].as_u64().unwrap_or(1),
        collect: adapter::collect_request(text(&row, "handle"), &row),
        payout_read: Value::Null,
        proof: None,
        checks,
        strategy,
    };
    if let Some(b) = bound {
        b.check(&row, checks)
            .map_err(|r| run.refused("confirm-payout", &r))?;
    }
    let fresh = run.reread()?;
    let ranking = &fresh["ranking"];
    let pay = &ranking["payout"];
    let w = &ranking["winner"];
    let policy = review::policy_for(&run.strategy, text(&row, "class"));
    if let Err(r) = review::ranking_holds(ranking, &policy, false, None, checks) {
        return Err(run.refused("confirm-payout", &Refusal::from(r)));
    }
    let final_rank = ranking["auto_accept"]["result"] == "accepted"
        || matches!(text(ranking, "rank_status"), "accepted" | "completed");
    if let Err(r) = checks.note(
        "ranking_final",
        if final_rank {
            Ok(())
        } else {
            Err(Refusal::new(
                NOT_READY,
                format!(
                    "the market's runner hasn't accepted the ranking review yet (rank step {}); \
                     nothing was sent",
                    ranking["rank_status"].as_str().unwrap_or("not open")
                ),
            ))
        },
    ) {
        return Err(run.refused("confirm-payout", &r));
    }
    if !text(&pay["paid"], "to").is_empty() {
        let checked = checks.note("payout_matches", entries_paid(&row, ranking));
        let released_by = if row["entries_payout"]["sent"] == true {
            "podio"
        } else if pay["status"] == "auto_paid" {
            "the market, after its hold"
        } else {
            "the market or the project owner, outside podio"
        };
        let record = json!({"state": "sent", "proposal": pay["proposal"], "ref": pay["paid"]["ref"],
                            "paid": pay["paid"], "at": podio_state::now(), "by": run.by,
                            "sent": row["entries_payout"]["sent"] == true,
                            "released_by": released_by});
        update(ctx, id, |r| {
            r.insert("entries_payout".into(), record.clone());
        })?;
        if let Err(r) = checked {
            return Err(run.refused("confirm-payout", &r));
        }
        out(
            &json!({"ok": true, "id": id, "paid": true, "sent": false, "already": true,
                    "entries_payout": record}),
        );
        return Ok(());
    }
    let pending = pay["status"] == "pending";
    let agrees = pay["winners"].as_array().is_some_and(|ws| {
        matches!(ws.as_slice(), [one] if one["share"].as_u64() == Some(10_000)
            && !text(w, "submission").trim().is_empty()
            && !text(w, "worker").trim().is_empty()
            && one["submission"] == w["submission"]
            && same_address(text(one, "worker"), text(w, "worker")))
    });
    let proposed = if !pending {
        Err(Refusal::new(
            NOT_READY,
            format!(
                "the run has no pending payout proposal on its entries bounty ({}); nothing was \
                 sent",
                pay["status"].as_str().unwrap_or("none")
            ),
        ))
    } else if !agrees {
        Err(Refusal::new(
            PAYOUT_MISMATCH,
            format!(
                "the entries payout proposal names {}, not the whole reward to rank 1's \
                 submission {} of {}; nothing was sent",
                pay["winners"], w["submission"], w["worker"]
            ),
        )
        .with(json!({"entries_payout": pay, "winner": w})))
    } else {
        Ok(())
    };
    if let Err(r) = checks.note("entries_proposal_agrees", proposed) {
        return Err(run.refused("confirm-payout", &r));
    }
    let key = write_key(
        "confirm payout",
        ctx.scope().unwrap_or_default(),
        &run.strategy.name,
        &format!(
            "{}\n{}\n{}",
            text(&row, "content_id"),
            row["attempt"],
            text(pay, "proposal")
        ),
    );
    let request = json!({"handle": run.handle, "entries_payout": true,
                         "submission": w["submission"], "worker": w["worker"],
                         "idempotency_key": key, "review_loop": row["review_loop"]});
    let sending = json!({"state": "sending", "proposal": pay["proposal"], "key": key,
                         "at": podio_state::now(), "by": run.by});
    update(ctx, id, |r| {
        r.insert("entries_payout".into(), sending.clone());
    })?;
    let reply = run.call(Verb::Confirm, &request).map_err(|r| {
        if r.reason() == Some(PAYOUT_MISMATCH) {
            return run.refused(
                "confirm-payout",
                &Refusal::new(PAYOUT_MISMATCH, r.message).with(r.detail),
            );
        }
        said(
            "confirming the entries payout was refused by the market",
            &r,
            json!({"id": id, "handle": run.handle, "idempotency_key": key,
                   "retry": "re-running podio task confirm-payout re-presents the same write under the same key"}),
        )
    })?;
    let paid = reply["payout"].clone();
    let sent = !reply["market"]["confirm"].is_null();
    let released_by = if sent {
        "podio"
    } else {
        "the market or the project owner, before this call"
    };
    let mut read_back = ranking.clone();
    read_back["payout"]["paid"] = paid.clone();
    let checked = if text(&paid, "to").is_empty() {
        Ok(())
    } else {
        checks.note("payout_matches", entries_paid(&row, &read_back))
    };
    let record = json!({"state": "sent", "proposal": pay["proposal"], "ref": reply["ref"],
                        "paid": paid, "key": key, "at": podio_state::now(), "by": run.by,
                        "sent": sent, "released_by": released_by});
    update(ctx, id, |r| {
        r.insert("entries_payout".into(), record.clone());
        if let Some(rk) = r.get_mut("ranking").filter(|v| v.is_object()) {
            rk["payout"]["paid"] = paid.clone();
            rk["payout"]["status"] = json!("confirmed");
        }
    })?;
    if let Err(r) = checked {
        eprintln!(
            "podio: PAYOUT MISMATCH on task {id}'s entries bounty: {}. The money has moved; raise \
             it with the market.",
            r.message
        );
        out(
            &json!({"ok": false, "id": id, "reason": r.reason, "error": r.message,
                    "paid": true, "sent": sent, "entries_payout": record}),
        );
        return Err(Failure::Said);
    }
    out(
        &json!({"ok": true, "id": id, "paid": !text(&paid, "to").is_empty(), "sent": true,
                "entries_payout": record}),
    );
    Ok(())
}

/// The market's deliverable, when it names one, is still the pinned head.
fn market_head(fresh: &Value, p: &Pinned) -> Result<(), Refusal> {
    let d = &fresh["deliverable"];
    if !d.is_null() && (text(d, "head") != p.head || text(d, "pr") != p.pr) {
        return Err(Refusal::new(
            HEAD_MOVED,
            format!(
                "the market now names {} at {}, not the pinned {} at {}",
                text(d, "pr"),
                text(d, "head"),
                p.pr,
                p.head
            ),
        ));
    }
    Ok(())
}

pub(super) fn confirm(id: &str, proof: bool, ctx: &Ctx) -> Result<(), Failure> {
    confirm_noting(id, proof, ctx, &Checks::default(), None)
}

/// [`confirm`], noting its checks in `checks` beside any already made.
pub(super) fn confirm_noting(
    id: &str,
    proof: bool,
    ctx: &Ctx,
    checks: &Checks,
    bound: Option<&Bound<'_>>,
) -> Result<(), Failure> {
    let (row, strategy, handle) = followed(id, ctx)?;
    if strategy.trust != "review" {
        return Err(format!(
            "task {id} runs under {}, which settles by {}; confirm pays only work trusted by review",
            strategy.name, strategy.trust
        )
        .into());
    }
    let st: State = ctx.open_read_only()?.read().map_err(|e| e.to_string())?;
    let name = strategy.name.clone();
    let mut run = Run {
        ctx,
        id,
        by: crate::records::actor(ctx)?.to_string(),
        strategy,
        handle,
        domain: text(&row, "domain").to_string(),
        attempt: row["attempt"].as_u64().unwrap_or(1),
        collect: adapter::collect_request(text(&row, "handle"), &row),
        payout_read: Value::Null,
        proof: proof.then(|| row.clone()),
        checks,
    };
    run.payout_read = payout_read(&run.strategy, &row);
    if let Some(b) = bound {
        b.check(&row, checks)
            .map_err(|r| run.refused("confirm", &r))?;
    }
    let mode = if row["project"].is_null() {
        mode_of(&st.meta, &name)?
    } else {
        Mode::Confirm
    };
    let had = row["payout"]["state"].as_str().unwrap_or_default();
    match had {
        "verified" => {
            let chain = run
                .settle_chain(&row)
                .unwrap_or_else(|e| json!({"settled": false, "warning": e.text()}));
            if proof {
                run.checks.mark("paid_earlier", true);
                out(
                    &json!({"ok": true, "id": id, "paid": true, "sent": false, "already": true,
                            "proof": run.proof_of(&row)}),
                );
                return Ok(());
            }
            out(
                &json!({"ok": true, "id": id, "paid": true, "sent": false, "already": true,
                        "payout": row["payout"], "payout_ref": row["payout_ref"],
                        "chain_settle": chain}),
            );
            return Ok(());
        }
        "mismatch" => {
            eprintln!("podio: PAYOUT MISMATCH on task {id} is already recorded; nothing was sent.");
            let mut said = json!({"ok": false, "id": id, "reason": PAYOUT_MISMATCH, "paid": true,
                                  "sent": false, "error": row["payout"]["error"], "payout": row["payout"]});
            if proof {
                run.checks.mark("payout_matches", false);
                said["proof"] = run.proof_of(&row);
            }
            out(&said);
            return Err(Failure::Said);
        }
        _ => {}
    }
    if text(&row, "state") != "verified" && !row["project"].is_null() {
        let fresh = run.reread()?;
        // A panel's review is accepted by the market's runner, never by podio.
        if by_panel(&run.strategy, &row) {
            if let Err(r) = run.checks.note("quorum_met", quorum_reached(&fresh)) {
                return Err(run.refused("confirm", &r));
            }
        } else if fresh["market"]["review_delivered"].is_object() && row["review_loop"].is_null() {
            return accept_review(&run, &row, &fresh);
        }
    }
    run.checks
        .note("settled", settled_by_review(&row))
        .map_err(|r| run.refused("confirm", &r))?;
    let p = run
        .checks
        .note("review_approves_head", pinned(&row))
        .map_err(|r| run.refused("confirm", &r))?;
    let was = text(&row["payout"], "submission");
    if !was.is_empty() && was != p.submission {
        run.checks.mark("payout_matches", false);
        return Err(run.refused(
            "confirm",
            &Refusal::new(
                PAYOUT_MISMATCH,
                format!(
                    "a confirm for submission {was} was already started; the pin is now {}",
                    p.submission
                ),
            ),
        ));
    }
    let key = row["payout"]["key"].as_str().map_or_else(
        || {
            write_key(
                "confirm",
                ctx.scope().unwrap_or_default(),
                &name,
                &format!(
                    "{}\n{}\n{}",
                    text(&row, "content_id"),
                    row["attempt"],
                    p.submission
                ),
            )
        },
        str::to_string,
    );

    if matches!(had, "sending" | "unverified") {
        let fresh = run.read_payout().map_err(|r| {
            said(
                "reading the payout back from the market failed; nothing was sent",
                &r,
                json!({"id": id, "handle": run.handle, "sent": false}),
            )
        })?;
        if let Some(paid) = settled(&fresh) {
            return run.verify(paid, &p, mode, &key, false, None);
        }
        if had == "unverified" {
            return Err(format!(
                "the market accepted the confirm for task {id} but hasn't reported the payout yet; \
                 nothing was sent again. Re-run podio task confirm {id} to verify it."
            )
            .into());
        }
    }

    let fresh = run.reread()?;
    // A project run's workflow was posted with payout: confirm, whatever the setting says.
    let posted = !row["project"].is_null();
    let auto = !posted && (mode == Mode::Auto || fresh["payout_mode"] == "auto");
    let mode = if auto { Mode::Auto } else { Mode::Confirm };
    if let Some(paid) = settled(&fresh) {
        // Paid without podio's confirm (auto, the market's own review, or by hand): every
        // check still runs, and a failure is recorded against the payout.
        let failed = local_checks(&st, &row, &run, &p, false)?
            .and_then(|()| backstop(&fresh, &p, &row, &run.strategy, run.checks))
            .err();
        // An unread floor defers only a payout that matches: a wrong one is recorded now.
        if let Some(r) = failed
            .as_ref()
            .filter(|r| r.reason == review::FLOOR_UNKNOWN)
        {
            let pay = run
                .checks
                .note("payout_matches", payout_matches(paid, &p))
                .and_then(|()| {
                    if review::is_ranked(&row) {
                        run.checks
                            .note("payout_matches", entries_paid(&row, &fresh["ranking"]))
                    } else {
                        Ok(())
                    }
                });
            if let Err(m) = pay {
                return run.verify(paid, &p, mode, &key, false, Some(m));
            }
            return Err(run.refused("confirm", r));
        }
        // A check still waiting on the market isn't a mismatch: refuse and record nothing.
        if let Some(r) = failed
            .as_ref()
            .filter(|r| [NOT_READY, review::NOT_FINAL, review::FLOOR_UNKNOWN].contains(&r.reason))
        {
            return Err(run.refused("confirm", r));
        }
        return run.verify(paid, &p, mode, &key, false, failed);
    }
    if auto {
        return Err(format!(
            "the market pays task {id} on its own (strategies.{name}.payout is auto, or its \
             review carries the payout) and hasn't yet; nothing was sent. Re-run confirm after \
             it pays to verify the payout."
        )
        .into());
    }
    if let Err(r) = local_checks(&st, &row, &run, &p, true)? {
        return Err(run.refused("confirm", &r));
    }
    if let Err(r) = backstop(&fresh, &p, &row, &run.strategy, run.checks) {
        return Err(run.refused("confirm", &r));
    }
    if review::is_ranked(&row) {
        // The proof reads the ranking from the row, so it shows the one just checked.
        let mut checked = fresh["ranking"].clone();
        checked["trust"] = json!("untrusted_data");
        update(ctx, id, |r| {
            r.insert("ranking".into(), checked.clone());
        })?;
    }
    if by_panel(&run.strategy, &row) {
        if let Err(r) = run
            .checks
            .note("proposal_pending", proposal_pending(&fresh))
        {
            return Err(run.refused("confirm", &r));
        }
    }

    let mut payout = json!({
        "state": "sending", "mode": "confirm", "submission": p.submission, "worker": p.worker,
        "amount": p.amount, "currency": p.currency, "key": key, "by": run.by, "at": podio_state::now(),
    });
    // The budget is checked again in the write that claims the payout, so two confirms running
    // at once can't both fit under it.
    let claimed = crate::records::write(ctx, |st, _| {
        let now = st
            .get(Collection::Tasks, id)
            .cloned()
            .unwrap_or(Value::Null);
        let busy = text(&now["payout"], "state");
        if !busy.is_empty() && busy != "sending" {
            return Ok(Err(Refusal::new(
                NOT_READY,
                format!("another confirm moved task {id}'s payout to {busy} meanwhile"),
            )));
        }
        if let Err(r) = run
            .checks
            .note("within_spend", within_spend(st, id, &run.strategy, &p))
        {
            return Ok(Err(r));
        }
        if let Some(r) = st
            .get_mut(Collection::Tasks, id)
            .and_then(Value::as_object_mut)
        {
            r.insert("payout".into(), payout.clone());
            r.insert("updated".into(), json!(podio_state::now()));
        }
        Ok(Ok(()))
    })
    .map_err(Failure::from)?;
    if let Err(r) = claimed {
        return Err(run.refused("confirm", &r));
    }
    let mut request = json!({
        "handle": run.handle, "submission": p.submission, "worker": p.worker,
        "amount": p.amount, "currency": p.currency, "repo": p.repo, "pr": p.pr, "head": p.head,
        "idempotency_key": key,
    });
    if row["review_loop"].is_object() {
        request["review_loop"] = row["review_loop"].clone();
    }
    let reply = run.call(Verb::Confirm, &request).map_err(|r| {
        if r.reason() == Some(PAYOUT_MISMATCH) {
            if let Err(e) = run.record_payout(Value::Null, None) {
                eprintln!("podio: the claimed payout wasn't released: {}", e.text());
            }
            return run.refused(
                "confirm",
                &Refusal::new(PAYOUT_MISMATCH, r.message).with(r.detail),
            );
        }
        said(
            "confirm refused by the market",
            &r,
            json!({"id": id, "handle": run.handle, "idempotency_key": key,
                   "retry": "re-running podio task confirm re-presents the same write under the same key"}),
        )
    })?;
    payout["state"] = json!("unverified");
    payout["ref"] = reply["ref"].clone();
    run.record_payout(payout, reply["ref"].as_str())?;
    let mut paid = reply
        .get("payout")
        .filter(|p| !text(p, "to").is_empty())
        .cloned();
    // The market can take a few seconds to show a payout it has accepted; only reads repeat.
    for wait in READ_BACK.iter().filter(|_| paid.is_none()) {
        std::thread::sleep(*wait);
        let after = match run.read_payout() {
            Ok(after) => after,
            Err(r) => return Err(said(
                "the market accepted the confirm, but reading the payout back failed; re-run podio task confirm to verify it",
                &r,
                json!({"id": id, "paid": true, "sent": true, "ref": reply["ref"]}),
            )),
        };
        if let Some(p) = settled(&after) {
            paid = Some(p.clone());
            break;
        }
        if paid.is_some() {
            break;
        }
    }
    match paid {
        Some(paid) => run.verify(&paid, &p, mode, &key, true, None),
        None => Err(format!(
            "the market accepted the confirm for task {id} (ref {}) but shows no payout yet; \
             re-run podio task confirm {id} to verify it. Nothing more will be sent.",
            reply["ref"]
        )
        .into()),
    }
}

/// The owner's acceptance of a delivered review, which pays the reviewer and turns its
/// recommendation into the payout proposal; only for a reviewer the class's policy and floor admit
/// on the record re-read now. The worker is paid only by a later confirm, after settle.
fn accept_review(run: &Run<'_>, row: &Value, fresh: &Value) -> Result<(), Failure> {
    let d = &fresh["market"]["review_delivered"];
    let (sub, worker) = (text(d, "submission"), text(d, "worker"));
    let entrant = fresh["submissions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|s| same_address(text(s, "worker"), worker));
    if entrant {
        return Err(run.refused(
            "confirm",
            &Refusal::new(
                REVIEWER_BELOW_FLOOR,
                format!("reviewer {worker} also entered the work it reviewed"),
            ),
        ));
    }
    if let Err(r) = admitted(
        &run.strategy,
        text(row, "class"),
        worker,
        &fresh["reviewer_trust"],
        run.checks,
    ) {
        return Err(run.refused("confirm", &r));
    }
    let key = write_key(
        "accept review",
        run.ctx.scope().unwrap_or_default(),
        &run.strategy.name,
        &format!("{}\n{}\n{sub}", text(row, "content_id"), row["attempt"]),
    );
    let request =
        json!({"handle": run.handle, "submission": sub, "worker": worker, "idempotency_key": key});
    let reply = run.call(Verb::AcceptReview, &request).map_err(|r| {
        said(
            "accepting the review was refused by the market",
            &r,
            json!({"id": run.id, "handle": run.handle, "idempotency_key": key, "sent": false}),
        )
    })?;
    let record = json!({"submission": sub, "worker": worker, "ref": reply["ref"], "key": key,
                        "by": run.by, "at": podio_state::now()});
    update(run.ctx, run.id, |r| {
        r.insert("review_accept".into(), record.clone());
    })?;
    out(&json!({
        "ok": true, "id": run.id, "review_accepted": true, "paid": false, "sent": true,
        "review_accept": record,
        "next": format!("podio task collect {} reads the review's payout proposal; settle it, then confirm again to pay", run.id),
    }));
    Ok(())
}

pub(super) fn cancel(id: &str, ctx: &Ctx) -> Result<(), Failure> {
    let (row, strategy, handle) = followed(id, ctx)?;
    let checks = Checks::default();
    let mut run = Run {
        ctx,
        id,
        by: crate::records::actor(ctx)?.to_string(),
        strategy,
        handle,
        domain: text(&row, "domain").to_string(),
        attempt: row["attempt"].as_u64().unwrap_or(1),
        collect: adapter::collect_request(text(&row, "handle"), &row),
        payout_read: Value::Null,
        proof: None,
        checks: &checks,
    };
    run.payout_read = payout_read(&run.strategy, &row);
    let state = text(&row, "state");
    if committed(&row) {
        return Err(run.refused(
            "cancel",
            &Refusal::new(
                ALREADY_PAID,
                format!(
                    "task {id} has a payout ({}); a paid task can't be cancelled",
                    row["payout"]["state"]
                        .as_str()
                        .or(row["payout_ref"].as_str())
                        .unwrap_or("recorded")
                ),
            ),
        ));
    }
    if state == "cancelled" {
        out(&json!({"ok": true, "id": id, "state": "cancelled", "sent": false, "already": true}));
        return Ok(());
    }
    if !ACTIVE.contains(&state)
        && state != "verified"
        && !(state == "failed" && unpaid_in_flight(&row))
    {
        return Err(format!("task {id} is {state}; there is nothing to cancel").into());
    }
    let status = run
        .call(Verb::Status, &adapter::status_request(&run.handle, &row))
        .map_err(|r| {
            said(
                "status failed; nothing was sent",
                &r,
                json!({"id": id, "handle": run.handle, "sent": false}),
            )
        })?;
    if status["state"] == "accepted" {
        return Err(run.refused(
            "cancel",
            &Refusal::new(
                ALREADY_ACCEPTED,
                format!(
                    "the market already accepted a winner for task {id}; it can't be cancelled"
                ),
            ),
        ));
    }
    let key = write_key(
        "cancel",
        ctx.scope().unwrap_or_default(),
        &run.strategy.name,
        &format!("{}\n{}", text(&row, "content_id"), row["attempt"]),
    );
    let sent = status["state"] != "cancelled";
    let reply = if sent {
        let review = Some(&row["review"])
            .filter(|r| r["handle"] == run.handle.as_str())
            .cloned()
            .unwrap_or(Value::Null);
        let mut request = json!({"handle": run.handle, "idempotency_key": key, "review": review});
        if row["review_loop"].is_object() {
            request["review_loop"] = row["review_loop"].clone();
        }
        run.call(Verb::Cancel, &request).map_err(|r| {
            said(
                "cancel refused by the market",
                &r,
                json!({"id": id, "handle": run.handle, "idempotency_key": key}),
            )
        })?
    } else {
        json!({"state": "cancelled", "ref": null})
    };
    let at = podio_state::now();
    let cancel = json!({"by": run.by, "at": at, "ref": reply["ref"], "key": key});
    let row = update(ctx, id, |r| {
        r.insert("state".into(), json!("cancelled"));
        r.insert("cancel".into(), cancel);
        r.insert(
            "market".into(),
            json!({"state": reply["state"], "checked": at}),
        );
    })?;
    out(
        &json!({"ok": true, "id": id, "handle": run.handle, "state": row["state"],
                "sent": sent, "cancel": row["cancel"]}),
    );
    Ok(())
}

/// The reject fee `bps` basis points of `reward` pay, rounded up: a bound must not fall short.
fn reject_fee(reward: u128, bps: u64) -> u128 {
    let bps = u128::from(bps);
    (reward / 10_000)
        .saturating_mul(bps)
        .saturating_add((reward % 10_000 * bps).div_ceil(10_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_payout_read_carries_the_loop() {
        let looped = row(json!({"review_loop": {"max_rounds": 6, "on_exhausted": "new_task"}}));
        let r = payout_request(true, &looped);
        assert_eq!(r["payout_only"], true, "{r}");
        assert_eq!(r["review_loop"], looped["review_loop"], "{r}");
        assert!(
            payout_request(true, &row(json!({})))
                .get("review_loop")
                .is_none(),
            "a row without a loop sends none"
        );
        assert_eq!(
            payout_request(false, &looped)["review_loop"],
            looped["review_loop"],
            "a single reviewer's read is the collect request"
        );
    }

    #[test]
    fn an_expected_payout_is_compared_in_exact_units() {
        let e = |amount, currency| Expect { amount, currency };
        assert!(e("1.50", None).check("1.5", "USDC").is_ok());
        assert!(e("01.5", Some("usdc")).check("1.5", "USDC").is_ok());
        assert!(e("1.5", Some("OUSD")).check("1.5", "USDC").is_err());
        let r = e("0.002", None).check("0.001", "OUSD").unwrap_err();
        assert_eq!(r.reason, PAYOUT_MISMATCH);
        assert_eq!(
            r.detail,
            json!({"expected": {"amount": "0.002", "currency": null},
                   "actual": {"amount": "0.001", "currency": "OUSD"}})
        );
        assert!(e("1", None).check("", "USDC").is_err());
    }

    #[test]
    fn a_payout_is_bound_to_the_attempt_collected() {
        let collected = row(
            json!({"attempt": 1, "content_id": "c1", "reward": {"amount": "1.5", "currency": "USDC"}}),
        );
        let expect = Expect {
            amount: "1.5",
            currency: None,
        };
        let b = Bound::of(&collected, Some(expect));
        let checks = Checks::default();
        assert!(b.check(&collected, &checks).is_ok());
        assert_eq!(checks.failed(), Vec::<String>::new());
        let mut later = collected.clone();
        later["attempt"] = json!(2);
        let r = b.check(&later, &checks).unwrap_err();
        assert_eq!(r.reason, ATTEMPT_CHANGED);
        let mut repriced = collected.clone();
        repriced["reward"]["amount"] = json!("3");
        assert_eq!(
            b.check(&repriced, &checks).unwrap_err().reason,
            PAYOUT_MISMATCH
        );
        let quiet = Checks::default();
        let unexpecting = Bound::of(&collected, None);
        assert!(unexpecting.check(&collected, &quiet).is_ok());
        assert!(
            quiet.failed().is_empty() && !quiet.passed(),
            "no check noted"
        );
        assert!(unexpecting.check(&later, &quiet).is_err());
        assert_eq!(quiet.failed(), vec!["attempt_unchanged".to_string()]);
    }

    #[test]
    fn a_reject_fee_rounds_up() {
        assert_eq!(reject_fee(1_500_000, 2000), 300_000, "exact");
        assert_eq!(reject_fee(1_000_001, 2000), 200_001, "200000.2 rounds up");
        assert_eq!(reject_fee(3, 3333), 1, "0.9999 rounds up");
        assert_eq!(reject_fee(0, 2000), 0, "nothing");
        assert_eq!(
            reject_fee(u128::MAX, 10_000),
            u128::MAX,
            "no overflow at the whole reward"
        );
    }

    fn row(extra: Value) -> Value {
        let head = "a".repeat(40);
        let mut v = json!({
            "id": "T", "state": "verified", "rule": "review", "settlement": format!("r_{}", "0".repeat(64)),
            "repo": "o/r", "attempt": 1, "handle": "h1", "class": "standard",
            "review": {"handle": "h1", "reviewer": "0xRev", "verdict": "approve", "submission": "s1"},
            "deliverable": null,
            "candidates": [
                {"submission": "s1", "worker": "0xAA", "repo": "o/r", "pr": "https://github.com/o/r/pull/3",
                 "head": head, "repo_matches": true, "winner": false},
                {"submission": "s2", "worker": "0xBB", "repo": "o/r", "pr": "https://github.com/o/r/pull/4",
                 "head": "b".repeat(40), "repo_matches": true, "winner": false}
            ],
            "reward": {"amount": "1.5", "currency": "USDC"},
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    #[test]
    fn amounts_compare_exactly() {
        assert_eq!(units("1.5"), units("1.500000"));
        assert_ne!(units("1.5"), units("1.4999999"));
        assert_eq!(units("1."), None);
        assert_eq!(units("-1"), None);
        assert_eq!(units("1e3"), None);
        assert_eq!(shown(units("2000.25").unwrap()), "2000.25");
        assert_eq!(shown(units("7").unwrap()), "7");
    }

    #[test]
    fn the_pin_is_what_the_settled_review_chose() {
        let p = pinned(&row(json!({}))).unwrap();
        assert_eq!((p.submission.as_str(), p.worker.as_str()), ("s1", "0xAA"));
        assert_eq!(p.pr, "https://github.com/o/r/pull/3");
        let reason = |extra: Value| pinned(&row(extra)).unwrap_err().reason;
        assert_eq!(reason(json!({"state": "collected"})), NOT_READY);
        assert_eq!(reason(json!({"state": "failed"})), NOT_READY);
        assert_eq!(reason(json!({"settlement": null})), NOT_READY);
        assert_eq!(reason(json!({"rule": "receipts"})), NOT_READY);
        assert_eq!(reason(json!({"reward": null})), NOT_READY);
        assert_eq!(reason(json!({"review": null})), PAYOUT_MISMATCH);
        assert_eq!(
            reason(
                json!({"review": {"handle": "h1", "reviewer": "0xRev", "verdict": "reject", "submission": "s1"}})
            ),
            PAYOUT_MISMATCH
        );
        assert_eq!(
            reason(
                json!({"review": {"handle": "h0", "reviewer": "0xRev", "verdict": "approve", "submission": "s1"}})
            ),
            PAYOUT_MISMATCH,
            "a review of an earlier attempt"
        );
        let mut winner_other = row(json!({}));
        winner_other["candidates"][1]["winner"] = json!(true);
        assert_eq!(pinned(&winner_other).unwrap_err().reason, PAYOUT_MISMATCH);
        let moved = json!({"deliverable": {"repo": "o/r", "pr": "https://github.com/o/r/pull/3", "head": "c".repeat(40)}});
        assert_eq!(reason(moved), PAYOUT_MISMATCH);
    }

    #[test]
    fn the_markets_review_must_still_choose_the_pinned_submission() {
        let p = pinned(&row(json!({}))).unwrap();
        let ok = json!({"reviewer": "0xRev", "verdict": "approve", "submission": "s1"});
        assert!(review_matches(&ok, &p).is_ok());
        for bad in [
            Value::Null,
            json!({"reviewer": "0xRev", "verdict": "approve"}),
            json!({"reviewer": "0xRev", "verdict": "approve", "submission": "s2"}),
            json!({"reviewer": "0xRev", "verdict": "partial", "submission": "s1"}),
        ] {
            assert_eq!(
                review_matches(&bad, &p).unwrap_err().reason,
                PAYOUT_MISMATCH,
                "{bad}"
            );
        }
    }

    #[test]
    fn the_reviewer_is_held_to_the_class_floor() {
        let meta = json!({"strategies": {"outsourced": {"trust": {"classes": {"guarded": {"floor": {"min_completed_jobs": 20}}}}}}});
        let s = super::super::strategy::resolve(
            "outsourced",
            meta.as_object().unwrap(),
            super::super::strategy::On::Pinned("base"),
        )
        .unwrap();
        let rec = |jobs: u64, rating: f64| json!({"reviewer": "0xRev", "completed_jobs": jobs, "rating": rating, "source": "t"});
        assert!(admitted(&s, "standard", "0xrev", &rec(5, 3.0), &Checks::default()).is_ok());
        let r = admitted(&s, "standard", "0xRev", &rec(4, 5.0), &Checks::default()).unwrap_err();
        assert_eq!(r.reason, REVIEWER_BELOW_FLOOR);
        assert!(admitted(&s, "guarded", "0xRev", &rec(10, 5.0), &Checks::default()).is_err());
        assert!(admitted(&s, "standard", "0xRev", &Value::Null, &Checks::default()).is_err());
        let r = admitted(&s, "standard", "0xOther", &rec(9, 5.0), &Checks::default()).unwrap_err();
        assert!(r.message.contains("not 0xOther's"), "{}", r.message);
    }

    #[test]
    fn a_payout_matches_only_the_reviewed_worker_and_the_reward() {
        let p = pinned(&row(json!({}))).unwrap();
        let paid =
            json!({"to": "0xaa", "submission": "s1", "amount": "1.500000", "currency": "USDC"});
        assert!(payout_matches(&paid, &p).is_ok());
        for (k, v) in [
            ("to", json!("0xBB")),
            ("submission", json!("s2")),
            ("amount", json!("1.4")),
            ("amount", Value::Null),
            ("currency", json!("USD")),
        ] {
            let mut bad = paid.clone();
            bad[k] = v;
            assert_eq!(
                payout_matches(&bad, &p).unwrap_err().reason,
                PAYOUT_MISMATCH,
                "{bad}"
            );
        }
    }
}
