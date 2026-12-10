//! `PODIO_RECORD=<dir>`: one JSON line per invocation in `<dir>/<scope>.jsonl`, for replaying
//! real traffic against another engine (scripts/replay.py).
//!
//! The command runs as a child of this process, a second copy of this binary with the variable
//! removed, so the same capture covers commands handled here and ones the fallback engine
//! `exec`s. Its output is passed through as it arrives and stdin is forwarded unchanged; only the
//! first `LIMIT` bytes of each stream are kept. Anything that goes wrong while recording is
//! ignored, and a child that can't be started runs in this process, unrecorded.

use std::ffi::OsString;
use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::process::{ExitCode, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::fallback;
use crate::scope::Ctx;

const LIMIT: usize = 64 * 1024;
const DRAIN: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Capture {
    kept: Vec<u8>,
    total: usize,
}

impl Capture {
    fn push(&mut self, chunk: &[u8]) {
        let room = LIMIT.saturating_sub(self.kept.len());
        self.kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
        self.total += chunk.len();
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.kept).into_owned()
    }

    fn truncated(&self) -> bool {
        self.total > self.kept.len()
    }
}

type Shared = Arc<Mutex<Capture>>;

fn copy<R: Read, W: Write>(mut from: R, mut to: W, seen: &Shared) {
    let mut buf = [0u8; 8192];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 {
            break;
        }
        if let Ok(mut c) = seen.lock() {
            c.push(&buf[..n]);
        }
        if to.write_all(&buf[..n]).and_then(|()| to.flush()).is_err() {
            break;
        }
    }
}

fn snapshot(seen: &Shared) -> Capture {
    seen.lock().map_or_else(
        |_| Capture::default(),
        |c| Capture {
            kept: c.kept.clone(),
            total: c.total,
        },
    )
}

/// Runs this invocation as a recorded child and returns its exit code, or None when recording
/// is off or the child can't be started.
pub(crate) fn wrap(known: &clap::Command) -> Option<ExitCode> {
    let dir = std::env::var_os("PODIO_RECORD").filter(|d| !d.is_empty())?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut cmd = std::process::Command::new(std::env::current_exe().ok()?);
    cmd.args(&args)
        .env_remove("PODIO_RECORD")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let stdin_is_tty = std::io::stdin().is_terminal();
    if !stdin_is_tty {
        cmd.stdin(Stdio::piped());
    }

    let ctx = context(&args);
    let before = ctx.as_ref().and_then(version);
    let started = podio_state::now();
    let mut child = cmd.spawn().ok()?;

    let (stdin, stdout, stderr): (Shared, Shared, Shared) = Default::default();
    if let Some(pipe) = child.stdin.take() {
        let seen = Arc::clone(&stdin);
        std::thread::spawn(move || copy(std::io::stdin().lock(), pipe, &seen));
    }
    let (done, drained) = mpsc::channel();
    let out = child.stdout.take().expect("piped");
    let err = child.stderr.take().expect("piped");
    for (pipe, seen, sink) in [
        (
            Box::new(out) as Box<dyn Read + Send>,
            Arc::clone(&stdout),
            Box::new(std::io::stdout()) as Box<dyn Write + Send>,
        ),
        (
            Box::new(err) as Box<dyn Read + Send>,
            Arc::clone(&stderr),
            Box::new(std::io::stderr()) as Box<dyn Write + Send>,
        ),
    ] {
        let done = done.clone();
        std::thread::spawn(move || {
            copy(pipe, sink, &seen);
            let _ = done.send(());
        });
    }
    drop(done);

    let status = match child.wait() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("podio: {e}");
            return Some(ExitCode::from(1));
        }
    };
    // A grandchild that kept the pipes open must not hold this process up.
    while drained.recv_timeout(DRAIN).is_ok() {}

    let code = exit_code(status);
    let after = ctx.as_ref().and_then(version);
    let (si, so, se) = (snapshot(&stdin), snapshot(&stdout), snapshot(&stderr));
    let argv: Vec<String> = match fallback::split_globals(&args) {
        Some((_, rest)) => rest,
        None => &args[..],
    }
    .iter()
    .map(|a| a.to_string_lossy().into_owned())
    .collect();
    let entry = json!({
        "v": 1,
        "ts": started,
        "scope": ctx.as_ref().and_then(|c| c.scope.clone()),
        "actor": ctx.as_ref().and_then(|c| c.actor.clone()),
        "argv": argv,
        "stdin": if stdin_is_tty { Value::Null } else { Value::String(si.text()) },
        "stdin_truncated": si.truncated(),
        "exit": code,
        "stdout": so.text(),
        "stdout_truncated": so.truncated(),
        "stderr": se.text(),
        "stderr_truncated": se.truncated(),
        "engine": if fallback::handed_off(known) { "fallback" } else { "rust" },
        "store_version_before": before,
        "store_version_after": after,
    });
    let scope = ctx.and_then(|c| c.scope);
    let _ = append(Path::new(&dir), scope.as_deref(), &entry);
    Some(ExitCode::from(code))
}

fn exit_code(status: std::process::ExitStatus) -> u8 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return u8::try_from(128 + sig).unwrap_or(255);
        }
    }
    u8::try_from(status.code().unwrap_or(1) & 0xff).unwrap_or(1)
}

/// Scope and actor as the command will see them: the last leading option, else the environment.
fn context(args: &[OsString]) -> Option<Ctx> {
    let (globals, _) = fallback::split_globals(args)?;
    let pick = |var: &str| {
        globals
            .iter()
            .rev()
            .find(|(v, _)| *v == var)
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var(var).ok())
            .filter(|v| !v.is_empty())
    };
    Some(Ctx {
        scope: pick("PODIO_SCOPE"),
        actor: pick("PODIO_ACTOR"),
    })
}

fn version(ctx: &Ctx) -> Option<i64> {
    ctx.open_read_only().ok()?.version().ok()
}

fn append(dir: &Path, scope: Option<&str>, entry: &Value) -> std::io::Result<()> {
    let name: String = scope
        .unwrap_or("_none")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{name}.jsonl"));
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?
    };
    #[cfg(not(unix))]
    let mut file = {
        std::fs::create_dir_all(dir)?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
    };
    // One write call, so concurrent invocations don't interleave inside a line.
    file.write_all(format!("{entry}\n").as_bytes())
}
