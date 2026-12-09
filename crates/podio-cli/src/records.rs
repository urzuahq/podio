use std::process::ExitCode;

use podio_state::{Actor, Error, Store};

use crate::scope::Ctx;
use common::{die, Res};

mod clock;
mod common;
mod decision;
mod deploy;
mod derive;
mod digest;
mod log;
mod pr;
mod risk;
mod thread;
mod todo;

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// The roster.
    Thread {
        #[command(subcommand)]
        verb: thread::Verb,
    },
    /// Tracked pull requests.
    Pr {
        #[command(subcommand)]
        verb: pr::Verb,
    },
    /// The person's queue.
    Decision {
        #[command(subcommand)]
        verb: decision::Verb,
    },
    /// Things only the person can do.
    Todo {
        #[command(subcommand)]
        verb: todo::Verb,
    },
    /// Risks.
    Risk {
        #[command(subcommand)]
        verb: risk::Verb,
    },
    /// The deploy queue.
    Deploy {
        #[command(subcommand)]
        verb: deploy::Verb,
    },
    /// The durable event log.
    Log(log::Args),
    /// What shipped, spend, observe mode and stalls, as JSON.
    Digest(digest::Args),
}

pub fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    match execute(cmd, ctx) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Error::Invalid { field, message }) if field.is_empty() => {
            eprintln!("podio: {message}");
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("podio: {e}");
            ExitCode::from(1)
        }
    }
}

fn execute(cmd: Cmd, ctx: &Ctx) -> Res {
    let actor = actor(ctx)?;
    if let Actor::Task(_) = actor {
        return die(format!(
            "{actor} may run only `podio prove` and `podio proof`; the domain records everything else"
        ));
    }
    match cmd {
        Cmd::Thread { verb } => thread::run(verb, ctx),
        Cmd::Pr { verb } => pr::run(verb, ctx),
        Cmd::Decision { verb } => decision::run(verb, ctx),
        Cmd::Todo { verb } => todo::run(verb, ctx),
        Cmd::Risk { verb } => risk::run(verb, ctx),
        Cmd::Deploy { verb } => deploy::run(verb, ctx),
        Cmd::Log(a) => log::run(a, ctx),
        Cmd::Digest(a) => digest::run(a, ctx),
    }
}

fn actor(ctx: &Ctx) -> Res<Actor> {
    ctx.actor().or_else(die)
}

fn read(ctx: &Ctx) -> Res<Store> {
    ctx.open_read_only().or_else(die)
}
