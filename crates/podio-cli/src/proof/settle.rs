//! `podio settle`: record a task's settlement and verify a done one, receipt by receipt against
//! the PR head, then list the receipts its repo's audit strategy picks.

use serde_json::{json, Map, Value};

use super::audit::audit_due;
use super::{
    actor, die, log_event, open, out, pr_class, read_input, scope_of, verify, Fail, Pr, ID, PR_URL,
    R, SHA,
};
use crate::records::common::{is_set, py_str};
use crate::scope::Ctx;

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
    let problems = settlement_problems(&s);
    if !problems.is_empty() {
        return die(format!(
            "settle: invalid settlement: {}",
            problems.join("; ")
        ));
    }
    let store = open(ctx)?;
    let task = s["task"].clone();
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
            let class = pr_class(&store, Some(&pr.url))?;
            let agent = s["agent"]["id"].clone();
            let stale = super::head_problem(&pr, "settle")?;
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
