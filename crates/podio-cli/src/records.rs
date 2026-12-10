use std::process::ExitCode;

use podio_state::{Actor, Error, State, Store};

use crate::scope::Ctx;
use common::{die, Res};

mod clock;
mod common;
mod config;
mod decision;
mod deploy;
mod derive;
mod digest;
mod github;
mod log;
mod notes;
mod policy;
mod pr;
mod ready;
mod risk;
mod thread;
mod todo;
mod usage;

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// The roster.
    Thread {
        #[command(subcommand)]
        verb: Box<thread::Verb>,
    },
    /// Tracked pull requests.
    Pr {
        #[command(subcommand)]
        verb: Box<pr::Verb>,
    },
    /// The person's queue.
    Decision {
        #[command(subcommand)]
        verb: Box<decision::Verb>,
    },
    /// Things only the person can do.
    Todo {
        #[command(subcommand)]
        verb: Box<todo::Verb>,
    },
    /// Risks.
    Risk {
        #[command(subcommand)]
        verb: Box<risk::Verb>,
    },
    /// The deploy queue.
    Deploy {
        #[command(subcommand)]
        verb: Box<deploy::Verb>,
    },
    /// The durable event log.
    Log(log::Args),
    /// What shipped, spend, observe mode and stalls, as JSON.
    Digest(digest::Args),
    /// Add a line to "what changed".
    Note { text: String },
    /// Set the page headline; empty for automatic.
    Headline { text: Option<String> },
    /// A domain's lessons: `learn <domain>` prints them, `learn <domain> "<lesson>"` adds one.
    Learn(Box<notes::Learn>),
    /// A domain marks a PR ready: checks it on GitHub and adds the Merge-button task.
    Ready(Box<ready::Args>),
    /// Scope settings and policy as key=value; no fields prints them.
    Config(config::Config),
    /// The scope's merge and deploy policy; --confirm asks the person to confirm relaxed values on the page.
    Policy(config::Policy),
    /// GitHub calls podio made, per scope and command, over the last hours.
    GhUsage(usage::Args),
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
        Cmd::Thread { verb } => thread::run(*verb, ctx),
        Cmd::Pr { verb } => pr::run(*verb, ctx),
        Cmd::Decision { verb } => decision::run(*verb, ctx),
        Cmd::Todo { verb } => todo::run(*verb, ctx),
        Cmd::Risk { verb } => risk::run(*verb, ctx),
        Cmd::Deploy { verb } => deploy::run(*verb, ctx),
        Cmd::Log(a) => log::run(a, ctx),
        Cmd::Digest(a) => digest::run(a, ctx),
        Cmd::Note { text } => notes::note(&text, ctx),
        Cmd::Headline { text } => notes::headline(text, ctx),
        Cmd::Learn(a) => notes::learn(*a, ctx),
        Cmd::Ready(a) => ready::run(*a, ctx),
        Cmd::Config(a) => config::config(a, ctx),
        Cmd::Policy(a) => config::policy(a, ctx),
        Cmd::GhUsage(a) => usage::run(a),
    }
}

fn actor(ctx: &Ctx) -> Res<Actor> {
    let named = ctx.actor.as_deref().unwrap_or("central");
    let name_ok = |n: &str| {
        n.chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && n.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    let ok = match named.split_once('/') {
        None => named == "central",
        Some(("kit", n)) => !n.is_empty() && n.chars().all(|c| c.is_ascii_lowercase() || c == '-'),
        Some(("user", n)) => !n.is_empty() && !n.chars().any(char::is_whitespace),
        Some(("domain" | "deploy" | "host" | "task", n)) => name_ok(n),
        Some(_) => false,
    };
    if !ok {
        return die(format!(
            "actor {}: central, or <tier>/<name> such as domain/api",
            common::repr(named)
        ));
    }
    if matches!(named.split_once('/'), Some(("deploy" | "host", _))) {
        return die(format!(
            "actor {}: this engine doesn't support deploy/ or host/ actors",
            common::repr(named)
        ));
    }
    ctx.actor().or_else(die)
}

fn read(ctx: &Ctx) -> Res<Store> {
    ctx.open_read_only().or_else(die)
}

fn write<T>(ctx: &Ctx, f: impl FnOnce(&mut State, &Actor) -> Res<T>) -> Res<T> {
    let actor = actor(ctx)?;
    let mut store = ctx.open().or_else(die)?;
    store.edit(&actor, |st| f(st, &actor))
}
