//! Receipts, settlements and audits (settlement v1, receipt v1), kept in the scope's event log.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::LazyLock;
use std::time::Duration;

use podio_state::{Actor, Collection, Store};
use regex::Regex;
use serde_json::{json, Map, Value};

use crate::records::common::{self, py_str, repr};
use crate::scope::Ctx;

mod audit;
mod prove;
mod risk;
mod run;
pub(crate) mod settle;

pub(crate) use risk::risk_at;

pub(crate) use run::{
    filter_note, git, git_bare, needs_no_filter, no_relative_program, no_repo_code, tool_env,
    tool_path_for,
};

static SHA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[0-9a-f]{40}|[0-9a-f]{64})$").expect("pattern compiles"));
static ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^sha256:[0-9a-f]{64}$").expect("pattern compiles"));
static PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/pull/([0-9]+)$")
        .expect("pattern compiles")
});
static OWNER_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\w.-]+/[\w.-]+$").expect("pattern compiles"));
static REPO_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$").expect("pattern compiles"));
static SCOPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,40}$").expect("pattern compiles"));

/// Git's plain reads, as the running engine bounds them.
const GIT_TIMEOUT: Duration = Duration::from_secs(60);
/// A fetch of a PR head while verifying a receipt.
const FETCH_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// Run a check and record a receipt: podio prove -- <command> [args].
    Prove {
        /// Also write the full receipt here, or to stdout with `-`.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign with this Ed25519 private key: a file holding the raw 32-byte seed.
        #[arg(long)]
        key: Option<PathBuf>,
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            value_name = "CMD"
        )]
        command: Vec<String>,
    },
    /// Show a receipt, or verify it against a PR head with --pr <url>@<sha>.
    Proof {
        id: String,
        #[arg(long)]
        pr: Option<String>,
    },
    /// Re-run a receipt in a fresh worktree when the repo's audit strategy picks it.
    Audit(audit::Args),
    /// Audits per agent: clean runs in a row since the last mismatch, and that mismatch.
    #[command(name = "audit-history")]
    AuditHistory { agent: Option<String> },
    /// Record a receipt podio prove made on another machine (FILE or -).
    #[command(name = "receipt-add")]
    ReceiptAdd { file: String },
    /// Record a task's settlement (FILE, - or task:<id>) and verify a done one.
    ///
    /// task:<id> files the settlement `podio task collect <id>` drafts for the task now.
    ///
    /// With --pr: check each cited receipt at that exact head and print the one-line report
    /// (status verified, failed, partial or blocked; exit 0, 1, 3 or 4), keeping the full record
    /// for `podio receipt show`.
    Settle {
        file: String,
        /// The agent is an outside agent.
        #[arg(long)]
        outside: bool,
        /// OWNER/REPO@<full head sha>; the head must exist in --repo.
        #[arg(long)]
        pr: Option<podio_receipts::PullHead>,
        /// The checkout that holds the head, or OWNER/REPO for one on this machine or podio's cache.
        #[arg(long, default_value = ".", requires = "pr")]
        repo: String,
        /// A receipt file to check by its id, besides those recorded in the scope (repeatable).
        #[arg(long = "receipt", requires = "pr")]
        receipts: Vec<PathBuf>,
        /// Print the full settlement record instead of the one line.
        #[arg(long, requires = "pr")]
        full: bool,
        /// Print the report with the compact proof of a review-settled task: heads, review
        /// certificate, payout and the named checks settle made.
        #[arg(long, requires = "pr", conflicts_with = "full")]
        proof: bool,
    },
    /// Settlement records `podio settle --pr` keeps.
    Receipt {
        #[command(subcommand)]
        command: ReceiptCmd,
    },
}

#[derive(clap::Subcommand)]
pub(crate) enum ReceiptCmd {
    /// Print a settlement record in full: podio receipt show r_<id>.
    Show { id: String },
}

/// A refusal: printed as `podio: <message>`, with its exit code.
pub(crate) struct Fail(pub String, pub u8);

pub(crate) type R<T = ()> = Result<T, Fail>;

pub(crate) fn die<T>(message: impl Into<String>) -> R<T> {
    Err(Fail(message.into(), 1))
}

pub(crate) fn die_with<T>(message: impl Into<String>, code: u8) -> R<T> {
    Err(Fail(message.into(), code))
}

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    let res = match cmd {
        Cmd::Prove { out, key, command } => {
            prove::run(ctx, out.as_deref(), key.as_deref(), command)
        }
        Cmd::Proof { id, pr } => proof(ctx, &id, pr.as_deref()),
        Cmd::Audit(a) => audit::run(ctx, a),
        Cmd::AuditHistory { agent } => audit::history(ctx, agent.as_deref()),
        Cmd::ReceiptAdd { file } => receipt_add(ctx, &file),
        Cmd::Settle {
            file,
            outside,
            pr: None,
            ..
        } => settle::run(ctx, &file, outside),
        Cmd::Settle {
            file,
            pr: Some(pr),
            repo,
            receipts,
            full,
            proof,
            ..
        } => repo_arg(&repo, "--repo").and_then(|repo| {
            settle::run_at_head(
                ctx,
                &file,
                &pr,
                &repo,
                &receipts,
                settle::Print { full, proof },
            )
        }),
        Cmd::Receipt {
            command: ReceiptCmd::Show { id },
        } => settle::show(ctx, &id),
    };
    match res {
        Ok(code) => ExitCode::from(code),
        Err(Fail(message, code)) => {
            if !message.is_empty() {
                eprintln!("podio: {message}");
            }
            ExitCode::from(code)
        }
    }
}

fn state_error(e: podio_state::Error) -> Fail {
    match e {
        podio_state::Error::Invalid { field, message } if field.is_empty() => Fail(message, 1),
        e => Fail(e.to_string(), 1),
    }
}

/// The acting actor; a task agent may run only prove, proof and receipt-add.
fn actor(ctx: &Ctx, task_may: bool) -> R<Actor> {
    let actor = crate::records::actor(ctx).map_err(state_error)?;
    if !task_may {
        if let Actor::Task(_) = actor {
            return die(format!(
                "{actor} may run only `podio prove` and `podio proof`; the domain records everything else"
            ));
        }
    }
    Ok(actor)
}

fn scope_of(ctx: &Ctx) -> R<String> {
    let scope = ctx
        .scope()
        .map_err(|_| Fail("no scope: pass --scope or set PODIO_SCOPE".into(), 1))?;
    if !SCOPE.is_match(scope) {
        return die("scope must be lowercase letters, digits and dashes");
    }
    Ok(scope.to_string())
}

fn open(ctx: &Ctx) -> R<Store> {
    ctx.open().map_err(|e| Fail(e, 1))
}

fn out(v: &Value) {
    common::out(v);
}

fn log_event(store: &Store, actor: &Actor, kind: &str, key: &str, payload: &Value) -> R {
    store
        .append_event(actor, kind, Some(key), payload)
        .map(|_| ())
        .map_err(state_error)
}

/// Refuses early what `log_event` would refuse after the work.
fn may_log(store: &Store, actor: &Actor, kind: &str, key: &str) -> R {
    store
        .may_log(actor, kind, key, &json!({}))
        .map_err(state_error)
}

/// Events of `kind`, each as its payload with the event's own `at` and `actor`, oldest first; only those keyed `key` if given.
fn events_of(store: &Store, kind: &str, key: Option<&str>) -> R<Vec<Value>> {
    let events = store.events(Some(kind), 0).map_err(state_error)?;
    Ok(events
        .into_iter()
        .filter(|e| key.is_none() || e.key.as_deref() == key)
        .map(|e| {
            let mut m = match e.payload {
                Value::Object(p) => p,
                _ => Map::new(),
            };
            m.insert("at".into(), e.ts.into());
            m.insert("actor".into(), e.actor.into());
            Value::Object(m)
        })
        .collect())
}

/// The event with the copy of a receipt to read: the last signed one, else the last.
fn latest_copy(all: &[Value]) -> Option<&Value> {
    all.iter()
        .rfind(|e| e["receipt"].as_object().is_some_and(signed))
        .or_else(|| all.last())
}

fn find_receipt(store: &Store, scope: &str, rid: &str) -> R<Value> {
    if !ID.is_match(rid) {
        return die(format!(
            "expected a receipt id, sha256: and 64 hex characters, got {}",
            repr(rid)
        ));
    }
    // A later event only adds a prover or a signature: who recorded it, the first one says.
    let all = events_of(store, "proof.receipt", Some(rid))?;
    match all.first() {
        Some(first) => {
            let last = latest_copy(&all).unwrap_or(first);
            let mut rec =
                json!({"receipt": last["receipt"], "at": last["at"], "actor": first["actor"]});
            if let Some(from) = first.get("relayed_from") {
                rec["relayed_from"] = from.clone();
            }
            Ok(rec)
        }
        None => die(format!("no receipt {rid} in scope {scope}")),
    }
}

/// What a receipt's id is made from: all of it but `id` and `signature`.
fn identified(r: &Map<String, Value>) -> Value {
    let body = r.iter().filter(|(k, _)| *k != "id" && *k != "signature");
    Value::Object(body.map(|(k, v)| (k.clone(), v.clone())).collect())
}

/// A receipt's id (spec/receipt.md, The id); None when it has a number that isn't an integer.
pub(crate) fn receipt_id(r: &Map<String, Value>) -> Option<String> {
    podio_contracts::jcs::content_id(&identified(r)).ok()
}

/// The id a receipt recorded by an older podio may have: keys by code point, and any number as it
/// was written. Only read, never issued or taken in.
fn old_receipt_id(r: &Map<String, Value>) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut all: Vec<_> = m.iter().map(|(k, v)| (k.clone(), sorted(v))).collect();
                all.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(all.into_iter().collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    format!(
        "sha256:{}",
        podio_state::remote::digest(&sorted(&identified(r)))
    )
}

const RECEIPT_KEYS: [&str; 10] = [
    "receipt",
    "id",
    "repo",
    "tree",
    "command",
    "exit_code",
    "started_at",
    "duration_ms",
    "output_sha256",
    "runner",
];

/// What is wrong with a receipt: one `recorded` already, or one to take in.
fn receipt_problems(r: &Map<String, Value>, recorded: bool) -> Vec<String> {
    let missing: Vec<&str> = RECEIPT_KEYS
        .iter()
        .copied()
        .filter(|k| !r.contains_key(*k))
        .collect();
    if !missing.is_empty() {
        return vec![format!("missing {}", missing.join(", "))];
    }
    let mut out = Vec::new();
    let id = receipt_id(r);
    if !(recorded && r["id"] == old_receipt_id(r)) {
        if id.is_none() {
            out.push("its numbers must be integers".to_string());
        } else if r["id"].as_str() != id.as_deref() {
            out.push("its id doesn't match its contents".to_string());
        }
    }
    match &r["command"] {
        Value::Array(a) if !a.is_empty() && a.iter().all(Value::is_string) => {}
        _ => out.push("its command must be a non-empty list of strings".into()),
    }
    match r.get("cwd") {
        None | Some(Value::Null) => {}
        Some(Value::String(c))
            if !c.starts_with('/') && !c.split('/').any(|p| p == "..") && !c.contains('\n') => {}
        Some(_) => out.push("its cwd must be relative to the repo root, without ..".into()),
    }
    if !r["repo"].as_str().is_some_and(|s| OWNER_NAME.is_match(s)) {
        out.push("its repo must be OWNER/NAME".into());
    }
    if signed(r) && !signature_verifies(r) {
        out.push("its signature doesn't verify".into());
    }
    out
}

fn signed(r: &Map<String, Value>) -> bool {
    !matches!(r.get("signature"), None | Some(Value::Null))
}

fn signature_verifies(r: &Map<String, Value>) -> bool {
    let id = r.get("id").and_then(Value::as_str).unwrap_or_default();
    r.get("signature")
        .and_then(|s| serde_json::from_value::<podio_contracts::receipt::Signature>(s.clone()).ok())
        .is_some_and(|s| s.verifies(id))
}

/// Logs a receipt: the first time, once more for each further agent that `proves` it, and for the
/// first signature a later copy brings. Any other copy of a recorded one adds nothing.
fn record_receipt(
    store: &Store,
    actor: &Actor,
    rid: &str,
    receipt: &Value,
    proves: bool,
    relayed: Option<String>,
) -> R {
    let recorded = events_of(store, "proof.receipt", Some(rid))?;
    let mut payload = json!({"receipt": receipt});
    let from = match recorded.first() {
        None => relayed.map(Value::String),
        Some(first) => {
            let me = actor.to_string();
            let held = recorded.iter().any(|e| e["receipt"] == *receipt);
            let unsigned = receipt.as_object().is_some_and(|m| !signed(m));
            if held || proves && unsigned {
                if !proves || recorded.iter().any(|e| e["actor"] == me.as_str()) {
                    return Ok(());
                }
                relayed.map(Value::String)
            } else {
                let signs = |r: &Value| {
                    r.as_object()
                        .is_some_and(|m| signed(m) && signature_verifies(m))
                };
                if !signs(receipt) || recorded.iter().any(|e| signs(&e["receipt"])) {
                    return die(format!(
                        "receipt {rid} is recorded already, and this copy differs from it"
                    ));
                }
                first
                    .get("relayed_from")
                    .filter(|v| common::is_set(Some(v)))
                    .cloned()
            }
        }
    };
    if let Some(from) = from {
        payload["relayed_from"] = from;
    }
    log_event(store, actor, "proof.receipt", rid, &payload)
}

fn receipt_add(ctx: &Ctx, file: &str) -> R<u8> {
    scope_of(ctx)?;
    let actor = actor(ctx, true)?;
    let relayed = std::env::var("PODIO_RELAYED")
        .ok()
        .filter(|v| !v.is_empty());
    if relayed.is_some() && file != "-" {
        return die("over the relay this reads only stdin (-)");
    }
    let text = read_input(file).map_err(|e| Fail(format!("receipt-add: {e}"), 1))?;
    let r: Value = serde_json::from_str(&text).map_err(|e| Fail(format!("receipt-add: {e}"), 1))?;
    let problems = match r.as_object() {
        Some(m) => receipt_problems(m, false),
        None => vec!["not an object".into()],
    };
    if !problems.is_empty() {
        return die(format!("receipt-add: {}", problems.join("; ")));
    }
    let rid = r["id"].as_str().unwrap_or_default().to_string();
    let store = open(ctx)?;
    // Over the relay it is `podio prove` that sends one.
    record_receipt(&store, &actor, &rid, &r, relayed.is_some(), relayed)?;
    out(&json!({"receipt": rid}));
    Ok(0)
}

fn read_input(file: &str) -> Result<String, String> {
    if file == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| e.to_string())?;
        Ok(s)
    } else {
        std::fs::read_to_string(file).map_err(|e| e.to_string())
    }
}

/// A pinned PR head: `https://github.com/<owner>/<repo>/pull/<n>@<full sha>`.
#[derive(Clone)]
pub(crate) struct Pr {
    pub url: String,
    pub repo: String,
    pub number: String,
    pub head: String,
}

fn parse_pr(v: &str) -> R<Pr> {
    let bad = || {
        Fail(
            format!(
                "--pr: expected https://github.com/<owner>/<repo>/pull/<n>@<full head sha>, got {}",
                repr(v)
            ),
            1,
        )
    };
    let (url, head) = v.rsplit_once('@').ok_or_else(bad)?;
    let m = PR_URL.captures(url).ok_or_else(bad)?;
    if !SHA.is_match(head) {
        return Err(bad());
    }
    Ok(Pr {
        url: url.into(),
        repo: m[1].into(),
        number: m[2].into(),
        head: head.into(),
    })
}

/// This machine's short host name, as receipts record it; empty when unknown.
pub(crate) fn hostname() -> String {
    let short = |h: String| {
        h.trim()
            .split('.')
            .next()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok().and_then(short))
        .or_else(|| std::env::var("HOSTNAME").ok().and_then(short))
        .or_else(|| podio_receipts::hostname_command().and_then(short))
        .unwrap_or_default()
}

pub(crate) fn origin_repo(dir: &Path) -> Option<String> {
    let (ok, url, _) = git(
        dir,
        &["config", "--get", "remote.origin.url"],
        &[],
        GIT_TIMEOUT,
    );
    if !ok {
        return None;
    }
    podio_receipts::git::github_repo(url.trim())
}

/// A local checkout of `repo`: a path to (or inside) one, else `<owner>/<repo>` under ~/code or a
/// cached clone.
pub(crate) fn repo_arg(repo: &str, flag: &str) -> R<PathBuf> {
    if let Some(root) = crate::web::isolated::clones() {
        return isolated_clone(&root, repo, flag);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let p = match repo.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(repo),
    };
    // A relayed command never names a path on this machine, however it's spelled.
    if std::env::var_os("PODIO_RELAYED")
        .filter(|v| !v.is_empty())
        .is_none()
        && p.exists()
    {
        let resolved = p.canonicalize().unwrap_or(p);
        let (ok, top, _) = git(
            &resolved,
            &["rev-parse", "--show-toplevel"],
            &[],
            GIT_TIMEOUT,
        );
        return Ok(if ok && !top.is_empty() {
            PathBuf::from(top)
        } else {
            resolved
        });
    }
    let name = repo.strip_prefix("github:").unwrap_or(repo);
    if !REPO_NAME.is_match(name) {
        return die(format!(
            "{flag}: {repo} is neither a checkout on this machine nor <owner>/<repo>"
        ));
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(home.join("code"))
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|d| d.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    for d in dirs {
        if d.join(".git").exists() && origin_repo(&d).as_deref() == Some(name) {
            return Ok(d);
        }
    }
    let dest = home.join(".local/share/orchestration/checkouts").join(name);
    if !dest.join(".git").exists() {
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut cmd = std::process::Command::new("gh");
        cmd.arg("repo").arg("clone").arg(name).arg(&dest);
        tool_env(&mut cmd);
        let ran = run::bounded(cmd, FETCH_TIMEOUT);
        if !ran.ok() {
            return die(format!(
                "{flag}: can't clone {name}: {}",
                ran.err_tail(1000)
            ));
        }
    }
    Ok(dest)
}

/// The isolated page's own clone of `repo` (`owner/repo`, one its install record lists), cloned
/// or fetched now: it never works in an agent's checkout, whose git config or hooks would run an
/// agent's commands as the page's user.
fn isolated_clone(root: &Path, repo: &str, flag: &str) -> R<PathBuf> {
    // One git at a time in the page's clones: the render and the judge would collide.
    static CLONES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = CLONES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let name = repo.strip_prefix("github:").unwrap_or(repo).to_string();
    if !REPO_NAME.is_match(&name) {
        return die(format!("{flag}: {repo} is not <owner>/<repo>"));
    }
    if let Err(why) = crate::web::isolated::repo_allowed(&name) {
        return die(format!("{flag}: {why}"));
    }
    let dest = root.join(&name);
    let mut cmd = std::process::Command::new("gh");
    if dest.join(".git").exists() {
        cmd = std::process::Command::new("git");
        cmd.arg("-C")
            .arg(&dest)
            .args(["fetch", "--quiet", "--prune", "origin"]);
    } else {
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        cmd.arg("repo").arg("clone").arg(&name).arg(&dest);
    }
    tool_env(&mut cmd);
    let ran = run::bounded(cmd, FETCH_TIMEOUT);
    if !ran.ok() {
        return die(format!(
            "{flag}: can't clone or fetch {name}: {}",
            ran.err_tail(1000)
        ));
    }
    Ok(dest)
}

fn has_commit(checkout: &Path, sha: &str) -> bool {
    git(
        checkout,
        &["cat-file", "-e", &format!("{sha}^{{commit}}")],
        &[],
        GIT_TIMEOUT,
    )
    .0
}

/// Keeps the head GitHub gave for a tracked PR on its row, by which the store knows central's
/// receipts for it.
fn note_head(ctx: &Ctx, url: &str, head: &str) -> R {
    let mut store = open(ctx)?;
    let st = store.read().map_err(state_error)?;
    let Some(i) = st.index_of(Collection::Prs, url) else {
        return Ok(());
    };
    if st.list(Collection::Prs)[i]["head"] == head {
        return Ok(());
    }
    store
        .edit(&crate::records::github::reader(), |st| {
            if let Some(i) = st.index_of(Collection::Prs, url) {
                st.list_mut(Collection::Prs)[i]["head"] = head.into();
            }
            Ok(())
        })
        .map_err(state_error)
}

/// Why `pr.head` isn't the PR's current head on GitHub, if it isn't. Not being able to ask
/// GitHub fails with exit 2 and verifies nothing.
fn head_problem(ctx: &Ctx, pr: &Pr, cmd_name: &str) -> R<Option<String>> {
    let mut cmd = std::process::Command::new("gh");
    cmd.arg("api")
        .arg(format!("repos/{}/pulls/{}", pr.repo, pr.number));
    tool_env(&mut cmd);
    let ran = run::bounded(cmd, FETCH_TIMEOUT);
    let head = ran
        .ok()
        .then(|| serde_json::from_slice::<Value>(&ran.out).ok())
        .flatten()
        .and_then(|v| v["head"]["sha"].as_str().map(str::to_string));
    let Some(head) = head else {
        let why = if ran.ok() {
            "no head in the answer".to_string()
        } else {
            ran.err_tail(1000)
        };
        return die_with(
            format!(
                "{cmd_name}: can't read {}'s head from GitHub, so nothing was verified: {why}. \
                 Try again once gh works",
                pr.url
            ),
            2,
        );
    };
    note_head(ctx, &pr.url, &head)?;
    if head == pr.head {
        return Ok(None);
    }
    Ok(Some(format!(
        "{} isn't the head of {}, which is {}: verify against the current head",
        short(&pr.head),
        pr.url,
        short(&head)
    )))
}

fn ensure_commit(checkout: &Path, pr: &Pr, fetch: Duration) -> Option<String> {
    if has_commit(checkout, &pr.head) {
        return None;
    }
    let spec = format!("pull/{}/head", pr.number);
    let (ok, _, err) = git(checkout, &["fetch", "--quiet", "origin", &spec], &[], fetch);
    if !ok || !has_commit(checkout, &pr.head) {
        let why = if err.is_empty() {
            "not on the PR"
        } else {
            &err
        };
        return Some(format!(
            "can't fetch {} from {}: {why}",
            &pr.head[..12],
            pr.repo
        ));
    }
    None
}

fn tree_diff(dir: &Path, a: &str, b: &str) -> Option<String> {
    const LIMIT: usize = 10;
    let (ok, so, _) = git(
        dir,
        &["diff-tree", "-r", "--name-only", a, b],
        &[],
        GIT_TIMEOUT,
    );
    let names: Vec<&str> = if ok { so.lines().collect() } else { Vec::new() };
    if names.is_empty() {
        return None;
    }
    let mut s = names[..names.len().min(LIMIT)].join(", ");
    if names.len() > LIMIT {
        s.push_str(&format!(" and {} more", names.len() - LIMIT));
    }
    Some(s)
}

fn short(s: &str) -> &str {
    s.get(..12).unwrap_or(s)
}

/// The problems with receipt `rid` against the PR head, logged as proof.verified or
/// proof.rejected, and the receipt's record. `stale` is the [`head_problem`], checked once per PR.
fn verify(
    store: &Store,
    scope: &str,
    actor: &Actor,
    rid: &str,
    pr: &Pr,
    stale: Option<&str>,
) -> R<(Vec<String>, Value)> {
    let rec = find_receipt(store, scope, rid)?;
    let r = rec["receipt"].as_object().cloned().unwrap_or_default();
    let mut problems = receipt_problems(&r, true);
    if r.get("repo").and_then(Value::as_str) != Some(pr.repo.as_str()) {
        problems.push(format!(
            "it ran in {}, not {}",
            py_str(r.get("repo")),
            pr.repo
        ));
    }
    if r.get("exit_code").and_then(Value::as_i64) != Some(0) {
        problems.push(format!("its command exited {}", py_str(r.get("exit_code"))));
    }
    if problems.is_empty() {
        if let Some(e) = stale {
            problems.push(e.to_string());
        }
    }
    if problems.is_empty() {
        let checkout = repo_arg(&pr.repo, "proof")?;
        if let Some(err) = ensure_commit(&checkout, pr, FETCH_TIMEOUT) {
            problems.push(err);
        } else {
            let want = r["tree"].as_str().unwrap_or_default();
            let (ok, tree, err) = git(
                &checkout,
                &["rev-parse", &format!("{}^{{tree}}", pr.head)],
                &[],
                GIT_TIMEOUT,
            );
            if !ok {
                problems.push(format!("can't read the head's tree: {err}"));
            } else if tree != want {
                let detail = match tree_diff(&checkout, &tree, want) {
                    Some(d) => format!("they differ in {d}"),
                    None => "the PR changed after the check, or the check ran with uncommitted or untracked files".into(),
                };
                problems.push(format!(
                    "it ran against tree {}, but the PR head's tree is {}: {detail}",
                    short(want),
                    short(&tree)
                ));
            }
        }
    }
    let kind = if problems.is_empty() {
        "proof.verified"
    } else {
        "proof.rejected"
    };
    log_event(
        store,
        actor,
        kind,
        rid,
        &json!({"receipt": rid, "pr": pr.url, "head": pr.head, "problems": problems}),
    )?;
    Ok((problems, rec))
}

fn proof(ctx: &Ctx, id: &str, pr: Option<&str>) -> R<u8> {
    let scope = scope_of(ctx)?;
    let actor = actor(ctx, true)?;
    let store = open(ctx)?;
    match pr.filter(|p| !p.is_empty()) {
        None => {
            let rec = find_receipt(&store, &scope, id)?;
            out(&json!({"receipt": rec["receipt"], "by": rec["actor"], "at": rec["at"]}));
            Ok(0)
        }
        Some(p) => {
            let pr = parse_pr(p)?;
            find_receipt(&store, &scope, id)?;
            let stale = head_problem(ctx, &pr, "proof")?;
            may_log(&store, &actor, "proof.verified", id)?;
            let (problems, _) = verify(&store, &scope, &actor, id, &pr, stale.as_deref())?;
            out(&json!({"receipt": id, "verified": problems.is_empty(), "problems": problems}));
            Ok(u8::from(!problems.is_empty()))
        }
    }
}

/// The PR's class as the person set it, else as recorded. One whose verdict isn't for `pr`'s head
/// counts only when it is guarded, so it never means fewer audits.
fn pr_class(store: &Store, pr: Option<&Pr>) -> R<Option<String>> {
    let Some(Pr { url, head, .. }) = pr else {
        return Ok(None);
    };
    let st = store.read().map_err(state_error)?;
    let guard = crate::records::page::guarded(&st);
    Ok(st
        .list(Collection::Prs)
        .iter()
        .find(|p| p.get("url").and_then(Value::as_str) == Some(url))
        .and_then(|p| {
            [p.get("user_class"), p.get("class")]
                .into_iter()
                .flatten()
                .find(|v| common::is_set(Some(v)))
                .map(|v| py_str(Some(v)))
                .filter(|k| crate::records::verdict::counts(p, head) || guard.contains(k))
        }))
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    #[test]
    fn ids_match_the_running_engine() {
        let r = json!({"receipt": 1, "repo": "a/b", "command": ["é", "\u{2028}"], "runner": {"z": 1, "a": "x"}});
        let id = receipt_id(r.as_object().unwrap()).unwrap();
        let mut c = r;
        c["id"] = id.clone().into();
        c["signature"] = json!({"key": "k"});
        assert_eq!(receipt_id(c.as_object().unwrap()), Some(id.clone()));
        let canon = r#"{"command":["é"," "],"receipt":1,"repo":"a/b","runner":{"a":"x","z":1}}"#
            .replace("\\u2028", "\u{2028}");
        let want: String = Sha256::digest(canon.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(id, format!("sha256:{want}"));
    }

    #[test]
    fn the_old_id_differs_only_by_key_order_past_the_bmp_and_by_numbers_that_are_not_integers() {
        let both = |extra: &str| {
            let r = format!(r#"{{"receipt": 1, "repo": "a/b", "runner": {extra}}}"#);
            let r: Value = serde_json::from_str(&r).unwrap();
            let r = r.as_object().unwrap();
            (receipt_id(r), old_receipt_id(r))
        };
        for same in [
            r#"{"z": 1, "a": "x", "B": {"d": [1, {"f": 2, "e": null}], "c": true}}"#,
            r#"{"é": "ü 😀", "\u2028": "\u2029", "\u0080": "\u007f"}"#,
            r#"{"s": "\u0000\u0008\t\n\u000b\f\r\u001f\"\\/"}"#,
            r#"{"n": [0, -1, 9223372036854775807, -9223372036854775808, 18446744073709551615]}"#,
        ] {
            let (id, old) = both(same);
            assert_eq!(id, Some(old), "{same}");
        }
        let (id, old) = both(r#"{"\ue000": 1, "\ud83d\ude00": 2}"#);
        assert!(id.is_some_and(|id| id != old));
        for number in ["1.5", "1.0", "1e3", "-0", "18446744073709551616"] {
            assert_eq!(both(&format!(r#"{{"n": {number}}}"#)).0, None, "{number}");
        }
    }

    #[test]
    fn parses_a_pinned_pr() {
        let head = "a".repeat(40);
        let pr = parse_pr(&format!("https://github.com/o/r/pull/7@{head}"))
            .ok()
            .unwrap();
        assert_eq!((pr.repo.as_str(), pr.number.as_str()), ("o/r", "7"));
        assert!(parse_pr("https://github.com/o/r/pull/7@abc").is_err());
        assert!(parse_pr("o/r@abc").is_err());
    }
}
