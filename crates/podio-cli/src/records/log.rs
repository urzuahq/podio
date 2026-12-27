use std::io::{self, BufWriter, Write};

use crate::outside;
use podio_state::{Error, Event};
use serde_json::json;

use super::clock;
use super::common::{die, dumps, repr, Res};
use crate::scope::Ctx;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// An event id (events after it) or an RFC 3339 time (events at or after it).
    #[arg(long)]
    since: Option<String>,
    /// An event id or an RFC 3339 time: only events before it.
    #[arg(long)]
    until: Option<String>,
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

enum Bound {
    Id(i64),
    Time(String),
}

impl Bound {
    fn read(s: &str) -> Res<Bound> {
        if s.bytes().all(|c| c.is_ascii_digit()) {
            return Ok(Bound::Id(s.parse().unwrap_or(i64::MAX)));
        }
        match clock::parse(s) {
            Some(t) => Ok(Bound::Time(clock::iso(t))),
            None => die(format!("invalid isoformat string: {}", repr(s))),
        }
    }

    fn id(&self) -> Option<i64> {
        match self {
            Bound::Id(n) => Some(*n),
            Bound::Time(_) => None,
        }
    }

    fn time(&self) -> Option<&str> {
        match self {
            Bound::Id(_) => None,
            Bound::Time(t) => Some(t),
        }
    }
}

pub(super) fn run(a: Args, ctx: &Ctx) -> Res {
    let store = super::read(ctx)?;
    let nz = |o: &Option<String>| o.clone().filter(|s| !s.is_empty());
    let (kind, actor, domain) = (nz(&a.kind), nz(&a.actor), nz(&a.domain));
    let since = nz(&a.since).map(|s| Bound::read(&s)).transpose()?;
    let until = nz(&a.until).map(|s| Bound::read(&s)).transpose()?;
    let pattern = kind.map(|k| format!("{}%", k.trim_end_matches('*')));
    let filter = podio_state::EventFilter {
        after: since.as_ref().and_then(Bound::id).unwrap_or(0),
        before: until.as_ref().and_then(Bound::id),
        since_ts: since.as_ref().and_then(Bound::time),
        until_ts: until.as_ref().and_then(Bound::time),
        kind_like: pattern.as_deref(),
        actor: actor.as_deref(),
        domain: domain.as_deref(),
    };
    let limit = usize::try_from(a.limit).ok();
    let width = usize::try_from(a.width).unwrap_or(0);
    let mut to = BufWriter::new(io::stdout().lock());
    let mut print = || -> Res {
        if a.json {
            let mut sep = "[";
            store.each_event(&filter, limit, |e| {
                let row = json!({"id": e.id, "ts": e.ts, "actor": e.actor, "kind": e.kind,
                       "key": e.key, "payload": e.payload});
                write!(to, "{sep}{}", outside::json(&dumps(&row)))?;
                sep = ", ";
                Ok(())
            })?;
            writeln!(to, "{}]", if sep == "[" { "[" } else { "" })?;
        } else {
            store.each_event(&filter, limit, |e| Ok(writeln!(to, "{}", line(&e, width))?))?;
        }
        Ok(to.flush()?)
    };
    match print() {
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        r => r,
    }
}

fn line(e: &Event, width: usize) -> String {
    let mut payload = outside::json(&dumps(&e.payload));
    if payload.chars().count() > width {
        payload = payload.chars().take(width.saturating_sub(1)).collect();
        payload.push('…');
    }
    format!(
        "{} {} {} {} {} {}",
        e.id,
        e.ts,
        e.actor,
        e.kind,
        outside::line(e.key.as_deref().filter(|k| !k.is_empty()).unwrap_or("-")),
        payload
    )
}
