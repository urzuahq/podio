use crate::outside;
use serde_json::{json, Value};

use super::clock;
use super::common::{die, dumps, out, Res};
use crate::scope::Ctx;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// An event id (events after it) or an RFC 3339 time (events at or after it).
    #[arg(long)]
    since: Option<String>,
    /// An event kind prefix, e.g. `merge.`.
    #[arg(long)]
    kind: Option<String>,
    #[arg(long = "actor", id = "event_actor")]
    actor: Option<String>,
    /// Events about or by one domain.
    #[arg(long)]
    domain: Option<String>,
    #[arg(long, default_value_t = 100, allow_hyphen_values = true)]
    limit: i64,
    #[arg(long, default_value_t = 200, allow_hyphen_values = true)]
    width: i64,
    #[arg(long)]
    json: bool,
}

pub(super) fn run(a: Args, ctx: &Ctx) -> Res {
    let store = super::read(ctx)?;
    let nz = |o: &Option<String>| o.clone().filter(|s| !s.is_empty());
    let (since, kind, actor, domain) = (nz(&a.since), nz(&a.kind), nz(&a.actor), nz(&a.domain));
    let mut after = 0;
    let mut since_ts = None;
    if let Some(s) = &since {
        if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
            after = s.parse().unwrap_or(i64::MAX);
        } else {
            if clock::parse(s).is_none() {
                return die(format!(
                    "invalid isoformat string: {}",
                    super::common::repr(s)
                ));
            }
            since_ts = Some(s.as_str());
        }
    }
    let pattern = kind.map(|k| format!("{}%", k.trim_end_matches('*')));
    let filter = podio_state::EventFilter {
        after,
        since_ts,
        kind_like: pattern.as_deref(),
        actor: actor.as_deref(),
        domain: domain.as_deref(),
    };
    let limit = usize::try_from(a.limit).ok();
    let rows = store.events_tail(&filter, limit)?;
    if a.json {
        let rows: Vec<Value> = rows
            .into_iter()
            .map(|e| {
                json!({"id": e.id, "ts": e.ts, "actor": e.actor, "kind": e.kind,
                       "key": e.key, "payload": e.payload})
            })
            .collect();
        out(&Value::Array(rows));
        return Ok(());
    }
    let width = usize::try_from(a.width).unwrap_or(0);
    for e in rows {
        let payload = outside::json(&dumps(&e.payload));
        let payload = if payload.chars().count() <= width {
            payload
        } else {
            let head: String = payload.chars().take(width.saturating_sub(1)).collect();
            format!("{head}…")
        };
        println!(
            "{} {} {} {} {} {}",
            e.id,
            e.ts,
            e.actor,
            e.kind,
            outside::line(e.key.as_deref().filter(|k| !k.is_empty()).unwrap_or("-")),
            payload
        );
    }
    Ok(())
}
