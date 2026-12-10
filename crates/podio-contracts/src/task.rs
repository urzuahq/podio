//! Task v1 (spec/task.md).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::check::{self, present};
use crate::{jcs, Error};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub task: u64,
    pub id: String,
    pub attempt: u64,
    pub repo: String,
    pub base: Base,
    pub brief: String,
    pub acceptance: Vec<Criterion>,
    pub checks: Vec<Check>,
    pub touch: Touch,
    pub class: String,
    pub disclosure: Disclosure,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reward: Option<Reward>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub budget: Option<Budget>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub deadline: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub internal: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Base {
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub command: Vec<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Touch {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Disclosure {
    Public,
    Private,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reward {
    pub amount: String,
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub tokens: u64,
}

impl Task {
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let value: Value = serde_json::from_str(text)?;
        jcs::integers_only(&value)?;
        let task: Task = check::typed(value)?;
        task.validate()?;
        Ok(task)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.task != 1 {
            return Err(Error::field("task", "must be 1"));
        }
        check::length("id", &self.id, 1, 200)?;
        if self.attempt < 1 {
            return Err(Error::field("attempt", "must be at least 1"));
        }
        if !check::owner_name(&self.repo) {
            return Err(Error::field("repo", "must be OWNER/NAME"));
        }
        check::length("base.ref", &self.base.git_ref, 1, 255)?;
        check::sha("base.commit", &self.base.commit)?;
        check::length("brief", &self.brief, 1, 100_000)?;
        if self.acceptance.is_empty() || self.acceptance.len() > 100 {
            return Err(Error::field("acceptance", "must have 1 to 100 items"));
        }
        let mut seen = HashSet::new();
        for (i, item) in self.acceptance.iter().enumerate() {
            check::length(&format!("acceptance.{i}.id"), &item.id, 1, 100)?;
            check::length(&format!("acceptance.{i}.text"), &item.text, 1, 2000)?;
            if !seen.insert(item.id.as_str()) {
                return Err(Error::field(
                    format!("acceptance.{i}.id"),
                    format!("{} appears twice", item.id),
                ));
            }
        }
        if self.checks.len() > 100 {
            return Err(Error::field("checks", "must have at most 100 items"));
        }
        let mut seen = HashSet::new();
        for (i, item) in self.checks.iter().enumerate() {
            check::length(&format!("checks.{i}.id"), &item.id, 1, 100)?;
            if !seen.insert(item.id.as_str()) {
                return Err(Error::field(
                    format!("checks.{i}.id"),
                    format!("{} appears twice", item.id),
                ));
            }
            if item.command.is_empty() || item.command.len() > 200 {
                return Err(Error::field(
                    format!("checks.{i}.command"),
                    "must have 1 to 200 arguments",
                ));
            }
            for (j, arg) in item.command.iter().enumerate() {
                check::length(&format!("checks.{i}.command.{j}"), arg, 0, 4000)?;
            }
            if let Some(cwd) = &item.cwd {
                check::length(&format!("checks.{i}.cwd"), cwd, 0, 500)?;
                if !check::relative_inside(cwd) {
                    return Err(Error::field(
                        format!("checks.{i}.cwd"),
                        "must be relative to the repo root, without ..",
                    ));
                }
            }
        }
        if self.touch.allow.is_empty() {
            return Err(Error::field("touch.allow", "must have at least 1 item"));
        }
        for (name, globs) in [("allow", &self.touch.allow), ("deny", &self.touch.deny)] {
            if globs.len() > 200 {
                return Err(Error::field(
                    format!("touch.{name}"),
                    "must have at most 200 items",
                ));
            }
            for (i, glob) in globs.iter().enumerate() {
                check::length(&format!("touch.{name}.{i}"), glob, 1, 500)?;
            }
        }
        check::length("class", &self.class, 1, 100)?;
        if let Some(reward) = &self.reward {
            if !amount(&reward.amount) {
                return Err(Error::field(
                    "reward.amount",
                    "must be a decimal string such as 150.00",
                ));
            }
            if !currency(&reward.currency) {
                return Err(Error::field(
                    "reward.currency",
                    "must be 2 to 10 uppercase letters or digits",
                ));
            }
        }
        if self.budget.as_ref().is_some_and(|b| b.tokens < 1) {
            return Err(Error::field("budget.tokens", "must be at least 1"));
        }
        if let Some(deadline) = &self.deadline {
            check::date_time("deadline", deadline)?;
        }
        Ok(())
    }

    /// `sha256:` and the hex SHA-256 of the task's canonical (RFC 8785) form, `internal` included.
    pub fn id(&self) -> Result<String, Error> {
        jcs::content_id(&serde_json::to_value(self)?)
    }

    /// What an executor receives: the task without `internal`.
    #[must_use]
    pub fn redacted(&self) -> Task {
        Task {
            internal: None,
            ..self.clone()
        }
    }
}

fn amount(s: &str) -> bool {
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    s.len() <= 40
        && match s.split_once('.') {
            Some((whole, frac)) => digits(whole) && digits(frac),
            None => digits(s),
        }
}

fn currency(s: &str) -> bool {
    (2..=10).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base() -> Value {
        json!({
            "task": 1, "id": "T-1", "attempt": 1, "repo": "example/app",
            "base": {"ref": "main", "commit": "3f1c9a0e7b2d4c6f8a1e3b5d7f9c0a2e4b6d8f10"},
            "brief": "do it",
            "acceptance": [{"id": "a1", "text": "works"}],
            "checks": [{"id": "unit", "command": ["true"]}],
            "touch": {"allow": ["src/**"], "deny": []},
            "class": "standard", "disclosure": "public"
        })
    }

    fn parse(v: &Value) -> Result<Task, Error> {
        Task::from_json(&v.to_string())
    }

    #[test]
    fn amounts_and_currencies() {
        for ok in ["0", "150", "150.00", "0.5"] {
            assert!(amount(ok), "{ok}");
        }
        for bad in ["", ".5", "5.", "-1", "1e3", "1,5", "1.2.3"] {
            assert!(!amount(bad), "{bad}");
        }
        assert!(currency("USD") && currency("USDC") && currency("E2"));
        assert!(!currency("usd") && !currency("U") && !currency("ABCDEFGHIJK"));
    }

    #[test]
    fn errors_name_the_field() {
        let mut v = base();
        v["checks"][0]["cwd"] = json!("a/../b");
        let err = parse(&v).unwrap_err().to_string();
        assert_eq!(
            err,
            "checks.0.cwd: must be relative to the repo root, without .."
        );

        let mut v = base();
        v["checks"] = json!([{"id": "u", "command": ["a"]}, {"id": "u", "command": ["b"]}]);
        let err = parse(&v).unwrap_err().to_string();
        assert_eq!(err, "checks.1.id: u appears twice");

        let mut v = base();
        v["base"]["commit"] = json!("ABC");
        let err = parse(&v).unwrap_err().to_string();
        assert_eq!(
            err,
            "base.commit: must be 40 or 64 lowercase hex characters"
        );

        let mut v = base();
        v["touch"]["extra"] = json!(1);
        let err = parse(&v).unwrap_err().to_string();
        assert!(
            err.starts_with("touch.extra: unknown field `extra`"),
            "{err}"
        );

        let mut v = base();
        v["internal"] = json!({"score": 1.5});
        let err = parse(&v).unwrap_err().to_string();
        assert_eq!(err, "internal.score: must be an integer");
    }

    #[test]
    fn id_covers_internal_and_redaction_drops_it() {
        let plain = parse(&base()).unwrap();
        let mut v = base();
        v["internal"] = json!({"note": "n"});
        let full = parse(&v).unwrap();

        assert_ne!(plain.id().unwrap(), full.id().unwrap());
        assert_eq!(full.redacted(), plain);
        assert_eq!(full.redacted().id().unwrap(), plain.id().unwrap());
        assert!(full.id().unwrap().starts_with("sha256:"));
    }

    #[test]
    fn id_ignores_key_order_and_whitespace() {
        let a = parse(&base()).unwrap();
        let text = serde_json::to_string_pretty(&base()).unwrap();
        let reordered: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            Task::from_json(&reordered.to_string())
                .unwrap()
                .id()
                .unwrap(),
            a.id().unwrap()
        );
    }
}
