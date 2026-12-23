//! Trust floors and the `review` trust rule (RFC-4 section 4, RFC-6 section 4): who may review an
//! outsourced task of a class, and whether the review recorded for it lets its work count.

use std::collections::BTreeMap;

use podio_contracts::settlement::Review as Cited;
use podio_receipts::settle::Check;
use serde_json::{json, Map, Value};

use super::adapter::Refusal as Reread;
use super::proof::Checks;
use super::strategy::{self, Strategy};
use crate::settings::{self, RATING_MAX};

/// The reason code for a reviewer the class doesn't allow or whose record is under its floor.
pub(crate) const REVIEWER_BELOW_FLOOR: &str = "reviewer_below_floor";
/// The reason code for a reviewer record the market couldn't be asked for; retryable.
pub(crate) const FLOOR_UNKNOWN: &str = "floor_unknown";
/// The reason code for a collect whose market reads kept failing to reach the market; retryable.
pub(crate) const MARKET_UNREACHABLE: &str = "market_unreachable";
/// The reason code for an evaluator verdict given by a wallet the strategy doesn't name.
pub(crate) const EVALUATOR_NOT_NAMED: &str = "evaluator_not_named";
/// The reason code for a settled head that isn't the one the review chose.
pub(crate) const HEAD_MOVED: &str = "head_moved";
/// The reason code for a ranked run whose `build` isn't the rank-1 entrant's.
pub(crate) const WINNER_NOT_HIRED: &str = "winner_not_hired";
/// The reason code for a ranking panel whose agreement is under its quorum.
pub(crate) const RANK_NO_QUORUM: &str = "no_quorum";
/// The reason code for a ranking that names no winner yet.
pub(crate) const NOT_RANKED: &str = "not_ranked";

/// The least track record a reviewer needs: completed jobs and a rating out of 5.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Floor {
    pub min_completed_jobs: u64,
    pub min_rating: f64,
}

/// The least track record a worker needs to take a task; an unset field sets none.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct WorkerFloor {
    pub min_completed_jobs: Option<u64>,
    pub min_rating: Option<f64>,
}

/// `rating` as Task Market takes a minimum: 1 to 5 with one decimal, rounded up so the market's
/// floor is never under podio's; None for no floor.
fn market_rating(rating: f64) -> Option<f64> {
    if rating <= 0.0 {
        return None;
    }
    let tenths = rating * 10.0;
    let up = if (tenths - tenths.round()).abs() < 1e-9 {
        tenths.round()
    } else {
        tenths.ceil()
    };
    Some((up / 10.0).clamp(1.0, RATING_MAX))
}

/// Task Market's `{minCompletedJobs, minRating}`, or None when neither is set.
fn market_floor(jobs: Option<u64>, rating: Option<f64>) -> Option<Value> {
    let mut o = Map::new();
    if let Some(n) = jobs.filter(|&n| n > 0) {
        o.insert("minCompletedJobs".into(), json!(n));
    }
    if let Some(r) = rating.and_then(market_rating) {
        o.insert("minRating".into(), json!(r));
    }
    (!o.is_empty()).then_some(Value::Object(o))
}

impl WorkerFloor {
    /// The task's `trackRecord` on Task Market.
    pub(crate) fn track_record(self) -> Option<Value> {
        market_floor(self.min_completed_jobs, self.min_rating)
    }

    pub(crate) fn to_value(self) -> Value {
        json!({"min_completed_jobs": self.min_completed_jobs, "min_rating": self.min_rating})
    }
}

/// A reviewer's record as the provider reported it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReviewerTrust {
    pub completed_jobs: u64,
    /// Out of 5; None when nobody has rated the reviewer yet.
    pub rating: Option<f64>,
    /// Where the record was read, such as `taskmarket agents get`.
    pub source: String,
}

/// Why a review doesn't count, with the outsourced strategy's reason code (RFC-6 section 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub reason: &'static str,
    pub message: String,
}

impl Refusal {
    fn below(message: String) -> Self {
        Refusal {
            reason: REVIEWER_BELOW_FLOOR,
            message,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewerKind {
    Any,
    Named,
    Panel,
}

impl ReviewerKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            ReviewerKind::Any => "any",
            ReviewerKind::Named => "named",
            ReviewerKind::Panel => "panel",
        }
    }
}

/// A class's settings under `strategies.<name>.trust.classes.<class>`; an unset floor field
/// takes the strategy's.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ClassTrust {
    pub reviewer: ReviewerKind,
    pub reviewers: Vec<String>,
    pub quorum: Option<u64>,
    pub min_completed_jobs: Option<u64>,
    pub min_rating: Option<f64>,
    pub worker: WorkerFloor,
}

/// A strategy's `trust` settings: its reviewer and worker floors and each configured class.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Trust {
    pub floor: Floor,
    pub worker: WorkerFloor,
    pub classes: BTreeMap<String, ClassTrust>,
}

impl Default for Trust {
    fn default() -> Self {
        Trust {
            floor: Floor {
                min_completed_jobs: default_u64("trust.floor.min_completed_jobs"),
                min_rating: default_f64("trust.floor.min_rating"),
            },
            worker: WorkerFloor::default(),
            classes: BTreeMap::new(),
        }
    }
}

/// Who may review a task of one class, the floor they must meet, and the worker's floor.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Policy {
    pub class: String,
    pub reviewer: ReviewerKind,
    pub reviewers: Vec<String>,
    pub quorum: Option<u64>,
    pub floor: Floor,
    pub worker_floor: WorkerFloor,
}

fn default_u64(field: &str) -> u64 {
    settings::default_value(&format!("strategies.<name>.{field}"))
        .as_u64()
        .expect("a registered integer default")
}

fn default_f64(field: &str) -> f64 {
    settings::default_value(&format!("strategies.<name>.{field}"))
        .as_f64()
        .expect("a registered rating default")
}

/// The floor a reviewer of a `class` task under `strategy` must meet.
pub(crate) fn floor_for(strategy: &Strategy, class: &str) -> Floor {
    policy_for(strategy, class).floor
}

/// Who may review a `class` task under `strategy`: the class's settings over the strategy's.
pub(crate) fn policy_for(strategy: &Strategy, class: &str) -> Policy {
    let base = strategy.floors.floor;
    let worker = strategy.floors.worker;
    match strategy.floors.classes.get(class) {
        None => Policy {
            class: class.to_string(),
            reviewer: ReviewerKind::Any,
            reviewers: Vec::new(),
            quorum: None,
            floor: base,
            worker_floor: worker,
        },
        Some(c) => Policy {
            class: class.to_string(),
            reviewer: c.reviewer,
            reviewers: c.reviewers.clone(),
            quorum: c.quorum,
            floor: Floor {
                min_completed_jobs: c.min_completed_jobs.unwrap_or(base.min_completed_jobs),
                min_rating: c.min_rating.unwrap_or(base.min_rating),
            },
            worker_floor: WorkerFloor {
                min_completed_jobs: c.worker.min_completed_jobs.or(worker.min_completed_jobs),
                min_rating: c.worker.min_rating.or(worker.min_rating),
            },
        },
    }
}

impl Floor {
    /// Ok when `trust` meets every field of the floor; otherwise `reviewer_below_floor`.
    pub(crate) fn admits(&self, trust: &ReviewerTrust) -> Result<(), Refusal> {
        let mut short = Vec::new();
        if trust.completed_jobs < self.min_completed_jobs {
            short.push(format!(
                "{} completed jobs, under {}",
                trust.completed_jobs, self.min_completed_jobs
            ));
        }
        match trust.rating {
            Some(r) if r >= self.min_rating => {}
            Some(r) => short.push(format!(
                "a rating of {r} out of {RATING_MAX}, under {}",
                self.min_rating
            )),
            None if self.min_rating > 0.0 => {
                short.push(format!("no rating, under {}", self.min_rating));
            }
            None => {}
        }
        if short.is_empty() {
            return Ok(());
        }
        Err(Refusal::below(format!(
            "the reviewer has {} (record from {})",
            short.join(" and "),
            trust.source
        )))
    }

    pub(crate) fn to_value(self) -> Value {
        json!({"min_completed_jobs": self.min_completed_jobs, "min_rating": self.min_rating})
    }

    /// The eligible reviewer's `requireTrackRecord` on Task Market.
    pub(crate) fn track_record(self) -> Option<Value> {
        market_floor(Some(self.min_completed_jobs), Some(self.min_rating))
    }
}

impl ReviewerTrust {
    /// The error of a record the market couldn't be reached for: `{"unread": <error>}`.
    pub(crate) fn unread(v: &Value) -> Option<&str> {
        v.get("unread").and_then(Value::as_str)
    }

    /// A record in the adapter protocol's shape: `{completed_jobs, rating, source}`.
    pub(crate) fn from_value(v: &Value) -> Result<Self, String> {
        let o = v
            .as_object()
            .ok_or("reviewer_trust is {completed_jobs, rating, source}")?;
        let completed_jobs = o
            .get("completed_jobs")
            .and_then(Value::as_u64)
            .ok_or("reviewer_trust.completed_jobs is a whole number")?;
        let rating = match o.get("rating") {
            None | Some(Value::Null) => None,
            Some(r) => Some(
                r.as_f64()
                    .filter(|r| (0.0..=RATING_MAX).contains(r))
                    .ok_or(format!(
                        "reviewer_trust.rating is null or from 0 to {RATING_MAX}"
                    ))?,
            ),
        };
        let source = o
            .get("source")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("reviewer_trust.source names where the record was read")?
            .to_string();
        Ok(ReviewerTrust {
            completed_jobs,
            rating,
            source,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        json!({"completed_jobs": self.completed_jobs, "rating": self.rating, "source": self.source})
    }
}

impl Policy {
    /// Ok when the class lets `reviewer`, alone, review its work.
    pub(crate) fn allows(&self, reviewer: &str) -> Result<(), Refusal> {
        let listed = self
            .reviewers
            .iter()
            .any(|r| r.eq_ignore_ascii_case(reviewer));
        match self.reviewer {
            ReviewerKind::Any => Ok(()),
            _ if !listed => Err(Refusal::below(format!(
                "class {} takes only its {} reviewers ({}), not {reviewer}",
                self.class,
                self.reviewer.label(),
                self.reviewers.join(", ")
            ))),
            ReviewerKind::Named => Ok(()),
            ReviewerKind::Panel => {
                let need = self.quorum_needed();
                if need <= 1 {
                    Ok(())
                } else {
                    Err(Refusal::below(format!(
                        "class {} needs {need} of its panel to agree, and one review isn't a quorum",
                        self.class
                    )))
                }
            }
        }
    }

    /// How many of a panel's reviewers must agree: `quorum`, or all of them when unset.
    pub(crate) fn quorum_needed(&self) -> u64 {
        self.quorum.unwrap_or(self.reviewers.len() as u64)
    }

    /// Ok when the class is a panel and each of `members` is one of its reviewers.
    pub(crate) fn panel_named(&self, members: &[&str]) -> Result<(), Refusal> {
        if self.reviewer != ReviewerKind::Panel {
            return Err(Refusal::below(format!(
                "class {} takes {} reviewers, not a panel",
                self.class,
                self.reviewer.label()
            )));
        }
        for m in members {
            if !self.reviewers.iter().any(|r| r.eq_ignore_ascii_case(m)) {
                return Err(Refusal::below(format!(
                    "{m} isn't on class {}'s panel ({})",
                    self.class,
                    self.reviewers.join(", ")
                )));
            }
        }
        Ok(())
    }

    /// Ok when `members`, counted once each, reach the class's quorum.
    pub(crate) fn quorum_met(&self, members: &[&str]) -> Result<(), Refusal> {
        let mut seen: Vec<String> = Vec::new();
        for m in members {
            let m = m.to_ascii_lowercase();
            if !seen.contains(&m) {
                seen.push(m);
            }
        }
        let need = self.quorum_needed();
        if (seen.len() as u64) < need {
            return Err(Refusal::below(format!(
                "{} of class {}'s panel agree, under its quorum of {need}",
                seen.len(),
                self.class
            )));
        }
        Ok(())
    }

    pub(crate) fn to_value(&self) -> Value {
        json!({
            "class": self.class, "reviewer": self.reviewer.label(), "reviewers": self.reviewers,
            "quorum": self.quorum, "floor": self.floor.to_value(),
        })
    }

    /// What `dispatch` sends a `review` strategy: the policy, the worker's floor, and both
    /// floors in Task Market's shape (`trackRecord`, `requireTrackRecord`), null when unset.
    pub(crate) fn dispatched(&self) -> Value {
        let mut v = self.to_value();
        v["worker_floor"] = self.worker_floor.to_value();
        v["track_record"] = self.worker_floor.track_record().unwrap_or(Value::Null);
        v["require_track_record"] = self.floor.track_record().unwrap_or(Value::Null);
        v
    }
}

/// The strategy `name`'s `trust` settings, validated.
pub(super) fn trust(meta: &Map<String, Value>, name: &str) -> Result<Trust, String> {
    let read = |field: &str| strategy::value(meta, name, field);
    let base = Floor {
        min_completed_jobs: read("trust.floor.min_completed_jobs")?
            .as_u64()
            .unwrap_or_else(|| default_u64("trust.floor.min_completed_jobs")),
        min_rating: read("trust.floor.min_rating")?
            .as_f64()
            .unwrap_or_else(|| default_f64("trust.floor.min_rating")),
    };
    let worker = WorkerFloor {
        min_completed_jobs: read("trust.worker_floor.min_completed_jobs")?.as_u64(),
        min_rating: read("trust.worker_floor.min_rating")?.as_f64(),
    };
    let configured = meta
        .get("strategies")
        .and_then(|s| s.get(name))
        .and_then(|s| s.get("trust"))
        .and_then(|t| t.get("classes"))
        .and_then(Value::as_object);
    let mut classes = BTreeMap::new();
    for class in configured.into_iter().flat_map(Map::keys) {
        let at = |field: &str| read(&format!("trust.classes.{class}.{field}"));
        let reviewer = match at("reviewer")?.as_str() {
            Some("named") => ReviewerKind::Named,
            Some("panel") => ReviewerKind::Panel,
            _ => ReviewerKind::Any,
        };
        let reviewers: Vec<String> = at("reviewers")?
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str().map(str::to_string))
            .collect();
        let quorum = at("quorum")?.as_u64();
        let key = format!("strategies.{name}.trust.classes.{class}");
        if reviewer != ReviewerKind::Any && reviewers.is_empty() {
            return Err(format!(
                "{key}: a {} class needs {key}.reviewers",
                reviewer.label()
            ));
        }
        if let Some(q) = quorum {
            if reviewer != ReviewerKind::Panel {
                return Err(format!("{key}.quorum is for a panel class"));
            }
            if q > reviewers.len() as u64 {
                return Err(format!(
                    "{key}.quorum is {q}, more than its {} reviewers",
                    reviewers.len()
                ));
            }
        }
        classes.insert(
            class.clone(),
            ClassTrust {
                reviewer,
                reviewers,
                quorum,
                min_completed_jobs: at("floor.min_completed_jobs")?.as_u64(),
                min_rating: at("floor.min_rating")?.as_f64(),
                worker: WorkerFloor {
                    min_completed_jobs: at("worker_floor.min_completed_jobs")?.as_u64(),
                    min_rating: at("worker_floor.min_rating")?.as_f64(),
                },
            },
        );
    }
    Ok(Trust {
        floor: base,
        worker,
        classes,
    })
}

/// The review a provider's `collect` reported, if it is well formed: `{reviewer, verdict,
/// submission}`, verdict `approve`, `reject` or `partial`, submission the chosen one or null.
pub(crate) fn review_shape(v: &Value) -> Result<(), String> {
    let o = v
        .as_object()
        .ok_or("review must be null or {reviewer, verdict, submission}")?;
    if o.get("reviewer")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err("review.reviewer names who reviewed".into());
    }
    if !o
        .get("verdict")
        .and_then(Value::as_str)
        .is_some_and(|v| ["approve", "reject", "partial"].contains(&v))
    {
        return Err("review.verdict is approve, reject or partial".into());
    }
    match o.get("submission") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) if !s.is_empty() => Ok(()),
        Some(_) => Err("review.submission is the chosen submission's id, or null".into()),
    }
}

/// A panel review a provider's `collect` reported, if it is well formed: `members`, each naming
/// its `reviewer`, and `agreement` null or `{members, verdict, submission, winners}`.
pub(crate) fn panel_shape(v: &Value) -> Result<(), String> {
    let members = v["members"]
        .as_array()
        .ok_or("panel.members lists each member's review")?;
    if members
        .iter()
        .any(|m| m["reviewer"].as_str().is_none_or(str::is_empty))
    {
        return Err("each panel member names its reviewer".into());
    }
    let a = &v["agreement"];
    if a.is_null() {
        return Ok(());
    }
    if !a["members"]
        .as_array()
        .is_some_and(|m| !m.is_empty() && m.iter().all(Value::is_string))
    {
        return Err("panel.agreement.members names the members who agreed".into());
    }
    let winners_ok = a["winners"].as_array().is_some_and(|w| {
        w.iter().all(|x| {
            x["submission"].as_str().is_some_and(|s| !s.is_empty()) && x["share"].as_u64().is_some()
        })
    });
    if !winners_ok {
        return Err(
            "panel.agreement.winners lists each winner's submission and share, or is empty".into(),
        );
    }
    review_shape(
        &json!({"reviewer": "panel", "verdict": a["verdict"], "submission": a["submission"]}),
    )
    .map_err(|e| format!("panel.agreement: {e}"))
}

/// `v` with every non-integer number as its decimal text: a settlement record's id hashes
/// integers only, and ratings aren't whole.
fn hashable(v: Value) -> Value {
    match v {
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap_or_default();
            if f.fract() == 0.0 && f.abs() < 2f64.powi(53) {
                json!(f as i64)
            } else {
                json!(f.to_string())
            }
        }
        Value::Array(a) => Value::Array(a.into_iter().map(hashable).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, x)| (k, hashable(x))).collect()),
        v => v,
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

type Problems = Vec<(String, Option<&'static str>)>;

/// What every review settlement checks of the recorded review: it is this attempt's, it
/// approves, it chose the cited submission, and that submission pins `repo@head`. Returns the
/// chosen candidate.
fn chose(
    row: &Value,
    r: &Value,
    cited_submission: &str,
    repo: &str,
    head: &str,
    happened: &mut Problems,
) -> Value {
    let handle = text(row, "handle");
    if text(r, "handle") != handle {
        happened.push((
            format!(
                "the recorded review is for {}, not this attempt's {handle}",
                text(r, "handle")
            ),
            None,
        ));
    }
    if text(r, "verdict") != "approve" {
        happened.push((
            format!(
                "the review's verdict is {}, not approve",
                text(r, "verdict")
            ),
            None,
        ));
    }
    let submission = text(r, "submission");
    if submission.is_empty() {
        happened.push(("the review chose no submission".into(), None));
    } else if cited_submission != submission {
        happened.push((
            format!(
                "the settlement cites submission {cited_submission}, and the review chose {submission}"
            ),
            None,
        ));
    }
    let mut chosen = Value::Null;
    match row["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| !submission.is_empty() && text(x, "submission") == submission)
    {
        None if !submission.is_empty() => happened.push((
            format!("the chosen submission {submission} pins no pull request"),
            None,
        )),
        None => {}
        Some(x) => {
            chosen = x.clone();
            if !text(x, "repo").eq_ignore_ascii_case(repo) || text(x, "head") != head {
                happened.push((
                    format!(
                        "the review chose {}@{}, not {repo}@{head}",
                        text(x, "repo"),
                        text(x, "head")
                    ),
                    Some(HEAD_MOVED),
                ));
            }
        }
    }
    chosen
}

/// [`chose`], noting `review_cited` for the citation problems found since the rule's (the first
/// `rules` of `happened`) and `review_approves_head` for its own.
fn chose_noted(
    row: &Value,
    r: &Value,
    cited_submission: &str,
    (repo, head): (&str, &str),
    (happened, rules): (&mut Problems, usize),
    checks: &Checks,
) -> Value {
    checks.mark("review_cited", happened.len() == rules);
    let before = happened.len();
    let chosen = chose(row, r, cited_submission, repo, head, happened);
    checks.mark("review_approves_head", happened.len() == before);
    chosen
}

fn rule_problems(row: &Value) -> Problems {
    let rule = text(row, "rule");
    if rule == "review" {
        return Vec::new();
    }
    vec![(
        format!(
            "task {} settles by {rule}, not by a review",
            text(row, "id")
        ),
        None,
    )]
}

fn check_of(step: &str, happened: Problems, evidence: Value) -> Check {
    Check {
        step: step.into(),
        reason_code: happened.first().and_then(|(_, c)| c.map(str::to_string)),
        problems: happened.into_iter().map(|(p, _)| p).collect(),
        evidence: hashable(evidence),
    }
}

/// The members of a recorded panel review whose agreement counted.
pub(crate) fn panel_members(review: &Value) -> Vec<&str> {
    review["panel"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// RFC-4 section 4 checks 1 and 2 for a settlement of the task in `row` at `repo@head`: the
/// review happened and chose this work, and its reviewer meets the class's floor. A panel's
/// review re-reads its members' records with `reread`.
pub(crate) fn settle_checks(
    row: &Value,
    cited: Option<&Cited>,
    repo: &str,
    head: &str,
    meta: &Map<String, Value>,
    reread: &dyn Fn() -> Result<Value, Reread>,
    checks: &Checks,
) -> Vec<Check> {
    let mut all = review_steps(row, cited, repo, head, meta, reread, checks);
    if is_ranked(row) {
        all.push(ranking_check(row, meta, checks));
    }
    if row["finality"].is_object() {
        all.extend(evaluator_check(row, meta, checks));
        all.push(finality_check(row, checks));
    }
    for c in &all {
        checks.fail_unnamed(&c.step, !c.problems.is_empty());
    }
    all
}

fn review_steps(
    row: &Value,
    cited: Option<&Cited>,
    repo: &str,
    head: &str,
    meta: &Map<String, Value>,
    reread: &dyn Fn() -> Result<Value, Reread>,
    checks: &Checks,
) -> Vec<Check> {
    let id = text(row, "id");
    let recorded = row.get("review").filter(|r| r.is_object());
    if recorded.is_some_and(|r| r["panel"].is_array()) || cited.is_some_and(|c| c.panel.is_some()) {
        return panel_checks(row, cited, recorded, (repo, head), meta, reread, checks);
    }
    let mut happened = rule_problems(row);
    let rules = happened.len();
    let mut chosen = Value::Null;
    match (cited, recorded) {
        (None, _) => happened.push((
            format!("the settlement cites no review, and task {id} settles by review"),
            None,
        )),
        (_, None) => happened.push((
            format!(
                "no review is recorded for task {id}; run `podio task collect {id}` once it is in"
            ),
            None,
        )),
        (Some(c), Some(r)) => {
            let cited_reviewer = c.reviewer.as_deref().unwrap_or_default();
            if !cited_reviewer.eq_ignore_ascii_case(text(r, "reviewer")) {
                happened.push((
                    format!(
                        "the settlement cites reviewer {cited_reviewer}, and the review recorded is {}'s",
                        text(r, "reviewer")
                    ),
                    None,
                ));
            }
            chosen = chose_noted(
                row,
                r,
                &c.submission,
                (repo, head),
                (&mut happened, rules),
                checks,
            );
        }
    }
    if chosen.is_null() && checks.get("review_approves_head").is_none() {
        checks.mark("review_cited", false);
    }
    let review = check_of(
        "review",
        happened,
        json!({"handle": row.get("handle"), "review": recorded, "chosen": chosen}),
    );
    vec![review, floor_check(row, recorded, meta, checks)]
}

/// Checks 1 and 2 for a panel's review: at least the quorum of the class's panel, none of whom
/// entered the work, recommended the cited submission with the whole reward, each meeting the
/// floor on its record re-read now.
fn panel_checks(
    row: &Value,
    cited: Option<&Cited>,
    recorded: Option<&Value>,
    at: (&str, &str),
    meta: &Map<String, Value>,
    reread: &dyn Fn() -> Result<Value, Reread>,
    checks: &Checks,
) -> Vec<Check> {
    let id = text(row, "id");
    let mut happened = rule_problems(row);
    let rules = happened.len();
    let mut chosen = Value::Null;
    let members: Vec<&str> = recorded.map(panel_members).unwrap_or_default();
    match (cited, recorded) {
        (None, _) => happened.push((
            format!("the settlement cites no review, and task {id} settles by review"),
            None,
        )),
        (_, None) => happened.push((
            format!(
                "no panel review is recorded for task {id}; run `podio task collect {id}` once \
                 the panel has agreed"
            ),
            None,
        )),
        (Some(c), Some(r)) => {
            match (&c.panel, r["panel"].is_array()) {
                (None, _) => happened.push((
                    format!(
                        "the settlement cites reviewer {}, and the review recorded is a panel's; cite it as \"review\": {{\"panel\": [the members who agreed], \"submission\": ...}}",
                        c.reviewer.as_deref().unwrap_or_default()
                    ),
                    None,
                )),
                (Some(_), false) => happened.push((
                    format!(
                        "the settlement cites a panel, and the review recorded is {reviewer}'s alone; cite it as \"review\": {{\"reviewer\": \"{reviewer}\", \"submission\": ...}}",
                        reviewer = text(r, "reviewer")
                    ),
                    None,
                )),
                (Some(panel), true) => {
                    let norm = |v: &[&str]| {
                        let mut v: Vec<String> = v.iter().map(|m| m.to_ascii_lowercase()).collect();
                        v.sort();
                        v.dedup();
                        v
                    };
                    let cited_members: Vec<&str> = panel.iter().map(String::as_str).collect();
                    if norm(&cited_members) != norm(&members) {
                        happened.push((
                            format!(
                                "the settlement cites panel {}, and the members who agreed are {}",
                                panel.join(", "),
                                members.join(", ")
                            ),
                            None,
                        ));
                    }
                }
            }
            chosen = chose_noted(row, r, &c.submission, at, (&mut happened, rules), checks);
        }
    }
    if chosen.is_null() && checks.get("review_approves_head").is_none() {
        checks.mark("review_cited", false);
    }
    let review = check_of(
        "review",
        happened,
        json!({"handle": row.get("handle"), "review": recorded, "panel": row.get("panel"),
               "chosen": chosen}),
    );
    vec![
        review,
        panel_floor_check(row, &members, meta, reread, checks),
    ]
}

fn member_of<'a>(panel: &'a Value, who: &str) -> Option<&'a Value> {
    panel["members"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| text(x, "reviewer").eq_ignore_ascii_case(who))
}

/// The panel's agreement read now is the one recorded: the same members, verdict, submission
/// and winners.
fn still_agrees(recorded: &Value, now: &Value) -> Result<(), (String, Option<&'static str>)> {
    let members = |v: &Value| {
        let mut m: Vec<String> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_ascii_lowercase)
            .collect();
        m.sort();
        m
    };
    let winners = |v: &Value| {
        let mut w: Vec<(String, String, u64)> = v
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| {
                (
                    text(x, "submission").to_string(),
                    text(x, "worker").to_ascii_lowercase(),
                    x["share"].as_u64().unwrap_or(0),
                )
            })
            .collect();
        w.sort();
        w
    };
    let same = now.is_object()
        && members(&recorded["panel"]) == members(&now["members"])
        && recorded["verdict"] == now["verdict"]
        && recorded["submission"] == now["submission"]
        && winners(&recorded["winners"]) == winners(&now["winners"]);
    if same {
        return Ok(());
    }
    Err((
        format!("the panel's agreement read now ({now}) isn't the one recorded; collect it again"),
        None,
    ))
}

fn panel_floor_check(
    row: &Value,
    members: &[&str],
    meta: &Map<String, Value>,
    reread: &dyn Fn() -> Result<Value, Reread>,
    checks: &Checks,
) -> Check {
    let class = text(row, "class");
    let mut evidence = json!({"class": row.get("class"), "members": []});
    let problem = (|| -> Result<(), (String, Option<&'static str>)> {
        if class.is_empty() {
            return Err((
                format!(
                    "task {}'s class isn't recorded; dispatch it again",
                    text(row, "id")
                ),
                None,
            ));
        }
        let strategy = strategy::for_row(row, meta).map_err(|e| (e, None))?;
        let policy = policy_for(&strategy, class);
        evidence["policy"] = policy.to_value();
        if members.is_empty() {
            return Err(("no panel agreement to check against the floor".into(), None));
        }
        let refused = |r: Refusal| (r.message, Some(r.reason));
        checks
            .note("reviewer_named", policy.panel_named(members))
            .map_err(refused)?;
        checks
            .note("quorum_met", policy.quorum_met(members))
            .map_err(refused)?;
        let fresh = reread().map_err(|e| {
            checks.mark("floor_cleared", false);
            if super::taskmarket::transient(&e) {
                (
                    format!(
                        "the floor couldn't be checked: the panel's records couldn't be re-read: {}",
                        e.message
                    ),
                    Some(FLOOR_UNKNOWN),
                )
            } else {
                (
                    format!(
                        "the panel's records couldn't be re-read, so they aren't shown to meet \
                         the floor: {}",
                        e.message
                    ),
                    Some(REVIEWER_BELOW_FLOOR),
                )
            }
        })?;
        checks.note(
            "panel_agrees",
            still_agrees(&row["review"], &fresh["agreement"]),
        )?;
        let mut seen = Vec::new();
        let mut below = None;
        let mut unknown = None;
        for m in members {
            let was = member_of(&row["panel"], m).cloned().unwrap_or(Value::Null);
            let now = member_of(&fresh, m).cloned().unwrap_or(Value::Null);
            seen.push(json!({"reviewer": m, "recorded": was, "reread": now["trust"]}));
            if below.is_some() {
                continue;
            }
            if was["entered"] == true || now["entered"] == true {
                below = Some((
                    format!("panel member {m} also entered the work it reviewed"),
                    Some(REVIEWER_BELOW_FLOOR),
                ));
                continue;
            }
            if let Some(e) = ReviewerTrust::unread(&now["trust"]) {
                unknown = unknown.or(Some((
                    format!(
                        "the floor couldn't be checked: panel member {m}'s record couldn't be \
                         read: {e}"
                    ),
                    Some(FLOOR_UNKNOWN),
                )));
                continue;
            }
            below = match ReviewerTrust::from_value(&now["trust"]) {
                Err(e) => Some((
                    format!("no usable record of panel member {m} was re-read: {e}"),
                    Some(REVIEWER_BELOW_FLOOR),
                )),
                Ok(t) => policy.floor.admits(&t).err().map(|r| {
                    (
                        format!(
                            "panel member {m}: {}; class {class}'s floor is {} completed jobs \
                             and a rating of {}",
                            r.message, policy.floor.min_completed_jobs, policy.floor.min_rating
                        ),
                        Some(r.reason),
                    )
                }),
            };
        }
        evidence["members"] = json!(seen);
        checks.note("floor_cleared", below.or(unknown).map_or(Ok(()), Err))
    })();
    check_of(
        "reviewer_floor",
        problem.err().into_iter().collect(),
        evidence,
    )
}

fn floor_check(
    row: &Value,
    recorded: Option<&Value>,
    meta: &Map<String, Value>,
    checks: &Checks,
) -> Check {
    let class = text(row, "class");
    let trust_seen = row.get("reviewer_trust").cloned().unwrap_or(Value::Null);
    let mut evidence = json!({"class": row.get("class"), "reviewer_trust": trust_seen});
    let problem = (|| -> Result<(), (String, Option<&'static str>)> {
        if class.is_empty() {
            return Err((
                format!(
                    "task {}'s class isn't recorded; dispatch it again",
                    text(row, "id")
                ),
                None,
            ));
        }
        let strategy = strategy::for_row(row, meta).map_err(|e| (e, None))?;
        let policy = policy_for(&strategy, class);
        evidence["policy"] = policy.to_value();
        let Some(review) = recorded else {
            return Err(("no review to check against the floor".into(), None));
        };
        let reviewer = text(review, "reviewer");
        let refused = |r: Refusal| (r.message, Some(r.reason));
        checks
            .note("reviewer_named", policy.allows(reviewer))
            .map_err(refused)?;
        let floor = || -> Result<(), (String, Option<&'static str>)> {
            if trust_seen.is_null() {
                return Err((
                format!("no record of reviewer {reviewer} was read, so it isn't shown to meet the floor"),
                Some(REVIEWER_BELOW_FLOOR),
            ));
            }
            if !text(&trust_seen, "reviewer").eq_ignore_ascii_case(reviewer) {
                return Err((
                    format!(
                        "the reviewer record read is {}'s, not {reviewer}'s",
                        text(&trust_seen, "reviewer")
                    ),
                    Some(REVIEWER_BELOW_FLOOR),
                ));
            }
            if let Some(e) = ReviewerTrust::unread(&trust_seen) {
                return Err((
                    format!(
                        "the floor couldn't be checked: reviewer {reviewer}'s record couldn't be \
                         read: {e}"
                    ),
                    Some(FLOOR_UNKNOWN),
                ));
            }
            let trust = ReviewerTrust::from_value(&trust_seen).map_err(|e| (e, None))?;
            floor_for(&strategy, class).admits(&trust).map_err(|r| {
                (
                    format!(
                        "{}; class {class}'s floor is {} completed jobs and a rating of {}",
                        r.message, policy.floor.min_completed_jobs, policy.floor.min_rating
                    ),
                    Some(r.reason),
                )
            })
        };
        checks.note("floor_cleared", floor())
    })();
    let (problems, reason_code) = match problem {
        Ok(()) => (Vec::new(), None),
        Err((p, c)) => (vec![p], c.map(str::to_string)),
    };
    Check {
        step: "reviewer_floor".into(),
        problems,
        evidence: hashable(evidence),
        reason_code,
    }
}

/// The reason code for an evaluator's verdict the market hasn't made final.
pub(crate) const NOT_FINAL: &str = "not_final";

/// Whether `row`'s evaluator verdict is recorded and not yet final.
pub(crate) fn verdict_pending(row: &Value) -> bool {
    row["finality"].is_object() && row["finality"]["final"] != true
}

/// An evaluator's verdict is final: the market finalized it and its appeal deadline passed
/// (`verdict_final`).
pub(crate) fn verdict_final(row: &Value, checks: &Checks) -> Result<(), Refusal> {
    let f = &row["finality"];
    let held = if f["final"] == true {
        Ok(())
    } else {
        Err(Refusal {
            reason: NOT_FINAL,
            message: format!(
                "the evaluator's verdict isn't final ({}, appeal deadline {}); settle once it is",
                if f["finalized"] == true {
                    "finalized"
                } else {
                    "not finalized"
                },
                f["appeal_deadline"].as_str().unwrap_or("unknown")
            ),
        })
    };
    checks.note("verdict_final", held)
}

/// The evaluator wallet a strategy names on its network, as dispatch sends it.
pub(crate) fn named_evaluator(strategy: &Strategy) -> Option<&str> {
    match &strategy.provider {
        Some(strategy::Provider::TaskMarket(tm)) => tm.evaluator.as_deref(),
        _ => None,
    }
}

/// The evaluator who gave the verdict, `acted`, is the one the strategy names
/// (`evaluator_named`), compared case-insensitively.
pub(crate) fn evaluator_named(named: &str, acted: &str, checks: &Checks) -> Result<(), Refusal> {
    let held = if !acted.is_empty() && named.eq_ignore_ascii_case(acted) {
        Ok(())
    } else {
        Err(Refusal {
            reason: EVALUATOR_NOT_NAMED,
            message: format!(
                "the verdict is evaluator {}'s, and the strategy names evaluator {named}",
                if acted.is_empty() { "nobody" } else { acted }
            ),
        })
    };
    checks.note("evaluator_named", held)
}

/// The evaluator a task's strategy named, and where it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NamedEvaluator {
    pub wallet: Option<String>,
    /// `recorded` at dispatch, or `config` for a row dispatched before dispatch recorded it.
    pub source: &'static str,
}

/// The evaluator `row` was dispatched to: the row's `evaluator`, or for an older row without
/// one, the strategy's as configured now.
pub(crate) fn named_for_row(
    row: &Value,
    strategy: Result<&Strategy, &str>,
) -> Result<NamedEvaluator, String> {
    if let Some(v) = row.get("evaluator") {
        return Ok(NamedEvaluator {
            wallet: v.as_str().filter(|w| !w.is_empty()).map(str::to_string),
            source: "recorded",
        });
    }
    let strategy =
        strategy.map_err(|e| format!("the strategy's named evaluator couldn't be read: {e}"))?;
    Ok(NamedEvaluator {
        wallet: named_evaluator(strategy).map(str::to_string),
        source: "config",
    })
}

/// `evaluator_named` when the task names an evaluator; None when it explicitly names none.
fn evaluator_check(row: &Value, meta: &Map<String, Value>, checks: &Checks) -> Option<Check> {
    let strategy = strategy::for_row(row, meta);
    let acted = text(&row["review"], "reviewer");
    let (problem, named) = match named_for_row(row, strategy.as_ref().map_err(String::as_str)) {
        Err(e) => {
            checks.mark("evaluator_named", false);
            (Some((e, Some(EVALUATOR_NOT_NAMED))), None)
        }
        Ok(NamedEvaluator { wallet: None, .. }) => return None,
        Ok(n) => {
            let wallet = n.wallet.expect("matched above");
            let problem = evaluator_named(&wallet, acted, checks)
                .err()
                .map(|r| (r.message, Some(r.reason)));
            (problem, Some((wallet, n.source)))
        }
    };
    Some(check_of(
        "evaluator_named",
        problem.into_iter().collect(),
        json!({"named": named.as_ref().map(|n| &n.0), "source": named.map(|n| n.1),
               "acted": acted}),
    ))
}

fn finality_check(row: &Value, checks: &Checks) -> Check {
    let problem = verdict_final(row, checks).err();
    Check {
        step: "verdict_final".into(),
        reason_code: problem.as_ref().map(|r| r.reason.to_string()),
        problems: problem.into_iter().map(|r| r.message).collect(),
        evidence: hashable(row["finality"].clone()),
    }
}

/// Whether `row` was dispatched as a ranked run.
pub(crate) fn is_ranked(row: &Value) -> bool {
    row["review_loop"]["ranked"].is_object()
}

/// The worker of the submission the recorded review chose, if it names one.
pub(crate) fn chosen_worker(row: &Value) -> Option<&str> {
    let sub = text(&row["review"], "submission");
    row["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| !sub.is_empty() && text(c, "submission") == sub)
        .map(|c| text(c, "worker"))
        .filter(|w| !w.is_empty())
}

/// A ranked run's ranking holds under `policy`: the reviewer who ranked, or each panel member
/// whose agreement counted, is the class's and entered nothing (`rank_reviewer_named`); a panel's
/// agreement reaches its quorum (`rank_quorum_met`); each meets the floor on its record
/// (`rank_floor_cleared`); and the ranking names a winner. With `hired`, the `build` hire is the
/// rank-1 entrant's and accepted, and `built_by`, the worker of the approved build, is that
/// entrant too (`winner_hired`).
pub(crate) fn ranking_holds(
    ranking: &Value,
    policy: &Policy,
    hired: bool,
    built_by: Option<&str>,
    checks: &Checks,
) -> Result<(), Refusal> {
    let panel = policy.reviewer == ReviewerKind::Panel;
    let records: Vec<&Value> = if panel {
        let agreed: Vec<&str> = ranking["panel"]["agreement"]["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        ranking["panel"]["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| {
                agreed
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(text(m, "reviewer")))
            })
            .collect()
    } else {
        Some(&ranking["review"])
            .filter(|r| r.is_object())
            .into_iter()
            .collect()
    };
    let members: Vec<&str> = records.iter().map(|r| text(r, "reviewer")).collect();
    if !panel && records.is_empty() {
        checks.mark("rank_reviewer_named", false);
        return Err(Refusal {
            reason: NOT_RANKED,
            message: "no ranking review has been delivered yet".into(),
        });
    }
    let named = || -> Result<(), Refusal> {
        if panel {
            policy.panel_named(&members)?;
        } else {
            let [one] = members.as_slice() else {
                return Err(Refusal::below("no ranking review is recorded".into()));
            };
            if policy.reviewer != ReviewerKind::Named {
                return Err(Refusal::below(format!(
                    "class {} takes {} reviewers, and a ranked run's ranking is a nominated \
                     reviewer's or a panel's",
                    policy.class,
                    policy.reviewer.label()
                )));
            }
            policy.allows(one)?;
        }
        match records.iter().find(|r| r["entered"] == true) {
            Some(r) => Err(Refusal::below(format!(
                "ranking reviewer {} also entered the entries it ranked",
                text(r, "reviewer")
            ))),
            None => Ok(()),
        }
    };
    checks.note("rank_reviewer_named", named())?;
    if panel {
        let met = policy.quorum_met(&members).map_err(|r| Refusal {
            reason: RANK_NO_QUORUM,
            message: format!("the ranking: {}", r.message),
        });
        checks.note("rank_quorum_met", met)?;
    }
    let floor = || -> Result<(), Refusal> {
        let mut unknown = None;
        for r in &records {
            if let Some(e) = ReviewerTrust::unread(&r["trust"]) {
                unknown = unknown.or(Some(Refusal {
                    reason: FLOOR_UNKNOWN,
                    message: format!(
                        "the floor couldn't be checked: ranking reviewer {}'s record couldn't be \
                         read: {e}",
                        text(r, "reviewer")
                    ),
                }));
                continue;
            }
            let t = ReviewerTrust::from_value(&r["trust"]).map_err(|e| {
                Refusal::below(format!(
                    "no usable record of ranking reviewer {}: {e}",
                    text(r, "reviewer")
                ))
            })?;
            policy.floor.admits(&t)?;
        }
        unknown.map_or(Ok(()), Err)
    };
    let unknown = match checks.note("rank_floor_cleared", floor()) {
        Err(r) if r.reason == FLOOR_UNKNOWN => Some(r),
        other => {
            other?;
            None
        }
    };
    let unknown = || unknown.clone().map_or(Ok(()), Err);
    let winner = text(&ranking["winner"], "worker");
    if winner.is_empty() {
        checks.mark("winner_hired", false);
        return Err(Refusal {
            reason: NOT_RANKED,
            message: "the ranking names no winner yet: no ranking gives one live entry the full \
                      share with every entry ranked"
                .into(),
        });
    }
    if !hired {
        return unknown();
    }
    let hire = &ranking["hire"];
    let refused = |message: String| Refusal {
        reason: WINNER_NOT_HIRED,
        message,
    };
    let held = if !text(hire, "worker").eq_ignore_ascii_case(winner) {
        Err(refused(format!(
            "the build is hired to {}, not {winner}, the rank-1 entrant",
            if text(hire, "worker").is_empty() {
                "nobody yet"
            } else {
                text(hire, "worker")
            }
        )))
    } else if text(hire, "state") != "accepted" {
        Err(refused(format!(
            "rank-1 entrant {winner} hasn't accepted the build hire (it is {})",
            hire["state"].as_str().unwrap_or("missing")
        )))
    } else {
        match built_by {
            None => Err(refused(
                "no approved build names its worker yet, so it isn't shown to be the rank-1 \
                 entrant's"
                    .into(),
            )),
            Some(b) if !b.eq_ignore_ascii_case(winner) => Err(refused(format!(
                "the approved build is {b}'s, not {winner}'s, the rank-1 entrant's"
            ))),
            Some(_) => Ok(()),
        }
    };
    checks.note("winner_hired", held)?;
    unknown()
}

/// The ranking check settle and collect make on a ranked row.
fn ranking_check(row: &Value, meta: &Map<String, Value>, checks: &Checks) -> Check {
    let ranking = &row["ranking"];
    let problem = (|| -> Result<(), (String, Option<&'static str>)> {
        let strategy = strategy::for_row(row, meta).map_err(|e| (e, None))?;
        let policy = policy_for(&strategy, text(row, "class"));
        ranking_holds(ranking, &policy, true, chosen_worker(row), checks)
            .map_err(|r| (r.message, Some(r.reason)))
    })();
    check_of(
        "ranking",
        problem.err().into_iter().collect(),
        json!({"winner": ranking["winner"], "hire": ranking["hire"],
               "reviewer": ranking["review"]["reviewer"],
               "agreement": ranking["panel"]["agreement"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meta(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    fn trust(jobs: u64, rating: Option<f64>) -> ReviewerTrust {
        ReviewerTrust {
            completed_jobs: jobs,
            rating,
            source: "test".into(),
        }
    }

    #[test]
    fn the_default_floor_is_five_jobs_and_three_stars() {
        let s = strategy::resolve("outsourced", &Map::new(), strategy::On::Pinned("base")).unwrap();
        let floor = floor_for(&s, "standard");
        assert_eq!(
            floor,
            Floor {
                min_completed_jobs: 5,
                min_rating: 3.0
            }
        );
        assert_eq!(floor.admits(&trust(5, Some(3.0))), Ok(()));
        let r = floor.admits(&trust(4, Some(4.0))).unwrap_err();
        assert_eq!(r.reason, "reviewer_below_floor");
        assert!(r.message.contains("4 completed jobs, under 5"), "{r:?}");
        let r = floor.admits(&trust(9, None)).unwrap_err();
        assert!(r.message.contains("no rating"), "{r:?}");
        let r = floor.admits(&trust(1, Some(2.5))).unwrap_err();
        assert!(
            r.message
                .contains("1 completed jobs, under 5 and a rating of 2.5 out of 5, under 3"),
            "{r:?}"
        );
    }

    #[test]
    fn a_class_floor_overrides_the_strategys_field_by_field() {
        let m = meta(json!({"strategies": {"outsourced": {"trust": {
        "floor": {"min_completed_jobs": 10, "min_rating": 4},
        "classes": {
            "guarded": {"reviewer": "panel", "reviewers": ["0xa", "0xb", "0xc"], "quorum": 2,
                        "floor": {"min_completed_jobs": 25}},
            "routine": {"floor": {"min_completed_jobs": 1, "min_rating": 2.5}},
            "solo": {"reviewer": "named", "reviewers": ["0xA"]}
        }}}}}));
        let s = strategy::resolve("outsourced", &m, strategy::On::Pinned("base")).unwrap();
        assert_eq!(
            floor_for(&s, "standard"),
            Floor {
                min_completed_jobs: 10,
                min_rating: 4.0
            }
        );
        assert_eq!(
            floor_for(&s, "guarded"),
            Floor {
                min_completed_jobs: 25,
                min_rating: 4.0
            }
        );
        assert_eq!(
            floor_for(&s, "routine"),
            Floor {
                min_completed_jobs: 1,
                min_rating: 2.5
            }
        );
        let solo = policy_for(&s, "solo");
        assert_eq!(solo.allows("0xa"), Ok(()));
        assert_eq!(
            solo.allows("0xb").unwrap_err().reason,
            "reviewer_below_floor"
        );
        let guarded = policy_for(&s, "guarded");
        assert!(guarded
            .allows("0xa")
            .unwrap_err()
            .message
            .contains("needs 2 of its panel"));
        let admits = |p: &Policy, m: &[&str]| p.panel_named(m).and_then(|()| p.quorum_met(m));
        assert_eq!(admits(&guarded, &["0xa", "0xC"]), Ok(()));
        assert!(admits(&guarded, &["0xa", "0xA"])
            .unwrap_err()
            .message
            .contains("under its quorum of 2"));
        assert!(admits(&guarded, &["0xa", "0xd"])
            .unwrap_err()
            .message
            .contains("isn't on class guarded's panel"));
        assert!(admits(&solo, &["0xa"]).is_err());
        assert_eq!(policy_for(&s, "standard").allows("anyone"), Ok(()));
    }

    #[test]
    fn floors_map_onto_task_markets_track_record_never_looser() {
        assert_eq!(market_rating(0.0), None);
        assert_eq!(market_rating(0.5), Some(1.0), "the market's least is 1");
        assert_eq!(market_rating(3.0), Some(3.0));
        assert_eq!(market_rating(4.3), Some(4.3));
        assert_eq!(market_rating(4.25), Some(4.3), "one decimal, rounded up");
        assert_eq!(market_rating(4.21), Some(4.3));
        assert_eq!(market_rating(5.0), Some(5.0));
        assert_eq!(WorkerFloor::default().track_record(), None);
        assert_eq!(
            WorkerFloor {
                min_completed_jobs: Some(3),
                min_rating: None
            }
            .track_record(),
            Some(json!({"minCompletedJobs": 3}))
        );
        let reviewer = |jobs, rating| {
            Floor {
                min_completed_jobs: jobs,
                min_rating: rating,
            }
            .track_record()
        };
        assert_eq!(
            reviewer(5, 3.0),
            Some(json!({"minCompletedJobs": 5, "minRating": 3.0}))
        );
        assert_eq!(reviewer(0, 2.0), Some(json!({"minRating": 2.0})));
        assert_eq!(reviewer(0, 0.0), None, "a zero floor sets nothing");
    }

    #[test]
    fn a_class_worker_floor_overrides_the_strategys_field_by_field() {
        let m = meta(json!({"strategies": {"outsourced": {"trust": {
            "worker_floor": {"min_completed_jobs": 3, "min_rating": 4},
            "classes": {"guarded": {"worker_floor": {"min_completed_jobs": 10}}}}}}}));
        let s = strategy::resolve("outsourced", &m, strategy::On::Pinned("base")).unwrap();
        let guarded = policy_for(&s, "guarded");
        assert_eq!(
            guarded.worker_floor,
            WorkerFloor {
                min_completed_jobs: Some(10),
                min_rating: Some(4.0)
            }
        );
        let sent = guarded.dispatched();
        assert_eq!(
            sent["track_record"],
            json!({"minCompletedJobs": 10, "minRating": 4.0})
        );
        assert_eq!(
            sent["require_track_record"],
            json!({"minCompletedJobs": 5, "minRating": 3.0})
        );
        assert_eq!(
            policy_for(&s, "standard").worker_floor.min_completed_jobs,
            Some(3)
        );
        let none =
            strategy::resolve("outsourced", &Map::new(), strategy::On::Pinned("base")).unwrap();
        assert_eq!(
            policy_for(&none, "standard").dispatched()["track_record"],
            Value::Null
        );
        let bad = meta(json!({"strategies": {"outsourced": {"trust": {
            "worker_floor": {"min_completed_jobs": 0}}}}}));
        assert!(
            strategy::resolve("outsourced", &bad, strategy::On::Pinned("base"))
                .unwrap_err()
                .contains("worker_floor.min_completed_jobs")
        );
    }

    #[test]
    fn class_settings_are_validated() {
        let bad = |class: Value| {
            let m = meta(
                json!({"strategies": {"tm": {"kind": "outsourced", "trust": {"classes": {"c": class}}}}}),
            );
            strategy::resolve("tm", &m, strategy::On::Pinned("base")).unwrap_err()
        };
        assert!(bad(json!({"reviewer": "named"}))
            .contains("needs strategies.tm.trust.classes.c.reviewers"));
        assert!(bad(json!({"quorum": 2})).contains("is for a panel"));
        assert!(
            bad(json!({"reviewer": "panel", "reviewers": ["a"], "quorum": 2}))
                .contains("more than its 1")
        );
        assert!(bad(json!({"reviewer": "everyone"})).contains("reviewer"));
        assert!(bad(json!({"floor": {"min_rating": 6}})).contains("min_rating"));
    }

    #[test]
    fn reviewer_trust_reads_the_protocol_shape() {
        let t = ReviewerTrust::from_value(
            &json!({"completed_jobs": 7, "rating": 4.25, "source": "taskmarket agents get"}),
        )
        .unwrap();
        assert_eq!(
            t,
            ReviewerTrust {
                completed_jobs: 7,
                rating: Some(4.25),
                source: "taskmarket agents get".into()
            }
        );
        assert_eq!(ReviewerTrust::from_value(&t.to_value()), Ok(t));
        for bad in [
            json!(null),
            json!({"completed_jobs": -1, "rating": 1, "source": "x"}),
            json!({"completed_jobs": 1, "rating": 6, "source": "x"}),
            json!({"completed_jobs": 1, "rating": 1}),
        ] {
            assert!(ReviewerTrust::from_value(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn record_evidence_holds_only_integers() {
        assert_eq!(
            hashable(json!({"a": [3.0, 4.25, 7], "b": {"c": 0.5}})),
            json!({"a": [3, "4.25", 7], "b": {"c": "0.5"}})
        );
    }

    #[test]
    fn review_shapes() {
        assert!(review_shape(
            &json!({"reviewer": "0xa", "verdict": "approve", "submission": "s1"})
        )
        .is_ok());
        assert!(
            review_shape(&json!({"reviewer": "0xa", "verdict": "reject", "submission": null}))
                .is_ok()
        );
        assert!(review_shape(&json!({"reviewer": "", "verdict": "approve"})).is_err());
        assert!(review_shape(&json!({"reviewer": "0xa", "verdict": "fine"})).is_err());
        assert!(
            review_shape(&json!({"reviewer": "0xa", "verdict": "approve", "submission": 3}))
                .is_err()
        );
    }
}
