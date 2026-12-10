use podio_state::Collection;
use serde_json::{json, Map, Value};

use super::clock;
use super::common::{die, find, out, repr, Res};
use crate::scope::Ctx;

#[derive(clap::Subcommand)]
pub(crate) enum Verb {
    /// Add a risk.
    Add {
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        detail: Option<String>,
        #[arg(long, default_value = "medium")]
        level: String,
        #[arg(long)]
        due: Option<String>,
    },
    /// Remove a risk.
    Rm { id: String },
    /// Risks.
    List,
}

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    if let Verb::List = verb {
        out(&Value::Array(super::read(ctx)?.list(Collection::Risks)?));
        return Ok(());
    }
    let result = super::write(ctx, |st, _| match verb {
        Verb::Add {
            title,
            detail,
            level,
            due,
        } => {
            if !["low", "medium", "high"].contains(&level.as_str()) {
                return die("level: one of ('low', 'medium', 'high')");
            }
            if let Some(due) = due.as_deref().filter(|d| !d.is_empty()) {
                if clock::parse(due).is_none() {
                    return die(format!("invalid isoformat string: {}", repr(due)));
                }
            }
            let id = st.next_id();
            let mut r = Map::new();
            r.insert("id".into(), json!(id));
            for (k, v) in [
                ("title", title),
                ("detail", detail),
                ("level", Some(level)),
                ("due", due),
            ] {
                if let Some(v) = v {
                    r.insert(k.into(), json!(v));
                }
            }
            st.list_mut(Collection::Risks).push(Value::Object(r));
            Ok(json!({"id": id}))
        }
        Verb::Rm { id } => {
            let i = find(st, Collection::Risks, "id", &id, "risk")?;
            st.list_mut(Collection::Risks).remove(i);
            Ok(json!({"removed": id}))
        }
        Verb::List => unreachable!(),
    })?;
    out(&result);
    Ok(())
}
