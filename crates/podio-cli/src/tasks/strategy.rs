//! Strategies (RFC-6 section 1): resolved from the scope's `strategies.<name>.*` config keys.

use std::time::Duration;

use serde_json::{Map, Value};

use super::review::{self, Trust};
use crate::settings::{self, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Subagent,
    Outsourced,
    Command,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Subagent => "subagent",
            Kind::Outsourced => "outsourced",
            Kind::Command => "command",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TaskMarket {
    pub cli: Vec<String>,
    pub network: String,
    pub duration: u64,
    pub runner_cap: Option<String>,
    pub evaluator: Option<String>,
    pub project: Option<u64>,
    pub review_reward: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Provider {
    TaskMarket(TaskMarket),
    Command(Vec<String>),
}

impl Provider {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Provider::TaskMarket(_) => "taskmarket",
            Provider::Command(_) => "command",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Strategy {
    pub name: String,
    pub kind: Kind,
    /// `receipts` or `review`.
    pub trust: String,
    /// None for `subagent`, which runs on the scope's own machines.
    pub provider: Option<Provider>,
    pub timeout: Duration,
    /// The trust floors; read only for a strategy that settles by review.
    pub floors: Trust,
}

fn valid_name(name: &str) -> bool {
    name.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub(super) fn value(meta: &Map<String, Value>, name: &str, field: &str) -> Result<Value, String> {
    let r = settings::resolve(&format!("strategies.{name}.{field}"), None, meta)?;
    if r.invalid {
        return Err(r.problems.join("; "));
    }
    Ok(r.value)
}

fn words(v: &Value) -> Option<Vec<String>> {
    v.as_array()?
        .iter()
        .map(|x| x.as_str().map(str::to_string))
        .collect()
}

/// The strategy `name`, from the scope's config, or the built-in one of that name.
pub(crate) fn resolve(name: &str, meta: &Map<String, Value>) -> Result<Strategy, String> {
    if !valid_name(name) {
        return Err(format!(
            "strategy {name:?}: lowercase letters, digits, - and _"
        ));
    }
    let kind = match value(meta, name, "kind")?.as_str() {
        Some("subagent") => Kind::Subagent,
        Some("outsourced") => Kind::Outsourced,
        Some("command") => Kind::Command,
        _ if name == "subagent" => Kind::Subagent,
        _ if name == "outsourced" => Kind::Outsourced,
        _ => {
            return Err(format!(
                "no strategy named {name}: subagent and outsourced are built in; \
                 configure another with `podio config set strategies.{name}.kind <kind>`"
            ))
        }
    };
    let secs = value(meta, name, "timeout")?.as_u64().unwrap_or(300);
    let command = || -> Result<Vec<String>, String> {
        words(&value(meta, name, "command")?).ok_or_else(|| {
            format!("strategy {name} needs strategies.{name}.command, the adapter program")
        })
    };
    let (trust, provider) = match kind {
        Kind::Subagent => ("receipts".to_string(), None),
        Kind::Command => {
            let trust = value(meta, name, "trust.rule")?
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| {
                    format!(
                        "strategy {name} is kind command and needs strategies.{name}.trust.rule"
                    )
                })?;
            (trust, Some(Provider::Command(command()?)))
        }
        Kind::Outsourced => {
            let provider = if value(meta, name, "provider")?.as_str() == Some("command") {
                Provider::Command(command()?)
            } else {
                let duration = match settings::duration(&value(meta, name, "duration")?, false) {
                    Some(Span::Secs(s)) => s,
                    _ => 72 * 3600,
                };
                Provider::TaskMarket(TaskMarket {
                    cli: words(&value(meta, name, "cli")?)
                        .unwrap_or_else(|| vec!["taskmarket".into()]),
                    network: value(meta, name, "network")?
                        .as_str()
                        .unwrap_or("base-sepolia")
                        .to_string(),
                    duration,
                    runner_cap: value(meta, name, "spend.runner_cap")?
                        .as_str()
                        .map(str::to_string),
                    evaluator: value(meta, name, "evaluator")?.as_str().map(str::to_string),
                    project: value(meta, name, "project")?.as_u64(),
                    review_reward: value(meta, name, "review_reward")?
                        .as_str()
                        .map(str::to_string),
                })
            };
            ("review".to_string(), Some(provider))
        }
    };
    let floors = if trust == "review" {
        review::trust(meta, name)?
    } else {
        Trust::default()
    };
    Ok(Strategy {
        name: name.to_string(),
        kind,
        trust,
        provider,
        timeout: Duration::from_secs(secs),
        floors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meta(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn built_ins_need_no_config() {
        let s = resolve("outsourced", &Map::new()).unwrap();
        assert_eq!(s.kind, Kind::Outsourced);
        assert_eq!(s.trust, "review");
        assert_eq!(
            s.provider,
            Some(Provider::TaskMarket(TaskMarket {
                cli: vec!["taskmarket".into()],
                network: "base-sepolia".into(),
                duration: 72 * 3600,
                runner_cap: None,
                evaluator: None,
                project: None,
                review_reward: None,
            }))
        );
        assert_eq!(s.timeout, Duration::from_secs(300));
        let s = resolve("subagent", &Map::new()).unwrap();
        assert_eq!((s.kind, s.provider), (Kind::Subagent, None));
    }

    #[test]
    fn configured_strategies() {
        let m = meta(json!({"strategies": {
            "tm": {"kind": "outsourced", "network": "base", "cli": ["node", "/x/index.js"],
                   "duration": "2h", "timeout": 30, "spend": {"runner_cap": "5"},
                   "evaluator": "0x701fd04fF67044b25941C4a2af62AbC33F118e73",
                   "project": 42, "review_reward": "0.2"},
            "other": {"kind": "outsourced", "provider": "command", "command": ["adapter", "-v"]},
            "mine": {"kind": "command", "command": ["run-it"], "trust": "receipts"},
            "broken": {"kind": "command", "command": ["run-it"]},
            "badnet": {"kind": "outsourced", "network": 5},
            "badeval": {"kind": "outsourced", "evaluator": "0x12"},
            "badproject": {"kind": "outsourced", "project": 0}
        }}));
        let tm = resolve("tm", &m).unwrap();
        assert_eq!(tm.timeout, Duration::from_secs(30));
        assert_eq!(
            tm.provider,
            Some(Provider::TaskMarket(TaskMarket {
                cli: vec!["node".into(), "/x/index.js".into()],
                network: "base".into(),
                duration: 7200,
                runner_cap: Some("5".into()),
                evaluator: Some("0x701fd04fF67044b25941C4a2af62AbC33F118e73".into()),
                project: Some(42),
                review_reward: Some("0.2".into()),
            }))
        );
        assert_eq!(
            resolve("other", &m).unwrap().provider,
            Some(Provider::Command(vec!["adapter".into(), "-v".into()]))
        );
        let mine = resolve("mine", &m).unwrap();
        assert_eq!(
            (mine.kind, mine.trust.as_str()),
            (Kind::Command, "receipts")
        );
        assert!(resolve("broken", &m).unwrap_err().contains("trust"));
        assert!(resolve("badnet", &m).unwrap_err().contains("network"));
        assert!(resolve("badeval", &m).unwrap_err().contains("evaluator"));
        assert!(resolve("badproject", &m).unwrap_err().contains("project"));
        assert!(resolve("nope", &m)
            .unwrap_err()
            .contains("no strategy named nope"));
        assert!(resolve("a.b", &m).is_err());
    }
}
