use podio_state::Collection;
use serde_json::{json, Value};

use super::common::{die, domain_of, find, log_change, now, obj, out, py_str, text, Res};
use crate::scope::Ctx;

const STATES: &str = "('queued', 'waiting', 'deploying', 'done', 'failed', 'rolled-back')";

#[derive(clap::Subcommand)]
pub(crate) enum Verb {
    /// Queue a deploy.
    Request {
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        domain: Option<String>,
        #[arg(long)]
        commits: Option<String>,
        /// How to undo it, or "not possible".
        #[arg(long)]
        rollback: Option<String>,
        #[arg(long)]
        verify: Option<String>,
        /// Who ships it: 'domain' for an ordinary release under release=domain, else the deploy thread.
        #[arg(long)]
        hand: Option<String>,
    },
    /// Move a deploy to a state.
    Set {
        id: String,
        state: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        verified: bool,
    },
    /// The deploy queue; unfinished deploys unless --all.
    List {
        #[arg(long)]
        all: bool,
    },
}

fn opt(v: Option<String>) -> Value {
    v.map_or(Value::Null, Value::from)
}

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    if let Verb::List { all } = verb {
        let docs = super::read(ctx)?.list(Collection::Deploys)?;
        let docs: Vec<Value> = docs
            .into_iter()
            .filter(|d| all || matches!(text(d, "state"), Some("queued" | "waiting" | "deploying")))
            .collect();
        out(&Value::Array(docs));
        return Ok(());
    }
    let result = super::write(ctx, |st, actor| match verb {
        Verb::Request {
            title,
            domain,
            commits,
            rollback,
            verify,
            hand,
        } => {
            let Some(rollback) = rollback.filter(|r| !r.is_empty()) else {
                return die("a deploy request needs --rollback (say 'not possible' if so)");
            };
            let domain = domain.or_else(|| domain_of(actor).map(str::to_string));
            let id = st.next_id();
            let label = title.clone().unwrap_or_else(|| "None".into());
            let mut d = json!({"id": id, "title": opt(title), "domain": opt(domain),
                "commits": opt(commits), "rollback": rollback, "verify": opt(verify),
                "state": "queued", "requested": now()});
            if let Some(h) = hand.filter(|h| !h.is_empty()) {
                obj(&mut d).insert("hand".into(), json!(h));
            }
            st.list_mut(Collection::Deploys).push(d);
            log_change(st, &format!("Deploy requested: {label}."));
            let position = st
                .list(Collection::Deploys)
                .iter()
                .filter(|x| text(x, "state") == Some("queued"))
                .count();
            Ok(json!({"id": id, "position": position}))
        }
        Verb::Set {
            id,
            state,
            tag,
            verified,
        } => {
            let i = find(st, Collection::Deploys, "id", &id, "deploy")?;
            let state = state.unwrap_or_default();
            if ![
                "queued",
                "waiting",
                "deploying",
                "done",
                "failed",
                "rolled-back",
            ]
            .contains(&state.as_str())
            {
                return die(format!("state: one of {STATES}"));
            }
            let active = st
                .list(Collection::Deploys)
                .iter()
                .enumerate()
                .find(|(j, x)| *j != i && text(x, "state") == Some("deploying"));
            if let (true, Some((_, other))) = (state == "deploying", active) {
                return die(format!(
                    "deploy {} is already in progress; one at a time",
                    py_str(other.get("id"))
                ));
            }
            let d = &mut st.list_mut(Collection::Deploys)[i];
            let o = obj(d);
            o.insert("state".into(), json!(state));
            if let Some(tag) = tag.filter(|t| !t.is_empty()) {
                o.insert("tag".into(), json!(tag));
            }
            let finished = ["done", "failed", "rolled-back"].contains(&state.as_str());
            let title = py_str(d.get("title"));
            if finished {
                let o = obj(d);
                o.insert("finished".into(), json!(now()));
                o.insert("verified".into(), json!(verified));
            }
            let snapshot = d.clone();
            if finished {
                let suffix = if verified { " (verified)." } else { "." };
                log_change(st, &format!("Deploy {state}: {title}{suffix}"));
            }
            Ok(snapshot)
        }
        Verb::List { .. } => unreachable!(),
    })?;
    out(&result);
    Ok(())
}
