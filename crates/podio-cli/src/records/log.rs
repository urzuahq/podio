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
    let mut rows: Vec<_> = store
        .events(None, after)?
        .into_iter()
        .filter(|e| since_ts.is_none_or(|s| e.ts.as_str() >= s))
        .filter(|e| pattern.as_ref().is_none_or(|p| like(p, &e.kind)))
        .filter(|e| actor.as_ref().is_none_or(|x| &e.actor == x))
        .filter(|e| {
            domain.as_ref().is_none_or(|d| {
                e.key.as_deref() == Some(d.as_str()) || e.actor == format!("domain/{d}")
            })
        })
        .collect();
    if let Ok(limit) = usize::try_from(a.limit) {
        let skip = rows.len().saturating_sub(limit);
        rows.drain(..skip);
    }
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
        let payload = dumps(&e.payload);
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
            e.key.as_deref().filter(|k| !k.is_empty()).unwrap_or("-"),
            payload
        );
    }
    Ok(())
}

/// `SQLite` `LIKE`: `%` any run, `_` any one character, ASCII letters without case.
fn like(pattern: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('%', rest)) => (0..=t.len()).any(|i| go(rest, &t[i..])),
            Some((c, rest)) => t.split_first().is_some_and(|(x, tail)| {
                (*c == '_' || c.eq_ignore_ascii_case(x)) && go(rest, tail)
            }),
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    go(&p, &t)
}

#[cfg(test)]
mod tests {
    use super::like;

    #[test]
    fn like_matches_prefixes() {
        assert!(like("merge.%", "merge.done"));
        assert!(like("MERGE%", "merge.done"));
        assert!(!like("merge.%", "approve.done"));
        assert!(like("a_c%", "abcd"));
    }
}
