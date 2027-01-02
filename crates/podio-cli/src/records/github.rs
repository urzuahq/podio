use std::collections::HashMap;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use regex::{Regex, RegexBuilder};
use serde_json::Value;

use podio_state::Actor;

use super::common::{die, repr, Res};
use super::ratelimit;

/// Who writes what GitHub said of a PR, whoever's command asked.
pub(crate) fn reader() -> Actor {
    Actor::Kit("github".into())
}

const CONFIG: &str = ".podio/config.yml";
const GH_TIMEOUT: Duration = Duration::from_secs(60);
const MERGE_VIA: [&str; 4] = ["auto", "queue", "auto-merge", "watch"];

fn ci(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .expect("pattern compiles")
}

static GITHUB_ASK: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\bapprove\b.*\bon github\b",
        r"\b(?:approve|merge)\s+(?:the\s+|this\s+|that\s+)?(?:pr|pull request)\b",
        r"\b(?:approve|merge)\s+(?:[\w.-]+/)?[\w.-]+#\d+",
        r"\bplease\s+(?:approve|merge)\b",
        r"github\.com/[^\s/]+/[^\s/]+/pull/\d+.*\b(?:approve|merge)\b|\b(?:approve|merge)\b.*github\.com/[^\s/]+/[^\s/]+/pull/\d+",
    ]
    .into_iter()
    .map(ci)
    .collect()
});

static PREAPPROVAL: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\bmerge\b[\w\s,'-]{0,40}?\b(?:on|when|once|after|if)\s+(?:(?:ci|checks?|it|they)\s+(?:is|are|goes?|turns?)\s+)?green\b",
        r"\b(?:ok(?:ay)?|fine|go ahead|safe|clear(?:ed)?|good)\s+to\s+(?:auto-?)?merge\b",
        r"\b(?:approve|authori[sz]e|allow)\s+(?:auto-?)?merging\b",
        r"\bpre-?approv\w*\b",
        r"\b(?:can|may|should)\s+(?:i|we|you)\s+(?:auto-?)?merge\b",
    ]
    .into_iter()
    .map(ci)
    .collect()
});

static OWNER_REPO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"github\.com/([A-Za-z0-9-]+)/([A-Za-z0-9._-]+)/pull/\d+|\b([A-Za-z0-9-]+)/([A-Za-z0-9._-]+)#\d+")
        .expect("pattern compiles")
});

static MERGE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([A-Za-z0-9](?:[A-Za-z0-9-]{0,38}))/([A-Za-z0-9._-]{1,100})/pull/([1-9][0-9]{0,9})$")
        .expect("pattern compiles")
});

fn owner_repo(text: &str) -> Option<String> {
    let m = OWNER_REPO.captures(text)?;
    let pick = |a, b| m.get(a).or_else(|| m.get(b)).map(|x| x.as_str());
    Some(format!("{}/{}", pick(1, 3)?, pick(2, 4)?))
}

enum Event {
    Out(Vec<u8>),
    Err(Vec<u8>),
    Exit(std::io::Result<ExitStatus>),
}

fn kill_group(pid: u32) {
    let _ = Command::new("kill")
        .args(["-s", "KILL", "--", &format!("-{pid}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Runs `cmd` for at most `limit`, then kills its process group and stops waiting on its pipes.
pub(crate) fn run_bounded(cmd: Command, limit: Duration) -> (bool, String, String) {
    run_bounded_input(cmd, limit, None)
}

/// `run_bounded`, with `input` written to the command's stdin.
pub(crate) fn run_bounded_input(
    mut cmd: Command,
    limit: Duration,
    input: Option<Vec<u8>>,
) -> (bool, String, String) {
    let name = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, String::new(), format!("cannot run {name}: {e}")),
    };
    let pid = child.id();
    if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), input) {
        std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut pipe, &bytes);
        });
    }
    let (tx, rx) = mpsc::channel();
    if let Some(mut pipe) = child.stdout.take() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = std::io::Read::read_to_end(&mut pipe, &mut buf);
            let _ = tx.send(Event::Out(buf));
        });
    }
    if let Some(mut pipe) = child.stderr.take() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = std::io::Read::read_to_end(&mut pipe, &mut buf);
            let _ = tx.send(Event::Err(buf));
        });
    }
    std::thread::spawn(move || {
        let _ = tx.send(Event::Exit(child.wait()));
    });
    let deadline = Instant::now() + limit;
    let (mut out, mut err, mut status) = (None, None, None);
    let mut take = |ev| match ev {
        Event::Out(b) => out = Some(b),
        Event::Err(b) => err = Some(b),
        Event::Exit(s) => status = Some(s),
    };
    let mut done = 0;
    while done < 3 {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(ev) => {
                take(ev);
                done += 1;
            }
            Err(_) => break,
        }
    }
    let overdue = done < 3;
    if overdue {
        kill_group(pid);
        // What the killed group had already closed is still worth reading.
        while let Ok(ev) = rx.recv_timeout(Duration::from_millis(200)) {
            take(ev);
        }
    }
    let text = |b: Option<Vec<u8>>| String::from_utf8_lossy(&b.unwrap_or_default()).into_owned();
    let (so, se) = (text(out), tail(&text(err)));
    match status {
        _ if overdue => (
            false,
            so,
            format!("{name} did not finish within {} s", limit.as_secs().max(1)),
        ),
        Some(Ok(s)) => (s.success(), so, se),
        Some(Err(e)) => (false, so, format!("cannot run {name}: {e}")),
        None => (false, so, format!("{name} ended without a status")),
    }
}

fn tail(err: &str) -> String {
    let chars: Vec<char> = err.trim().chars().collect();
    chars[chars.len().saturating_sub(1000)..].iter().collect()
}

/// `gh` with an argv list: whether it succeeded, its stdout and the tail of its stderr.
pub(crate) fn gh(args: &[&str]) -> (bool, String, String) {
    gh_with(args, None)
}

const READ_TOKEN_MAX_AGE: Duration = Duration::from_secs(10 * 60);
const READ_TOKEN_CMD_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TOKEN_RETRY: Duration = Duration::from_secs(60);
const FALLBACK_LOG_EVERY: Duration = Duration::from_secs(3600);

static READ_SCOPE: OnceLock<String> = OnceLock::new();
static READ_TOKEN: Mutex<ReadToken> = Mutex::new(ReadToken {
    token: None,
    failed: None,
    minting: false,
    fallback_logged: None,
});
static READ_TOKEN_DEAD: LazyLock<Regex> = LazyLock::new(|| ci(r"\b401\b|Bad credentials"));
static READ_TOKEN_FORBIDDEN: LazyLock<Regex> =
    LazyLock::new(|| ci(r"\b403\b|Resource not accessible by integration"));
// The App may not see every repo the user does; those reads go to the user's login rather than reading as absent.
static READ_TOKEN_UNSEEN: LazyLock<Regex> =
    LazyLock::new(|| ci(r"\b404\b|Not Found|Could not resolve to a Repository"));
static TOKEN_LIKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:gh[opsur]_|github_pat_)[A-Za-z0-9_]+|[A-Za-z0-9_\-]{32,}")
        .expect("pattern compiles")
});

struct ReadToken {
    token: Option<(String, Instant)>,
    failed: Option<Instant>,
    minting: bool,
    fallback_logged: Option<Instant>,
}

/// The scope whose `github_reads` settings `gh_read` follows; the first call wins.
pub(crate) fn read_as_scope(scope: &str) {
    let _ = READ_SCOPE.set(scope.to_string());
}

fn read_setting(key: &str) -> Value {
    crate::machine::security::setting(key, READ_SCOPE.get().map(String::as_str))
}

fn read_fallback(t: &mut ReadToken, why: &str) {
    if t.fallback_logged
        .is_some_and(|at| at.elapsed() < FALLBACK_LOG_EVERY)
    {
        return;
    }
    t.fallback_logged = Some(Instant::now());
    eprintln!("podio: github.read_fallback: {why}; reading as the user's gh login");
}

/// What a failed command printed on stderr, with every word it printed on stdout and
/// anything shaped like a token redacted.
pub(crate) fn token_cmd_error(out: &str, err: &str) -> String {
    let mut err = err.trim().to_string();
    for word in out.split_whitespace() {
        err = err.replace(word, "[redacted]");
    }
    let err = TOKEN_LIKE.replace_all(&err, "[redacted]");
    let mut start = err.len().saturating_sub(200);
    while !err.is_char_boundary(start) {
        start += 1;
    }
    err[start..].to_string()
}

/// Runs `github_read_token_cmd`: the token it printed, else why there is none.
fn mint_read_token() -> Result<String, String> {
    let line = read_setting("github_read_token_cmd");
    let Some(argv) = line
        .as_str()
        .and_then(shlex::split)
        .filter(|a| !a.is_empty())
    else {
        return Err("github_read_token_cmd is not set".into());
    };
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    crate::proof::tool_env(&mut cmd);
    let (ok, out, err) = run_bounded(cmd, READ_TOKEN_CMD_TIMEOUT);
    let tok = out.trim();
    if ok && !tok.is_empty() && tok.split_whitespace().count() == 1 {
        return Ok(tok.to_string());
    }
    let err = token_cmd_error(&out, &err);
    Err(format!(
        "github_read_token_cmd failed{}{}",
        if tok.is_empty() {
            ", no token printed"
        } else {
            ""
        },
        if err.is_empty() {
            String::new()
        } else {
            format!(": {err}")
        }
    ))
}

/// Drops the kept read token and failed run, so the next read follows the settings as they are.
pub(crate) fn forget_read_token() {
    if let Ok(mut t) = READ_TOKEN.lock() {
        t.token = None;
        t.failed = None;
    }
}

/// The token `github_read_token_cmd` prints, when `github_reads` is `app`; None means the
/// user's gh login. A token is kept for a few minutes and never logged; a failed run is kept
/// for a minute, and reads go to the user's login meanwhile and while another run is going.
fn read_token() -> Option<String> {
    if read_setting("github_reads") != "app" {
        return None;
    }
    {
        let mut t = READ_TOKEN.lock().ok()?;
        if let Some((tok, at)) = &t.token {
            if at.elapsed() < READ_TOKEN_MAX_AGE {
                return Some(tok.clone());
            }
        }
        t.token = None;
        if t.minting || t.failed.is_some_and(|at| at.elapsed() < READ_TOKEN_RETRY) {
            return None;
        }
        t.minting = true;
    }
    let minted = mint_read_token();
    let mut t = READ_TOKEN.lock().ok()?;
    t.minting = false;
    match minted {
        Ok(tok) => {
            t.failed = None;
            t.token = Some((tok.clone(), Instant::now()));
            Some(tok)
        }
        Err(why) => {
            t.failed = Some(Instant::now());
            read_fallback(&mut t, &why);
            None
        }
    }
}

fn gh_with(args: &[&str], token: Option<&str>) -> (bool, String, String) {
    gh_bounded(args, token, GH_TIMEOUT)
}

/// Who this thread's GitHub writes run as while an [`AsPerson`] lives.
struct Person {
    token: String,
    login: String,
    /// Whether this machine's own `gh` login is the same account.
    same: bool,
    /// A write was refused, and no other login may finish it.
    refused: bool,
    note: Option<String>,
}

thread_local! {
    static PERSON: std::cell::RefCell<Option<Person>> = const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// Whether this thread asked GitHub to change something; None while nothing watches it.
    static ASKED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// What threads nobody watches asked of GitHub: an action's helper thread can't be told from the
/// merge watch, so each counts against every action running meanwhile.
static UNWATCHED: AtomicU64 = AtomicU64::new(0);

/// Puts back what [`asked_during`] found on this thread, however `f` ended, so a panic leaves no
/// thread watched; a watch around it keeps what was asked inside.
struct Watch(Option<bool>);

impl Watch {
    fn start() -> Self {
        Watch(ASKED.replace(Some(false)))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let inner = ASKED.get() == Some(true);
        ASKED.set(self.0.map(|outer| outer || inner));
    }
}

/// Whether GitHub may have been asked to change anything while `f` ran. False only when it wasn't:
/// no `gh` write started, no push was about to, and no repo's own command ran, on this thread or
/// on one that isn't another watched action's.
pub(crate) fn asked_during<T>(f: impl FnOnce() -> T) -> (T, bool) {
    asked_beside(&UNWATCHED, f)
}

fn asked_beside<T>(unwatched: &AtomicU64, f: impl FnOnce() -> T) -> (T, bool) {
    let before = unwatched.load(Ordering::SeqCst);
    let watch = Watch::start();
    let r = f();
    let mine = ASKED.get() == Some(true);
    drop(watch);
    (r, mine || unwatched.load(Ordering::SeqCst) != before)
}

/// Called before anything that asks, or may ask, GitHub to change something.
pub(crate) fn note_asked() {
    note_asked_in(&UNWATCHED);
}

fn note_asked_in(unwatched: &AtomicU64) {
    if ASKED.get().is_some() {
        ASKED.set(Some(true));
    } else {
        unwatched.fetch_add(1, Ordering::SeqCst);
    }
}

/// This thread's `gh` writes run on a person's own token until this is dropped.
#[derive(Debug)]
pub(crate) struct AsPerson(());

pub(crate) fn act_as(token: String, login: String, same: bool) -> AsPerson {
    PERSON.with_borrow_mut(|p| {
        *p = Some(Person {
            token,
            login,
            same,
            refused: false,
            note: None,
        });
    });
    AsPerson(())
}

/// Why a write of the live [`AsPerson`] fell back to the machine's own login, when one did.
pub(crate) fn fell_back() -> Option<String> {
    PERSON.with_borrow(|p| p.as_ref().and_then(|p| p.note.clone()))
}

impl Drop for AsPerson {
    fn drop(&mut self) {
        PERSON.with_borrow_mut(|p| *p = None);
    }
}

/// The person this thread writes as; None once a write fell back to the machine's own login, so
/// what follows is checked and recorded as that login.
pub(crate) fn acting_as() -> Option<String> {
    PERSON.with_borrow(|p| {
        p.as_ref()
            .filter(|p| p.note.is_none())
            .map(|p| p.login.clone())
    })
}

/// The account this machine's own `gh` is signed in as now, lowercased.
pub(crate) fn machine_login() -> Option<String> {
    let (ok, me, _) = gh_run(&["api", "user", "--jq", ".login"], None, "user", GH_TIMEOUT);
    let me = me.trim().to_lowercase();
    (ok && !me.is_empty()).then_some(me)
}

/// Whether this thread acts as a person the machine's own login isn't, so nothing may be left for
/// that login to do in their name.
pub(crate) fn person_apart() -> bool {
    PERSON.with_borrow(|p| p.as_ref().is_some_and(|p| !p.same))
}

/// Whether a write was refused on the person's token with no login left that may finish it.
pub(crate) fn person_refused() -> bool {
    PERSON.with_borrow(|p| p.as_ref().is_some_and(|p| p.refused))
}

/// Why GitHub didn't take a write on the person's token though their own login may: nothing was
/// written, so the same write can run on the machine's login.
fn token_refused(se: &str) -> Option<&'static str> {
    if se.contains("Bad credentials") || se.contains("HTTP 401") {
        return Some("GitHub no longer takes the sign-in; sign in to GitHub again");
    }
    [
        "Resource not accessible by integration",
        "Could not resolve to a Repository",
        "Could not resolve to a PullRequest",
        "HTTP 404",
    ]
    .iter()
    .any(|s| se.contains(s))
    .then_some("the page's GitHub App isn't installed on this repository")
}

/// `gh` as the user's login, for at most `limit`.
pub(crate) fn gh_long(args: &[&str], limit: Duration) -> (bool, String, String) {
    gh_bounded(args, None, limit)
}

/// Runs `gh` unless its token is under a rate limit that bars this call, which then fails with
/// the limit's message; a write waits its turn behind this process's other writes. A refusal for
/// a rate limit is recorded, so no podio process asks on that token again until it lifts.
fn gh_bounded(args: &[&str], token: Option<&str>, limit: Duration) -> (bool, String, String) {
    if token.is_none() && ratelimit::is_write(args) {
        let person = PERSON.with_borrow(|p| {
            p.as_ref()
                .filter(|p| p.note.is_none())
                .map(|p| (p.token.clone(), p.login.clone(), p.same))
        });
        if let Some((t, login, same)) = person {
            let key = format!("person:{login}");
            let r = gh_run(args, Some(&t), &key, limit);
            let Some(why) = (!r.0).then(|| token_refused(&r.2)).flatten() else {
                return r;
            };
            // The action was checked for this person, so only their own login may finish it.
            if !same {
                PERSON.with_borrow_mut(|p| {
                    if let Some(p) = p {
                        p.refused = true;
                    }
                });
                let said = format!("{why}, and this machine's gh login isn't {login}: {}", r.2);
                return (false, r.1, said);
            }
            let machine = gh_run(args, None, "user", limit);
            // Refused the same way on both logins, the thing itself is missing: nothing fell back.
            if machine.0 || token_refused(&machine.2).is_none() {
                PERSON.with_borrow_mut(|p| {
                    if let Some(p) = p {
                        p.note = Some(why.into());
                    }
                });
            }
            return machine;
        }
    }
    gh_run(
        args,
        token,
        if token.is_some() { "app" } else { "user" },
        limit,
    )
}

fn gh_run(
    args: &[&str],
    token: Option<&str>,
    key: &str,
    limit: Duration,
) -> (bool, String, String) {
    let write = ratelimit::is_write(args);
    if write && key == "app" {
        return (
            false,
            String::new(),
            "a write never runs on the read token".into(),
        );
    }
    let free = args == ["api", "rate_limit"];
    if !free {
        if let Some(l) = ratelimit::blocked(key, write) {
            return (false, String::new(), l.message());
        }
    }
    let run = || {
        if write {
            note_asked();
        }
        super::usage::count(args);
        let mut cmd = Command::new("gh");
        cmd.args(args);
        crate::proof::tool_env(&mut cmd);
        if let Some(t) = token {
            cmd.env_remove("GITHUB_TOKEN")
                .env_remove("GH_ENTERPRISE_TOKEN")
                .env("GH_TOKEN", t);
        }
        run_bounded(cmd, limit)
    };
    let (ok, so, se) = if write {
        ratelimit::one_write(run)
    } else {
        run()
    };
    if ok || free {
        return (ok, so, se);
    }
    let Some(l) = ratelimit::classify(&limit_text(&so, &se), super::clock::now_secs()) else {
        return (ok, so, se);
    };
    let reset = (l.kind == ratelimit::Kind::Primary && l.retry_at == 0)
        .then(|| gh_run(&["api", "rate_limit"], token, key, GH_TIMEOUT))
        .and_then(|(ok, out, _)| ok.then(|| ratelimit::spent_reset(&out)).flatten());
    let l = ratelimit::record(key, l, reset);
    (ok, so, format!("{se}\n{}", l.message()).trim().to_string())
}

/// What a failed call says about a rate limit: stderr, the response headers of a `gh api -i`
/// call, and a GraphQL `RATE_LIMITED` error, never the response body, which holds PR titles.
fn limit_text(so: &str, se: &str) -> String {
    let headers = if so.starts_with("HTTP/") {
        so.split("\r\n\r\n")
            .next()
            .and_then(|h| h.split("\n\n").next())
            .unwrap_or_default()
    } else {
        ""
    };
    let graphql = serde_json::from_str::<Value>(so)
        .ok()
        .and_then(|v| v.get("errors").and_then(Value::as_array).cloned())
        .is_some_and(|errs| {
            errs.iter()
                .any(|e| e.get("type") == Some(&Value::from("RATE_LIMITED")))
        })
        .then_some("API rate limit exceeded")
        .unwrap_or_default();
    format!("{headers}\n{graphql}\n{se}")
}

/// The rate limit GitHub reads are under now, if any.
pub(crate) fn reads_limited() -> Option<ratelimit::Limited> {
    let key = if read_setting("github_reads") == "app" {
        "app"
    } else {
        "user"
    };
    ratelimit::blocked(key, false)
}

/// `gh` for a read-only call: with `github_reads=app` it runs on the read token, and on the
/// user's login when the token can't be had, is refused as invalid, or can't see the repo (whose
/// reads then go to the login for [`UNSEEN_FOR`] seconds). Writes and reads whose answer
/// depends on who asks use `gh`.
pub(crate) fn gh_read(args: &[&str]) -> (bool, String, String) {
    let (ok, so, se, _) = gh_read_as(args, Fallback::Refused);
    (ok, so, se)
}

/// `gh_read` for a call whose 404 is an answer (a file that isn't there), not a refused token:
/// only a 401 or 403 goes to the user's login.
fn gh_read_probe(args: &[&str]) -> (bool, String, String) {
    let (ok, so, se, _) = gh_read_as(args, Fallback::Forbidden);
    (ok, so, se)
}

/// `gh_read` for a GraphQL query over many repos: only a dead token goes to the user's login, so
/// one repo the token can't see doesn't move the whole query; the caller splits such repos out.
/// The last value is whether the answer came from the read token.
pub(crate) fn gh_read_batch(args: &[&str]) -> (bool, String, String, bool) {
    gh_read_as(args, Fallback::Dead)
}

/// Which refusals of the read token send a read to the user's login.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fallback {
    Dead,
    Forbidden,
    Refused,
}

static ARG_PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([^/\s]+/[^/\s]+)/pull/").expect("pattern compiles")
});
static ARG_API_REPO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/?repos/([^/\s?]+/[^/\s?]+)").expect("pattern compiles"));

/// The `owner/repo` a gh call reads, when its argv names one: a PR URL, a `repos/…` path, `-R`, `repo view`, or GraphQL `owner=`/`name=` fields.
fn repo_in(args: &[&str]) -> Option<String> {
    let mut prev = "";
    for (i, a) in args.iter().enumerate() {
        if let Some(m) = ARG_PR_URL.captures(a).or_else(|| ARG_API_REPO.captures(a)) {
            return Some(m[1].to_string());
        }
        if matches!(prev, "-R" | "--repo") || (i == 2 && args[..2] == ["repo", "view"]) {
            return Some((*a).to_string());
        }
        prev = a;
    }
    let field = |k: &str| {
        args.windows(2)
            .filter(|w| matches!(w[0], "-f" | "-F" | "--field" | "--raw-field"))
            .find_map(|w| w[1].strip_prefix(k))
            .filter(|v| !v.is_empty() && !v.contains('/'))
    };
    Some(format!("{}/{}", field("owner=")?, field("name=")?))
}

/// Whether a refusal is about the whole repo rather than one thing in it: GraphQL couldn't
/// resolve the repository, or the read was of `repos/{repo}` itself. Only then is the repo
/// remembered; a missing PR or review on a repo the token sees falls back for that call alone.
fn repo_level(args: &[&str], repo: &str, se: &str) -> bool {
    REPO_UNRESOLVED.is_match(se)
        || args.iter().any(|a| {
            a.trim_start_matches('/')
                .split(['?', '#'])
                .next()
                .is_some_and(|p| p.eq_ignore_ascii_case(&format!("repos/{repo}")))
        })
}

static REPO_UNRESOLVED: LazyLock<Regex> =
    LazyLock::new(|| ci(r"Could not resolve to a Repository"));

/// Whether gh's or GraphQL's words say the read token can't see a repo.
pub(crate) fn token_cannot_see(text: &str) -> bool {
    READ_TOKEN_UNSEEN.is_match(text) || READ_TOKEN_FORBIDDEN.is_match(text)
}

/// Whether reads ask for the read token at all (`github_reads=app`).
pub(crate) fn reads_on_token() -> bool {
    read_setting("github_reads") == "app"
}

const UNSEEN_FOR: i64 = 3600;
static UNSEEN_LOCK: Mutex<()> = Mutex::new(());
static UNSEEN_NOTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn unseen_file() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| std::path::PathBuf::from(h).join(".cache/podio/gh-unseen.json"))
}

fn unseen_load() -> serde_json::Map<String, Value> {
    unseen_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Whether the read token was found unable to see `repo` within the last [`UNSEEN_FOR`] seconds.
pub(crate) fn token_unseen(repo: &str) -> bool {
    let now = super::clock::now_secs();
    unseen_load()
        .get(&repo.to_lowercase())
        .and_then(Value::as_i64)
        .is_some_and(|until| until > now)
}

/// Remembers, in a file every podio process on the machine reads, that the read token can't
/// see `repo`, and notes it for [`take_unseen`].
pub(crate) fn mark_unseen(repo: &str) {
    note_unseen(repo);
    let Some(f) = unseen_file() else { return };
    let Some(dir) = f.parent() else { return };
    let _g = UNSEEN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _flock = ratelimit::lock_beside(&f);
    let now = super::clock::now_secs();
    let mut all = unseen_load();
    all.retain(|_, v| v.as_i64().is_some_and(|t| t > now));
    all.insert(repo.to_lowercase(), Value::from(now + UNSEEN_FOR));
    let tmp = dir.join(format!(".gh-unseen.{}.tmp", std::process::id()));
    let _ = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&tmp, Value::Object(all).to_string()))
        .and_then(|()| std::fs::rename(&tmp, &f));
}

/// Notes that `repo` was read on the user's login because the read token can't see it.
pub(crate) fn note_unseen(repo: &str) {
    let repo = repo.to_lowercase();
    if let Ok(mut n) = UNSEEN_NOTED.lock() {
        if !n.contains(&repo) {
            n.push(repo);
        }
    }
}

/// The repos read on the user's login since the last call because the read token can't see them.
pub(crate) fn take_unseen() -> Vec<String> {
    UNSEEN_NOTED
        .lock()
        .map(|mut n| std::mem::take(&mut *n))
        .unwrap_or_default()
}

fn gh_read_as(args: &[&str], fallback: Fallback) -> (bool, String, String, bool) {
    let Some(token) = read_token() else {
        let (ok, so, se) = gh(args);
        return (ok, so, se, false);
    };
    let repo = repo_in(args);
    if let Some(r) = repo.as_deref().filter(|r| token_unseen(r)) {
        note_unseen(r);
        let (ok, so, se) = gh(args);
        return (ok, so, se, false);
    }
    let (ok, so, se) = gh_with(args, Some(&token));
    let se = se.replace(token.as_str(), "[redacted]");
    if ok {
        return (ok, so, se, true);
    }
    // A rate-limited read token doesn't fall back: the user's login is kept for writes.
    if ratelimit::classify(&limit_text(&so, &se), super::clock::now_secs()).is_some() {
        return (ok, so, se, true);
    }
    if READ_TOKEN_DEAD.is_match(&se) {
        if let Ok(mut t) = READ_TOKEN.lock() {
            if t.token.as_ref().is_some_and(|(k, _)| *k == token) {
                t.token = None;
            }
        }
    } else if fallback != Fallback::Dead
        && (READ_TOKEN_FORBIDDEN.is_match(&se)
            || (fallback == Fallback::Refused && READ_TOKEN_UNSEEN.is_match(&se)))
    {
        if let Some(r) = repo.as_deref().filter(|r| repo_level(args, r, &se)) {
            mark_unseen(r);
        }
    } else {
        return (ok, so, se, true);
    }
    if let Ok(mut t) = READ_TOKEN.lock() {
        let last = se.lines().last().unwrap_or("no answer");
        let last = TOKEN_LIKE.replace_all(last, "[redacted]");
        read_fallback(&mut t, &format!("read token refused: {last}"));
    }
    let (ok, so, se) = gh(args);
    (ok, so, se, false)
}

/// The smaller remaining share of the read token's GraphQL and core limits, from
/// `gh api rate_limit` (which costs none); None when it can't be read.
pub(crate) fn budget_ratio(stdout: &str) -> Option<f64> {
    let d = serde_json::from_str::<Value>(stdout).ok()?;
    ["graphql", "core"]
        .iter()
        .map(|k| {
            let r = d.get("resources")?.get(k)?;
            Some(r.get("remaining")?.as_f64()? / r.get("limit")?.as_f64()?.max(1.0))
        })
        .try_fold(f64::INFINITY, |m, x| x.map(|x| m.min(x)))
}

pub(super) fn config_paths() -> Vec<String> {
    let mut paths = vec![CONFIG.to_string()];
    if let Some(extra) = std::env::var_os("PODIO_LEGACY_REPO_CONFIG") {
        paths.extend(
            extra
                .to_string_lossy()
                .split(':')
                .filter(|p| !p.is_empty())
                .map(str::to_string),
        );
    }
    paths
}

pub(crate) fn config_label() -> String {
    let paths = config_paths();
    match paths.split_first() {
        Some((first, rest)) if !rest.is_empty() => format!("{first} (or {})", rest.join(", ")),
        _ => CONFIG.to_string(),
    }
}

static YAML11_BOOL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:yes|Yes|YES|true|True|TRUE|on|On|ON|no|No|NO|false|False|FALSE|off|Off|OFF)$")
        .expect("pattern compiles")
});

/// `page.<key>` as `yaml.safe_load` reads it: a YAML 1.1 word counts only when it is written
/// plain as that value; any form this can't vouch for reads as a string.
pub(super) fn yaml11_bool(v: &Value, text: &str, key: &str) -> Option<bool> {
    if let Value::Bool(b) = v {
        return Some(*b);
    }
    let word = v.as_str().filter(|w| YAML11_BOOL.is_match(w))?;
    if !plain_value(text, key, word) {
        return None;
    }
    Some(matches!(
        word.to_ascii_lowercase().as_str(),
        "yes" | "true" | "on"
    ))
}

/// Whether some `<key>: <word>` is the node the parser reads as `page.<key>`. Each candidate's
/// word is swapped for `[]`: only a plain scalar in that value position turns `page.<key>` into
/// a list. Quoted and block scalars, a later duplicate key or `page`, and text inside another
/// scalar all leave it a string. Each try parses the whole text, so a config with more
/// candidates than a real one has reads as a string.
fn plain_value(text: &str, key: &str, word: &str) -> bool {
    const MAX_TRIES: usize = 8;
    let Ok(pair) = Regex::new(&format!(
        r"\b{}[ \t]*:\s*({})\b",
        regex::escape(key),
        regex::escape(word)
    )) else {
        return false;
    };
    let spans: Vec<_> = pair
        .captures_iter(text)
        .filter_map(|c| c.get(1))
        .take(MAX_TRIES + 1)
        .collect();
    if spans.len() > MAX_TRIES {
        return false;
    }
    spans.iter().any(|m| {
        let swapped = format!("{}[]{}", &text[..m.start()], &text[m.end()..]);
        yaml_serde::from_str::<Value>(&swapped)
            .ok()
            .and_then(|doc| doc.get("page")?.get(key).cloned())
            == Some(Value::Array(Vec::new()))
    })
}

/// The repo config text on its default branch, trying `.podio/config.yml` then the extra
/// paths of `PODIO_LEGACY_REPO_CONFIG`; `Ok(None)` when none exists.
pub(crate) fn repo_config_text(repo: &str) -> Result<Option<String>, String> {
    Ok(repo_config_found(repo)?.map(|(text, _)| text))
}

/// `repo_config_text` with the path it was found at.
pub(super) fn repo_config_found(repo: &str) -> Result<Option<(String, String)>, String> {
    for path in config_paths() {
        let (ok, so, se) = gh_read_probe(&["api", &format!("repos/{repo}/contents/{path}")]);
        if !ok {
            if se.contains("404") || se.contains("Not Found") {
                continue;
            }
            return Err(format!("can't read {repo}'s {path}: {se}"));
        }
        let text = serde_json::from_str::<Value>(&so)
            .ok()
            .and_then(|v| v.get("content")?.as_str().map(str::to_string))
            .and_then(|c| {
                let c: String = c.split_whitespace().collect();
                base64::engine::general_purpose::STANDARD.decode(c).ok()
            })
            .and_then(|b| String::from_utf8(b).ok());
        return match text {
            Some(t) => Ok(Some((t, path))),
            None => Err(format!("can't read {repo}'s {path}: not a file")),
        };
    }
    Ok(None)
}

/// `None` if `<owner>/<repo>` lets the page merge its PRs, else why not.
pub(crate) fn merge_enabled(repo: &str) -> Option<String> {
    merge_page(repo).err()
}

/// The repo config's `page` section when it lets the page merge the repo's PRs, else why not.
pub(crate) fn merge_page(repo: &str) -> Result<serde_json::Map<String, Value>, String> {
    let label = config_label();
    let text = match repo_config_text(repo) {
        Ok(Some(t)) => t,
        Ok(None) => return Err(format!("{repo} has no {label} on its default branch")),
        Err(e) => return Err(e),
    };
    let page = page_section(repo, &text)?;
    let merge = page
        .get("merge")
        .and_then(|m| yaml11_bool(m, &text, "merge"));
    if merge == Some(true) {
        Ok(page)
    } else {
        Err(format!("{repo}'s {label} doesn't set page.merge: true"))
    }
}

/// The `page` section of a repo config's text, empty when it has none; an error when the text
/// doesn't parse or sets an unknown `page.merge_via`.
pub(super) fn page_section(
    repo: &str,
    text: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    let label = config_label();
    let doc: Value =
        yaml_serde::from_str(text).map_err(|e| format!("{repo}'s {label} doesn't parse: {e}"))?;
    let page = match doc.get("page") {
        Some(Value::Object(p)) => p.clone(),
        _ => serde_json::Map::new(),
    };
    if let Some(v) = page.get("merge_via") {
        if !v.as_str().is_some_and(|v| MERGE_VIA.contains(&v)) {
            return Err(format!(
                "{repo}'s {label}: page.merge_via must be one of {}",
                MERGE_VIA.join(", ")
            ));
        }
    }
    if let Some(v) = page.get("merge_approval_checks") {
        let names = v.as_array().filter(|a| {
            a.iter()
                .all(|x| x.as_str().is_some_and(|x| !x.trim().is_empty()))
        });
        if names.is_none() {
            return Err(format!(
                "{repo}'s {label}: page.merge_approval_checks must be a list of check names or globs"
            ));
        }
    }
    Ok(page)
}

/// The check names or fnmatch globs `page.merge_approval_checks` says the person's approval
/// clears: required checks red only until the decider approves.
pub(crate) fn approval_checks(page: &serde_json::Map<String, Value>) -> Vec<String> {
    page.get("merge_approval_checks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// fnmatch's case-sensitive match: `*` any run (slashes too), `?` one character.
pub(crate) fn glob(pat: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// What GitHub said about each repo, fetched before the write transaction opens: a transaction
/// never waits on GitHub.
#[derive(Default)]
pub(super) struct Probe(HashMap<String, Option<String>>);

impl Probe {
    pub(super) fn fetch(repos: impl IntoIterator<Item = String>) -> Self {
        let mut seen = HashMap::new();
        for repo in repos {
            seen.entry(repo.clone())
                .or_insert_with(|| merge_enabled(&repo));
        }
        Probe(seen)
    }

    /// A probe of one repo already read: `why` is `None` when it lets the page merge its PRs.
    pub(super) fn known(repo: String, why: Option<String>) -> Self {
        Probe(HashMap::from([(repo, why)]))
    }

    /// `None` if `repo` lets the page merge its PRs, else why not.
    pub(super) fn merge_enabled(&self, repo: &str) -> Res<Option<String>> {
        match self.0.get(repo) {
            Some(r) => Ok(r.clone()),
            None => die(format!(
                "the records changed while {repo} was being read on GitHub; run the command again"
            )),
        }
    }
}

/// `<owner>/<repo>` when a task title asks the person to approve or merge a PR on GitHub.
pub(super) fn github_ask_repo(title: &str, why: Option<&str>) -> Option<String> {
    if !GITHUB_ASK.iter().any(|r| r.is_match(title)) {
        return None;
    }
    [Some(title), why]
        .into_iter()
        .flatten()
        .find_map(owner_repo)
}

fn preapproval_repo(texts: &[&str]) -> Option<String> {
    let joined = texts.join("\n");
    if !PREAPPROVAL
        .iter()
        .chain(GITHUB_ASK.iter())
        .any(|r| r.is_match(&joined))
    {
        return None;
    }
    owner_repo(&joined)
}

fn merge_asks_in(doc: Option<&Value>, scope: &str) -> String {
    let key = "decision_merge_asks";
    let get = |section: Option<&Value>| section.and_then(|s| s.get(key)).cloned();
    doc.and_then(|d| get(d.get("scopes").and_then(|s| s.get(scope))))
        .or_else(|| doc.and_then(|d| get(d.get("machine"))))
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "refuse".into())
}

/// The scope's `decision_merge_asks` setting from `~/.config/podio/security.json`, the file a
/// passkey protects; `refuse` when it is missing or unreadable. No environment variable can
/// point elsewhere, or an agent could loosen the setting.
fn merge_asks_mode(scope: &str) -> String {
    let doc = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join(".config/podio/security.json"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    merge_asks_in(doc.as_ref(), scope)
}

/// Reads from GitHub what `refuse_merge_preapproval` will need, before the transaction opens.
pub(super) fn preapproval_probe(scope: &str, texts: &[&str]) -> Probe {
    if merge_asks_mode(scope) == "allow" {
        return Probe::default();
    }
    Probe::fetch(preapproval_repo(texts))
}

/// Refuses a decision that asks the person to pre-approve merging a PR of a repo whose page
/// merges from a card.
pub(super) fn refuse_merge_preapproval(scope: &str, texts: &[&str], probe: &Probe) -> Res {
    let mode = merge_asks_mode(scope);
    if mode == "allow" {
        return Ok(());
    }
    let Some(repo) = preapproval_repo(texts) else {
        return Ok(());
    };
    if probe.merge_enabled(&repo)?.is_some() {
        return Ok(());
    }
    if mode == "warn" {
        eprintln!(
            "warning: this decision asks to pre-approve merging a {repo} PR; a text answer never authorizes a merge. Prefer `podio ready <pr url>@<head>`"
        );
        return Ok(());
    }
    die(format!(
        "{repo} merges from the page's Merge card, so a decision can't pre-approve a merge: a text answer never authorizes one. Use `podio ready <pr url>@<head>`; its \"Merge when green\" pins the head the person approves"
    ))
}

/// `(url, head, <owner>/<repo>)` of `--merge URL@SHA`.
fn merge_target(v: &str) -> Res<(String, String, String)> {
    let (url, head) = v.rsplit_once('@').unzip();
    let m = url.and_then(|u| MERGE_URL.captures(u));
    let (Some(url), Some(head), Some(m)) = (url, head, m) else {
        return die(format!(
            "--merge: expected https://github.com/<owner>/<repo>/pull/<n>@<sha>, got {}",
            repr(v)
        ));
    };
    if head.len() != 40 || !head.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
        return die("--merge: the head must be the full 40-character lowercase hex sha");
    }
    Ok((url.into(), head.into(), format!("{}/{}", &m[1], &m[2])))
}

/// The repo a `--merge` value names, when it is well formed.
pub(super) fn merge_repo(v: &str) -> Option<String> {
    merge_target(v).ok().map(|(_, _, repo)| repo)
}

/// `{url, head}` for `--merge URL@SHA`, once the repo has turned the Merge button on.
pub(super) fn parse_merge(v: &str, probe: &Probe) -> Res<Value> {
    let (url, head, repo) = merge_target(v)?;
    if let Some(why) = probe.merge_enabled(&repo)? {
        return die(format!(
            "--merge: {why}. The repo turns the Merge button on with `page: {{merge: true}}` in {}",
            config_label()
        ));
    }
    Ok(serde_json::json!({"url": url, "head": head}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_counts_as_asked_whatever_thread_an_action_asks_on() {
        let helper = || std::thread::scope(|s| s.spawn(note_asked).join().unwrap());
        assert!(asked_during(helper).1, "a thread the action started");
        let check = || crate::records::card::run_check(std::path::Path::new("/"), "true");
        assert!(asked_during(check).1, "a repo's own command");
    }

    #[test]
    fn only_an_unwatched_thread_counts_against_an_action_beside_it() {
        let own = AtomicU64::new(0);
        let beside = |f: &(dyn Fn() + Sync)| {
            asked_beside(&own, || {
                std::thread::scope(|s| s.spawn(f).join().unwrap());
            })
            .1
        };
        let watched = || assert!(asked_beside(&own, || note_asked_in(&own)).1);
        assert!(!beside(&watched), "another watched action");
        assert!(beside(&|| note_asked_in(&own)), "a thread nobody watches");
        assert!(!beside(&|| ()), "only while it happens");
    }

    #[test]
    fn what_an_inner_watch_saw_counts_for_the_outer_one() {
        let own = AtomicU64::new(0);
        let ask = || note_asked_in(&own);
        let (inner, outer) = asked_beside(&own, || asked_beside(&own, ask).1);
        assert!(inner && outer);
        let (inner, outer) = asked_beside(&own, || {
            ask();
            asked_beside(&own, || ()).1
        });
        assert!(!inner && outer, "what came before the inner one");
        assert!(!asked_beside(&own, || asked_beside(&own, || ())).1);
        assert_eq!(own.load(Ordering::SeqCst), 0, "all on a watched thread");
    }

    #[test]
    fn a_panic_leaves_the_thread_unwatched_and_an_outer_watch_told() {
        let own = AtomicU64::new(0);
        let falls = || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                asked_beside(&own, || {
                    note_asked_in(&own);
                    panic!("the action fell over");
                })
            }));
        };
        falls();
        assert_eq!(ASKED.get(), None);
        note_asked_in(&own);
        assert_eq!(own.load(Ordering::SeqCst), 1, "an unwatched thread again");
        assert!(asked_beside(&own, falls).1);
    }

    #[test]
    fn a_write_never_runs_on_the_read_token() {
        for w in [
            &["api", "-X", "POST", "repos/o/r/pulls/1/reviews"][..],
            &["pr", "merge", "https://github.com/o/r/pull/1"],
            &["api", "graphql", "-f", "query=mutation { x }"],
        ] {
            let (ok, so, se) = gh_bounded(w, Some("ghs_x"), GH_TIMEOUT);
            assert!(!ok && so.is_empty(), "{w:?}");
            assert_eq!(se, "a write never runs on the read token");
        }
    }

    #[test]
    fn only_a_repo_level_refusal_remembers_the_repo() {
        assert!(repo_level(
            &["api", "repos/o/r"],
            "o/r",
            "HTTP 404: Not Found"
        ));
        assert!(repo_level(
            &["api", "graphql", "-f", "query=x"],
            "o/r",
            "Could not resolve to a Repository with the name 'o/r'."
        ));
        assert!(!repo_level(
            &["api", "repos/o/r/pulls/999/reviews"],
            "o/r",
            "HTTP 404: Not Found"
        ));
        assert!(!repo_level(
            &["pr", "view", "https://github.com/o/r/pull/9"],
            "o/r",
            "HTTP 403: Resource not accessible by integration"
        ));
    }

    #[test]
    fn the_repo_a_read_names_is_found() {
        let cases: [(&[&str], Option<&str>); 7] = [
            (
                &["pr", "view", "https://github.com/o/r/pull/7", "--json", "x"],
                Some("o/r"),
            ),
            (&["api", "repos/o/r/rules/branches/main"], Some("o/r")),
            (&["api", "--paginate", "repos/o/r?x=1"], Some("o/r")),
            (&["pr", "list", "--repo", "o/r"], Some("o/r")),
            (&["repo", "view", "o/r", "--json", "x"], Some("o/r")),
            (&["api", "graphql", "-f", "query=x"], None),
            (
                &[
                    "api", "graphql", "-f", "query=x", "-f", "owner=o", "-F", "name=r",
                ],
                Some("o/r"),
            ),
        ];
        for (args, want) in cases {
            assert_eq!(repo_in(args).as_deref(), want, "{args:?}");
        }
    }

    #[test]
    fn a_pr_title_is_never_read_as_a_rate_limit() {
        let now = 1_000;
        let body = r#"{"data":{"a":{"title":"Handle API rate limit exceeded, HTTP 429"}},"errors":[{"type":"NOT_FOUND"}]}"#;
        assert!(
            ratelimit::classify(&limit_text(body, "gh: Could not resolve"), now).is_none(),
            "titles in the body are ignored"
        );
        let limited = r#"{"errors":[{"type":"RATE_LIMITED","message":"x"}]}"#;
        assert!(
            ratelimit::classify(&limit_text(limited, ""), now).is_some(),
            "a GraphQL RATE_LIMITED error counts"
        );
        let resp =
            "HTTP/2.0 403 Forbidden\r\nX-Ratelimit-Remaining: 0\r\n\r\n{\"message\":\"fine\"}";
        assert!(
            ratelimit::classify(&limit_text(resp, ""), now).is_some(),
            "the header block counts"
        );
    }

    fn sh(script: &str, limit: Duration) -> (bool, String, String, Duration) {
        let start = Instant::now();
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        let (ok, so, se) = run_bounded(cmd, limit);
        (ok, so, se, start.elapsed())
    }

    #[test]
    fn a_command_that_finishes_returns_its_output() {
        let (ok, so, se, _) = sh("echo out; echo err >&2", Duration::from_secs(10));
        assert!(ok);
        assert_eq!(so, "out\n");
        assert_eq!(se, "err");
    }

    #[test]
    fn a_command_past_the_deadline_is_killed_with_its_children() {
        let (ok, _, se, took) = sh("sleep 30 & sleep 30", Duration::from_millis(300));
        assert!(!ok);
        assert!(se.contains("did not finish"), "{se}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn a_grandchild_holding_the_pipes_does_not_hold_the_caller() {
        let (_, _, _, took) = sh("sleep 30 & exit 0", Duration::from_millis(300));
        assert!(took < Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn yaml_one_point_one_words_are_booleans_only_when_plain_in_page() {
        let read = |t: &str| {
            let doc = yaml_serde::from_str::<Value>(t).unwrap();
            yaml11_bool(&doc["page"]["merge"], t, "merge")
        };
        assert_eq!(read("page:\n  merge: yes\n"), Some(true));
        assert_eq!(read("page:\n  # note\n  merge: Off  # no\n"), Some(false));
        assert_eq!(read("page:\n  merge: true\n"), Some(true));
        assert_eq!(read("page:\n  merge: \"yes\"\n"), None);
        assert_eq!(read("page:\n  merge: 'on'\n"), None);
        assert_eq!(read("page:\n  merge: maybe\n"), None);
        assert_eq!(read("page:\n  merge: 1\n"), None);
        assert_eq!(read("page: {merge: on}"), Some(true));
        assert_eq!(read("page: {via: x, merge: yes}  # c"), Some(true));
        assert_eq!(read("page: {merge: \"yes\"}\nother: {merge: yes}"), None);
        let refused = [
            "other:\n  merge: yes\npage:\n  merge: \"yes\"\n",
            "page:\n  merge: \"yes\"\n  notes: |\n    merge: yes\n",
            "page:\n  merge: yes\n  merge: \"yes\"\n",
            "page:\n  merge: yes\n  merge: !!str yes\n",
            "page:\n  merge: yes\npage: {merge: \"yes\"}\n",
            "page: {merge: yes}\npage:\n  merge: \"yes\"\n",
            "page:\n  notes: \"a\n  merge: yes\n  b\"\n  merge: \"yes\"\n",
            "page:\n  notes: 'a\n  merge: yes\n  b'\n  merge: \"yes\"\n",
            "page:\n  notes: [\n  merge: yes\n  ]\n  merge: \"yes\"\n",
            "page:\n  merge: |-\n    yes\n",
            "page:\n  merge: \"\\\n    yes\"\n",
        ];
        for t in refused {
            assert_eq!(read(t), None, "{t:?}");
        }
        let many = format!(
            "x:\n{}page:\n  merge: \"yes\"\n",
            "  merge: yes\n".repeat(20_000)
        );
        let started = std::time::Instant::now();
        assert_eq!(read(&many), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(read("page:\r\n  merge: yes\r\n"), Some(true));
        assert_eq!(
            read("page:\n  merge: \"yes\"\n  merge: yes\n"),
            Some(true),
            "the last key wins"
        );
    }

    #[test]
    fn the_merge_ask_setting_is_the_scopes_then_the_machines_then_refuse() {
        let doc: Value = serde_json::json!({
            "machine": {"decision_merge_asks": "warn"},
            "scopes": {"a": {"decision_merge_asks": "allow"}, "b": {}}
        });
        assert_eq!(merge_asks_in(Some(&doc), "a"), "allow");
        assert_eq!(merge_asks_in(Some(&doc), "b"), "warn");
        assert_eq!(merge_asks_in(Some(&doc), "c"), "warn");
        assert_eq!(merge_asks_in(None, "a"), "refuse");
        assert_eq!(merge_asks_in(Some(&serde_json::json!({})), "a"), "refuse");
    }
}
