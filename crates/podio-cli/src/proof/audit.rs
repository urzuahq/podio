//! Audits: which receipts to re-run (`audit_level`), re-running one in a fresh worktree, and
//! each agent's audit history.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use podio_state::{Actor, Store};
use serde_json::{json, Map, Value};

use super::run::bounded;
use super::{
    actor, die, events_of, find_receipt, git, hostname, log_event, open, out, parse_pr, pr_class,
    receipt_problems, repo_arg, scope_of, Fail, Pr, R,
};
use crate::records::github::{config_label, repo_config_text};
use crate::scope::Ctx;
use crate::settings;

const STRATEGIES: [&str; 5] = ["trust", "sample", "adaptive", "by-class", "full"];
const SETUP_FAILED: u8 = 2;

#[derive(clap::Args)]
pub(crate) struct Args {
    id: String,
    #[arg(long)]
    pr: Option<String>,
    #[arg(long = "class")]
    klass: Option<String>,
    /// Audit whatever the strategy says.
    #[arg(long)]
    force: bool,
    /// The receipt is an outside agent's: at least adaptive.
    #[arg(long)]
    outside: bool,
    /// Mark this receipt's audits void (the audit's environment failed, not the agent).
    #[arg(long, value_name = "WHY")]
    void: Option<String>,
}

/// A repo's `audit` section with every default filled in. Each number is a key there.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct AuditConfig {
    pub strategy: String,
    /// `sample`: audit 1 in this many receipts.
    pub sample: u64,
    /// `by-class`: the strategy for each PR class; a class not listed uses `sample`.
    pub classes: Vec<(String, String)>,
    pub setup: Option<String>,
    /// `adaptive`: every receipt is audited until the agent has this many clean audits in a row.
    pub adaptive_after: u64,
    /// `adaptive`: then 1 in this many.
    pub trusted_sample: u64,
    /// Seconds the setup step, and then the command, may each run.
    pub timeout: u64,
    /// Seconds for git's plain reads.
    pub git_timeout: u64,
    /// Seconds for a fetch or a worktree checkout.
    pub fetch_timeout: u64,
    /// Seconds for unshallowing a shallow clone.
    pub unshallow_timeout: u64,
    /// Characters of output kept with a mismatch or a failed setup.
    pub output_tail: u64,
}

impl Default for AuditConfig {
    fn default() -> Self {
        let n = |k: &str| settings::number(&settings::default_value(k)).expect("a numeric default");
        AuditConfig {
            strategy: settings::default_value("audit.level")
                .as_str()
                .expect("a text default")
                .into(),
            sample: n("audit.sample"),
            classes: settings::default_value("audit.classes")
                .as_object()
                .expect("a map default")
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect(),
            setup: None,
            adaptive_after: n("audit.adaptive_after"),
            trusted_sample: n("audit.trusted_sample"),
            timeout: n("audit.timeout"),
            git_timeout: n("audit.git_timeout"),
            fetch_timeout: n("audit.fetch_timeout"),
            unshallow_timeout: n("audit.unshallow_timeout"),
            output_tail: n("audit.output_tail"),
        }
    }
}

const NUMBER_KEYS: [&str; 7] = [
    "adaptive_after",
    "trusted_sample",
    "timeout",
    "git_timeout",
    "fetch_timeout",
    "unshallow_timeout",
    "output_tail",
];

fn whole(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        _ => None,
    }
}

/// The audit section of `repo`'s config text, and a warning when it falls back.
pub(super) fn parse_config(repo: &str, text: Option<&str>) -> (AuditConfig, Option<String>) {
    let default = AuditConfig::default();
    let Some(text) = text else {
        return (default, None);
    };
    let doc: Value = match yaml_serde::from_str(text) {
        Ok(d) => d,
        Err(e) => {
            return (
                default,
                Some(format!(
                    "{repo}'s {} doesn't parse ({e}); using the default",
                    config_label()
                )),
            )
        }
    };
    let cfg = match doc.get("audit") {
        None | Some(Value::Null) => return (default, None),
        Some(c) => c,
    };
    let full = || AuditConfig {
        strategy: "full".into(),
        ..AuditConfig::default()
    };
    let invalid = || {
        (
            full(),
            Some(format!(
                "{repo}'s audit config is invalid; auditing every receipt until it's fixed"
            )),
        )
    };
    let Some(cfg) = cfg.as_object() else {
        return invalid();
    };
    if matches!((cfg.get("level"), cfg.get("strategy")), (Some(a), Some(b)) if a != b) {
        return invalid();
    }
    let strategy = match crate::settings::repo_raw(&doc, "audit.level") {
        None => Some("by-class"),
        Some(v) => v.as_str().filter(|s| STRATEGIES.contains(s)),
    };
    let Some(strategy) = strategy else {
        return invalid();
    };
    let sample = match cfg.get("sample") {
        None => Some(10),
        Some(v) => whole(v).filter(|n| (1..=1000).contains(n)),
    };
    let classes = match cfg.get("classes") {
        None if strategy == "by-class" => Some(default.classes.clone()),
        None => Some(Vec::new()),
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| {
                v.as_str()
                    .filter(|s| STRATEGIES.contains(s) && *s != "by-class")
                    .map(|s| (k.clone(), s.to_string()))
            })
            .collect(),
        Some(_) => None,
    };
    let mut numbers = Map::new();
    for key in NUMBER_KEYS {
        if let Some(v) = cfg.get(key) {
            match whole(v).filter(|n| *n >= 1) {
                Some(n) => {
                    numbers.insert(key.into(), n.into());
                }
                None => return invalid(),
            }
        }
    }
    let (Some(sample), Some(classes)) = (sample, classes) else {
        return invalid();
    };
    let setup = match cfg.get("setup") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(_) => {
            return (
                full(),
                Some(format!(
                    "{repo}'s audit.setup must be a command string; auditing every receipt until it's fixed"
                )),
            )
        }
    };
    let n = |k: &str, d: u64| numbers.get(k).and_then(Value::as_u64).unwrap_or(d);
    (
        AuditConfig {
            strategy: strategy.into(),
            sample,
            classes,
            setup,
            adaptive_after: n("adaptive_after", default.adaptive_after),
            trusted_sample: n("trusted_sample", default.trusted_sample),
            timeout: n("timeout", default.timeout),
            git_timeout: n("git_timeout", default.git_timeout),
            fetch_timeout: n("fetch_timeout", default.fetch_timeout),
            unshallow_timeout: n("unshallow_timeout", default.unshallow_timeout),
            output_tail: n("output_tail", default.output_tail),
        },
        None,
    )
}

/// `repo`'s audit config from its default branch on GitHub.
fn audit_config(repo: &str) -> R<(AuditConfig, Option<String>)> {
    let text = repo_config_text(repo).map_err(|e| Fail(format!("audit: {e}"), 1))?;
    Ok(parse_config(repo, text.as_deref()))
}

/// Whether to audit, the strategy that decided it, and why.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Level {
    pub due: bool,
    pub strategy: String,
    pub why: String,
}

/// What an audit decision is made from.
pub(super) struct Subject<'a> {
    pub receipt: &'a str,
    pub class: Option<&'a str>,
    pub outside: bool,
    pub agent: &'a str,
}

/// The one place the audit decision is made: from the repo's config and, for `adaptive`, the
/// agent's clean audits in a row (asked for only then).
pub(super) fn audit_level(
    cfg: &AuditConfig,
    warn: Option<&str>,
    s: &Subject<'_>,
    clean_runs: impl FnOnce() -> R<u64>,
) -> R<Level> {
    let mut strategy = cfg.strategy.clone();
    if strategy == "by-class" {
        let class = s.class.unwrap_or("");
        strategy = cfg
            .classes
            .iter()
            .find(|(k, _)| k == class)
            .map_or_else(|| "sample".to_string(), |(_, v)| v.clone());
    }
    if s.outside && (strategy == "trust" || strategy == "sample") {
        strategy = "adaptive".into();
    }
    let bucket = s
        .receipt
        .get(7..15)
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .unwrap_or(0);
    let (due, why) = match strategy.as_str() {
        "trust" => (
            false,
            "trust: receipts and required checks only".to_string(),
        ),
        "full" => (true, "full: every receipt".to_string()),
        "sample" => (
            bucket % cfg.sample == 0,
            format!("sample: 1 in {}", cfg.sample),
        ),
        _ => {
            let passes = clean_runs()?;
            if passes < cfg.adaptive_after {
                (
                    true,
                    format!(
                        "adaptive: {} has {passes} clean audits since its last mismatch (every job until {})",
                        s.agent, cfg.adaptive_after
                    ),
                )
            } else {
                (
                    bucket % cfg.trusted_sample == 0,
                    format!(
                        "adaptive: {} is trusted, 1 in {}",
                        s.agent, cfg.trusted_sample
                    ),
                )
            }
        }
    };
    Ok(Level {
        due,
        strategy,
        why: match warn {
            Some(w) => format!("{why}; {w}"),
            None => why,
        },
    })
}

/// One agent's audits: clean ones in a row since its last mismatch, and that mismatch. Voided
/// audits don't count.
#[derive(Debug, Default)]
pub(super) struct History {
    pub audits: u64,
    pub clean_in_a_row: u64,
    pub last_mismatch: Option<Value>,
}

/// Until then a domain could void audits of its own receipts; those voids stay in force.
const ANY_VOID_UNTIL: &str = "2027-01-02T00:00:00Z";

fn histories(store: &Store) -> R<Vec<(String, History)>> {
    let until = crate::records::clock::parse(ANY_VOID_UNTIL);
    let void: HashSet<String> = store
        .events(Some("audit.void"), 0)
        .map_err(super::state_error)?
        .into_iter()
        .filter(|e| e.actor == "central" || crate::records::clock::parse(&e.ts) < until)
        .filter_map(|e| e.key)
        .collect();
    let mut out: Vec<(String, History)> = Vec::new();
    for e in events_of(store, "audit.result", None)? {
        let rid = e.get("receipt").map(|r| super::py_str(Some(r)));
        if rid.as_ref().is_some_and(|r| void.contains(r)) {
            continue;
        }
        let Some(agent) = e.get("agent").and_then(Value::as_str) else {
            continue;
        };
        let i = if let Some(i) = out.iter().position(|(a, _)| a == agent) {
            i
        } else {
            out.push((agent.to_string(), History::default()));
            out.len() - 1
        };
        let h = &mut out[i].1;
        h.audits += 1;
        if crate::records::common::is_set(e.get("match")) {
            h.clean_in_a_row += 1;
        } else {
            h.clean_in_a_row = 0;
            h.last_mismatch = Some(json!({"receipt": e.get("receipt"), "at": e.get("at")}));
        }
    }
    Ok(out)
}

pub(super) fn agent_history(store: &Store, agent: &str) -> R<History> {
    Ok(histories(store)?
        .into_iter()
        .find(|(a, _)| a == agent)
        .map(|(_, h)| h)
        .unwrap_or_default())
}

fn history_json(agent: &str, h: &History) -> Value {
    json!({"agent": agent, "clean_in_a_row": h.clean_in_a_row, "audits": h.audits, "last_mismatch": h.last_mismatch})
}

pub(super) fn history(ctx: &Ctx, agent: Option<&str>) -> R<u8> {
    scope_of(ctx)?;
    actor(ctx, false)?;
    let store = open(ctx)?;
    match agent {
        Some(a) => out(&history_json(a, &agent_history(&store, a)?)),
        None => out(&Value::Array(
            histories(&store)?
                .iter()
                .map(|(a, h)| history_json(a, h))
                .collect(),
        )),
    }
    Ok(0)
}

fn agent_of(rec: &Value) -> String {
    let a = rec
        .get("agent")
        .filter(|a| crate::records::common::is_set(Some(a)));
    super::py_str(a.or_else(|| rec.get("actor")))
}

/// The audit decision for one receipt record, with the repo's config it was made under.
pub(super) fn audit_due(
    store: &Store,
    rec: &Value,
    class: Option<&str>,
    outside: bool,
) -> R<(Level, AuditConfig)> {
    let r = &rec["receipt"];
    let repo = r["repo"].as_str().unwrap_or_default();
    let (cfg, warn) = audit_config(repo)?;
    let agent = agent_of(rec);
    let subject = Subject {
        receipt: r["id"].as_str().unwrap_or_default(),
        class,
        outside,
        agent: &agent,
    };
    let level = audit_level(&cfg, warn.as_deref(), &subject, || {
        Ok(agent_history(store, &agent)?.clean_in_a_row)
    })?;
    Ok((level, cfg))
}

const LOCKFILE_SETUP: [(&str, &str); 5] = [
    (
        "pnpm-lock.yaml",
        "pnpm install --frozen-lockfile --prefer-offline",
    ),
    ("bun.lock", "bun install --frozen-lockfile"),
    ("bun.lockb", "bun install --frozen-lockfile"),
    ("yarn.lock", "yarn install --frozen-lockfile"),
    ("package-lock.json", "npm ci --prefer-offline"),
];

/// The repo's audit.setup, else an install from the lockfile at the root, else nothing.
fn setup_command(wt: &Path, configured: Option<&str>) -> Option<String> {
    if let Some(c) = configured {
        return Some(c.to_string());
    }
    LOCKFILE_SETUP
        .iter()
        .find(|(lock, _)| wt.join(lock).is_file())
        .map(|(_, cmd)| (*cmd).to_string())
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn tree_of(checkout: &Path, rev: &str, cfg: &AuditConfig) -> Option<String> {
    let (ok, tree, _) = git(
        checkout,
        &["rev-parse", &format!("{rev}^{{tree}}")],
        &[],
        secs(cfg.git_timeout),
    );
    ok.then_some(tree)
}

/// A commit whose tree is the receipt's, with real history, so checks that diff against the
/// default branch work: the PR head when its tree matches, else the receipt's commit when it
/// does, else a commit of the tree on top of the receipt's commit.
fn audit_commit(checkout: &Path, r: &Value, pr: Option<&Pr>, cfg: &AuditConfig) -> R<String> {
    let quick = secs(cfg.git_timeout);
    let tree = r["tree"].as_str().unwrap_or_default();
    let rid = r["id"].as_str().unwrap_or_default();
    if git(
        checkout,
        &["rev-parse", "--is-shallow-repository"],
        &[],
        quick,
    )
    .1 == "true"
    {
        git(
            checkout,
            &["fetch", "--quiet", "--unshallow", "origin"],
            &[],
            secs(cfg.unshallow_timeout),
        );
    }
    let (ok, head_ref, _) = git(
        checkout,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        &[],
        quick,
    );
    let branch = if ok {
        head_ref
            .strip_prefix("origin/")
            .unwrap_or(&head_ref)
            .to_string()
    } else {
        "HEAD".into()
    };
    git(
        checkout,
        &["fetch", "--quiet", "origin", &branch],
        &[],
        secs(cfg.fetch_timeout),
    );
    if let Some(pr) = pr {
        if let Some(err) = super::ensure_commit(checkout, pr, secs(cfg.fetch_timeout)) {
            return die(format!("audit: {err}"));
        }
        if tree_of(checkout, &pr.head, cfg).as_deref() == Some(tree) {
            return Ok(pr.head.clone());
        }
    }
    let base = r
        .get("commit")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty() && super::has_commit(checkout, c));
    if let Some(b) = base {
        if tree_of(checkout, b, cfg).as_deref() == Some(tree) {
            return Ok(b.to_string());
        }
    }
    if !git(
        checkout,
        &["cat-file", "-e", &format!("{tree}^{{tree}}")],
        &[],
        quick,
    )
    .0
    {
        return die(match pr {
            None => "audit: the receipt's tree isn't on this machine and no PR head has it; pass --pr <url>@<head> for one that does".to_string(),
            Some(pr) => format!(
                "audit: the PR head's tree isn't the receipt's tree; run `podio proof {rid} --pr {}@{}` first",
                pr.url, pr.head
            ),
        });
    }
    let message = format!("audit {rid}");
    let mut args = vec!["commit-tree", tree];
    if let Some(b) = base {
        args.extend(["-p", b]);
    }
    args.extend(["-m", &message]);
    let (ok, commit, err) = git(
        checkout,
        &args,
        &[
            ("GIT_AUTHOR_NAME", "orch"),
            ("GIT_AUTHOR_EMAIL", "orch@localhost"),
            ("GIT_COMMITTER_NAME", "orch"),
            ("GIT_COMMITTER_EMAIL", "orch@localhost"),
        ],
        quick,
    );
    if !ok {
        return die(format!("audit: can't make a commit for the tree: {err}"));
    }
    Ok(commit)
}

/// A detached worktree in a fresh temporary folder, removed with the folder when dropped.
pub(super) struct Worktree {
    checkout: PathBuf,
    pub(super) path: PathBuf,
    limit: Duration,
}

impl Worktree {
    pub(super) fn at(checkout: &Path, commit: &str, limit: Duration, what: &str) -> R<Self> {
        let wt = Worktree {
            checkout: checkout.to_path_buf(),
            path: temp_dir()?,
            limit,
        };
        super::run::track_worktree(&wt.checkout, &wt.path);
        let path = wt.path.to_string_lossy();
        let add = ["worktree", "add", "--detach", "--quiet", &path, commit];
        let (ok, _, err) = super::run::git_bare(checkout, &add, limit);
        if !ok {
            return die(format!("{what}: worktree failed: {err}"));
        }
        Ok(wt)
    }
}

impl Drop for Worktree {
    fn drop(&mut self) {
        super::run::remove_worktree(&self.checkout, &self.path, self.limit);
    }
}

fn temp_dir() -> R<PathBuf> {
    let base = std::env::temp_dir();
    for n in 0..1000u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let p = base.join(format!("orch-audit-{}-{nanos:x}-{n}", std::process::id()));
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return die(format!("audit: can't make a temporary folder: {e}")),
        }
    }
    die("audit: can't make a temporary folder")
}

struct Audit<'a> {
    store: &'a Store,
    actor: &'a Actor,
    rec: &'a Value,
    pr: Option<&'a Pr>,
    level: &'a Level,
    class: Option<&'a str>,
    cfg: &'a AuditConfig,
}

fn insert(mut v: Value, key: &str, value: Value) -> Value {
    if let Value::Object(m) = &mut v {
        m.insert(key.into(), value);
    }
    v
}

fn run_audit(a: &Audit<'_>) -> R<Value> {
    let r = &a.rec["receipt"];
    let rid = r["id"].as_str().unwrap_or_default();
    let agent = agent_of(a.rec);
    let tail_len = usize::try_from(a.cfg.output_tail).unwrap_or(usize::MAX);
    let checkout = repo_arg(r["repo"].as_str().unwrap_or_default(), "audit")?;
    let commit = audit_commit(&checkout, r, a.pr, a.cfg)?;
    let _catching = super::run::catch_signals();
    let wt = Worktree::at(&checkout, &commit, secs(a.cfg.fetch_timeout), "audit")?;
    let t0 = Instant::now();
    let limit = secs(a.cfg.timeout);
    if let Some(setup) = setup_command(&wt.path, a.cfg.setup.as_deref()) {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(&setup).current_dir(&wt.path);
        let ran = bounded(cmd, limit);
        let failed = if ran.timed_out {
            Some(format!("timed out after {}s", a.cfg.timeout))
        } else if let Some(e) = &ran.spawn_error {
            Some(format!("can't run {setup}: {e}"))
        } else if ran.ok() {
            None
        } else {
            let t = ran.output_tail(tail_len);
            Some(if t.is_empty() {
                format!("{setup} exited {}", ran.code.unwrap_or(-1))
            } else {
                t
            })
        };
        if let Some(failed) = failed {
            let result = json!({"receipt": rid, "strategy": a.level.strategy, "class": a.class,
                "why": a.level.why, "agent": agent, "setup": setup, "setup_failed": true, "match": null});
            drop(wt);
            log_event(a.store, a.actor, "audit.setup_failed", rid, &result)?;
            return Ok(insert(result, "output_tail", failed.into()));
        }
    }
    // Read before the command runs, which could write its own attributes.
    let stored = super::run::unfiltered(&wt.path, secs(a.cfg.fetch_timeout))
        .map_err(|e| Fail(format!("audit: {e}"), 1))?;
    let command: Vec<String> = r["command"]
        .as_array()
        .map(|c| c.iter().map(|x| super::py_str(Some(x))).collect())
        .unwrap_or_default();
    let cwd = wt
        .path
        .join(r.get("cwd").and_then(Value::as_str).unwrap_or(""));
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..]).current_dir(&cwd);
    let ran = bounded(cmd, limit);
    let (code, tail) = if ran.timed_out {
        (None, format!("timed out after {}s", a.cfg.timeout))
    } else if let Some(e) = &ran.spawn_error {
        (None, format!("can't run {}: {e}", command[0]))
    } else {
        (ran.code, ran.output_tail(tail_len))
    };
    drop(wt);
    let expected = r.get("exit_code").cloned().unwrap_or(Value::Null);
    let matched = code.is_some() && expected.as_i64() == code;
    if let Some((file, filter)) = stored.filter(|_| !matched) {
        let result = json!({"receipt": rid, "strategy": a.level.strategy, "class": a.class,
            "why": a.level.why, "agent": agent, "setup": a.cfg.setup, "needs_filter": filter,
            "file": file, "setup_failed": true, "match": null});
        log_event(a.store, a.actor, "audit.setup_failed", rid, &result)?;
        return Ok(insert(result, "output_tail", tail.into()));
    }
    let result = json!({"receipt": rid, "strategy": a.level.strategy, "class": a.class, "why": a.level.why,
        "agent": agent, "expected": expected, "got": code, "match": matched,
        "duration_ms": u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX)});
    log_event(a.store, a.actor, "audit.result", rid, &result)?;
    Ok(if matched {
        result
    } else {
        insert(result, "output_tail", tail.into())
    })
}

/// Whether a receipt made on `made_on` came from another machine; an unknown host on either side doesn't count.
fn made_elsewhere(made_on: &str, here: &str) -> bool {
    !made_on.is_empty() && !here.is_empty() && made_on != here
}

pub(super) fn run(ctx: &Ctx, a: Args) -> R<u8> {
    let scope = scope_of(ctx)?;
    let actor = actor(ctx, false)?;
    let store = open(ctx)?;
    let mut rec = find_receipt(&store, &scope, &a.id)?;
    let made_on = rec["receipt"]
        .get("runner")
        .filter(|r| crate::records::common::is_set(Some(r)))
        .and_then(|r| r.get("host"))
        .filter(|h| crate::records::common::is_set(Some(h)))
        .map(|h| super::py_str(Some(h)))
        .unwrap_or_default();
    let relayed = |rec: &Value| crate::records::common::is_set(rec.get("relayed_from"));
    if !relayed(&rec) && made_elsewhere(&made_on, &hostname()) {
        rec["relayed_from"] = made_on.into();
    }
    if relayed(&rec) && a.void.is_none() {
        return die(format!(
            "this receipt came through the relay from {}; its command isn't re-run on this machine. \
             Audit it on the machine that made it, or verify it with podio proof",
            super::py_str(rec.get("relayed_from"))
        ));
    }
    let problems = rec["receipt"].as_object().map_or_else(
        || vec!["not an object".into()],
        |r| receipt_problems(r, true),
    );
    if !problems.is_empty() && a.void.is_none() {
        return die(format!(
            "this receipt is malformed, so it isn't re-run: {}",
            problems.join("; ")
        ));
    }
    if let Some(why) = a.void {
        log_event(
            &store,
            &actor,
            "audit.void",
            &a.id,
            &json!({"receipt": a.id, "why": why}),
        )?;
        out(&json!({"receipt": a.id, "voided": true, "why": why}));
        return Ok(0);
    }
    super::may_log(&store, &actor, "audit.skipped", &a.id)?;
    let pr =
        a.pr.as_deref()
            .filter(|p| !p.is_empty())
            .map(parse_pr)
            .transpose()?;
    let class = match a.klass.filter(|k| !k.is_empty()) {
        Some(k) => Some(k),
        None => pr_class(&store, pr.as_ref())?,
    };
    let (mut level, cfg) = audit_due(&store, &rec, class.as_deref(), a.outside)?;
    if a.force {
        level.due = true;
        level.why = format!("forced ({})", level.why);
    }
    if !level.due {
        log_event(
            &store,
            &actor,
            "audit.skipped",
            &a.id,
            &json!({"receipt": a.id, "strategy": level.strategy, "class": class, "why": level.why}),
        )?;
        out(
            &json!({"receipt": a.id, "audited": false, "strategy": level.strategy, "why": level.why}),
        );
        return Ok(0);
    }
    let res = run_audit(&Audit {
        store: &store,
        actor: &actor,
        rec: &rec,
        pr: pr.as_ref(),
        level: &level,
        class: class.as_deref(),
        cfg: &cfg,
    })?;
    if res.get("setup_failed") == Some(&Value::Bool(true)) {
        let res = insert(res, "audited", false.into());
        if let Some(filter) = res["needs_filter"].as_str() {
            let next = format!(
                "The command needs the git filter {filter}: podio runs none, so {} was there as git stores it. \
                 Nothing counts against the agent. Have audit.setup in {} fetch the content (for Git LFS: git lfs pull) \
                 and audit again.",
                super::py_str(res.get("file")),
                config_label()
            );
            out(&insert(res, "next", next.into()));
            return Ok(SETUP_FAILED);
        }
        out(&insert(res, "next", "The audit's install step failed, so nothing was compared and nothing counts \
            against the agent. Fix the setup (audit.setup in .podio/config.yml (or .orch/config.yml)) and audit again.".into()));
        return Ok(SETUP_FAILED);
    }
    let matched = res.get("match") == Some(&Value::Bool(true));
    let mut res = insert(res, "audited", true.into());
    if !matched {
        res = insert(res, "next", "Mismatch: send the task back as partial, record a lesson (podio learn <domain> --topic fix ...), \
            and route this kind of task to a stronger model. Check the output tail first: a missing dependency in \
            the fresh worktree is an audit problem, not the agent's.".into());
    }
    out(&res);
    Ok(u8::from(!matched))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(
        cfg: &AuditConfig,
        class: Option<&str>,
        outside: bool,
        passes: u64,
        id: &str,
    ) -> Level {
        let s = Subject {
            receipt: id,
            class,
            outside,
            agent: "domain/a",
        };
        audit_level(cfg, None, &s, || Ok(passes)).ok().unwrap()
    }

    const HIT: &str = "sha256:0000000a00000000000000000000000000000000000000000000000000000000";
    const MISS: &str = "sha256:0000000b00000000000000000000000000000000000000000000000000000000";

    #[test]
    fn an_unknown_host_is_never_relayed() {
        assert!(!made_elsewhere("", "box"), "unknown maker");
        assert!(!made_elsewhere("box", ""), "unknown here");
        assert!(!made_elsewhere("box", "box"), "same host");
        assert!(made_elsewhere("other", "box"), "another host");
    }

    #[test]
    fn by_class_picks_the_class_strategy() {
        let cfg = AuditConfig::default();
        assert_eq!(
            level(&cfg, Some("routine"), false, 0, HIT).strategy,
            "trust"
        );
        assert!(level(&cfg, Some("guarded"), false, 0, MISS).due);
        let s = level(&cfg, Some("docs"), false, 0, HIT);
        assert_eq!((s.strategy.as_str(), s.due), ("sample", true));
        assert!(!level(&cfg, None, false, 0, MISS).due);
        assert_eq!(
            level(&cfg, Some("routine"), true, 0, MISS).strategy,
            "adaptive"
        );
    }

    #[test]
    fn adaptive_trusts_after_the_configured_run() {
        let mut cfg = AuditConfig {
            strategy: "adaptive".into(),
            ..AuditConfig::default()
        };
        let l = level(&cfg, None, false, 4, MISS);
        assert!(l.due);
        assert_eq!(
            l.why,
            "adaptive: domain/a has 4 clean audits since its last mismatch (every job until 5)"
        );
        let l = level(&cfg, None, false, 5, MISS);
        assert_eq!(
            (l.due, l.why.as_str()),
            (false, "adaptive: domain/a is trusted, 1 in 10")
        );
        assert!(level(&cfg, None, false, 5, HIT).due);
        cfg.adaptive_after = 2;
        cfg.trusted_sample = 11;
        assert_eq!(
            level(&cfg, None, false, 2, MISS).why,
            "adaptive: domain/a is trusted, 1 in 11"
        );
        assert!(level(&cfg, None, false, 2, MISS).due);
    }

    #[test]
    fn config_parses_like_the_running_engine() {
        let (c, w) = parse_config("o/r", None);
        assert_eq!((c, w), (AuditConfig::default(), None));
        let (c, w) = parse_config("o/r", Some("page: {merge: true}\n"));
        assert_eq!((c, w), (AuditConfig::default(), None));
        let (c, w) = parse_config(
            "o/r",
            Some("audit:\n  strategy: sample\n  sample: 3\n  timeout: 9\n"),
        );
        assert!(w.is_none());
        assert_eq!(
            (c.strategy.as_str(), c.sample, c.timeout, c.classes.len()),
            ("sample", 3, 9, 0)
        );
        for bad in [
            "audit: 3\n",
            "audit: {strategy: nope}\n",
            "audit: {sample: 0}\n",
            "audit: {sample: true}\n",
            "audit: {classes: {x: by-class}}\n",
            "audit: {adaptive_after: 0}\n",
        ] {
            let (c, w) = parse_config("o/r", Some(bad));
            assert_eq!(c.strategy, "full", "{bad}");
            assert!(w.unwrap().contains("audit config is invalid"), "{bad}");
        }
        let (c, w) = parse_config("o/r", Some("audit: {setup: ' '}\n"));
        assert_eq!(c.strategy, "full");
        assert!(w.unwrap().contains("audit.setup must be"));
        let (_, w) = parse_config("o/r", Some("audit: [\n"));
        assert!(w.unwrap().contains("doesn't parse"));
    }

    #[test]
    fn audit_level_is_read_and_strategy_is_its_alias() {
        for text in ["audit: {level: full}", "audit: {strategy: full}"] {
            let (cfg, warn) = parse_config("o/r", Some(text));
            assert_eq!((cfg.strategy.as_str(), warn), ("full", None), "{text}");
        }
        let (cfg, warn) = parse_config("o/r", Some("audit: {strategy: full, level: trust}"));
        assert!(warn.is_some(), "disagreeing names make the config invalid");
        assert_eq!(cfg.strategy, "full");
    }
}
