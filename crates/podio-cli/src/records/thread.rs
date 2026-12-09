use podio_state::Collection;
use serde_json::Value;

use super::common::{out, Res};
use crate::scope::Ctx;

#[derive(clap::Subcommand)]
pub enum Verb {
    /// The roster.
    List,
}

pub fn run(verb: Verb, ctx: &Ctx) -> Res {
    match verb {
        Verb::List => {
            let docs = super::read(ctx)?.list(Collection::Threads)?;
            out(&Value::Array(docs));
            Ok(())
        }
    }
}
