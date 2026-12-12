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

/// Each round of a review loop as its verdict and the head it reviewed.
fn rounds(row: &Value) -> Option<Value> {
    let rounds = row["review_rounds"].as_array()?;
    Some(Value::Array(
        rounds
            .iter()
            .map(|r| {
                let reviews = r["reviews"].as_array().map_or(&[][..], Vec::as_slice);
                let verdict = match reviews {
                    [one] => one["verdict"].clone(),
                    _ => r["step_verdict"].clone(),
                };
                json!({"round": r["round"], "verdict": verdict, "head": r["head"]})
            })
            .collect(),
    ))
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
