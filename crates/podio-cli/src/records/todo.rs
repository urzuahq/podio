use podio_state::Collection;
use serde_json::Value;

use super::common::{out, Res};
use super::derive::todo_open;
use crate::scope::Ctx;

#[derive(clap::Subcommand)]
pub enum Verb {
    /// Things only the person can do; open ones unless --all.
    List {
        #[arg(long)]
        all: bool,
    },
}

pub fn run(verb: Verb, ctx: &Ctx) -> Res {
    match verb {
        Verb::List { all } => {
            let docs = super::read(ctx)?.list(Collection::Todos)?;
            let docs: Vec<Value> = docs.into_iter().filter(|t| all || todo_open(t)).collect();
            out(&Value::Array(docs));
            Ok(())
        }
    }
}
