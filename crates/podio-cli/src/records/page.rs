use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use podio_state::{Collection, Relied, State};
use regex::{Regex, RegexBuilder};
use serde_json::{json, Map, Value};
use sha2::{Digest as _, Sha256};

use super::clock;
use super::common::{die, is_set, out, py_str, repr, text, Res};
use super::derive::{settled, todo_open, waits_on};
use super::github::gh_read;
use super::policy::not_independent;
use super::verdict::{by_page, counts};
use crate::scope::Ctx;
use crate::settings::{self, Span, PERSON};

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

static CLOCK_TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([01][0-9]|2[0-3]):([0-5][0-9])$").expect("pattern compiles"));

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
    /// The passkeys that sign in to this machine's status pages.
    Passkeys {
        /// Remove the passkey with this id (or an unambiguous prefix); never the last one.
        #[arg(long, value_name = "ID", allow_hyphen_values = true)]
        remove: Option<String>,
        #[arg(long)]
        json: bool,
        /// Print a one-time code that lets the first passkey enroll (15 minutes, 5 tries).
        #[arg(long, conflicts_with = "remove")]
        enroll_code: bool,
    },
    /// Serve this scope's store to the isolated page on a Unix socket, writing only what a
    /// page-signed envelope covers (spec/page.md, The broker). Runs as the agents' user.
    Broker {
        /// The socket to listen on, as `/run/podio/<scope>/page.sock`.
        #[arg(long, value_name = "PATH")]
        socket: std::path::PathBuf,
        /// The page user's uid; by default the install record's.
        #[arg(long, value_name = "UID")]
        peer_uid: Option<u32>,
        /// The page's public folder; by default the install record's.
        #[arg(long, value_name = "DIR")]
        public: Option<std::path::PathBuf>,
    },
    /// Check every action the page recorded against the keys in its public folder, one JSON line
    /// each; exits 1 if any doesn't verify.
    Verify {
        /// Only actions recorded at or after this RFC 3339 time.
        #[arg(long, value_name = "RFC3339")]
        since: Option<String>,
        /// The page's public folder; by default the install record's, else `~/.config/podio/public`.
        #[arg(long, value_name = "DIR")]
        public: Option<std::path::PathBuf>,
    },
}

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    match verb {
        Verb::Cards { at, no_github } => cards(at.as_deref(), no_github, ctx),
        Verb::Passkeys {
            remove,
            json,
            enroll_code,
        } => crate::web::passkeys(ctx, remove.as_deref(), json, enroll_code).or_else(die),
        Verb::Broker {
            socket,
            peer_uid,
            public,
        } => crate::web::broker::run(
            ctx,
            &crate::web::broker::Args {
                socket,
                peer_uid,
                public,
            },
        )
        .or_else(die),
        Verb::Verify { since, public } => {
            crate::web::verify(ctx, since.as_deref(), public.as_deref()).or_else(die)
        }
    }
}

fn clock_time(s: &str) -> Option<(i64, i64)> {
    let m = CLOCK_TIME.captures(s)?;
    Some((m[1].parse().ok()?, m[2].parse().ok()?))
}

struct Config {
    stale_after: i64,
    merged_window: i64,
    merged_reset: Option<(i64, i64)>,
    zone: super::tz::Zone,
    gate_check: String,
    gate_artifact: String,
    guard: Vec<String>,
    routes: HashMap<String, String>,
    effective: Map<String, Value>,
    errors: Vec<String>,
    /// `<state root>/<scope>`, where a skill decision's snapshots are read from.
    scope_dir: Option<std::path::PathBuf>,
}

/// Each page key through the registry; a malformed one is reported and its default used.
fn config(st: &State) -> Config {
    let mut effective = Map::new();
    let mut errors = Vec::new();
    let mut get = |name: &str| -> Value {
        let r = match settings::resolve(name, None, &st.meta) {
            Ok(r) => r,
            Err(e) => {
                errors.push(e);
                return settings::default_value(name);
            }
        };
        errors.extend(r.problems);
        let v = if r.invalid {
            settings::default_value(name)
        } else {
            r.value
        };
        effective.insert(name.to_string(), v.clone());
        v
    };
    let secs = |v: &Value| match settings::duration(v, false) {
        Some(Span::Secs(n)) => i64::try_from(n).unwrap_or(i64::MAX),
        _ => 86_400,
    };
    let text_of = |v: Value| v.as_str().unwrap_or_default().to_string();
    // Still listed under `config`: categories label cards but no longer decide which items are cards.
    get("page.person");
    let stale_after = secs(&get("page.stale_after"));
    let merged_window = secs(&get("page.merged_window"));
    let merged_reset = get("page.merged_reset").as_str().and_then(clock_time);
    let gate_check = text_of(get("page.gate_check"));
    let gate_artifact = text_of(get("page.gate_artifact"));
    let mut names: Vec<&String> = st
        .meta
        .get("domains")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::keys)
        .collect();
    names.sort();
    let routes = names
        .into_iter()
        .filter_map(|d| {
            let t = get(&format!("domains.{d}.prs"));
            t.as_str().map(|t| (d.clone(), t.to_string()))
        })
        .collect();
    Config {
        stale_after,
        merged_window,
        merged_reset,
        zone: super::tz::Zone::of(st),
        gate_check,
        gate_artifact,
        guard: guarded(st),
        routes,
        effective,
        errors,
        scope_dir: None,
    }
}

/// Classes only the person merges: `protected` and `guarded` always, as the standing approvals
/// reserve them whatever a repo's gate requires, plus any the store still lists under `guard`.
pub(crate) fn guarded(st: &State) -> Vec<String> {
    let mut g: Vec<String> = ["protected", "guarded"].map(String::from).to_vec();
    for c in st
        .meta
        .get("guard")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !g.iter().any(|x| x == c) {
            g.push(c.to_string());
        }
    }
    g
}

/// Whether no one but the person may merge this PR's class: guarded, given approvals by garita,
/// or unknown. A PR podio has no record of counts as unknown, and so does one without a verdict of
/// the page's own for `head`.
pub(crate) fn class_needs_person(st: &State, pr: Option<&Value>, head: &str) -> bool {
    needs_person_with(&guarded(st), pr, head)
}

fn needs_person_with(guard: &[String], pr: Option<&Value>, head: &str) -> bool {
    let Some(pr) = pr.filter(|p| by_page(p, head)) else {
        return true;
    };
    let classes: Vec<&str> = ["class", "user_class"]
        .iter()
        .filter_map(|k| text(pr, k))
        .collect();
    let approvals = pr
        .get("garita")
        .and_then(|g| g.get("approvals"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    classes.is_empty()
        || classes.contains(&"unknown")
        || classes.iter().any(|c| guard.iter().any(|g| g == c))
        || approvals > 0.0
}

/// Whether the recorded verdict was given for a head other than `head`, or not to the page.
fn outdated(pr: &Value, head: &str) -> bool {
    is_set(pr["garita"].get("head")) && !by_page(pr, head)
}

/// What a card says of a class that doesn't count for its head.
fn verdict_note(pr: &Value, head: &str) -> Option<String> {
    let class = ["user_class", "class"]
        .iter()
        .find_map(|k| text(pr, k).filter(|c| !c.is_empty() && *c != "unknown"))?;
    if by_page(pr, head) {
        return None;
    }
    let why = if counts(pr, head) {
        let by = text(&pr["garita"], "by").unwrap_or("an earlier version");
        format!(
            "The page has no verdict of its own for this head yet: {class} was recorded by {by}."
        )
    } else if let Some(was) = text(&pr["garita"], "head") {
        let was = was.get(..7).unwrap_or(was);
        format!("The verdict ({class}) is out of date: it was given for {was}, not this head.")
    } else if text(&pr["garita"], "source") == Some("domain") {
        format!("No garita verdict: {class} is the domain's own word.")
    } else {
        format!("No garita verdict for this head: {class} was recorded without one.")
    };
    Some(format!("{why} This PR is yours to approve."))
}

/// What `check` adds to a card whose PR has moved past its pinned head: its verdict is for the old one.
pub(crate) fn moved_note(check: &Value) -> Option<String> {
    let to = check["blocked"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find_map(|b| b.strip_prefix("head moved to "))?;
    Some(format!(
        "The verdict is out of date: the PR has moved to {to}. This PR is yours to approve."
    ))
}

fn class_shown<'a>(pr: &'a Value, head: &str) -> Option<&'a str> {
    if outdated(pr, head) {
        return None;
    }
    ["user_class", "class"]
        .iter()
        .find_map(|k| text(pr, k).filter(|c| !c.is_empty()))
}

/// The class a card at `head` shows for the PR `url`: `unknown` for one with no row, no class or
/// no verdict of the page's own for that head, which is what merging it would record.
pub(crate) fn class_of<'a>(st: &'a State, url: &str, head: &str) -> &'a str {
    st.list(Collection::Prs)
        .iter()
        .find(|p| text(p, "url") == Some(url))
        .and_then(|p| class_shown(p, head))
        .unwrap_or("unknown")
}

/// A merge todo's PR as the person's Merge card: the todo's words, the pinned head and how the
/// todo stands with GitHub (queued, auto-merge, awaiting); the page server adds what GitHub says.
fn merge_card(
    scan: &mut Scan<'_>,
    row: &Pr<'_>,
    t: &Value,
    owner: Option<String>,
    since: Option<i64>,
) {
    let id = py_str(t.get("id"));
    let subject = format!("todo:{id}");
    let version = text(t, "edited")
        .or_else(|| text(t, "since"))
        .unwrap_or_default();
    let m = t.get("merge").cloned().unwrap_or(Value::Null);
    let head = text(&m, "head").unwrap_or_default();
    let mut card = Map::new();
    card.insert("id".into(), Value::Null);
    card.insert("subject".into(), json!(subject));
    card.insert("version".into(), json!(version));
    card.insert("kind".into(), json!("merge"));
    card.insert("category".into(), json!("merge"));
    card.insert("todo".into(), t.get("id").cloned().unwrap_or(Value::Null));
    card.insert(
        "title".into(),
        t.get("title").cloned().unwrap_or(Value::Null),
    );
    card.insert("url".into(), json!(row.url));
    card.insert("head".into(), json!(head));
    card.insert("domain".into(), json!(owner));
    card.insert("since".into(), json!(since.map(clock::iso)));
    for k in ["why", "what", "steps", "links", "notes", "urgent", "gates"] {
        if let Some(v) = t.get(k).filter(|v| is_set(Some(v))) {
            card.insert(k.into(), v.clone());
        }
    }
    card.insert(
        "class".into(),
        json!(row.doc.and_then(|p| {
            if outdated(p, head) {
                Some("unknown")
            } else {
                class_shown(p, head)
            }
        })),
    );
    if let Some(note) = row.doc.and_then(|p| verdict_note(p, head)) {
        card.insert("verdict_note".into(), json!(note));
    }
    card.insert(
        "override_ok".into(),
        json!(!needs_person_with(&scan.cfg.guard, row.doc, head)),
    );
    let button = if is_set(m.get("approve_only")) {
        "approve"
    } else {
        "merge"
    };
    let at = format!("{version}:{head}");
    card.insert("merge".into(), m);
    card.insert("actions".into(), json!([button, "done", "skip", "note"]));
    scan.card(card, Some(&at), &Value::Null);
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

pub(crate) fn pr_subject(url: &str) -> String {
    pr_parts(url).map_or_else(
        || format!("pr:{url}"),
        |(o, r, n)| format!("pr:{o}/{r}#{n}"),
    )
}

/// What `requests` reads, as GraphQL fields of a pull request; `gh pr view` offers none of it.
/// Every query that asks about changes requested uses this. A comment or a new review request
/// after a review leaves that review standing here, as it does not in `latestReviews`.
pub(crate) const REVIEW_FIELDS: &str = "reviewDecision latestOpinionatedReviews(first:100,writersOnly:true){nodes{id state author{__typename login}} pageInfo{hasNextPage}}";

/// A request for changes that still stands on a PR.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Request {
    pub id: String,
    pub login: String,
}

impl Request {
    /// How a button's list, and the body it sends, names this one request.
    pub(crate) fn named(&self) -> String {
        format!("changes requested by {} [{}]", self.login, self.id)
    }
}

/// The requests for changes standing on a PR read with `REVIEW_FIELDS`: each from a person who may
/// write to the repo, until they approve or it is dismissed, whatever the head. A bot's counts only
/// while GitHub's own decision asks for changes, which always counts. An error when the reviews
/// weren't read, which is never the same as none.
pub(crate) fn requests(pr: &Value) -> Result<Vec<Request>, String> {
    let reviews = &pr["latestOpinionatedReviews"];
    let decided = text(pr, "reviewDecision") == Some("CHANGES_REQUESTED");
    let nodes = reviews["nodes"]
        .as_array()
        .filter(|_| reviews["pageInfo"]["hasNextPage"] != true)
        .ok_or_else(|| {
            let why = text(pr, "reviewsError").filter(|w| !w.is_empty());
            why.map_or(REVIEWS_UNREAD.into(), |w| format!("{REVIEWS_UNREAD}: {w}"))
        })?;
    let mut found: Vec<Request> = nodes
        .iter()
        .filter(|r| r["state"] == "CHANGES_REQUESTED")
        .filter(|r| decided || r["author"]["__typename"] != "Bot")
        .map(|r| Request {
            id: text(r, "id").unwrap_or("?").to_string(),
            login: text(&r["author"], "login")
                .unwrap_or("a reviewer")
                .to_string(),
        })
        .collect();
    if decided && found.is_empty() {
        found.push(Request {
            id: "decision".into(),
            login: "a reviewer".into(),
        });
    }
    Ok(found)
}

pub(crate) const REVIEWS_UNREAD: &str = "GitHub's reviews couldn't be read";

/// One GraphQL call for every PR, aliased `p0`, `p1`, ...: state, head and the gate check runs on it.
fn live(urls: &[String], check: &str) -> Result<Vec<Option<Value>>, String> {
    let name = Value::String(check.to_string()).to_string();
    let mut q = String::from("query{");
    for (i, url) in urls.iter().enumerate() {
        let (owner, repo, number) = pr_parts(url).ok_or("not a PR url")?;
        let _ = write!(
            q,
            "p{i}:repository(owner:\"{owner}\",name:\"{repo}\"){{pullRequest(number:{number}){{state mergedAt headRefOid {REVIEW_FIELDS} commits(last:1){{nodes{{commit{{oid committedDate checkSuites(first:20){{nodes{{workflowRun{{databaseId}} checkRuns(first:10,filterBy:{{checkName:{name}}}){{nodes{{name conclusion summary text detailsUrl}}}}}}}}}}}}}}}}}}",
        );
    }
    q.push('}');
    let (ok, stdout, stderr) = gh_read(&["api", "graphql", "-f", &format!("query={q}")]);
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
    let (ok, _, _) = gh_read(&["run", "download", &id, "-R", repo, "-n", name, "-D", &dir_s]);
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

/// The gate's verdict on the PR's exact head, from the last check run named `page.gate_check` on it.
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

/// The digest of PRs agents merged under the protected carve-out since `from`, newest first.
fn agent_merged(st: &State, from: i64, now: i64) -> Vec<Value> {
    let mut rows: Vec<(i64, Value)> = st
        .list(Collection::Prs)
        .iter()
        .filter_map(|p| {
            let m = p.get("agent_merge").filter(|m| m["state"] != "merging")?;
            let at = epoch(m.get("at")).filter(|t| *t >= from && *t <= now)?;
            let head = text(m, "head").unwrap_or_default();
            Some((
                at,
                json!({"subject": pr_subject(text(p, "url").unwrap_or_default()),
                    "url": p.get("url"), "title": m.get("title").or_else(|| p.get("title")),
                    "reviewer": m.get("reviewer"), "head": head.get(..7).unwrap_or(head),
                    "files_class": m.get("files_class"), "at": clock::iso(at)}),
            ))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    rows.into_iter().map(|(_, v)| v).collect()
}

fn epoch(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_str).and_then(clock::parse)
}

/// When each item last changed by `now`, from the event log: `pr:<url>`, `todo:<id>`, `decision:<id>`.
fn progress(marks: &[(String, Option<String>, String)], now: i64) -> HashMap<String, i64> {
    let mut m: HashMap<String, i64> = HashMap::new();
    for (kind, key, ts) in marks {
        let Some((item, _)) = kind.split_once('.') else {
            continue;
        };
        if !matches!(item, "pr" | "todo" | "decision") {
            continue;
        }
        let (Some(key), Some(t)) = (key.as_deref(), clock::parse(ts)) else {
            continue;
        };
        if t > now {
            continue;
        }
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
        return PERSON.iter().copied().find(|k| *k == c);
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
    /// The cards as their ids were made, kept in a debug build to check nothing was added since.
    made: Vec<Value>,
    merged: Vec<(i64, Value)>,
    domains: Vec<(Value, Vec<Value>)>,
    merged_from: i64,
    reviews: Reviews<'a>,
    /// Why a PR's review couldn't be read: no card is shown or acted on without it.
    unread: Option<String>,
}

/// A state and the PR reviews that go with it: what a card is made from. In a write both come from
/// the write's own transaction.
#[derive(Clone, Copy)]
pub(crate) struct Seen<'a> {
    pub st: &'a State,
    pub reviews: Reviews<'a>,
    /// Told each thing a card was made from, so a write through a broker is refused if any changed.
    pub rely: &'a dyn Fn(Relied),
}

impl Seen<'_> {
    /// Relies on every record and setting the PR's cards are made from.
    pub(crate) fn rely_on_pr(&self, url: &str) {
        (self.rely)(Relied::Docs(Collection::Prs, "/url", json!(url)));
        (self.rely)(Relied::Docs(Collection::Todos, "/merge/url", json!(url)));
        (self.rely)(Relied::Meta("domains"));
        (self.rely)(Relied::Meta("guard"));
        (self.rely)(Relied::Meta("page"));
    }

    /// Relies on the record a subject names, and on its PR's when it has one.
    fn rely_on(&self, subject: &str) {
        let (coll, id) = match subject.split_once(':') {
            Some(("todo", id)) => (Collection::Todos, id),
            Some(("decision", id)) => (Collection::Decisions, id),
            _ => return,
        };
        let docs = self.st.list(coll).iter();
        for d in docs.filter(|d| py_str(d.get("id")) == id) {
            (self.rely)(Relied::Docs(coll, "/id", d["id"].clone()));
            if let Some(url) = d.pointer("/merge/url").and_then(Value::as_str) {
                self.rely_on_pr(url);
            }
        }
    }
}

/// Reads the latest review of the PR at a URL, as its card shows it.
pub(crate) type Reviews<'a> = &'a dyn Fn(&str) -> Result<Option<Value>, String>;

/// The latest `pr.review` of the PR `url`, read through `last`, as its card shows it; none when its
/// reviewer owns or has owned the PR.
pub(crate) fn review_of(
    st: &State,
    last: podio_state::LastEvent<'_>,
    url: &str,
) -> Result<Option<Value>, String> {
    let ev = last("pr.review", url).map_err(|e| e.to_string())?;
    let prs = st.list(Collection::Prs);
    let pr = prs.iter().find(|p| text(p, "url") == Some(url));
    let ev = ev.filter(|ev| not_independent(&ev.actor, pr.unwrap_or(&Value::Null)).is_none());
    Ok(ev.map(|ev| {
        let p = &ev.payload;
        json!({"reviewer": p.get("reviewer").cloned().unwrap_or_else(|| json!(ev.actor)),
            "verdict": p["verdict"], "findings": p["findings"], "head": p["head"],
            "at": p.get("at").cloned().unwrap_or_else(|| json!(ev.ts))})
    }))
}

impl Scan<'_> {
    /// Adds a finished card under its id. Every card with an action is made here, for the page and
    /// for an action's check alike, so both compute one id over one content.
    fn card(&mut self, mut card: Map<String, Value>, version: Option<&str>, more: &Value) {
        if matches!(card["kind"].as_str(), Some("merge" | "gate")) {
            match (self.reviews)(card["url"].as_str().unwrap_or_default()) {
                Ok(Some(r)) => {
                    card.insert("review".into(), r);
                }
                Ok(None) => {}
                Err(e) => self.unread = Some(e),
            }
        }
        let subject = py_str(card.get("subject"));
        card["id"] = json!(sealed(&subject, version, &card, more));
        let card = Value::Object(card);
        if cfg!(debug_assertions) {
            self.made.push(card.clone());
        }
        self.cards.push(card);
    }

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
        // An event logged after `now` (a page built for an earlier --at) isn't progress yet.
        let seen = self
            .progress
            .get(&subject)
            .copied()
            .filter(|t| *t <= self.now);
        let last = seen.max(started);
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
        let actions = if subject.starts_with("todo:") {
            json!(["done", "skip", "note"])
        } else {
            json!([])
        };
        card.insert("item".into(), Value::Object(item));
        card.insert("actions".into(), actions);
        let card = Value::Object(card);
        if cfg!(debug_assertions) {
            self.made.push(card.clone());
        }
        self.cards.push(card);
    }
}

fn identity(subject: &str, version: Option<&str>) -> String {
    version.map_or_else(|| subject.to_string(), |v| format!("{subject}@{v}"))
}

/// Card fields no id covers. Each moves without the card asking anything else, and an action
/// reads what it needs of it again itself.
const MOVING: [&str; 7] = [
    "id",
    // What checks and people did so far: a gate, a check or an approval count.
    "gates",
    "gate",
    "reason",
    // Other PRs this one waits on, added once every card is made.
    "waits_on",
    // The age it shows, and the head it was on before.
    "since",
    "repinned_from",
];
/// The parts of a todo's `merge` that record what podio and GitHub did with it, not what it asks.
const MERGE_STATE: [&str; 7] = [
    "queued",
    "auto",
    "awaiting",
    "rate_limited",
    "queue_ejected",
    "auto_off",
    "reset",
];

/// A card's id, `<subject>@<version>:<digest>`: the digest covers everything on the card but
/// `MOVING` and `MERGE_STATE`, so a field added to a card is covered unless it is named there.
/// `more` is what an action agrees to that the card doesn't carry.
fn sealed(subject: &str, version: Option<&str>, card: &Map<String, Value>, more: &Value) -> String {
    let mut bound = card.clone();
    bound.retain(|k, _| !MOVING.contains(&k.as_str()));
    if let Some(m) = bound.get_mut("merge").and_then(Value::as_object_mut) {
        m.retain(|k, _| !MERGE_STATE.contains(&k.as_str()));
        // Merging a PR with no row records it as `unknown`, which is what no row means.
        if bound["class"].is_null() {
            bound["class"] = json!("unknown");
        }
    }
    // A note left on the page is the person's own, not something the card tells them.
    if let Some(notes) = bound.get_mut("notes").and_then(Value::as_array_mut) {
        notes.retain(|n| n["via"] != "page");
        if notes.is_empty() {
            bound.shift_remove("notes");
        }
    }
    // When the review was made isn't shown.
    if let Some(review) = bound.get_mut("review").and_then(Value::as_object_mut) {
        review.shift_remove("at");
    }
    // Whether a skill's files still match is read again inside the answer's write.
    if let Some(skill) = bound.get_mut("skill").and_then(Value::as_object_mut) {
        skill.shift_remove("unchanged");
    }
    let hash = Sha256::digest(json!([bound, more]).to_string().as_bytes());
    let digest = hash.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    match version {
        Some(v) => format!("{subject}@{v}:{digest}"),
        None => format!("{subject}@{digest}"),
    }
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
            let mut item = json!({"subject": subject, "kind": "pr", "title": title,
                "url": row.url, "domain": owner, "at": clock::iso(at)});
            if let Some(o) = field("overridden") {
                item["overridden"] = o.clone();
            }
            scan.merged.push((at, item));
        }
        return;
    }
    if state == "closed" {
        return;
    }
    let pinned = row
        .todo
        .and_then(|t| t.get("merge"))
        .and_then(|m| text(m, "head"))
        .or_else(|| field("head").and_then(Value::as_str))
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
    let since = epoch(field("added")).or_else(|| row.todo.and_then(|t| epoch(t.get("since"))));
    if let Some(t) = row.todo {
        let since = epoch(t.get("since")).or(since);
        merge_card(scan, row, t, owner, since);
        return;
    }
    let gate = live.map(|l| gate_of(l, &repo, scan.cfg));
    let needs = gate.as_ref().is_some_and(|g| {
        g["status"] == "ok"
            && g["conclusion"] != "SUCCESS"
            && g["needs_person"] == true
            && g["given"] == false
    });
    let short = head.as_deref().map_or("", |h| &h[..h.len().min(7)]);
    let shown = if needs {
        let g = gate.clone().unwrap_or(Value::Null);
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
        Some((
            format!(
                "{} on {short} needs a person (approved {} of {}): {named}",
                scan.cfg.gate_check,
                g["approved"].as_u64().unwrap_or(0),
                g["approvals"].as_u64().unwrap_or(1).max(1),
            ),
            json!(["review", "approve"]),
        ))
    } else {
        None
    };
    if let Some((reason, actions)) = shown {
        let g = gate.unwrap_or(Value::Null);
        let mut card = Map::new();
        card.insert("id".into(), Value::Null);
        card.insert("subject".into(), json!(subject));
        card.insert("version".into(), json!(head));
        card.insert("kind".into(), json!("gate"));
        let (asked, unread) = match live.map_or(Ok(Vec::new()), requests) {
            Ok(asked) => (asked, None),
            Err(why) => (Vec::new(), Some(why)),
        };
        // No approval goes out unless the reviews can be read, so the card offers none.
        let (reason, actions) = match unread {
            Some(why) => (
                format!("{reason}. It can't be approved yet: {why}"),
                json!(["review"]),
            ),
            None => (reason, actions),
        };
        if !asked.is_empty() {
            let asked: Vec<String> = asked.iter().map(Request::named).collect();
            card.insert("changes_requested".into(), json!(asked));
        }
        card.insert("category".into(), json!("gate"));
        card.insert("title".into(), title);
        card.insert("url".into(), json!(row.url));
        card.insert("head".into(), json!(head));
        if let Some(r) = repinned_from {
            card.insert("repinned_from".into(), json!(r));
        }
        card.insert("domain".into(), json!(owner));
        card.insert("since".into(), json!(since.map(clock::iso)));
        card.insert("reason".into(), json!(reason));
        card.insert("requires".into(), g["requires"].clone());
        card.insert("setting".into(), g["setting"].clone());
        card.insert("gate".into(), g);
        card.insert("actions".into(), actions);
        scan.card(card, head.as_deref(), &Value::Null);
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
    let pushed = repinned_from.as_ref().and_then(|_| {
        live.and_then(|l| l.pointer("/commits/nodes/0/commit"))
            .filter(|c| text(c, "oid") == head.as_deref())
            .and_then(|c| epoch(c.get("committedDate")))
    });
    let started = since.max(pushed);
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
    let policy = kind == "decision" && is_set(doc.get("policy"));
    let cat = if policy {
        Some("policy")
    } else {
        category(doc)
    };
    let since = epoch(doc.get("since"));
    let mut card = Map::new();
    card.insert("id".into(), Value::Null);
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
        "size",
        "due",
        "notes",
    ] {
        if let Some(v) = doc.get(k).filter(|v| is_set(Some(v))) {
            card.insert(k.into(), v.clone());
        }
    }
    if doc.get("page") == Some(&Value::Bool(false)) {
        card.insert("page".into(), json!(false));
    }
    if let Some(facts) = policy
        .then(|| crate::skill::card_facts(doc, scan.cfg.scope_dir.as_deref()))
        .flatten()
    {
        card.remove("what");
        card.insert("skill".into(), facts);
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
    let policy = json!(doc.get("policy"));
    scan.card(card, version.as_deref(), &policy);
}

/// Which PRs a Merge card may be for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prs {
    /// Open ones, as the page shows it.
    Open,
    /// Merged and closed ones too: for an action recording that it merged the PR.
    Any,
}

/// A todo's or decision's card as `build` makes it, from a state alone: what an action compares
/// inside the write it is about to make. None when the page would show no such card.
pub(crate) fn store_card(
    seen: &Seen<'_>,
    scope: &str,
    subject: &str,
    prs: Prs,
) -> Result<Option<Value>, String> {
    seen.rely_on(subject);
    let Seen { st, reviews, .. } = *seen;
    let mut cfg = config(st);
    cfg.scope_dir = crate::paths::state_root().ok().map(|r| r.join(scope));
    let mut scan = Scan {
        cfg: &cfg,
        now: clock::now_secs(),
        progress: HashMap::new(),
        cards: Vec::new(),
        made: Vec::new(),
        merged: Vec::new(),
        domains: Vec::new(),
        merged_from: 0,
        reviews,
        unread: None,
    };
    scan_one(&mut scan, st, subject, prs);
    match scan.unread {
        Some(e) => Err(e),
        None => Ok(scan.cards.pop()),
    }
}

fn scan_one(scan: &mut Scan<'_>, st: &State, subject: &str, prs: Prs) -> Option<()> {
    let (kind, id) = subject.split_once(':')?;
    let named = |d: &Value| py_str(d.get("id")) == id;
    match kind {
        "todo" => {
            let todos = st.list(Collection::Todos);
            let t = todos.iter().find(|t| named(t) && todo_open(t))?;
            if !is_set(t.get("merge")) {
                record_item(scan, t, kind);
            } else if prs == Prs::Any {
                // This todo's own card, though the page shows only the first one open for a PR.
                let url = t.get("merge").and_then(|m| text(m, "url"))?;
                let prs = st.list(Collection::Prs);
                let row = Pr {
                    url: url.to_string(),
                    doc: prs.iter().find(|p| text(p, "url") == Some(url)),
                    todo: Some(t),
                };
                pr_item(scan, &row, Some(&json!({"state": "OPEN"})), false);
            } else {
                let rows = pr_rows(st);
                let row = rows
                    .iter()
                    .find(|r| r.todo.is_some_and(|x| std::ptr::eq(x, t)))?;
                pr_item(scan, row, None, false);
            }
        }
        "decision" => {
            let d = st
                .list(Collection::Decisions)
                .iter()
                .find(|d| named(d) && !is_set(d.get("superseded")) && !settled(d))?;
            record_item(scan, d, kind);
        }
        _ => {}
    }
    Some(())
}

/// What the store gives a gate card, whose verdict is GitHub's: whether its PR still makes one,
/// and the title, domain and review it is shown with.
pub(crate) fn gate_facts(seen: &Seen<'_>, subject: &str) -> Result<Value, String> {
    let Seen { st, reviews, .. } = *seen;
    let cfg = config(st);
    let rows = pr_rows(st);
    let Some(r) = rows.iter().find(|r| pr_subject(&r.url) == subject) else {
        return Ok(Value::Null);
    };
    seen.rely_on_pr(&r.url);
    let field = |k: &str| r.doc.and_then(|d| d.get(k));
    let state = field("state").and_then(Value::as_str);
    let over = matches!(state, Some("merged" | "closed"));
    Ok(
        json!({"title": field("title"), "over": over, "todo": r.todo.is_some(),
        "owner": cfg.route(field("domain").and_then(Value::as_str)), "review": reviews(&r.url)?}),
    )
}

fn merged_from(cfg: &Config, now: i64) -> i64 {
    match cfg.merged_reset {
        Some((h, m)) => cfg.zone.last_at(h, m, now),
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
    if let Ok(scope) = ctx.scope() {
        super::github::read_as_scope(scope);
    }
    let github = if no_github { Github::Off } else { Github::Live };
    out(&build(&store, now, github)?);
    Ok(())
}

/// GitHub reads kept between builds, so a page server reads GitHub at most once per interval.
#[derive(Debug, Default)]
pub(crate) struct LiveCache {
    at: Option<i64>,
    every: i64,
    urls: Vec<String>,
    check: String,
    lives: Vec<Option<Value>>,
}

impl LiveCache {
    pub(crate) fn new(every: i64) -> Self {
        LiveCache {
            every,
            ..LiveCache::default()
        }
    }

    pub(crate) fn every(mut self, every: i64) -> Self {
        self.every = every;
        self
    }

    pub(crate) fn invalidate(&mut self) {
        self.at = None;
    }

    fn get(
        &mut self,
        urls: &[String],
        check: &str,
        now: i64,
    ) -> Result<Vec<Option<Value>>, String> {
        let fresh = self.at.is_some_and(|t| now >= t && now - t < self.every);
        if fresh && self.urls == urls && self.check == check {
            return Ok(self.lives.clone());
        }
        let lives = live(urls, check)?;
        *self = LiveCache {
            at: Some(now),
            every: self.every,
            urls: urls.to_vec(),
            check: check.to_string(),
            lives: lives.clone(),
        };
        Ok(lives)
    }
}

#[derive(Debug)]
pub(crate) enum Github<'a> {
    Off,
    /// Not read because the token's rate limit is under `build.github_reserve_percent`.
    Paused,
    Live,
    Cached(&'a mut LiveCache),
}

/// The `page cards` document for the store as it stands at `now`.
pub(crate) fn build(store: &podio_state::Store, now: i64, gh_mode: Github<'_>) -> Res<Value> {
    let st = store.read()?;
    build_from(store, &st, now, gh_mode)
}

/// `build` over a state the caller already read from `store`.
pub(crate) fn build_from(
    store: &podio_state::Store,
    st: &podio_state::State,
    now: i64,
    mut gh_mode: Github<'_>,
) -> Res<Value> {
    let marks = store.marks(&["pr", "todo", "decision"])?;
    let mut cfg = config(st);
    cfg.scope_dir = crate::paths::state_root()
        .ok()
        .map(|r| r.join(store.scope()));
    let rows = pr_rows(st);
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
    let mut github = match gh_mode {
        Github::Paused => json!({"status": "off", "paused": "rate limit"}),
        _ => json!({"status": "off"}),
    };
    let mut lives: Vec<Option<Value>> = Vec::new();
    if !matches!(gh_mode, Github::Off | Github::Paused) {
        if open.is_empty() {
            github = json!({"status": "ok", "prs": 0});
        } else {
            let got = match &mut gh_mode {
                Github::Cached(cache) => cache.get(&open, &cfg.gate_check, now),
                _ => live(&open, &cfg.gate_check),
            };
            match got {
                Ok(l) => {
                    github = json!({"status": "ok", "prs": open.len()});
                    lives = l;
                }
                Err(reason) => github = json!({"status": "unavailable", "reason": reason}),
            }
        }
    }
    let github_ok = github["status"] == "ok";
    let reviews = |url: &str| review_of(st, &|kind, key| store.last_event(kind, key), url);
    let mut scan = Scan {
        reviews: &reviews,
        unread: None,
        cfg: &cfg,
        now,
        progress: progress(&marks, now),
        cards: Vec::new(),
        made: Vec::new(),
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
    if let Some(e) = scan.unread.take() {
        return die(format!("can't read the PRs' reviews: {e}"));
    }
    for c in scan.cards.iter_mut().filter(|c| c["kind"] == "merge") {
        let waits = waits_on(st, text(c, "url").unwrap_or_default(), now);
        if !waits.is_empty() {
            c["waits_on"] = json!(waits);
        }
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
    debug_assert_eq!(
        crate::web::uncovered(&json!(scan.made), &json!(scan.cards)),
        Vec::<String>::new(),
        "fields no card id covers and ADDED doesn't name"
    );
    let mut merged = std::mem::take(&mut scan.merged);
    merged.sort_by(|a, b| b.0.cmp(&a.0));
    let agent_merged = agent_merged(st, scan.merged_from, now);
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
    if !agent_merged.is_empty() {
        o.insert("agent_merged".into(), Value::Array(agent_merged));
    }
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
    Ok(Value::Object(o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passkey_id_may_start_with_a_dash() {
        use clap::CommandFactory;
        let m = crate::Cli::command()
            .try_get_matches_from(["podio", "page", "passkeys", "--remove", "-Tq3x"])
            .unwrap();
        let (_, page) = m.subcommand().unwrap();
        let (_, passkeys) = page.subcommand().unwrap();
        assert_eq!(
            passkeys.get_one::<String>("remove").map(String::as_str),
            Some("-Tq3x")
        );
    }

    #[test]
    fn clock_times() {
        assert_eq!(clock_time("00:00"), Some((0, 0)));
        assert_eq!(clock_time("24:00"), None);
    }

    fn bare(st: &State) -> Seen<'_> {
        Seen {
            st,
            reviews: &|_| Ok(None),
            rely: &|_| {},
        }
    }

    /// What a write that checks the subject's card names as seen.
    fn relied(st: &State, subject: &str) -> Vec<Value> {
        let all = std::cell::RefCell::new(Vec::new());
        let seen = Seen {
            rely: &|on| all.borrow_mut().push(on.to_wire(st)),
            ..bare(st)
        };
        store_card(&seen, "t", subject, Prs::Open).unwrap();
        all.into_inner()
    }

    fn id_of(st: &State, subject: &str) -> String {
        let c = store_card(&bare(st), "t", subject, Prs::Open)
            .unwrap()
            .unwrap();
        c["id"].as_str().unwrap().to_string()
    }

    #[test]
    fn a_cards_id_moves_with_each_thing_it_asks() {
        let url = "https://github.com/o/r/pull/7";
        let mut st = State::default();
        st.list_mut(Collection::Decisions)
            .push(json!({"id": 1, "title": "Q", "what": "w",
            "why": "y", "recommendation": "yes", "replies": ["yes"], "since": "s", "edited": "e"}));
        st.list_mut(Collection::Todos)
            .push(json!({"id": 2, "title": "T", "since": "s"}));
        st.list_mut(Collection::Todos)
            .push(json!({"id": 3, "title": "M", "since": "s",
            "merge": {"url": url, "head": "a"}}));
        st.list_mut(Collection::Prs)
            .push(json!({"url": url, "class": "standard", "domain": "api",
                "garita": {"source": "matched", "head": "a", "by": "kit/page"}}));
        let coll = |s: &str| match s {
            "decision:1" => (Collection::Decisions, 0),
            "todo:2" => (Collection::Todos, 0),
            "todo:3" => (Collection::Todos, 1),
            _ => (Collection::Prs, 0),
        };
        let cases = [
            ("decision:1", "title", json!("Q2")),
            ("decision:1", "what", json!("w2")),
            ("decision:1", "why", json!("y2")),
            ("decision:1", "recommendation", json!("no")),
            ("decision:1", "replies", json!(["yes", "no"])),
            ("decision:1", "links", json!([{"label": "l", "url": "u"}])),
            ("decision:1", "policy", json!({"key": "k", "to": 1})),
            ("decision:1", "page", json!(false)),
            ("todo:2", "steps", json!(["rm it"])),
            ("todo:2", "due", json!("2026-12-31T00:00:00+00:00")),
            ("todo:2", "domain", json!("web")),
            ("todo:2", "accept", json!({"record": "a.md"})),
            ("todo:2", "apply", json!({"sha256": "b"})),
            ("todo:2", "notes", json!([{"via": "chat", "text": "n"}])),
            ("todo:3", "title", json!("M2")),
            ("todo:3", "why", json!("y")),
            ("todo:3", "merge", json!({"url": url, "head": "b"})),
            (
                "todo:3",
                "merge",
                json!({"url": url, "head": "a", "approval_clears": ["ci"]}),
            ),
        ];
        for (subject, key, value) in cases {
            let (c, i) = coll(subject);
            let mut to = st.clone();
            to.list_mut(c)[i][key] = value;
            assert_ne!(id_of(&st, subject), id_of(&to, subject), "{subject} {key}");
            assert_ne!(
                relied(&st, subject),
                relied(&to, subject),
                "{subject} {key}"
            );
            to.list_mut(c)[i] = st.list(c)[i].clone();
            assert_eq!(id_of(&st, subject), id_of(&to, subject), "{subject} {key}");
        }
        let mut guarded = st.clone();
        guarded.list_mut(Collection::Prs)[0]["class"] = json!("guarded");
        assert_ne!(id_of(&st, "todo:3"), id_of(&guarded, "todo:3"));
        assert_ne!(relied(&st, "todo:3"), relied(&guarded, "todo:3"));
        for (key, value) in [
            ("guard", json!(["standard"])),
            ("domains", json!({"api": {"prs": "web"}})),
        ] {
            let mut to = st.clone();
            to.meta.insert(key.into(), value);
            assert_ne!(id_of(&st, "todo:3"), id_of(&to, "todo:3"), "{key}");
            assert_ne!(relied(&st, "todo:3"), relied(&to, "todo:3"), "{key}");
        }
    }

    #[test]
    fn a_cards_id_holds_while_only_checks_queues_and_the_persons_notes_move() {
        let url = "https://github.com/o/r/pull/7";
        let mut st = State::default();
        st.list_mut(Collection::Todos)
            .push(json!({"id": 3, "title": "M", "since": "s",
            "merge": {"url": url, "head": "a"}}));
        let id = id_of(&st, "todo:3");
        st.list_mut(Collection::Prs)
            .push(json!({"url": url, "class": "unknown", "title": "x", "head": "a"}));
        assert_eq!(id, id_of(&st, "todo:3"), "a PR recorded as unknown");
        let t = &mut st.list_mut(Collection::Todos)[0];
        t["gates"] = json!({"bot": {"state": "pending"}});
        t["merge_check"] = json!({"ok": true});
        t["notes"] = json!([{"via": "page", "text": "mine"}]);
        for k in MERGE_STATE {
            t["merge"][k] = json!({"head": "a", "at": "now"});
        }
        assert_eq!(id, id_of(&st, "todo:3"));
        st.list_mut(Collection::Prs)[0]["state"] = json!("merged");
        let at = |prs| store_card(&bare(&st), "t", "todo:3", prs).unwrap();
        assert!(at(Prs::Open).is_none());
        assert_eq!(at(Prs::Any).unwrap()["id"], id.as_str());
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
