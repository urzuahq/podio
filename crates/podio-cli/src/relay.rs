//! Lets a thread on a machine without central's store run its podio commands on central's machine.
//!
//! Central's machine runs `podio relay <ssh host>`, which keeps one ssh connection to the other
//! machine and starts `podio spool-serve` there. A command queued in the far machine's spool is
//! carried over that connection as one JSON line, checked, run through this binary as the actor the
//! relay was configured for, and its result carried back.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podio_state::Actor;
use serde_json::{json, Map, Value};

use crate::scope::Ctx;

const ALLOWED: &[(&str, Option<&[&str]>)] = &[
    ("send", None),
    ("ready", None),
    (
        "todo",
        Some(&["add", "set", "done", "skip", "note", "list"]),
    ),
    ("decision", Some(&["add", "set", "close", "list"])),
    ("spend", Some(&["add", "report"])),
    ("pr", Some(&["add", "list"])),
    ("policy", None),
    ("thread", Some(&["list", "set"])),
    ("inbox", Some(&["--status"])),
    ("learn", None),
    ("proof", None),
    ("audit", None),
    ("settle", None),
    ("receipt-add", None),
    ("gate", Some(&["run", "status"])),
];
const TASK_COMMANDS: &[&str] = &["proof", "receipt-add"];
const LONG_COMMANDS: &[(&str, u64)] = &[
    ("audit", 1800),
    ("settle", 900),
    ("proof", 600),
    ("gate", 300),
    ("ready", 300),
];
const RUN_TIMEOUT: u64 = 150;
const WAIT_UNCLAIMED: u64 = 20;
const WAIT_CLAIMED: u64 = 180;
const MAX_STDIN: usize = 64 * 1024;
const MAX_ARGS: usize = 256;
const MAX_ARGV_BYTES: usize = 64 * 1024;
const MAX_STDOUT: usize = 200_000;
const MAX_STDERR: usize = 20_000;
/// Over the longest valid request or result, with room for JSON escaping.
const MAX_LINE: usize = 8 * 1024 * 1024;
const MAX_ID: usize = 64;
const DISCONNECTED: i32 = 75;
const TIMED_OUT: i32 = 124;
const REFUSED: i32 = 2;

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// On central's machine: carry a far machine's domain commands over ssh; `relay install <host>` makes it a user service.
    Relay {
        /// The ssh host to serve, or `install`.
        host: String,
        /// With `install`: the ssh host.
        target: Option<String>,
        /// The actor that host's commands run as (domain/<name> or task/<name>; `task/*` for any task). Repeat for several.
        #[arg(long = "actor", required = true)]
        actors: Vec<String>,
        /// The command ssh runs on the far machine.
        #[arg(long, default_value = "podio spool-serve")]
        remote: String,
        /// Stop when the connection drops instead of reconnecting.
        #[arg(long, hide = true)]
        once: bool,
    },
    /// On the far machine: started by the relay over ssh.
    SpoolServe,
    /// Queue one command for the relay and wait for its result.
    RelaySend {
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            required = true,
            value_name = "ARGV"
        )]
        argv: Vec<String>,
    },
}

pub fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    let result = match cmd {
        Cmd::Relay {
            host,
            target,
            actors,
            remote,
            once,
        } => Config::new(ctx, actors).and_then(|config| {
            if host == "install" {
                install(target.as_deref(), &config, &remote)
            } else {
                relay(&host, &config, &remote, once)
            }
        }),
        Cmd::SpoolServe => spool_serve(),
        Cmd::RelaySend { argv } => return client(ctx, argv),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("podio: {e}");
            ExitCode::from(REFUSED as u8)
        }
    }
}

/// Who a connection's commands run as, and in which scope. Fixed when the relay starts; a request can't change it.
pub struct Config {
    scope: String,
    actors: Vec<String>,
    any_task: bool,
}

impl Config {
    fn new(ctx: &Ctx, actors: Vec<String>) -> Result<Config, String> {
        let scope = ctx.scope()?.to_string();
        let mut config = Config {
            scope,
            actors: Vec::new(),
            any_task: false,
        };
        for a in actors {
            if a == "task/*" {
                config.any_task = true;
                continue;
            }
            match Actor::parse(&a) {
                Ok(Actor::Domain(_) | Actor::Task(_)) => config.actors.push(a),
                _ => {
                    return Err(format!(
                        "--actor {a}: the relay runs only domain/<name> and task/<name>"
                    ))
                }
            }
        }
        Ok(config)
    }

    fn actor_for(&self, requested: Option<&str>) -> Result<String, String> {
        match requested {
            None if self.actors.len() == 1 && !self.any_task => Ok(self.actors[0].clone()),
            None => Err("set PODIO_ACTOR=domain/<name>".into()),
            Some(a) if self.actors.iter().any(|c| c == a) => Ok(a.to_string()),
            Some(a) if self.any_task && matches!(Actor::parse(a), Ok(Actor::Task(_))) => {
                Ok(a.to_string())
            }
            Some(a) => Err(format!(
                "this relay doesn't carry commands as {a}; it carries only the actors central's machine set for this host"
            )),
        }
    }
}

/// A request that passed every check: what to run, and as whom.
#[derive(Debug, PartialEq)]
struct Approved {
    id: String,
    argv: Vec<String>,
    stdin: String,
    actor: String,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn env_str<'a>(env: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    env?.get(key)?.as_str().filter(|s| !s.is_empty())
}

/// Refuses anything the relay doesn't carry, before it runs. The checks mirror the far machine's own rules.
fn check(req: &Value, config: &Config) -> Result<Approved, String> {
    let id = req
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| valid_id(id))
        .ok_or("the request has no valid id")?
        .to_string();
    let argv: Vec<String> = match req.get("argv") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or("argv must be strings")?,
        _ => return Err("the request has no argv".into()),
    };
    if argv.len() > MAX_ARGS || argv.iter().map(String::len).sum::<usize>() > MAX_ARGV_BYTES {
        return Err("the command is too long for the relay".into());
    }
    if argv.iter().any(|a| a.contains('\0')) {
        return Err("argv can't hold NUL".into());
    }
    let stdin = match req.get("stdin") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err("stdin must be text".into()),
    };
    if stdin.len() > MAX_STDIN {
        return Err("stdin over 64 KB is not carried by the relay".into());
    }
    let env = req.get("env").and_then(Value::as_object);
    let actor = config.actor_for(env_str(env, "PODIO_ACTOR"))?;
    if let Some(scope) = env_str(env, "PODIO_SCOPE") {
        if scope != config.scope {
            return Err(format!(
                "this relay carries scope {} only, not {scope}",
                config.scope
            ));
        }
    }
    let first = argv.first().map(String::as_str).unwrap_or("");
    if actor.starts_with("task/") && !TASK_COMMANDS.contains(&first) {
        return Err(format!("{actor} may run only podio prove and podio proof"));
    }
    let Some((_, verbs)) = ALLOWED.iter().find(|(c, _)| *c == first) else {
        let names: Vec<&str> = ALLOWED.iter().map(|(c, _)| *c).collect();
        let mut names = names;
        names.sort_unstable();
        return Err(format!("the relay carries only: {}", names.join(", ")));
    };
    if let Some(verbs) = verbs {
        if !argv.get(1).is_some_and(|v| verbs.contains(&v.as_str())) {
            let mut v = verbs.to_vec();
            v.sort_unstable();
            return Err(format!(
                "podio {first} over the relay: only {}",
                v.join(", ")
            ));
        }
    }
    let own = actor.split_once('/').map_or("", |(_, n)| n);
    if argv.get(..2) == Some(&["thread".to_string(), "set".to_string()])
        && argv.get(2).map(String::as_str) != Some(own)
    {
        return Err("podio thread set over the relay: only your own row, `podio thread set <your domain> next|note|outcome|state=...`".into());
    }
    if argv.iter().any(|a| overrides_context(a)) {
        return Err(
            "--as and --scope aren't carried; the relay sets the actor and scope itself".into(),
        );
    }
    Ok(Approved {
        id,
        argv,
        stdin,
        actor,
    })
}

/// True for any spelling that could set the actor or scope: `--as`, `--scope`, an abbreviation a
/// parser would expand to one, or a short-flag cluster holding `s`.
fn overrides_context(arg: &str) -> bool {
    if let Some(long) = arg.strip_prefix("--") {
        let name = long.split('=').next().unwrap_or("");
        return !name.is_empty() && ("as".starts_with(name) || "scope".starts_with(name));
    }
    arg.strip_prefix('-').is_some_and(|short| {
        short
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && short.contains('s')
    })
}

fn timeout_for(argv: &[String]) -> Duration {
    let first = argv.first().map(String::as_str).unwrap_or("");
    let extra = LONG_COMMANDS
        .iter()
        .find(|(c, _)| *c == first)
        .map_or(0, |(_, s)| *s);
    Duration::from_secs(RUN_TIMEOUT + extra)
}

/// Keeps only the last `max` bytes read, so a chatty command can't grow the relay's memory.
fn read_tail(mut r: impl Read, max: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    while let Ok(n) = r.read(&mut buf) {
        if n == 0 {
            break;
        }
        kept.extend_from_slice(&buf[..n]);
        if kept.len() > 2 * max {
            kept.drain(..kept.len() - max);
        }
    }
    kept
}

fn tail_text(bytes: &[u8], max_chars: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let n = text.chars().count();
    text.chars().skip(n.saturating_sub(max_chars)).collect()
}

/// Runs an approved request through this binary, argv only, as the configured actor and scope.
fn execute(exe: &Path, ok: &Approved, scope: &str) -> Value {
    let mut cmd = Command::new(exe);
    cmd.args(&ok.argv)
        .env("PODIO_ACTOR", &ok.actor)
        .env("PODIO_SCOPE", scope)
        .env("PODIO_VIA", "local")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return json!({"id": ok.id, "code": 1, "stdout": "", "stderr": format!("podio: can't run on central's machine: {e}\n")})
        }
    };
    let stdin = child.stdin.take();
    let input = ok.stdin.clone();
    let writer = std::thread::spawn(move || {
        if let Some(mut s) = stdin {
            let _ = s.write_all(input.as_bytes());
        }
    });
    let out = child.stdout.take().expect("piped");
    let err = child.stderr.take().expect("piped");
    // Bytes, not chars: four bytes per char covers any UTF-8 tail of the char limit.
    let out = std::thread::spawn(move || read_tail(out, MAX_STDOUT * 4));
    let err = std::thread::spawn(move || read_tail(err, MAX_STDERR * 4));
    let deadline = Instant::now() + timeout_for(&ok.argv);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let _ = writer.join();
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    match status {
        Some(s) => json!({
            "id": ok.id,
            "code": s.code().unwrap_or(1),
            "stdout": tail_text(&stdout, MAX_STDOUT),
            "stderr": tail_text(&stderr, MAX_STDERR),
        }),
        None => {
            json!({"id": ok.id, "code": TIMED_OUT, "stdout": "", "stderr": "podio: timed out on central's machine; it may have run\n"})
        }
    }
}

/// One request line to its result line, or None when the request can't be answered (no usable id).
fn answer(line: &[u8], config: &Config, exe: &Path) -> Option<Value> {
    let req: Value = serde_json::from_slice(line).ok()?;
    let id = req
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| valid_id(id))?
        .to_string();
    match check(&req, config) {
        Err(e) => {
            eprintln!("relay: refused {id}: {e}");
            Some(
                json!({"id": id, "code": REFUSED, "stdout": "", "stderr": format!("podio: {e}\n")}),
            )
        }
        Ok(ok) => {
            let res = execute(exe, &ok, &config.scope);
            let verb = ok
                .argv
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            eprintln!("relay: {} {verb} -> {}", ok.actor, res["code"]);
            Some(res)
        }
    }
}

/// Reads one line of at most `max` bytes. Ok(None) at end of input; an over-long line is an error.
fn read_line(r: &mut impl BufRead, max: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let n = r.take(max as u64 + 1).read_until(b'\n', &mut line)?;
    if n == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    } else if line.len() > max {
        return Err(std::io::Error::other("a line over the relay's limit"));
    }
    Ok(Some(line))
}

fn serve_connection(
    stdout: ChildStdout,
    mut stdin: ChildStdin,
    config: &Config,
    exe: &Path,
) -> Result<(), String> {
    let mut reader = BufReader::new(stdout);
    while let Some(line) = read_line(&mut reader, MAX_LINE).map_err(|e| e.to_string())? {
        let Some(res) = answer(&line, config, exe) else {
            continue;
        };
        let mut text = res.to_string();
        text.push('\n');
        if stdin
            .write_all(text.as_bytes())
            .and_then(|()| stdin.flush())
            .is_err()
        {
            break;
        }
    }
    Ok(())
}

fn ssh(host: &str, remote: &str) -> Result<Child, String> {
    let program = std::env::var_os("PODIO_RELAY_SSH")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| OsString::from("ssh"));
    Command::new(program)
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "--",
            host,
            remote,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't start ssh: {e}"))
}

fn relay(host: &str, config: &Config, remote: &str, once: bool) -> Result<(), String> {
    if host.starts_with('-') {
        return Err(format!("{host} is not an ssh host"));
    }
    let exe = std::env::current_exe().map_err(|e| format!("can't find this binary: {e}"))?;
    let mut backoff = 2;
    loop {
        let mut child = ssh(host, remote)?;
        eprintln!("relay: connected to {host}");
        let out = child.stdout.take().expect("piped");
        let input = child.stdin.take().expect("piped");
        let served = serve_connection(out, input, config, &exe);
        let _ = child.kill();
        let _ = child.wait();
        if let Err(e) = served {
            eprintln!("relay: {host}: {e}");
        }
        if once {
            return Ok(());
        }
        eprintln!("relay: {host} disconnected; retrying in {backoff}s");
        std::thread::sleep(Duration::from_secs(backoff));
        backoff = (backoff * 2).min(60);
    }
}

fn install(host: Option<&str>, config: &Config, remote: &str) -> Result<(), String> {
    let host = host
        .filter(|h| !h.is_empty() && !h.starts_with('-'))
        .ok_or("relay install <ssh host> --actor domain/<name>")?;
    if !cfg!(target_os = "linux") {
        return Err("relay install supports systemd user services only".into());
    }
    let mut words = vec![
        std::env::current_exe()
            .map_err(|e| e.to_string())?
            .display()
            .to_string(),
        "--scope".into(),
        config.scope.clone(),
        "relay".into(),
        host.to_string(),
        "--remote".into(),
        remote.to_string(),
    ];
    for a in config
        .actors
        .iter()
        .cloned()
        .chain(config.any_task.then(|| "task/*".to_string()))
    {
        words.push("--actor".into());
        words.push(a);
    }
    let exec = words
        .iter()
        .map(|w| systemd_quote(w))
        .collect::<Vec<_>>()
        .join(" ");
    let slug: String = host
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = format!("podio-relay-{slug}");
    let home = std::env::var_os("HOME").ok_or("no HOME")?;
    let unit = PathBuf::from(home).join(format!(".config/systemd/user/{name}.service"));
    fs::create_dir_all(unit.parent().expect("has a parent")).map_err(|e| e.to_string())?;
    let text = format!(
        "[Unit]\nDescription=podio relay to {slug}\nAfter=network-online.target\n\n[Service]\nExecStart={exec}\nRestart=always\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n"
    );
    fs::write(&unit, text).map_err(|e| format!("can't write {}: {e}", unit.display()))?;
    for args in [
        &["--user", "daemon-reload"][..],
        &["--user", "enable", "--now", &name][..],
    ] {
        let ok = Command::new("systemctl")
            .args(args)
            .status()
            .map_err(|e| e.to_string())?;
        if !ok.success() {
            return Err(format!("systemctl {} failed", args.join(" ")));
        }
    }
    println!("{}", json!({"service": name, "host": host}));
    Ok(())
}

/// systemd splits ExecStart on spaces and expands `%` and `$`; quote so each word stays one argument, literally.
fn systemd_quote(w: &str) -> String {
    let escaped = w
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

struct Spool {
    req: PathBuf,
    claimed: PathBuf,
    res: PathBuf,
}

/// `PODIO_SPOOL`, else `~/.local/share/podio/spool`. Point both engines at one folder during the cutover.
fn spool_root() -> Result<PathBuf, String> {
    match std::env::var_os("PODIO_SPOOL").filter(|s| !s.is_empty()) {
        Some(s) => Ok(PathBuf::from(s)),
        None => std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".local/share/podio/spool"))
            .ok_or_else(|| "no HOME and no PODIO_SPOOL".to_string()),
    }
}

const STATE_COMMANDS: &[&str] = &[
    "thread",
    "pr",
    "decision",
    "todo",
    "risk",
    "deploy",
    "spend",
    "send",
    "replied",
    "delivered",
    "resend",
    "undelivered",
    "owed",
    "note",
    "headline",
    "config",
    "policy",
    "digest",
    "inbox",
    "log",
    "ready",
    "build",
    "waiting",
    "pull",
    "learn",
    "proof",
    "audit",
    "settle",
    "receipt-add",
    "gate",
];

/// On a machine without the scope's store, a state command goes through the relay, as the
/// running engine does: `PODIO_VIA=relay` forces it, `local` never routes, otherwise it routes
/// when a spool exists and the store doesn't. Returns the exit code when it routed.
pub fn route() -> Option<ExitCode> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let via = std::env::var("PODIO_VIA").unwrap_or_default();
    let first = argv.first()?.as_str();
    if via == "local"
        || !STATE_COMMANDS.contains(&first)
        || argv.get(1).map(String::as_str) == Some("measure") && first == "spend"
    {
        return None;
    }
    let ctx = Ctx {
        scope: std::env::var("PODIO_SCOPE").ok().filter(|s| !s.is_empty()),
        actor: std::env::var("PODIO_ACTOR")
            .ok()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "central".into()),
    };
    if via != "relay" {
        let spool_exists = spool_root().is_ok_and(|r| r.exists());
        let store_here = ctx.store_path().is_ok_and(|p| p.exists());
        if !spool_exists || store_here {
            return None;
        }
    }
    if !ALLOWED.iter().any(|(c, _)| *c == first) {
        let mut names: Vec<&str> = ALLOWED.iter().map(|(c, _)| *c).collect();
        names.sort_unstable();
        eprintln!(
            "podio: central's state isn't on this machine, and the relay carries only: {}. Ask central for anything else.",
            names.join(", ")
        );
        return Some(ExitCode::from(1));
    }
    Some(client(&ctx, argv))
}

fn spool() -> Result<Spool, String> {
    let root = spool_root()?;
    let s = Spool {
        req: root.join("req"),
        claimed: root.join("claimed"),
        res: root.join("res"),
    };
    for d in [&root, &s.req, &s.claimed, &s.res] {
        make_private_dir(d)?;
    }
    Ok(s)
}

fn make_private_dir(d: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d)
            .map_err(|e| format!("can't make {}: {e}", d.display()))
    }
    #[cfg(not(unix))]
    fs::create_dir_all(d).map_err(|e| format!("can't make {}: {e}", d.display()))
}

/// Writes through a temp name and renames, so a reader never sees half a file; 0600 since requests carry stdin.
fn write_atomic(path: &Path, data: &Value) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("bad path")?;
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let _ = fs::remove_file(&tmp);
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    f.write_all(data.to_string().as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("can't write {}: {e}", path.display()))
}

/// Reads a regular spool file of bounded size; never follows a link planted in the spool.
fn read_spool_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_LINE as u64 {
        return None;
    }
    fs::read(path).ok()
}

fn spool_ids(dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let id = name.strip_suffix(".json")?;
            valid_id(id).then(|| id.to_string())
        })
        .collect();
    ids.sort();
    ids
}

fn spool_serve() -> Result<(), String> {
    let s = spool()?;
    for id in spool_ids(&s.claimed) {
        let _ = write_atomic(
            &s.res.join(format!("{id}.json")),
            &json!({"id": id, "code": DISCONNECTED, "stdout": "", "stderr": "podio: the relay disconnected mid-command; it may have run. Check `podio log` before retrying.\n"}),
        );
        let _ = fs::remove_file(s.claimed.join(format!("{id}.json")));
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            let line = read_line(&mut input, MAX_LINE);
            let done = !matches!(line, Ok(Some(_)));
            if tx.send(line).is_err() || done {
                return;
            }
        }
    });
    let mut out = std::io::stdout().lock();
    loop {
        for id in spool_ids(&s.req) {
            let claimed = s.claimed.join(format!("{id}.json"));
            if fs::rename(s.req.join(format!("{id}.json")), &claimed).is_err() {
                continue;
            }
            let req = read_spool_file(&claimed)
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .filter(|r| r.get("id").and_then(Value::as_str) == Some(id.as_str()));
            let Some(req) = req else {
                let _ = write_atomic(
                    &s.res.join(format!("{id}.json")),
                    &json!({"id": id, "code": REFUSED, "stdout": "", "stderr": "podio: the relay request was malformed; nothing ran\n"}),
                );
                let _ = fs::remove_file(&claimed);
                continue;
            };
            writeln!(out, "{req}")
                .and_then(|()| out.flush())
                .map_err(|e| e.to_string())?;
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) | Ok(Ok(None)) => return Ok(()),
            Ok(Err(e)) => return Err(e.to_string()),
            Ok(Ok(Some(line))) => {
                let Ok(res) = serde_json::from_slice::<Value>(&line) else {
                    continue;
                };
                let Some(id) = res
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|i| valid_id(i))
                else {
                    continue;
                };
                write_atomic(&s.res.join(format!("{id}.json")), &res)?;
                let _ = fs::remove_file(s.claimed.join(format!("{id}.json")));
            }
        }
    }
}

fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.write_u32(std::process::id());
    format!("{secs}-{:08x}", h.finish() as u32)
}

/// `settle <file>` names a file on this machine: send its text on stdin instead.
fn carry(argv: Vec<String>) -> Result<(Vec<String>, Option<String>), String> {
    if argv.first().map(String::as_str) == Some("settle") && argv.len() >= 2 && argv[1] != "-" {
        let text = fs::read_to_string(&argv[1]).map_err(|e| format!("settle: {e}"))?;
        let mut rest = vec![argv[0].clone(), "-".into()];
        rest.extend_from_slice(&argv[2..]);
        return Ok((rest, Some(text)));
    }
    let unsupported = [("todo", "add", "--apply"), ("spend", "add", "--session")];
    for (c, v, flag) in unsupported {
        if argv.first().map(String::as_str) == Some(c)
            && argv.get(1).map(String::as_str) == Some(v)
            && argv
                .iter()
                .any(|a| a == flag || a.starts_with(&format!("{flag}=")))
        {
            return Err(format!(
                "{c} {v} {flag} names a file on this machine; this client can't carry it yet"
            ));
        }
    }
    Ok((argv, None))
}

fn client(ctx: &Ctx, argv: Vec<String>) -> ExitCode {
    match send(ctx, argv) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("podio: {e}");
            ExitCode::from(1)
        }
    }
}

fn send(ctx: &Ctx, argv: Vec<String>) -> Result<ExitCode, String> {
    let s = spool()?;
    let (argv, carried) = carry(argv)?;
    let stdin = match carried {
        Some(t) => t,
        None if argv.iter().any(|a| a == "-") => {
            let mut buf = Vec::new();
            std::io::stdin()
                .take(MAX_STDIN as u64 + 1)
                .read_to_end(&mut buf)
                .map_err(|e| e.to_string())?;
            String::from_utf8(buf).map_err(|_| "stdin must be UTF-8 text")?
        }
        None => String::new(),
    };
    if stdin.len() > MAX_STDIN {
        return Err("stdin over 64 KB is not carried by the relay".into());
    }
    let id = new_id();
    let env: BTreeMap<&str, Option<&str>> = [
        ("PODIO_SCOPE", ctx.scope.as_deref()),
        ("PODIO_ACTOR", Some(ctx.actor.as_str())),
    ]
    .into();
    let first = argv.first().cloned().unwrap_or_default();
    let wait_claimed =
        Duration::from_secs(WAIT_CLAIMED) + timeout_for(&argv) - Duration::from_secs(RUN_TIMEOUT);
    let req_path = s.req.join(format!("{id}.json"));
    write_atomic(
        &req_path,
        &json!({"id": id, "argv": argv, "stdin": stdin, "env": env}),
    )?;
    let res_path = s.res.join(format!("{id}.json"));
    let start = Instant::now();
    loop {
        if let Some(bytes) = read_spool_file(&res_path) {
            if let Ok(r) = serde_json::from_slice::<Value>(&bytes) {
                let _ = fs::remove_file(&res_path);
                print!("{}", r["stdout"].as_str().unwrap_or(""));
                eprint!("{}", r["stderr"].as_str().unwrap_or(""));
                let _ = std::io::stdout().flush();
                let code = r["code"].as_i64().unwrap_or(1);
                return Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)));
            }
        }
        let waited = start.elapsed();
        if waited > Duration::from_secs(WAIT_UNCLAIMED) && fs::remove_file(&req_path).is_ok() {
            return Err("the relay from central's machine isn't connected, so nothing ran. Send central the same content with t3_thread_send, and tell it the relay is down.".into());
        }
        if waited > wait_claimed {
            return Err(format!("the relay took the command ({id}, {first}) but no result came back; it may have run. Check with `podio log` through central before retrying."));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(actors: &[&str]) -> Config {
        let ctx = Ctx {
            scope: Some("work".into()),
            actor: "central".into(),
        };
        Config::new(&ctx, actors.iter().map(|a| a.to_string()).collect()).unwrap()
    }

    fn req(argv: &[&str], actor: Option<&str>) -> Value {
        json!({"id": "1700000000-abcdef12", "argv": argv, "stdin": "", "env": {"PODIO_SCOPE": "work", "PODIO_ACTOR": actor}})
    }

    fn refused(r: Value, cfg: &Config) -> String {
        check(&r, cfg).expect_err("refused")
    }

    #[test]
    fn carries_an_allowed_command_as_the_configured_actor() {
        let cfg = config(&["domain/web"]);
        let ok = check(&req(&["todo", "add", "x"], None), &cfg).unwrap();
        assert_eq!(ok.actor, "domain/web");
        let ok = check(&req(&["send", "hi"], Some("domain/web")), &cfg).unwrap();
        assert_eq!(ok.argv, ["send", "hi"]);
    }

    #[test]
    fn refuses_central_and_other_actors() {
        let cfg = config(&["domain/web"]);
        assert!(refused(req(&["send", "x"], Some("central")), &cfg).contains("doesn't carry"));
        assert!(refused(req(&["send", "x"], Some("domain/api")), &cfg).contains("doesn't carry"));
        assert!(refused(req(&["send", "x"], Some("user/me")), &cfg).contains("doesn't carry"));
        assert!(refused(req(&["send", "x"], Some("kit/page")), &cfg).contains("doesn't carry"));
        let two = config(&["domain/web", "domain/api"]);
        assert!(refused(req(&["send", "x"], None), &two).contains("PODIO_ACTOR"));
    }

    #[test]
    fn refuses_configuring_central() {
        let ctx = Ctx {
            scope: Some("work".into()),
            actor: "central".into(),
        };
        for a in ["central", "user/me", "kit/page", "domain", "nonsense"] {
            assert!(Config::new(&ctx, vec![a.into()]).is_err(), "{a}");
        }
        let none = Ctx {
            scope: None,
            actor: "central".into(),
        };
        assert!(Config::new(&none, vec!["domain/web".into()]).is_err());
    }

    #[test]
    fn refuses_another_scope() {
        let cfg = config(&["domain/web"]);
        let r = json!({"id": "a1", "argv": ["send", "x"], "env": {"PODIO_SCOPE": "other"}});
        assert!(refused(r, &cfg).contains("scope"));
    }

    #[test]
    fn refuses_commands_and_verbs_off_the_list() {
        let cfg = config(&["domain/web"]);
        for argv in [
            &["config", "set", "x"][..],
            &["relay", "h"],
            &["spool-serve"],
            &["prove", "--", "sh"],
            &["todo", "rm", "1"],
            &["decision", "answer", "1"],
            &["inbox"],
            &["spend", "measure"],
            &["gate", "set"],
            &[],
            &["--help"],
        ] {
            let e = refused(req(argv, None), &cfg);
            assert!(
                e.contains("carries only") || e.contains("only"),
                "{argv:?}: {e}"
            );
        }
        check(&req(&["inbox", "--status"], None), &cfg).unwrap();
    }

    #[test]
    fn refuses_setting_another_thread() {
        let cfg = config(&["domain/web"]);
        assert!(refused(req(&["thread", "set", "api", "next=x"], None), &cfg).contains("own row"));
        assert!(refused(req(&["thread", "set"], None), &cfg).contains("own row"));
        check(&req(&["thread", "set", "web", "next=x"], None), &cfg).unwrap();
    }

    #[test]
    fn refuses_actor_and_scope_flags_in_any_spelling() {
        let cfg = config(&["domain/web"]);
        for flag in [
            "--as",
            "--as=central",
            "--a",
            "--scope",
            "--scope=x",
            "--sc",
            "--s=x",
            "-s",
            "-sx",
            "-vs",
        ] {
            let e = refused(req(&["send", flag, "x"], None), &cfg);
            assert!(e.contains("--as and --scope"), "{flag}: {e}");
        }
        check(&req(&["send", "--", "-5", "--to=central"], None), &cfg).unwrap();
    }

    #[test]
    fn limits_a_task_to_its_commands() {
        let cfg = config(&["task/*"]);
        check(&req(&["proof", "x"], Some("task/t1")), &cfg).unwrap();
        assert!(refused(req(&["send", "x"], Some("task/t1")), &cfg).contains("may run only"));
        assert!(refused(req(&["proof", "x"], Some("domain/web")), &cfg).contains("doesn't carry"));
        assert!(refused(req(&["proof", "x"], None), &cfg).contains("PODIO_ACTOR"));
    }

    #[test]
    fn refuses_bad_ids_and_shapes() {
        let cfg = config(&["domain/web"]);
        for id in ["../x", "a/b", "", ".hidden", "a.json", &"x".repeat(65)] {
            let r = json!({"id": id, "argv": ["send", "x"]});
            assert!(refused(r, &cfg).contains("id"), "{id}");
        }
        assert!(refused(json!({"id": 5, "argv": ["send"]}), &cfg).contains("id"));
        assert!(refused(json!({"id": "a", "argv": "send x"}), &cfg).contains("argv"));
        assert!(refused(json!({"id": "a", "argv": ["send", 1]}), &cfg).contains("strings"));
        assert!(refused(json!({"id": "a", "argv": ["send", "a\u{0}b"]}), &cfg).contains("NUL"));
        assert!(refused(json!({"id": "a", "argv": ["send"], "stdin": 3}), &cfg).contains("text"));
    }

    #[test]
    fn bounds_sizes() {
        let cfg = config(&["domain/web"]);
        let big = "x".repeat(MAX_STDIN + 1);
        let r = json!({"id": "a", "argv": ["send", "-"], "stdin": big});
        assert!(refused(r, &cfg).contains("64 KB"));
        let many: Vec<String> = std::iter::once("send".to_string())
            .chain((0..MAX_ARGS).map(|i| i.to_string()))
            .collect();
        assert!(refused(json!({"id": "a", "argv": many}), &cfg).contains("too long"));
        let long = "y".repeat(MAX_ARGV_BYTES);
        assert!(refused(json!({"id": "a", "argv": ["send", long]}), &cfg).contains("too long"));
    }

    #[test]
    fn answers_only_requests_with_a_usable_id() {
        let cfg = config(&["domain/web"]);
        let exe = Path::new("/nonexistent");
        assert!(answer(br#"{"id":"../x","argv":["send"]}"#, &cfg, exe).is_none());
        assert!(answer(b"not json", &cfg, exe).is_none());
        let r = answer(br#"{"id":"a1","argv":["config"]}"#, &cfg, exe).unwrap();
        assert_eq!(r["code"], REFUSED);
        assert_eq!(r["id"], "a1");
    }

    #[test]
    fn timeouts_follow_long_commands() {
        assert_eq!(timeout_for(&["audit".into()]), Duration::from_secs(1950));
        assert_eq!(timeout_for(&["send".into()]), Duration::from_secs(150));
    }

    #[test]
    fn reads_bounded_lines() {
        let mut r = BufReader::new(&b"abc\ndefgh\n"[..]);
        assert_eq!(read_line(&mut r, 4).unwrap(), Some(b"abc".to_vec()));
        assert!(read_line(&mut r, 4).is_err());
        let mut r = BufReader::new(&b"abcd\n"[..]);
        assert_eq!(read_line(&mut r, 4).unwrap(), Some(b"abcd".to_vec()));
        assert_eq!(read_line(&mut r, 4).unwrap(), None);
    }

    #[test]
    fn keeps_the_tail_of_output() {
        assert_eq!(tail_text(b"hello world", 5), "world");
        let kept = read_tail(&vec![b'z'; 100_000][..], 10);
        assert!(kept.len() >= 10 && kept.len() <= 20 + 8192);
    }

    #[test]
    fn quotes_unit_words() {
        assert_eq!(systemd_quote("a b%$\"\\"), "\"a b%%$$\\\"\\\\\"");
    }
}
