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

/// A checkout's `core.hooksPath`, `core.fsmonitor`, filter and diff commands may be relative paths,
/// which git follows into whatever a worktree of it holds: a PR's own files. Git run on a PR's tree
/// gets none of them.
const NO_REPO_CODE: [(&str, &str); 2] =
    [("core.hooksPath", "/dev/null"), ("core.fsmonitor", "false")];

/// What stands in for a configured diff command: git has no value that turns one off, and fails on an
/// empty one. It is given the path, then the old file, hash and mode, then the new ones.
const PLAIN_DIFF: &str = r#"f() {
    [ $# -ge 7 ] || return 0
    a="a/$1" b="b/$1"
    echo "diff --git $a $b"
    [ "$2" = /dev/null ] && a=/dev/null
    [ "$5" = /dev/null ] && b=/dev/null
    diff -u --label "$a" --label "$b" "$2" "$5"
    return 0
}
f"#;

/// The same for a configured text conversion: the file as it is.
const PLAIN_TEXT: &str = "cat --";

/// `git` with no extra environment.
pub(crate) fn git_bare(dir: &Path, args: &[&str], limit: Duration) -> (bool, String, String) {
    git(dir, args, &[], limit)
}

/// Every git that `cmd` is or starts on the checkout or worktree `dir` runs no hook, file monitor,
/// filter or diff command the git config names, and reads each object as it is, whatever
/// `refs/replace` holds. Runs after `tool_env`.
pub(crate) fn no_repo_code<'a>(
    cmd: &'a mut Command,
    dir: &Path,
) -> Result<&'a mut Command, String> {
    let drivers = drivers_off(dir)?;
    let count = "GIT_CONFIG_COUNT";
    // An isolated page's `tool_env` sets a count of its own.
    let own = cmd.get_envs().find(|(k, _)| *k == count);
    let set = own.map_or_else(|| std::env::var_os(count), |(_, v)| v.map(Into::into));
    let mut n = set
        .and_then(|n| n.to_str()?.parse::<usize>().ok())
        .unwrap_or(0);
    let pins = NO_REPO_CODE.map(|(k, v)| (k.to_string(), v));
    for (k, v) in pins.into_iter().chain(drivers) {
        cmd.env(format!("GIT_CONFIG_KEY_{n}"), k)
            .env(format!("GIT_CONFIG_VALUE_{n}"), v);
        n += 1;
    }
    // Git reads GIT_CONFIG_PARAMETERS after the counted list, so an inherited one could undo it.
    Ok(cmd
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_EXTERNAL_DIFF")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env(count, n.to_string()))
}

/// `git config args` on `dir`, as git itself would read it; None when nothing matches.
fn git_config(dir: &Path, args: &[&str]) -> Result<Option<String>, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).arg("config").args(args);
    tool_env(&mut cmd);
    let ran = bounded(cmd, Duration::from_secs(30));
    if !ran.timed_out && ran.code == Some(1) {
        return Ok(None);
    }
    if !ran.ok() {
        return Err(format!("can't read the git config: {}", ran.err_tail(400)));
    }
    String::from_utf8(ran.out)
        .map(Some)
        .map_err(|_| "a name in the git config isn't UTF-8".into())
}

/// The settings that turn off each filter and diff command the git config of `dir` names.
fn drivers_off(dir: &Path) -> Result<std::collections::BTreeMap<String, &'static str>, String> {
    let named = r"^(filter\..*|diff\.external|diff\..*\.(command|textconv))$";
    let args = ["--name-only", "-z", "--get-regexp", named];
    let names = git_config(dir, &args)?.unwrap_or_default();
    let mut off = std::collections::BTreeMap::new();
    for (driver, key) in names.split('\0').filter_map(|k| k.rsplit_once('.')) {
        let to: &[(&str, &str)] = match key {
            _ if driver.starts_with("filter") => &[
                ("clean", ""),
                ("smudge", ""),
                ("process", ""),
                ("required", "false"),
            ],
            "textconv" => &[("textconv", PLAIN_TEXT), ("cachetextconv", "false")],
            "external" => &[("external", PLAIN_DIFF), ("trustexitcode", "false")],
            _ => &[("command", PLAIN_DIFF), ("trustexitcode", "false")],
        };
        off.extend(to.iter().map(|(k, v)| (format!("{driver}.{k}"), *v)));
    }
    Ok(off)
}

/// How many files one git command is given.
const FILES_AT_ONCE: usize = 500;

/// Each of `files` in the worktree `dir` whose attributes name a filter, and its name.
fn filtered(dir: &Path, files: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut all = Vec::new();
    for some in files.chunks(FILES_AT_ONCE) {
        let mut args = vec!["check-attr", "-z", "filter", "--"];
        args.extend(some.iter().map(String::as_str));
        let (ok, out, err) = git_bare(dir, &args, Duration::from_secs(30));
        if !ok {
            return Err(format!("can't read the files' git attributes: {err}"));
        }
        let fields: Vec<&str> = out.split('\0').collect();
        let named = fields
            .chunks_exact(3)
            .filter(|of| !matches!(of[2], "unspecified" | "unset" | "set"));
        all.extend(named.map(|of| (of[0].to_string(), of[2].to_string())));
    }
    Ok(all)
}

/// Refuses when one of `files` in the worktree `dir` goes through a filter the git config requires:
/// without it, git would commit other content than the repo keeps there.
pub(crate) fn needs_no_filter(dir: &Path, files: &[String]) -> Result<(), String> {
    for (file, filter) in filtered(dir, files)? {
        let key = format!("filter.{filter}.required");
        let required = git_config(dir, &["--type=bool", "--get", &key])?;
        if required.is_some_and(|r| r.trim() == "true") {
            return Err(format!(
                "{file} needs the git filter `{filter}`, which podio doesn't run; commit it by hand. Nothing was pushed"
            ));
        }
    }
    Ok(())
}

/// A file checked out in `dir` that is still as git stores it, though the git config has a filter
/// that makes other content of it, and that filter's name. One whose content was fetched since, as
/// `git lfs pull` does, doesn't count.
pub(crate) fn unfiltered(dir: &Path, limit: Duration) -> Result<Option<(String, String)>, String> {
    let named = r"^filter\..*\.(smudge|process)$";
    let set = git_config(dir, &["-z", "--get-regexp", named])?.unwrap_or_default();
    let filters: std::collections::HashSet<&str> = set
        .split('\0')
        .filter_map(|e| e.split_once('\n'))
        .filter(|(_, command)| !command.is_empty())
        .filter_map(|(key, _)| key.strip_prefix("filter.")?.rsplit_once('.'))
        .map(|(filter, _)| filter)
        .collect();
    if filters.is_empty() {
        return Ok(None);
    }
    let (ok, out, err) = git_bare(dir, &["ls-files", "-s", "-z"], limit);
    if !ok {
        return Err(format!("can't list the files: {err}"));
    }
    let stored: std::collections::HashMap<&str, &str> = out
        .split('\0')
        .filter_map(|e| e.split_once('\t'))
        .filter(|(meta, _)| meta.starts_with("100"))
        .filter_map(|(meta, file)| Some((file, meta.split(' ').nth(1)?)))
        .filter(|(file, _)| std::fs::metadata(dir.join(file)).is_ok_and(|m| m.len() > 0))
        .collect();
    let mut files: Vec<String> = stored.keys().map(|f| (*f).to_string()).collect();
    files.sort_unstable();
    let mut through = filtered(dir, &files)?;
    through.retain(|(_, filter)| filters.contains(filter.as_str()));
    for some in through.chunks(FILES_AT_ONCE) {
        let mut args = vec!["hash-object", "--no-filters", "--"];
        args.extend(some.iter().map(|(file, _)| file.as_str()));
        let (ok, out, err) = git_bare(dir, &args, limit);
        if !ok {
            return Err(format!("can't read the files: {err}"));
        }
        let same =
            |((file, _), is): &(&(String, String), &str)| stored.get(file.as_str()) == Some(is);
        if let Some((found, _)) = some.iter().zip(out.lines()).find(same) {
            return Ok(Some(found.clone()));
        }
    }
    Ok(None)
}

/// What to add to the failure of a repo's own command in `dir` when it may have read a file as git
/// stores it; empty when it didn't.
pub(crate) fn filter_note(dir: &Path) -> String {
    match unfiltered(dir, Duration::from_secs(30)) {
        Ok(Some((file, filter))) => format!(
            "\n{file} goes through the git filter `{filter}`, which podio doesn't run: the command saw it as git stores it"
        ),
        _ => String::new(),
    }
}

/// Refuses when the git config names a program that a commit or a push runs by a relative path: in
/// the worktree of a card, that is a file the branch brings.
pub(crate) fn no_relative_program(dir: &Path) -> Result<(), String> {
    let named = r"^(gpg\.(.*\.)?program|gpg\.ssh\.defaultkeycommand|core\.(sshcommand|askpass)|credential\.(.*\.)?helper)$";
    let set = git_config(dir, &["-z", "--get-regexp", named])?.unwrap_or_default();
    for (key, value) in set.split('\0').filter_map(|e| e.split_once('\n')) {
        let path = key.ends_with("program") || key.ends_with("askpass");
        let words = if path {
            vec![value.to_string()]
        } else {
            let line = value.trim_start_matches('!');
            shlex::split(line).unwrap_or_else(|| vec![line.to_string()])
        };
        let relative = words.iter().enumerate().any(|(n, w)| {
            w.contains('/')
                && !w.starts_with(['/', '~'])
                && (n == 0 || w.starts_with('.') || dir.join(w).exists())
        });
        if relative {
            return Err(format!(
                "the git config names a program by a relative path in {key}, which could be a file the branch brings; give its full path. Nothing was pushed"
            ));
        }
    }
    Ok(())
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
    /// Held while the handlers are put in or taken out: a guard made on one thread while another's
    /// last one goes would otherwise save podio's own handler as the old one.
    static SWAP: Mutex<()> = Mutex::new(());

    fn swapping() -> std::sync::MutexGuard<'static, ()> {
        SWAP.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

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
            let _swap = swapping();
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
            let swap = swapping();
            if DEPTH.fetch_sub(1, Ordering::SeqCst) == 1 {
                restore();
            }
            drop(swap);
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
/// Only full paths stay: git or a tool runs in a PR's worktree, where a relative or empty entry would
/// name the PR's own files.
pub(crate) fn tool_path_for(
    path: Option<std::ffi::OsString>,
    home: Option<&Path>,
) -> std::ffi::OsString {
    let mut paths: Vec<PathBuf> = path.map_or_else(
        || vec!["/usr/bin".into(), "/bin".into()],
        |p| std::env::split_paths(&p).collect(),
    );
    paths.retain(|d| d.is_absolute());
    if let Some(home) = home {
        let mut extra = vec![home.join(".local/bin"), home.join(".cargo/bin")];
        if !paths.iter().any(|d| is_executable(&d.join("node"))) {
            extra.extend(newest_nvm_bin(home));
        }
        for dir in extra {
            if dir.is_absolute() && !paths.contains(&dir) {
                paths.push(dir);
            }
        }
    }
    if paths.is_empty() {
        // An empty PATH means the current folder.
        paths = vec!["/usr/bin".into(), "/bin".into()];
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

/// `git -C dir args`, with `no_repo_code`: whether it succeeded, its trimmed stdout, and the tail of
/// its stderr (or stdout).
pub(crate) fn git(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    limit: Duration,
) -> (bool, String, String) {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    if let Err(why) = no_repo_code(tool_env(&mut cmd), dir) {
        return (false, String::new(), why);
    }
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
    fn only_full_paths_stay_on_path() {
        for (given, kept) in [
            (".:/opt/a::bin:/opt/b:./c:", "/opt/a:/opt/b"),
            ("", "/usr/bin:/bin"),
            (".:bin", "/usr/bin:/bin"),
        ] {
            assert_eq!(tool_path_for(Some(given.into()), None), kept, "{given}");
        }
        let path = tool_path_for(Some(".:/opt/a".into()), Some(Path::new("home")));
        assert_eq!(path, "/opt/a", "a relative home adds nothing");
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
