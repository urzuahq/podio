//! Gates: what a PR head waits on from outside the domain (a review bot's verdict, a named check),
//! declared per repo under `gates:` in its repo config. podio triggers and reads them; it never
//! judges the change itself.

use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use podio_state::{Actor, Collection, Reads, State};
use regex::Regex;
use serde_json::{json, Map, Value};

use super::clock;
use super::common::{die, domain_of, now, out, py_str, repr, text, Res};
use super::derive::todo_open;
use super::github::{config_label, gh, repo_config_text};
use crate::scope::Ctx;
use crate::settings;

const WAITING: &str = "waiting for click";
const PASSED: [&str; 3] = ["clean", "addressed", "skipped"];
const GATE_KEYS: [&str; 7] = [
    "trigger",
    "result",
    "when",
    "wait",
    "skippable",
    "timeout",
    "unavailable",
];
const TRIGGER_KEYS: [&str; 3] = ["mode", "comment", "as"];
const RESULT_KEYS: [&str; 3] = ["review_by", "check", "unavailable_text"];
const WHEN_KEYS: [&str; 2] = ["classes", "code_only"];
const DOC_DIRS: [&str; 2] = ["docs", "adr"];
const CHECK_PASS: [&str; 3] = ["SUCCESS", "NEUTRAL", "SKIPPED"];
const CHECK_FAIL: [&str; 7] = [
    "FAILURE",
    "ERROR",
    "TIMED_OUT",
    "CANCELLED",
    "ACTION_REQUIRED",
    "STARTUP_FAILURE",
    "STALE",
];
const THREADS_QUERY: &str = "query($owner: String!, $name: String!, $n: Int!, $endCursor: String) {
  repository(owner: $owner, name: $name) { pullRequest(number: $n) {
    reviewThreads(first: 100, after: $endCursor) { pageInfo { hasNextPage endCursor }
      nodes { isResolved comments(first: 1) { nodes { author { login } } } } } } } }";

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("pattern compiles")
}

static NAME: LazyLock<Regex> = LazyLock::new(|| re(r"^[a-z0-9][a-z0-9_-]{0,39}$"));
static SHA: LazyLock<Regex> = LazyLock::new(|| re(r"^[0-9a-f]{7,40}$"));
static PR_URL: LazyLock<Regex> =
    LazyLock::new(|| re(r"^https://github\.com/([^/]+/[^/]+)/pull/(\d+)"));
static DURATION: LazyLock<Regex> = LazyLock::new(|| re(r"^([1-9][0-9]*)([smh])$"));
static ALREADY_REVIEWED: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)does not re-review already reviewed commits"));
static TAG: LazyLock<Regex> = LazyLock::new(|| re(r"<[^>]+>"));
static SINGLE_REVIEW: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)to trigger a single review"));
static SKIPPED: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)review skipped\W*(.+)"));
static QUOTE_RUN: LazyLock<Regex> = LazyLock::new(|| re(r"[>\s]+"));
static SEAT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\breview seat\b"));
static RATE_LIMIT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)rate limit"));

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Verb {
    /// Trigger what's due, then report.
    Run,
    /// Report without triggering.
    Status,
    /// Skip a skippable gate (the person only).
    Skip,
}

impl Verb {
    fn word(self) -> &'static str {
        match self {
            Verb::Run => "run",
            Verb::Status => "status",
            Verb::Skip => "skip",
        }
    }
}

#[derive(clap::Args)]
pub(crate) struct Args {
    verb: Verb,
    /// <pr url>@<head sha>
    #[arg(value_name = "URL@SHA")]
    target: String,
    /// skip: the gate.
    name: Option<String>,
    /// skip: why it's skipped.
    #[arg(long)]
    why: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Auto,
    Card,
    None,
}

impl Mode {
    fn word(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Card => "card",
            Mode::None => "none",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unavailable {
    Proceed,
    Block,
}

/// The PRs a gate applies to.
#[derive(Clone, Debug)]
struct When {
    classes: Option<Vec<String>>,
    code_only: bool,
}

#[derive(Clone, Debug)]
struct Gate {
    name: String,
    mode: Mode,
    comment: Option<String>,
    review_by: Option<String>,
    check: Option<String>,
    unavailable_text: Vec<String>,
    when: When,
    wait: bool,
    skippable: bool,
    timeout: i64,
    unavailable: Unavailable,
    off: bool,
}

impl Gate {
    fn awaited(&self) -> &str {
        self.check
            .as_deref()
            .or(self.review_by.as_deref())
            .unwrap_or_default()
    }
}

fn py_repr(v: &Value) -> String {
    match v {
        Value::String(s) => repr(s),
        other => py_str(Some(other)),
    }
}

fn keys(at: &str, d: &Value, allowed: &[&str]) -> Result<(), String> {
    let Some(m) = d.as_object() else {
        return Err(format!("{at} must be a map"));
    };
    match m.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!(
            "{at}: unknown key {} (expected {})",
            repr(k),
            allowed.join(", ")
        )),
        None => Ok(()),
    }
}

fn non_empty(at: &str, v: Option<&Value>) -> Result<String, String> {
    match v.and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() => Ok(s.to_string()),
        _ => Err(format!("{at} must be a non-empty string")),
    }
}

fn flag(at: &str, v: Option<&Value>, default: bool) -> Result<bool, String> {
    match v {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("{at} must be true or false")),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    super::common::is_set(v)
}

/// `90s`, `30m`, `2h` in seconds.
fn parse_duration(v: &Value) -> Option<i64> {
    let c = DURATION.captures(v.as_str()?)?;
    let n: i64 = c[1].parse().ok()?;
    n.checked_mul(match &c[2] {
        "s" => 1,
        "m" => 60,
        _ => 3600,
    })
}

fn registered(name: &str, field: &str) -> Value {
    settings::default_value(&format!("gates.{name}.{field}"))
}

/// The gates of a parsed repo config, in the order it declares them; none when it has no `gates`.
fn parse_gates(doc: &Value) -> Result<Vec<Gate>, String> {
    let raw = match doc.get("gates") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(r) if doc.is_object() => r,
        Some(_) => return Ok(Vec::new()),
    };
    let Some(raw) = raw.as_object() else {
        return Err("gates must be a map of gate name to settings".into());
    };
    let mut gates = Vec::new();
    for (name, g) in raw {
        if !NAME.is_match(name) {
            return Err(format!(
                "gates: {} is not a gate name (lowercase letters, digits, - and _)",
                repr(name)
            ));
        }
        let w = format!("gates.{name}");
        keys(&w, g, &GATE_KEYS)?;
        for k in ["trigger", "result"] {
            if g.get(k).is_none() {
                return Err(format!("{w} needs {k}"));
            }
        }
        let t = &g["trigger"];
        keys(&format!("{w}.trigger"), t, &TRIGGER_KEYS)?;
        let mode = match t.get("mode").and_then(Value::as_str) {
            Some("auto") => Mode::Auto,
            Some("card") => Mode::Card,
            Some("none") => Mode::None,
            _ => return Err(format!("{w}.trigger.mode must be one of auto, card, none")),
        };
        let comment = if mode == Mode::None {
            if t.get("comment").is_some() {
                return Err(format!(
                    "{w}.trigger.comment: mode none posts nothing; drop the comment"
                ));
            }
            None
        } else {
            Some(non_empty(
                &format!("{w}.trigger.comment"),
                t.get("comment"),
            )?)
        };
        if let Some(by) = t.get("as").filter(|a| a.as_str() != Some("user")) {
            return Err(format!(
                "{w}.trigger.as: only user for now (central's machine's gh login), got {}",
                py_repr(by)
            ));
        }
        let r = &g["result"];
        keys(&format!("{w}.result"), r, &RESULT_KEYS)?;
        if r.get("review_by").is_some() == r.get("check").is_some() {
            return Err(format!(
                "{w}.result needs exactly one of review_by or check"
            ));
        }
        let review_by = r
            .get("review_by")
            .map(|v| non_empty(&format!("{w}.result.review_by"), Some(v)))
            .transpose()?;
        let check = r
            .get("check")
            .map(|v| non_empty(&format!("{w}.result.check"), Some(v)))
            .transpose()?;
        let texts = r.get("unavailable_text");
        if truthy(texts) && review_by.is_none() {
            return Err(format!(
                "{w}.result.unavailable_text works only with review_by"
            ));
        }
        let unavailable_text = match texts {
            None => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|x| non_empty(&format!("{w}.result.unavailable_text"), Some(x)))
                .collect::<Result<_, _>>()?,
            Some(_) => {
                return Err(format!(
                    "{w}.result.unavailable_text must be a list of strings"
                ))
            }
        };
        let empty = json!({});
        let when = g.get("when").filter(|v| truthy(Some(v))).unwrap_or(&empty);
        keys(&format!("{w}.when"), when, &WHEN_KEYS)?;
        let classes = match when.get("classes") {
            None | Some(Value::Null) => None,
            Some(Value::Array(items)) if !items.is_empty() => Some(
                items
                    .iter()
                    .map(|x| non_empty(&format!("{w}.when.classes"), Some(x)))
                    .collect::<Result<_, _>>()?,
            ),
            Some(_) => {
                return Err(format!(
                    "{w}.when.classes must be a non-empty list of class names"
                ))
            }
        };
        let timeout = g
            .get("timeout")
            .cloned()
            .unwrap_or_else(|| registered(name, "timeout"));
        let Some(timeout) = parse_duration(&timeout) else {
            return Err(format!("{w}.timeout must look like 90s, 30m or 2h"));
        };
        let unavailable = g
            .get("unavailable")
            .cloned()
            .unwrap_or_else(|| registered(name, "unavailable"));
        let unavailable = match unavailable.as_str() {
            Some("block") => Unavailable::Block,
            Some("proceed") => Unavailable::Proceed,
            _ => return Err(format!("{w}.unavailable must be proceed or block")),
        };
        let code_only = flag(&format!("{w}.when.code_only"), when.get("code_only"), false)?;
        let wait = flag(
            &format!("{w}.wait"),
            g.get("wait"),
            registered(name, "wait").as_bool().unwrap_or(true),
        )?;
        let skippable = flag(
            &format!("{w}.skippable"),
            g.get("skippable"),
            registered(name, "skippable").as_bool().unwrap_or(false),
        )?;
        gates.push(Gate {
            name: name.clone(),
            mode,
            comment,
            review_by,
            check,
            unavailable_text,
            when: When { classes, code_only },
            wait,
            skippable,
            timeout,
            unavailable,
            off: false,
        });
    }
    Ok(gates)
}

fn repo_gates(repo: &str) -> Result<Vec<Gate>, String> {
    let label = config_label();
    let Some(text) = repo_config_text(repo)? else {
        return Ok(Vec::new());
    };
    let doc: Value =
        yaml_serde::from_str(&text).map_err(|e| format!("{repo}'s {label} doesn't parse: {e}"))?;
    parse_gates(&doc).map_err(|e| format!("{repo}'s {label}: {e}"))
}

fn is_doc(path: &str) -> bool {
    let p = path.to_lowercase();
    p.ends_with(".md") || DOC_DIRS.contains(&p.split('/').next().unwrap_or_default())
}

fn docs_only(paths: &[String]) -> bool {
    !paths.is_empty() && paths.iter().all(|p| is_doc(p))
}

/// The rule that skips this gate for this PR, or None.
fn out_of_rule(g: &Gate, klass: Option<&str>, paths: Option<&[String]>) -> Option<String> {
    if g.off {
        return Some("turned off for this scope (gates_off)".into());
    }
    if let (Some(classes), Some(k)) = (&g.when.classes, klass) {
        if !matches!(k, "" | "unknown") && !classes.iter().any(|c| c == k) {
            return Some(format!("class {k}"));
        }
    }
    if g.when.code_only && paths.is_some_and(docs_only) {
        return Some("docs only".into());
    }
    None
}

fn same_login(a: Option<&str>, b: Option<&str>) -> bool {
    let norm = |s: Option<&str>| {
        let s = s.unwrap_or_default().to_lowercase();
        match s.strip_suffix("[bot]") {
            Some(rest) => rest.to_string(),
            None => s,
        }
    };
    let a = norm(a);
    !a.is_empty() && a == norm(b)
}

fn upper(v: &Value, key: &str) -> String {
    text(v, key).unwrap_or_default().to_uppercase()
}

/// The latest run of the named check, as the running engine's `check_states` picks it.
fn check_result(runs: &[Value], name: &str) -> Option<(String, Option<String>)> {
    let mut latest: Option<(String, &Value)> = None;
    for r in runs.iter().filter(|r| text(r, "name") == Some(name)) {
        let started = text(r, "started_at").unwrap_or_default();
        let when = if matches!(
            upper(r, "status").as_str(),
            "QUEUED" | "PENDING" | "WAITING" | "REQUESTED"
        ) || started.starts_with("0001")
        {
            "9999".to_string()
        } else {
            started.to_string()
        };
        if latest.as_ref().is_none_or(|(w, _)| when >= *w) {
            latest = Some((when, r));
        }
    }
    let (_, r) = latest?;
    let conclusion = upper(r, "conclusion");
    let c = if conclusion.is_empty() {
        upper(r, "status")
    } else {
        conclusion
    };
    Some(if CHECK_PASS.contains(&c.as_str()) {
        ("clean".into(), None)
    } else if CHECK_FAIL.contains(&c.as_str()) {
        (
            "findings".into(),
            Some(format!("{name}: {}", c.to_lowercase())),
        )
    } else {
        ("pending".into(), Some(format!("{name} is running")))
    })
}

/// Why a reviewer's reply says it skipped the review, or None.
fn skipped_reason(body: &str) -> Option<String> {
    let text = TAG.replace_all(body, " ");
    if SINGLE_REVIEW.is_match(&text) || ALREADY_REVIEWED.is_match(&text) {
        return None;
    }
    let rest = SKIPPED.captures(&text)?.get(1)?.as_str().to_string();
    let first = QUOTE_RUN.replace_all(&rest, " ").trim().to_string();
    if SEAT.is_match(&first) {
        return Some("no seat for the PR author".into());
    }
    if RATE_LIMIT.is_match(&first) {
        return Some("rate-limited".into());
    }
    let end = first
        .char_indices()
        .zip(first.chars().skip(1))
        .find(|((_, c), next)| matches!(c, '.' | '!' | '?') && next.is_whitespace())
        .map_or(first.len(), |((i, c), _)| i + c.len_utf8());
    Some(
        format!("review skipped: {}", &first[..end])
            .chars()
            .take(160)
            .collect(),
    )
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

#[derive(Default, Clone)]
struct Facts {
    reviews: Vec<Value>,
    threads: Vec<Value>,
    comments: Vec<Value>,
    runs: Vec<Value>,
}

type Verdict = (String, Option<String>);

fn verdict(state: &str, why: impl Into<Option<String>>) -> Verdict {
    (state.to_string(), why.into())
}

/// The state and why of one gate at `head`, from its stored entry `e` and what GitHub says.
fn derive(g: &Gate, e: &Map<String, Value>, head: &str, at: i64, f: &Facts) -> Verdict {
    let why = || e.get("why").and_then(Value::as_str).map(str::to_string);
    if e.get("state").and_then(Value::as_str) == Some("skipped") {
        return verdict("skipped", why());
    }
    let triggered = e
        .get("triggered_at")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    if triggered.is_none() {
        match g.mode {
            Mode::Card => {
                return verdict(
                    WAITING,
                    "the user clicks Request on the Merge card".to_string(),
                )
            }
            Mode::Auto => {
                return verdict("pending", "not triggered yet: podio gate run".to_string())
            }
            Mode::None => {}
        }
    }
    let since = triggered.and_then(clock::parse).unwrap_or(at);
    let after = |c: &Value| {
        text(c, "created_at")
            .and_then(clock::parse)
            .is_some_and(|t| t > since)
    };
    if let Some(check) = &g.check {
        if let Some(got) = check_result(&f.runs, check) {
            return got;
        }
    } else {
        let by = g.review_by.as_deref();
        let mine: Vec<&Value> = f
            .threads
            .iter()
            .filter(|t| same_login(text(t, "author"), by))
            .collect();
        let unresolved = mine.iter().filter(|t| !truthy(t.get("resolved"))).count();
        let again = f.comments.iter().any(|c| {
            same_login(text(c, "login"), by)
                && after(c)
                && ALREADY_REVIEWED.is_match(text(c, "body").unwrap_or_default())
        });
        let at_head: Vec<&Value> = f
            .reviews
            .iter()
            .filter(|r| {
                same_login(text(r, "login"), by) && (text(r, "commit_id") == Some(head) || again)
            })
            .collect();
        if let Some(last) = at_head.last() {
            let threads = format!("{unresolved} unresolved thread{}", plural(unresolved));
            if text(last, "state") == Some("CHANGES_REQUESTED") {
                let tail = if unresolved > 0 {
                    format!(", {threads}")
                } else {
                    String::new()
                };
                return verdict("findings", format!("changes requested{tail}"));
            }
            if unresolved > 0 {
                return verdict("findings", threads);
            }
            if mine.is_empty() {
                return verdict("clean", None);
            }
            return verdict(
                "addressed",
                format!("{} thread{}, all resolved", mine.len(), plural(mine.len())),
            );
        }
        for c in &f.comments {
            if !same_login(text(c, "login"), by) || !after(c) {
                continue;
            }
            let body = text(c, "body").unwrap_or_default();
            let lower = body.to_lowercase();
            if let Some(hit) = g
                .unavailable_text
                .iter()
                .find(|x| lower.contains(&x.to_lowercase()))
            {
                let why = if hit.to_lowercase().contains("rate limit") {
                    "rate-limited".to_string()
                } else {
                    hit.clone()
                };
                return verdict("unavailable", why);
            }
            if let Some(why) = skipped_reason(body) {
                return verdict("unavailable", why);
            }
        }
    }
    if at - since > g.timeout {
        return verdict("unavailable", "timed out".to_string());
    }
    verdict(
        "pending",
        format!(
            "waiting for {} at {}",
            g.awaited(),
            head.get(..7).unwrap_or(head)
        ),
    )
}

fn blocks(g: &Gate, state: &str) -> bool {
    g.wait
        && (matches!(state, "pending" | WAITING | "findings")
            || (state == "unavailable" && g.unavailable == Unavailable::Block))
}

/// `urllib.parse.quote` with its default safe `/`.
fn quote(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn gh_lines(args: &[&str]) -> Result<Vec<Value>, String> {
    let (ok, so, se) = gh(args);
    if !ok {
        return Err(format!(
            "GitHub: {}",
            if se.is_empty() { "no answer" } else { &se }
        ));
    }
    so.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| format!("GitHub: unreadable answer ({e})")))
        .collect()
}

fn read_github(
    repo: &str,
    number: u64,
    head: &str,
    g: &Gate,
    since: &str,
) -> Result<Facts, String> {
    if let Some(check) = &g.check {
        let path = format!(
            "repos/{repo}/commits/{head}/check-runs?check_name={}&per_page=100",
            quote(check)
        );
        let runs = gh_lines(&[
            "api",
            &path,
            "--jq",
            ".check_runs[] | {name, status, conclusion, started_at}",
        ])?;
        return Ok(Facts {
            runs,
            ..Facts::default()
        });
    }
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    let since_q = if since.is_empty() {
        String::new()
    } else {
        format!("&since={}", quote(since))
    };
    let reviews = gh_lines(&[
        "api",
        "--paginate",
        &format!("repos/{repo}/pulls/{number}/reviews?per_page=100"),
        "--jq",
        ".[] | {login: .user.login, commit_id, state}",
    ])?;
    let threads = gh_lines(&[
        "api",
        "graphql",
        "--paginate",
        "-f",
        &format!("query={THREADS_QUERY}"),
        "-F",
        &format!("owner={owner}"),
        "-F",
        &format!("name={name}"),
        "-F",
        &format!("n={number}"),
        "--jq",
        ".data.repository.pullRequest.reviewThreads.nodes[] | {resolved: .isResolved, author: .comments.nodes[0].author.login}",
    ])?;
    let comments = gh_lines(&[
        "api",
        "--paginate",
        &format!("repos/{repo}/issues/{number}/comments?per_page=100{since_q}"),
        "--jq",
        ".[] | {login: .user.login, created_at, body}",
    ])?;
    Ok(Facts {
        reviews,
        threads,
        comments,
        runs: Vec::new(),
    })
}

fn changed_paths(repo: &str, number: u64) -> Result<Vec<String>, String> {
    let (ok, so, se) = gh(&[
        "api",
        "--paginate",
        &format!("repos/{repo}/pulls/{number}/files?per_page=100"),
        "--jq",
        ".[].filename",
    ]);
    if !ok {
        return Err(format!("can't list the PR's files: {se}"));
    }
    Ok(so
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

fn gh_login() -> Option<String> {
    static ME: OnceLock<Option<String>> = OnceLock::new();
    ME.get_or_init(|| {
        let (ok, so, _) = gh(&["api", "user", "--jq", ".login"]);
        ok.then(|| so.trim().to_lowercase())
    })
    .clone()
}

fn repo_of(url: &str) -> Res<(String, u64)> {
    match PR_URL.captures(url) {
        Some(m) => Ok((m[1].to_string(), m[2].parse().unwrap_or(0))),
        None => die(format!("not a GitHub PR URL: {url}")),
    }
}

struct Pr {
    url: String,
    repo: String,
    number: u64,
    head: String,
}

/// The PR at `sha` and the gates its repo declares; no gates means nothing more was read.
fn prepare(url: &str, sha: &str, need_open: bool) -> Result<(Pr, Vec<Gate>), String> {
    let (repo, number) = PR_URL
        .captures(url)
        .map(|m| (m[1].to_string(), m[2].parse().unwrap_or(0)))
        .unwrap_or_default();
    let gates = repo_gates(&repo)?;
    let mut pr = Pr {
        url: url.to_string(),
        repo,
        number,
        head: sha.to_string(),
    };
    if gates.is_empty() {
        return Ok((pr, gates));
    }
    let (ok, so, se) = gh(&["pr", "view", url, "--json", "state,headRefOid"]);
    let view = ok
        .then(|| serde_json::from_str::<Value>(&so).ok())
        .flatten()
        .filter(|v| truthy(Some(v)));
    let Some(view) = view else {
        return Err(format!(
            "gh pr view failed: {}",
            if se.is_empty() {
                "no JSON from gh"
            } else {
                &se
            }
        ));
    };
    let head = text(&view, "headRefOid").unwrap_or_default().to_string();
    if sha.is_empty() || !head.starts_with(sha) {
        return Err(format!(
            "head moved: the PR is at {}, not {}",
            head.get(..7).unwrap_or(&head),
            sha.get(..7).unwrap_or(sha)
        ));
    }
    if need_open && text(&view, "state") != Some("OPEN") {
        return Err(format!(
            "the PR is {}, not open",
            py_str(view.get("state")).to_lowercase()
        ));
    }
    pr.head = head;
    Ok((pr, gates))
}

/// The PR's row, recorded unclassified first when an open Merge card names it, as `podio ready`
/// would have: a card filed before `todo add --merge` recorded its PR has no row.
fn pr_index(st: &mut State, url: &str, actor: &Actor) -> Result<usize, String> {
    let find = |st: &State| {
        st.list(Collection::Prs)
            .iter()
            .position(|p| text(p, "url") == Some(url))
    };
    let unrecorded = || format!("{url} isn't recorded; run `podio pr add {url} --garita -` first");
    if find(st).is_none() {
        let card = st
            .list(Collection::Todos)
            .iter()
            .find(|t| todo_open(t) && t.get("merge").and_then(|m| text(m, "url")) == Some(url))
            .ok_or_else(unrecorded)?;
        let dom = text(card, "domain")
            .filter(|d| !d.is_empty())
            .map(str::to_string);
        super::pr::record_unclassified(st, url, dom.as_deref());
    }
    let i = find(st).ok_or_else(unrecorded)?;
    let rec = &st.list(Collection::Prs)[i];
    if let Some(dom) = domain_of(actor) {
        match rec.get("domain") {
            None | Some(Value::Null) => {}
            Some(Value::String(d)) if d == dom => {}
            Some(other) => return Err(format!("{url} belongs to {}", py_str(Some(other)))),
        }
    }
    Ok(i)
}

/// The PR's class at `head`; None when its verdict is for another head, or is only a domain's word.
/// For the page, also when the verdict isn't its own.
fn class_of(actor: &Actor, rec: &Value, head: &str) -> Option<String> {
    let page = matches!(actor, Actor::Kit(k) if k == "page");
    if !(super::verdict::counts(rec, head) && (!page || super::verdict::by_page(rec, head))) {
        return None;
    }
    ["user_class", "class"]
        .iter()
        .map(|k| rec.get(*k))
        .find(|v| truthy(*v))
        .flatten()
        .map(|v| py_str(Some(v)))
}

fn entries_at<'a>(rec: &'a Value, head: &str) -> Vec<(&'a String, &'a Map<String, Value>)> {
    rec.get("gates")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(n, e)| Some((n, e.as_object()?)))
        .filter(|(_, e)| text_of(e, "head") == Some(head))
        .collect()
}

fn text_of<'a>(e: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    e.get(key).and_then(Value::as_str)
}

fn scope_off(gates: &mut [Gate], scope: &str) {
    let doc = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join(".config/podio/security.json"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let off = gates_off(doc.as_ref(), scope);
    for g in gates {
        g.off = off.contains(&g.name);
    }
}

/// The scope's `gates_off` from the security file, else the machine's, else none.
fn gates_off(doc: Option<&Value>, scope: &str) -> Vec<String> {
    let section = |s: Option<&Value>| s.and_then(|s| s.get("gates_off")).cloned();
    let scoped = doc
        .and_then(|d| d.get("scopes"))
        .and_then(|s| s.get(scope))
        .filter(|s| s.is_object());
    let v = match scoped.filter(|s| s.get("gates_off").is_some()) {
        Some(s) => section(Some(s)),
        None => section(doc.and_then(|d| d.get("machine"))),
    };
    v.and_then(|v| v.as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

type Event = (&'static str, Value);
type Fetch<'a> = dyn FnMut(&Gate, &str) -> Option<Result<Facts, String>> + 'a;

struct Report {
    gates: Map<String, Value>,
    blocking: Vec<String>,
}

enum Outcome {
    Done(Report, Vec<Event>),
    /// `fetch` had no answer for a question this pass asked.
    Unasked,
    Refused(String),
}

/// What one refresh works from, read before the store is written.
struct Pass<'a> {
    pr: &'a Pr,
    gates: &'a [Gate],
    paths: Option<&'a [String]>,
    posted: &'a [(String, (String, Option<String>))],
    stamp: &'a str,
    at: i64,
}

/// Refresh every gate's state at the head on the PR record in `st`. `fetch` answers GitHub's facts
/// for a gate triggered at the given time.
fn compute(st: &mut State, actor: &Actor, p: &Pass<'_>, fetch: &mut Fetch<'_>) -> Outcome {
    let pr = p.pr;
    let i = match pr_index(st, &pr.url, actor) {
        Ok(i) => i,
        Err(e) => return Outcome::Refused(e),
    };
    let rec = &st.list(Collection::Prs)[i];
    let klass = class_of(actor, rec, &pr.head);
    let old: HashMap<String, Map<String, Value>> = entries_at(rec, &pr.head)
        .into_iter()
        .map(|(n, e)| (n.clone(), e.clone()))
        .collect();
    let mut entries = Map::new();
    let mut events = Vec::new();
    let mut report = Report {
        gates: Map::new(),
        blocking: Vec::new(),
    };
    for g in p.gates {
        let mut e = old.get(&g.name).cloned().unwrap_or_else(|| {
            let mut m = Map::new();
            m.insert("head".into(), pr.head.clone().into());
            for k in ["state", "why", "triggered_at", "by"] {
                m.insert(k.into(), Value::Null);
            }
            m
        });
        let rule = out_of_rule(g, klass.as_deref(), p.paths);
        if text_of(&e, "state") == Some("skipped")
            && text_of(&e, "why")
                .unwrap_or_default()
                .starts_with("by rule")
            && rule.is_none()
        {
            e.insert("state".into(), Value::Null);
            e.insert("why".into(), Value::Null);
        }
        let (state, why) = if let Some(rule) = rule {
            verdict("skipped", format!("by rule {rule}"))
        } else {
            if let Some((_, (when, by))) = p.posted.iter().find(|(n, _)| *n == g.name) {
                e.insert("triggered_at".into(), when.clone().into());
                e.insert("by".into(), by.clone().map_or(Value::Null, Value::String));
                events.push((
                    "gate.triggered",
                    json!({"gate": g.name, "head": pr.head, "by": e.get("by")}),
                ));
            }
            let triggered = |e: &Map<String, Value>| truthy(e.get("triggered_at"));
            if g.mode == Mode::None && !triggered(&e) {
                e.insert("triggered_at".into(), p.stamp.into());
            }
            let mut got = derive(g, &e, &pr.head, p.at, &Facts::default());
            if got.0 != "skipped" && triggered(&e) {
                let since = py_str(e.get("triggered_at"));
                got = match fetch(g, &since) {
                    None => return Outcome::Unasked,
                    Some(Ok(facts)) => derive(g, &e, &pr.head, p.at, &facts),
                    Some(Err(err)) => match text_of(&e, "state") {
                        Some(s) if !s.is_empty() => {
                            (s.to_string(), text_of(&e, "why").map(str::to_string))
                        }
                        _ => verdict("pending", format!("can't read GitHub: {err}")),
                    },
                };
            }
            got
        };
        let before = e.get("state").cloned().unwrap_or(Value::Null);
        if before.as_str() != Some(state.as_str()) {
            events.push((
                "gate.state",
                json!({"gate": g.name, "head": pr.head, "from": before, "to": state, "why": why}),
            ));
        }
        e.insert("state".into(), state.clone().into());
        e.insert("why".into(), why.clone().map_or(Value::Null, Value::String));
        entries.insert(g.name.clone(), Value::Object(e));
        let blocking = blocks(g, &state);
        if blocking {
            report.blocking.push(g.name.clone());
        }
        report.gates.insert(
            g.name.clone(),
            json!({"state": state, "why": why, "mode": g.mode.word(), "wait": g.wait,
                   "skippable": g.skippable, "blocks": blocking}),
        );
    }
    if let Some(rec) = st
        .list_mut(Collection::Prs)
        .get_mut(i)
        .and_then(Value::as_object_mut)
    {
        rec.insert("gates".into(), Value::Object(entries));
    }
    Outcome::Done(report, events)
}

/// Trigger (when asked) and refresh the gates of a PR at `sha`. GitHub is read before the write
/// transaction opens, by a first pass over a copy of the records.
fn evaluate(
    ctx: &Ctx,
    actor: &Actor,
    url: &str,
    sha: &str,
    trigger: bool,
) -> Res<Result<Report, String>> {
    let (pr, mut gates) = match prepare(url, sha, trigger) {
        Ok(p) => p,
        Err(e) => return Ok(Err(e)),
    };
    if gates.is_empty() {
        return Ok(Ok(Report {
            gates: Map::new(),
            blocking: Vec::new(),
        }));
    }
    scope_off(&mut gates, ctx.scope().unwrap_or_default());
    let mut store = ctx.open().or_else(die)?;
    let mut st = store.read()?;
    let rec = match pr_index(&mut st, url, actor) {
        Ok(i) => st.list(Collection::Prs)[i].clone(),
        Err(e) => return Ok(Err(e)),
    };
    let klass = class_of(actor, &rec, &pr.head);
    let paths = if gates.iter().any(|g| g.when.code_only) {
        match changed_paths(&pr.repo, pr.number) {
            Ok(p) => Some(p),
            Err(e) => return Ok(Err(e)),
        }
    } else {
        None
    };
    let mut posted: Vec<(String, (String, Option<String>))> = Vec::new();
    if trigger {
        let old = entries_at(&rec, &pr.head);
        let mut sent: Vec<(String, (String, Option<String>))> = Vec::new();
        let remember = |sent: &mut Vec<(String, (String, Option<String>))>, c: String, s| match sent
            .iter_mut()
            .find(|(k, _)| *k == c)
        {
            Some(slot) => slot.1 = s,
            None => sent.push((c, s)),
        };
        for (n, e) in &old {
            let comment = gates
                .iter()
                .find(|g| &g.name == *n)
                .and_then(|g| g.comment.clone());
            if let (Some(c), true) = (comment, truthy(e.get("triggered_at"))) {
                let by = e.get("by").and_then(Value::as_str).map(str::to_string);
                remember(&mut sent, c, (py_str(e.get("triggered_at")), by));
            }
        }
        for g in &gates {
            let e = old.iter().find(|(n, _)| **n == g.name).map(|(_, e)| *e);
            let field = |k: &str| e.and_then(|e| e.get(k));
            if g.mode != Mode::Auto
                || truthy(field("triggered_at"))
                || (field("state").and_then(Value::as_str) == Some("skipped")
                    && !field("why")
                        .and_then(Value::as_str)
                        .is_some_and(|w| w.starts_with("by rule")))
                || out_of_rule(g, klass.as_deref(), paths.as_deref()).is_some()
            {
                continue;
            }
            let comment = g.comment.clone().unwrap_or_default();
            if let Some((_, s)) = sent.iter().find(|(c, _)| *c == comment) {
                posted.push((g.name.clone(), s.clone()));
                continue;
            }
            let Some(me) = gh_login() else {
                return Ok(Err("can't tell which GitHub user gh runs as; trigger as: user needs the user's gh login".into()));
            };
            let (ok, _, se) = gh(&["pr", "comment", url, "--body", &comment]);
            if !ok {
                return Ok(Err(format!("posting {}'s trigger failed: {se}", g.name)));
            }
            let s = (now(), Some(me));
            remember(&mut sent, comment, s.clone());
            posted.push((g.name.clone(), s));
        }
    }
    let stamp = now();
    let pass = Pass {
        pr: &pr,
        gates: &gates,
        paths: paths.as_deref(),
        posted: &posted,
        stamp: &stamp,
        at: clock::now_secs(),
    };
    let mut cache: HashMap<(String, String), Result<Facts, String>> = HashMap::new();
    let mut fill = |g: &Gate, since: &str| {
        let got = cache
            .entry((g.name.clone(), since.to_string()))
            .or_insert_with(|| read_github(&pr.repo, pr.number, &pr.head, g, since));
        Some(got.clone())
    };
    let _ = compute(&mut st, actor, &pass, &mut fill);
    let outcome = store.edit(actor, |st| {
        let mut known =
            |g: &Gate, since: &str| cache.get(&(g.name.clone(), since.to_string())).cloned();
        Ok(compute(st, actor, &pass, &mut known))
    })?;
    let (report, events) = match outcome {
        Outcome::Done(r, e) => (r, e),
        Outcome::Refused(e) => return Ok(Err(e)),
        Outcome::Unasked => {
            return die("the PR's gates changed while GitHub was being read; run the command again")
        }
    };
    for (kind, payload) in events {
        match store.append_event(actor, kind, Some(url), &payload) {
            // The PR went to another domain meanwhile; the gates it read are still worth reporting.
            Err(e @ podio_state::Error::Denied { .. }) => eprintln!("podio: {e}"),
            other => {
                other?;
            }
        }
    }
    Ok(Ok(report))
}

/// Marks a skippable gate skipped at the head, while `still` holds in the state it writes.
#[expect(
    clippy::too_many_arguments,
    reason = "the gate, who skips it and why, and the check the write makes"
)]
fn skip(
    ctx: &Ctx,
    actor: &Actor,
    url: &str,
    sha: &str,
    name: &str,
    login: &str,
    why: &str,
    still: Still<'_>,
) -> Res<Result<Value, String>> {
    let (pr, gates) = match prepare(url, sha, false) {
        Ok(p) => p,
        Err(e) => return Ok(Err(e)),
    };
    let Some(g) = gates.iter().find(|g| g.name == name) else {
        return Ok(Err(format!("{} has no gate {}", pr.repo, repr(name))));
    };
    if !g.skippable {
        return Ok(Err(format!(
            "{name} isn't skippable in {}'s {}",
            pr.repo,
            config_label()
        )));
    }
    let mut store = ctx.open().or_else(die)?;
    let head = pr.head;
    let refused = store.edit_reading(actor, |st, reads| {
        if let Err(e) = still(st, reads) {
            return Ok(Some(e));
        }
        let i = match pr_index(st, url, actor) {
            Ok(i) => i,
            Err(e) => return Ok(Some(e)),
        };
        let rec = &mut st.list_mut(Collection::Prs)[i];
        let e = rec
            .get("gates")
            .and_then(|g| g.get(name))
            .cloned()
            .unwrap_or_else(|| json!({}));
        let same_head = text(&e, "head") == Some(head.as_str());
        if let Some(state) = text(&e, "state").filter(|s| same_head && PASSED.contains(s)) {
            return Ok(Some(format!(
                "{name} is already {state} at {}",
                head.get(..7).unwrap_or(&head)
            )));
        }
        let entry = json!({"head": head, "state": "skipped", "why": format!("by {login}"), "reason": why,
                           "triggered_at": if same_head { e.get("triggered_at").cloned().unwrap_or(Value::Null) } else { Value::Null },
                           "by": login});
        let o = super::common::obj(rec);
        if !o.get("gates").is_some_and(Value::is_object) {
            o.insert("gates".into(), json!({}));
        }
        if let Some(g) = o.get_mut("gates").and_then(Value::as_object_mut) {
            g.insert(name.to_string(), entry);
        }
        Ok(None)
    })?;
    if let Some(e) = refused {
        return Ok(Err(e));
    }
    store.append_event(
        actor,
        "gate.skipped",
        Some(url),
        &json!({"gate": name, "head": head, "by": login, "why": why}),
    )?;
    Ok(Ok(
        json!({"gate": name, "head": head, "state": "skipped", "why": format!("by {login}")}),
    ))
}

fn message(e: &podio_state::Error) -> String {
    match e {
        podio_state::Error::Invalid { field, message } if field.is_empty() => message.clone(),
        other => other.to_string(),
    }
}

/// A PR head's gates as the page shows them: each gate's state, and the ones that block.
pub(crate) struct Gates {
    pub gates: Map<String, Value>,
    pub blocking: Vec<String>,
}

/// Refreshes a PR's gates at `sha` without triggering any; none when its repo declares none.
pub(crate) fn refresh(ctx: &Ctx, actor: &Actor, url: &str, sha: &str) -> Result<Gates, String> {
    match evaluate(ctx, actor, url, sha, false) {
        Ok(Ok(r)) => Ok(Gates {
            gates: r.gates,
            blocking: r.blocking,
        }),
        Ok(Err(e)) => Err(e),
        Err(e) => Err(message(&e)),
    }
}

/// What each blocking gate waits on, in words for the person or the domain.
pub(crate) fn next_steps(g: &Gates) -> Vec<String> {
    g.blocking
        .iter()
        .map(|name| {
            let e = &g.gates[name];
            let state = py_str(e.get("state"));
            let step = if state == "findings" {
                "fix or answer each finding and resolve the threads, then `podio gate status`"
                    .to_string()
            } else if state == WAITING {
                format!("the user must click Request {name} on the card")
            } else {
                format!(
                    "wait, then `podio gate status`{}",
                    if e["skippable"] == true {
                        ", or the user skips it on the card"
                    } else {
                        ""
                    }
                )
            };
            let why = text(e, "why")
                .filter(|w| !w.is_empty())
                .map(|w| format!(" ({w})"))
                .unwrap_or_default();
            format!("{name}: {state}{why}; {step}")
        })
        .collect()
}

/// Whether `name` is a gate name a repo config may declare.
pub(crate) fn valid_name(name: &str) -> bool {
    NAME.is_match(name)
}

/// Whether the card a click acts on is still the one the page showed, judged on a state and the
/// events beside it; its error is why the click is refused.
pub(crate) type Still<'a> = &'a dyn Fn(&State, Reads<'_>) -> Result<(), String>;

/// The card's Skip button: marks a skippable gate skipped at the head, by `login`.
pub(crate) fn skip_from_page(
    ctx: &Ctx,
    actor: &Actor,
    url: &str,
    sha: &str,
    name: &str,
    login: &str,
    still: Still<'_>,
) -> (u16, Value) {
    let (pr, gates) = match prepare(url, sha, false) {
        Ok(p) => p,
        Err(e) => return (409, json!({"error": e})),
    };
    match gates.iter().find(|g| g.name == name) {
        None => {
            return (
                404,
                json!({"error": format!("{} has no gate {}", pr.repo, repr(name))}),
            )
        }
        Some(g) if !g.skippable => {
            return (
                403,
                json!({"error": format!("{name} isn't skippable in {}'s {}", pr.repo, config_label())}),
            )
        }
        Some(_) => {}
    }
    let why = "skipped from the page";
    match skip(ctx, actor, url, sha, name, login, why, still) {
        Ok(Ok(body)) => (200, body),
        Ok(Err(e)) => (409, json!({"error": e})),
        Err(e) => (409, json!({"error": message(&e)})),
    }
}

/// The card's Request button: posts a card-mode gate's trigger as central's gh login, which must
/// be `gh_user`.
pub(crate) fn request(
    ctx: &Ctx,
    actor: &Actor,
    url: &str,
    sha: &str,
    name: &str,
    gh_user: Option<&str>,
    still: Still<'_>,
) -> (u16, Value) {
    let (pr, gates) = match prepare(url, sha, true) {
        Ok(p) => p,
        Err(e) => return (409, json!({"error": e})),
    };
    let Some(g) = gates.iter().find(|g| g.name == name) else {
        return (
            404,
            json!({"error": format!("{} has no gate {}", pr.repo, repr(name))}),
        );
    };
    if g.mode != Mode::Card {
        return (
            400,
            json!({"error": format!("{name} isn't triggered from the card (mode {})", g.mode.word())}),
        );
    }
    let me = gh_login();
    let mine = me
        .as_deref()
        .zip(gh_user)
        .is_some_and(|(m, u)| u.to_lowercase() == m);
    if !mine {
        return (
            403,
            json!({"error": format!(
                "Request posts the comment with central's gh login ({}), so only {} may click it; you are {}",
                me.as_deref().unwrap_or("unknown"),
                me.as_deref().unwrap_or("that account"),
                gh_user.unwrap_or("not mapped to a GitHub login")
            )}),
        );
    }
    let gh_user = gh_user.unwrap_or_default();
    let head = pr.head;
    let short = head.get(..7).unwrap_or(&head).to_string();
    let mut store = match ctx.open() {
        Ok(s) => s,
        Err(e) => return (500, json!({"error": e})),
    };
    let at = now();
    let why = format!("requested by {gh_user}");
    let writer = actor;
    // Noted before it is posted, in the write that checks it wasn't yet: neither a second tap nor a
    // note that fails can post it twice.
    let noted = store.edit_reading(writer, |st, reads| {
        if let Err(e) = still(st, reads) {
            return Ok(Err(e));
        }
        let i = match pr_index(st, url, writer) {
            Ok(i) => i,
            Err(e) => return Ok(Err(e)),
        };
        let o = super::common::obj(&mut st.list_mut(Collection::Prs)[i]);
        let old = o.get("gates").and_then(|g| g.get(name)).cloned();
        let was = |k| old.as_ref().and_then(|g| text(g, k));
        let passed = was("state").is_some_and(|s| PASSED.contains(&s));
        if was("head") == Some(head.as_str()) && (was("triggered_at").is_some() || passed) {
            return Ok(Err(format!(
                "{name} was already requested or passed at {short}"
            )));
        }
        if !o.get("gates").is_some_and(Value::is_object) {
            o.insert("gates".into(), json!({}));
        }
        if let Some(gs) = o.get_mut("gates").and_then(Value::as_object_mut) {
            gs.insert(
                name.to_string(),
                json!({"head": head, "state": "pending", "why": why, "triggered_at": at, "by": gh_user}),
            );
        }
        Ok(Ok(old))
    });
    let old = match noted {
        Ok(Ok(old)) => old,
        Ok(Err(e)) => return (409, json!({"error": e})),
        Err(e) => {
            return (
                500,
                json!({"error": format!("nothing was posted: podio couldn't note it: {}", message(&e))}),
            )
        }
    };
    let comment = g.comment.clone().unwrap_or_default();
    let (ok, _, se) = gh(&["pr", "comment", url, "--body", &comment]);
    if !ok {
        let put_back = store.edit(writer, |st| {
            let i = pr_index(st, url, writer).map_err(|e| super::common::invalid(&e))?;
            let o = super::common::obj(&mut st.list_mut(Collection::Prs)[i]);
            if let Some(gs) = o.get_mut("gates").and_then(Value::as_object_mut) {
                if gs.get(name).and_then(|g| text(g, "triggered_at")) == Some(at.as_str()) {
                    match old {
                        Some(was) => gs.insert(name.to_string(), was),
                        None => gs.shift_remove(name),
                    };
                }
            }
            Ok(())
        });
        let mut error = format!("posting the trigger failed: {se}");
        if let Err(e) = put_back {
            error = format!(
                "{error}; {name} still shows as requested, since podio couldn't take that back: {}",
                message(&e)
            );
        }
        return (502, json!({"error": error}));
    }
    let from = old.as_ref().and_then(|g| g.get("state"));
    let _ = store.append_event(
        writer,
        "gate.triggered",
        Some(url),
        &json!({"gate": name, "head": head, "by": gh_user}),
    );
    let _ = store.append_event(
        writer,
        "gate.state",
        Some(url),
        &json!({"gate": name, "head": head, "from": from, "to": "pending", "why": why}),
    );
    (200, json!({"gate": name, "head": head, "state": "pending"}))
}

fn parse_target(v: &str) -> Res<(String, String)> {
    let (url, sha) = v.rsplit_once('@').unwrap_or(("", v));
    if url.is_empty() || !SHA.is_match(sha) {
        return die("gate needs <pr url>@<head sha>");
    }
    repo_of(url)?;
    Ok((url.to_string(), sha.to_string()))
}

pub(super) fn run(a: Args, ctx: &Ctx) -> Res {
    let actor = super::actor(ctx)?;
    if ctx.scope().is_err() {
        return die("no scope: pass --scope or set PODIO_SCOPE");
    }
    let (url, sha) = parse_target(&a.target)?;
    if a.verb == Verb::Skip {
        let Actor::User(login) = &actor else {
            return die("gate skip: only the user skips a gate, from the Merge card");
        };
        let (Some(name), Some(why)) = (
            a.name.as_deref().filter(|n| !n.is_empty()),
            a.why.as_deref().filter(|w| !w.is_empty()),
        ) else {
            return die("gate skip needs the gate's name and --why");
        };
        return match skip(ctx, &actor, &url, &sha, name, login, why, &|_, _| Ok(()))? {
            Ok(body) => {
                out(&body);
                Ok(())
            }
            Err(e) => die(format!("gate skip: {e}")),
        };
    }
    match evaluate(ctx, &actor, &url, &sha, a.verb == Verb::Run)? {
        Ok(report) => {
            let gates: Map<String, Value> = report
                .gates
                .iter()
                .map(|(n, g)| (n.clone(), json!({"state": g["state"], "why": g["why"]})))
                .collect();
            let mut body = json!({"gates": gates, "blocking": report.blocking});
            if let Some(review) = super::pr::latest_review(&ctx.open().or_else(die)?, &url)? {
                body["review"] = review;
            }
            out(&body);
            Ok(())
        }
        Err(e) => die(format!("gate {}: {e}", a.verb.word())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(yaml: &str) -> Result<Vec<Gate>, String> {
        parse_gates(&yaml_serde::from_str::<Value>(yaml).expect("yaml"))
    }

    fn review_gate() -> Gate {
        gate("gates:\n  cr:\n    trigger: {mode: auto, comment: go}\n    result: {review_by: \"bot[bot]\", unavailable_text: [\"Rate limit exceeded\"]}\n")
            .expect("valid")
            .remove(0)
    }

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    fn triggered(at: &str) -> Map<String, Value> {
        json!({"head": HEAD, "state": "pending", "triggered_at": at})
            .as_object()
            .cloned()
            .expect("object")
    }

    #[test]
    fn the_repo_example_parses_in_order() {
        let gates = gate(include_str!("../../../../.podio/config.yml")).expect("valid");
        let names: Vec<&str> = gates.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["coderabbit-strict", "coderabbit"]);
        assert_eq!(gates[0].unavailable, Unavailable::Block);
        assert_eq!(gates[1].unavailable, Unavailable::Proceed);
        assert!(gates[1].when.code_only);
        assert_eq!(gates[1].timeout, 1800);
        assert!(gates[1].wait && !gates[1].skippable);
    }

    #[test]
    fn bad_configs_say_what_is_wrong() {
        let cases = [
            ("gates: [1]", "gates must be a map of gate name to settings"),
            ("gates: {Bad: {}}", "gates: 'Bad' is not a gate name (lowercase letters, digits, - and _)"),
            ("gates: {a: {result: {check: c}}}", "gates.a needs trigger"),
            ("gates: {a: {trigger: {mode: x}, result: {check: c}}}", "gates.a.trigger.mode must be one of auto, card, none"),
            ("gates: {a: {trigger: {mode: none, comment: x}, result: {check: c}}}", "gates.a.trigger.comment: mode none posts nothing; drop the comment"),
            ("gates: {a: {trigger: {mode: auto, comment: x, as: app}, result: {check: c}}}", "gates.a.trigger.as: only user for now (central's machine's gh login), got 'app'"),
            ("gates: {a: {trigger: {mode: none}, result: {check: c, review_by: b}}}", "gates.a.result needs exactly one of review_by or check"),
            ("gates: {a: {trigger: {mode: none}, result: {check: c, unavailable_text: [x]}}}", "gates.a.result.unavailable_text works only with review_by"),
            ("gates: {a: {trigger: {mode: none}, result: {check: c}, when: {classes: []}}}", "gates.a.when.classes must be a non-empty list of class names"),
            ("gates: {a: {trigger: {mode: none}, result: {check: c}, timeout: 90}}", "gates.a.timeout must look like 90s, 30m or 2h"),
            ("gates: {a: {trigger: {mode: none}, result: {check: c}, unavailable: maybe}}", "gates.a.unavailable must be proceed or block"),
            ("gates: {a: {trigger: {mode: none}, result: {check: c}, wait: 1}}", "gates.a.wait must be true or false"),
            ("gates: {a: {trigger: {mode: none}, result: {check: c}, extra: 1}}", "gates.a: unknown key 'extra' (expected trigger, result, when, wait, skippable, timeout, unavailable)"),
        ];
        for (yaml, want) in cases {
            assert_eq!(gate(yaml).err().as_deref(), Some(want), "{yaml}");
        }
        assert!(gate("page: {merge: true}").expect("no gates").is_empty());
    }

    #[test]
    fn rules_skip_by_class_docs_and_scope() {
        let mut g = gate("gates: {a: {trigger: {mode: none}, result: {check: c}, when: {classes: [protected], code_only: true}}}")
            .expect("valid")
            .remove(0);
        assert_eq!(
            out_of_rule(&g, Some("standard"), None).as_deref(),
            Some("class standard")
        );
        assert_eq!(out_of_rule(&g, Some("unknown"), None), None);
        let docs = vec!["README.md".to_string(), "docs/x.txt".to_string()];
        assert_eq!(
            out_of_rule(&g, Some("protected"), Some(&docs)).as_deref(),
            Some("docs only")
        );
        assert_eq!(out_of_rule(&g, Some("protected"), Some(&[])), None);
        g.off = true;
        assert_eq!(
            out_of_rule(&g, None, None).as_deref(),
            Some("turned off for this scope (gates_off)")
        );
    }

    #[test]
    fn a_review_at_the_head_decides() {
        let g = review_gate();
        let e = triggered("2026-12-01T00:00:00Z");
        let at = clock::parse("2026-12-01T00:10:00Z").expect("time");
        let review = |state: &str, commit: &str| json!({"login": "bot[bot]", "commit_id": commit, "state": state});
        let thread = |resolved: bool| json!({"author": "bot", "resolved": resolved});
        let f = Facts {
            reviews: vec![review("COMMENTED", HEAD)],
            ..Facts::default()
        };
        assert_eq!(derive(&g, &e, HEAD, at, &f), verdict("clean", None));
        let f = Facts {
            reviews: vec![review("CHANGES_REQUESTED", HEAD)],
            threads: vec![thread(false), thread(true)],
            ..Facts::default()
        };
        assert_eq!(
            derive(&g, &e, HEAD, at, &f),
            verdict(
                "findings",
                "changes requested, 1 unresolved thread".to_string()
            )
        );
        let f = Facts {
            reviews: vec![review("COMMENTED", HEAD)],
            threads: vec![thread(true), thread(true)],
            ..Facts::default()
        };
        assert_eq!(
            derive(&g, &e, HEAD, at, &f),
            verdict("addressed", "2 threads, all resolved".to_string())
        );
        let f = Facts {
            reviews: vec![review("COMMENTED", "ffff")],
            ..Facts::default()
        };
        assert_eq!(
            derive(&g, &e, HEAD, at, &f),
            verdict("pending", "waiting for bot[bot] at 0123456".to_string())
        );
        let f = Facts {
            reviews: vec![review("COMMENTED", "ffff")],
            comments: vec![
                json!({"login": "bot", "created_at": "2026-12-01T00:01:00Z", "body": "CodeRabbit does not re-review already reviewed commits"}),
            ],
            ..Facts::default()
        };
        assert_eq!(derive(&g, &e, HEAD, at, &f), verdict("clean", None));
    }

    #[test]
    fn replies_after_the_trigger_say_unavailable() {
        let g = review_gate();
        let e = triggered("2026-12-01T00:00:00Z");
        let at = clock::parse("2026-12-01T00:10:00Z").expect("time");
        let said = |body: &str, when: &str| Facts {
            comments: vec![json!({"login": "bot[bot]", "created_at": when, "body": body})],
            ..Facts::default()
        };
        assert_eq!(
            derive(
                &g,
                &e,
                HEAD,
                at,
                &said("> Rate limit exceeded, wait", "2026-12-01T00:01:00Z")
            ),
            verdict("unavailable", "rate-limited".to_string())
        );
        assert_eq!(
            derive(
                &g,
                &e,
                HEAD,
                at,
                &said("Rate limit exceeded", "2026-11-30T00:00:00Z")
            )
            .0,
            "pending",
            "a reply before the trigger doesn't count"
        );
        assert_eq!(
            derive(
                &g,
                &e,
                HEAD,
                at,
                &said(
                    "<b>Review skipped</b>\n> Draft detected. More text.",
                    "2026-12-01T00:01:00Z"
                )
            ),
            verdict("unavailable", "review skipped: Draft detected.".to_string())
        );
        let late = clock::parse("2026-12-01T01:00:00Z").expect("time");
        assert_eq!(
            derive(&g, &e, HEAD, late, &Facts::default()),
            verdict("unavailable", "timed out".to_string())
        );
    }

    #[test]
    fn skipped_reasons_follow_the_reviewers_words() {
        assert_eq!(
            skipped_reason("Review skipped: no review seat for you").as_deref(),
            Some("no seat for the PR author")
        );
        assert_eq!(
            skipped_reason("review skipped — hit a rate limit").as_deref(),
            Some("rate-limited")
        );
        assert_eq!(
            skipped_reason("Review skipped. To trigger a single review, comment"),
            None
        );
        assert_eq!(skipped_reason("all good"), None);
        let long = format!("Review skipped: {}", "x".repeat(300));
        assert_eq!(skipped_reason(&long).map(|s| s.chars().count()), Some(160));
    }

    #[test]
    fn a_check_gate_reads_the_latest_run() {
        let run = |status: &str, conclusion: Option<&str>, at: &str| json!({"name": "ci", "status": status, "conclusion": conclusion, "started_at": at});
        assert_eq!(check_result(&[], "ci"), None);
        assert_eq!(
            check_result(
                &[
                    run("completed", Some("failure"), "2026-12-01T00:00:00Z"),
                    run("completed", Some("success"), "2026-12-01T01:00:00Z")
                ],
                "ci"
            ),
            Some(verdict("clean", None))
        );
        assert_eq!(
            check_result(
                &[
                    run("completed", Some("success"), "2026-12-01T01:00:00Z"),
                    run("queued", None, "")
                ],
                "ci"
            ),
            Some(verdict("pending", "ci is running".to_string()))
        );
        assert_eq!(
            check_result(
                &[run("completed", Some("timed_out"), "2026-12-01T00:00:00Z")],
                "ci"
            ),
            Some(verdict("findings", "ci: timed_out".to_string()))
        );
    }

    #[test]
    fn untriggered_gates_wait_for_their_trigger() {
        let mut g = review_gate();
        let e = Map::new();
        assert_eq!(
            derive(&g, &e, HEAD, 0, &Facts::default()),
            verdict("pending", "not triggered yet: podio gate run".to_string())
        );
        g.mode = Mode::Card;
        assert_eq!(derive(&g, &e, HEAD, 0, &Facts::default()).0, WAITING);
        assert!(blocks(&g, WAITING));
        assert!(!blocks(&g, "unavailable"));
        g.unavailable = Unavailable::Block;
        assert!(blocks(&g, "unavailable"));
    }

    #[test]
    fn helpers_match_the_running_engine() {
        assert_eq!(quote("CI / build+x"), "CI%20/%20build%2Bx");
        assert_eq!(
            quote("2026-12-01T00:00:00-03:00"),
            "2026-12-01T00%3A00%3A00-03%3A00"
        );
        assert!(same_login(Some("CodeRabbitAI[bot]"), Some("coderabbitai")));
        assert!(!same_login(Some(""), Some("")));
        let doc = json!({"machine": {"gates_off": ["a"]}, "scopes": {"s": {"gates_off": ["b"]}, "t": {}}});
        assert_eq!(gates_off(Some(&doc), "s"), ["b"]);
        assert_eq!(gates_off(Some(&doc), "t"), ["a"]);
        assert!(gates_off(None, "s").is_empty());
    }
}
