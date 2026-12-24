//! Commands about this machine and the others a scope runs on: host health, the kit's copies,
//! the setup check, the security settings, status page folders and launching threads.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::Value;

use crate::scope::Ctx;

mod agent_git;
mod cell;
mod cell_report;
mod doctor;
pub(crate) mod exec;
pub(crate) mod hosts;
mod install;
pub(crate) mod launch;
pub(crate) mod seal;
mod seal_script;
pub(crate) mod security;
pub(crate) mod status;
mod wire;

pub(crate) type Result<T> = std::result::Result<T, String>;

/// Exit with a message, as `die` does in the running engine.
pub(crate) struct Exit {
    pub code: u8,
    pub message: Option<String>,
}

impl From<String> for Exit {
    fn from(m: String) -> Exit {
        Exit {
            code: 1,
            message: Some(m),
        }
    }
}

impl From<&str> for Exit {
    fn from(m: &str) -> Exit {
        Exit::from(m.to_string())
    }
}

#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// Health of every machine in hosts.json, in parallel.
    Hosts {
        #[arg(long)]
        json: bool,
    },
    /// Push the kit and fast-forward every ssh host's copy.
    Kit {
        #[arg(value_enum)]
        action: KitAction,
    },
    /// Check this machine's orchestration setup.
    Doctor,
    /// Security settings: `security show`, `security set <key> <value> [--scope S]`.
    Security(security::Args),
    /// A scope's status page: init <scope> [--port N] | write <scope> [FILE|-] | check [FILE|-] | url <scope> | off <scope> [--purge].
    Status(status::Args),
    /// Start a T3 thread with a tier's filled prompt.
    Launch(launch::Args),
    /// Put one release binary on every machine hosts.json lists, behind each machine's ~/.local/bin/podio wrapper.
    Install(install::Args),
    /// Print the root script that moves the status page to its own system user, out of the
    /// agents' reach (spec/page.md, Agents on an untrusted box). Runs nothing itself.
    Seal(seal_script::Args),
    /// The exec tool: an MCP server that runs JavaScript cells. --register adds it to Claude; --report measures its use.
    Cell(cell::Args),
    /// Put podio's hooks, the exec tool and its permissions in every Claude account of this user.
    Wire(wire::Args),
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum KitAction {
    Push,
}

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    let sys = exec::Real;
    let done = match cmd {
        Cmd::Hosts { json } => hosts::run_hosts(&sys, ctx, json),
        Cmd::Kit {
            action: KitAction::Push,
        } => hosts::run_kit(&sys, ctx),
        Cmd::Doctor => doctor::run(&sys, ctx),
        Cmd::Security(a) => security::run(ctx, &a),
        Cmd::Status(a) => status::run(&sys, ctx, &a),
        Cmd::Launch(a) => launch::run(&sys, ctx, &a),
        Cmd::Install(a) => install::run(&sys, ctx, &a),
        Cmd::Seal(a) => seal_script::run(&a),
        Cmd::Cell(a) => cell::run(&a),
        Cmd::Wire(a) => wire::run(&a),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(Exit { code, message }) => {
            if let Some(m) = message {
                eprintln!("podio: {m}");
            }
            ExitCode::from(code)
        }
    }
}

pub(crate) fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "no HOME".to_string())
}

/// `~/.config/podio`: hosts, security settings and passkeys.
pub(crate) fn config_dir() -> Result<PathBuf> {
    Ok(home()?.join(".config/podio"))
}

/// `PODIO_HOSTS_FILE`, else `~/.config/podio/hosts.json`.
pub(crate) fn hosts_file() -> Result<PathBuf> {
    match std::env::var_os("PODIO_HOSTS_FILE").filter(|p| !p.is_empty()) {
        Some(p) => Ok(PathBuf::from(p)),
        None => Ok(config_dir()?.join("hosts.json")),
    }
}

/// The kit: the folder of tier prompts and the status page. `PODIO_KIT`, else `~/.config/podio/kit`.
pub(crate) fn kit_dir() -> Result<PathBuf> {
    match std::env::var_os("PODIO_KIT").filter(|p| !p.is_empty()) {
        Some(p) => Ok(PathBuf::from(p)),
        None => Ok(config_dir()?.join("kit")),
    }
}

/// The machines in hosts.json, or this machine alone when there is no file.
pub(crate) fn hosts_or_here() -> Result<Vec<Value>> {
    let path = hosts_file()?;
    if !path.exists() {
        return Ok(vec![serde_json::json!({
            "name": crate::proof::hostname(),
            "local": true,
        })]);
    }
    read_hosts(&path)
}

pub(crate) fn read_hosts(path: &Path) -> Result<Vec<Value>> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    match serde_json::from_str(&text) {
        Ok(Value::Array(a)) => Ok(a),
        Ok(_) => Err(format!("{}: expected a JSON list of hosts", path.display())),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// A program on PATH, or the first of `fallbacks` (relative to HOME) that exists.
pub(crate) fn which(name: &str, fallbacks: &[&str]) -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(name))
            .find(|c| c.is_file())
    });
    on_path.or_else(|| {
        let home = home().ok()?;
        fallbacks.iter().map(|f| home.join(f)).find(|c| c.exists())
    })
}

/// A registered duration in seconds: scope config when a scope is set, else the default.
pub(crate) fn seconds(ctx: &Ctx, key: &str) -> Duration {
    let meta = crate::settings::scope_meta(ctx).unwrap_or_default();
    let value = crate::settings::resolve(key, None, &meta)
        .ok()
        .and_then(|r| crate::settings::number(&r.value))
        .or_else(|| crate::settings::number(&crate::settings::default_value(key)))
        .expect("a registered duration has a default");
    Duration::from_secs(value)
}

/// A registered whole number: scope config when a scope is set, else the default.
pub(crate) fn count(ctx: &Ctx, key: &str) -> u64 {
    let meta = crate::settings::scope_meta(ctx).unwrap_or_default();
    crate::settings::resolve(key, None, &meta)
        .ok()
        .and_then(|r| r.value.as_u64())
        .or_else(|| crate::settings::default_value(key).as_u64())
        .expect("a registered count has a default")
}

/// The last `n` characters of `s`, trimmed, as Python's `s.strip()[-n:]`.
pub(crate) fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.trim().chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

pub(crate) fn out(v: &Value) {
    crate::records::common::out(v);
}
