//! Trust floors and the `review` trust rule (RFC-4 section 4, RFC-6 section 4): who may review an
//! outsourced task of a class, and whether the review recorded for it lets its work count.

use std::collections::BTreeMap;

use podio_contracts::settlement::Review as Cited;
use podio_receipts::settle::Check;
use serde_json::{json, Map, Value};

use super::strategy::{self, Strategy};
use crate::settings::{self, RATING_MAX};

/// The reason code for a reviewer the class doesn't allow or whose record is under its floor.
pub(crate) const REVIEWER_BELOW_FLOOR: &str = "reviewer_below_floor";
/// The reason code for a settled head that isn't the one the review chose.
pub(crate) const HEAD_MOVED: &str = "head_moved";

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
                let need = self.quorum.unwrap_or(self.reviewers.len() as u64);
                if need <= 1 {
                    Ok(())
                } else {
                    Err(Refusal::below(format!(
                        "class {} needs {need} of its panel to agree, and podio records one \
                         reviewer per task",
                        self.class
                    )))
                }
            }
        }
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

/// RFC-4 section 4 checks 1 and 2 for a settlement of the task in `row` at `repo@head`: the
/// review happened and chose this work, and its reviewer meets the class's floor.
pub(crate) fn settle_checks(
    row: &Value,
    cited: Option<&Cited>,
    repo: &str,
    head: &str,
    meta: &Map<String, Value>,
) -> Vec<Check> {
    let id = text(row, "id");
    let recorded = row.get("review").filter(|r| r.is_object());
    let mut happened: Vec<(String, Option<&'static str>)> = Vec::new();
    let rule = text(row, "rule");
    if rule != "review" {
        happened.push((
            format!("task {id} settles by {rule}, not by a review"),
            None,
        ));
    }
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
            if !c.reviewer.eq_ignore_ascii_case(text(r, "reviewer")) {
                happened.push((
                    format!(
                        "the settlement cites reviewer {}, and the review recorded is {}'s",
                        c.reviewer,
                        text(r, "reviewer")
                    ),
                    None,
                ));
            }
            let submission = text(r, "submission");
            if submission.is_empty() {
                happened.push(("the review chose no submission".into(), None));
            } else if c.submission != submission {
                happened.push((
                    format!(
                        "the settlement cites submission {}, and the review chose {submission}",
                        c.submission
                    ),
                    None,
                ));
            }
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
        }
    }
    let review = Check {
        step: "review".into(),
        reason_code: happened.first().and_then(|(_, c)| c.map(str::to_string)),
        problems: happened.into_iter().map(|(p, _)| p).collect(),
        evidence: hashable(json!({
            "handle": row.get("handle"),
            "review": recorded,
            "chosen": chosen,
        })),
    };
    vec![review, floor_check(row, recorded, meta)]
}

fn floor_check(row: &Value, recorded: Option<&Value>, meta: &Map<String, Value>) -> Check {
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
        let strategy = strategy::resolve(text(row, "executor"), meta).map_err(|e| (e, None))?;
        let policy = policy_for(&strategy, class);
        evidence["policy"] = policy.to_value();
        let Some(review) = recorded else {
            return Err(("no review to check against the floor".into(), None));
        };
        let reviewer = text(review, "reviewer");
        let refused = |r: Refusal| (r.message, Some(r.reason));
        policy.allows(reviewer).map_err(refused)?;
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
        let s = strategy::resolve("outsourced", &Map::new()).unwrap();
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
        let s = strategy::resolve("outsourced", &m).unwrap();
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
        assert!(policy_for(&s, "guarded")
            .allows("0xa")
            .unwrap_err()
            .message
            .contains("needs 2 of its panel"));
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
        let s = strategy::resolve("outsourced", &m).unwrap();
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
        let none = strategy::resolve("outsourced", &Map::new()).unwrap();
        assert_eq!(
            policy_for(&none, "standard").dispatched()["track_record"],
            Value::Null
        );
        let bad = meta(json!({"strategies": {"outsourced": {"trust": {
            "worker_floor": {"min_completed_jobs": 0}}}}}));
        assert!(strategy::resolve("outsourced", &bad)
            .unwrap_err()
            .contains("worker_floor.min_completed_jobs"));
    }

    #[test]
    fn class_settings_are_validated() {
        let bad = |class: Value| {
            let m = meta(
                json!({"strategies": {"tm": {"kind": "outsourced", "trust": {"classes": {"c": class}}}}}),
            );
            strategy::resolve("tm", &m).unwrap_err()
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
