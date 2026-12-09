use podio_state::Collection;
use serde_json::Value;

use super::common::{out, Res};
use super::derive::uncovered_prs;
use crate::scope::Ctx;

#[derive(clap::Subcommand)]
pub enum Verb {
    /// Tracked pull requests.
    List {
        /// Open PRs with no Merge or Approve card.
        #[arg(long)]
        uncovered: bool,
    },
}

pub fn run(verb: Verb, ctx: &Ctx) -> Res {
    match verb {
        Verb::List { uncovered } => {
            let docs = if uncovered {
                let st = super::read(ctx)?.read()?;
                uncovered_prs(&st).into_iter().cloned().collect()
            } else {
                super::read(ctx)?.list(Collection::Prs)?
            };
            out(&Value::Array(docs));
            Ok(())
        }
    }
}
