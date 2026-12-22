//! `PODIO_RECORD=<dir>`: one JSON line per invocation in `<dir>/<scope>.jsonl`, for replaying
//! real traffic against another engine (scripts/replay.py).
//!
//! The command runs as a child of this process, a second copy of this binary with the variable
//! removed, so the same capture covers commands handled here and ones the fallback engine
//! `exec`s. Its output is passed through as it arrives; only the first `LIMIT` bytes of each
//! stream are kept. The child sees pipes, not a terminal, on stdout and stderr.
//!
//! Stdin is captured only when the invocation reads it (`reads_stdin`); otherwise the child
//! inherits it untouched and the log has `"stdin": null`.
//!
//! SIGTERM, SIGHUP and a SIGINT sent with kill are passed on to the child (a terminal's Ctrl-C
//! already reaches it), and a child killed by a signal kills this process with the same signal
//! once the line is written. A log directory this process
//! creates is 0700; an existing one is left as it is. Anything that goes wrong while recording
//! is ignored, and a child that can't be started runs in this process, unrecorded.

use std::ffi::OsString;
use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::process::{ExitCode, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::fallback;
use crate::scope::Ctx;

const LIMIT: usize = 64 * 1024;
/// How long output may sit idle after the child exits before a grandchild holding the pipe
/// open is given up on. Time spent writing to a slow reader never counts.
const DRAIN: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(50);

pub(crate) struct Capture {
    limit: usize,
    kept: Vec<u8>,
    total: usize,
    /// None while a chunk that was read is being written on.
    idle_since: Option<Instant>,
}

impl Default for Capture {
    fn default() -> Self {
        Capture::with_limit(LIMIT)
    }
}

impl Capture {
    fn with_limit(limit: usize) -> Self {
        Capture {
            limit,
            kept: Vec::new(),
            total: 0,
            idle_since: Some(Instant::now()),
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        let room = self.limit.saturating_sub(self.kept.len());
        self.kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
        self.total += chunk.len();
    }

    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.kept).into_owned()
    }

    pub(crate) fn truncated(&self) -> bool {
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
            c.idle_since = None;
        }
        let wrote = to.write_all(&buf[..n]).and_then(|()| to.flush());
        if let Ok(mut c) = seen.lock() {
            c.idle_since = Some(Instant::now());
        }
        if wrote.is_err() {
            break;
        }
    }
}

fn idle(seen: &Shared, exited: Instant) -> bool {
    seen.lock().map_or(true, |c| {
        c.idle_since
            .is_some_and(|t| t.max(exited).elapsed() >= DRAIN)
    })
}

fn snapshot(seen: &Shared) -> Capture {
    seen.lock().map_or_else(
        |_| Capture::default(),
        |c| Capture {
            limit: c.limit,
            kept: c.kept.clone(),
            total: c.total,
            idle_since: c.idle_since,
        },
    )
}

/// The forms that read stdin: a `-` argument (`--opt=-` too), `spend --measured`,
/// `spool-serve` and the hooks.
fn reads_stdin(args: &[OsString]) -> bool {
    let Some((_, rest)) = fallback::split_globals(args) else {
        return false;
    };
    matches!(
        rest.first().and_then(|a| a.to_str()),
        Some("spool-serve" | "guard-hook" | "prompt-hook")
    ) || rest
        .iter()
        .filter_map(|a| a.to_str())
        .any(|a| a == "-" || a == "--measured" || (a.starts_with("--") && a.ends_with("=-")))
}

/// Runs this invocation as a recorded child and returns its exit code, or None when recording
/// is off, the command is `shadow` (shadow mode's own tooling, never replayed), or the child
/// can't be started.
pub(crate) fn wrap(known: &clap::Command) -> Option<ExitCode> {
    let dir = std::env::var_os("PODIO_RECORD").filter(|d| !d.is_empty())?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if fallback::split_globals(&args)
        .is_some_and(|(_, rest)| rest.first().is_some_and(|a| a == "shadow"))
    {
        return None;
    }
    let mut cmd = std::process::Command::new(std::env::current_exe().ok()?);
    cmd.args(&args).env_remove("PODIO_RECORD");
    let capture_stdin = reads_stdin(&args) && !std::io::stdin().is_terminal();

    let relayed = crate::relay::routed(&args).is_some();
    let ctx = context(&args);
    let before = ctx.as_ref().and_then(version);
    let started = podio_state::now();
    let teed = match tee(&mut cmd, capture_stdin, LIMIT) {
        Ok(Some(t)) => t,
        Ok(None) => return None,
        Err(e) => {
            eprintln!("podio: {e}");
            return Some(ExitCode::from(1));
        }
    };
    let Teed {
        status,
        stdin: si,
        stdout: so,
        stderr: se,
    } = teed;
    let code = exit_code(status);
    let after = ctx.as_ref().and_then(version);
    let argv: Vec<String> = match fallback::split_globals(&args) {
        Some((_, rest)) => rest,
        None => &args[..],
    }
    .iter()
    .map(|a| a.to_string_lossy().into_owned())
    .collect();
    let engine = if relayed {
        "relay"
    } else if fallback::handed_off(known) {
        "fallback"
    } else {
        "rust"
    };
    let entry = json!({
        "v": 1,
        "ts": started,
        "scope": ctx.as_ref().and_then(|c| c.scope.clone()),
        "actor": ctx.as_ref().and_then(|c| c.actor.clone()),
        "argv": argv,
        "stdin": if capture_stdin { Value::String(si.text()) } else { Value::Null },
        "stdin_truncated": si.truncated(),
        "exit": code,
        "stdout": so.text(),
        "stdout_truncated": so.truncated(),
        "stderr": se.text(),
        "stderr_truncated": se.truncated(),
        "engine": engine,
        "store_version_before": before,
        "store_version_after": after,
    });
    let scope = ctx.and_then(|c| c.scope);
    let _ = append(Path::new(&dir), scope.as_deref(), &entry);
    die_like(status);
    Some(ExitCode::from(code))
}

/// What a teed child left: its status and the first bytes of each stream.
pub(crate) struct Teed {
    pub status: std::process::ExitStatus,
    pub stdin: Capture,
    pub stdout: Capture,
    pub stderr: Capture,
}

/// Runs `cmd`, passing its stdout and stderr through to this process's as they arrive and
/// keeping the first `limit` bytes of each; stdin is passed through and kept only when
/// `capture_stdin`, else inherited. Ok(None) when the child can't be started; Err when it
/// started but couldn't be waited on.
pub(crate) fn tee(
    cmd: &mut std::process::Command,
    capture_stdin: bool,
    limit: usize,
) -> std::io::Result<Option<Teed>> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if capture_stdin {
        cmd.stdin(Stdio::piped());
    }
    let Ok(mut child) = cmd.spawn() else {
        return Ok(None);
    };
    #[cfg(unix)]
    signals::forward_to(child.id());

    let fresh = || Arc::new(Mutex::new(Capture::with_limit(limit)));
    let (stdin, stdout, stderr): (Shared, Shared, Shared) = (fresh(), fresh(), fresh());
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

    let status = child.wait()?;
    let exited = Instant::now();
    let mut open = 2;
    while open > 0 {
        match drained.recv_timeout(POLL) {
            Ok(()) => open -= 1,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                if idle(&stdout, exited) && idle(&stderr, exited) {
                    break;
                }
            }
        }
    }
    Ok(Some(Teed {
        status,
        stdin: snapshot(&stdin),
        stdout: snapshot(&stdout),
        stderr: snapshot(&stderr),
    }))
}

/// Ends this process the way `status` says the child ended, when that was by a signal.
pub(crate) fn die_like(status: std::process::ExitStatus) {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            signals::die_by(sig);
        }
    }
    #[cfg(not(unix))]
    let _ = status;
}

#[cfg(unix)]
mod signals {
    use std::sync::atomic::{AtomicI32, Ordering};

    static CHILD: AtomicI32 = AtomicI32::new(0);
    const FORWARDED: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

    extern "C" fn forward(sig: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
        // A terminal's Ctrl-C already reached the child, which shares this process group.
        if sig == libc::SIGINT && typed(info) {
            return;
        }
        let pid = CHILD.load(Ordering::Relaxed);
        if pid > 0 {
            // SAFETY: kill is async-signal-safe, and pid is the child's, never 0 or -1.
            unsafe { libc::kill(pid, sig) };
        }
    }

    /// Whether a SIGINT came from the terminal rather than from a process.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn typed(info: *const libc::siginfo_t) -> bool {
        // SAFETY: the kernel passes a valid siginfo to an SA_SIGINFO handler.
        !info.is_null() && !matches!(unsafe { (*info).si_code }, libc::SI_USER | libc::SI_QUEUE)
    }

    /// The controlling terminal, opened before the handler is set; -1 for none.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    static TTY: AtomicI32 = AtomicI32::new(-1);

    /// Whether a SIGINT came from the terminal rather than from a process. macOS reports the same
    /// siginfo for both (`si_code` 0 and a sender's pid), so this goes by whether the terminal's
    /// foreground group is ours. A `kill -INT` of a foreground podio is then taken for a Ctrl-C
    /// and not passed on; SIGTERM always is.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    fn typed(_: *const libc::siginfo_t) -> bool {
        let tty = TTY.load(Ordering::Relaxed);
        // SAFETY: tcgetpgrp and getpgrp are async-signal-safe and take no pointers.
        tty >= 0 && unsafe { libc::tcgetpgrp(tty) } == unsafe { libc::getpgrp() }
    }

    pub(super) fn forward_to(pid: u32) {
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            // SAFETY: the path is NUL-terminated; the descriptor is kept for the process's life.
            let fd = unsafe { libc::open(c"/dev/tty".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
            TTY.store(fd, Ordering::Relaxed);
        }
        CHILD.store(i32::try_from(pid).unwrap_or(0), Ordering::Relaxed);
        for sig in FORWARDED {
            // SAFETY: an all-zero sigaction is a valid value of the C struct.
            let mut act: libc::sigaction = unsafe { std::mem::zeroed() };
            act.sa_sigaction = forward as libc::sighandler_t;
            act.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            // SAFETY: act.sa_mask is a valid, owned sigset_t.
            unsafe { libc::sigemptyset(&mut act.sa_mask) };
            // SAFETY: the handler only reads siginfo and an atomic and calls kill.
            unsafe { libc::sigaction(sig, &act, std::ptr::null_mut()) };
        }
    }

    /// Ends this process with `sig` under its default action, so the caller sees what the child
    /// died of; returns only if that action doesn't end the process.
    pub(super) fn die_by(sig: libc::c_int) {
        // SAFETY: restoring the default action is always valid.
        unsafe { libc::signal(sig, libc::SIG_DFL) };
        // SAFETY: raise has no preconditions.
        unsafe { libc::raise(sig) };
    }
}

pub(crate) fn exit_code(status: std::process::ExitStatus) -> u8 {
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
pub(crate) fn context(args: &[OsString]) -> Option<Ctx> {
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

pub(crate) fn version(ctx: &Ctx) -> Option<i64> {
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
