//! Shadow mode: `PODIO_SHADOW_PRIMARY=<engine>` makes this binary a wrapper around the engine
//! that answers today. Every invocation goes to the primary, which owns the caller's stdout,
//! stderr and exit code. A read-only form (`classify`) whose stdout isn't a terminal is teed; once
//! the primary is done, a detached `podio shadow compare` runs the candidate on the same argv with
//! the store opened read-only, masks volatile fields (`normalize`) and appends one JSON line to
//! `<dir>/shadow-<day>.jsonl`. Anything else is `exec`'d straight to the primary.
//!
//! `PODIO_SHADOW_CANDIDATE` is the candidate (default: this binary), `PODIO_SHADOW_DIR` the log
//! directory (default `~/.local/state/podio/shadow`), `PODIO_SHADOW_TIMEOUT` the candidate's limit
//! in seconds (default 30). The candidate runs with `PODIO_READ_ONLY=1`, `PODIO_VIA=local`, no
//! `PODIO_FALLBACK` or `PODIO_RECORD`, and `gh`, `t3` and `ssh` on its PATH replaced by stubs that
//! fail. Nothing the shadow side does can change what the caller sees: its failures go to the log.

mod classify;
mod normalize;
mod report;

use std::ffi::OsString;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::record;

/// Enough for the largest read today (`messages list`, about 1.2 MB) with room to grow.
const LIMIT: usize = 8 * 1024 * 1024;
const DEFAULT_TIMEOUT: u64 = 30;
/// Compares already waiting beyond this are dropped and logged, so a burst of reads can't pile
/// up candidate processes.
const MAX_PENDING: usize = 32;
const SNIPPET: usize = 2000;
const BLOCKED: &[&str] = &["gh", "t3", "ssh"];
/// Removed from the primary's environment, so it runs exactly as it would without the wrapper.
const SHADOW_VARS: &[&str] = &[
    "PODIO_SHADOW_PRIMARY",
    "PODIO_SHADOW_CANDIDATE",
    "PODIO_SHADOW_DIR",
    "PODIO_SHADOW_TIMEOUT",
];

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Cmd {
    /// Summarise the shadow log: commands seen, match rate, top diffs, and the nightly replays.
    Report(report::Args),
    #[command(hide = true)]
    Compare { case: PathBuf },
}

pub(crate) fn run(cmd: Cmd) -> ExitCode {
    match cmd {
        Cmd::Report(a) => report::run(&a),
        Cmd::Compare { case } => {
            compare(&case);
            ExitCode::SUCCESS
        }
    }
}

fn env(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

pub(crate) fn dir() -> Option<PathBuf> {
    env("PODIO_SHADOW_DIR")
        .map(PathBuf::from)
        .or_else(|| crate::paths::home().map(|h| h.join(".local/state/podio/shadow")))
}

#[derive(Serialize, Deserialize)]
struct Case {
    key: String,
    argv: Vec<String>,
    cwd: Option<PathBuf>,
    started: String,
    exit: u8,
    ms: u128,
    stdout: String,
    stderr: String,
    truncated: bool,
    store_version: Option<i64>,
}

/// Hands this invocation to the primary when shadow mode is on; None when it's off.
pub(crate) fn wrap() -> Option<ExitCode> {
    let primary = env("PODIO_SHADOW_PRIMARY")?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let rest = crate::fallback::split_globals(&args).map_or(&args[..], |(_, r)| r);
    if rest.first().is_some_and(|a| a == "shadow") {
        return None;
    }
    let mut cmd = Command::new(&primary);
    cmd.args(&args);
    for var in SHADOW_VARS {
        cmd.env_remove(var);
    }
    let key = if std::io::stdout().is_terminal() || crate::relay::routed(&args).is_some() {
        None
    } else {
        classify::read_only(&args)
    };
    let Some(key) = key else {
        return Some(exec(cmd, &primary));
    };

    let ctx = record::context(&args);
    let before = ctx.as_ref().and_then(record::version);
    let started = podio_state::now();
    let clock = Instant::now();
    let teed = match record::tee(&mut cmd, false, LIMIT) {
        Ok(Some(t)) => t,
        Ok(None) => {
            eprintln!(
                "podio: can't run PODIO_SHADOW_PRIMARY {}",
                Path::new(&primary).display()
            );
            return Some(ExitCode::from(127));
        }
        Err(e) => {
            eprintln!("podio: {e}");
            return Some(ExitCode::from(1));
        }
    };
    let ms = clock.elapsed().as_millis();
    let code = record::exit_code(teed.status);
    let case = Case {
        key: key.to_string(),
        argv: args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect(),
        cwd: std::env::current_dir().ok(),
        started,
        exit: code,
        ms,
        stdout: teed.stdout.text(),
        stderr: teed.stderr.text(),
        truncated: teed.stdout.truncated() || teed.stderr.truncated(),
        store_version: before,
    };
    let _ = queue(&case);
    record::die_like(teed.status);
    Some(ExitCode::from(code))
}

fn exec(mut cmd: Command, primary: &OsString) -> ExitCode {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        eprintln!(
            "podio: can't run PODIO_SHADOW_PRIMARY {}: {e}",
            Path::new(primary).display()
        );
        ExitCode::from(127)
    }
    #[cfg(not(unix))]
    match cmd.status() {
        Ok(s) => ExitCode::from(record::exit_code(s)),
        Err(e) => {
            eprintln!(
                "podio: can't run PODIO_SHADOW_PRIMARY {}: {e}",
                Path::new(primary).display()
            );
            ExitCode::from(127)
        }
    }
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)
}

fn private_file(path: &Path, append: bool) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

/// Writes the case where the compare will find it and starts the compare, detached in its own
/// process group so the caller's pipes close and a kill of the caller's group misses it.
fn queue(case: &Case) -> std::io::Result<()> {
    let dir = dir().ok_or_else(|| std::io::Error::other("no shadow dir"))?;
    let pending = dir.join("pending");
    private_dir(&pending)?;
    if std::fs::read_dir(&pending)?.count() >= MAX_PENDING {
        return log(
            &dir,
            &json!({"v": 1, "at": case.started, "key": case.key, "argv": case.argv, "outcome": "dropped"}),
        );
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = pending.join(format!("{}-{nanos}.json", std::process::id()));
    private_file(&path, false)?.write_all(&serde_json::to_vec(case)?)?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args([
        OsString::from("shadow"),
        "compare".into(),
        path.clone().into(),
    ])
    .env_remove("PODIO_SHADOW_PRIMARY")
    .env_remove("PODIO_RECORD")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    if let Err(e) = cmd.spawn() {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(())
}

fn log(dir: &Path, line: &Value) -> std::io::Result<()> {
    private_dir(dir)?;
    let day = podio_state::now()
        .get(..10)
        .unwrap_or("unknown")
        .to_string();
    // One write call, so concurrent compares don't interleave inside a line.
    private_file(&dir.join(format!("shadow-{day}.jsonl")), true)?
        .write_all(format!("{line}\n").as_bytes())
}

fn blocked_bin(dir: &Path) -> std::io::Result<PathBuf> {
    let bin = dir.join("blocked");
    private_dir(&bin)?;
    for name in BLOCKED {
        let path = bin.join(name);
        if !path.exists() {
            let script = format!(
                "#!/bin/sh\necho \"podio shadow: {name} is blocked for the candidate\" >&2\nexit 97\n"
            );
            private_file(&path, false)?.write_all(script.as_bytes())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
            }
        }
    }
    Ok(bin)
}

struct Ran {
    exit: Option<u8>,
    stdout: String,
    stderr: String,
    ms: u128,
    failure: Option<String>,
}

fn run_candidate(case: &Case, dir: &Path) -> Ran {
    let exe = env("PODIO_SHADOW_CANDIDATE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("podio"));
    let timeout = env("PODIO_SHADOW_TIMEOUT")
        .and_then(|t| t.to_str()?.parse().ok())
        .unwrap_or(DEFAULT_TIMEOUT);
    let mut cmd = Command::new(&exe);
    cmd.args(&case.argv)
        .env_remove("PODIO_SHADOW_PRIMARY")
        .env_remove("PODIO_SHADOW_CANDIDATE")
        .env_remove("PODIO_FALLBACK")
        .env_remove("PODIO_RECORD")
        .env("PODIO_READ_ONLY", "1")
        .env("PODIO_VIA", "local")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Ok(bin) = blocked_bin(dir) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut parts = vec![bin];
        parts.extend(std::env::split_paths(&path));
        if let Ok(joined) = std::env::join_paths(parts) {
            cmd.env("PATH", joined);
        }
    }
    if let Some(cwd) = case.cwd.as_ref().filter(|c| c.is_dir()) {
        cmd.current_dir(cwd);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    bounded(cmd, Duration::from_secs(timeout))
}

fn bounded(mut cmd: Command, limit: Duration) -> Ran {
    let clock = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Ran {
                exit: None,
                stdout: String::new(),
                stderr: String::new(),
                ms: 0,
                failure: Some(format!("candidate-error: {e}")),
            }
        }
    };
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.by_ref().take(LIMIT as u64).read_to_end(&mut buf);
                let _ = std::io::copy(&mut p, &mut std::io::sink());
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = read(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = read(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = clock + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                kill_group(child.id());
                let _ = child.wait();
                break None;
            }
        }
    };
    let ms = clock.elapsed().as_millis();
    let (stdout, stderr) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    match status {
        Some(s) => Ran {
            exit: Some(record::exit_code(s)),
            stdout,
            stderr,
            ms,
            failure: None,
        },
        None => Ran {
            exit: None,
            stdout,
            stderr,
            ms,
            failure: Some(format!("candidate-timeout: {} s", limit.as_secs())),
        },
    }
}

fn kill_group(pid: u32) {
    let _ = Command::new("kill")
        .args(["-s", "KILL", "--", &format!("-{pid}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn snippet(v: Option<&Value>) -> Value {
    match v {
        None => Value::Null,
        Some(v) => {
            let s = v.to_string();
            if s.len() <= SNIPPET {
                v.clone()
            } else {
                let mut end = SNIPPET;
                while !s.is_char_boundary(end) {
                    end -= 1;
                }
                Value::String(format!("{}…", &s[..end]))
            }
        }
    }
}

/// The candidate's side of one case, appended to the log. Never reports to a caller.
fn compare(path: &Path) {
    let Some(dir) = dir() else { return };
    let case = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Case>(&b).ok());
    let _ = std::fs::remove_file(path);
    let Some(case) = case else { return };
    let line = judge(&case, &dir);
    let _ = log(&dir, &line);
}

fn judge(case: &Case, dir: &Path) -> Value {
    let mut line = json!({
        "v": 1,
        "at": case.started,
        "key": case.key,
        "argv": case.argv,
        "store_version": case.store_version,
    });
    let set = |line: &mut Value, k: &str, v: Value| {
        if let Some(o) = line.as_object_mut() {
            o.insert(k.into(), v);
        }
    };
    if case.truncated {
        set(&mut line, "outcome", json!("too-large"));
        return line;
    }
    let ran = run_candidate(case, dir);
    set(&mut line, "exit", json!([case.exit, ran.exit]));
    set(&mut line, "ms", json!([case.ms, ran.ms]));
    if let Some(f) = ran.failure {
        let (outcome, detail) = f.split_once(": ").unwrap_or((&f, ""));
        set(&mut line, "outcome", json!(outcome));
        set(&mut line, "detail", json!(detail));
        return line;
    }
    let ctx = record::context(&case.argv.iter().map(OsString::from).collect::<Vec<_>>());
    let after = ctx.as_ref().and_then(record::version);
    if after != case.store_version {
        set(&mut line, "outcome", json!("raced"));
        set(&mut line, "store_version_after", json!(after));
        return line;
    }
    let sides = [
        ("exit", json!(case.exit), json!(ran.exit)),
        (
            "stdout",
            normalize::output(&case.stdout),
            normalize::output(&ran.stdout),
        ),
        (
            "stderr",
            normalize::output(&case.stderr),
            normalize::output(&ran.stderr),
        ),
    ];
    for (field, p, c) in sides {
        if let Some(at) = normalize::first_diff(&p, &c) {
            set(&mut line, "outcome", json!("diff"));
            set(
                &mut line,
                "diff",
                json!({
                    "field": field,
                    "path": at,
                    "primary": snippet(normalize::at(&p, &at)),
                    "candidate": snippet(normalize::at(&c, &at)),
                }),
            );
            return line;
        }
    }
    set(&mut line, "outcome", json!("match"));
    line
}
