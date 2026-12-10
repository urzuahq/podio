//! Repo config v1, `.podio/config.yml` (spec/repo-config.md).

use std::collections::{BTreeMap, HashSet};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::check::{self, present};
use crate::Error;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoConfig {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub page: Option<Page>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub audit: Option<Audit>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub merge: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub apply: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub merge_approval_checks: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub accept: Option<Accept>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Accept {
    Enabled(bool),
    Rules(AcceptRules),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptRules {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub check: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub prepare: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub from: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub decider: Option<FieldOrMap>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub date: Option<FieldOrMap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum FieldOrMap {
    Field(String),
    ByFolder(BTreeMap<String, String>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Audit {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub strategy: Option<Strategy>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub level: Option<Strategy>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sample: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub classes: Option<BTreeMap<String, ClassStrategy>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub setup: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub adaptive_after: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub trusted_sample: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub timeout: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub git_timeout: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub fetch_timeout: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub unshallow_timeout: Option<u64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub output_tail: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Strategy {
    Trust,
    Sample,
    Adaptive,
    ByClass,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClassStrategy {
    Trust,
    Sample,
    Adaptive,
    Full,
}

impl<'de> Deserialize<'de> for Accept {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::Bool(b) => Ok(Accept::Enabled(b)),
            v @ Value::Object(_) => serde_path_to_error::deserialize(v)
                .map(Accept::Rules)
                .map_err(|e| D::Error::custom(format!("{}: {}", e.path(), e.inner()))),
            _ => Err(D::Error::custom("must be true, false or an object")),
        }
    }
}

impl<'de> Deserialize<'de> for FieldOrMap {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(s) => Ok(FieldOrMap::Field(s)),
            Value::Object(map) => map
                .into_iter()
                .map(|(folder, field)| match field {
                    Value::String(field) => Ok((folder, field)),
                    _ => Err(D::Error::custom(format!(
                        "{folder:?} must map to a field name"
                    ))),
                })
                .collect::<Result<_, _>>()
                .map(FieldOrMap::ByFolder),
            _ => Err(D::Error::custom(
                "must be a field name or a map of folder to field name",
            )),
        }
    }
}

impl RepoConfig {
    pub fn from_yaml(text: &str) -> Result<Self, Error> {
        let value: Value = yaml_serde::from_str(text)?;
        let config: RepoConfig = check::typed(value)?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), Error> {
        let checks = self
            .page
            .as_ref()
            .and_then(|p| p.merge_approval_checks.as_ref());
        for (i, name) in checks.into_iter().flatten().enumerate() {
            check::length(
                &format!("page.merge_approval_checks.{i}"),
                name.trim(),
                1,
                usize::MAX,
            )?;
        }
        if let Some(Page {
            accept: Some(Accept::Rules(rules)),
            ..
        }) = &self.page
        {
            rules.validate()?;
        }
        if let Some(audit) = &self.audit {
            audit.validate()?;
        }
        Ok(())
    }
}

impl AcceptRules {
    fn validate(&self) -> Result<(), Error> {
        if let Some(check) = &self.check {
            check::length("page.accept.check", check, 1, usize::MAX)?;
        }
        if let Some(prepare) = &self.prepare {
            check::length("page.accept.prepare", prepare, 1, usize::MAX)?;
        }
        if let Some(from) = &self.from {
            if from.is_empty() {
                return Err(Error::field(
                    "page.accept.from",
                    "must list at least one status",
                ));
            }
            let mut seen = HashSet::new();
            for (i, status) in from.iter().enumerate() {
                let field = format!("page.accept.from.{i}");
                check::length(&field, status, 1, usize::MAX)?;
                if status == "Accepted" {
                    return Err(Error::field(
                        field,
                        "a record can't be accepted from Accepted",
                    ));
                }
                if !seen.insert(status) {
                    return Err(Error::field(
                        "page.accept.from",
                        format!("{status} appears twice"),
                    ));
                }
            }
        }
        if let Some(decider) = &self.decider {
            decider.validate("page.accept.decider")?;
        }
        if let Some(date) = &self.date {
            date.validate("page.accept.date")?;
        }
        Ok(())
    }
}

impl FieldOrMap {
    fn validate(&self, field: &str) -> Result<(), Error> {
        match self {
            FieldOrMap::Field(name) => header_field(field, name),
            FieldOrMap::ByFolder(map) if map.is_empty() => {
                Err(Error::field(field, "must not be an empty map"))
            }
            FieldOrMap::ByFolder(map) => map
                .iter()
                .try_for_each(|(folder, name)| header_field(&format!("{field}.{folder}"), name)),
        }
    }
}

impl Audit {
    fn validate(&self) -> Result<(), Error> {
        if let Some(sample) = self.sample {
            if !(1..=1000).contains(&sample) {
                return Err(Error::field("audit.sample", "must be between 1 and 1000"));
            }
        }
        if self.classes.as_ref().is_some_and(BTreeMap::is_empty) {
            return Err(Error::field(
                "audit.classes",
                "must name at least one class",
            ));
        }
        if self.strategy.is_some() && self.level.is_some() && self.strategy != self.level {
            return Err(Error::field(
                "audit.level",
                "disagrees with audit.strategy, its old name; set one",
            ));
        }
        if self.strategy.or(self.level) == Some(Strategy::ByClass) && self.classes.is_none() {
            return Err(Error::field(
                "audit.classes",
                "is required when the audit level is by-class",
            ));
        }
        if let Some(setup) = &self.setup {
            check::length("audit.setup", setup, 1, usize::MAX)?;
        }
        for (key, value) in [
            ("adaptive_after", self.adaptive_after),
            ("trusted_sample", self.trusted_sample),
            ("timeout", self.timeout),
            ("git_timeout", self.git_timeout),
            ("fetch_timeout", self.fetch_timeout),
            ("unshallow_timeout", self.unshallow_timeout),
            ("output_tail", self.output_tail),
        ] {
            if value == Some(0) {
                return Err(Error::field(format!("audit.{key}"), "must be at least 1"));
            }
        }
        Ok(())
    }
}

fn header_field(field: &str, name: &str) -> Result<(), Error> {
    let word = |w: &str| {
        let mut b = w.bytes();
        b.next().is_some_and(|c| c.is_ascii_alphabetic())
            && b.all(|c| c.is_ascii_alphanumeric() || c == b'-')
    };
    let ok = match name.split_once(' ') {
        Some((a, b)) => word(a) && word(b),
        None => word(name),
    };
    if ok {
        Ok(())
    } else {
        Err(Error::field(
            field,
            format!("{name:?} is not a header field name"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_fields() {
        for ok in ["Deciders", "Accepted-on", "Accepted By", "a1"] {
            assert!(header_field("f", ok).is_ok(), "{ok}");
        }
        for bad in ["", "1a", "-a", "a  b", "a b c", "a_b", "a ", "Accepted\n"] {
            assert!(header_field("f", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn audit_level_and_its_old_name_must_agree() {
        let both = |l: &str, s: &str| {
            RepoConfig::from_yaml(&format!("audit:\n  level: {l}\n  strategy: {s}\n"))
                .and_then(|c| c.validate())
        };
        assert!(
            both("full", "full").is_ok(),
            "the same level under both names is fine"
        );
        assert!(
            both("full", "trust").is_err(),
            "different levels under the two names"
        );
    }

    #[test]
    fn errors_name_the_field() {
        let err = RepoConfig::from_yaml("page:\n  accept:\n    chek: x\n")
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("page.accept: chek: unknown field `chek`"),
            "{err}"
        );
        let err = RepoConfig::from_yaml("page:\n  accept:\n    decider: null\n")
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("page.accept: decider: must be a field name"),
            "{err}"
        );
        assert!(RepoConfig::from_yaml("").is_err());
        assert!(RepoConfig::from_yaml("page: ~\n").is_err());
        let err = RepoConfig::from_yaml("audit:\n  classes: {guarded: by-class}\n")
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("audit.classes.guarded: unknown variant `by-class`"),
            "{err}"
        );
        let err = RepoConfig::from_yaml("page:\n  accept:\n    decider: \"\"\n")
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("page.accept.decider:"), "{err}");
    }

    #[test]
    fn unknown_top_level_keys_are_allowed() {
        assert!(RepoConfig::from_yaml("other: 1\n").is_ok());
    }
}
