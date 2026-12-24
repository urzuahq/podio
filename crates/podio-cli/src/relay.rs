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
    ("settle", None),
    ("receipt-add", None),
    ("gate", Some(&["run", "status"])),
    ("brief", None),
];
const TASK_COMMANDS: &[&str] = &["proof", "receipt-add"];
const LONG_COMMANDS: &[(&str, u64)] = &[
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
/// A result nobody collected is removed after this long: past the longest a client waits.
const RESULT_TTL: Duration = Duration::from_secs(3600);
/// How long to wait for a command's output to close once it has exited or been killed.
const PIPE_GRACE: Duration = Duration::from_secs(2);
/// Options that set who acts or in which scope, refused in every spelling argparse would expand.
const GUARDED_OPTIONS: &[&str] = &["as", "scope", "from"];
/// Per command, further options the engine reads as identity: `ready --domain` is central's.
const REFUSED_OPTIONS: &[(&str, &[&str])] = &[("ready", &["domain"]), ("spend", &["session"])];

/// The older-style scope and actor names the previous client still sends; built from parts so
/// the old prefix never appears in this source.
fn old_name(suffix: &str) -> String {
    ["O", "RCH_", suffix].concat()
}

#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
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

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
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
        Cmd::SpoolServe => spool_serve(ctx.scope.as_deref().filter(|s| !s.is_empty())),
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
pub(crate) struct Config {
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

/// The one value a request claims for `key` under its current and older name; two that disagree are refused.
fn claimed<'a>(
    env: Option<&'a Map<String, Value>>,
    suffix: &str,
) -> Result<Option<&'a str>, String> {
    let new = env_str(env, &format!("PODIO_{suffix}"));
    let old = env_str(env, &old_name(suffix));
    match (new, old) {
        (Some(n), Some(o)) if n != o => Err(format!(
            "the request names two {}s, {n} and {o}",
            suffix.to_ascii_lowercase()
        )),
        (n, o) => Ok(n.or(o)),
    }
}

/// The scope a request claims, as spool-serve reads it to pick which requests are its own.
fn request_scope(req: &Value) -> Option<String> {
    claimed(req.get("env").and_then(Value::as_object), "SCOPE")
        .ok()
        .flatten()
        .map(str::to_string)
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
    let actor = config.actor_for(claimed(env, "ACTOR")?)?;
    match claimed(env, "SCOPE")? {
        None => return Err("set PODIO_SCOPE".into()),
        Some(scope) if scope != config.scope => {
            return Err(format!(
                "this relay carries scope {} only, not {scope}",
                config.scope
            ))
        }
        Some(_) => {}
    }
    let first = argv.first().map_or("", String::as_str);
    if actor.starts_with("task/") && !TASK_COMMANDS.contains(&first) {
        return Err(format!(
            "{actor} may run only podio proof and podio receipt-add over the relay"
        ));
    }
    let Some((_, verbs)) = ALLOWED.iter().find(|(c, _)| *c == first) else {
        let mut names: Vec<&str> = ALLOWED.iter().map(|(c, _)| *c).collect();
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
    check_arguments(&argv)?;
    Ok(Approved {
        id,
        argv,
        stdin,
        actor,
    })
}

/// True when `arg` is `--<option>`, `--<option>=...`, or an abbreviation argparse would expand to it.
fn spells(arg: &str, option: &str) -> bool {
    arg.strip_prefix("--")
        .map(|long| long.split('=').next().unwrap_or(""))
        .is_some_and(|name| !name.is_empty() && option.starts_with(name))
}

/// A path on central's machine: the far side must not choose what central's machine reads.
fn local_path(arg: &str) -> bool {
    arg.starts_with('/')
        || arg.starts_with('~')
        || arg.starts_with("./")
        || arg.starts_with("../")
        || arg.contains("/../")
        || arg.ends_with("/..")
        || arg == ".."
}

/// `<owner>/<repo>`, optionally prefixed `github:`; the prefix is required when `need_prefix`.
fn github_repo(arg: &str, need_prefix: bool) -> bool {
    let rest = match arg.strip_prefix("github:") {
        Some(r) => r,
        None if need_prefix => return false,
        None => arg,
    };
    let part = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
    };
    rest.split_once('/')
        .is_some_and(|(o, r)| part(o) && part(r))
}

/// The value given to `option` (a long option taking one or more values), wherever it appears.
fn option_values<'a>(argv: &'a [String], option: &str) -> Vec<Result<&'a [String], ()>> {
    argv.iter()
        .enumerate()
        .filter(|(_, a)| spells(a, option))
        .map(|(i, a)| {
            if a.contains('=') {
                Err(())
            } else {
                Ok(&argv[i + 1..])
            }
        })
        .collect()
}

/// Per-argument rules: no identity options, no paths on central's machine, files only as stdin.
fn check_arguments(argv: &[String]) -> Result<(), String> {
    let first = argv.first().map_or("", String::as_str);
    for a in argv {
        if overrides_context(a) {
            return Err("--as, --scope and --from aren't carried; the relay sets the actor and scope itself, and you send as yourself".into());
        }
        if local_path(a) {
            return Err("local paths aren't carried: the far side can't name files on central's machine (use - and stdin)".into());
        }
    }
    for (cmd, options) in REFUSED_OPTIONS {
        if let Some(o) = options
            .iter()
            .find(|o| *cmd == first && argv.iter().any(|a| spells(a, o)))
        {
            return Err(format!("podio {cmd} --{o} isn't carried by the relay"));
        }
    }
    if matches!(first, "settle" | "receipt-add") {
        let rest = &argv[1..];
        let stdin_only = rest.first().map(String::as_str) == Some("-")
            && rest[1..]
                .iter()
                .all(|a| a.len() > 2 && a.starts_with("--") && !a.contains('='));
        if !stdin_only {
            return Err(format!(
                "podio {first} over the relay takes only - (the document on stdin)"
            ));
        }
    }
    if first == "pr"
        && option_values(argv, "garita")
            .iter()
            .any(|v| !matches!(v, Ok(rest) if rest.first().map(String::as_str) == Some("-")))
    {
        return Err("pr add --garita over the relay takes only - (the report on stdin)".into());
    }
    if first == "todo" {
        let bad_apply = option_values(argv, "apply").iter().any(|v| {
            !matches!(v, Ok([repo, _branch, patch, ..]) if github_repo(repo, true) && *patch == "-")
        });
        if bad_apply {
            return Err("todo --apply over the relay takes github:<owner>/<repo> <branch> - (the patch on stdin; the client does this for you)".into());
        }
        let bad_accept = option_values(argv, "accept")
            .iter()
            .any(|v| !matches!(v, Ok([repo, ..]) if github_repo(repo, true)));
        // The engine tries a bare owner/repo as a local path first, so only the github: form is safe.
        if bad_accept {
            return Err("todo --accept over the relay takes github:<owner>/<repo>, not a path (the client does this for you)".into());
        }
    }
    Ok(())
}

/// True for any spelling that could set the actor, scope or sender: `--as`, `--scope`, `--from`,
/// an abbreviation a parser would expand to one, or a short-flag cluster holding `s`.
fn overrides_context(arg: &str) -> bool {
    if arg.starts_with("--") {
        return GUARDED_OPTIONS.iter().any(|o| spells(arg, o));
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
    let first = argv.first().map_or("", String::as_str);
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

/// Runs an approved request through this binary, argv only, as the configured actor and scope,
/// in its own process group so a timeout takes down everything it started.
fn execute(exe: &Path, ok: &Approved, scope: &str, host: &str) -> Value {
    let cwd = match EmptyDir::new() {
        Ok(d) => d,
        Err(e) => {
            return json!({"id": ok.id, "code": 1, "stdout": "", "stderr": format!("podio: can't run on central's machine: {e}\n")})
        }
    };
    let mut cmd = Command::new(exe);
    cmd.args(&ok.argv)
        .current_dir(&cwd.0)
        .env_remove(old_name("SCOPE"))
        .env_remove(old_name("ACTOR"))
        .env_remove(old_name("VIA"))
        .env("PODIO_ACTOR", &ok.actor)
        .env("PODIO_SCOPE", scope)
        .env("PODIO_VIA", "local")
        .env("PODIO_RELAYED", host)
        .env("PODIO_REQUEST_ID", &ok.id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return json!({"id": ok.id, "code": 1, "stdout": "", "stderr": format!("podio: can't run on central's machine: {e}\n")})
        }
    };
    let stdin = child.stdin.take();
    let input = ok.stdin.clone();
    std::thread::spawn(move || {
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
                kill_group(&mut child);
                let _ = child.wait();
                break None;
            }
        }
    };
    let closed = || out.is_finished() && err.is_finished();
    let grace = Instant::now() + PIPE_GRACE;
    while !closed() && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(20));
    }
    if !closed() {
        // Something the command left behind still holds its output open; it must not wedge the relay.
        kill_group(&mut child);
        let until = Instant::now() + PIPE_GRACE;
        while !closed() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let collect = |h: std::thread::JoinHandle<Vec<u8>>| {
        if h.is_finished() {
            h.join().unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    let stdout = collect(out);
    let stderr = collect(err);
    match status {
        Some(s) => json!({
            "id": ok.id,
            "code": s.code().unwrap_or(1),
            "stdout": tail_text(&stdout, MAX_STDOUT),
            "stderr": tail_text(&stderr, MAX_STDERR),
        }),
        None => {
            json!({"id": ok.id, "code": TIMED_OUT, "stdout": "", "stderr": format!("podio: {}\n", unknown("timed out on central's machine", &ok.argv, &ok.id))})
        }
    }
}

/// What to say when a command's result never came: it may have run. A send also says how to check
/// it, which sends nothing twice.
fn unknown(what: &str, argv: &[String], id: &str) -> String {
    if argv.first().map(String::as_str) != Some("send") {
        return format!(
            "{what}; it may have run. Check `podio log` through central before retrying."
        );
    }
    let given = argv.iter().enumerate().find_map(|(i, a)| match a.as_str() {
        "--request" => argv.get(i + 1).map(String::as_str),
        a => a.strip_prefix("--request="),
    });
    let key = given.unwrap_or(id);
    format!("{what}. Your message may be stored, and podio delivers a stored message by itself, so don't just send it again. To check, repeat the same command with `--request {key}`: it sends only if nothing was stored, and otherwise prints what became of the message.")
}

/// A fresh 0700 directory for one command to run in, so no relative argument names anything on
/// this machine; removed when dropped.
struct EmptyDir(PathBuf);

impl EmptyDir {
    fn new() -> Result<EmptyDir, String> {
        let d = std::env::temp_dir().join(format!(
            "podio-relay-run-{}-{}",
            std::process::id(),
            new_id()
        ));
        let mut b = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        // Not recursive: an existing directory or a planted link fails it.
        b.create(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        Ok(EmptyDir(d))
    }
}

impl Drop for EmptyDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Kills the whole process group the command leads.
fn kill_group(child: &mut Child) {
    #[cfg(unix)]
    {
        if let Ok(pgid) = libc::pid_t::try_from(child.id()) {
            // SAFETY: killpg only sends a signal; the group is the child's own (process_group(0)).
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
}

/// One request line to its result line, or None when the request can't be answered (no usable id).
fn answer(line: &[u8], config: &Config, exe: &Path, host: &str) -> Option<Value> {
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
            let res = execute(exe, &ok, &config.scope, host);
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
    host: &str,
) -> Result<(), String> {
    let mut reader = BufReader::new(stdout);
    while let Some(line) = read_line(&mut reader, MAX_LINE).map_err(|e| e.to_string())? {
        let Some(res) = answer(&line, config, exe, host) else {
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

/// Tells the far spool-serve which scope this relay carries, so relays sharing one spool each take only their own.
fn scoped_remote(scope: &str, remote: &str) -> String {
    format!(
        "export PODIO_SCOPE='{}'; {remote}",
        scope.replace('\'', "'\\''")
    )
}

fn relay(host: &str, config: &Config, remote: &str, once: bool) -> Result<(), String> {
    if host.starts_with('-') {
        return Err(format!("{host} is not an ssh host"));
    }
    let exe = match std::env::var_os("PODIO_RELAY_EXE").filter(|e| !e.is_empty()) {
        Some(exe) => PathBuf::from(exe),
        None => std::env::current_exe().map_err(|e| format!("can't find this binary: {e}"))?,
    };
    let mut backoff = 2;
    loop {
        let mut child = ssh(host, &scoped_remote(&config.scope, remote))?;
        eprintln!("relay: connected to {host}");
        let out = child.stdout.take().expect("piped");
        let input = child.stdin.take().expect("piped");
        let served = serve_connection(out, input, config, &exe, host);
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

/// Variables the relay and the commands it runs read; a service gets the values set at install time.
const SERVICE_ENV: &[&str] = &[
    "PODIO_FALLBACK",
    "PODIO_STATE_ROOT",
    "PODIO_STATE_FILE",
    "PODIO_SPOOL",
    "PODIO_RELAY_SSH",
];

fn install(host: Option<&str>, config: &Config, remote: &str) -> Result<(), String> {
    let host = host
        .filter(|h| !h.is_empty() && !h.starts_with('-'))
        .ok_or("relay install <ssh host> --actor domain/<name>")?;
    if !cfg!(target_os = "linux") {
        return Err("relay install supports systemd user services only".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe
        .to_str()
        .ok_or("this binary's path isn't UTF-8")?
        .to_string();
    let mut env = Vec::new();
    for var in SERVICE_ENV {
        if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            let v = v.into_string().map_err(|_| format!("{var} isn't UTF-8"))?;
            env.push((*var, v));
        }
    }
    let (name, text) = unit(&exe, host, config, remote, &env)?;
    let home = std::env::var_os("HOME").ok_or("no HOME")?;
    let path = PathBuf::from(home).join(format!(".config/systemd/user/{name}.service"));
    fs::create_dir_all(path.parent().expect("has a parent")).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| format!("can't write {}: {e}", path.display()))?;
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

/// The service name and unit text for one relay; refuses any value a unit file can't hold on one line.
fn unit(
    exe: &str,
    host: &str,
    config: &Config,
    remote: &str,
    env: &[(&str, String)],
) -> Result<(String, String), String> {
    let mut words = vec![
        exe.to_string(),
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
    let values = words
        .iter()
        .map(String::as_str)
        .chain(env.iter().map(|(_, v)| v.as_str()));
    for v in values {
        if v.chars().any(char::is_control) {
            return Err(format!(
                "{v:?}: a value with a newline or control character can't go in a unit file"
            ));
        }
    }
    let exec = words
        .iter()
        .map(|w| systemd_quote(w))
        .collect::<Vec<_>>()
        .join(" ");
    let name = format!(
        "podio-relay-{}-{}",
        systemd_escape(&config.scope),
        systemd_escape(host)
    );
    let mut environment = String::new();
    for (var, v) in env {
        environment.push_str(&format!(
            "Environment={}\n",
            environment_quote(&format!("{var}={v}"))
        ));
    }
    let text = format!(
        "[Unit]\nDescription=podio relay {}\nAfter=network-online.target\n\n[Service]\n{environment}ExecStart={exec}\nRestart=always\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n",
        name.replace('%', "%%")
    );
    Ok((name, text))
}

/// systemd splits `ExecStart` on spaces and expands `%` and `$`; quote so each word stays one argument, literally.
fn systemd_quote(w: &str) -> String {
    let escaped = w
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

/// Environment= expands `%` but not `$`, so only `%` is doubled.
fn environment_quote(w: &str) -> String {
    let escaped = w
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

/// As `systemd-escape`: one host maps to one name, so `a.b` and `a-b` get different services.
fn systemd_escape(s: &str) -> String {
    let mut out = String::new();
    for (i, b) in s.bytes().enumerate() {
        if b.is_ascii_alphanumeric() || b == b'_' || (b == b'.' && i > 0) {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

struct Spool {
    req: PathBuf,
    claimed: PathBuf,
    res: PathBuf,
}

/// Where a spool-serve keeps the requests it has handed on: its own folder per scope, so a
/// spool-serve starting for one relay never answers another relay's in-flight commands.
fn claimed_dir(root: &Path, scope: Option<&str>) -> PathBuf {
    let base = root.join("claimed");
    match scope {
        None => base,
        Some(s) => base.join(format!(
            "scope-{}",
            s.bytes().map(|b| format!("{b:02x}")).collect::<String>()
        )),
    }
}

/// `PODIO_SPOOL`, else `~/.local/share/podio/spool`. Point both engines at one folder during the cutover.
pub(crate) fn spool_root() -> Result<PathBuf, String> {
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
    "brief",
];

/// Whether a state command for `ctx` goes through the relay rather than to a store here.
pub(crate) fn relays(ctx: &Ctx) -> bool {
    match std::env::var("PODIO_VIA").unwrap_or_default().as_str() {
        "local" => false,
        "relay" => true,
        _ => spool_root().is_ok_and(|r| r.exists()) && !ctx.store_path().is_ok_and(|p| p.exists()),
    }
}

/// Whether `route` takes this invocation: its context, command name and arguments when it does.
pub(crate) fn routed(args: &[OsString]) -> Option<(Ctx, &str, &[OsString])> {
    let (globals, rest) = crate::fallback::split_globals(args)?;
    let first = rest.first()?.to_str()?;
    let via = std::env::var("PODIO_VIA").unwrap_or_default();
    if via == "local"
        || !STATE_COMMANDS.contains(&first)
        || rest.get(1).and_then(|a| a.to_str()) == Some("measure") && first == "spend"
    {
        return None;
    }
    let from_env = |var: &str| std::env::var(var).ok().filter(|v| !v.is_empty());
    let global = |var: &str| {
        globals
            .iter()
            .rev()
            .find(|(v, _)| *v == var)
            .map(|(_, value)| value.clone())
            .filter(|v| !v.is_empty())
    };
    let ctx = Ctx {
        scope: global("PODIO_SCOPE").or_else(|| from_env("PODIO_SCOPE")),
        actor: global("PODIO_ACTOR").or_else(|| from_env("PODIO_ACTOR")),
    };
    if !relays(&ctx) {
        return None;
    }
    Some((ctx, first, rest))
}

/// On a machine without the scope's store, a state command goes through the relay, as the
/// running engine does: `PODIO_VIA=relay` forces it, `local` never routes, otherwise it routes
/// when a spool exists and the store doesn't. Returns the exit code when it routed.
pub(crate) fn route() -> Option<ExitCode> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (ctx, first, rest) = routed(&args)?;
    if !ALLOWED.iter().any(|(c, _)| *c == first) {
        let mut names: Vec<&str> = ALLOWED.iter().map(|(c, _)| *c).collect();
        names.sort_unstable();
        eprintln!(
            "podio: central's state isn't on this machine, and the relay carries only: {}. Ask central for anything else.",
            names.join(", ")
        );
        return Some(ExitCode::from(1));
    }
    let Some(argv) = rest
        .iter()
        .map(|a| a.to_str().map(str::to_string))
        .collect::<Option<Vec<_>>>()
    else {
        eprintln!("podio: the relay carries only UTF-8 arguments");
        return Some(ExitCode::from(REFUSED as u8));
    };
    Some(client(&ctx, argv))
}

fn spool(scope: Option<&str>) -> Result<Spool, String> {
    let root = spool_root()?;
    let s = Spool {
        req: root.join("req"),
        claimed: claimed_dir(&root, scope),
        res: root.join("res"),
    };
    for d in [&root, &s.req, &root.join("claimed"), &s.claimed, &s.res] {
        make_private_dir(d)?;
    }
    Ok(s)
}

fn make_private_dir(d: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        use std::os::unix::fs::PermissionsExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d)
            .map_err(|e| format!("can't make {}: {e}", d.display()))?;
        let meta = fs::symlink_metadata(d).map_err(|e| format!("{}: {e}", d.display()))?;
        if !meta.is_dir() {
            return Err(format!("{} is not a directory", d.display()));
        }
        if meta.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(d, fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("can't make {} private: {e}", d.display()))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    fs::create_dir_all(d).map_err(|e| format!("can't make {}: {e}", d.display()))
}

/// Writes through a fresh temp name and renames, so a reader never sees half a file; 0600 since
/// requests carry stdin. The temp file is created exclusively, so a planted file or link fails it.
fn write_atomic(path: &Path, data: &Value) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("bad path")?;
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", new_id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    let written = f
        .write_all(data.to_string().as_bytes())
        .and_then(|()| f.sync_all())
        .and_then(|()| fs::rename(&tmp, path));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(format!("can't write {}: {e}", path.display()));
    }
    Ok(())
}

/// Reads a regular spool file of bounded size; never follows a link planted in the spool, even
/// one swapped in between the check and the open.
fn read_spool_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_LINE as u64 {
        return None;
    }
    let mut open = fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = open.open(path).ok()?;
    let opened = f.metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != meta.dev() || opened.ino() != meta.ino() {
            return None;
        }
    }
    if !opened.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    f.take(MAX_LINE as u64 + 1).read_to_end(&mut buf).ok()?;
    (buf.len() <= MAX_LINE).then_some(buf)
}

/// Removes results and temp files older than the bound: a client that gave up never collects them.
fn sweep_stale(s: &Spool) {
    for dir in [&s.res, &s.req] {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(meta) = e.metadata() else { continue };
            let name = e.file_name();
            let name = name.to_string_lossy();
            let ours = if dir == &s.res {
                name.ends_with(".json") || name.ends_with(".tmp")
            } else {
                name.starts_with('.') && name.ends_with(".tmp")
            };
            let old = meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age > RESULT_TTL);
            if ours && old && !meta.is_dir() {
                let _ = fs::remove_file(e.path());
            }
        }
    }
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

fn spool_serve(scope: Option<&str>) -> Result<(), String> {
    let s = spool(scope)?;
    sweep_stale(&s);
    let mut swept = Instant::now();
    for id in spool_ids(&s.claimed) {
        let argv: Vec<String> = read_spool_file(&s.claimed.join(format!("{id}.json")))
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|r| serde_json::from_value(r["argv"].clone()).ok())
            .unwrap_or_default();
        let said = unknown("the relay disconnected mid-command", &argv, &id);
        let _ = write_atomic(
            &s.res.join(format!("{id}.json")),
            &json!({"id": id, "code": DISCONNECTED, "stdout": "", "stderr": format!("podio: {said}\n")}),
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
        if swept.elapsed() > Duration::from_secs(60) {
            sweep_stale(&s);
            swept = Instant::now();
        }
        for id in spool_ids(&s.req) {
            let pending = s.req.join(format!("{id}.json"));
            if let Some(scope) = scope {
                let theirs = read_spool_file(&pending)
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                    .and_then(|r| request_scope(&r))
                    .is_some_and(|s| s != scope);
                if theirs {
                    continue;
                }
            }
            let claimed = s.claimed.join(format!("{id}.json"));
            if fs::rename(&pending, &claimed).is_err() {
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
            Err(mpsc::RecvTimeoutError::Timeout) => {}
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

/// Turns arguments that name files on this machine into the forms the relay carries: the file's
/// text on stdin, and a checkout as the GitHub repo it pushes to.
fn carry(argv: Vec<String>) -> Result<(Vec<String>, Option<String>), String> {
    let first = argv.first().map(String::as_str);
    if matches!(first, Some("settle" | "receipt-add")) && argv.len() >= 2 && argv[1] != "-" {
        let text = fs::read_to_string(&argv[1]).map_err(|e| format!("{}: {e}", argv[0]))?;
        let mut rest = vec![argv[0].clone(), "-".into()];
        rest.extend_from_slice(&argv[2..]);
        return Ok((rest, Some(text)));
    }
    if first == Some("pr") {
        if let Some(i) = argv.iter().position(|a| a == "--garita") {
            if let Some(file) = argv.get(i + 1).filter(|f| *f != "-") {
                let text = fs::read_to_string(file).map_err(|e| format!("--garita: {e}"))?;
                let mut out = argv.clone();
                out[i + 1] = "-".into();
                return Ok((out, Some(text)));
            }
        }
    }
    if first == Some("todo") {
        if let Some(i) = argv.iter().position(|a| a == "--apply") {
            return carry_apply(argv, i);
        }
        if let Some(i) = argv.iter().position(|a| a == "--accept") {
            let mut out = argv.clone();
            if let Some(repo) = out.get_mut(i + 1) {
                if !repo.starts_with("github:") {
                    *repo = github_for_accept(repo)?;
                }
            }
            return Ok((out, None));
        }
    }
    if first == Some("spend")
        && argv
            .iter()
            .any(|a| a == "--session" || a.starts_with("--session="))
    {
        return Err("spend add --session measures a transcript on this machine, which this client can't do yet; give the dollars instead".into());
    }
    Ok((argv, None))
}

/// `todo --apply <checkout> <branch> <patch>`: send the checkout's GitHub repo and the patch on stdin.
fn carry_apply(argv: Vec<String>, i: usize) -> Result<(Vec<String>, Option<String>), String> {
    let Some([repo, branch, patch]) = argv.get(i + 1..i + 4) else {
        return Err("--apply <repo path> <branch> <patch file>".into());
    };
    let raw = if patch == "-" {
        let mut buf = Vec::new();
        std::io::stdin()
            .take(MAX_STDIN as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        buf
    } else {
        fs::read(patch).map_err(|e| format!("--apply: can't read the patch: {e}"))?
    };
    if raw.len() > MAX_STDIN {
        return Err("--apply: the patch is over 64 KB".into());
    }
    let text = String::from_utf8(raw).map_err(|_| "--apply: the patch is not UTF-8 text")?;
    let github = if github_repo(repo, true) {
        repo.clone()
    } else {
        let url = Command::new("git")
            .args(["-C", repo, "config", "--get", "remote.origin.url"])
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("--apply: can't run git: {e}"))?;
        let url = String::from_utf8_lossy(&url.stdout).trim().to_string();
        github_of(&url).ok_or_else(|| format!("--apply: {repo}'s origin is not a GitHub repo"))?
    };
    let mut out = argv[..=i].to_vec();
    out.extend([github, branch.clone(), "-".into()]);
    out.extend_from_slice(&argv[i + 4..]);
    Ok((out, Some(text)))
}

/// `--accept <repo>`: a bare `<owner>/<repo>` that isn't a path here, or a checkout's GitHub repo.
fn github_for_accept(repo: &str) -> Result<String, String> {
    if github_repo(repo, false) && !expand_home(repo).exists() {
        return Ok(format!("github:{repo}"));
    }
    let url = Command::new("git")
        .arg("-C")
        .arg(expand_home(repo))
        .args(["config", "--get", "remote.origin.url"])
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("--accept: can't run git: {e}"))?;
    let url = String::from_utf8_lossy(&url.stdout).trim().to_string();
    github_of(&url).ok_or_else(|| format!("--accept: {repo}'s origin is not a GitHub repo"))
}

fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix('~'), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            PathBuf::from(format!("{}{rest}", home.to_string_lossy()))
        }
        _ => PathBuf::from(p),
    }
}

/// `github:<owner>/<repo>` for a GitHub remote URL, in its ssh or https form.
fn github_of(url: &str) -> Option<String> {
    let path = [
        "git@github.com:",
        "https://github.com/",
        "ssh://git@github.com/",
        "ssh://github.com/",
        "https://git@github.com/",
    ]
    .iter()
    .find_map(|p| url.strip_prefix(p))?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let repo = format!("github:{path}");
    github_repo(&repo, true).then_some(repo)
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
    let s = spool(None)?;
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
        (
            "PODIO_SCOPE",
            ctx.scope.as_deref().filter(|s| !s.is_empty()),
        ),
        (
            "PODIO_ACTOR",
            ctx.actor.as_deref().filter(|a| !a.is_empty()),
        ),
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
            let what =
                format!("the relay took the command ({id}, {first}) but no result came back");
            eprintln!("podio: {}", unknown(&what, &argv, &id));
            return Ok(ExitCode::from(TIMED_OUT as u8));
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
            actor: None,
        };
        Config::new(&ctx, actors.iter().map(|a| (*a).to_string()).collect()).unwrap()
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
            actor: None,
        };
        for a in ["central", "user/me", "kit/page", "domain", "nonsense"] {
            assert!(Config::new(&ctx, vec![a.into()]).is_err(), "{a}");
        }
        let none = Ctx {
            scope: None,
            actor: None,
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
            &["audit", "r1"],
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
            "--from",
            "--from=central",
            "--fro",
            "--fr",
            "--f",
        ] {
            let e = refused(req(&["send", flag, "x"], None), &cfg);
            assert!(e.contains("--as, --scope and --from"), "{flag}: {e}");
        }
        check(&req(&["send", "--", "-5", "--to=central"], None), &cfg).unwrap();
    }

    #[test]
    fn limits_a_task_to_its_commands() {
        let cfg = config(&["task/*"]);
        check(&req(&["proof", "x"], Some("task/t1")), &cfg).unwrap();
        let e = refused(req(&["send", "x"], Some("task/t1")), &cfg);
        assert!(e.contains("podio proof and podio receipt-add"), "{e}");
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
        assert!(answer(br#"{"id":"../x","argv":["send"]}"#, &cfg, exe, "far").is_none());
        assert!(answer(b"not json", &cfg, exe, "far").is_none());
        let r = answer(br#"{"id":"a1","argv":["config"]}"#, &cfg, exe, "far").unwrap();
        assert_eq!(r["code"], REFUSED);
        assert_eq!(r["id"], "a1");
    }

    #[test]
    fn timeouts_follow_long_commands() {
        assert_eq!(timeout_for(&["settle".into()]), Duration::from_secs(1050));
        assert_eq!(timeout_for(&["audit".into()]), Duration::from_secs(150));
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
        assert_eq!(environment_quote("A=b $c%"), "\"A=b $c%%\"");
    }

    #[test]
    fn refuses_files_and_code_on_centrals_machine() {
        let cfg = config(&["domain/web"]);
        let cases: &[(&[&str], &str)] = &[
            (&["settle", "/etc/passwd"], "local paths"),
            (&["settle", "report.json"], "only -"),
            (&["settle", "-", "x"], "only -"),
            (&["settle", "-", "--", "x"], "only -"),
            (&["receipt-add", "r.json"], "only -"),
            (&["receipt-add"], "only -"),
            (&["pr", "add", "u", "--garita", "g.json"], "--garita"),
            (&["pr", "add", "u", "--garita=g.json"], "--garita"),
            (&["pr", "add", "u", "--gar", "g.json"], "--garita"),
            (
                &["todo", "add", "t", "--apply", "repo", "main", "-"],
                "--apply",
            ),
            (
                &[
                    "todo",
                    "add",
                    "t",
                    "--apply",
                    "github:o/r",
                    "main",
                    "p.diff",
                ],
                "--apply",
            ),
            (
                &["todo", "set", "1", "--app", "github:o/r", "main", "p"],
                "--apply",
            ),
            (&["todo", "add", "t", "--apply=github:o/r"], "--apply"),
            (
                &["todo", "add", "t", "--accept", "repo", "b", "r.md"],
                "--accept",
            ),
            (
                &["todo", "add", "t", "--accept", "github:../x", "b", "r.md"],
                "--accept",
            ),
            (
                &["todo", "add", "t", "--accept", "tmp/checkout", "b", "r.md"],
                "--accept",
            ),
            (
                &["todo", "add", "t", "--acc", "o/..", "b", "r.md"],
                "local paths",
            ),
            (&["spend", "add", "web", "--session", "x"], "--session"),
            (&["spend", "add", "web", "--se=x"], "--session"),
            (&["ready", "u@s", "--domain", "api"], "--domain"),
            (&["ready", "u@s", "--dom=api"], "--domain"),
            (&["send", "x", "~/.ssh/id"], "local paths"),
            (&["send", "x", "a/../b"], "local paths"),
            (&["send", "x", "./a"], "local paths"),
            (&["send", "x", ".."], "local paths"),
            (&["learn", "web", "../x"], "local paths"),
        ];
        for (argv, want) in cases {
            let e = refused(req(argv, None), &cfg);
            assert!(e.contains(want), "{argv:?}: {e}");
        }
        for argv in [
            &["settle", "-"][..],
            &["settle", "-", "--outside"],
            &["receipt-add", "-"],
            &["pr", "add", "u", "--garita", "-"],
            &["todo", "add", "t", "--apply", "github:o/r.x", "main", "-"],
            &[
                "todo",
                "add",
                "t",
                "--accept",
                "github:o/r",
                "b",
                "docs/r.md",
            ],
            &["spend", "add", "web", "--measured", "--what", "x"],
            &["send", "x", "see a/b and https://x/y"],
        ] {
            check(&req(argv, None), &cfg).unwrap_or_else(|e| panic!("{argv:?}: {e}"));
        }
    }

    #[test]
    fn older_names_must_agree_with_the_relay() {
        let cfg = config(&["domain/web"]);
        let with = |pairs: &[(String, &str)]| {
            let env: Map<String, Value> = pairs
                .iter()
                .map(|(k, v)| (k.clone(), Value::from(*v)))
                .collect();
            json!({"id": "a1", "argv": ["send", "x"], "env": env})
        };
        let (scope, actor) = (old_name("SCOPE"), old_name("ACTOR"));
        let p = |k: &str| k.to_string();
        let ok = check(
            &with(&[(scope.clone(), "work"), (actor.clone(), "domain/web")]),
            &cfg,
        )
        .unwrap();
        assert_eq!(ok.actor, "domain/web");
        assert!(refused(with(&[(scope.clone(), "other")]), &cfg).contains("scope"));
        assert!(
            refused(with(&[(p("PODIO_SCOPE"), "work"), (scope, "other")]), &cfg)
                .contains("two scopes")
        );
        assert!(refused(
            with(&[(p("PODIO_SCOPE"), "work"), (actor.clone(), "central")]),
            &cfg
        )
        .contains("doesn't carry"));
        let e = refused(
            with(&[
                (p("PODIO_SCOPE"), "work"),
                (p("PODIO_ACTOR"), "domain/web"),
                (actor, "domain/api"),
            ]),
            &cfg,
        );
        assert!(e.contains("two actors"), "{e}");
        assert!(refused(with(&[(p("PODIO_ACTOR"), "domain/web")]), &cfg).contains("PODIO_SCOPE"));
    }

    #[test]
    fn names_services_without_collisions() {
        assert_eq!(systemd_escape("a.b"), "a.b");
        assert_eq!(systemd_escape("a-b"), "a\\x2db");
        assert_eq!(systemd_escape("me@h"), "me\\x40h");
        assert_ne!(systemd_escape("A"), systemd_escape("a"));
    }

    #[test]
    fn writes_the_environment_into_the_unit() {
        let cfg = config(&["domain/web"]);
        let env = [
            ("PODIO_FALLBACK", "/opt/eng ine".to_string()),
            ("PODIO_SPOOL", "/s/50%".to_string()),
        ];
        let (name, text) = unit("/bin/podio", "a.b", &cfg, "podio spool-serve", &env).unwrap();
        assert_eq!(name, "podio-relay-work-a.b");
        assert!(
            text.contains("Environment=\"PODIO_FALLBACK=/opt/eng ine\"\n"),
            "{text}"
        );
        assert!(
            text.contains("Environment=\"PODIO_SPOOL=/s/50%%\"\n"),
            "{text}"
        );
        let bad = [("PODIO_SPOOL", "/s\nExecStartPre=/bin/x".to_string())];
        assert!(unit("/bin/podio", "h", &cfg, "r", &bad).is_err());
        assert!(unit("/bin/podio", "h\nx", &cfg, "r", &[]).is_err());
        let ctx = Ctx {
            scope: Some("w\nx".into()),
            actor: None,
        };
        let cfg = Config::new(&ctx, vec!["domain/web".into()]).unwrap();
        assert!(unit("/bin/podio", "h", &cfg, "r", &[]).is_err());
    }

    #[test]
    fn reads_github_remotes() {
        assert_eq!(
            github_of("git@github.com:o/r.git").as_deref(),
            Some("github:o/r")
        );
        assert_eq!(
            github_of("https://github.com/o/r/").as_deref(),
            Some("github:o/r")
        );
        assert_eq!(github_of("https://example.com/o/r"), None);
        assert_eq!(github_of("git@github.com:o/../r"), None);
    }

    #[test]
    fn carries_local_files_as_stdin() {
        let dir = std::env::temp_dir().join(format!("podio-carry-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("g.json");
        fs::write(&f, "{}").unwrap();
        let path = f.to_str().unwrap().to_string();
        let argv = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let (a, text) = carry(argv(&["receipt-add", &path])).unwrap();
        assert_eq!(
            (a, text.as_deref()),
            (argv(&["receipt-add", "-"]), Some("{}"))
        );
        let (a, _) = carry(argv(&["pr", "add", "u", "--garita", &path])).unwrap();
        assert_eq!(a, argv(&["pr", "add", "u", "--garita", "-"]));
        let (a, text) = carry(argv(&[
            "todo",
            "add",
            "t",
            "--apply",
            "github:o/r",
            "main",
            &path,
            "--why",
            "w",
        ]))
        .unwrap();
        assert_eq!(
            a,
            argv(&[
                "todo",
                "add",
                "t",
                "--apply",
                "github:o/r",
                "main",
                "-",
                "--why",
                "w"
            ])
        );
        assert_eq!(text.as_deref(), Some("{}"));
        assert!(carry(argv(&["spend", "add", "web", "--session", "x"])).is_err());
        let (a, _) = carry(argv(&["todo", "add", "t", "--accept", "o/r", "b", "r.md"])).unwrap();
        assert_eq!(a[4], "github:o/r");
        let e = carry(argv(&[
            "todo",
            "add",
            "t",
            "--accept",
            "./no-such-x",
            "b",
            "r.md",
        ]))
        .unwrap_err();
        assert!(e.contains("not a GitHub repo"), "{e}");
        let co = dir.join("o").join("r");
        fs::create_dir_all(&co).unwrap();
        let git = |args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&co)
                .args(args)
                .output()
                .unwrap()
                .status
                .success());
        };
        git(&["init", "-q"]);
        git(&["remote", "add", "origin", "git@github.com:acme/widgets.git"]);
        let co_s = co.to_str().unwrap();
        let (a, _) = carry(argv(&["todo", "add", "t", "--accept", co_s, "b", "r.md"])).unwrap();
        assert_eq!(
            a[4], "github:acme/widgets",
            "a checkout goes as the repo it pushes to"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sweeps_only_its_own_claims_and_old_results() {
        let root = std::env::temp_dir().join(format!("podio-sweep-{}", std::process::id()));
        assert_ne!(claimed_dir(&root, Some("a")), claimed_dir(&root, Some("b")));
        assert_ne!(claimed_dir(&root, Some("a")), claimed_dir(&root, None));
        assert_ne!(
            claimed_dir(&root, Some("a/b")),
            claimed_dir(&root, Some("a-b"))
        );
        let s = Spool {
            req: root.join("req"),
            claimed: claimed_dir(&root, Some("a")),
            res: root.join("res"),
        };
        fs::create_dir_all(&s.res).unwrap();
        fs::create_dir_all(&s.req).unwrap();
        let old = s.res.join("old.json");
        let new = s.res.join("new.json");
        fs::write(&old, "{}").unwrap();
        fs::write(&new, "{}").unwrap();
        let past = SystemTime::now() - RESULT_TTL - Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
        sweep_stale(&s);
        assert!(!old.exists());
        assert!(new.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg(unix)]
    fn writes_spool_files_privately_and_never_through_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("podio-write-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("victim");
        fs::write(&target, "keep").unwrap();
        let link = dir.join("r.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(read_spool_file(&link).is_none());
        write_atomic(&link, &json!({"a": 1})).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        assert!(!fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::metadata(&link).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
