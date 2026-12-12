//! Settlement v1 (spec/settlement.md).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::check::{self, present};
use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settlement {
    pub settlement: u64,
    pub task: String,
    pub agent: Agent,
    pub at: String,
    pub outcome: Outcome,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub summary: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub pr: Option<Pr>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub receipts: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub left: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub needs: Option<Needs>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub review: Option<Review>,
}

/// The review a `done` settles by under the review rule: who reviewed (one `reviewer`, or the
/// `panel` members whose agreement counted), and the submission it chose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reviewer: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub panel: Option<Vec<String>>,
    pub submission: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub key: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Done,
    Partial,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pr {
    pub url: String,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    pub kind: NeedKind,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedKind {
    Access,
    Decision,
    OtherDomain,
    Information,
    Other,
}

impl Settlement {
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let value: serde_json::Value = serde_json::from_str(text)?;
        let settlement: Settlement = check::typed(value)?;
        settlement.validate()?;
        Ok(settlement)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.settlement != 1 {
            return Err(Error::field("settlement", "must be 1"));
        }
        check::length("task", &self.task, 1, 200)?;
        check::length("agent.id", &self.agent.id, 1, 200)?;
        if let Some(model) = &self.agent.model {
            check::length("agent.model", model, 0, 200)?;
        }
        if let Some(key) = &self.agent.key {
            check::ed25519_key("agent.key", key)?;
        }
        check::date_time("at", &self.at)?;
        if let Some(summary) = &self.summary {
            check::length("summary", summary, 1, 2000)?;
        }
        if let Some(pr) = &self.pr {
            if !pr_url(&pr.url) {
                return Err(Error::field(
                    "pr.url",
                    "must be https://github.com/OWNER/NAME/pull/NUMBER",
                ));
            }
            check::sha("pr.head", &pr.head)?;
        }
        if let Some(receipts) = &self.receipts {
            if receipts.len() > 50 {
                return Err(Error::field("receipts", "must have at most 50 items"));
            }
            let mut seen = HashSet::new();
            for (i, id) in receipts.iter().enumerate() {
                if self.review.is_some() && check::receipt_id("receipts", id).is_err() {
                    return Err(Error::field(
                        format!("receipts.{i}"),
                        "must be sha256: and 64 lowercase hex characters; a review settlement needs no receipts, and a market submission id is not a receipt",
                    ));
                }
                check::receipt_id(&format!("receipts.{i}"), id)?;
                if !seen.insert(id) {
                    return Err(Error::field("receipts", format!("{id} appears twice")));
                }
            }
        }
        if let Some(left) = &self.left {
            if left.is_empty() || left.len() > 50 {
                return Err(Error::field("left", "must have 1 to 50 items"));
            }
            for (i, item) in left.iter().enumerate() {
                check::length(&format!("left.{i}"), item, 1, 500)?;
            }
        }
        if let Some(reason) = &self.reason {
            check::length("reason", reason, 1, 2000)?;
        }
        if let Some(needs) = &self.needs {
            check::length("needs.detail", &needs.detail, 1, 2000)?;
        }
        if let Some(review) = &self.review {
            match (&review.reviewer, &review.panel) {
                (Some(reviewer), None) => check::length("review.reviewer", reviewer, 1, 200)?,
                (None, Some(panel)) => {
                    if panel.is_empty() || panel.len() > 10 {
                        return Err(Error::field("review.panel", "must have 1 to 10 items"));
                    }
                    let mut seen = HashSet::new();
                    for (i, member) in panel.iter().enumerate() {
                        check::length(&format!("review.panel.{i}"), member, 1, 200)?;
                        if !seen.insert(member.to_ascii_lowercase()) {
                            return Err(Error::field(
                                "review.panel",
                                format!("{member} appears twice"),
                            ));
                        }
                    }
                }
                _ => {
                    return Err(Error::field(
                        "review",
                        "names exactly one of reviewer and panel",
                    ))
                }
            }
            check::length("review.submission", &review.submission, 1, 200)?;
        }
        self.outcome_rules()
    }

    fn outcome_rules(&self) -> Result<(), Error> {
        let outcome = match self.outcome {
            Outcome::Done => "done",
            Outcome::Partial => "partial",
            Outcome::Blocked => "blocked",
        };
        let (required, forbidden): (Fields<'_>, Fields<'_>) = match self.outcome {
            Outcome::Done => (
                &[
                    ("summary", self.summary.is_some()),
                    ("pr", self.pr.is_some()),
                    ("receipts", self.receipts.is_some() || self.review.is_some()),
                ],
                &[
                    ("left", self.left.is_some()),
                    ("needs", self.needs.is_some()),
                ],
            ),
            Outcome::Partial => (
                &[
                    ("summary", self.summary.is_some()),
                    ("left", self.left.is_some()),
                    ("reason", self.reason.is_some()),
                ],
                &[
                    ("needs", self.needs.is_some()),
                    ("review", self.review.is_some()),
                ],
            ),
            Outcome::Blocked => (
                &[
                    ("reason", self.reason.is_some()),
                    ("needs", self.needs.is_some()),
                ],
                &[
                    ("receipts", self.receipts.is_some()),
                    ("left", self.left.is_some()),
                    ("review", self.review.is_some()),
                ],
            ),
        };
        for (field, present) in required {
            if !present {
                let unless = if *field == "receipts" {
                    ", unless the settlement cites a review"
                } else {
                    ""
                };
                return Err(Error::field(
                    *field,
                    format!("is required when outcome is {outcome}{unless}"),
                ));
            }
        }
        for (field, present) in forbidden {
            if *present {
                return Err(Error::field(
                    *field,
                    format!("is not allowed when outcome is {outcome}"),
                ));
            }
        }
        if self.outcome == Outcome::Done && self.receipts.as_ref().is_some_and(Vec::is_empty) {
            return Err(Error::field(
                "receipts",
                "must have at least one item when outcome is done",
            ));
        }
        Ok(())
    }
}

type Fields<'a> = &'a [(&'a str, bool)];

fn pr_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://github.com/") else {
        return false;
    };
    let Some((repo, number)) = rest.rsplit_once("/pull/") else {
        return false;
    };
    check::owner_name(repo) && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
}

/// A settlement record's id (spec/settlement.md, The settlement receipt): `r_` and the hex of
/// the content id of the record without its `id`.
pub fn record_id(record: &serde_json::Value) -> Result<String, Error> {
    let mut body = record.clone();
    if let Some(m) = body.as_object_mut() {
        m.remove("id");
    }
    let id = crate::jcs::content_id(&body)?;
    Ok(format!("r_{}", id.trim_start_matches("sha256:")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_urls() {
        assert!(pr_url("https://github.com/example/app/pull/42"));
        assert!(!pr_url("https://github.com/example/app/pull/"));
        assert!(!pr_url("https://github.com/example/pull/42"));
        assert!(!pr_url("https://github.com/a/b/c/pull/42"));
        assert!(!pr_url("http://github.com/example/app/pull/42"));
    }

    #[test]
    fn errors_name_the_field() {
        let text = r#"{"settlement":1,"task":"t","agent":{"id":"a","modle":"x"},"at":"2026-12-07T10:42:00Z","outcome":"blocked","reason":"r","needs":{"kind":"other","detail":"d"}}"#;
        let err = Settlement::from_json(text).unwrap_err().to_string();
        assert!(
            err.starts_with("agent.modle: unknown field `modle`"),
            "{err}"
        );

        let text = r#"{"settlement":1,"task":"t","agent":{"id":"a","model":null},"at":"2026-12-07T10:42:00Z","outcome":"blocked","reason":"r","needs":{"kind":"other","detail":"d"}}"#;
        let err = Settlement::from_json(text).unwrap_err().to_string();
        assert!(err.starts_with("agent.model: invalid type: null"), "{err}");
    }

    #[test]
    fn a_review_names_one_reviewer_or_a_panel() {
        let with = |review: &str| {
            Settlement::from_json(&format!(
                r#"{{"settlement":1,"task":"t","agent":{{"id":"a"}},"at":"2026-12-07T10:42:00Z","outcome":"done","summary":"s","pr":{{"url":"https://github.com/example/app/pull/7","head":"9c1f2e3d4b5a69788796a5b4c3d2e1f0a9b8c7d6"}},"review":{review}}}"#
            ))
        };
        assert!(with(r#"{"reviewer":"0xa","submission":"s1"}"#).is_ok());
        let panel = with(r#"{"panel":["0xa","0xb"],"submission":"s1"}"#).unwrap();
        assert_eq!(
            panel.review.unwrap().panel,
            Some(vec!["0xa".to_string(), "0xb".to_string()])
        );
        for bad in [
            r#"{"submission":"s1"}"#,
            r#"{"reviewer":"0xa","panel":["0xb"],"submission":"s1"}"#,
            r#"{"panel":[],"submission":"s1"}"#,
            r#"{"panel":["0xa","0xA"],"submission":"s1"}"#,
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn record_ids_ignore_the_id_field() {
        let a = serde_json::json!({"task": "t", "status": "verified"});
        let mut b = a.clone();
        b["id"] = "r_x".into();
        let id = record_id(&a).unwrap();
        assert_eq!(id, record_id(&b).unwrap());
        assert!(id.starts_with("r_") && id.len() == 66);
    }
}
