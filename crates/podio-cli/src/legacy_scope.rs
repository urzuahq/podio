//! Top-level verbs the earlier engine had for reading a scope: its domains and roster, where its
//! state lives, one setting, one strategy, and dispatching a task. Each runs the command that now
//! does the job, so none of them reaches `PODIO_FALLBACK`.

use std::path::PathBuf;
use std::process::ExitCode;

use podio_state::Collection;
use serde_json::{json, Map, Value};

use crate::records::common::out;
use crate::scope::Ctx;
use crate::tasks::strategy::{resolve, On, Provider};
use crate::{paths, records, settings};

#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// The scope's domains: `domain list`, or `domain` alone.
    Domain {
        #[command(subcommand)]
        action: Option<DomainAction>,
    },
    /// The scope's domains, as `domain list` prints them.
    Domains,
    /// The roster, as `thread list` prints it.
    Roster,
    /// Where this scope's state, configuration and kit live on this machine.
    Where,
    /// The folder holding this scope's store, or the state root without a scope.
    StateDir,
    /// One setting: `settings get <key>`, as `config get` prints it.
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },
    /// A strategy as the scope resolves it: `strategy show <name>`, or the names alone.
    Strategy {
        #[command(subcommand)]
        action: Option<StrategyAction>,
    },
    /// Refused: dispatching is `task dispatch`, never an old verb that might post a paid task.
    Dispatch {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(clap::Subcommand)]
pub(crate) enum DomainAction {
    /// The scope's domains.
    List,
}

#[derive(clap::Subcommand)]
pub(crate) enum SettingsAction {
    /// One key's effective value and where it came from.
    Get {
        key: String,
        /// Read this repo's config (OWNER/REPO, from its default branch) as the first layer.
        #[arg(long, value_name = "OWNER/REPO")]
        repo: Option<String>,
    },
}

#[derive(clap::Subcommand)]
pub(crate) enum StrategyAction {
    /// The resolved strategy: its kind, trust, provider and the scope's block.
    Show { name: String },
}

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    match cmd {
        Cmd::Roster => records::run(
            records::Cmd::Thread {
                verb: Box::new(records::thread::Verb::List),
            },
            ctx,
        ),
        Cmd::Settings {
            action: SettingsAction::Get { key, repo },
        } => settings::run(settings::Args::get(key, repo), ctx),
        Cmd::Dispatch { .. } => {
            out(&json!({
                "refused": "dispatch",
                "why": "dispatching can post a paid task, so only `task dispatch` does it",
                "replaced_by": "podio task dispatch <file>",
            }));
            ExitCode::from(2)
        }
        Cmd::Domain {
            action: None | Some(DomainAction::List),
        }
        | Cmd::Domains => finish(domains(ctx)),
        Cmd::Where => finish(Ok(location(ctx))),
        Cmd::StateDir => finish(state_dir(ctx)),
        Cmd::Strategy { action: None } => finish(strategies(ctx)),
        Cmd::Strategy {
            action: Some(StrategyAction::Show { name }),
        } => finish(strategy(&name, ctx)),
    }
}

fn finish(result: Result<Value, String>) -> ExitCode {
    match result {
        Ok(v) => {
            out(&v);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("podio: {e}");
            ExitCode::from(1)
        }
    }
}

fn domains(ctx: &Ctx) -> Result<Value, String> {
    let st = ctx.open_read_only()?.read().map_err(|e| e.to_string())?;
    let rows: Vec<Value> = st
        .list(Collection::Threads)
        .iter()
        .filter(|t| t["tier"] == "domain")
        .cloned()
        .collect();
    Ok(Value::Array(rows))
}

fn location(ctx: &Ctx) -> Value {
    let store = ctx.store_path().ok();
    let shown = |p: Option<PathBuf>| p.map(|p| p.display().to_string());
    json!({
        "scope": ctx.scope().ok(),
        "state_root": shown(paths::state_root().ok()),
        "state_dir": shown(store.as_ref().and_then(|s| s.parent()).map(PathBuf::from)),
        "store": shown(store.clone()),
        "store_exists": store.is_some_and(|s| s.exists()),
        "config_root": shown(paths::config_root()),
        "kit": shown(paths::kit()),
    })
}

fn state_dir(ctx: &Ctx) -> Result<Value, String> {
    let dir = match ctx.scope {
        Some(_) => ctx
            .store_path()?
            .parent()
            .map(PathBuf::from)
            .ok_or("no state folder")?,
        None => paths::state_root()?,
    };
    Ok(json!({"state_dir": dir.display().to_string()}))
}

fn configured(meta: &Map<String, Value>) -> Map<String, Value> {
    meta.get("strategies")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn strategies(ctx: &Ctx) -> Result<Value, String> {
    let meta = settings::scope_meta(ctx)?;
    let mut names: Vec<String> = vec!["subagent".into(), "outsourced".into()];
    for name in configured(&meta).keys().cloned() {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(json!({"strategies": names}))
}

fn strategy(name: &str, ctx: &Ctx) -> Result<Value, String> {
    let meta = settings::scope_meta(ctx)?;
    let block = configured(&meta).get(name).cloned().unwrap_or(Value::Null);
    let resolved = resolve(name, &meta, On::Dispatch(None)).or_else(|e| {
        let net = meta
            .get("strategies")
            .and_then(|s| s.get(name))
            .and_then(|b| b.get("network"))
            .and_then(Value::as_str)
            .unwrap_or("base-sepolia");
        resolve(name, &meta, On::Pinned(net)).map_err(|_| e)
    });
    match resolved {
        Ok(s) => Ok(json!({
            "name": s.name,
            "kind": s.kind.label(),
            "trust": s.trust,
            "provider": s.provider.as_ref().map(Provider::label),
            "timeout_secs": s.timeout.as_secs(),
            "block": block,
        })),
        Err(e) if block.is_null() => Err(e),
        Err(e) => Ok(json!({"name": name, "block": block, "unresolved": e})),
    }
}
