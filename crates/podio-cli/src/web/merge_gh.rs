//! What the page reads from and asks of GitHub to merge a PR: its requirements at the pinned head,
//! the repo's merge method and strategy, whether the merging login can bypass the repo's rules,
//! and the merge itself. Every call runs `gh` as central's login.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use regex::{Regex, RegexBuilder};
use serde_json::{json, Map, Value};

use super::fell::Cause;
use crate::records::clock;
use crate::records::common::{py_str, text};
use crate::records::github::{approval_checks, gh, gh_read, glob, merge_page};
use crate::records::page::{Request, REVIEW_FIELDS};
use crate::records::ratelimit;
use crate::records::ready::{check_name, check_state, clears_on_approval, latest_checks};

const MERGE_TIMEOUT: Duration = Duration::from_secs(120);
const VIA_TTL: i64 = 6 * 3600;
const BYPASS_TTL: i64 = 6 * 3600;
const RULES_TTL: i64 = 3600;
const RULESETS_MAX: usize = 10;
pub(super) const FILES_SHOWN: usize = 100;
const DIFF_MAX_BYTES: usize = 200_000;
const DIFF_MAX_LINES: usize = 400;
const RED: [&str; 5] = [
    "FAILURE",
    "ERROR",
    "TIMED_OUT",
    "CANCELLED",
    "ACTION_REQUIRED",
];

pub(super) static MERGE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^https://github\.com/([A-Za-z0-9](?:[A-Za-z0-9-]{0,38}))/([A-Za-z0-9._-]{1,100})/pull/([1-9][0-9]{0,9})$",
    )
    .expect("pattern compiles")
});
pub(super) static SHA40: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{40}$").expect("pattern compiles"));
static RUN_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/actions/runs/([0-9]+)").expect("pattern compiles"));
static JOB_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"/actions/runs/([0-9]+)/job/([0-9]+)").expect("pattern compiles"));
/// GitHub won't turn auto-merge on for a PR that can merge now; the watch merges it instead.
pub(super) static CLEAN_STATUS: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"clean status|is in clean")
        .case_insensitive(true)
        .build()
        .expect("pattern compiles")
});

const MERGE_STATE_QUERY: &str = "query($owner: String!, $name: String!, $n: Int!) {
  repository(owner: $owner, name: $name) { pullRequest(number: $n) {
    state headRefOid isInMergeQueue mergeCommit { oid } autoMergeRequest { enabledAt } } } }";
const REMOVAL_QUERY: &str = "query($owner: String!, $name: String!, $n: Int!) {
  repository(owner: $owner, name: $name) { pullRequest(number: $n) {
    timelineItems(itemTypes: [REMOVED_FROM_MERGE_QUEUE_EVENT], last: 1) { nodes { ... on RemovedFromMergeQueueEvent { reason } } } } } }";

/// `owner/repo` and the number of a PR URL.
pub(super) fn repo_of(url: &str) -> Option<(String, String)> {
    let m = MERGE_URL.captures(url)?;
    Some((format!("{}/{}", &m[1], &m[2]), m[3].to_string()))
}

fn gh_long(args: &[&str]) -> (bool, String, String) {
    crate::records::github::gh_long(args, MERGE_TIMEOUT)
}

fn json_of(ok: bool, so: &str) -> Option<Value> {
    ok.then(|| serde_json::from_str::<Value>(so).ok())
        .flatten()
        .filter(|v| !v.is_null())
}

/// The login this thread writes to GitHub as, lowercased: the signed-in person's inside their own
/// action, else central's gh login, read once it is known.
pub(super) fn gh_login() -> Option<String> {
    if let Some(me) = crate::records::github::acting_as() {
        return Some(me);
    }
    static ME: Mutex<Option<String>> = Mutex::new(None);
    if let Some(me) = ME.lock().ok().and_then(|m| m.clone()) {
        return Some(me);
    }
    let (ok, so, _) = gh(&["api", "user", "--jq", ".login"]);
    let me = so.trim().to_lowercase();
    if !ok || me.is_empty() {
        return None;
    }
    if let Ok(mut m) = ME.lock() {
        *m = Some(me.clone());
    }
    Some(me)
}

fn lower_login(v: &Value) -> String {
    v.get("login")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_lowercase()
}

/// What GitHub says stands between a PR at `head` and a merge. `blocked` can't be overridden
/// (closed, head moved, conflicts); `waiting` and `failing` can, by an admin. `until_approval`
/// holds the red required checks `page.merge_approval_checks` names while central's approval at
/// `head` is still missing.
#[derive(Debug, Clone, Default)]
pub(super) struct Req {
    pub blocked: Vec<String>,
    pub waiting: Vec<String>,
    pub failing: Vec<String>,
    pub until_approval: Vec<String>,
    pub ok: bool,
    pub pr: Value,
    pub checks: Checks,
    /// The requests for changes standing on the PR.
    pub requests: Vec<Request>,
    /// What `blocked` says first, as a value.
    pub cause: Option<Cause>,
}

/// The required checks alone, at `head`, whatever approval would clear: red ones with the names a
/// clearing pattern may match, running or unreported ones, and what couldn't be read.
#[derive(Debug, Clone, Default)]
pub(super) struct Checks {
    pub red: Vec<RedCheck>,
    pub running: Vec<String>,
    pub unread: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct RedCheck {
    pub name: String,
    pub keys: Vec<String>,
    /// Its entry in `failing` or `until_approval`.
    pub line: String,
}

impl Checks {
    /// Why `refusal` refuses, as a value.
    fn cause(&self, clears: &[String]) -> Cause {
        if !self.unread.is_empty() {
            Cause::Unread
        } else if self.red_names(clears).is_empty() {
            Cause::NotGreen
        } else {
            Cause::Checks
        }
    }

    /// The red required checks no pattern in `clears` matches.
    pub(super) fn red_names(&self, clears: &[String]) -> Vec<String> {
        self.red
            .iter()
            .filter(|r| !r.keys.iter().any(|k| clears.iter().any(|p| glob(p, k))))
            .map(|r| r.name.clone())
            .collect()
    }

    /// Why a merge at this head must not go ahead, if it mustn't: a required check unread, red
    /// and not cleared by `clears`, or (unless GitHub itself waits for green) still running.
    pub(super) fn refusal(&self, clears: &[String], github_waits: bool) -> Option<String> {
        if !self.unread.is_empty() {
            return Some(format!(
                "can't read required checks: {}",
                self.unread.join(", ")
            ));
        }
        let red = self.red_names(clears);
        if !red.is_empty() {
            return Some(format!("checks red: {}", red.join(", ")));
        }
        (!github_waits && !self.running.is_empty())
            .then(|| format!("checks running: {}", self.running.join(", ")))
    }

    /// Why a merge past the red required checks the person `confirmed` must not go ahead: a
    /// required check unread or running, none red, or one red now that they didn't confirm.
    pub(super) fn override_red_refusal(
        &self,
        clears: &[String],
        confirmed: &[String],
    ) -> Option<String> {
        if !self.unread.is_empty() {
            return Some(format!(
                "can't read required checks: {}",
                self.unread.join(", ")
            ));
        }
        if !self.running.is_empty() {
            return Some(format!("checks running: {}", self.running.join(", ")));
        }
        let red = self.red_names(clears);
        if red.is_empty() {
            return Some("no red checks to override; reload the page".into());
        }
        let unconfirmed: Vec<&String> = red.iter().filter(|r| !confirmed.contains(r)).collect();
        (!unconfirmed.is_empty()).then(|| {
            format!(
                "checks red now: {}; you confirmed only {}; reload the page",
                red.join(", "),
                confirmed.join(", ")
            )
        })
    }
}

/// The red-check patterns an approval clears for this PR: the repo's `page.merge_approval_checks`
/// and the todo's own `extra`, none when central wrote the PR (it can't approve it) or its login
/// can't be read, or when nothing is red, so GitHub isn't asked for the repo config.
pub(super) fn approval_clears(url: &str, req: &Req, extra: &[String]) -> Vec<String> {
    if req.checks.red.is_empty() {
        return Vec::new();
    }
    let pr = &req.pr;
    match gh_login() {
        Some(me) if lower_login(&pr["author"]) != me => {
            let mut c = repo_approval_checks(url);
            c.extend(extra.iter().cloned());
            c
        }
        _ => Vec::new(),
    }
}

/// How a requirement someone's request for changes leaves unmet is named, on buttons' lists and in
/// the body they send.
pub(super) const CHANGES: &str = "review (changes requested)";
/// Why an approval whose button didn't say it goes over changes requested isn't posted.
pub(super) const OVER_CHANGES: &str =
    "changes were requested on this PR, so it isn't approved; reload the page";
/// Whether a button's list names every one of `requests`.
fn names_all(named: &[String], requests: &[Request]) -> bool {
    requests.is_empty()
        || named.iter().any(|n| n == CHANGES) && requests.iter().all(|r| named.contains(&r.named()))
}

/// Adds what `requests` needs to a PR read with `gh pr view`; when GitHub doesn't answer, why.
pub(super) fn add_reviews(pr: &mut Value, url: &str) {
    let query = format!("query reviews($owner:String!,$name:String!,$n:Int!){{repository(owner:$owner,name:$name){{pullRequest(number:$n){{{REVIEW_FIELDS}}}}}}}");
    match graphql_or(&query, url) {
        Ok(got) => {
            // A decision either read gives counts.
            if got["reviewDecision"] == "CHANGES_REQUESTED" {
                pr["reviewDecision"] = got["reviewDecision"].clone();
            }
            pr["latestOpinionatedReviews"] = got["latestOpinionatedReviews"].clone();
        }
        Err(e) => pr["reviewsError"] = json!(e),
    }
}

/// How the approval an override posts first is named there.
pub(super) const APPROVAL: &str = "your approval";

impl Req {
    /// Why a PR that isn't blocked can't merge yet, as a value.
    pub(super) fn unmet_cause(&self) -> Cause {
        if !self.requests.is_empty() {
            Cause::Reviews
        } else if !self.checks.unread.is_empty() {
            Cause::Unread
        } else if self.failing.is_empty() {
            Cause::NotGreen
        } else {
            Cause::Checks
        }
    }

    /// All an override at `head` must name: what is unmet, and the approval it would post first.
    pub(super) fn to_name(&self, head: &str) -> Vec<String> {
        let mut all = self.unmet();
        if needs_user_approval(&self.pr, head, gh_login().as_deref()) {
            all.push(APPROVAL.into());
        }
        all.extend(self.requests.iter().map(Request::named));
        all
    }

    /// What an override merges past, in words: the red checks by name, then all else that is unmet.
    pub(super) fn past(&self, red: &[String]) -> Vec<String> {
        let is_red = |u: &String| {
            let mut mine = self.checks.red.iter().filter(|r| red.contains(&r.name));
            mine.any(|r| r.line == *u)
        };
        let rest = self.unmet().into_iter().filter(|u| !is_red(u)).map(|u| {
            if u == CHANGES {
                "changes requested".into()
            } else {
                u
            }
        });
        red.iter().cloned().chain(rest).collect()
    }

    /// Who asked for changes.
    pub(super) fn asked_changes(&self) -> Vec<&str> {
        self.requests.iter().map(|r| r.login.as_str()).collect()
    }

    /// `what` with each request for changes said by who asked, not only that someone did.
    pub(super) fn by_name(&self, what: Vec<String>) -> Vec<String> {
        let by = self.asked_changes();
        what.into_iter()
            .map(|w| {
                if !by.is_empty() && (w == CHANGES || w == "changes requested") {
                    format!("changes requested by {}", by.join(", "))
                } else {
                    w
                }
            })
            .collect()
    }

    /// Who GitHub's own rules make the merge wait for: those whose requests `me` can't answer by
    /// approving. Empty when GitHub lets the PR merge past them.
    pub(super) fn held_by(&self, me: Option<&str>) -> Vec<String> {
        if self.pr["reviewDecision"] != "CHANGES_REQUESTED" {
            return Vec::new();
        }
        let logins = self.requests.iter().map(|r| r.login.clone());
        logins
            .filter(|l| me.is_none_or(|me| !l.eq_ignore_ascii_case(me)))
            .collect()
    }

    /// These requirements for an approval given over the requests in `over`: they no longer count
    /// as red, though the merge still waits while GitHub's own rules hold it. Any other request
    /// leaves them as they are.
    pub(super) fn given_over(mut self, over: &[String]) -> Self {
        if self.requests.is_empty() || !self.requests.iter().all(|r| over.contains(&r.id)) {
            return self;
        }
        self.failing.retain(|f| f != CHANGES);
        let by = self.held_by(None);
        if !by.is_empty() {
            let by = by.join(", ");
            self.waiting.push(format!(
                "review (GitHub waits for {by} to approve, or the review to be dismissed)"
            ));
        }
        self.ok = self.blocked.is_empty() && self.unmet().is_empty();
        self
    }

    pub(super) fn unmet(&self) -> Vec<String> {
        self.waiting
            .iter()
            .chain(&self.failing)
            .chain(&self.until_approval)
            .cloned()
            .collect()
    }
}

/// Where central's login stands on a PR: whether it wrote it, whether it must approve it at the
/// head, and the checks (names or globs) its approval would clear, empty once it approved there.
#[derive(Debug)]
struct Approval {
    own: bool,
    needs: bool,
    clears: Vec<String>,
}

/// The repo's `page.merge_approval_checks`, empty when the repo doesn't let the page merge.
pub(super) fn repo_approval_checks(url: &str) -> Vec<String> {
    repo_of(url)
        .and_then(|(repo, _)| merge_page(&repo).ok())
        .map(|p| approval_checks(&p))
        .unwrap_or_default()
}

/// Whether `me` still owes an approval at `head` that clears a red check `clears` names.
fn owes_clearing_approval(pr: &Value, head: &str, me: &str, clears: &[String]) -> bool {
    !clears.is_empty()
        && lower_login(&pr["author"]) != me
        && !approved_by(pr, head, me)
        && red_checks(pr.get("statusCheckRollup"))
            .iter()
            .any(|c| clears_on_approval(clears, c))
}

pub(super) fn requirements(url: &str, head: &str) -> Req {
    let (ok, so, se) = gh_read(&[
        "pr",
        "view",
        url,
        "--json",
        "url,state,headRefOid,baseRefName,reviewDecision,author,latestReviews,mergeable,mergeStateStatus,statusCheckRollup,additions,deletions,changedFiles,files,title",
    ]);
    let Some(mut pr) = json_of(ok, &so).filter(Value::is_object) else {
        return Req {
            blocked: vec![format!(
                "GitHub: {}",
                if se.is_empty() { "no answer" } else { &se }
            )],
            pr: json!({}),
            cause: Some(read_failed(&se)),
            ..Req::default()
        };
    };
    add_reviews(&mut pr, url);
    let (ok, so, se) = gh_read(&[
        "pr",
        "checks",
        url,
        "--required",
        "--json",
        "name,state,bucket,startedAt",
    ]);
    let classic: Vec<Value> = if so.trim().starts_with('[') {
        serde_json::from_str(&so).unwrap_or_default()
    } else {
        Vec::new()
    };
    let unreadable = classic.is_empty() && !ok && !se.to_lowercase().contains("no required checks");
    let (rules, rules_unread) = match (text(&pr, "url").and_then(repo_of), text(&pr, "baseRefName"))
    {
        (Some((repo, _)), Some(base)) => {
            let r = branch_rules(&repo, base);
            let unread = r.is_none();
            (r, unread)
        }
        _ => (None, true),
    };
    let me = gh_login();
    let own = me
        .as_deref()
        .is_some_and(|me| lower_login(&pr["author"]) == me);
    let needs = needs_user_approval(&pr, head, me.as_deref());
    let clears = match me.as_deref() {
        Some(me) if !own && !red_checks(pr.get("statusCheckRollup")).is_empty() => {
            let clears = repo_approval_checks(url);
            if owes_clearing_approval(&pr, head, me, &clears) {
                clears
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    };
    let who = Approval { own, needs, clears };
    let mut req = assess(pr, head, &classic, unreadable, rules.as_ref(), &who);
    if rules_unread {
        req.waiting
            .push("required checks (couldn't read the branch rules)".into());
        req.checks.unread.push("branch rules".into());
        req.ok = false;
    }
    req
}

/// Which of `checks` (a PR's latest) the branch into `base` requires, by name. `None` when GitHub
/// didn't say, or requires none: then nothing tells an optional check from one that matters.
pub(crate) fn required_of(url: &str, base: &str, checks: &[&Value]) -> Option<Vec<String>> {
    let (repo, _) = repo_of(url)?;
    let rules = branch_rules(&repo, Some(base).filter(|b| !b.is_empty())?)?;
    let (ok, so, se) = gh_read(&["pr", "checks", url, "--required", "--json", "name"]);
    let classic: Vec<Value> = serde_json::from_str(&so).unwrap_or_default();
    if classic.is_empty() && !ok && !se.to_lowercase().contains("no required checks") {
        return None;
    }
    let contexts = rules_of(Some(&rules)).contexts;
    if classic.is_empty() && contexts.is_empty() {
        return None;
    }
    Some(
        checks
            .iter()
            .filter(|c| {
                classic
                    .iter()
                    .any(|r| text(r, "name") == Some(&check_name(c)))
                    || contexts.iter().any(|x| answers(c, x))
            })
            .map(|c| check_name(c))
            .collect(),
    )
}

/// What the branch's rulesets ask of a PR: required check contexts and review rules.
#[derive(Debug, Default, PartialEq)]
struct BranchRules {
    contexts: Vec<String>,
    approvals: i64,
    code_owner: bool,
}

fn rules_of(rules: Option<&Value>) -> BranchRules {
    let mut out = BranchRules::default();
    for r in rules.and_then(Value::as_array).into_iter().flatten() {
        let p = &r["parameters"];
        match text(r, "type") {
            Some("required_status_checks") => {
                for c in p["required_status_checks"].as_array().into_iter().flatten() {
                    if let Some(ctx) = text(c, "context").filter(|x| !x.is_empty()) {
                        if !out.contexts.iter().any(|x| x == ctx) {
                            out.contexts.push(ctx.to_string());
                        }
                    }
                }
            }
            Some("pull_request") => {
                out.approvals = out
                    .approvals
                    .max(p["required_approving_review_count"].as_i64().unwrap_or(0));
                out.code_owner |= p["require_code_owner_review"] == true;
            }
            _ => {}
        }
    }
    out
}

/// The rules GitHub applies to `base` from every ruleset (a JSON array of rules), cached per repo
/// and branch for an hour. None when GitHub can't be read, which caches nothing.
fn branch_rules(repo: &str, base: &str) -> Option<Value> {
    let key = format!("{repo} {base}");
    if let Some(hit) = read_cache("branch-rules.json", RULES_TTL).get(&key) {
        return hit.get("rules").cloned();
    }
    let (ok, so, se) = gh_read(&[
        "api",
        "--paginate",
        &format!("repos/{repo}/rules/branches/{base}?per_page=100"),
    ]);
    let rules: Vec<Value> = if ok {
        let pages: Result<Vec<Value>, _> = serde_json::Deserializer::from_str(&so)
            .into_iter::<Value>()
            .collect();
        pages
            .ok()?
            .into_iter()
            .flat_map(|p| p.as_array().cloned().unwrap_or_default())
            .filter(|r| {
                matches!(
                    text(r, "type"),
                    Some("required_status_checks" | "pull_request")
                )
            })
            .collect()
    } else if se.contains("404") || se.contains("Not Found") {
        Vec::new()
    } else {
        return None;
    };
    let rules = Value::Array(rules);
    let mut u = Map::new();
    u.insert(key, json!({"at": clock::now_secs(), "rules": rules}));
    write_cache("branch-rules.json", RULES_TTL, u);
    Some(rules)
}

/// Whether a rollup check answers a required `context`: its name, or `workflow / name`.
fn answers(c: &Value, context: &str) -> bool {
    let name = check_name(c);
    name == context
        || text(c, "workflowName")
            .filter(|w| !w.is_empty())
            .is_some_and(|w| format!("{w} / {name}") == context)
}

fn check_bucket(c: &Value) -> &'static str {
    match check_state(c).as_str() {
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => "pass",
        "" | "QUEUED" | "IN_PROGRESS" | "PENDING" | "WAITING" | "REQUESTED" | "EXPECTED" => {
            "pending"
        }
        _ => "fail",
    }
}

/// `requirements` from what GitHub answered: the PR (with its check rollup), the checks branch
/// protection requires, the branch's ruleset rules, and whether central's login wrote the PR or
/// must approve it at `head`. A ruleset's code-owner review counts as given only when GitHub says
/// APPROVED, or central approved at `head` and GitHub doesn't hold the merge: whether central owns
/// every changed file isn't checked.
fn assess(
    pr: Value,
    head: &str,
    classic: &[Value],
    unreadable: bool,
    rules: Option<&Value>,
    who: &Approval,
) -> Req {
    let Approval { own, needs, .. } = *who;
    let (mut blocked, mut waiting, mut failing) = (Vec::new(), Vec::new(), Vec::new());
    let mut until_approval = Vec::new();
    let mut cause = None;
    if pr["state"] != "OPEN" {
        cause = Some(Cause::Closed);
        blocked.push(format!("PR {}", py_str(pr.get("state")).to_lowercase()));
    }
    if pr["headRefOid"] != head {
        let at = py_str(pr.get("headRefOid"));
        cause = cause.or(Some(Cause::Moved));
        blocked.push(format!("head moved to {}", at.get(..7).unwrap_or(&at)));
    }
    match text(&pr, "mergeable") {
        Some("CONFLICTING") => {
            cause = cause.or(Some(Cause::Conflicts));
            blocked.push("conflicts".into());
        }
        Some("UNKNOWN") => waiting.push("mergeable (GitHub still computing)".into()),
        _ => {}
    }
    let mut required = Checks::default();
    if unreadable {
        waiting.push("required checks (couldn't read them)".into());
        required.unread.push("branch protection checks".into());
    }
    let mut newest: Vec<&Value> = Vec::new();
    for c in classic {
        let started = |x: &Value| text(x, "startedAt").unwrap_or_default().to_string();
        match newest.iter_mut().find(|n| n["name"] == c["name"]) {
            Some(n) if started(c) >= started(n) => *n = c,
            Some(_) => {}
            None => newest.push(c),
        }
    }
    for c in &newest {
        let name = py_str(c.get("name"));
        match text(c, "bucket") {
            Some("pending") => {
                waiting.push(format!("{name} (pending)"));
                required.running.push(name);
            }
            Some(b @ ("fail" | "cancel")) => {
                let state = text(c, "state").filter(|s| !s.is_empty()).unwrap_or(b);
                let line = format!("{name} ({})", state.to_lowercase());
                required.red.push(RedCheck {
                    name: name.clone(),
                    keys: vec![name.clone()],
                    line: line.clone(),
                });
                if clears_on_approval(&who.clears, c) {
                    until_approval.push(line);
                } else {
                    failing.push(line);
                }
            }
            _ => {}
        }
    }
    let br = rules_of(rules);
    let checks = latest_checks(pr.get("statusCheckRollup"));
    for ctx in &br.contexts {
        if newest.iter().any(|c| c["name"] == ctx.as_str()) {
            continue;
        }
        match checks.iter().find(|c| answers(c, ctx)) {
            None => {
                waiting.push(format!("{ctx} (not reported yet)"));
                required.running.push(ctx.clone());
            }
            Some(c) => match check_bucket(c) {
                "pending" => {
                    waiting.push(format!("{ctx} (pending)"));
                    required.running.push(ctx.clone());
                }
                "fail" => {
                    let line = format!("{ctx} ({})", check_state(c).to_lowercase());
                    let mut keys = vec![ctx.clone(), check_name(c)];
                    if let Some(w) = text(c, "workflowName").filter(|w| !w.is_empty()) {
                        keys.push(format!("{w} / {}", check_name(c)));
                    }
                    required.red.push(RedCheck {
                        name: ctx.clone(),
                        keys,
                        line: line.clone(),
                    });
                    if clears_on_approval(&who.clears, c) || who.clears.iter().any(|p| glob(p, ctx))
                    {
                        until_approval.push(line);
                    } else {
                        failing.push(line);
                    }
                }
                _ => {}
            },
        }
    }
    let requests = crate::records::page::requests(&pr).unwrap_or_else(|why| {
        cause = cause.or(Some(read_failed(&why)));
        blocked.push(why);
        Vec::new()
    });
    let decision = text(&pr, "reviewDecision").unwrap_or_default();
    let merge_state = text(&pr, "mergeStateStatus").unwrap_or_default();
    let held = merge_state == "BLOCKED";
    let review_rule = br.approvals > 0 || br.code_owner;
    match decision {
        _ if !requests.is_empty() => failing.push(CHANGES.into()),
        "APPROVED" => {}
        _ if !(decision == "REVIEW_REQUIRED" || review_rule) || needs => {}
        // GitHub holds nothing back, so no review is owed: a code-owner rule asks for none on paths
        // no one owns. True of the merging login's own PR too, whose review could never come.
        "" if matches!(merge_state, "CLEAN" | "UNSTABLE" | "HAS_HOOKS") => {}
        _ if own => waiting.push(if br.code_owner {
            "review (needs a code owner other than its author)".into()
        } else {
            "review (needs someone other than its author)".into()
        }),
        // The merging login has approved, and a red check alone explains why GitHub blocks it. A
        // review assumed owed here would keep the watch from re-running that check.
        "" if !failing.is_empty() => {}
        _ => waiting.push(if br.code_owner {
            "review (needs a code owner's approval)".into()
        } else {
            "review (needs more approvals)".into()
        }),
    }
    let quiet = blocked.is_empty() && waiting.is_empty() && failing.is_empty();
    if held && !needs && until_approval.is_empty() && quiet {
        let unsettled: Vec<String> = checks
            .iter()
            .filter(|c| check_bucket(c) != "pass")
            .map(|c| check_name(c))
            .collect();
        waiting.push(if unsettled.is_empty() {
            "GitHub says it's blocked: a required review or check".into()
        } else {
            format!(
                "GitHub says it's blocked: one of {}, or a required review",
                unsettled.join(", ")
            )
        });
    }
    let ok =
        blocked.is_empty() && waiting.is_empty() && failing.is_empty() && until_approval.is_empty();
    Req {
        blocked,
        waiting,
        failing,
        until_approval,
        ok,
        pr,
        checks: required,
        requests,
        cause,
    }
}

/// Whether the PR waits on `me` to approve it at `head`: not approved, not `me`'s own, and no
/// approval of `me`'s at `head`. A code-owner review with no required approvals leaves
/// `reviewDecision` empty, so it alone can't tell.
pub(super) fn needs_user_approval(pr: &Value, head: &str, me: Option<&str>) -> bool {
    let Some(me) = me else { return false };
    if pr["reviewDecision"] == "APPROVED" || lower_login(&pr["author"]) == me {
        return false;
    }
    !approved_by(pr, head, me)
}

/// Whether `me` approved at `head`. gh's `latestReviews` leaves `commit.oid` empty, so the REST
/// reviews decide.
fn approved_by(pr: &Value, head: &str, me: &str) -> bool {
    let mine: Vec<&Value> = pr["latestReviews"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| lower_login(&r["author"]) == me && r["state"] == "APPROVED")
        .collect();
    if mine.iter().any(|r| r["commit"]["oid"] == head) {
        return true;
    }
    let Some((repo, number)) = text(pr, "url").and_then(repo_of) else {
        return false;
    };
    if mine.is_empty() {
        return false;
    }
    let (ok, so, _) = gh_read(&[
        "api",
        "--paginate",
        &format!("repos/{repo}/pulls/{number}/reviews?per_page=100"),
        "--jq",
        ".[] | select(.state == \"APPROVED\") | [.user.login, .commit_id] | @tsv",
    ]);
    // Unreadable reviews count as approved: a missed approval only delays a merge, a repeated one re-runs CI.
    !ok || so.lines().any(|l| {
        let mut parts = l.split('\t');
        parts.next().is_some_and(|u| u.to_lowercase() == me) && parts.next_back() == Some(head)
    })
}

const NO_METHOD: &str = "the repo allows no merge method";

/// The first merge method the repo allows, as `gh pr merge`'s flag.
pub(super) fn merge_method(repo: &str) -> Result<&'static str, String> {
    let (ok, so, se) = gh_read(&[
        "repo",
        "view",
        repo,
        "--json",
        "squashMergeAllowed,mergeCommitAllowed,rebaseMergeAllowed",
    ]);
    if !ok {
        return Err(se);
    }
    let allowed: Value = serde_json::from_str(&so).unwrap_or(Value::Null);
    [
        ("squashMergeAllowed", "--squash"),
        ("mergeCommitAllowed", "--merge"),
        ("rebaseMergeAllowed", "--rebase"),
    ]
    .into_iter()
    .find(|(k, _)| allowed[*k] == true)
    .map(|(_, f)| f)
    .ok_or_else(|| NO_METHOD.into())
}

fn cache_file(name: &str) -> Option<PathBuf> {
    crate::paths::cache_root().map(|d| d.join(name))
}

fn read_cache(name: &str, ttl: i64) -> Map<String, Value> {
    let now = clock::now_secs();
    cache_file(name)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Map<String, Value>>(&t).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, v)| v.is_object() && now.saturating_sub(v["at"].as_i64().unwrap_or(0)) < ttl)
        .collect()
}

fn write_cache(name: &str, ttl: i64, updates: Map<String, Value>) {
    let Some(path) = cache_file(name) else { return };
    let mut cache = read_cache(name, ttl);
    cache.extend(updates);
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&tmp, Value::Object(cache).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn ran_file(scope: &str) -> String {
    format!("watch-ran-{scope}.json")
}

/// When a page server for `scope` last noted that it runs.
pub(super) fn last_ran(scope: &str) -> Option<i64> {
    read_cache(&ran_file(scope), i64::MAX).get("watch")?["at"]
        .as_i64()
        .filter(|at| (0..=clock::now_secs()).contains(at))
}

/// Notes that one runs now. Not in the store, where each note would be a change to every open page.
pub(super) fn note_ran(scope: &str) {
    let now = Map::from_iter([("watch".to_string(), json!({"at": clock::now_secs()}))]);
    write_cache(&ran_file(scope), i64::MAX, now);
}

/// One GitHub API GET: `(ok, JSON or None, error)`; a 404 is ok with None.
fn gh_api(path: &str) -> (bool, Option<Value>, String) {
    let (ok, so, se) = gh(&["api", path]);
    if !ok {
        return (se.contains("404") || se.contains("Not Found"), None, se);
    }
    match serde_json::from_str(&so) {
        Ok(v) => (true, Some(v), String::new()),
        Err(e) => (false, None, e.to_string()),
    }
}

/// `(strategy, why)` from what the repo has: a merge queue rule on `base`, else auto-merge, else
/// the watch. None when GitHub can't be read.
fn detect_via(repo: &str, base: Option<&str>) -> (Option<&'static str>, String) {
    let (ok, r, err) = gh_api(&format!("repos/{repo}"));
    let Some(r) = r.filter(|_| ok) else {
        return (
            None,
            format!(
                "can't read {repo}: {}",
                if err.is_empty() { "not found" } else { &err }
            ),
        );
    };
    let branch = base
        .map(str::to_string)
        .or_else(|| text(&r, "default_branch").map(str::to_string))
        .unwrap_or_else(|| "main".into());
    let (ok, rules, err) = gh_api(&format!("repos/{repo}/rules/branches/{branch}"));
    if !ok {
        return (
            None,
            format!("can't read {repo}'s rules for {branch}: {err}"),
        );
    }
    let queue = rules
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(|rs| rs.iter().any(|x| x["type"] == "merge_queue"));
    if queue {
        return (Some("queue"), format!("{branch} has a merge queue"));
    }
    if r["allow_auto_merge"] == true {
        return (Some("auto-merge"), format!("{repo} allows auto-merge"));
    }
    (
        Some("watch"),
        format!("no merge queue on {branch} and auto-merge is off"),
    )
}

/// `(strategy, why)` for a merge in `repo` onto `base`: `page.merge_via` if set, else detection
/// cached for six hours. Detection that can't read GitHub picks the watch and caches nothing.
pub(super) fn merge_via(
    repo: &str,
    base: Option<&str>,
    page: &Map<String, Value>,
) -> (String, String) {
    let want = page
        .get("merge_via")
        .and_then(Value::as_str)
        .unwrap_or("auto");
    let (via, why) = if want == "auto" {
        let key = format!("{repo} {}", base.unwrap_or("-"));
        let cache = read_cache("merge-via.json", VIA_TTL);
        if let Some(hit) = cache.get(&key) {
            (py_str(hit.get("via")), py_str(hit.get("why")))
        } else {
            let (via, why) = detect_via(repo, base);
            let Some(via) = via else {
                return ("watch".into(), why);
            };
            let mut u = Map::new();
            u.insert(
                key,
                json!({"at": clock::now_secs(), "via": via, "why": why}),
            );
            write_cache("merge-via.json", VIA_TTL, u);
            (via.to_string(), why)
        }
    } else {
        (want.to_string(), format!("page.merge_via: {want}"))
    };
    let mut u = Map::new();
    u.insert(
        format!("shown {repo}"),
        json!({"at": clock::now_secs(), "via": via, "why": why}),
    );
    write_cache("merge-via.json", VIA_TTL, u);
    (via, why)
}

/// `repo`'s default branch, cached an hour; None when GitHub can't be read.
pub(super) fn default_branch(repo: &str) -> Result<String, String> {
    if let Some(hit) = read_cache("default-branch.json", RULES_TTL).get(repo) {
        if let Some(b) = text(hit, "branch") {
            return Ok(b.to_string());
        }
    }
    let (ok, so, se) = gh_read(&["api", &format!("repos/{repo}"), "--jq", ".default_branch"]);
    let branch = so.trim();
    if !ok || branch.is_empty() {
        return Err(se);
    }
    let mut u = Map::new();
    u.insert(
        repo.to_string(),
        json!({"at": clock::now_secs(), "branch": branch}),
    );
    write_cache("default-branch.json", RULES_TTL, u);
    Ok(branch.to_string())
}

/// The branch a PR in `repo` is stacked on: `base` when it isn't the repo's default branch.
pub(super) fn stacked_base(repo: &str, base: Option<&str>) -> Result<Option<String>, String> {
    let base = base
        .filter(|b| !b.is_empty())
        .ok_or("can't read the PR's base branch")?;
    let default =
        default_branch(repo).map_err(|e| format!("can't read {repo}'s default branch: {e}"))?;
    Ok((base != default).then(|| base.to_string()))
}

/// `stacked_base` for a PR as `gh pr view` read it.
pub(super) fn stacked_on(pr: &Value) -> Result<Option<String>, String> {
    let repo = text(pr, "url")
        .and_then(repo_of)
        .map(|r| r.0)
        .ok_or("can't read the PR's repo")?;
    stacked_base(&repo, text(pr, "baseRefName"))
}

/// The PR's url and base branch, read now.
pub(super) fn base_now(url: &str) -> Option<Value> {
    let (ok, so, _) = gh_read(&["pr", "view", url, "--json", "url,baseRefName"]);
    json_of(ok, &so).filter(Value::is_object)
}

/// The PR in `repo` whose head is `branch`, from this repo rather than a fork: an open one first,
/// then a merged one, then the newest closed one. `(url, state)`.
pub(super) fn pr_from(repo: &str, branch: &str) -> Option<(String, String)> {
    let (ok, so, _) = gh_read(&[
        "pr",
        "list",
        "--repo",
        repo,
        "--head",
        branch,
        "--state",
        "all",
        "--json",
        "url,state,isCrossRepository",
        "--limit",
        "20",
    ]);
    let all = json_of(ok, &so)?;
    let own: Vec<&Value> = all
        .as_array()?
        .iter()
        .filter(|p| p["isCrossRepository"] != true)
        .collect();
    ["OPEN", "MERGED", "CLOSED"].iter().find_map(|want| {
        own.iter()
            .find(|p| text(p, "state") == Some(*want))
            .and_then(|p| Some((text(p, "url")?.to_string(), (*want).to_string())))
    })
}

/// The strategy last used for `repo`, from the cache only.
pub(super) fn shown_via(repo: &str) -> Option<Value> {
    read_cache("merge-via.json", VIA_TTL)
        .get(&format!("shown {repo}"))
        .map(|h| json!({"via": h["via"], "why": h["why"]}))
}

fn ref_matches(cond: &Value, branch: &str) -> bool {
    let full = format!("refs/heads/{branch}");
    let names = ["~ALL", "~DEFAULT_BRANCH", full.as_str()];
    let hit = |pats: &Value| {
        pats.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|p| names.contains(&p) || glob(p, &full))
    };
    let r = &cond["ref_name"];
    hit(&r["include"]) && !hit(&r["exclude"])
}

/// Why `login` (who merges) can bypass the repo's rules on its default branch, or None. Reads
/// the repo, at most ten rulesets in full, one org membership and one branch protection.
fn compute_bypass(repo: &str, login: &str) -> Option<Value> {
    let (ok, r, _) = gh_api(&format!("repos/{repo}"));
    let r = r.filter(|_| ok)?;
    let branch = text(&r, "default_branch").unwrap_or("main").to_string();
    let perms = r.get("permissions").cloned().unwrap_or(json!({}));
    let owner = repo.split('/').next().unwrap_or_default().to_string();
    let org = r["owner"]["type"] == "Organization";
    let mut org_admin: Option<bool> = None;
    let mut is_org_admin = || {
        *org_admin.get_or_insert_with(|| {
            if !org {
                return false;
            }
            let (_, mem, _) = gh_api(&format!("orgs/{owner}/memberships/{login}"));
            mem.is_some_and(|m| {
                m["role"] == "admin" && text(&m, "state").unwrap_or("active") == "active"
            })
        })
    };
    let role = |id: i64| match id {
        5 => Some("admin"),
        2 => Some("maintain"),
        4 => Some("push"),
        _ => None,
    };
    let mut reasons: Vec<String> = Vec::new();
    let (_, sets, _) = gh_api(&format!(
        "repos/{repo}/rulesets?includes_parents=true&per_page=100"
    ));
    let mut me: Option<Option<Value>> = None;
    for rs in sets
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(RULESETS_MAX)
    {
        if text(rs, "target").unwrap_or("branch") != "branch" || rs["enforcement"] != "active" {
            continue;
        }
        let id = py_str(rs.get("id"));
        let (_, full, _) = gh_api(&format!("repos/{repo}/rulesets/{id}"));
        let Some(full) = full.filter(|f| ref_matches(&f["conditions"], &branch)) else {
            continue;
        };
        let name = text(&full, "name").map_or_else(|| format!("ruleset {id}"), str::to_string);
        let quoted = crate::records::common::repr(&name);
        for actor in full["bypass_actors"].as_array().into_iter().flatten() {
            let aid = actor["actor_id"].as_i64().unwrap_or(-1);
            match text(actor, "actor_type") {
                Some("OrganizationAdmin") if is_org_admin() => {
                    reasons.push(format!("org admin may bypass ruleset {quoted}"));
                }
                Some("RepositoryRole") => {
                    if let Some(r) = role(aid).filter(|r| perms[*r] == true) {
                        reasons.push(format!("{r} role may bypass ruleset {quoted}"));
                    }
                }
                Some("User") => {
                    let id = me
                        .get_or_insert_with(|| gh_api("user").1.and_then(|u| u.get("id").cloned()))
                        .clone();
                    if id.is_some_and(|i| i.as_i64() == Some(aid)) {
                        reasons.push(format!("listed as a bypass actor on ruleset {quoted}"));
                    }
                }
                _ => {}
            }
        }
        let can = matches!(
            text(&full, "current_user_can_bypass"),
            Some("always" | "pull_requests_only")
        );
        if can && !reasons.iter().any(|x| x.contains(&name)) {
            reasons.push(format!("GitHub says it may bypass ruleset {quoted}"));
        }
    }
    if perms["admin"] == true {
        let (_, prot, _) = gh_api(&format!("repos/{repo}/branches/{branch}/protection"));
        if prot.is_some_and(|p| p["enforce_admins"]["enabled"] != true) {
            reasons.push(format!(
                "admin, and {branch}'s branch protection doesn't include administrators"
            ));
        }
    }
    (!reasons.is_empty()).then(|| json!({"login": login, "repo": repo, "reasons": reasons}))
}

/// `compute_bypass` for central's gh login, cached per repo for six hours. `cached_only` never
/// calls GitHub.
pub(super) fn repo_bypass(repo: &str, cached_only: bool) -> Option<Value> {
    let cache = read_cache("bypass.json", BYPASS_TTL);
    let login = if cached_only {
        let hits: Vec<&Value> = cache
            .iter()
            .filter(|(k, _)| k.ends_with(&format!(" {repo}")))
            .map(|(_, v)| v)
            .collect();
        return match hits.as_slice() {
            [one] => one.get("bypass").filter(|b| b.is_object()).cloned(),
            _ => None,
        };
    } else {
        gh_login()?
    };
    let key = format!("{login} {repo}");
    if let Some(hit) = cache.get(&key) {
        return hit.get("bypass").filter(|b| b.is_object()).cloned();
    }
    let by = compute_bypass(repo, &login);
    let mut u = Map::new();
    u.insert(
        key,
        json!({"at": clock::now_secs(), "bypass": by.clone().unwrap_or(Value::Null)}),
    );
    write_cache("bypass.json", BYPASS_TTL, u);
    by
}

/// A PR's merge state on GitHub; `state` is None when GitHub can't be read.
#[derive(Debug, Default)]
pub(super) struct MergeState {
    pub state: Option<String>,
    pub sha: Option<String>,
    pub queued: bool,
    pub auto: bool,
    pub head: Option<String>,
    /// What GitHub said when it answered that the PR isn't there, or isn't for this login.
    pub no_access: Option<String>,
}

fn graphql(query: &str, url: &str) -> Option<Value> {
    graphql_or(query, url).ok()
}

/// `graphql`, or what GitHub said instead.
fn graphql_or(query: &str, url: &str) -> Result<Value, String> {
    let (repo, number) = repo_of(url).ok_or("not a PR")?;
    let (owner, name) = repo.split_once('/').ok_or("not a repo")?;
    let (ok, so, se) = gh_read(&[
        "api",
        "graphql",
        "-f",
        &format!("query={query}"),
        "-f",
        &format!("owner={owner}"),
        "-f",
        &format!("name={name}"),
        "-F",
        &format!("n={number}"),
    ]);
    json_of(ok, &so)
        .and_then(|d| d.pointer("/data/repository/pullRequest").cloned())
        .filter(Value::is_object)
        .ok_or(se)
}

pub(super) fn merge_state(url: &str) -> MergeState {
    let pr = match graphql_or(MERGE_STATE_QUERY, url) {
        Ok(pr) => pr,
        Err(e) => {
            return MergeState {
                no_access: (read_failed(&e) == Cause::NoAccess).then_some(e),
                ..MergeState::default()
            }
        }
    };
    MergeState {
        state: text(&pr, "state").map(str::to_string),
        sha: pr
            .pointer("/mergeCommit/oid")
            .and_then(Value::as_str)
            .map(str::to_string),
        queued: pr["isInMergeQueue"] == true,
        auto: pr.get("autoMergeRequest").is_some_and(|a| !a.is_null()),
        head: text(&pr, "headRefOid").map(str::to_string),
        no_access: None,
    }
}

/// GitHub's reason the merge queue last removed this PR, or None.
pub(super) fn queue_removal_reason(url: &str) -> Option<String> {
    let pr = graphql(REMOVAL_QUERY, url)?;
    let reason = pr
        .pointer("/timelineItems/nodes")
        .and_then(Value::as_array)
        .and_then(|n| n.last())
        .and_then(|n| text(n, "reason"))
        .filter(|r| !r.is_empty())?;
    Some(reason.replace('_', " ").to_lowercase())
}

/// What asking GitHub to merge at a head came to.
pub(super) enum Handoff {
    Merged(String),
    Queued,
    Auto,
    Refused(String),
    /// podio didn't ask: something it read first stood in the way.
    NotAsked(String),
}

/// Asks GitHub to merge `url` at `head` once its requirements pass (auto-merge; on a queue
/// branch, enqueue when ready).
pub(super) fn hand_off(url: &str, head: &str, via: &str, flag: &str) -> Handoff {
    let (ok, _, se) = gh_long(&[
        "pr",
        "merge",
        url,
        "--auto",
        "--match-head-commit",
        head,
        flag,
    ]);
    if !ok {
        return Handoff::Refused(if se.is_empty() {
            "gh pr merge --auto failed".into()
        } else {
            se
        });
    }
    let ms = merge_state(url);
    if ms.state.as_deref() == Some("MERGED") {
        if let Some(sha) = ms.sha {
            return Handoff::Merged(sha);
        }
    }
    if ms.queued || (via == "queue" && (ms.auto || ms.state.is_none())) {
        return Handoff::Queued;
    }
    if ms.auto || ms.state.is_none() {
        return Handoff::Auto;
    }
    Handoff::Refused("GitHub took the request but shows no auto-merge on the PR".into())
}

/// What turning off GitHub's auto-merge or queue for a held PR came to.
pub(crate) enum Withdrawn {
    Off,
    Merged(String),
    Unknown(String),
}

/// Reads GitHub fresh for a PR about to be held: None when GitHub won't merge it by itself,
/// else what turning that off came to. `hint` (podio's card says GitHub holds it) is used only
/// when GitHub can't be read.
pub(crate) fn hold_handoff(url: &str, hint: bool) -> Option<Withdrawn> {
    let ms = merge_state(url);
    match ms.state.as_deref() {
        Some("MERGED") => Some(Withdrawn::Merged(
            ms.sha.unwrap_or_else(|| "unknown".into()),
        )),
        None if hint => Some(withdraw_handoff(url)),
        None => Some(Withdrawn::Unknown("GitHub can't be read".into())),
        Some(_) if ms.auto || ms.queued => Some(withdraw_handoff(url)),
        Some(_) => None,
    }
}

/// Turns off auto-merge (and takes the PR out of the merge queue), then reads GitHub to confirm.
pub(crate) fn withdraw_handoff(url: &str) -> Withdrawn {
    let (ok, _, se) = gh_long(&["pr", "merge", url, "--disable-auto"]);
    let ms = merge_state(url);
    if ms.state.as_deref() == Some("MERGED") {
        return Withdrawn::Merged(ms.sha.unwrap_or_else(|| "unknown".into()));
    }
    if !ok {
        return Withdrawn::Unknown(if se.is_empty() {
            "gh pr merge --disable-auto failed".into()
        } else {
            se
        });
    }
    match ms.state {
        None => Withdrawn::Unknown("GitHub can't be read to confirm".into()),
        Some(_) if ms.queued || ms.auto => {
            Withdrawn::Unknown("GitHub still shows auto-merge or the queue on".into())
        }
        Some(_) => Withdrawn::Off,
    }
}

/// Why gh couldn't read something: GitHub answered that it isn't there or isn't for this login, or
/// gave no answer. Anything unknown is no answer, so a read is tried again rather than taken for one.
pub(super) fn read_failed(stderr: &str) -> Cause {
    static ANSWER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\(?HTTP (403|404|410)\b|Could not resolve to an? |Resource not accessible by |Resource protected by ",
        )
        .expect("pattern compiles")
    });
    // A rate limit is a 403 too, and says nothing about the PR.
    let limited = ratelimit::classify(stderr, clock::now_secs()).is_some();
    if ANSWER.is_match(stderr) && !limited {
        Cause::NoAccess
    } else {
        Cause::Unread
    }
}

/// Why gh couldn't make a write: GitHub answered no, or didn't answer. Read off the form gh gives its
/// own errors, which is all it tells.
fn write_failed(stderr: &str) -> Cause {
    static NO_ANSWER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?m)\(HTTP 5\d\d\)|^(gh: )?HTTP 5\d\d|^error connecting to |^(Get|Post) "https://[^"]*": |^timed out"#)
            .expect("pattern compiles")
    });
    if stderr.trim().is_empty()
        || NO_ANSWER.is_match(stderr)
        || ratelimit::names_recorded_limit(stderr)
    {
        Cause::Unread
    } else {
        Cause::Refused
    }
}

/// One merge's outcome: the merge commit, or why not, and what GitHub required.
#[expect(
    clippy::struct_excessive_bools,
    reason = "separate facts about one merge"
)]
#[derive(Debug, Default)]
pub(super) struct Merged {
    pub sha: Option<String>,
    pub error: Option<String>,
    /// Why `error`, as a value.
    pub cause: Option<Cause>,
    pub req: Req,
    pub via: Option<String>,
    pub queued: bool,
    pub auto: bool,
    pub fallback: Option<String>,
    pub stacked: Option<String>,
    pub checks_refused: bool,
    pub past_red: Vec<String>,
    /// Why the card is no longer the one the page showed: GitHub was not asked to merge.
    pub changed: Option<(u16, Value)>,
    /// GitHub took the person's approval at the head during this merge.
    pub approved: bool,
}

/// Whether the card is still the one the page showed and nothing holds the merge, asked right before each write to GitHub;
/// its error is the action's answer.
pub(super) type Still<'a> = &'a dyn Fn() -> Result<(), (u16, Value)>;

/// What a merge may go past.
#[derive(Clone, Copy, Default)]
pub(super) struct Past<'a> {
    /// All an override's button said is unmet.
    pub over: Option<&'a [String]>,
    /// The red checks it said it overrides.
    pub red: Option<&'a [String]>,
    /// The requests for changes the approval kept for this merge was given over, by id.
    pub given_over: &'a [String],
}

/// How the error of a merge that failed begins when the PR couldn't be read after it.
pub(super) const MERGE_UNSURE: &str = "GitHub didn't say whether it merged";

/// Checks, approves if needed, and merges one PR at `head`. With a queue or auto-merge strategy
/// and checks only pending, GitHub is asked to merge once they pass. Never while a required check
/// is red (unless an approval clears it), running, or unreadable, even with `override_`, which asks
/// GitHub only for the review bypass its rules already grant; and never while the PR's base isn't
/// the repo's default branch: that returns `stacked`. An override names in `over` all its button
/// said is unmet (`Req::to_name`); anything else unmet refuses it, and so does naming nothing,
/// before an approval is posted and again right before the merge. `past_red` is the one exception:
/// the red checks the person confirmed, merged past with `--admin` only while exactly those (or
/// fewer) are red and none is running or unreadable.
pub(super) fn run_merge(
    url: &str,
    head: &str,
    past: &Past<'_>,
    page: &Map<String, Value>,
    extra_clears: &[String],
    still: Still<'_>,
) -> Merged {
    let Past {
        over,
        red: past_red,
        given_over,
    } = *past;
    let override_ = over.is_some() || past_red.is_some();
    let req = requirements(url, head).given_over(given_over);
    let repo = repo_of(url).map(|r| r.0).unwrap_or_default();
    let via = (!override_).then(|| merge_via(&repo, text(&req.pr, "baseRefName"), page).0);
    let mut out = Merged {
        via: via.clone(),
        ..Merged::default()
    };
    if !req.blocked.is_empty() {
        out.error = Some(format!("not mergeable: {}", req.blocked.join(", ")));
        out.cause = req.cause;
        out.req = req;
        return out;
    }
    match stacked_on(&req.pr) {
        Ok(None) => {}
        Ok(Some(base)) => {
            out.stacked = Some(base);
            out.req = req;
            return out;
        }
        Err(e) => {
            out.cause = Some(read_failed(&e));
            out.error = Some(e);
            out.req = req;
            return out;
        }
    }
    let mut req = req;
    let handoff =
        matches!(via.as_deref(), Some("queue" | "auto-merge")) && !req.ok && req.failing.is_empty();
    // GitHub's queue and auto-merge wait for required checks; a direct or --admin merge doesn't.
    let refusal = |req: &Req| {
        let clears = approval_clears(url, req, extra_clears);
        let red = match past_red {
            Some(confirmed) => req.checks.override_red_refusal(&clears, confirmed),
            None => req.checks.refusal(&clears, handoff),
        };
        let red = red.map(|why| (why, req.checks.cause(&clears)));
        red.or_else(|| {
            let (named, unmet) = (over?, req.to_name(head));
            if named.is_empty() {
                return Some(("the card changed; reload the page".into(), Cause::Changed));
            }
            unmet.iter().any(|u| !named.contains(u)).then(|| {
                let why = format!(
                    "unmet now: {}; you confirmed only {}; reload the page",
                    unmet.join(", "),
                    named.join(", ")
                );
                (why, Cause::Changed)
            })
        })
    };
    if let Some((why, cause)) = refusal(&req) {
        out.error = Some(why);
        out.cause = Some(cause);
        out.checks_refused = true;
        out.req = req;
        return out;
    }
    if past_red.is_some() {
        out.past_red = req
            .checks
            .red_names(&approval_clears(url, &req, extra_clears));
    }
    if !req.ok && !override_ && !handoff {
        let parts: Vec<String> = [
            (!req.waiting.is_empty()).then(|| format!("Waiting: {}", req.waiting.join(", "))),
            (!req.failing.is_empty())
                .then(|| format!("Failing: {}", req.by_name(req.failing.clone()).join(", "))),
        ]
        .into_iter()
        .flatten()
        .collect();
        out.error = Some(parts.join("; "));
        out.cause = Some(req.unmet_cause());
        out.req = req;
        return out;
    }
    if req.pr["reviewDecision"] != "APPROVED" {
        let Some(me) = gh_login() else {
            out.error = Some("cannot tell which GitHub user the server runs as".into());
            out.cause = Some(Cause::Unread);
            out.req = req;
            return out;
        };
        if needs_user_approval(&req.pr, head, Some(&me)) {
            if let Some((repo, number)) = repo_of(url) {
                if let Err(o) = still() {
                    out.changed = Some(o);
                    out.req = req;
                    return out;
                }
                let (ok, _, se) = approve_at(&repo, &number, head);
                out.approved = ok;
                if !ok {
                    out.cause = Some(write_failed(&se));
                    out.error = Some(if se.is_empty() {
                        "approving failed".into()
                    } else {
                        se
                    });
                    out.req = req;
                    return out;
                }
            }
        }
    }
    let flag = match merge_method(&repo) {
        Ok(f) => f,
        Err(e) => {
            out.cause = Some(if e == NO_METHOD {
                Cause::Refused
            } else {
                read_failed(&e)
            });
            out.error = Some(e);
            out.req = req;
            return out;
        }
    };
    if override_ || out.approved {
        let again = requirements(url, head).given_over(given_over);
        let why = if !again.blocked.is_empty() {
            Some((
                format!("not mergeable: {}", again.blocked.join(", ")),
                again.cause.unwrap_or(Cause::Refused),
            ))
        } else if let Some(cause) = match stacked_on(&again.pr) {
            Ok(None) => None,
            Ok(Some(_)) => Some(Cause::Changed),
            Err(e) => Some(read_failed(&e)),
        } {
            Some((
                "its base changed or can't be read; reload the page".into(),
                cause,
            ))
        } else if !override_ && again.failing.iter().any(|f| f == CHANGES) {
            let named: Vec<String> = again.requests.iter().map(Request::named).collect();
            Some((format!("unmet now: {}", named.join(", ")), Cause::Reviews))
        } else {
            refusal(&again)
        };
        if let Some((why, cause)) = why {
            out.error = Some(why);
            out.cause = Some(cause);
            out.checks_refused = true;
            out.req = again;
            return out;
        }
        if override_ {
            if past_red.is_some() {
                out.past_red = again
                    .checks
                    .red_names(&approval_clears(url, &again, extra_clears));
            }
            req = again;
        }
    }
    if let Err(o) = still() {
        out.changed = Some(o);
        out.req = req;
        return out;
    }
    if handoff {
        match hand_off(url, head, via.as_deref().unwrap_or_default(), flag) {
            Handoff::Merged(sha) => out.sha = Some(sha),
            Handoff::Queued => out.queued = true,
            Handoff::Auto => out.auto = true,
            Handoff::Refused(why) | Handoff::NotAsked(why) => out.fallback = Some(why),
        }
        out.req = req;
        return out;
    }
    let mut args = vec!["pr", "merge", url, flag, "--match-head-commit", head];
    // --admin asks GitHub for the bypass its rules already grant this user; GitHub refuses it otherwise.
    if past_red.is_some() || (override_ && !req.ok) {
        args.push("--admin");
    }
    let (ok, _, se) = gh_long(&args);
    out.req = req;
    if !ok {
        // gh can fail after GitHub merged, so what GitHub says decides. Not after a rate limit: a
        // read that meets another would record it over the one the merge is queued behind.
        let mut unsure = false;
        if !ratelimit::names_recorded_limit(&se) {
            let ms = merge_state(url);
            unsure = ms.state.is_none();
            if ms.state.as_deref() == Some("MERGED") && ms.head.as_deref() == Some(head) {
                out.sha = Some(ms.sha.unwrap_or_else(|| "unknown".into()));
                return out;
            }
        }
        out.cause = Some(match write_failed(&se) {
            Cause::Refused if unsure => Cause::Unsure,
            cause => cause,
        });
        let why = if se.is_empty() {
            "gh pr merge failed".into()
        } else {
            se
        };
        out.error = Some(if unsure {
            format!("{MERGE_UNSURE}; look at the PR before you tap again: {why}")
        } else {
            why
        });
        return out;
    }
    let mut ms = MergeState::default();
    for i in 0..3 {
        ms = merge_state(url);
        if ms.state.as_deref() == Some("MERGED") && ms.sha.is_some() {
            out.sha = ms.sha;
            return out;
        }
        if ms.queued {
            out.queued = true;
            return out;
        }
        if i < 2 {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    if ms.state.as_deref() == Some("OPEN") {
        out.queued = true;
    } else {
        out.sha = Some(ms.sha.unwrap_or_else(|| "unknown".into()));
    }
    out
}

/// What an agent merge did: the merge commit when GitHub showed it, the PR's title, and every
/// path it changed (renamed-from paths included).
#[derive(Debug, Default)]
pub(crate) struct AgentMerged {
    pub sha: Option<String>,
    pub title: Option<String>,
    pub files: Vec<String>,
}

/// Every path the PR changes, renamed-from paths included, read from GitHub now; an error when
/// the list can't be read or doesn't cover the `expected` count GitHub gave for the PR.
fn pr_paths(repo: &str, number: &str, expected: Option<u64>) -> Result<Vec<String>, String> {
    let (ok, so, se) = gh(&[
        "api",
        "--paginate",
        &format!("repos/{repo}/pulls/{number}/files?per_page=100"),
        "--jq",
        r#".[] | [.filename, (.previous_filename // "")] | tojson"#,
    ]);
    if !ok {
        return Err(format!("can't list the PR's files: {se}"));
    }
    // One JSON array a line: @tsv would escape a backslash or tab in a path.
    let rows: Vec<Vec<String>> = so
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(serde_json::from_str::<Vec<String>>)
        .collect::<Result<_, _>>()
        .map_err(|e| format!("can't read the PR's files: {e}"))?;
    if rows.is_empty() || expected != Some(rows.len() as u64) {
        return Err(format!(
            "GitHub listed {} files for a PR it says changes {}",
            rows.len(),
            expected.map_or("an unknown number".into(), |n| n.to_string())
        ));
    }
    let mut paths: Vec<String> = Vec::new();
    for p in rows.into_iter().flatten().filter(|p| !p.is_empty()) {
        if !paths.contains(&p) {
            paths.push(p);
        }
    }
    Ok(paths)
}

/// Refuses `path` when it is at `head` but isn't a regular file: a symlink named like a
/// carve-out path could point anywhere. A path gone at `head` passes. A workflow is also refused
/// when it runs on a release trigger at `head` or at `base`: releases stay the person's.
fn carve_out_file_ok(repo: &str, head: &str, base: &str, path: &str) -> Result<(), String> {
    let at_head =
        file_at(repo, head, path).map_err(|e| format!("can't read {path} at the head: {e}"))?;
    if let Some((kind, _)) = at_head.as_ref().filter(|(k, _)| k != "file") {
        return Err(format!(
            "{path} is a {kind} at the head, not a regular file"
        ));
    }
    if !crate::records::policy::workflow_path(path) {
        return Ok(());
    }
    let at_base =
        file_at(repo, base, path).map_err(|e| format!("can't read {path} at the base: {e}"))?;
    let release = [at_head, at_base]
        .iter()
        .flatten()
        .any(|(_, text)| crate::records::policy::release_triggered(text));
    if release {
        return Err(format!(
            "changes paths outside the carve-out: {path} (a release workflow)"
        ));
    }
    Ok(())
}

/// `path` at `rf`: its kind (`file`, `symlink`, `dir`, `submodule`) and, for a file, its text;
/// None when it isn't there.
fn file_at(repo: &str, rf: &str, path: &str) -> Result<Option<(String, String)>, String> {
    let (ok, so, se) = gh(&[
        "api",
        &format!("repos/{repo}/contents/{}?ref={rf}", path_component(path)),
        "--jq",
        r#"if type == "array" then "dir" else .type + "\n" + (.encoding // "") + "\n" + ((.content // "") | gsub("\n"; "") | @base64d) end"#,
    ]);
    if !ok {
        return if se.contains("(HTTP 404)") {
            Ok(None)
        } else {
            Err(se.trim().to_string())
        };
    }
    let mut parts = so.splitn(3, '\n');
    let kind = parts.next().unwrap_or_default().trim().to_string();
    let encoding = parts.next().unwrap_or_default().trim();
    // Over 1 MB GitHub sends no content (`encoding: none`), which must not read as an empty file.
    if kind == "file" && encoding != "base64" {
        return Err(format!(
            "GitHub sent no text for it (encoding {encoding:?})"
        ));
    }
    Ok(Some((kind, parts.next().unwrap_or_default().to_string())))
}

fn path_component(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Merges `url` at `head` for an agent, never with an override or an approval of its own. When
/// `resuming` a run that marked the PR merging and GitHub already merged it at `head`, it checks
/// the files and reports that merge instead. Otherwise it merges only
/// when the PR is open at `head` on the default branch, every required check is green, GitHub
/// asks no review it lacks, and `allowed` accepts every path it changes.
pub(crate) fn agent_merge_ready(
    url: &str,
    head: &str,
    allowed: fn(&str) -> bool,
    resuming: bool,
) -> Result<AgentStep, String> {
    let (repo, number) = repo_of(url).ok_or("not a GitHub PR URL")?;
    let inside = |files: Vec<String>| {
        let outside: Vec<&str> = files
            .iter()
            .map(String::as_str)
            .filter(|p| !allowed(p))
            .collect();
        if outside.is_empty() {
            Ok(files)
        } else {
            Err(format!(
                "changes paths outside the carve-out: {}",
                outside.join(", ")
            ))
        }
    };
    if resuming {
        let ms = merge_state(url);
        if ms.state.as_deref() == Some("MERGED") {
            if ms.head.as_deref() != Some(head) {
                return Err("GitHub merged it at another head".into());
            }
            let (ok, so, se) = gh(&["pr", "view", url, "--json", "title,changedFiles"]);
            let pr = json_of(ok, &so).ok_or(format!("can't read the merged PR: {se}"))?;
            let files = inside(pr_paths(&repo, &number, pr["changedFiles"].as_u64())?)?;
            return Ok(AgentStep::Done(AgentMerged {
                sha: ms.sha,
                title: text(&pr, "title").map(str::to_string),
                files,
            }));
        }
    }
    let req = requirements(url, head);
    if !req.blocked.is_empty() {
        return Err(format!("not mergeable: {}", req.blocked.join(", ")));
    }
    if text(&req.pr, "headRefOid") != Some(head) {
        return Err("GitHub didn't confirm the head".into());
    }
    if !req.ok {
        return Err(format!("not green at the head: {}", req.unmet().join(", ")));
    }
    if let Some(d @ ("REVIEW_REQUIRED" | "CHANGES_REQUESTED")) = text(&req.pr, "reviewDecision") {
        return Err(format!("GitHub's review decision is {d}"));
    }
    if let Some(base) = stacked_on(&req.pr)? {
        return Err(format!("stacked on {base}"));
    }
    let files = inside(pr_paths(&repo, &number, req.pr["changedFiles"].as_u64())?)?;
    let base = text(&req.pr, "baseRefName").ok_or("GitHub didn't name the base branch")?;
    for f in &files {
        carve_out_file_ok(&repo, head, base, f)?;
    }
    Ok(AgentStep::Ready {
        flag: merge_method(&repo)?,
        title: text(&req.pr, "title").map(str::to_string),
        files,
    })
}

/// Whether GitHub shows `url` merged at `head`.
pub(crate) fn merged_at(url: &str, head: &str) -> bool {
    let ms = merge_state(url);
    ms.state.as_deref() == Some("MERGED") && ms.head.as_deref() == Some(head)
}

/// Every path the PR at `url` changes, renamed-from paths included, as GitHub lists them now.
pub(crate) fn pr_files_now(url: &str) -> Result<Vec<String>, String> {
    let (repo, number) = repo_of(url).ok_or("not a GitHub PR URL")?;
    let (ok, so, se) = gh(&["pr", "view", url, "--json", "changedFiles"]);
    let pr = json_of(ok, &so).ok_or(format!("can't read the PR: {se}"))?;
    pr_paths(&repo, &number, pr["changedFiles"].as_u64())
}

/// Where an agent merge stands once checked: GitHub already merged it at the head, or every check
/// passed and it merges with `flag`.
pub(crate) enum AgentStep {
    Done(AgentMerged),
    Ready {
        flag: &'static str,
        title: Option<String>,
        files: Vec<String>,
    },
}

/// Asks GitHub to merge `url` at `head`, as [`agent_merge_ready`] found it ready. On an error,
/// whether GitHub shows it merged anyway.
pub(crate) fn agent_merge_now(
    url: &str,
    head: &str,
    flag: &str,
    title: Option<String>,
    files: Vec<String>,
) -> Result<AgentMerged, (String, bool)> {
    let (ok, _, se) = gh_long(&["pr", "merge", url, flag, "--match-head-commit", head]);
    let ms = merge_state(url);
    let merged = ms.state.as_deref() == Some("MERGED") && ms.head.as_deref() == Some(head);
    if !ok && !merged {
        let why = if se.is_empty() {
            "gh pr merge failed".to_string()
        } else {
            se
        };
        return Err((why, ms.state.is_none()));
    }
    if !merged {
        return Err((
            "GitHub took the merge but doesn't show it merged at the head yet (a merge queue?); run agent-merge again to record it once it has".into(),
            true,
        ));
    }
    Ok(AgentMerged {
        sha: ms.sha,
        title,
        files,
    })
}

/// Approves `repo#number` pinned to `head`, even if a push lands between the read and the write.
fn approve_at(repo: &str, number: &str, head: &str) -> (bool, String, String) {
    gh(&[
        "api",
        "-X",
        "POST",
        &format!("repos/{repo}/pulls/{number}/reviews"),
        "-f",
        "event=APPROVE",
        "-f",
        &format!("commit_id={head}"),
        "-i",
    ])
}

fn red_checks(rollup: Option<&Value>) -> Vec<&Value> {
    latest_checks(rollup)
        .into_iter()
        .filter(|c| RED.contains(&check_state(c).as_str()))
        .collect()
}

fn run_ids(red: &[&Value]) -> Vec<String> {
    let mut ids: Vec<String> = red
        .iter()
        .filter_map(|c| {
            let u = text(c, "detailsUrl")
                .filter(|u| !u.is_empty())
                .or_else(|| text(c, "targetUrl"))
                .unwrap_or_default();
            RUN_ID.captures(u).map(|m| m[1].to_string())
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

fn rerun(repo: &str, runs: &[String]) -> Vec<String> {
    runs.iter()
        .filter_map(|r| {
            let (ok, _, se) = gh(&["run", "rerun", r, "--failed", "-R", repo]);
            (!ok).then(|| format!("run {r}: {se}"))
        })
        .collect()
}

/// Re-runs the red Actions runs of a PR's head once: `(run ids, errors)`.
pub(super) fn rerun_red(url: &str) -> (Vec<String>, Vec<String>) {
    let (ok, so, _) = gh_read(&["pr", "view", url, "--json", "statusCheckRollup"]);
    let rollup = json_of(ok, &so).and_then(|v| v.get("statusCheckRollup").cloned());
    let runs = run_ids(&red_checks(rollup.as_ref()));
    let repo = repo_of(url).map(|r| r.0).unwrap_or_default();
    let errors = rerun(&repo, &runs);
    (runs, errors)
}

/// The red checks of a PR's head that an approval clears, by the patterns in `clears`, and their
/// Actions runs; None when GitHub can't be read.
pub(super) fn cleared_red(url: &str, clears: &[String]) -> Option<(Vec<String>, Vec<String>)> {
    let (ok, so, _) = gh_read(&["pr", "view", url, "--json", "statusCheckRollup"]);
    let v = json_of(ok, &so)?;
    let red: Vec<&Value> = red_checks(v.get("statusCheckRollup"))
        .into_iter()
        .filter(|c| crate::records::ready::clears_on_approval(clears, c))
        .collect();
    Some((red.iter().map(|c| check_name(c)).collect(), run_ids(&red)))
}

/// Red or cancelled checks a newer green run of the same name hides, with their Actions runs, when
/// GitHub blocks the PR and nothing runs. GitHub asks every run of a required check to pass, so a
/// cancelled one holds the PR for ever while the newest looks green.
pub(super) fn superseded(pr: &Value) -> Option<(Vec<String>, Jobs)> {
    if text(pr, "mergeStateStatus") != Some("BLOCKED") {
        return None;
    }
    let rollup = pr.get("statusCheckRollup");
    let latest = latest_checks(rollup);
    let all: Vec<&Value> = rollup?.as_array()?.iter().collect();
    let runs_now = |c: &&&Value| {
        text(c, "status").is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("COMPLETED"))
    };
    if all.iter().any(|c| runs_now(&c)) {
        return None;
    }
    let hidden: Vec<&Value> = all
        .into_iter()
        .filter(|c| RED.contains(&check_state(c).as_str()))
        .filter(|c| !latest.iter().any(|l| std::ptr::eq(*l, *c)))
        .collect();
    let jobs = jobs_of(&hidden);
    if jobs.is_empty() {
        return None;
    }
    let mut names: Vec<String> = hidden.iter().map(|c| check_name(c)).collect();
    names.sort();
    names.dedup();
    Some((names, jobs))
}

/// Actions jobs by their run.
pub(super) type Jobs = BTreeMap<String, Vec<String>>;

fn jobs_of(checks: &[&Value]) -> Jobs {
    let mut jobs = Jobs::new();
    for c in checks {
        if let Some(m) = JOB_ID.captures(text(c, "detailsUrl").unwrap_or_default()) {
            let of = jobs.entry(m[1].to_string()).or_default();
            of.push(m[2].to_string());
        }
    }
    jobs
}

/// Re-runs these jobs and what depends on them: one by its own id, several of a run with its failed
/// jobs, since a run takes one re-run at a time. What GitHub refused.
pub(super) fn rerun_jobs(url: &str, jobs: &Jobs) -> Vec<String> {
    let repo = repo_of(url).map(|r| r.0).unwrap_or_default();
    jobs.iter()
        .filter_map(|(run, jobs)| {
            let (ok, _, se) = match &jobs[..] {
                [job] => gh(&["run", "rerun", "--job", job, "-R", &repo]),
                _ => gh(&["run", "rerun", run, "--failed", "-R", &repo]),
            };
            (!ok).then(|| format!("run {run}: {se}"))
        })
        .collect()
}

/// The red checks of a PR's head that a re-run asked for at `since` never started again: GitHub now and
/// then leaves a failed job out of `--failed`, and the jobs that sum it up fail on its old result. Each
/// is re-run by its own job, or with its run when several were left out. Their names and what GitHub
/// refused; None when there are none, or GitHub can't be read.
pub(super) fn rerun_left_out(
    url: &str,
    since: &str,
    counts: &dyn Fn(&Value) -> bool,
) -> Option<(Vec<String>, Vec<String>)> {
    let since = clock::parse(since)?;
    let (ok, so, _) = gh_read(&["pr", "view", url, "--json", "statusCheckRollup"]);
    let v = json_of(ok, &so)?;
    let left: Vec<&Value> = red_checks(v.get("statusCheckRollup"))
        .into_iter()
        .filter(|c| counts(c) && !jobs_of(&[*c]).is_empty())
        .filter(|c| {
            let started = text(c, "startedAt").and_then(clock::parse);
            started.is_some_and(|t| t < since)
        })
        .collect();
    if left.is_empty() {
        return None;
    }
    let names = left.iter().map(|c| check_name(c)).collect();
    let errors = rerun_jobs(url, &jobs_of(&left));
    Some((names, errors))
}

/// Re-runs these Actions runs of the PR's repo; what GitHub refused.
pub(super) fn rerun_runs(url: &str, runs: &[String]) -> Vec<String> {
    rerun(&repo_of(url).map(|r| r.0).unwrap_or_default(), runs)
}

/// Approves `url` as `me` pinned to `head` unless already done (an approval by someone else
/// doesn't count while a red check `clears` names waits on `me`'s), then re-runs its red Actions runs
/// when `rerun_red_runs`. Never approves over a request for changes that `over`, what the button
/// named, doesn't. Returns the page's status and body: with the requests it went over, and in
/// `unsaid` why nothing may follow from an approval that was there already.
pub(super) fn approve_and_rerun(
    url: &str,
    head: &str,
    me: &str,
    rerun_red_runs: bool,
    clears: &[String],
    over: &[String],
    still: Still<'_>,
) -> (u16, Value) {
    let (ok, so, se) = gh(&[
        "pr",
        "view",
        url,
        "--json",
        "url,state,headRefOid,baseRefName,author,reviewDecision,latestReviews,statusCheckRollup",
    ]);
    let Some(mut pr) = json_of(ok, &so).filter(Value::is_object) else {
        return (
            502,
            json!({"error": format!("GitHub: {}", if se.is_empty() { "no answer" } else { &se }), "cause": read_failed(&se).name()}),
        );
    };
    if pr["state"] != "OPEN" {
        return (
            409,
            json!({"error": format!("the PR is {}, not open", py_str(pr.get("state")).to_lowercase()), "cause": Cause::Closed.name()}),
        );
    }
    if pr["headRefOid"] != head {
        let at = py_str(pr.get("headRefOid"));
        return (
            409,
            json!({"error": format!(
                "head moved: the PR is at {}, not {}; the domain re-runs `podio ready` to re-pin",
                at.get(..7).unwrap_or(&at),
                head.get(..7).unwrap_or(head)
            ), "cause": Cause::Moved.name()}),
        );
    }
    let already =
        !needs_user_approval(&pr, head, Some(me)) && !owes_clearing_approval(&pr, head, me, clears);
    let (repo, number) = repo_of(url).unwrap_or_default();
    add_reviews(&mut pr, url);
    let (requests, unsaid) = match crate::records::page::requests(&pr) {
        Ok(r) if names_all(over, &r) => (r, None),
        Ok(r) => (r, Some((409, OVER_CHANGES.to_string()))),
        Err(why) => (Vec::new(), Some((502, why))),
    };
    if !already {
        if let Some((status, why)) = unsaid {
            let cause = if status == 409 {
                Cause::Reviews
            } else {
                read_failed(&why)
            };
            return (status, json!({"error": why, "cause": cause.name()}));
        }
        if let Err(o) = still() {
            return o;
        }
        let (ok, _, se) = approve_at(&repo, &number, head);
        if !ok {
            return (
                502,
                json!({"cause": write_failed(&se).name(), "error": if se.is_empty() { "approving failed".to_string() } else { se }}),
            );
        }
    }
    let red = if rerun_red_runs {
        red_checks(pr.get("statusCheckRollup"))
    } else {
        Vec::new()
    };
    let runs = run_ids(&red);
    let errors = rerun(&repo, &runs);
    let names: Vec<String> = red.iter().map(|c| check_name(c)).collect();
    let ids: Vec<String> = requests.iter().map(|r| r.id.clone()).collect();
    let req = Req {
        pr: pr.clone(),
        requests,
        ..Req::default()
    };
    (
        200,
        json!({"already": already, "reruns": runs, "red": names, "rerun_errors": errors,
               "base": pr.get("baseRefName"), "over": ids, "held_by": req.held_by(Some(me)),
               "unsaid": unsaid.map(|(_, why)| why)}),
    )
}

/// The unified diff of `url` from its base to `head`, capped at 400 lines and 200 kB.
pub(super) fn diff(url: &str, head: &str) -> (u16, Value) {
    let Some((repo, _)) = repo_of(url) else {
        return (404, json!({"error": "not a PR"}));
    };
    let (ok, so, se) = gh_read(&[
        "pr",
        "view",
        url,
        "--json",
        "baseRefName",
        "--jq",
        ".baseRefName",
    ]);
    let base = if ok {
        so.trim().to_string()
    } else {
        String::new()
    };
    if base.is_empty() {
        return (
            502,
            json!({"error": format!("GitHub: {}", if se.is_empty() { "no base branch" } else { &se })}),
        );
    }
    // Compare diffs the pinned sha itself; `gh pr diff` shows whatever the head is now.
    let (ok, so, se) = gh_read(&[
        "api",
        "-H",
        "Accept: application/vnd.github.diff",
        &format!("repos/{repo}/compare/{base}...{head}"),
    ]);
    if !ok {
        return (
            502,
            json!({"error": format!("GitHub: {}", if se.is_empty() { "no diff" } else { &se })}),
        );
    }
    let mut lines: Vec<&str> = so.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut shown = Vec::new();
    let mut size = 0;
    for l in lines.iter().take(DIFF_MAX_LINES) {
        size += l.len() + 1;
        if size > DIFF_MAX_BYTES {
            break;
        }
        shown.push(*l);
    }
    (
        200,
        json!({"head": head, "diff": shown.join("\n"), "lines": lines.len(),
               "truncated": shown.len() < lines.len(), "more": format!("{url}/files")}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_read_is_an_answer_only_when_github_gave_one() {
        for (said, cause) in [
            ("GraphQL: Could not resolve to a PullRequest with the number of 7. (repository.pullRequest)", Cause::NoAccess),
            ("GraphQL: Could not resolve to a Repository with the name 'o/r'. (repository)", Cause::NoAccess),
            ("gh: Not Found (HTTP 404)", Cause::NoAccess),
            ("GraphQL: Resource not accessible by integration (repository.pullRequest)", Cause::NoAccess),
            ("gh: Must have admin rights to Repository. (HTTP 403)", Cause::NoAccess),
            ("gh: API rate limit exceeded for user ID 1. (HTTP 403)", Cause::Unread),
            ("HTTP 403: API rate limit exceeded for installation ID 2. (https://api.github.com/graphql)", Cause::Unread),
            ("gh: You have exceeded a secondary rate limit. Please wait a few minutes before you try again. (HTTP 403)", Cause::Unread),
            ("gh: Bad Gateway (HTTP 502)", Cause::Unread),
            ("HTTP 504: 504 Gateway Timeout (https://api.github.com/graphql)", Cause::Unread),
            ("error connecting to api.github.com", Cause::Unread),
            ("something new", Cause::Unread),
            ("", Cause::Unread),
        ] {
            assert_eq!(read_failed(said), cause, "{said}");
        }
    }

    #[test]
    fn globs_match_like_fnmatch() {
        assert!(glob("refs/heads/*", "refs/heads/main"));
        assert!(glob("refs/heads/rel*", "refs/heads/release/1"));
        assert!(!glob("refs/heads/dev", "refs/heads/main"));
        assert!(glob("refs/heads/ma?n", "refs/heads/main"));
    }

    #[test]
    fn a_ruleset_applies_by_include_unless_excluded() {
        let c = json!({"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}});
        assert!(ref_matches(&c, "main"));
        let c = json!({"ref_name": {"include": ["refs/heads/*"], "exclude": ["refs/heads/main"]}});
        assert!(!ref_matches(&c, "main"));
        assert!(!ref_matches(&json!({}), "main"));
    }

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    fn who(own: bool, needs: bool) -> Approval {
        Approval {
            own,
            needs,
            clears: Vec::new(),
        }
    }

    fn pr(decision: &str, merge_state: &str, rollup: Value) -> Value {
        json!({"url": "https://github.com/o/r/pull/1", "state": "OPEN", "headRefOid": HEAD,
               "baseRefName": "main", "reviewDecision": decision, "author": {"login": "central"},
               "mergeable": "MERGEABLE", "mergeStateStatus": merge_state,
               "statusCheckRollup": rollup, "latestOpinionatedReviews": {"nodes": []}})
    }

    fn run(name: &str, workflow: &str, status: &str, conclusion: &str) -> Value {
        json!({"__typename": "CheckRun", "name": name, "workflowName": workflow,
               "status": status, "conclusion": conclusion,
               "startedAt": "2026-12-10T10:00:00Z"})
    }

    fn ruleset(contexts: &[&str], approvals: i64, code_owner: bool) -> Value {
        let checks: Vec<Value> = contexts.iter().map(|c| json!({"context": c})).collect();
        json!([
            {"type": "required_status_checks", "ruleset_id": 1,
             "parameters": {"required_status_checks": checks,
                            "strict_required_status_checks_policy": false}},
            {"type": "pull_request", "ruleset_id": 1,
             "parameters": {"required_approving_review_count": approvals,
                            "require_code_owner_review": code_owner,
                            "require_last_push_approval": false,
                            "dismiss_stale_reviews_on_push": false,
                            "required_review_thread_resolution": false}},
            {"type": "deletion", "ruleset_id": 1}
        ])
    }

    #[test]
    fn a_ruleset_required_check_that_failed_fails_the_pr() {
        let rollup = json!([
            run("records", "records", "COMPLETED", "FAILURE"),
            run("lint", "lint", "COMPLETED", "FAILURE"),
        ]);
        let rules = ruleset(&["records"], 0, false);
        let req = assess(
            pr("", "BLOCKED", rollup),
            HEAD,
            &[],
            false,
            Some(&rules),
            &who(false, false),
        );
        assert_eq!(req.failing, vec!["records (failure)"]);
        assert!(req.waiting.is_empty());
        assert!(!req.ok);
    }

    #[test]
    fn a_ruleset_required_check_pending_or_missing_waits() {
        let rollup = json!([
            run("rust / result", "checks", "QUEUED", ""),
            run("records", "records", "COMPLETED", "SUCCESS"),
        ]);
        let rules = ruleset(&["checks / rust / result", "records", "docs"], 0, false);
        let req = assess(
            pr("", "BLOCKED", rollup),
            HEAD,
            &[],
            false,
            Some(&rules),
            &who(false, false),
        );
        assert_eq!(
            req.waiting,
            vec![
                "checks / rust / result (pending)",
                "docs (not reported yet)"
            ]
        );
        assert!(req.failing.is_empty());
        assert!(!req.ok);
    }

    #[test]
    fn an_own_pr_github_calls_clean_owes_no_code_owner_review() {
        let rollup = || json!([run("records", "records", "COMPLETED", "SUCCESS")]);
        let rules = ruleset(&["records"], 0, true);
        for state in ["CLEAN", "UNSTABLE", "HAS_HOOKS"] {
            let req = assess(
                pr("", state, rollup()),
                HEAD,
                &[],
                false,
                Some(&rules),
                &who(true, false),
            );
            assert!(req.ok, "{state}: {:?}", req.waiting);
        }
        let req = assess(
            pr("REVIEW_REQUIRED", "BLOCKED", rollup()),
            HEAD,
            &[],
            false,
            Some(&rules),
            &who(true, false),
        );
        assert!(!req.ok, "a review GitHub asks for is still waited on");
    }

    #[test]
    fn a_code_owner_review_of_its_own_pr_waits_on_someone_else() {
        let rollup = json!([run("records", "records", "COMPLETED", "SUCCESS")]);
        let rules = ruleset(&["records"], 0, true);
        let req = assess(
            pr("", "BLOCKED", rollup),
            HEAD,
            &[],
            false,
            Some(&rules),
            &who(true, false),
        );
        assert_eq!(
            req.waiting,
            vec!["review (needs a code owner other than its author)"]
        );
        assert!(!req.ok);
    }

    #[test]
    fn a_red_check_explains_the_block_after_the_approval_so_the_watch_can_re_run_it() {
        let rules = ruleset(&["ci"], 0, true);
        let at = |conclusion: &str| {
            assess(
                pr(
                    "",
                    "BLOCKED",
                    json!([run("ci", "ci", "COMPLETED", conclusion)]),
                ),
                HEAD,
                &[],
                false,
                Some(&rules),
                &who(false, false),
            )
        };
        let red = at("FAILURE");
        assert_eq!(red.waiting, Vec::<String>::new());
        assert_eq!(red.failing, vec!["ci (failure)"]);
        assert!(!red.ok, "red never merges");
        let green = at("SUCCESS");
        assert_eq!(
            green.waiting,
            vec!["review (needs a code owner's approval)"],
            "still blocked once green: a review may be owed"
        );
        assert!(!green.ok);
    }

    #[test]
    fn a_code_owner_review_after_central_approved_waits_while_github_holds_it() {
        let rules = ruleset(&[], 0, true);
        let before = assess(
            pr("", "BLOCKED", json!([])),
            HEAD,
            &[],
            false,
            Some(&rules),
            &who(false, true),
        );
        assert!(before.ok);
        let after = assess(
            pr("", "BLOCKED", json!([])),
            HEAD,
            &[],
            false,
            Some(&rules),
            &who(false, false),
        );
        assert_eq!(
            after.waiting,
            vec!["review (needs a code owner's approval)"]
        );
        let clean = assess(
            pr("", "CLEAN", json!([])),
            HEAD,
            &[],
            false,
            Some(&rules),
            &who(false, false),
        );
        assert!(clean.ok);
    }

    #[test]
    fn blocked_with_nothing_explaining_it_is_not_ok() {
        let rollup = json!([
            run("records", "records", "COMPLETED", "SUCCESS"),
            run("e2e", "e2e", "IN_PROGRESS", ""),
        ]);
        let req = assess(
            pr("", "BLOCKED", rollup),
            HEAD,
            &[],
            false,
            Some(&json!([])),
            &who(false, false),
        );
        assert_eq!(
            req.waiting,
            vec!["GitHub says it's blocked: one of e2e, or a required review"]
        );
        assert!(!req.ok);
        let req = assess(
            pr("", "BLOCKED", json!([])),
            HEAD,
            &[],
            false,
            None,
            &who(false, false),
        );
        assert_eq!(
            req.waiting,
            vec!["GitHub says it's blocked: a required review or check"]
        );
        let req = assess(
            pr("", "BLOCKED", json!([])),
            HEAD,
            &[],
            false,
            None,
            &who(false, true),
        );
        assert!(req.ok, "only central's own approval is missing");
    }

    #[test]
    fn a_clean_pr_with_its_required_checks_green_is_ok() {
        let rollup = json!([
            run("rust / result", "checks", "COMPLETED", "SUCCESS"),
            run("records", "records", "COMPLETED", "SUCCESS"),
            {"__typename": "StatusContext", "context": "ci/legacy", "state": "SUCCESS"},
        ]);
        let classic = vec![json!({"name": "ci/legacy", "state": "SUCCESS", "bucket": "pass"})];
        let rules = ruleset(&["checks / rust / result", "records"], 1, false);
        let req = assess(
            pr("APPROVED", "CLEAN", rollup),
            HEAD,
            &classic,
            false,
            Some(&rules),
            &who(true, false),
        );
        assert!(req.ok, "{req:?}");
    }

    #[test]
    fn checks_approval_clears_wait_on_it_until_central_approves() {
        let rollup = json!([
            run("records", "records", "COMPLETED", "FAILURE"),
            run("authority gate", "gate", "COMPLETED", "FAILURE"),
            run("lint", "lint", "COMPLETED", "FAILURE"),
        ]);
        let classic = vec![
            json!({"name": "authority gate", "state": "FAILURE", "bucket": "fail"}),
            json!({"name": "lint", "state": "FAILURE", "bucket": "fail"}),
        ];
        let rules = ruleset(&["records"], 0, false);
        let before = Approval {
            own: false,
            needs: false,
            clears: vec!["records".into(), "authority *".into()],
        };
        let req = assess(
            pr("APPROVED", "BLOCKED", rollup.clone()),
            HEAD,
            &classic,
            false,
            Some(&rules),
            &before,
        );
        assert_eq!(
            req.until_approval,
            vec!["authority gate (failure)", "records (failure)"]
        );
        assert_eq!(req.failing, vec!["lint (failure)"]);
        assert!(!req.ok);
        let after = assess(
            pr("APPROVED", "BLOCKED", rollup),
            HEAD,
            &classic,
            false,
            Some(&rules),
            &who(false, false),
        );
        assert!(after.until_approval.is_empty());
        assert_eq!(
            after.failing,
            vec![
                "authority gate (failure)",
                "lint (failure)",
                "records (failure)"
            ]
        );
    }

    #[test]
    fn a_red_required_check_refuses_every_merge_unless_approval_clears_it() {
        let rollup = json!([
            run("records", "records", "COMPLETED", "FAILURE"),
            run("authority gate", "gate", "COMPLETED", "FAILURE"),
        ]);
        let classic = vec![json!({"name": "lint", "state": "FAILURE", "bucket": "fail"})];
        let rules = ruleset(&["records", "gate / authority gate"], 0, false);
        let req = assess(
            pr("APPROVED", "BLOCKED", rollup),
            HEAD,
            &classic,
            false,
            Some(&rules),
            &who(false, false),
        );
        let red = Some("checks red: lint, records, gate / authority gate".to_string());
        assert_eq!(req.checks.refusal(&[], false), red);
        assert_eq!(
            req.checks.refusal(&[], true),
            red,
            "GitHub waiting doesn't excuse red"
        );
        let clears = vec!["records".to_string(), "gate / authority *".to_string()];
        assert_eq!(
            req.checks.refusal(&clears, false),
            Some("checks red: lint".to_string())
        );
        let all = vec!["*".to_string()];
        assert_eq!(req.checks.refusal(&all, false), None);
    }

    #[test]
    fn a_running_required_check_refuses_a_direct_merge_but_not_githubs_own_wait() {
        let rollup = json!([run("rust / result", "checks", "IN_PROGRESS", "")]);
        let classic = vec![json!({"name": "e2e", "state": "PENDING", "bucket": "pending"})];
        let rules = ruleset(&["checks / rust / result", "docs"], 0, false);
        let req = assess(
            pr("APPROVED", "BLOCKED", rollup),
            HEAD,
            &classic,
            false,
            Some(&rules),
            &who(false, false),
        );
        assert_eq!(
            req.checks.refusal(&[], false),
            Some("checks running: e2e, checks / rust / result, docs".to_string())
        );
        assert_eq!(req.checks.refusal(&[], true), None);
    }

    #[test]
    fn unreadable_required_checks_refuse_even_githubs_own_wait() {
        let req = assess(
            pr("APPROVED", "CLEAN", json!([])),
            HEAD,
            &[],
            true,
            Some(&json!([])),
            &who(false, false),
        );
        assert!(!req.ok);
        let why = req.checks.refusal(&["*".to_string()], true);
        assert!(why.is_some_and(|w| w.starts_with("can't read required checks")));
        let green = assess(
            pr("APPROVED", "CLEAN", json!([])),
            HEAD,
            &[],
            false,
            Some(&json!([])),
            &who(false, false),
        );
        assert_eq!(green.checks.refusal(&[], false), None);
    }

    #[test]
    fn an_override_goes_past_only_the_red_checks_the_person_confirmed() {
        let red = |names: &[&str]| Checks {
            red: names
                .iter()
                .map(|n| RedCheck {
                    line: format!("{n} (failure)"),
                    name: (*n).into(),
                    keys: vec![(*n).into()],
                })
                .collect(),
            ..Checks::default()
        };
        let both = ["ci".to_string(), "lint".to_string()];
        assert_eq!(red(&["ci", "lint"]).override_red_refusal(&[], &both), None);
        assert_eq!(red(&["ci"]).override_red_refusal(&[], &both), None);
        let more = red(&["ci", "lint", "e2e"]).override_red_refusal(&[], &both);
        assert!(more.is_some_and(|w| w.starts_with("checks red now: ci, lint, e2e")));
        let other = red(&["docs"]).override_red_refusal(&[], &both);
        assert!(other.is_some_and(|w| w.starts_with("checks red now: docs")));
        assert!(red(&[]).override_red_refusal(&[], &both).is_some());
        let cleared = red(&["ci", "records"]).override_red_refusal(&["records".into()], &both);
        assert_eq!(cleared, None);

        let mut running = red(&["ci"]);
        running.running.push("e2e".into());
        assert_eq!(
            running.override_red_refusal(&[], &both),
            Some("checks running: e2e".to_string())
        );
        let mut unread = red(&["ci"]);
        unread.unread.push("branch rules".into());
        assert!(unread
            .override_red_refusal(&[], &both)
            .is_some_and(|w| w.starts_with("can't read required checks")));
    }

    #[test]
    fn rules_union_contexts_and_take_the_strictest_review() {
        let mut both = ruleset(&["a", "b"], 1, false).as_array().cloned().unwrap();
        both.extend(ruleset(&["b", "c"], 2, true).as_array().cloned().unwrap());
        let br = rules_of(Some(&Value::Array(both)));
        assert_eq!(br.contexts, vec!["a", "b", "c"]);
        assert_eq!(br.approvals, 2);
        assert!(br.code_owner);
    }
}
