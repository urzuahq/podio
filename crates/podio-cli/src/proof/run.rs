//! Running git and a receipt's commands with a deadline that takes down everything they started.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{mpsc, Mutex};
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

/// Worktrees to take down if a signal ends podio: (checkout, worktree path).
static WORKTREES: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());

pub(super) fn track_worktree(checkout: &Path, path: &Path) {
    if let Ok(mut w) = WORKTREES.lock() {
        w.push((checkout.to_path_buf(), path.to_path_buf()));
    }
}

/// Removes a worktree and its folder, and stops tracking it.
pub(super) fn remove_worktree(checkout: &Path, path: &Path, limit: Duration) {
    if let Ok(mut w) = WORKTREES.lock() {
        w.retain(|(_, p)| p != path);
    }
    let p = path.to_string_lossy();
    git_bare(checkout, &["worktree", "remove", "--force", &p], limit);
    let _ = std::fs::remove_dir_all(path);
    git_bare(checkout, &["worktree", "prune"], limit);
}

/// A checkout's `core.hooksPath` or `core.fsmonitor` may be a relative path, which git follows into
/// whatever a worktree of it holds: a PR's own files. Git run on a PR's tree gets neither.
const NO_REPO_CODE: [(&str, &str); 2] =
    [("core.hooksPath", "/dev/null"), ("core.fsmonitor", "false")];

/// `git`, running no hook and no file monitor the repo's config names.
pub(crate) fn git_bare(dir: &Path, args: &[&str], limit: Duration) -> (bool, String, String) {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    no_repo_code(tool_env(&mut cmd));
    finish(cmd, args, limit)
}

/// The same for every git that `cmd` itself starts, which also reads each object as it is, whatever
/// `refs/replace` holds. Runs after `tool_env`.
pub(crate) fn no_repo_code(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_NO_REPLACE_OBJECTS", "1");
    if crate::web::isolated::install().is_some() {
        // Its tool_env pins both already.
        return cmd;
    }
    let set = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    for (n, (k, v)) in NO_REPO_CODE.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{}", set + n), k)
            .env(format!("GIT_CONFIG_VALUE_{}", set + n), v);
    }
    // Git reads this list after the counted one, so an inherited one could undo it.
    cmd.env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_CONFIG_COUNT", (set + NO_REPO_CODE.len()).to_string())
}

#[cfg(unix)]
mod signals {
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
    use std::sync::Mutex;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    use libc::__errno_location as errno_location;
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    use libc::__error as errno_location;

    const CAUGHT: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
    static GROUP: AtomicI32 = AtomicI32::new(0);
    static SIGNALED: AtomicI32 = AtomicI32::new(0);
    static CLEANING: AtomicBool = AtomicBool::new(false);
    static DEPTH: AtomicUsize = AtomicUsize::new(0);
    static OLD: Mutex<Vec<(libc::c_int, libc::sigaction)>> = Mutex::new(Vec::new());

    extern "C" fn on_signal(sig: libc::c_int) {
        // SAFETY: errno_location returns this thread's errno slot, valid for the thread's life.
        let errno = unsafe { errno_location() };
        // SAFETY: as above.
        let saved = unsafe { *errno };
        SIGNALED.store(sig, Ordering::SeqCst);
        let group = GROUP.load(Ordering::SeqCst);
        if group > 0 {
            // SAFETY: kill is async-signal-safe; the group is the running child's own.
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
        }
        // SAFETY: as above.
        unsafe {
            *errno = saved;
        }
    }

    pub(super) fn signaled() -> libc::c_int {
        SIGNALED.load(Ordering::SeqCst)
    }

    pub(super) fn cleaning() -> bool {
        CLEANING.load(Ordering::SeqCst)
    }

    /// True for the one caller that gets to clean up after a signal.
    pub(super) fn start_cleaning() -> bool {
        !CLEANING.swap(true, Ordering::SeqCst)
    }

    pub(super) fn watch(pid: u32) {
        GROUP.store(i32::try_from(pid).unwrap_or(0), Ordering::SeqCst);
    }

    pub(super) fn unwatch() {
        GROUP.store(0, Ordering::SeqCst);
    }

    /// Catches SIGINT, SIGTERM and SIGHUP while any guard lives (signals already ignored stay
    /// ignored). Dropping one ends podio by a signal that came meanwhile, after cleanup.
    pub(super) struct Guard(());

    impl Guard {
        pub(super) fn new() -> Guard {
            if DEPTH.fetch_add(1, Ordering::SeqCst) == 0 && !cleaning() {
                install();
            }
            Guard(())
        }
    }

    fn install() {
        // SAFETY: sigaction is plain data; all zeroes is an action with an empty mask.
        let mut new: libc::sigaction = unsafe { std::mem::zeroed() };
        new.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        new.sa_flags = libc::SA_RESTART;
        let mut old = Vec::new();
        for sig in CAUGHT {
            // SAFETY: as above.
            let mut prev: libc::sigaction = unsafe { std::mem::zeroed() };
            // SAFETY: a null new action only reads the current one into a live value.
            if unsafe { libc::sigaction(sig, std::ptr::null(), &raw mut prev) } != 0
                || prev.sa_sigaction == libc::SIG_IGN
            {
                continue;
            }
            // SAFETY: the pointer is to a live value; the handler is async-signal-safe.
            if unsafe { libc::sigaction(sig, &raw const new, std::ptr::null_mut()) } == 0 {
                old.push((sig, prev));
            }
        }
        if let Ok(mut o) = OLD.lock() {
            *o = old;
        }
    }

    fn restore() {
        let old = OLD.lock().map(|mut o| std::mem::take(&mut *o));
        for (sig, prev) in old.unwrap_or_default() {
            // SAFETY: restores an action saved by install() from a live value.
            unsafe {
                libc::sigaction(sig, &raw const prev, std::ptr::null_mut());
            }
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            if DEPTH.fetch_sub(1, Ordering::SeqCst) == 1 {
                restore();
            }
            super::interrupted();
        }
    }

    /// Ends podio the way `sig` would have.
    pub(super) fn die_of(sig: libc::c_int) -> ! {
        // SAFETY: setting the default action has no preconditions.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
        }
        // SAFETY: raise only signals this process.
        unsafe {
            libc::raise(sig);
        }
        std::process::exit(128 + sig);
    }
}

/// Removes tracked worktrees and ends podio if a caught signal came.
#[cfg(unix)]
fn interrupted() {
    let sig = signals::signaled();
    if sig == 0 || !signals::start_cleaning() {
        return;
    }
    let tracked = WORKTREES.lock().map(|w| w.clone()).unwrap_or_default();
    for (checkout, path) in tracked {
        remove_worktree(&checkout, &path, Duration::from_secs(30));
    }
    signals::die_of(sig);
}

/// While held, a SIGINT, SIGTERM or SIGHUP kills the running child's group, removes tracked
/// worktrees and ends podio by that signal.
pub(super) struct Catching {
    #[cfg(unix)]
    _guard: signals::Guard,
}

pub(super) fn catch_signals() -> Catching {
    Catching {
        #[cfg(unix)]
        _guard: signals::Guard::new(),
    }
}

fn stop_requested(watched: bool) -> bool {
    #[cfg(unix)]
    {
        watched && signals::signaled() != 0
    }
    #[cfg(not(unix))]
    {
        let _ = watched;
        false
    }
}

/// Runs `cmd` with stdin closed for at most `limit`, in its own process group, catching signals
/// as [`catch_signals`] does.
pub(super) fn bounded(cmd: Command, limit: Duration) -> Ran {
    let _catching = catch_signals();
    #[cfg(unix)]
    {
        interrupted();
        run_bounded(cmd, limit, !signals::cleaning())
    }
    #[cfg(not(unix))]
    run_bounded(cmd, limit, false)
}

fn run_bounded(mut cmd: Command, limit: Duration, watched: bool) -> Ran {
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
    #[cfg(unix)]
    if watched {
        signals::watch(pid);
    }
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
            Ok(None) if Instant::now() < deadline && !stop_requested(watched) => {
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
    #[cfg(unix)]
    if watched {
        signals::unwatch();
    }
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

/// A user service starts with a bare PATH: add the user's tool dirs and, when no node is on PATH, the newest nvm node.
pub(crate) fn tool_path_for(
    path: Option<std::ffi::OsString>,
    home: Option<&Path>,
) -> std::ffi::OsString {
    let mut paths: Vec<PathBuf> = path.map_or_else(
        || vec!["/usr/bin".into(), "/bin".into()],
        |p| std::env::split_paths(&p).collect(),
    );
    if let Some(home) = home {
        let mut extra = vec![home.join(".local/bin"), home.join(".cargo/bin")];
        if !paths.iter().any(|d| is_executable(&d.join("node"))) {
            extra.extend(newest_nvm_bin(home));
        }
        for dir in extra {
            if !paths.contains(&dir) {
                paths.push(dir);
            }
        }
    }
    std::env::join_paths(paths).unwrap_or_default()
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

fn newest_nvm_bin(home: &Path) -> Option<PathBuf> {
    let versions = std::fs::read_dir(home.join(".nvm/versions/node")).ok()?;
    versions
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let key: Vec<u64> = name
                .strip_prefix('v')?
                .split(|c: char| !c.is_ascii_digit())
                .filter(|n| !n.is_empty())
                .filter_map(|n| n.parse().ok())
                .collect();
            let bin = e.path().join("bin");
            (!key.is_empty() && bin.is_dir()).then_some((key, bin))
        })
        .max()
        .map(|(_, bin)| bin)
}

/// Sets the environment git, its hooks, `gh`, `garita` and repo commands need under a user service.
pub(crate) fn tool_env(cmd: &mut Command) -> &mut Command {
    if let Some(i) = crate::web::isolated::install() {
        // The isolated page: a cleared environment, root-owned tools only, and git with no hook,
        // fsmonitor or local file transport, whatever a repo's config says (spec/page.md).
        crate::web::isolated::tool_env(cmd, i);
        return cmd;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    cmd.env(
        "PATH",
        tool_path_for(std::env::var_os("PATH"), home.as_deref()),
    )
    .env("GIT_TERMINAL_PROMPT", "0")
}

/// `git -C dir args`: whether it succeeded, its trimmed stdout, and the tail of its stderr (or stdout).
pub(crate) fn git(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    limit: Duration,
) -> (bool, String, String) {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    tool_env(&mut cmd);
    for (k, v) in env {
        cmd.env(k, v);
    }
    finish(cmd, args, limit)
}

fn finish(cmd: Command, args: &[&str], limit: Duration) -> (bool, String, String) {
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Self {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("podio-toolpath-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Tmp(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn bin(home: &Path, version: &str) -> PathBuf {
        let dir = home.join(".nvm/versions/node").join(version).join("bin");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn last(path: &std::ffi::OsStr) -> PathBuf {
        std::env::split_paths(path).last().unwrap()
    }

    #[test]
    fn the_newest_nvm_node_goes_last_by_numeric_version() {
        let home = Tmp::new();
        let empty = Tmp::new();
        bin(home.path(), "v9.1.0");
        let newest = bin(home.path(), "v24.2.0");
        let path = tool_path_for(Some(empty.path().into()), Some(home.path()));
        assert_eq!(last(&path), newest);
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert!(dirs.contains(&home.path().join(".local/bin")));
        assert!(dirs.contains(&home.path().join(".cargo/bin")));
        assert!(!dirs.contains(&home.path().join(".nvm/versions/node/v9.1.0/bin")));
    }

    #[test]
    fn a_node_already_on_path_adds_no_nvm_dir() {
        use std::os::unix::fs::PermissionsExt;
        let home = Tmp::new();
        bin(home.path(), "v24.2.0");
        let sys = Tmp::new();
        let node = sys.path().join("node");
        std::fs::write(&node, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = tool_path_for(Some(sys.path().into()), Some(home.path()));
        assert!(std::env::split_paths(&path).all(|d| !d.starts_with(home.path().join(".nvm"))));
    }

    #[test]
    fn a_bare_path_is_kept_and_extended() {
        let home = Tmp::new();
        let path = tool_path_for(None, Some(home.path()));
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(
            &dirs[..2],
            [PathBuf::from("/usr/bin"), PathBuf::from("/bin")]
        );
        assert_eq!(last(&path), home.path().join(".cargo/bin"));
    }
}
