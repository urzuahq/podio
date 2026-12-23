//! `podio cell`: the `exec` tool, an MCP server that runs a JavaScript cell (`kit/cell.mjs`), and
//! its registration in each Claude account.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Map, Value};

use super::{home, out, Exit, Result};

const SCRIPT: &str = include_str!("../../../../kit/cell.mjs");

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Register the tool in every Claude account of this user (`~/.claude.json`,
    /// `~/.claude/.claude.json` and `~/.claude-*/.claude.json`), in place of an earlier registration. A running session keeps
    /// the server it started.
    #[arg(long)]
    register: bool,
    /// How this machine's Claude sessions work, by day: steps in code mode, one-off scripts and
    /// other shell commands, what each sends back to the agent, how long it takes and how often it
    /// fails. Reads the transcripts; prints counts, never their text.
    #[arg(long, conflicts_with = "register")]
    report: bool,
    /// With --report, how many days back.
    #[arg(long, default_value_t = 7, requires = "report")]
    days: u32,
    /// The last cells run on this machine, newest first: when, by which thread, and how many of
    /// their calls failed. With an id, that cell in full: its program and every call.
    #[arg(long, value_name = "ID", num_args = 0..=1, default_missing_value = "", conflicts_with_all = ["register", "report"])]
    runs: Option<String>,
    /// With --register, print what would change and write nothing.
    #[arg(long, requires = "register")]
    dry_run: bool,
}

/// `node` on PATH, else the newest one nvm installed: an MCP server's PATH often lacks nvm's.
fn node() -> Result<PathBuf> {
    if let Some(n) = super::which("node", &[".local/bin/node"]) {
        return Ok(n);
    }
    let version = |p: &Path| -> Vec<u32> {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .trim_start_matches('v')
            .split('.')
            .filter_map(|n| n.parse().ok())
            .collect()
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(home()?.join(".nvm/versions/node"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("bin/node").exists())
        .collect();
    found.sort_by_key(|p| version(p));
    found
        .pop()
        .map(|p| p.join("bin/node"))
        .ok_or_else(|| "node isn't installed: the exec tool needs it".into())
}

/// Where each account keeps its config, there or not: `~/.claude.json`, and `.claude.json` in each
/// `~/.claude-*` folder. The main account has a second one, `~/.claude/.claude.json`, once something
/// has started Claude with `CLAUDE_CONFIG_DIR=~/.claude`; each start reads only one of the two.
fn configs() -> Result<Vec<PathBuf>> {
    let home = home()?;
    let mut files = vec![home.join(".claude.json")];
    let named = home.join(".claude/.claude.json");
    if named.exists() {
        files.push(named);
    }
    for e in std::fs::read_dir(&home).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let backup = name.contains(".bak") || name.contains("backup");
        if name.starts_with(".claude-") && !backup && e.path().is_dir() && !e.path().is_symlink() {
            files.push(e.path().join(".claude.json"));
        }
    }
    files.sort();
    Ok(files)
}

/// The accounts' config files that exist.
pub(super) fn accounts() -> Result<Vec<PathBuf>> {
    // A linked config is written where it lives, not replaced by a file.
    let mut files: Vec<PathBuf> = configs()?
        .iter()
        .filter_map(|f| f.canonicalize().ok())
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// What an account runs for the tool: this user's podio wrapper, so an install moves it too.
fn entry() -> Result<Value> {
    let podio = home()?.join(".local/bin/podio");
    if !podio.exists() {
        return Err(format!(
            "{} is missing: podio install --init",
            podio.display()
        ));
    }
    Ok(json!({"type": "stdio", "command": podio.display().to_string(), "args": ["cell"]}))
}

/// Runs one cell the way Claude does, through this user's podio wrapper, and says what went wrong:
/// a registered tool that doesn't answer looks fine in every config file.
pub(super) fn trouble(sys: &dyn super::exec::Sys) -> Option<String> {
    let podio = home().ok()?.join(".local/bin/podio");
    let asks = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "exec",
            "arguments": {"code": "text((await tools.sh('echo it-ran')).stdout)"}}}),
    ];
    let stdin: String = asks.iter().map(|a| format!("{a}\n")).collect();
    let call = super::exec::Call::new(&[podio.display().to_string().as_str(), "cell"])
        .stdin(stdin)
        .timeout(std::time::Duration::from_secs(20));
    let ran = match sys.run(&call) {
        Ok(r) => r,
        Err(super::exec::Fail::Timeout) => return Some("podio cell didn't answer in 20s".into()),
        Err(super::exec::Fail::Spawn(e)) => return Some(e),
    };
    let answers: Vec<Value> = ran
        .stdout
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let answer = |id: u64| answers.iter().find(|a| a["id"] == id).map(|a| &a["result"]);
    if !answer(3).is_some_and(|r| {
        r["content"][0]["text"]
            .as_str()
            .is_some_and(|t| t.contains("it-ran"))
    }) {
        let why = super::tail(&ran.stderr, 200);
        return Some(format!("podio cell ran no cell: {why}"));
    }
    let upfront = answer(2)
        .and_then(|r| r["tools"].as_array())
        .is_some_and(|t| t.iter().all(|t| t["_meta"]["anthropic/alwaysLoad"] == true));
    (!upfront).then(|| "agents see only its name, not what it does: podio install".into())
}

/// Whether `entry` is this tool's. Claude adds an empty `env` to one it writes itself.
fn is_own(entry: &Value, own: &Value) -> bool {
    let mut e = entry.clone();
    if let Some(o) = e.as_object_mut() {
        if o.get("env") == Some(&json!({})) {
            o.shift_remove("env");
        }
    }
    e == *own
}

/// Whether an account runs this tool, and not an older copy of it.
pub(super) fn registered(file: &Path) -> bool {
    let Ok(own) = entry() else {
        return false;
    };
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|d| is_own(&d["mcpServers"]["cell"], &own))
}

/// Puts `entry` in one account's config; whether that changed it.
fn register_in(file: &Path, entry: &Value, dry_run: bool) -> Result<bool> {
    edit(file, dry_run, |doc| {
        let servers = doc
            .entry("mcpServers")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or("mcpServers is not an object")?;
        if !servers.get("cell").is_some_and(|e| is_own(e, entry)) {
            servers.insert("cell".into(), entry.clone());
        }
        Ok(())
    })
}

/// Changes one account's JSON file with `change`, keeping the file as it was before podio's first
/// change beside it, as `<name>.before-podio`; whether that changed it. A running session may write
/// the file at any moment, so a write that lost the race is tried again on what is there now.
pub(super) fn edit(
    file: &Path,
    dry_run: bool,
    change: impl Fn(&mut Map<String, Value>) -> Result<()>,
) -> Result<bool> {
    let at = |e: String| format!("{}: {e}", file.display());
    for _ in 0..10 {
        let text = std::fs::read_to_string(file).map_err(|e| at(e.to_string()))?;
        let was: Map<String, Value> = serde_json::from_str(&text).map_err(|e| at(e.to_string()))?;
        let mut doc = was.clone();
        change(&mut doc).map_err(at)?;
        if doc == was {
            return Ok(false);
        }
        if dry_run || write_private(file, &text, &doc).map_err(|e| at(e.to_string()))? {
            return Ok(true);
        }
    }
    Err(at("a Claude session keeps writing it; try again".into()))
}

/// Registers the tool in every account; what it did, for the caller to print.
pub(super) fn register(dry_run: bool) -> Result<Value> {
    let entry = entry()?;
    node()?;
    let mut done = Vec::new();
    for file in accounts()? {
        let changed = register_in(&file, &entry, dry_run)?;
        done.push(json!({"file": file.display().to_string(), "changed": changed}));
    }
    let missing: Vec<String> = configs()?
        .iter()
        .filter(|f| !f.exists())
        .map(|f| f.display().to_string())
        .collect();
    if done.is_empty() {
        return Err(format!(
            "no Claude account to register in: {} isn't there yet; start Claude once, then run this again",
            missing.join(", ")
        ));
    }
    Ok(json!({"cell": entry, "accounts": done, "not_there_yet": missing, "dry_run": dry_run}))
}

/// Replaces an account's config whole, keeping its mode: it holds credentials. False, with nothing
/// written, when the file no longer reads as `was`, checked last, right before the rename.
fn write_private(file: &Path, was: &str, doc: &Map<String, Value>) -> std::io::Result<bool> {
    let tmp = file.with_extension(format!("json.podio.{}", std::process::id()));
    let mode = std::fs::metadata(file)?.permissions();
    let text = serde_json::to_string_pretty(doc)?;
    let private = |path: &Path, text: &str| {
        std::fs::File::create(path)
            .and_then(|f| f.set_permissions(mode.clone()))
            .and_then(|()| std::fs::write(path, text))
    };
    let mut backup = file.as_os_str().to_owned();
    backup.push(".before-podio");
    let made = private(&tmp, &text)
        .and_then(|()| {
            let backup = Path::new(&backup);
            // The first one holds the file as it was before podio touched it.
            if backup.exists() {
                return Ok(());
            }
            private(backup, was)
        })
        .and_then(|()| {
            let same = std::fs::read_to_string(file)? == was;
            if same {
                std::fs::rename(&tmp, file)?;
            }
            Ok(same)
        });
    if !matches!(made, Ok(true)) {
        let _ = std::fs::remove_file(&tmp);
    }
    made
}

pub(super) fn run(a: &Args) -> std::result::Result<(), Exit> {
    if a.register {
        out(&register(a.dry_run)?);
        return Ok(());
    }
    if let Some(id) = &a.runs {
        out(&super::cell_report::runs(id)?);
        return Ok(());
    }
    if a.report {
        out(&super::cell_report::report(a.days)?);
        return Ok(());
    }
    let mut cmd = Command::new(node()?);
    cmd.args(["--input-type=module", "-e", SCRIPT]);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(format!("node: {}", cmd.exec()).into())
    }
    #[cfg(not(unix))]
    {
        let s = cmd.status().map_err(|e| format!("node: {e}"))?;
        std::process::exit(s.code().unwrap_or(1));
    }
}
