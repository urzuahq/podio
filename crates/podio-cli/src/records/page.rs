use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use podio_state::{Collection, Event, State};
use regex::{Regex, RegexBuilder};
use serde_json::{json, Map, Value};

use super::clock;
use super::common::{die, is_set, out, py_str, repr, text, Res};
use super::derive::{settled, todo_open};
use super::github::gh;
use crate::scope::Ctx;

/// `page.person` categories, in the order a todo's text is matched against them.
const CATEGORIES: [&str; 4] = ["rulesets", "workflows", "secrets", "accept"];
const STALE_AFTER: &str = "24h";
const MERGED_WINDOW: &str = "24h";
const GATE_CHECK: &str = "records";
const GATE_ARTIFACT: &str = "garita-report";

fn ci(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .expect("pattern compiles")
}

static CATEGORY_TEXT: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    vec![
        (
            "rulesets",
            ci(
                r"\brulesets?\b|\bbranch protection\b|\bprotected branch(?:es)?\b|\brequired (?:status )?checks?\b",
            ),
        ),
        ("workflows", ci(r"\.github/workflows/|\bworkflows?\b")),
        (
            "secrets",
            ci(
                r"\bsecrets?\b|\b(?:release|publish(?:ing)?) config\b|\bsigning key\b|\bdeploy key\b|\bpublish token\b",
            ),
        ),
        (
            "accept",
            ci(
                r"\bstatus\b[^.]*\baccepted\b|\bmark\b[^.]*\baccepted\b|\baccept (?:the )?(?:record|adr|rfc|mile)\b",
            ),
        ),
    ]
});

static DURATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([1-9][0-9]{0,8})([smhd])$").expect("pattern compiles"));

static CLOCK_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([01][0-9]|2[0-3]):([0-5][0-9])$").expect("pattern compiles"));

static NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]*$").expect("pattern compiles"));

static PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([A-Za-z0-9._-]+)/([A-Za-z0-9._-]+)/pull/([1-9][0-9]{0,9})$")
        .expect("pattern compiles")
});

#[derive(clap::Subcommand)]
pub(crate) enum Verb {
    /// What needs the person, as JSON: cards, the merged list and each domain's own items.
    Cards {
        /// Judge windows and staleness at this RFC 3339 time instead of now.
        #[arg(long, value_name = "RFC3339")]
        at: Option<String>,
        /// Don't read GitHub: cards from the store only.
        #[arg(long)]
        no_github: bool,
    },
    /// Set the page's config (central only); fields not given are kept.
    Config(ConfigArgs),
}

#[derive(clap::Args)]
pub(crate) struct ConfigArgs {
    /// Comma-separated categories that make a card: rulesets, workflows, secrets, accept.
    #[arg(long)]
    person: Option<String>,
    /// How long a domain item may go without progress before it is a card, e.g. 24h, 90m, 2d.
    #[arg(long, value_name = "DURATION")]
    stale_after: Option<String>,
    /// How far back the merged list reaches.
    #[arg(long, value_name = "DURATION")]
    merged_window: Option<String>,
    /// Daily HH:MM, local time, the merged list starts from; it replaces the window. Empty unsets it.
    #[arg(long, value_name = "HH:MM")]
    merged_reset: Option<String>,
    /// The check run on a PR head whose output is the gate's report.
    #[arg(long, value_name = "NAME")]
    gate_check: Option<String>,
    /// The workflow-run artifact that holds the gate's JSON report.
    #[arg(long, value_name = "NAME")]
    gate_artifact: Option<String>,
    /// DOMAIN=self or DOMAIN=<domain>: who manages DOMAIN's PRs; repeat it.
    #[arg(long, value_name = "DOMAIN=TARGET")]
    domain_prs: Vec<String>,
}

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    match verb {
        Verb::Cards { at, no_github } => cards(at.as_deref(), no_github, ctx),
        Verb::Config(a) => set_config(a, ctx),
    }
}

fn seconds(d: &str) -> Option<i64> {
    let m = DURATION.captures(d)?;
    let n: i64 = m[1].parse().ok()?;
    Some(
        n * match &m[2] {
            "s" => 1,
            "m" => 60,
            "h" => 3600,
            _ => 86_400,
        },
    )
}

fn clock_time(s: &str) -> Option<(i64, i64)> {
    let m = CLOCK_TIME.captures(s)?;
    Some((m[1].parse().ok()?, m[2].parse().ok()?))
}

fn set_config(a: ConfigArgs, ctx: &Ctx) -> Res {
    let given = a.person.is_some()
        || a.stale_after.is_some()
        || a.merged_window.is_some()
        || a.merged_reset.is_some()
        || a.gate_check.is_some()
        || a.gate_artifact.is_some()
        || !a.domain_prs.is_empty();
    if !given {
        return die("page config needs at least one of --person, --stale-after, --merged-window, --merged-reset, --gate-check, --domain-prs");
    }
    let person = match a.person.as_deref() {
        None => None,
        Some(p) => {
            let list: Vec<&str> = p
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if let Some(bad) = list.iter().find(|c| !CATEGORIES.contains(c)) {
                return die(format!(
                    "--person {}: categories are {}",
                    repr(bad),
                    CATEGORIES.join(", ")
                ));
            }
            Some(list)
        }
    };
    for (flag, v) in [
        ("--stale-after", &a.stale_after),
        ("--merged-window", &a.merged_window),
    ] {
        if let Some(v) = v.as_deref().filter(|v| seconds(v).is_none()) {
            return die(format!(
                "{flag} {}: a whole number and s, m, h or d, such as 24h",
                repr(v)
            ));
        }
    }
    if let Some(r) = a
        .merged_reset
        .as_deref()
        .filter(|r| !r.is_empty() && clock_time(r).is_none())
    {
        return die(format!("--merged-reset {}: HH:MM, or empty", repr(r)));
    }
    if a.gate_check.as_deref().is_some_and(str::is_empty) {
        return die("--gate-check: a check run name");
    }
    if a.gate_artifact
        .as_deref()
        .is_some_and(|n| !NAME.is_match(n))
    {
        return die("--gate-artifact: an artifact name such as garita-report");
    }
    let mut routes: Vec<(String, String)> = Vec::new();
    for r in &a.domain_prs {
        match r.split_once('=') {
            Some((d, t)) if NAME.is_match(d) && NAME.is_match(t) => {
                routes.push((d.to_string(), t.to_string()));
            }
            _ => {
                return die(format!(
                    "--domain-prs {}: DOMAIN=self or DOMAIN=<domain>",
                    repr(r)
                ))
            }
        }
    }
    let written = super::write(ctx, |st, _| {
        let mut page = match st.meta.get("page") {
            Some(Value::Object(o)) => o.clone(),
            _ => Map::new(),
        };
        if let Some(p) = &person {
            page.insert("person".into(), json!(p));
        }
        for (k, v) in [
            ("stale_after", &a.stale_after),
            ("merged_window", &a.merged_window),
            ("gate_check", &a.gate_check),
            ("gate_artifact", &a.gate_artifact),
        ] {
            if let Some(v) = v {
                page.insert(k.into(), json!(v));
            }
        }
        match a.merged_reset.as_deref() {
            Some("") => {
                page.shift_remove("merged_reset");
            }
            Some(r) => {
                page.insert("merged_reset".into(), json!(r));
            }
            None => {}
        }
        st.meta.insert("page".into(), Value::Object(page.clone()));
        let mut domains = match st.meta.get("domains") {
            Some(Value::Object(o)) => o.clone(),
            _ => Map::new(),
        };
        if !routes.is_empty() {
            for (d, t) in &routes {
                let entry = domains
                    .entry(d.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !entry.is_object() {
                    *entry = Value::Object(Map::new());
                }
                if let Some(o) = entry.as_object_mut() {
                    o.insert("prs".into(), json!(t));
                }
            }
            st.meta
                .insert("domains".into(), Value::Object(domains.clone()));
        }
        Ok(json!({"page": page, "domains": domains}))
    })?;
    out(&written);
    Ok(())
}

struct Config {
    person: Vec<String>,
    stale_after: i64,
    merged_window: i64,
    merged_reset: Option<(i64, i64)>,
    gate_check: String,
    gate_artifact: String,
    routes: HashMap<String, String>,
    effective: Map<String, Value>,
    errors: Vec<String>,
}

fn config(st: &State) -> Config {
    let mut c = Config {
        person: CATEGORIES.iter().map(|s| (*s).to_string()).collect(),
        stale_after: seconds(STALE_AFTER).unwrap_or(86_400),
        merged_window: seconds(MERGED_WINDOW).unwrap_or(86_400),
        merged_reset: None,
        gate_check: GATE_CHECK.into(),
        gate_artifact: GATE_ARTIFACT.into(),
        routes: HashMap::new(),
        effective: Map::new(),
        errors: Vec::new(),
    };
    let mut stale_text = STALE_AFTER.to_string();
    let mut window_text = MERGED_WINDOW.to_string();
    let mut reset_text = None;
    match st.meta.get("page") {
        None => {}
        Some(Value::Object(page)) => {
            match page.get("person") {
                None => {}
                Some(Value::Array(list)) => {
                    let names: Vec<String> = list
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|s| CATEGORIES.contains(s))
                        .map(str::to_string)
                        .collect();
                    if names.len() == list.len() {
                        c.person = names;
                    } else {
                        c.errors
                            .push(format!("page.person: a list of {}", CATEGORIES.join(", ")));
                    }
                }
                Some(_) => c
                    .errors
                    .push(format!("page.person: a list of {}", CATEGORIES.join(", "))),
            }
            for (key, secs, shown) in [
                ("stale_after", &mut c.stale_after, &mut stale_text),
                ("merged_window", &mut c.merged_window, &mut window_text),
            ] {
                if let Some(v) = page.get(key) {
                    match v.as_str().and_then(|s| seconds(s).map(|n| (s, n))) {
                        Some((s, n)) => {
                            *secs = n;
                            *shown = s.to_string();
                        }
                        None => c.errors.push(format!(
                            "page.{key}: a whole number and s, m, h or d, such as 24h"
                        )),
                    }
                }
            }
            if let Some(v) = page.get("merged_reset") {
                match v.as_str().and_then(|s| clock_time(s).map(|t| (s, t))) {
                    Some((s, t)) => {
                        c.merged_reset = Some(t);
                        reset_text = Some(s.to_string());
                    }
                    None => c.errors.push("page.merged_reset: HH:MM".into()),
                }
            }
            if let Some(v) = page.get("gate_artifact") {
                match v.as_str().filter(|s| NAME.is_match(s)) {
                    Some(s) => c.gate_artifact = s.into(),
                    None => c.errors.push("page.gate_artifact: an artifact name".into()),
                }
            }
            if let Some(v) = page.get("gate_check") {
                match v.as_str().filter(|s| !s.is_empty()) {
                    Some(s) => c.gate_check = s.into(),
                    None => c.errors.push("page.gate_check: a check run name".into()),
                }
            }
        }
        Some(_) => c.errors.push("page: an object".into()),
    }
    if let Some(domains) = st.meta.get("domains").and_then(Value::as_object) {
        for (name, d) in domains {
            match d.get("prs") {
                None => {}
                Some(Value::String(t)) if NAME.is_match(t) => {
                    c.routes.insert(name.clone(), t.clone());
                }
                Some(_) => c
                    .errors
                    .push(format!("domains.{name}.prs: self or a domain name")),
            }
        }
    }
    c.effective.insert("page.person".into(), json!(c.person));
    c.effective
        .insert("page.stale_after".into(), json!(stale_text));
    c.effective
        .insert("page.merged_window".into(), json!(window_text));
    c.effective
        .insert("page.merged_reset".into(), json!(reset_text));
    c.effective
        .insert("page.gate_check".into(), json!(c.gate_check));
    c.effective
        .insert("page.gate_artifact".into(), json!(c.gate_artifact));
    let mut routes: Vec<_> = c.routes.iter().collect();
    routes.sort();
    for (d, t) in routes {
        c.effective.insert(format!("domains.{d}.prs"), json!(t));
    }
    c
}

impl Config {
    /// The domain that manages `domain`'s PRs.
    fn route(&self, domain: Option<&str>) -> Option<String> {
        let d = domain?;
        Some(match self.routes.get(d).map(String::as_str) {
            Some(t) if t != "self" => t.to_string(),
            _ => d.to_string(),
        })
    }
}

fn pr_parts(url: &str) -> Option<(String, String, i32)> {
    let m = PR_URL.captures(url)?;
    Some((m[1].to_string(), m[2].to_string(), m[3].parse().ok()?))
}

fn pr_subject(url: &str) -> String {
    pr_parts(url).map_or_else(
        || format!("pr:{url}"),
        |(o, r, n)| format!("pr:{o}/{r}#{n}"),
    )
}

/// One GraphQL call for every PR, aliased `p0`, `p1`, ...: state, head and the gate check runs on it.
fn live(urls: &[String], check: &str) -> Result<Vec<Option<Value>>, String> {
    let name = Value::String(check.to_string()).to_string();
    let mut q = String::from("query{");
    for (i, url) in urls.iter().enumerate() {
        let (owner, repo, number) = pr_parts(url).ok_or("not a PR url")?;
        let _ = write!(
            q,
            "p{i}:repository(owner:\"{owner}\",name:\"{repo}\"){{pullRequest(number:{number}){{state mergedAt headRefOid commits(last:1){{nodes{{commit{{oid checkSuites(first:20){{nodes{{workflowRun{{databaseId}} checkRuns(first:10,filterBy:{{checkName:{name}}}){{nodes{{name conclusion summary text detailsUrl}}}}}}}}}}}}}}}}}}",
        );
    }
    q.push('}');
    let (ok, stdout, stderr) = gh(&["api", "graphql", "-f", &format!("query={q}")]);
    let doc: Option<Value> = serde_json::from_str(&stdout).ok();
    let Some(data) = doc
        .as_ref()
        .and_then(|d| d.get("data"))
        .filter(|d| d.is_object())
    else {
        let first_error = doc
            .as_ref()
            .and_then(|d| d.get("errors"))
            .and_then(|e| e.get(0))
            .and_then(|e| text(e, "message"));
        let why = first_error.unwrap_or(stderr.as_str());
        return Err(if why.is_empty() {
            if ok {
                "gh returned no data"
            } else {
                "gh failed"
            }
            .into()
        } else {
            why.chars().take(300).collect()
        });
    };
    Ok((0..urls.len())
        .map(|i| {
            data.get(format!("p{i}"))
                .and_then(|r| r.get("pullRequest"))
                .filter(|p| p.is_object())
                .cloned()
        })
        .collect())
}

/// garita's report in a check run's output: the whole text, or the outermost `{...}` in it.
fn report_in(s: &str) -> Option<Value> {
    let parse = |t: &str| {
        serde_json::from_str::<Value>(t.trim())
            .ok()
            .filter(|v| v.get("risk").is_some_and(Value::is_object))
    };
    parse(s).or_else(|| {
        let (a, b) = (s.find('{')?, s.rfind('}')?);
        (a < b).then(|| parse(&s[a..=b])).flatten()
    })
}

/// The gate's verdict on the PR's exact head, from the last check run named `check` on it.
/// The gate's report from the run's artifact: one JSON file, or the newest `*.json` in it.
fn artifact_report(repo: &str, run_id: i64, name: &str) -> Option<Value> {
    let dir = std::env::temp_dir().join(format!(
        "podio-gate-{}-{run_id}-{}",
        std::process::id(),
        clock::now_secs()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();
    let id = run_id.to_string();
    let (ok, _, _) = gh(&["run", "download", &id, "-R", repo, "-n", name, "-D", &dir_s]);
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    if ok {
        let mut dirs = vec![dir.clone()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let path = e.path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|x| x == "json") {
                    let t = e.metadata().and_then(|m| m.modified()).ok();
                    files.push((t.unwrap_or(std::time::UNIX_EPOCH), path));
                }
            }
        }
    }
    files.sort();
    let report = files
        .last()
        .and_then(|(_, p)| std::fs::read_to_string(p).ok())
        .and_then(|t| report_in(&t));
    let _ = std::fs::remove_dir_all(&dir);
    report
}

fn gate_of(pr: &Value, repo: &str, cfg: &Config) -> Value {
    let check = cfg.gate_check.as_str();
    let head = text(pr, "headRefOid");
    let commit = pr
        .pointer("/commits/nodes/0/commit")
        .filter(|c| text(c, "oid") == head);
    let Some(commit) = commit else {
        return json!({"status": "missing", "check": check, "reason": "no commit at the head"});
    };
    let runs: Vec<(&Value, Option<i64>)> = commit
        .pointer("/checkSuites/nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = s.pointer("/workflowRun/databaseId").and_then(Value::as_i64);
            let runs = s.pointer("/checkRuns/nodes").and_then(Value::as_array)?;
            Some(runs.iter().map(move |r| (r, id)))
        })
        .flatten()
        .filter(|(r, _)| text(r, "name") == Some(check))
        .collect();
    let Some(&(run, run_id)) = runs.last() else {
        return json!({"status": "missing", "check": check, "reason": format!("no {check} check run on the head")});
    };
    let url = run.get("detailsUrl").cloned().unwrap_or(Value::Null);
    let conclusion = text(run, "conclusion");
    let green = conclusion == Some("SUCCESS");
    let report = run_id
        .filter(|_| !green)
        .and_then(|id| artifact_report(repo, id, &cfg.gate_artifact))
        .or_else(|| {
            ["text", "summary"]
                .iter()
                .filter_map(|k| text(run, k))
                .find_map(report_in)
        });
    let Some(report) = report else {
        let status = match conclusion {
            Some("SUCCESS") => "green",
            None => "pending",
            Some(_) => "unreadable",
        };
        return json!({"status": status, "check": check, "url": url, "conclusion": conclusion,
            "reason": format!("no {} artifact or check run output with the gate's report", cfg.gate_artifact)});
    };
    let risk = &report["risk"];
    let class = text(risk, "class");
    let needs_person = risk.get("needs_person") != Some(&Value::Bool(false));
    let approvals = risk.get("approvals").and_then(Value::as_u64);
    let approved = risk.get("approved").and_then(Value::as_u64);
    let given = approved.is_some_and(|n| n >= approvals.unwrap_or(1).max(1));
    let matched: Vec<&Value> = risk
        .get("matched_by")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let of_class: Vec<&&Value> = matched
        .iter()
        .filter(|m| class.is_some() && text(m, "class") == class)
        .collect();
    let picked: Vec<&Value> = if of_class.is_empty() {
        matched
    } else {
        of_class.into_iter().copied().collect()
    };
    let requires: Vec<Value> = picked
        .iter()
        .map(|m| {
            let mut o = Map::new();
            for k in ["path", "pattern", "class", "rule", "line"] {
                if let Some(v) = m.get(k).filter(|v| is_set(Some(v))) {
                    o.insert(k.into(), v.clone());
                }
            }
            Value::Object(o)
        })
        .collect();
    let setting = match (class, approvals) {
        (Some(c), Some(n)) => format!("class {c} in the repo's gate config: {n} approval(s)"),
        (Some(c), None) => format!("class {c} in the repo's gate config"),
        (None, _) => "no class: the gate asks a person".into(),
    };
    json!({
        "status": "ok",
        "check": check,
        "url": url,
        "head": head,
        "conclusion": run.get("conclusion").cloned().unwrap_or(Value::Null),
        "class": class,
        "needs_person": needs_person,
        "approvals": approvals,
        "approved": approved,
        "given": given,
        "setting": setting,
        "requires": requires,
    })
}

fn epoch(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_str).and_then(clock::parse)
}

/// When each item last changed, from the event log: `pr:<url>`, `todo:<id>`, `decision:<id>`.
fn progress(events: &[Event]) -> HashMap<String, i64> {
    let mut m: HashMap<String, i64> = HashMap::new();
    for e in events {
        let Some((item, _)) = e.kind.split_once('.') else {
            continue;
        };
        if !matches!(item, "pr" | "todo" | "decision") {
            continue;
        }
        let (Some(key), Some(t)) = (e.key.as_deref(), clock::parse(&e.ts)) else {
            continue;
        };
        let subject = if item == "pr" {
            pr_subject(key)
        } else {
            format!("{item}:{key}")
        };
        let slot = m.entry(subject).or_insert(t);
        *slot = (*slot).max(t);
    }
    m
}

fn category(doc: &Value) -> Option<&'static str> {
    if let Some(c) = text(doc, "category") {
        return CATEGORIES.iter().copied().find(|k| *k == c);
    }
    if is_set(doc.get("accept")) {
        return Some("accept");
    }
    if let Some(apply) = doc.get("apply").filter(|a| is_set(Some(a))) {
        let workflows = apply
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().or_else(|| text(f, "path")))
            .any(|p| p.starts_with(".github/workflows/"));
        return Some(if workflows { "workflows" } else { "rulesets" });
    }
    let words: Vec<&str> = ["title", "what", "why"]
        .iter()
        .filter_map(|k| text(doc, k))
        .collect();
    let joined = words.join("\n");
    CATEGORY_TEXT
        .iter()
        .find(|(_, re)| re.is_match(&joined))
        .map(|(c, _)| *c)
}

struct Scan<'a> {
    cfg: &'a Config,
    now: i64,
    progress: HashMap<String, i64>,
    cards: Vec<Value>,
    merged: Vec<(i64, Value)>,
    domains: Vec<(Value, Vec<Value>)>,
    merged_from: i64,
}

impl Scan<'_> {
    fn domain_item(&mut self, domain: Option<String>, item: Value) {
        let key = domain.map_or(Value::Null, Value::from);
        match self.domains.iter_mut().find(|(d, _)| *d == key) {
            Some((_, items)) => items.push(item),
            None => self.domains.push((key, vec![item])),
        }
    }

    /// A domain item, or a card naming its domain once it has gone `stale_after` without progress.
    fn owned(
        &mut self,
        domain: Option<String>,
        mut item: Map<String, Value>,
        started: Option<i64>,
    ) {
        let subject = py_str(item.get("subject"));
        let last = self.progress.get(&subject).copied().max(started);
        item.insert("last_progress".into(), json!(last.map(clock::iso)));
        let stale = last.is_some_and(|t| self.now - t > self.cfg.stale_after);
        if !stale {
            self.domain_item(domain, Value::Object(item));
            return;
        }
        let version = item
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut card = Map::new();
        card.insert("id".into(), json!(identity(&subject, version.as_deref())));
        card.insert("subject".into(), json!(subject));
        card.insert("version".into(), json!(version));
        card.insert("kind".into(), json!("stale"));
        card.insert("category".into(), json!("stale"));
        for k in ["title", "url", "head", "repinned_from"] {
            if let Some(v) = item.get(k).filter(|v| !v.is_null()) {
                card.insert(k.into(), v.clone());
            }
        }
        card.insert("domain".into(), json!(domain));
        card.insert("since".into(), json!(last.map(clock::iso)));
        card.insert(
            "reason".into(),
            json!(format!(
                "{} has made no progress on this since {}",
                domain.as_deref().unwrap_or("no domain"),
                last.map(clock::iso).unwrap_or_default()
            )),
        );
        card.insert("item".into(), Value::Object(item));
        card.insert("actions".into(), json!([]));
        self.cards.push(Value::Object(card));
    }
}

fn identity(subject: &str, version: Option<&str>) -> String {
    version.map_or_else(|| subject.to_string(), |v| format!("{subject}@{v}"))
}

struct Pr<'a> {
    url: String,
    doc: Option<&'a Value>,
    todo: Option<&'a Value>,
}

fn pr_rows(st: &State) -> Vec<Pr<'_>> {
    let mut rows: Vec<Pr<'_>> = st
        .list(Collection::Prs)
        .iter()
        .filter_map(|p| {
            Some(Pr {
                url: text(p, "url")?.to_string(),
                doc: Some(p),
                todo: None,
            })
        })
        .collect();
    for t in st.list(Collection::Todos).iter().filter(|t| todo_open(t)) {
        let Some(url) = t.get("merge").and_then(|m| text(m, "url")) else {
            continue;
        };
        match rows.iter_mut().find(|r| r.url == url) {
            Some(r) => r.todo = r.todo.or(Some(t)),
            None => rows.push(Pr {
                url: url.to_string(),
                doc: None,
                todo: Some(t),
            }),
        }
    }
    rows
}

fn pr_item(scan: &mut Scan<'_>, row: &Pr<'_>, live: Option<&Value>, github_ok: bool) {
    let doc = row.doc;
    let field = |k: &str| doc.and_then(|d| d.get(k)).filter(|v| !v.is_null());
    let state = live
        .and_then(|l| text(l, "state"))
        .map(str::to_lowercase)
        .or_else(|| field("state").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "tracked".into());
    let domain = field("domain")
        .and_then(Value::as_str)
        .or_else(|| row.todo.and_then(|t| text(t, "domain")));
    let owner = scan.cfg.route(domain);
    let title = field("title")
        .cloned()
        .or_else(|| row.todo.and_then(|t| t.get("title")).cloned())
        .unwrap_or(Value::Null);
    let subject = pr_subject(&row.url);
    if state == "merged" {
        let at = epoch(live.and_then(|l| l.get("mergedAt"))).or_else(|| epoch(field("merged_at")));
        if let Some(at) = at.filter(|t| *t >= scan.merged_from && *t <= scan.now) {
            scan.merged.push((
                at,
                json!({"subject": subject, "kind": "pr", "title": title, "url": row.url,
                    "domain": owner, "at": clock::iso(at)}),
            ));
        }
        return;
    }
    if state == "closed" {
        return;
    }
    let pinned = field("head")
        .and_then(Value::as_str)
        .or_else(|| {
            row.todo
                .and_then(|t| t.get("merge"))
                .and_then(|m| text(m, "head"))
        })
        .map(str::to_string);
    let head = live
        .and_then(|l| text(l, "headRefOid"))
        .map(str::to_string)
        .or_else(|| pinned.clone());
    let repinned_from = match (&pinned, &head) {
        (Some(p), Some(h)) if p != h => Some(identity(&subject, Some(p))),
        _ => None,
    };
    let repo = pr_parts(&row.url)
        .map(|(o, r, _)| format!("{o}/{r}"))
        .unwrap_or_default();
    let gate = live.map(|l| gate_of(l, &repo, scan.cfg));
    let since = epoch(field("added")).or_else(|| row.todo.and_then(|t| epoch(t.get("since"))));
    let needs = gate
        .as_ref()
        .is_some_and(|g| g["status"] == "ok" && g["needs_person"] == true && g["given"] == false);
    if needs {
        let g = gate.unwrap_or(Value::Null);
        let paths: Vec<String> = g["requires"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| text(r, "path").map(str::to_string))
            .collect();
        let named = if paths.is_empty() {
            py_str(g.get("setting"))
        } else {
            paths.join(", ")
        };
        let short = head.as_deref().map_or("", |h| &h[..h.len().min(7)]);
        let mut card = Map::new();
        card.insert("id".into(), json!(identity(&subject, head.as_deref())));
        card.insert("subject".into(), json!(subject));
        card.insert("version".into(), json!(head));
        card.insert("kind".into(), json!("gate"));
        card.insert("category".into(), json!("gate"));
        card.insert("title".into(), title);
        card.insert("url".into(), json!(row.url));
        card.insert("head".into(), json!(head));
        if let Some(r) = repinned_from {
            card.insert("repinned_from".into(), json!(r));
        }
        card.insert("domain".into(), json!(owner));
        card.insert("since".into(), json!(since.map(clock::iso)));
        card.insert(
            "reason".into(),
            json!(format!(
                "{} on {short} needs a person (approved {} of {}): {named}",
                scan.cfg.gate_check,
                g["approved"].as_u64().unwrap_or(0),
                g["approvals"].as_u64().unwrap_or(1).max(1),
            )),
        );
        card.insert("requires".into(), g["requires"].clone());
        card.insert("setting".into(), g["setting"].clone());
        card.insert("gate".into(), g);
        card.insert("actions".into(), json!(["review"]));
        scan.cards.push(Value::Object(card));
        return;
    }
    let mut item = Map::new();
    item.insert("subject".into(), json!(subject));
    item.insert("kind".into(), json!("pr"));
    item.insert("version".into(), json!(head));
    item.insert("title".into(), title);
    item.insert("url".into(), json!(row.url));
    item.insert("state".into(), json!(state));
    item.insert("head".into(), json!(head));
    if let Some(r) = &repinned_from {
        item.insert("repinned_from".into(), json!(r));
    }
    item.insert("domain".into(), json!(domain));
    item.insert(
        "gate".into(),
        if github_ok {
            gate.unwrap_or(Value::Null)
        } else {
            Value::Null
        },
    );
    let started = since.max(repinned_from.as_ref().map(|_| scan.now));
    scan.owned(owner, item, started);
}

fn record_item(scan: &mut Scan<'_>, doc: &Value, kind: &str) {
    let id = py_str(doc.get("id"));
    let subject = format!("{kind}:{id}");
    let version = text(doc, "edited")
        .or_else(|| text(doc, "since"))
        .map(str::to_string);
    let domain = text(doc, "domain")
        .or_else(|| text(doc, "owner"))
        .filter(|d| !d.is_empty())
        .map(str::to_string);
    let cat = category(doc);
    let since = epoch(doc.get("since"));
    if cat.is_some_and(|c| scan.cfg.person.iter().any(|p| p == c)) {
        let mut card = Map::new();
        card.insert("id".into(), json!(identity(&subject, version.as_deref())));
        card.insert("subject".into(), json!(subject));
        card.insert("version".into(), json!(version));
        card.insert("kind".into(), json!(kind));
        card.insert("category".into(), json!(cat));
        card.insert(
            "title".into(),
            doc.get("title").cloned().unwrap_or(Value::Null),
        );
        card.insert("domain".into(), json!(domain));
        card.insert("since".into(), json!(since.map(clock::iso)));
        for k in [
            "why",
            "what",
            "recommendation",
            "replies",
            "steps",
            "links",
            "accept",
            "apply",
            "urgent",
        ] {
            if let Some(v) = doc.get(k).filter(|v| is_set(Some(v))) {
                card.insert(k.into(), v.clone());
            }
        }
        let actions = if kind == "decision" {
            json!(["answer"])
        } else if is_set(doc.get("accept")) {
            json!(["accept", "done", "skip", "note"])
        } else if is_set(doc.get("apply")) {
            json!(["apply", "done", "skip", "note"])
        } else {
            json!(["done", "skip", "note"])
        };
        card.insert("actions".into(), actions);
        scan.cards.push(Value::Object(card));
        return;
    }
    let mut item = Map::new();
    item.insert("subject".into(), json!(subject));
    item.insert("kind".into(), json!(kind));
    item.insert("version".into(), json!(version));
    item.insert(
        "title".into(),
        doc.get("title").cloned().unwrap_or(Value::Null),
    );
    item.insert("category".into(), json!(cat));
    item.insert("domain".into(), json!(domain));
    scan.owned(domain, item, since);
}

fn merged_from(cfg: &Config, now: i64) -> i64 {
    match cfg.merged_reset {
        Some((h, m)) => clock::last_local(h, m, now),
        None => now - cfg.merged_window,
    }
}

fn cards(at: Option<&str>, no_github: bool, ctx: &Ctx) -> Res {
    let now = match at.filter(|s| !s.is_empty()) {
        None => clock::now_secs(),
        Some(s) => match clock::parse(s) {
            Some(t) => t,
            None => return die(format!("--at {}: an RFC 3339 time", repr(s))),
        },
    };
    let store = super::read(ctx)?;
    let events = store.events(None, 0)?;
    let st = store.read()?;
    let cfg = config(&st);
    let rows = pr_rows(&st);
    let open: Vec<String> = rows
        .iter()
        .filter(|r| {
            !r.doc
                .and_then(|d| text(d, "state"))
                .is_some_and(|s| matches!(s, "merged" | "closed"))
                && pr_parts(&r.url).is_some()
        })
        .map(|r| r.url.clone())
        .collect();
    let mut github = json!({"status": "off"});
    let mut lives: Vec<Option<Value>> = Vec::new();
    if !no_github {
        if open.is_empty() {
            github = json!({"status": "ok", "prs": 0});
        } else {
            match live(&open, &cfg.gate_check) {
                Ok(l) => {
                    github = json!({"status": "ok", "prs": open.len()});
                    lives = l;
                }
                Err(reason) => github = json!({"status": "unavailable", "reason": reason}),
            }
        }
    }
    let github_ok = github["status"] == "ok";
    let mut scan = Scan {
        cfg: &cfg,
        now,
        progress: progress(&events),
        cards: Vec::new(),
        merged: Vec::new(),
        domains: Vec::new(),
        merged_from: merged_from(&cfg, now),
    };
    for row in &rows {
        let l = open
            .iter()
            .position(|u| *u == row.url)
            .and_then(|i| lives.get(i))
            .and_then(Option::as_ref);
        pr_item(&mut scan, row, l, github_ok);
    }
    for t in st
        .list(Collection::Todos)
        .iter()
        .filter(|t| todo_open(t) && !is_set(t.get("merge")))
    {
        record_item(&mut scan, t, "todo");
    }
    for d in st.list(Collection::Decisions) {
        if is_set(d.get("superseded")) {
            continue;
        }
        if settled(d) {
            let at = epoch(d.get("answered_at")).or_else(|| epoch(d.get("closed_at")));
            if let Some(at) = at.filter(|t| *t >= scan.merged_from && *t <= now) {
                scan.merged.push((
                    at,
                    json!({"subject": format!("decision:{}", py_str(d.get("id"))), "kind": "decision",
                        "title": d.get("title"), "domain": d.get("domain"),
                        "answer": d.get("answer").or_else(|| d.get("closed")), "at": clock::iso(at)}),
                ));
            }
            continue;
        }
        record_item(&mut scan, d, "decision");
    }
    let mut merged = std::mem::take(&mut scan.merged);
    merged.sort_by(|a, b| b.0.cmp(&a.0));
    let mut o = Map::new();
    if let Some(why) = github.get("reason").and_then(Value::as_str) {
        o.insert("status".into(), json!("partial"));
        o.insert("next_action".into(), json!("podio page cards"));
        o.insert(
            "next_action_reason".into(),
            json!(format!(
                "GitHub was unavailable, so no PR's gate verdict was read: {why}"
            )),
        );
    } else {
        o.insert("status".into(), json!("ok"));
        o.insert("next_action".into(), Value::Null);
        o.insert("next_action_reason".into(), Value::Null);
    }
    o.insert("next_action_inputs".into(), json!([]));
    o.insert("at".into(), json!(clock::iso(now)));
    o.insert("github".into(), github);
    o.insert("cards".into(), Value::Array(scan.cards));
    o.insert(
        "merged".into(),
        Value::Array(merged.into_iter().map(|(_, v)| v).collect()),
    );
    o.insert("merged_since".into(), json!(clock::iso(scan.merged_from)));
    o.insert(
        "domain_items".into(),
        Value::Array(
            scan.domains
                .into_iter()
                .map(|(d, items)| json!({"domain": d, "items": items}))
                .collect(),
        ),
    );
    o.insert("config".into(), Value::Object(cfg.effective.clone()));
    if !cfg.errors.is_empty() {
        o.insert("config_errors".into(), json!(cfg.errors));
    }
    out(&Value::Object(o));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_clock_times() {
        assert_eq!(seconds("24h"), Some(86_400));
        assert_eq!(seconds("90m"), Some(5400));
        assert_eq!(seconds("0h"), None);
        assert_eq!(seconds("1w"), None);
        assert_eq!(clock_time("00:00"), Some((0, 0)));
        assert_eq!(clock_time("24:00"), None);
    }

    #[test]
    fn a_report_is_found_in_a_fenced_check_run_output() {
        let r = report_in("garita\n```json\n{\"risk\": {\"class\": \"ops\"}}\n```\n").unwrap();
        assert_eq!(r["risk"]["class"], "ops");
        assert!(report_in("no report here").is_none());
    }

    #[test]
    fn categories_come_from_the_shape_then_the_text() {
        let c = |v: Value| category(&v);
        assert_eq!(
            c(json!({"title": "x", "accept": {"record": "a"}})),
            Some("accept")
        );
        assert_eq!(
            c(json!({"title": "x", "apply": {"files": [".github/workflows/ci.yml"]}})),
            Some("workflows")
        );
        assert_eq!(
            c(json!({"title": "x", "apply": {"files": [".garita/config.yaml"]}})),
            Some("rulesets")
        );
        assert_eq!(
            c(json!({"title": "Turn on branch protection for main"})),
            Some("rulesets")
        );
        assert_eq!(
            c(json!({"title": "Add the NPM publish token secret"})),
            Some("secrets")
        );
        assert_eq!(c(json!({"title": "Pick a name for the blog"})), None);
        assert_eq!(
            c(json!({"title": "x", "category": "secrets"})),
            Some("secrets")
        );
    }
}
