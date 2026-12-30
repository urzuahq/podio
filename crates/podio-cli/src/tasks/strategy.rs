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
    /// Hours after the evaluator's verdict before it can be finalized; None is the market's default.
    pub appeal_window: Option<String>,
    pub project: Option<u64>,
    pub review_reward: Option<String>,
    /// The most review rounds of a project run's review loop; 0 runs one review, with no loop.
    pub max_rounds: u64,
    /// The share of the reward, in basis points, a rejected delivery pays its worker in a loop.
    pub reject_fee_bps: u64,
    /// The loop chains a fresh work task once one runs out of revisions, instead of refunding.
    pub new_task: bool,
    /// Competing entries a ranked run asks for before its ranking review; None runs no ranking.
    pub entries: Option<u64>,
    /// Whole hours the entries step stays open.
    pub entries_hours: u64,
}

/// The rounds one work task takes on Task Market: its terms allow 2 revisions.
pub(crate) const ROUNDS_PER_TASK: u64 = 3;

impl TaskMarket {
    /// The rewards a loop's worst case counts: one, or one per round when it chains work tasks,
    /// as the market's own worst case does, so a dispatch podio accepts the market runs.
    pub(crate) fn rewards(&self) -> u64 {
        if self.new_task {
            self.max_rounds.max(1)
        } else {
            1
        }
    }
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

/// Whether rewards on `network` are test money. One podio doesn't know is taken for real.
pub(crate) fn is_test_network(network: &str) -> bool {
    ["-sepolia", "-testnet", "-devnet"]
        .iter()
        .any(|end| network.ends_with(end))
}

/// Which network a strategy's Task Market provider runs on.
#[derive(Debug, Clone, Copy)]
pub(crate) enum On<'a> {
    /// A dispatch: `--network`, else the scope's `strategies.<name>.network`; refused without one
    /// or when it has no block.
    Dispatch(Option<&'a str>),
    /// A dispatched task: the network its row is pinned to, whatever the config says now.
    Pinned(&'a str),
}

fn block<'a>(meta: &'a Map<String, Value>, name: &str, network: &str) -> Option<&'a Value> {
    meta.get("strategies")?
        .get(name)?
        .get("networks")?
        .get(network)
        .filter(|b| b.is_object())
}

/// A per-network key (`project`, `evaluator`, `review_reward`, `spend.*`) for `network`: its
/// block when it has one, which wins over the flat keys; else the flat keys.
pub(crate) fn per_network(
    meta: &Map<String, Value>,
    name: &str,
    network: Option<&str>,
    field: &str,
) -> Result<Value, String> {
    match network {
        Some(n) if block(meta, name, n).is_some() => {
            value(meta, name, &format!("networks.{n}.{field}"))
        }
        _ => value(meta, name, field),
    }
}

/// The network a row was dispatched on: its pin, or for a row written before the pin, its
/// dispatch's `market.network`, else the scope's network now, else `base-sepolia`, which is what
/// the provider ran such a row on. None for a row no Task Market provider ran.
pub(crate) fn pinned_network(row: &Value, meta: &Map<String, Value>) -> Option<String> {
    if let Some(n) = row["network"].as_str() {
        return Some(n.to_string());
    }
    if row["provider"] != "taskmarket" {
        return None;
    }
    if let Some(n) = row["market"]["network"].as_str() {
        return Some(n.to_string());
    }
    let name = row["executor"].as_str().unwrap_or_default();
    Some(
        value(meta, name, "network")
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "base-sepolia".into()),
    )
}

/// The strategy a dispatched task's row runs under, on the network and project the row pins.
pub(crate) fn for_row(row: &Value, meta: &Map<String, Value>) -> Result<Strategy, String> {
    let name = row["executor"].as_str().unwrap_or_default();
    let network = pinned_network(row, meta).unwrap_or_default();
    let mut s = resolve(name, meta, On::Pinned(&network))?;
    if let (Some(Provider::TaskMarket(tm)), Some(project)) = (&mut s.provider, row.get("project")) {
        tm.project = project.as_u64();
    }
    Ok(s)
}

fn network_for(meta: &Map<String, Value>, name: &str, on: On<'_>) -> Result<String, String> {
    let scope = value(meta, name, "network")?.as_str().map(str::to_string);
    let chosen = match on {
        On::Pinned(n) => return Ok(n.to_string()),
        On::Dispatch(n) => n.map(str::to_string).or_else(|| scope.clone()),
    };
    let network = chosen.ok_or_else(|| {
        format!("strategy {name} names no network: pass --network or set strategies.{name}.network")
    })?;
    if block(meta, name, &network).is_none() && scope.as_deref() != Some(network.as_str()) {
        return Err(format!(
            "strategy {name} has no block for network {network}: set strategies.{name}.networks.{network}.*"
        ));
    }
    Ok(network)
}

fn appeal_window(
    v: &Value,
    name: &str,
    network: &str,
    evaluator: bool,
) -> Result<Option<String>, String> {
    let key = format!("strategies.{name}.networks.{network}.appeal_window");
    // The checked value is what's sent: f64 Display is plain decimal (24.0 prints 24).
    let hours = match v {
        Value::Null => return Ok(None),
        Value::String(s) => s.parse::<f64>().map(|h| h.to_string()).unwrap_or_default(),
        Value::Number(n) => n.as_f64().map(|h| h.to_string()).unwrap_or_default(),
        _ => String::new(),
    };
    if !settings::is_hours(v) {
        return Err(format!(
            "{key} is {v}: expected a number of hours from one second up to 720, such as 24 or 0.1"
        ));
    }
    if !evaluator {
        return Err(format!(
            "{key} is set but the network names no evaluator: the appeal window only applies to an \
             evaluator's verdict; set strategies.{name}.networks.{network}.evaluator or unset {key}"
        ));
    }
    Ok(Some(hours))
}

/// The strategy `name`, from the scope's config, or the built-in one of that name.
pub(crate) fn resolve(
    name: &str,
    meta: &Map<String, Value>,
    on: On<'_>,
) -> Result<Strategy, String> {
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
                let network = network_for(meta, name, on)?;
                let net = |field: &str| per_network(meta, name, Some(&network), field);
                let text = |v: Value| v.as_str().map(str::to_string);
                let cli = match block(meta, name, &network) {
                    Some(_) => words(&net("cli")?),
                    None => None,
                };
                let cli = match cli {
                    Some(c) => Some(c),
                    None => words(&value(meta, name, "cli")?),
                };
                let evaluator = text(net("evaluator")?);
                let appeal_window = match block(meta, name, &network) {
                    Some(_) => appeal_window(
                        &value(meta, name, &format!("networks.{network}.appeal_window"))?,
                        name,
                        &network,
                        evaluator.is_some(),
                    )?,
                    None => None,
                };
                Provider::TaskMarket(TaskMarket {
                    cli: cli.unwrap_or_else(|| vec!["taskmarket".into()]),
                    duration,
                    runner_cap: text(net("spend.runner_cap")?),
                    evaluator,
                    appeal_window,
                    project: net("project")?.as_u64(),
                    review_reward: text(net("review_reward")?),
                    max_rounds: value(meta, name, "review_loop.max_rounds")?
                        .as_u64()
                        .unwrap_or(0),
                    reject_fee_bps: value(meta, name, "review_loop.reject_fee_bps")?
                        .as_u64()
                        .unwrap_or(2000),
                    new_task: value(meta, name, "review_loop.on_exhausted")? == "new_task",
                    entries: value(meta, name, "entries")?.as_u64(),
                    entries_hours: value(meta, name, "entries_hours")?.as_u64().unwrap_or(1),
                    network,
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

    const D: On<'static> = On::Dispatch(None);

    #[test]
    fn built_ins_need_no_config_but_a_market_needs_a_network() {
        let r = resolve("outsourced", &Map::new(), D).unwrap_err();
        assert!(r.contains("names no network"), "{r}");
        let s = resolve("outsourced", &Map::new(), On::Pinned("base-sepolia")).unwrap();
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
                appeal_window: None,
                project: None,
                review_reward: None,
                max_rounds: 0,
                reject_fee_bps: 2000,
                new_task: false,
                entries: None,
                entries_hours: 1,
            }))
        );
        assert_eq!(s.timeout, Duration::from_secs(300));
        let s = resolve("subagent", &Map::new(), D).unwrap();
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
            "badeval": {"kind": "outsourced", "network": "base", "evaluator": "0x12"},
            "badproject": {"kind": "outsourced", "network": "base", "project": 0}
        }}));
        let tm = resolve("tm", &m, D).unwrap();
        assert_eq!(tm.timeout, Duration::from_secs(30));
        assert_eq!(
            tm.provider,
            Some(Provider::TaskMarket(TaskMarket {
                cli: vec!["node".into(), "/x/index.js".into()],
                network: "base".into(),
                duration: 7200,
                runner_cap: Some("5".into()),
                evaluator: Some("0x701fd04fF67044b25941C4a2af62AbC33F118e73".into()),
                appeal_window: None,
                project: Some(42),
                review_reward: Some("0.2".into()),
                max_rounds: 0,
                reject_fee_bps: 2000,
                new_task: false,
                entries: None,
                entries_hours: 1,
            }))
        );
        assert_eq!(
            resolve("other", &m, D).unwrap().provider,
            Some(Provider::Command(vec!["adapter".into(), "-v".into()]))
        );
        let mine = resolve("mine", &m, D).unwrap();
        assert_eq!(
            (mine.kind, mine.trust.as_str()),
            (Kind::Command, "receipts")
        );
        assert!(resolve("broken", &m, D).unwrap_err().contains("trust"));
        assert!(resolve("badnet", &m, D).unwrap_err().contains("network"));
        assert!(resolve("badeval", &m, D).unwrap_err().contains("evaluator"));
        assert!(resolve("badproject", &m, D)
            .unwrap_err()
            .contains("project"));
        assert!(resolve("nope", &m, D)
            .unwrap_err()
            .contains("no strategy named nope"));
        assert!(resolve("a.b", &m, D).is_err());
    }

    #[test]
    fn an_appeal_window_needs_a_positive_number_and_an_evaluator() {
        let ev = "0x701fd04fF67044b25941C4a2af62AbC33F118e73";
        let with = |block: Value| {
            meta(json!({"strategies": {"tm": {
                "kind": "outsourced", "network": "base", "networks": {"base": block}
            }}}))
        };
        let window = |block: Value| resolve("tm", &with(block), D).map(|s| market(s).appeal_window);
        assert_eq!(window(json!({"evaluator": ev})), Ok(None));
        assert_eq!(
            window(json!({"evaluator": ev, "appeal_window": "0.1"})),
            Ok(Some("0.1".into()))
        );
        assert_eq!(
            window(json!({"evaluator": ev, "appeal_window": 2})),
            Ok(Some("2".into()))
        );
        assert_eq!(
            window(json!({"evaluator": ev, "appeal_window": 24.0})),
            Ok(Some("24".into()))
        );
        assert_eq!(
            window(json!({"evaluator": ev, "appeal_window": 0.0005})),
            Ok(Some("0.0005".into()))
        );
        assert_eq!(
            window(json!({"evaluator": ev, "appeal_window": "720.00000000000000000001"})),
            Ok(Some("720".into()))
        );
        assert_eq!(
            window(json!({"evaluator": ev, "appeal_window": 720})),
            Ok(Some("720".into()))
        );
        for bad in [
            json!(721),
            json!(0.000_000_1),
            json!("0.0000000001"),
            json!("720.5"),
            json!("0"),
            json!(0),
            json!("-1"),
            json!("soon"),
            json!(true),
        ] {
            let r = window(json!({"evaluator": ev, "appeal_window": bad})).unwrap_err();
            assert!(r.contains("number of hours from one second"), "{bad}: {r}");
        }
        let r = window(json!({"appeal_window": "0.1"})).unwrap_err();
        assert!(r.contains("names no evaluator"), "{r}");
    }

    fn gated() -> Map<String, Value> {
        meta(json!({"strategies": {"taskmarket-review-gated": {
            "kind": "outsourced", "cli": ["tm"], "network": "tempo-testnet",
            "project": 9, "review_reward": "9", "spend": {"runner_cap": "9", "budget": "99"},
            "networks": {
                "tempo-testnet": {"project": 80, "review_reward": "1", "evaluator": null,
                                  "spend": {"runner_cap": "1", "budget": "5"}},
                "base": {"project": 3, "review_reward": "0.5", "cli": ["tm-base"],
                         "spend": {"runner_cap": "2", "budget": "10"}}
            }
        }}}))
    }

    fn market(s: Strategy) -> TaskMarket {
        match s.provider {
            Some(Provider::TaskMarket(tm)) => tm,
            p => panic!("not a market: {p:?}"),
        }
    }

    #[test]
    fn a_network_block_wins_over_the_flat_keys() {
        let m = gated();
        let tm = market(resolve("taskmarket-review-gated", &m, D).unwrap());
        assert_eq!(
            tm,
            TaskMarket {
                cli: vec!["tm".into()],
                network: "tempo-testnet".into(),
                duration: 72 * 3600,
                runner_cap: Some("1".into()),
                evaluator: None,
                appeal_window: None,
                project: Some(80),
                review_reward: Some("1".into()),
                max_rounds: 0,
                reject_fee_bps: 2000,
                new_task: false,
                entries: None,
                entries_hours: 1,
            }
        );
        assert_eq!(
            per_network(
                &m,
                "taskmarket-review-gated",
                Some("tempo-testnet"),
                "spend.budget"
            )
            .unwrap(),
            json!("5")
        );
        let tm =
            market(resolve("taskmarket-review-gated", &m, On::Dispatch(Some("base"))).unwrap());
        assert_eq!(
            (tm.network.as_str(), tm.project, tm.cli, tm.runner_cap),
            (
                "base",
                Some(3),
                vec!["tm-base".to_string()],
                Some("2".into())
            )
        );
    }

    #[test]
    fn a_dispatch_refuses_a_network_without_a_block() {
        let m = gated();
        let r = resolve("taskmarket-review-gated", &m, On::Dispatch(Some("solana"))).unwrap_err();
        assert!(r.contains("no block for network solana"), "{r}");
        let flat = meta(json!({"strategies": {"tm": {"kind": "outsourced", "project": 4}}}));
        let r = resolve("tm", &flat, On::Dispatch(Some("base"))).unwrap_err();
        assert!(r.contains("no block for network base"), "{r}");
    }

    #[test]
    fn flat_keys_are_the_block_of_the_scopes_network() {
        let m = meta(
            json!({"strategies": {"tm": {"kind": "outsourced", "network": "base",
            "project": 4, "spend": {"runner_cap": "3", "budget": "7"}}}}),
        );
        let tm = market(resolve("tm", &m, D).unwrap());
        assert_eq!((tm.network.as_str(), tm.project), ("base", Some(4)));
        assert_eq!(tm.runner_cap.as_deref(), Some("3"));
        assert_eq!(
            per_network(&m, "tm", Some("base"), "spend.budget").unwrap(),
            json!("7")
        );
    }

    #[test]
    fn a_row_runs_on_the_network_and_project_it_was_dispatched_with() {
        let m = gated();
        let row = json!({"executor": "taskmarket-review-gated", "provider": "taskmarket",
                         "network": "base", "project": 3});
        let tm = market(for_row(&row, &m).unwrap());
        assert_eq!((tm.network.as_str(), tm.project), ("base", Some(3)));
        let row = json!({"executor": "taskmarket-review-gated", "provider": "taskmarket",
                         "network": "tempo-testnet", "project": 79});
        let tm = market(for_row(&row, &m).unwrap());
        assert_eq!(
            (tm.network.as_str(), tm.project),
            ("tempo-testnet", Some(79)),
            "the row's project, not the block's"
        );
    }

    #[test]
    fn a_row_from_before_the_pin_reads_the_network_it_ran_on() {
        let m = meta(json!({"strategies": {"tm": {"kind": "outsourced", "network": "base"}}}));
        let row = |market: Value| json!({"executor": "tm", "provider": "taskmarket", "project": null, "market": market});
        assert_eq!(
            pinned_network(&row(json!({"network": "tempo"})), &m).as_deref(),
            Some("tempo"),
            "its dispatch's market.network"
        );
        assert_eq!(
            pinned_network(&row(json!({"state": "open"})), &m).as_deref(),
            Some("base"),
            "the scope's network, as the provider read it on every call"
        );
        assert_eq!(
            pinned_network(&row(json!({})), &Map::new()).as_deref(),
            Some("base-sepolia"),
            "the provider's network when the scope named none"
        );
        let unset = meta(json!({"strategies": {"tm": {"kind": "outsourced"}}}));
        let tm = market(for_row(&row(json!({})), &unset).unwrap());
        assert_eq!(tm.network, "base-sepolia");
        let cmd = json!({"executor": "x", "provider": "command"});
        assert_eq!(pinned_network(&cmd, &m), None);
    }
}
