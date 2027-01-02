//! `podio settle`: record a task's settlement and verify a done one, receipt by receipt against
//! the PR head, then list the receipts its repo's audit strategy picks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use podio_contracts::Settlement;
use podio_receipts::{Check, PullHead, Rule, Status};
use podio_state::{Actor, Collection};
use serde_json::{json, Map, Value};

use super::audit::audit_due;
use super::{
    actor, die, die_with, events_of, log_event, open, out, pr_class, read_input, scope_of, verify,
    Fail, Pr, ID, PR_URL, R, SHA,
};
use crate::records::common::{is_set, py_str};
use crate::scope::Ctx;
use crate::tasks::proof::{self, Checks};
use crate::tasks::review;

const OUTCOMES: [&str; 3] = ["done", "partial", "blocked"];
const NEEDS: [&str; 5] = ["access", "decision", "other_domain", "information", "other"];
const ALLOWED: [&str; 11] = [
    "settlement",
    "task",
    "agent",
    "at",
    "outcome",
    "summary",
    "pr",
    "receipts",
    "left",
    "reason",
    "needs",
];

fn settlement_problems(s: &Value) -> Vec<String> {
    let Some(m) = s.as_object() else {
        return vec!["a settlement is a JSON object".into()];
    };
    let mut p = Vec::new();
    let mut unknown: Vec<&str> = m
        .keys()
        .map(String::as_str)
        .filter(|k| !ALLOWED.contains(k))
        .collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        p.push(format!("unknown fields: {}", unknown.join(", ")));
    }
    let one = match m.get("settlement") {
        Some(Value::Number(n)) => n.as_f64() == Some(1.0),
        Some(Value::Bool(b)) => *b,
        _ => false,
    };
    if !one {
        p.push("settlement must be 1".into());
    }
    for k in ["task", "at"] {
        if m.get(k).and_then(Value::as_str).is_none_or(str::is_empty) {
            p.push(format!("{k} is required"));
        }
    }
    if !m
        .get("agent")
        .and_then(Value::as_object)
        .is_some_and(|a| is_set(a.get("id")))
    {
        p.push("agent.id is required".into());
    }
    let Some(o) = m
        .get("outcome")
        .and_then(Value::as_str)
        .filter(|o| OUTCOMES.contains(o))
    else {
        p.push(format!("outcome must be one of {}", OUTCOMES.join(", ")));
        return p;
    };
    let (req, banned): (&[&str], &[&str]) = match o {
        "done" => (&["summary", "pr", "receipts"], &["left", "needs"]),
        "partial" => (&["summary", "left", "reason"], &["needs"]),
        _ => (&["reason", "needs"], &["receipts", "left"]),
    };
    p.extend(
        req.iter()
            .filter(|k| !is_set(m.get(**k)))
            .map(|k| format!("{o} needs {k}")),
    );
    p.extend(
        banned
            .iter()
            .filter(|k| m.contains_key(**k))
            .map(|k| format!("{o} can't carry {k}")),
    );
    if let Some(pr) = m.get("pr") {
        let field = |k: &str| py_str(pr.as_object().and_then(|o| o.get(k)));
        if !PR_URL.is_match(&field("url")) || !SHA.is_match(&field("head")) {
            p.push("pr needs url (a GitHub PR) and head (the full commit sha)".into());
        }
    }
    if let Some(r) = m.get("receipts") {
        if !r
            .as_array()
            .is_some_and(|a| a.iter().all(|x| ID.is_match(&py_str(Some(x)))))
        {
            p.push("receipts are receipt ids".into());
        }
    }
    if let Some(l) = m.get("left") {
        if !l
            .as_array()
            .is_some_and(|a| a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())))
        {
            p.push("left is a list of strings".into());
        }
    }
    if let Some(n) = m.get("needs") {
        let ok = n.as_object().is_some_and(|n| {
            n.get("kind")
                .and_then(Value::as_str)
                .is_some_and(|k| NEEDS.contains(&k))
                && is_set(n.get("detail"))
        });
        if !ok {
            p.push(format!("needs has kind ({}) and detail", NEEDS.join(", ")));
        }
    }
    p
}

/// The settlement JSON: the whole input, or its last line when the input doesn't start with `{`
/// (a transcript whose final line is the settlement).
fn parse(raw: &str) -> R<Value> {
    let trimmed = raw.trim();
    let text = if !trimmed.is_empty() && !trimmed.starts_with('{') {
        trimmed.lines().last().unwrap_or("")
    } else {
        raw
    };
    serde_json::from_str(text).map_err(|e| Fail(format!("settle: not JSON: {e}"), 1))
}

pub(super) fn run(ctx: &Ctx, file: &str, outside: bool) -> R<u8> {
    let scope = scope_of(ctx)?;
    let actor = actor(ctx, false)?;
    if std::env::var_os("PODIO_RELAYED").is_some_and(|v| !v.is_empty()) && file != "-" {
        return die("over the relay this reads only stdin (-)");
    }
    let raw = read_input(file).map_err(|e| Fail(format!("settle: {e}"), 1))?;
    let s = parse(&raw)?;
    if s.get("review").is_some() {
        return die(
            "settle: a settlement citing a review settles at its head: podio settle FILE --pr OWNER/REPO@<head>",
        );
    }
    let problems = settlement_problems(&s);
    if !problems.is_empty() {
        return die(format!(
            "settle: invalid settlement: {}",
            problems.join("; ")
        ));
    }
    let store = open(ctx)?;
    let task = s["task"].clone();
    let by_review = store
        .read()
        .map_err(super::state_error)?
        .get(Collection::Tasks, &py_str(Some(&task)))
        .is_some_and(|r| r["rule"] == "review");
    if by_review {
        return die(format!(
            "settle: task {} settles by review, at its head: podio settle FILE --pr OWNER/REPO@<head>",
            py_str(Some(&task))
        ));
    }
    let outcome = s["outcome"].as_str().unwrap_or_default().to_string();
    let mut res = Map::new();
    res.insert("task".into(), task.clone());
    res.insert("outcome".into(), outcome.clone().into());
    let next = match outcome.as_str() {
        "done" => {
            let url = s["pr"]["url"].as_str().unwrap_or_default().to_string();
            let caps = PR_URL.captures(&url).expect("validated above");
            let pr = Pr {
                repo: caps[1].into(),
                number: caps[2].into(),
                head: s["pr"]["head"].as_str().unwrap_or_default().into(),
                url: url.clone(),
            };
            let mut bad = Map::new();
            let mut due = Vec::new();
            let class = pr_class(&store, Some(&pr))?;
            let agent = s["agent"]["id"].clone();
            let stale = super::head_problem(ctx, &pr, "settle")?;
            for rid in s["receipts"].as_array().cloned().unwrap_or_default() {
                let rid = py_str(Some(&rid));
                let (errs, mut rec) = verify(&store, &scope, &actor, &rid, &pr, stale.as_deref())?;
                if !errs.is_empty() {
                    bad.insert(rid, json!(errs));
                    continue;
                }
                rec["agent"] = agent.clone();
                let (level, _) = audit_due(&store, &rec, class.as_deref(), outside)?;
                if level.due {
                    due.push(json!({"receipt": rid, "strategy": level.strategy, "why": level.why}));
                }
            }
            let verified = bad.is_empty();
            res.insert("verified".into(), verified.into());
            res.insert("problems".into(), Value::Object(bad));
            let picked = !due.is_empty();
            res.insert("audit".into(), Value::Array(due));
            if !verified {
                "Not done: a receipt doesn't verify. Send the task back as partial with the problems.".to_string()
            } else if picked {
                "Verified. Run `podio audit <id> --pr <url>@<head> --force` for each receipt under audit, then the PR flow.".to_string()
            } else {
                "Verified, no audit picked. Go on with the PR flow.".to_string()
            }
        }
        "partial" => "Make a follow-up task for what's left.".to_string(),
        _ => format!(
            "Blocked on {}: {}",
            py_str(s["needs"].get("kind")),
            py_str(s["needs"].get("detail"))
        ),
    };
    let mut payload = Map::new();
    payload.insert("settlement".into(), s);
    payload.extend(res.clone());
    log_event(
        &store,
        &actor,
        "settlement",
        &py_str(Some(&task)),
        &Value::Object(payload),
    )?;
    let failed = res.get("verified") == Some(&Value::Bool(false));
    res.insert("next".into(), next.into());
    out(&Value::Object(res));
    Ok(u8::from(failed))
}

/// What `podio settle --pr` prints besides its one-line report.
pub(super) struct Print {
    pub full: bool,
    pub proof: bool,
}

fn read_settlement(file: &str, ctx: &Ctx, pr: &PullHead) -> R<String> {
    let Some(id) = file.strip_prefix("task:") else {
        return read_input(file).map_err(|e| Fail(format!("settle: {e}"), 2));
    };
    crate::tasks::settle_draft(id, ctx, (&pr.repo, &pr.head))
        .map(|d| d.to_string())
        .map_err(|(m, reason)| {
            Fail(
                match reason {
                    Some(r) => format!("settle: {r}: {m}"),
                    None if m.is_empty() => m,
                    None => format!("settle: {m}"),
                },
                2,
            )
        })
}

/// `podio settle --pr`: the one-line report, with the full record kept as a
/// `settlement.record` event keyed by its id.
pub(super) fn run_at_head(
    ctx: &Ctx,
    file: &str,
    pr: &PullHead,
    checkout: &Path,
    receipt_files: &[PathBuf],
    print: Print,
) -> R<u8> {
    scope_of(ctx)?;
    actor(ctx, false)?;
    if std::env::var_os("PODIO_RELAYED").is_some_and(|v| !v.is_empty()) {
        if file.starts_with("task:") {
            return die(
                "settle task:<id> runs on the machine that holds the task, not over the relay",
            );
        }
        return die("over the relay settle reads only stdin, without --pr");
    }
    let raw = read_settlement(file, ctx, pr)?;
    let s = Settlement::from_json(&raw)
        .map_err(|e| Fail(format!("settle: invalid settlement: {e}"), 2))?;
    let mut given = HashMap::new();
    for path in receipt_files {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Fail(format!("settle: can't read {}: {e}", path.display()), 2))?;
        let id = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("id").and_then(Value::as_str).map(String::from))
            .ok_or_else(|| Fail(format!("settle: {} has no receipt id", path.display()), 2))?;
        given.insert(id, text);
    }
    let checks = Checks::default();
    let settling = check_at_head(ctx, &s, pr, checkout, &given, None, &checks)?;
    if floor_unknown_only(&settling.settled) {
        let mut report = if print.full && !print.proof {
            settling.settled.record.clone()
        } else {
            settling.settled.report()
        };
        if let Some(o) = report.as_object_mut() {
            o.remove("receipt");
            o.insert("recorded".into(), json!(false));
        }
        if print.proof {
            report["proof"] = settling.row.as_ref().map_or(Value::Null, |r| {
                proof::view(r, settling.strategy.as_ref(), Some(&pr.head), &checks)
            });
        }
        out(&report);
        return Ok(1);
    }
    record(ctx, &s, &settling)?;
    let Settling {
        settled,
        row,
        strategy,
        verdict,
        ..
    } = settling;
    let code = settled.status.exit_code();
    if print.proof {
        let mut report = settled.report();
        report["proof"] = row.map_or(Value::Null, |mut r| {
            if let (Some(verdict), Some(o)) = (verdict, r.as_object_mut()) {
                o.insert("state".into(), json!(verdict));
                o.insert("settlement".into(), json!(settled.id));
            }
            proof::view(&r, strategy.as_ref(), Some(&pr.head), &checks)
        });
        out(&report);
        return Ok(code);
    }
    out(&if print.full {
        settled.record
    } else {
        settled.report()
    });
    Ok(code)
}

/// The settlement failed only because a reviewer record couldn't be read: retryable, so nothing
/// is recorded and the row keeps its state.
pub(crate) fn floor_unknown_only(settled: &podio_receipts::Settled) -> bool {
    let failing = settled.record["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["ok"] == false)
        .count();
    settled.record["reason_code"] == crate::tasks::review::FLOOR_UNKNOWN && failing == 1
}

/// What settle found for a settlement at a head, before it records anything.
pub(crate) struct Settling {
    pub settled: podio_receipts::Settled,
    /// The task's row as checked.
    pub row: Option<Value>,
    pub strategy: Option<crate::tasks::Strategy>,
    /// The state a review-settled row moves to: verified or failed.
    pub verdict: Option<&'static str>,
    by_review: bool,
    actor: Actor,
}

/// Every check `podio settle --pr` makes of `s` at `pr`, noted in `checks`; writes nothing.
/// `row` stands in for the task table's row of the task.
pub(crate) fn check_at_head(
    ctx: &Ctx,
    s: &Settlement,
    pr: &PullHead,
    checkout: &Path,
    given: &HashMap<String, String>,
    row: Option<Value>,
    checks: &Checks,
) -> R<Settling> {
    let scope = scope_of(ctx)?;
    let actor = actor(ctx, false)?;
    let store = open(ctx)?;
    let recorded = |id: &str| -> Option<String> {
        if let Some(text) = given.get(id) {
            return Some(text.clone());
        }
        let all = events_of(&store, "proof.receipt", Some(id)).ok()?;
        Some(super::latest_copy(&all)?["receipt"].to_string())
    };
    let state = store.read().map_err(super::state_error)?;
    let row = row.or_else(|| state.get(Collection::Tasks, &s.task).cloned());
    let by_review = s.review.is_some() || row.as_ref().is_some_and(|r| r["rule"] == "review");
    let rule = if by_review {
        if let (Actor::Domain(me), Some(r)) = (&actor, &row) {
            let owner = r["domain"].as_str().unwrap_or_default();
            if owner != me {
                return die_with(
                    format!(
                        "settle: task {} is {owner}'s; {actor} settles only its own tasks",
                        s.task
                    ),
                    2,
                );
            }
        }
        Rule::Review(match &row {
            Some(r) => review::settle_checks(
                r,
                s.review.as_ref(),
                &pr.repo,
                &pr.head,
                &state.meta,
                &|| crate::tasks::reread_panel(r, &state.meta),
                checks,
            ),
            None => vec![Check {
                step: "review".into(),
                problems: vec![format!(
                    "no task {} in scope {scope}'s task table, where `podio task collect` records the review",
                    s.task
                )],
                evidence: Value::Null,
                reason_code: None,
            }],
        })
    } else {
        Rule::Receipts
    };
    let settled = podio_receipts::settle_by(s, recorded, pr, checkout, rule)
        .map_err(|e| Fail(format!("settle: {e}"), 2))?;
    note_steps(checks, &settled.record);
    let strategy = row
        .as_ref()
        .and_then(|r| crate::tasks::strategy_for_row(r, &state.meta).ok());
    let verdict = match settled.status {
        Status::Verified => Some("verified"),
        Status::Failed => Some("failed"),
        Status::Partial | Status::Blocked => None,
    };
    Ok(Settling {
        settled,
        row,
        strategy,
        verdict,
        by_review,
        actor,
    })
}

/// Keeps the settlement record as a `settlement.record` event and applies a review-settled
/// task's verdict to its row, as `podio settle --pr` does.
pub(crate) fn record(ctx: &Ctx, s: &Settlement, settling: &Settling) -> R {
    let Settling {
        settled,
        row,
        verdict,
        by_review,
        actor,
        ..
    } = settling;
    let store = open(ctx)?;
    if events_of(&store, "settlement.record", Some(&settled.id))?.is_empty() {
        log_event(
            &store,
            actor,
            "settlement.record",
            &settled.id,
            &settled.record,
        )?;
    }
    drop(store);
    if let (true, Some(_), Some(verdict)) = (by_review, row, verdict) {
        let code = settled.record["reason_code"].clone();
        let checked = row.as_ref().map(|r| {
            (
                r["attempt"].clone(),
                r["handle"].clone(),
                r["review"]["submission"].clone(),
            )
        });
        let applied = crate::records::write(ctx, |st, _| {
            let Some(r) = st
                .get_mut(Collection::Tasks, &s.task)
                .and_then(Value::as_object_mut)
                .filter(|r| r.get("state").and_then(Value::as_str) != Some("cancelled"))
            else {
                return Ok(true);
            };
            let field = |k: &str| r.get(k).cloned().unwrap_or(Value::Null);
            let now = (
                field("attempt"),
                field("handle"),
                field("review")["submission"].clone(),
            );
            if Some(&now) != checked.as_ref() {
                return Ok(false);
            }
            r.insert("state".into(), json!(verdict));
            r.insert("settlement".into(), json!(settled.id));
            r.insert("reason_code".into(), code);
            r.insert("updated".into(), json!(podio_state::now()));
            Ok(true)
        })
        .map_err(super::state_error)?;
        if !applied {
            return die(format!(
                "settle: task {}'s attempt, handle or review changed while it was being checked; \
                 the verdict wasn't applied to it. Settle it again.",
                s.task
            ));
        }
    }
    Ok(())
}

/// Notes the steps settle made besides the review rule's: the settlement's own PR head and each
/// receipt it cites.
fn note_steps(checks: &Checks, record: &Value) {
    for step in record["steps"].as_array().into_iter().flatten() {
        let ok = step["ok"] == true;
        match step["step"].as_str() {
            Some("pr") => checks.mark("settlement_head", ok),
            Some("receipt") => checks.mark("receipts", ok),
            _ => {}
        }
    }
    checks.fail_unnamed("settle", record["status"] != "verified");
}

/// `podio receipt show <id>`: the settlement record as `podio settle --pr` kept it.
pub(super) fn show(ctx: &Ctx, id: &str) -> R<u8> {
    let scope = scope_of(ctx)?;
    let store = ctx.open_read_only().map_err(|e| Fail(e, 1))?;
    let Some(event) = store
        .events(Some("settlement.record"), 0)
        .map_err(super::state_error)?
        .into_iter()
        .find(|e| e.key.as_deref() == Some(id))
    else {
        return die(format!("no settlement record {id} in scope {scope}"));
    };
    out(&event.payload);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_a_settlement_like_the_running_engine() {
        let head = "a".repeat(40);
        let id = format!("sha256:{}", "b".repeat(64));
        let done = json!({"settlement": 1, "task": "t", "agent": {"id": "task/x"}, "at": "now",
            "outcome": "done", "summary": "s", "pr": {"url": "https://github.com/o/r/pull/1", "head": head},
            "receipts": [id]});
        assert!(settlement_problems(&done).is_empty());
        let mut bad = done;
        bad["left"] = json!(["x"]);
        bad["extra"] = json!(1);
        bad["receipts"] = json!([]);
        assert_eq!(
            settlement_problems(&bad),
            vec![
                "unknown fields: extra",
                "done needs receipts",
                "done can't carry left"
            ]
        );
        assert_eq!(
            settlement_problems(&json!({"outcome": "maybe"})),
            vec![
                "settlement must be 1",
                "task is required",
                "at is required",
                "agent.id is required",
                "outcome must be one of done, partial, blocked"
            ]
        );
        let blocked = json!({"settlement": 1, "task": "t", "agent": {"id": "a"}, "at": "x",
            "outcome": "blocked", "reason": "r", "needs": {"kind": "nope", "detail": "d"}});
        assert_eq!(
            settlement_problems(&blocked),
            vec!["needs has kind (access, decision, other_domain, information, other) and detail"]
        );
    }

    #[test]
    fn takes_the_last_line_of_a_transcript() {
        let v = parse("working...\ndone\n{\"a\": 1}\n").ok().unwrap();
        assert_eq!(v, json!({"a": 1}));
        assert!(parse("").is_err());
    }
}
