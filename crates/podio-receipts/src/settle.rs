//! Settling a task (spec/settlement.md, Settling): check each receipt a settlement cites at the
//! exact PR head, and build the settlement record its one-line report names.

use std::path::Path;

use podio_contracts::settlement::{record_id, NeedKind, Outcome};
use podio_contracts::Settlement;
use serde_json::{json, Value};

use crate::{git, verify, Error, PullHead};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Verified,
    Failed,
    Partial,
    Blocked,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Verified => "verified",
            Status::Failed => "failed",
            Status::Partial => "partial",
            Status::Blocked => "blocked",
        }
    }

    /// The exit code `podio settle` ends with (spec/settlement.md, Settling).
    pub fn exit_code(self) -> u8 {
        match self {
            Status::Verified => 0,
            Status::Failed => 1,
            Status::Partial => 3,
            Status::Blocked => 4,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Settled {
    pub id: String,
    pub status: Status,
    pub reason: Option<String>,
    pub record: Value,
}

impl Settled {
    /// The agent CLI contract's base report: one line, the full record behind `receipt`.
    pub fn report(&self) -> Value {
        let next =
            (self.status != Status::Verified).then(|| format!("podio receipt show {}", self.id));
        json!({
            "status": self.status.as_str(),
            "receipt": self.id,
            "next_action": next,
            "next_action_reason": self.reason,
            "next_action_inputs": [],
        })
    }
}

/// A step a trust rule adds besides the receipts a settlement cites.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub step: String,
    pub problems: Vec<String>,
    pub evidence: Value,
    /// The reason code a failed check carries (RFC-6 section 3).
    pub reason_code: Option<String>,
}

/// The trust rule a settlement is verified by (RFC-4 section 4).
#[derive(Debug, Clone, PartialEq)]
pub enum Rule {
    /// The agent's receipts, checked at the head.
    Receipts,
    /// A reviewer's accepted recommendation: the checks the review rule ran, after any receipts.
    Review(Vec<Check>),
}

/// Settles `settlement` against `pr`, whose head must exist in `checkout`. `receipt` returns a
/// cited receipt's JSON text by id, or `None` when it can't be found.
pub fn settle(
    settlement: &Settlement,
    receipt: impl Fn(&str) -> Option<String>,
    pr: &PullHead,
    checkout: &Path,
) -> Result<Settled, Error> {
    settle_by(settlement, receipt, pr, checkout, Rule::Receipts)
}

/// As [`settle`], verified by `rule`.
pub fn settle_by(
    settlement: &Settlement,
    receipt: impl Fn(&str) -> Option<String>,
    pr: &PullHead,
    checkout: &Path,
    rule: Rule,
) -> Result<Settled, Error> {
    let mut steps = Vec::new();
    let mut first_problem: Option<String> = None;
    let mut first_code: Option<Option<String>> = None;
    let mut fail = |what: &str, problem: &str, code: Option<&str>| {
        if first_problem.is_none() {
            first_problem = Some(format!("{}: {problem}", code.unwrap_or(what)));
            first_code = Some(code.map(str::to_string));
        }
    };

    let (claimed_repo, claimed_head) = match &settlement.pr {
        Some(p) => (pr_repo(&p.url), Some(p.head.as_str())),
        None => (None, None),
    };
    let mut head_problems = Vec::new();
    if let Some(head) = claimed_head {
        if head != pr.head {
            head_problems.push(format!("the settlement names head {head}, not {}", pr.head));
        }
    }
    if let Some(repo) = &claimed_repo {
        if *repo != pr.repo {
            head_problems.push(format!("the settlement's PR is in {repo}, not {}", pr.repo));
        }
    }
    if let Some(p) = head_problems.first() {
        fail("pr", p, None);
    }
    if claimed_head.is_some() {
        steps.push(json!({
            "step": "pr",
            "ok": head_problems.is_empty(),
            "problems": head_problems,
            "evidence": {"repo": claimed_repo, "head": claimed_head},
        }));
    }

    for id in settlement.receipts.iter().flatten() {
        let (problems, evidence) = match receipt(id) {
            None => (
                vec![format!("no receipt {id} was given or recorded")],
                Value::Null,
            ),
            Some(text) => {
                let mut problems = verify(&text, pr, checkout);
                let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                if parsed.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                    problems.insert(
                        0,
                        format!("the receipt given for {id} is a different receipt"),
                    );
                }
                let evidence = json!({
                    "tree": parsed.get("tree"),
                    "command": parsed.get("command"),
                    "exit_code": parsed.get("exit_code"),
                    "duration_ms": parsed.get("duration_ms"),
                    "output_sha256": parsed.get("output_sha256"),
                });
                (problems, evidence)
            }
        };
        if let Some(p) = problems.first() {
            fail(&format!("receipt {}", short(id)), p, None);
        }
        steps.push(json!({
            "step": "receipt",
            "receipt": id,
            "ok": problems.is_empty(),
            "problems": problems,
            "evidence": evidence,
        }));
    }

    let (trust, checks) = match rule {
        Rule::Receipts => ("receipts", None),
        Rule::Review(checks) => ("review", Some(checks)),
    };
    for c in checks.iter().flatten() {
        if let Some(p) = c.problems.first() {
            fail(&c.step, p, c.reason_code.as_deref());
        }
        steps.push(json!({
            "step": c.step,
            "ok": c.problems.is_empty(),
            "problems": c.problems,
            "evidence": c.evidence,
        }));
    }

    let (status, reason) = match settlement.outcome {
        Outcome::Done => match first_problem {
            None => (Status::Verified, None),
            Some(p) => (Status::Failed, Some(p)),
        },
        Outcome::Partial => (Status::Partial, settlement.reason.clone()),
        Outcome::Blocked => (
            Status::Blocked,
            settlement
                .needs
                .as_ref()
                .map(|n| format!("needs {}: {}", need_kind(n.kind), n.detail)),
        ),
    };

    let tree = git::git(
        checkout,
        &["rev-parse", &format!("{}^{{tree}}", pr.head)],
        &[],
    )
    .ok();
    let mut record = json!({
        "record": 1,
        "task": settlement.task,
        "status": status.as_str(),
        "outcome": settlement.outcome,
        "executor": {"id": settlement.agent.id, "model": settlement.agent.model, "trust": trust},
        "repo": pr.repo,
        "head": pr.head,
        "tree": tree,
        "steps": steps,
        "reason": reason,
        "settlement": settlement,
    });
    if checks.is_some() {
        let code = match status {
            Status::Failed => first_code.flatten(),
            _ => None,
        };
        record["reason_code"] = code.into();
    }
    let id = record_id(&record)?;
    record["id"] = id.clone().into();
    Ok(Settled {
        id,
        status,
        reason,
        record,
    })
}

fn need_kind(kind: NeedKind) -> &'static str {
    match kind {
        NeedKind::Access => "access",
        NeedKind::Decision => "decision",
        NeedKind::OtherDomain => "other_domain",
        NeedKind::Information => "information",
        NeedKind::Other => "other",
    }
}

fn pr_repo(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://github.com/")?;
    rest.rsplit_once("/pull/").map(|(repo, _)| repo.to_string())
}

fn short(id: &str) -> &str {
    id.get(..19).unwrap_or(id)
}
