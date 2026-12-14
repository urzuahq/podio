//! `podio task accept`: collect, settle and confirm a task the market's review approved, in one
//! call, through the same code each of those commands runs. It stops at the first refusal and
//! prints one result with the proof of every check the steps made. Nothing is paid before settle
//! passes; a ranked run's held entries payout is released after it and before confirm, so a
//! confirm refused later still reports that release as `entries_payout`.

use std::collections::HashMap;
use std::path::Path;

use podio_contracts::Settlement;
use podio_receipts::{PullHead, Status};
use podio_state::Collection;
use serde_json::{json, Map, Value};

use super::confirm::{self, NOT_READY};
use super::proof::{self, Checks};
use super::review;
use super::strategy::Strategy;
use super::{collect_row, holding, out, settlement_draft, Collected, Failure};
use crate::proof::settle;
use crate::scope::Ctx;

/// `--pr` names a repo other than the one the row's pull request is in.
pub(super) const PR_MISMATCH: &str = "pr_mismatch";

const SUMMARY: &str = "Accepted on the market's review, which approved the delivered head.";

pub(super) struct Opts<'a> {
    pub pr: Option<&'a str>,
    pub checkout: &'a Path,
    pub proof: bool,
    pub dry_run: bool,
    pub expect: Option<confirm::Expect<'a>>,
}

/// `--expect-payout`'s value: a plain decimal amount, its trailing fraction zeros dropped.
pub(super) fn parse_amount(s: &str) -> Result<String, String> {
    let amount = match s.split_once('.') {
        Some((whole, frac)) if !frac.is_empty() => {
            let frac = frac.trim_end_matches('0');
            if frac.is_empty() {
                whole.to_string()
            } else {
                format!("{whole}.{frac}")
            }
        }
        _ => s.to_string(),
    };
    if confirm::units(&amount).is_some() {
        return Ok(amount);
    }
    let digits = amount.split_once('.').map_or(0, |(_, f)| f.len());
    if crate::settings::is_amount(&amount) && digits > confirm::SCALE {
        Err(format!(
            "{s:?} has more than {} decimal places",
            confirm::SCALE
        ))
    } else {
        Err(format!("{s:?} isn't a plain decimal amount, such as 0.002"))
    }
}

/// What the collected row shows already moved: `(paid, sent, already)`, `sent` None when a
/// payout was started and the market may or may not have taken it.
fn moved(row: &Value) -> (bool, Option<bool>, bool) {
    let payout = &row["payout"];
    match payout["state"].as_str() {
        Some("sending") => (false, None, false),
        Some("unverified") => (false, Some(true), false),
        Some("verified") => (true, Some(false), true),
        _ if payout["to"].is_string()
            || row["payout_ref"].as_str().is_some_and(|r| !r.is_empty())
            || row["ranking"]["payout"]["paid"]["to"].is_string() =>
        {
            (true, Some(false), true)
        }
        _ => (false, Some(false), false),
    }
}

/// What a step refused, as that step said it.
struct Refused {
    step: &'static str,
    reason: Value,
    error: Value,
    detail: Value,
    paid: bool,
    /// None when the market may or may not have taken the confirm.
    sent: Option<bool>,
    already: bool,
}

impl Refused {
    fn new(step: &'static str, reason: impl Into<Value>, error: impl Into<String>) -> Self {
        Refused {
            step,
            reason: reason.into(),
            error: Value::String(error.into()),
            detail: Value::Null,
            paid: false,
            sent: Some(false),
            already: false,
        }
    }

    /// The refusal a step printed, or the message it failed with.
    fn said(step: &'static str, failure: Failure, held: Option<Value>) -> Self {
        let held = held.unwrap_or(Value::Null);
        let error = match failure {
            Failure::Message(m) => Value::String(m),
            Failure::Said => held["error"].clone(),
        };
        Refused {
            step,
            reason: held["reason"].clone(),
            error,
            detail: held["detail"].clone(),
            paid: held["paid"] == true,
            sent: Some(held["sent"] == true),
            already: false,
        }
    }
}

struct Accept<'a> {
    ctx: &'a Ctx,
    id: &'a str,
    opts: &'a Opts<'a>,
    checks: Checks,
    /// The entries payout this accept released, or tried to: `sent` true, or null when it can't
    /// tell whether the market took it.
    entries: std::cell::RefCell<Option<Value>>,
}

impl Accept<'_> {
    fn stored_row(&self) -> Option<Value> {
        self.ctx
            .open_read_only()
            .ok()?
            .get(Collection::Tasks, self.id)
            .ok()
            .flatten()
    }

    /// Prints the one result: `stage` and the proof of `row`, or the refusal.
    fn said(
        &self,
        stage: &str,
        row: Option<&Value>,
        strategy: Option<&Strategy>,
        delivered: Option<&str>,
        extra: Map<String, Value>,
    ) {
        let mut o = Map::new();
        o.insert("ok".into(), json!(!stage.starts_with("refused_at:")));
        o.insert("id".into(), json!(self.id));
        o.insert("stage".into(), json!(stage));
        o.insert("paid".into(), json!(false));
        o.insert("sent".into(), json!(false));
        o.extend(extra);
        if let Some(e) = self.entries.borrow().clone() {
            // Money the entries release moved, or may have, is never reported as nothing sent.
            if o.get("sent") != Some(&json!(true)) {
                match &e["sent"] {
                    Value::Bool(true) => o.insert("sent".into(), json!(true)),
                    Value::Null => o.insert("sent".into(), Value::Null),
                    _ => None,
                };
            }
            o.insert("entries_payout".into(), e);
        }
        if self.opts.dry_run {
            o.insert("dry_run".into(), json!(true));
        }
        let row = row.cloned().unwrap_or(Value::Null);
        if self.opts.proof {
            let shown = if row.is_null() {
                Value::Null
            } else {
                proof::view(&row, strategy, delivered, &self.checks)
            };
            o.insert("proof".into(), shown);
        } else {
            o.insert("settlement".into(), row["settlement"].clone());
            o.insert("payout_ref".into(), row["payout_ref"].clone());
            o.insert("failed".into(), json!(self.checks.failed()));
        }
        out(&Value::Object(o));
    }

    fn refused(
        &self,
        r: Refused,
        row: Option<&Value>,
        strategy: Option<&Strategy>,
        delivered: Option<&str>,
    ) -> Failure {
        let mut extra = Map::new();
        extra.insert("paid".into(), json!(r.paid));
        extra.insert("sent".into(), json!(r.sent));
        if r.already {
            extra.insert("already".into(), json!(true));
        }
        if !r.reason.is_null() {
            extra.insert("reason".into(), r.reason);
        }
        extra.insert("error".into(), r.error);
        if !r.detail.is_null() {
            extra.insert("detail".into(), r.detail);
        }
        let stored = row.is_none().then(|| self.stored_row()).flatten();
        self.said(
            &format!("refused_at:{}", r.step),
            row.or(stored.as_ref()),
            strategy,
            delivered,
            extra,
        );
        Failure::Said
    }

    /// Refuses with `pr_mismatch` when `--pr` names another repo than `repo`, the chosen pull
    /// request's.
    fn same_repo(&self, repo: &str) -> Result<(), Box<Refused>> {
        match self.opts.pr.filter(|p| !p.eq_ignore_ascii_case(repo)) {
            Some(given) => Err(Box::new(Refused::new(
                "settle",
                PR_MISMATCH,
                format!(
                    "--pr {given} isn't {repo}, where task {}'s pull request is",
                    self.id
                ),
            ))),
            None => Ok(()),
        }
    }

    /// Settles the drafted settlement at the delivered head with settle's own checks, and
    /// records it as `podio settle --pr` would unless this is a dry run or a check refused.
    fn settle(&self, row: &Value) -> Result<(), Box<Refused>> {
        if review::verdict_pending(row) {
            return Err(Box::new(Refused::new(
                "settle",
                review::NOT_FINAL,
                format!(
                    "task {}'s evaluator verdict isn't final yet (appeal deadline {}); accept it \
                     once it is",
                    self.id,
                    row["finality"]["appeal_deadline"]
                        .as_str()
                        .unwrap_or("unknown")
                ),
            )));
        }
        let (draft, _) = settlement_draft(self.id, row);
        let Some(head) = proof::delivered_head(row).filter(|_| draft.is_object()) else {
            return Err(Box::new(Refused::new(
                "collect",
                NOT_READY,
                format!(
                    "task {}'s review approves no submission whose pull request is known, so \
                     there is nothing to settle",
                    self.id
                ),
            )));
        };
        let repo = pr_repo(draft["pr"]["url"].as_str().unwrap_or_default()).ok_or_else(|| {
            Refused::new("collect", NOT_READY, "the chosen pull request has no repo")
        })?;
        self.same_repo(&repo)?;
        let mut draft = draft;
        draft["summary"] = json!(SUMMARY);
        draft["pr"]["head"] = json!(head);
        let failed = |e: String| Refused::new("settle", Value::Null, e);
        let s = Settlement::from_json(&draft.to_string())
            .map_err(|e| failed(format!("settle: invalid settlement: {e}")))?;
        let at = PullHead {
            repo,
            head: head.to_string(),
        };
        let settling = settle::check_at_head(
            self.ctx,
            &s,
            &at,
            self.opts.checkout,
            &HashMap::new(),
            self.opts.dry_run.then(|| row.clone()),
            &self.checks,
        )
        .map_err(|e| failed(e.0))?;
        let settled = &settling.settled;
        if settled.status != Status::Verified {
            let r = Refused::new(
                "settle",
                settled.record["reason_code"].clone(),
                settled.reason.clone().unwrap_or_default(),
            );
            if !self.opts.dry_run {
                // No settlement is written, so the event is the refusal's only trace.
                super::log_refused(
                    self.ctx,
                    self.id,
                    &json!({"verb": "settle", "reason": r.reason, "error": r.error, "paid": false}),
                );
            }
            return Err(Box::new(r));
        }
        if !self.opts.dry_run {
            settle::record(self.ctx, &s, &settling).map_err(|e| failed(e.0))?;
        }
        Ok(())
    }
}

/// OWNER/REPO of a GitHub pull request URL.
fn pr_repo(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://github.com/")?;
    rest.rsplit_once("/pull/").map(|(repo, _)| repo.to_string())
}

/// A row `podio settle` already verified by its review, bound to the review collect just read.
fn settled_already(row: &Value) -> bool {
    row["state"] == "verified"
        && row["rule"] == "review"
        && row["settlement"].as_str().is_some_and(|s| !s.is_empty())
}

pub(super) fn accept(id: &str, opts: &Opts<'_>, ctx: &Ctx) -> Result<(), Failure> {
    let a = Accept {
        ctx,
        id,
        opts,
        checks: Checks::default(),
        entries: std::cell::RefCell::new(None),
    };
    let (collected, held) = holding(|| collect_row(id, ctx, !opts.dry_run));
    let Collected { row, strategy, .. } =
        collected.map_err(|f| a.refused(Refused::said("collect", f, held), None, None, None))?;
    let delivered = proof::delivered_head(&row).map(str::to_string);
    let at = delivered.as_deref();
    if let Some(e) = &opts.expect {
        // Before settle, so a mismatch records no settlement and releases no held payout.
        a.checks
            .note("payout_expected", e.of_row(&row))
            .map_err(|r| {
                let mut refused = Refused::new("settle", r.reason, r.message);
                refused.detail = r.detail;
                // A payout the market or an earlier confirm made is reported, never denied.
                (refused.paid, refused.sent, refused.already) = moved(&row);
                a.refused(refused, Some(&row), Some(&strategy), at)
            })?;
    }
    let bound = confirm::Bound::of(&row, opts.expect);
    let mut stage = "collected";
    if settled_already(&row) && !opts.dry_run {
        let (draft, _) = settlement_draft(id, &row);
        if let Some(repo) = pr_repo(draft["pr"]["url"].as_str().unwrap_or_default()) {
            a.same_repo(&repo)
                .map_err(|r| a.refused(*r, Some(&row), Some(&strategy), at))?;
        }
        stage = "settled";
    } else {
        a.settle(&row)
            .map_err(|r| a.refused(*r, Some(&row), Some(&strategy), at))?;
        if !opts.dry_run {
            stage = "settled";
        }
    }
    if opts.dry_run {
        a.said(stage, Some(&row), Some(&strategy), at, Map::new());
        return Ok(());
    }
    let ranking_payout = &row["ranking"]["payout"];
    if review::is_ranked(&row)
        && ranking_payout["status"] == "pending"
        && !ranking_payout["paid"]["to"].is_string()
    {
        let (released, held) =
            holding(|| confirm::confirm_payout_noting(id, ctx, &a.checks, Some(&bound)));
        let stored = a.stored_row();
        let record = stored
            .as_ref()
            .map_or(Value::Null, |r| r["entries_payout"].clone());
        // `sending` is written before the market call, so it can't say whether the market took it.
        let sent = match (&released, record["state"].as_str()) {
            (_, Some("sending")) => Value::Null,
            (Ok(()), _) => held.as_ref().map_or(Value::Null, |h| h["sent"].clone()),
            (Err(_), Some("sent")) => json!(true),
            (Err(_), _) => held.as_ref().map_or(json!(false), |h| h["sent"].clone()),
        };
        if sent != json!(false) {
            let mut e = record;
            if !e.is_object() {
                e = json!({});
            }
            e["sent"] = sent;
            *a.entries.borrow_mut() = Some(e);
        }
        if let Err(f) = released {
            let mut r = Refused::said("confirm_payout", f, held);
            r.sent = Some(false);
            return Err(a.refused(r, stored.as_ref(), Some(&strategy), None));
        }
    }
    let (confirmed, held) =
        holding(|| confirm::confirm_noting(id, true, ctx, &a.checks, Some(&bound)));
    let row = a.stored_row();
    if let Err(f) = confirmed {
        let mut r = Refused::said("confirm", f, held);
        // A failure after the send prints no line, so the stored payout state tells: `sending` is
        // written before the market call, so it can't say whether the market took it.
        let state = row
            .as_ref()
            .map(|r| r["payout"]["state"].clone())
            .unwrap_or_default();
        match state.as_str() {
            Some("unverified" | "verified") => r.sent = Some(true),
            Some("sending") => r.sent = None,
            _ => {}
        }
        return Err(a.refused(r, row.as_ref(), Some(&strategy), None));
    }
    let held = held.unwrap_or(Value::Null);
    let mut extra = Map::new();
    extra.insert("paid".into(), json!(held["paid"] == true));
    extra.insert("sent".into(), json!(held["sent"] == true));
    if held["already"] == true {
        extra.insert("already".into(), json!(true));
    }
    let stage = if held["paid"] == true { "paid" } else { stage };
    a.said(stage, row.as_ref(), Some(&strategy), None, extra);
    Ok(())
}
