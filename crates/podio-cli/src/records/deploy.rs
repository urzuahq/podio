use podio_state::Collection;
use serde_json::Value;

use super::common::{out, Res};
use crate::scope::Ctx;

#[derive(clap::Subcommand)]
pub enum Verb {
    /// The deploy queue; unfinished deploys unless --all.
    List {
        #[arg(long)]
        all: bool,
    },
}

pub fn run(verb: Verb, ctx: &Ctx) -> Res {
    match verb {
        Verb::List { all } => {
            let docs = super::read(ctx)?.list(Collection::Deploys)?;
            let docs: Vec<Value> = docs
                .into_iter()
                .filter(|d| {
                    all || matches!(
                        super::common::text(d, "state"),
                        Some("queued" | "waiting" | "deploying")
                    )
                })
                .collect();
            out(&Value::Array(docs));
            Ok(())
        }
    }
}
