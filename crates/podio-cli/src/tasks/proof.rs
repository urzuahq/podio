//! `--proof` on `collect`, `settle` and `confirm`: what a delegator needs to trust outsourced work
//! without reading it. The heads, the review's certificate, the payout, and the named checks that
//! gate settle and confirm with whether each passed; no findings, feedback or submission text.

use std::cell::RefCell;

use serde_json::{json, Map, Value};

use super::review;
use super::strategy::Strategy;

/// The named checks a command made, in the order it first made them.
#[derive(Debug, Default)]
pub(crate) struct Checks(RefCell<Vec<(String, bool)>>);

impl Checks {
    pub(crate) fn note<T, E>(&self, name: &str, result: Result<T, E>) -> Result<T, E> {
        self.mark(name, result.is_ok());
        result
    }

    /// A check made more than once passes only if it passed every time.
    pub(crate) fn mark(&self, name: &str, ok: bool) {
        let mut all = self.0.borrow_mut();
        match all.iter_mut().find(|(n, _)| n == name) {
            Some(seen) => seen.1 &= ok,
            None => all.push((name.to_string(), ok)),
        }
    }

    pub(crate) fn get(&self, name: &str) -> Option<bool> {
        self.0
            .borrow()
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, ok)| *ok)
    }

    pub(crate) fn failed(&self) -> Vec<String> {
        self.0
            .borrow()
            .iter()
            .filter(|(_, ok)| !ok)
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// Marks `name` failed when `failed` and no check failed yet, so a refusal always names one.
    pub(crate) fn fail_unnamed(&self, name: &str, failed: bool) {
        if failed && self.failed().is_empty() {
            self.mark(name, false);
        }
    }

    pub(crate) fn passed(&self) -> bool {
        let all = self.0.borrow();
        !all.is_empty() && all.iter().all(|(_, ok)| *ok)
    }

    fn to_value(&self) -> Value {
        Value::Array(
            self.0
                .borrow()
                .iter()
                .map(|(name, ok)| json!({"name": name, "ok": ok}))
                .collect(),
        )
    }
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Each round of a review loop as its verdict and the head it reviewed; a ranked run's ranking is
/// round 0, at the winning entry's head.
fn rounds(row: &Value) -> Option<Value> {
    let rounds = row["review_rounds"].as_array()?;
    let winner = &row["ranking"]["winner"];
    let ranked = winner
        .is_object()
        .then(|| json!({"round": 0, "verdict": "ranked", "head": winner["head"]}));
    Some(Value::Array(
        ranked
            .into_iter()
            .chain(rounds.iter().map(|r| {
                let reviews = r["reviews"].as_array().map_or(&[][..], Vec::as_slice);
                let verdict = match reviews {
                    [one] => one["verdict"].clone(),
                    _ => r["step_verdict"].clone(),
                };
                json!({"round": r["round"], "verdict": verdict, "head": r["head"]})
            }))
            .collect(),
    ))
}

/// A ranked run's certificate: who ranked (one reviewer, or the panel members whose agreement
/// counted, with the quorum), the floor result, the entries, the winner and whether the build
/// was hired to it. The ranked list, findings and member detail stay out.
fn ranking(row: &Value, checks: &Checks) -> Value {
    let rk = &row["ranking"];
    let mut v = Map::new();
    if rk["panel"].is_object() {
        v.insert("panel".into(), rk["panel"]["agreement"]["members"].clone());
        v.insert(
            "quorum".into(),
            json!({"needed": rk["panel"]["quorum"], "met": checks.get("rank_quorum_met")}),
        );
    } else {
        v.insert("reviewer".into(), rk["review"]["reviewer"].clone());
    }
    v.insert(
        "floor_cleared".into(),
        json!(checks.get("rank_floor_cleared")),
    );
    v.insert(
        "entries".into(),
        json!(rk["entries"].as_array().map_or(0, Vec::len)),
    );
    v.insert("winner".into(), rk["winner"]["worker"].clone());
    v.insert(
        "hired".into(),
        json!({"worker": rk["hire"]["worker"], "is_winner": checks.get("winner_hired")}),
    );
    Value::Object(v)
}

/// The entries bounty's payout to rank 1, and how `payout_matches` matches it.
fn entries_payout(row: &Value) -> Value {
    let pay = &row["ranking"]["payout"];
    let paid = &pay["paid"];
    let mut v = json!({
        "to": if paid["to"].is_string() { paid["to"].clone() } else { row["ranking"]["winner"]["worker"].clone() },
        "state": if paid["to"].is_string() { json!("paid") } else { pay["status"].clone() },
        "paid": paid["amount"], "receipt": paid["ref"],
        "match": "rank 1's worker and entry, full reward",
    });
    if !paid["to"].is_string() && pay["hold_until"].is_string() {
        v["hold_until"] = pay["hold_until"].clone();
    }
    v
}

fn chosen(row: &Value) -> &Value {
    text(&row["review"], "submission")
        .and_then(|sub| {
            row["candidates"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|c| text(c, "submission") == Some(sub))
        })
        .unwrap_or(&Value::Null)
}

/// The head the work was delivered at: the market's deliverable, or else the head of the
/// submission the review chose.
pub(crate) fn delivered_head(row: &Value) -> Option<&str> {
    text(&row["deliverable"], "head").or_else(|| text(chosen(row), "head"))
}

/// The proof for the task in `row`; `delivered` overrides [`delivered_head`] with the head settle
/// was asked to settle at.
pub(crate) fn view(
    row: &Value,
    strategy: Option<&Strategy>,
    delivered: Option<&str>,
    checks: &Checks,
) -> Value {
    let review = &row["review"];
    let chosen = chosen(row);
    let approved = (text(review, "verdict") == Some("approve"))
        .then(|| text(chosen, "head"))
        .flatten();
    let delivered = delivered.or_else(|| delivered_head(row));
    let pr = text(chosen, "pr").or_else(|| text(&row["deliverable"], "pr"));

    let policy = strategy.map(|s| review::policy_for(s, text(row, "class").unwrap_or_default()));
    let mut rv = Map::new();
    if review["panel"].is_array() {
        rv.insert("panel".into(), review["panel"].clone());
        rv.insert(
            "quorum".into(),
            json!({"needed": policy.as_ref().map(review::Policy::quorum_needed),
                   "met": checks.get("quorum_met")}),
        );
    } else {
        rv.insert("reviewer".into(), review["reviewer"].clone());
    }
    rv.insert("verdict".into(), review["verdict"].clone());
    rv.insert(
        "floor".into(),
        json!({"required": policy.map(|p| p.floor.to_value()),
               "cleared": checks.get("floor_cleared")}),
    );
    if let Some(rs) = rounds(row) {
        rv.insert("rounds".into(), rs);
    }

    let reward = &row["reward"];
    let paid = &row["payout"];
    let receipt = text(paid, "ref").or_else(|| text(row, "payout_ref"));
    let failed = checks.failed();
    let mut proof = json!({
        "task": row["id"],
        "strategy": strategy.map_or_else(|| row["executor"].clone(), |s| json!(s.name)),
        "pr": pr,
        "delivered_head": delivered,
        "approved_head": approved,
        "head_matches": delivered.is_some() && delivered == approved,
        "review": rv,
        "payout": {
            "amount": reward["amount"], "currency": reward["currency"], "to": chosen["worker"],
            "settlement": row["settlement"], "state": paid["state"],
            "paid": paid["market"]["amount"], "receipt": receipt,
        },
        "checks": checks.to_value(),
        "ok": checks.passed(),
    });
    let f = &row["finality"];
    if f.is_object() {
        proof["finality"] = json!({
            "final": f["final"], "verdict_at_derived": f["verdict_at_derived"],
            "appeal_deadline": f["appeal_deadline"], "finalized_at": f["finalized_at"],
            "appealPossible": f["appealPossible"],
        });
        proof["submission_count"] = if f["submission_count"].is_u64() {
            f["submission_count"].clone()
        } else {
            json!(row["candidates"].as_array().map_or(0, Vec::len))
        };
        proof["payout"]["match"] = json!("the award's worker and submission, full reward");
        let named = review::named_for_row(row, strategy.ok_or("no strategy was resolved"));
        let check = match checks.get("evaluator_named") {
            Some(true) => "passed",
            Some(false) => "failed",
            None if matches!(&named, Ok(n) if n.wallet.is_none()) => "unnamed",
            None => "not_checked",
        };
        proof["review"]["evaluator"] = json!({
            "named": named.as_ref().ok().and_then(|n| n.wallet.clone()),
            "source": named.as_ref().ok().map(|n| n.source),
            "acted": review["reviewer"],
            "matches": named.as_ref().ok().and_then(|n| n.wallet.as_deref()).map(|w| {
                review["reviewer"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(w))
            }),
            "check": check,
        });
    }
    if review::is_ranked(row) {
        proof["ranking"] = ranking(row, checks);
        proof["payout"]["match"] = json!("approved build's worker and submission, full reward");
        proof["payout"]["entries"] = entries_payout(row);
    }
    let lp = &row["market"]["loop"];
    if lp.is_object() {
        proof["review"]["loop"] = json!({"state": lp["state"], "note": lp["note"]});
    }
    if !failed.is_empty() {
        proof["failed"] = json!(failed);
    }
    proof
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_made_twice_passes_only_if_both_passed() {
        let c = Checks::default();
        assert!(!c.passed(), "no checks prove nothing");
        c.mark("a", true);
        c.mark("b", true);
        assert!(c.passed());
        c.mark("a", false);
        c.mark("a", true);
        assert_eq!(c.get("a"), Some(false));
        assert_eq!(c.failed(), vec!["a".to_string()]);
        c.fail_unnamed("z", true);
        assert_eq!(c.get("z"), None, "a failure is already named");
    }

    #[test]
    fn the_view_carries_no_review_text() {
        let row = json!({
            "id": "T", "executor": "wf", "class": "standard",
            "review": {"reviewer": "0xr", "verdict": "approve", "submission": "s1"},
            "candidates": [{"submission": "s1", "worker": "0xw", "pr": "https://github.com/o/r/pull/1", "head": "h1"}],
            "review_rounds": [{"round": 1, "reviews": [{"verdict": "revise", "findings": [{"text": "secret"}], "rationale": "secret"}], "head": "h0"}],
            "revision_feedback": {"feedback": {"text": "secret"}},
            "reward": {"amount": "1", "currency": "USDC"},
        });
        let c = Checks::default();
        c.mark("review_approves_head", true);
        let v = view(&row, None, None, &c);
        assert_eq!(v["head_matches"], true, "{v}");
        assert_eq!(
            v["review"]["rounds"][0],
            json!({"round": 1, "verdict": "revise", "head": "h0"})
        );
        assert!(!v.to_string().contains("secret"), "{v}");
    }
}
