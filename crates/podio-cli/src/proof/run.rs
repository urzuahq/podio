//! Running git and a receipt's commands with a deadline that takes down everything they started.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long to wait for pipes a finished command's leftovers still hold open.
const PIPE_GRACE: Duration = Duration::from_secs(2);

pub(super) struct Ran {
    /// The exit code, or minus the signal; None when it timed out or didn't start.
    pub code: Option<i64>,
    pub timed_out: bool,
    pub spawn_error: Option<std::io::Error>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

impl Ran {
    pub(super) fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// The last `max` characters of stderr, else stdout, trimmed.
    pub(super) fn err_tail(&self, max: usize) -> String {
        if let Some(e) = &self.spawn_error {
            return e.to_string();
        }
        let err = String::from_utf8_lossy(&self.err);
        let text = if err.trim().is_empty() {
            String::from_utf8_lossy(&self.out).into_owned()
        } else {
            err.into_owned()
        };
        tail(text.trim(), max)
    }

    /// The last `max` characters of stdout then stderr.
    pub(super) fn output_tail(&self, max: usize) -> String {
        let mut all = self.out.clone();
        all.extend_from_slice(&self.err);
        tail(&String::from_utf8_lossy(&all), max)
    }
}

pub(super) fn tail(text: &str, max: usize) -> String {
    let n = text.chars().count();
    text.chars().skip(n.saturating_sub(max)).collect()
}

fn code_of(status: ExitStatus) -> i64 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return -i64::from(sig);
        }
    }
    status.code().map_or(-1, i64::from)
}

fn kill_group(pid: u32) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        // SAFETY: kill with a negative pid signals the process group the child leads.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
}

/// Runs `cmd` with stdin closed for at most `limit`, in its own process group.
pub(super) fn bounded(mut cmd: Command, limit: Duration) -> Ran {
    cmd.stdin(Stdio::null())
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
            return Ran {
                code: None,
                timed_out: false,
                spawn_error: Some(e),
                out: Vec::new(),
                err: Vec::new(),
            }
        }
    };
    let pid = child.id();
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            let _ = tx.send(buf);
        });
        rx
    };
    let out = reader(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = reader(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + limit;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            _ => {
                kill_group(pid);
                let _ = child.wait();
                break None;
            }
        }
    };
    let collect = |rx: &mpsc::Receiver<Vec<u8>>| rx.recv_timeout(PIPE_GRACE).ok();
    let (mut o, mut e) = (collect(&out), collect(&err));
    if o.is_none() || e.is_none() {
        kill_group(pid);
        o = o.or_else(|| collect(&out));
        e = e.or_else(|| collect(&err));
    }
    Ran {
        code: status.map(code_of),
        timed_out: status.is_none(),
        spawn_error: None,
        out: o.unwrap_or_default(),
        err: e.unwrap_or_default(),
    }
}

/// PATH for git and its hooks: a user service starts with a bare PATH.
fn tool_path() -> Option<std::ffi::OsString> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH").map_or_else(
        || vec!["/usr/bin".into(), "/bin".into()],
        |p| std::env::split_paths(&p).collect(),
    );
    for extra in [home.join(".local/bin"), home.join(".cargo/bin")] {
        if !paths.contains(&extra) {
            paths.push(extra);
        }
    }
    std::env::join_paths(paths).ok()
}

/// `git -C dir args`: whether it succeeded, its trimmed stdout, and the tail of its stderr (or stdout).
pub(crate) fn git(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    limit: Duration,
) -> (bool, String, String) {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(p) = tool_path() {
        cmd.env("PATH", p);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let ran = bounded(cmd, limit);
    if ran.timed_out {
        return (
            false,
            String::new(),
            format!(
                "git {} timed out after {}s",
                args.first().unwrap_or(&""),
                limit.as_secs()
            ),
        );
    }
    let stdout = String::from_utf8_lossy(&ran.out).trim().to_string();
    (ran.ok(), stdout, ran.err_tail(2000))
}
