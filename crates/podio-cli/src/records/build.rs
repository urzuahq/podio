//! `podio build` writes the scope's status page from state, GitHub and the machines; `podio pull`
//! is central's scheduled check on top of it.

use std::process::ExitCode;

use crate::outside;
use podio_state::{Collection, State};
use serde_json::{json, Value};

use super::common::{die, dumps, invalid, is_set, log_change, now, out, text, Res};
use super::derived::{self, Limits};
use super::github::{self, gh};
use crate::machine::{self, status};
use crate::scope::Ctx;

#[derive(clap::Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per command-line flag"
)]
pub(crate) struct BuildArgs {
    #[arg(long)]
    no_hosts: bool,
    #[arg(long)]
    print: bool,
    /// Don't count this build as central's (the page server's own rebuilds).
    #[arg(long)]
    no_mark: bool,
    /// From state only: no GitHub reads (the page's rebuild after a state change).
    #[arg(long)]
    local: bool,
}

#[derive(clap::Args)]
pub(crate) struct PullArgs {
    /// Default: config `pull.stale_after`.
    #[arg(long)]
    stale_hours: Option<f64>,
    /// Idle, waiting or blocked this long counts as stalled. Default: config `pull.stall_after`.
    #[arg(long)]
    stall_hours: Option<f64>,
    /// Cadence, last pull and whether the scope is idle.
    #[arg(long)]
    status: bool,
    /// The user prompted central: clear idle whatever the pull finds.
    #[arg(long)]
    resume: bool,
}

fn limits(st: &State) -> Limits {
    let get = |k: &str| {
        crate::settings::resolve(k, None, &st.meta)
            .ok()
            .map(|r| r.value)
    };
    let secs = |k: &str| {
        get(k)
            .and_then(|v| crate::settings::number(&v))
            .or_else(|| crate::settings::number(&crate::settings::default_value(k)))
            .unwrap_or(0) as i64
    };
    let n = |k: &str| {
        get(k)
            .and_then(|v| v.as_u64())
            .or_else(|| crate::settings::default_value(k).as_u64())
            .unwrap_or(0) as usize
    };
    Limits {
        window: secs("page.merged_window"),
        stall: secs("pull.stall_after") as f64 / 3600.0,
        stale: secs("pull.stale_after") as f64 / 3600.0,
        overdue: secs("pull.overdue_after") as f64 / 3600.0,
        changes: n("page.changes_shown"),
        decided: n("page.decided_shown"),
    }
}

/// Whether the smaller remaining share of the token's GraphQL and core limits is above the reserve.
fn gh_budget_ok(reserve_percent: u64) -> bool {
    let (ok, stdout, _) = github::gh_read(&["api", "rate_limit"]);
    let ratio = super::github::budget_ratio(&stdout);
    match ratio {
        Some(r) if ok => r * 100.0 >= reserve_percent as f64,
        _ => true,
    }
}

const PRS_PER_QUERY: usize = 50;
const PR_FIELDS: &str = "number title state isDraft mergedAt reviewDecision mergeable
  commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 100) { nodes {
    __typename
    ... on CheckRun { name status conclusion startedAt completedAt
      checkSuite { workflowRun { workflow { name } } } }
    ... on StatusContext { context state createdAt } } } } } } }";

static PR_URL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"^https://github\.com/([A-Za-z0-9](?:[A-Za-z0-9-]{0,38}))/([A-Za-z0-9._-]{1,100})/pull/([1-9][0-9]{0,9})$",
    )
    .expect("pattern compiles")
});

/// A PR as `gh pr view --json` shapes it, from the GraphQL node of [`PR_FIELDS`].
fn pr_view_shape(pr: &Value) -> Value {
    let rollup: Vec<Value> = pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"]
        ["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            if c["__typename"] == "StatusContext" {
                json!({"__typename": "StatusContext", "context": c["context"], "state": c["state"],
                       "startedAt": c["createdAt"]})
            } else {
                json!({"__typename": "CheckRun", "name": c["name"], "status": c["status"],
                       "conclusion": c["conclusion"], "startedAt": c["startedAt"],
                       "completedAt": c["completedAt"],
                       "workflowName": c["checkSuite"]["workflowRun"]["workflow"]["name"]})
            }
        })
        .collect();
    let mut d = pr.clone();
    if let Some(o) = d.as_object_mut() {
        o.remove("commits");
        o.insert("statusCheckRollup".into(), Value::Array(rollup));
    }
    d
}

/// The facts of `urls` (at most [`PRS_PER_QUERY`]) on the read token, with the PRs of repos it
/// can't see read in a second query on the user's login.
fn read_prs(urls: &[String]) -> Vec<Result<Value, String>> {
    let repo = |u: &String| PR_URL.captures(u).map(|m| format!("{}/{}", &m[1], &m[2]));
    let on_token = github::reads_on_token();
    let (mut login, first): (Vec<usize>, Vec<usize>) = (0..urls.len())
        .partition(|&i| on_token && repo(&urls[i]).is_some_and(|r| github::token_unseen(&r)));
    for &i in &login {
        if let Some(r) = repo(&urls[i]) {
            github::note_unseen(&r);
        }
    }
    let mut out: Vec<Result<Value, String>> = vec![Err(String::new()); urls.len()];
    if !first.is_empty() {
        let batch: Vec<String> = first.iter().map(|&i| urls[i].clone()).collect();
        let (results, used_token) = query_prs(&batch, github::gh_read_batch);
        for (&i, (r, alias_error)) in first.iter().zip(results) {
            match r {
                Err(e) if used_token && github::token_cannot_see(&e) => {
                    if let (true, Some(r)) = (alias_error, repo(&urls[i])) {
                        github::mark_unseen(&r);
                    }
                    login.push(i);
                }
                r => out[i] = r,
            }
        }
    }
    if !login.is_empty() {
        let batch: Vec<String> = login.iter().map(|&i| urls[i].clone()).collect();
        let (results, _) = query_prs(&batch, |a| {
            let (ok, so, se) = gh(a);
            (ok, so, se, false)
        });
        for (&i, (r, _)) in login.iter().zip(results) {
            out[i] = r;
        }
    }
    out
}

type PrRead = (Result<Value, String>, bool);

/// The facts of `urls` from one GraphQL query run by `run`, one alias per PR, each with whether
/// its error is the alias's own; and whether the answer came from the read token.
fn query_prs(
    urls: &[String],
    run: impl Fn(&[&str]) -> (bool, String, String, bool),
) -> (Vec<PrRead>, bool) {
    let fields = PR_FIELDS.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut query = String::from("query {");
    for (i, url) in urls.iter().enumerate() {
        if let Some(m) = PR_URL.captures(url) {
            query.push_str(&format!(
                " p{i}: repository(owner: \"{}\", name: \"{}\") {{ pullRequest(number: {}) {{ {fields} }} }}",
                &m[1], &m[2], &m[3]
            ));
        }
    }
    if !urls.iter().any(|u| PR_URL.is_match(u)) {
        let none = prs_from_response(urls, false, "", "");
        return (none.into_iter().map(|r| (r, false)).collect(), false);
    }
    query.push_str(" }");
    let (ok, stdout, stderr, used_token) =
        run(&["api", "graphql", "-f", &format!("query={query}")]);
    let body = serde_json::from_str::<Value>(&stdout).unwrap_or(Value::Null);
    let own_error = |i: usize| {
        body["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| e["path"][0] == format!("p{i}").as_str())
    };
    let results = prs_from_response(urls, ok, &stdout, &stderr)
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let own = r.is_err() && own_error(i);
            (r, own)
        })
        .collect();
    let limited = super::ratelimit::classify(&stderr, super::clock::now_secs()).is_some();
    // A rate-limited read token keeps its answer: the user's login is kept for writes.
    (results, used_token && !limited)
}

/// Each of `urls`' facts from the response to [`query_prs`]'s query, or why it has none.
fn prs_from_response(
    urls: &[String],
    ok: bool,
    stdout: &str,
    stderr: &str,
) -> Vec<Result<Value, String>> {
    let body = serde_json::from_str::<Value>(stdout).unwrap_or(Value::Null);
    let why = |i: usize| {
        body["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|e| e["path"][0] == format!("p{i}").as_str())
            .and_then(|e| text(e, "message"))
            .map(str::to_string)
            .or_else(|| (!ok).then(|| machine::tail(stderr, 120)))
            .unwrap_or_else(|| "GitHub has no such PR".into())
    };
    urls.iter()
        .enumerate()
        .map(|(i, url)| {
            if !PR_URL.is_match(url) {
                return Err("not a GitHub PR url".into());
            }
            let pr = &body["data"][format!("p{i}")]["pullRequest"];
            if pr.is_object() {
                Ok(derived::pr_facts(&pr_view_shape(pr)))
            } else {
                Err(why(i))
            }
        })
        .collect()
}

/// Every open PR's facts from GitHub, [`PRS_PER_QUERY`] to a query, up to `workers` queries at
/// once; the errors as `<url>: <why>`.
fn refresh_prs(st: &State, workers: usize) -> (Vec<(String, Value)>, Vec<String>) {
    let urls: Vec<String> = st
        .list(Collection::Prs)
        .iter()
        .filter(|p| !matches!(text(p, "state"), Some("merged" | "closed")))
        .filter_map(|p| text(p, "url").map(str::to_string))
        .collect();
    if urls.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let batches: Vec<&[String]> = urls.chunks(PRS_PER_QUERY).collect();
    let results: Vec<Result<Value, String>> = batches
        .chunks(workers.max(1))
        .flat_map(|group| {
            std::thread::scope(|s| {
                let hs: Vec<_> = group
                    .iter()
                    .map(|b| (b.len(), s.spawn(move || read_prs(b))))
                    .collect();
                hs.into_iter()
                    .flat_map(|(n, h)| {
                        h.join()
                            .unwrap_or_else(|_| vec![Err("gh read failed".into()); n])
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut facts = Vec::new();
    let mut errors = Vec::new();
    for (url, r) in urls.into_iter().zip(results) {
        match r {
            Ok(f) => facts.push((url, f)),
            Err(e) => errors.push(format!("{url}: {e}")),
        }
    }
    (facts, errors)
}

/// Holds `.build.lock` while it lives: one build at a time, so a slow older build can't land last.
struct BuildLock(#[expect(dead_code, reason = "held for its lock")] std::fs::File);

fn lock(dir: &std::path::Path) -> Res<BuildLock> {
    std::fs::create_dir_all(dir).map_err(|e| invalid(&format!("{}: {e}", dir.display())))?;
    let path = dir.join(".build.lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| invalid(&format!("{}: {e}", path.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: flock on a descriptor this function owns; closing it releases the lock.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return die(format!("can't lock {}", path.display()));
        }
    }
    Ok(BuildLock(f))
}

/// The status document from state alone: no GitHub, no machine probes, no GitHub read errors.
pub(crate) fn page_status(st: &State, scope: &str, now: i64) -> Res<Value> {
    derived::build_status(st, scope, Vec::new(), &[], false, limits(st), now)
}

/// Builds and writes the page; the summary it prints, or the document with `--print`.
fn build(ctx: &Ctx, a: &BuildArgs) -> Res<Value> {
    let scope = ctx.scope().map_err(|e| invalid(&e))?.to_string();
    let dir = status::scope_dir(&scope).map_err(|e| invalid(&e))?;
    let _lock = lock(&dir)?;
    let snap = super::read(ctx).and_then(|s| s.read()).ok();
    let meta = snap.as_ref().map(|s| s.meta.clone()).unwrap_or_default();
    let reserve = crate::settings::resolve("build.github_reserve_percent", None, &meta)
        .ok()
        .and_then(|r| r.value.as_u64())
        .unwrap_or(5);
    let workers = crate::settings::resolve("build.github_parallel", None, &meta)
        .ok()
        .and_then(|r| r.value.as_u64())
        .unwrap_or(8) as usize;
    // GitHub reads take minutes; reading them inside the write transaction would lock out every writer.
    let online = !a.local && machine::which("gh", &[]).is_some();
    github::read_as_scope(&scope);
    let limit = online.then(github::reads_limited).flatten();
    let (facts, mut errors) = match (&snap, limit) {
        (Some(_), Some(l)) => (
            Vec::new(),
            vec![format!("GitHub reads skipped: {}", l.message())],
        ),
        (Some(s), None) if online && gh_budget_ok(reserve) => refresh_prs(s, workers),
        _ => (Vec::new(), Vec::new()),
    };
    for repo in github::take_unseen() {
        errors.push(format!(
            "GitHub read token can't see {repo}: read with your gh login for the next hour"
        ));
    }
    if let Some((st, s)) = ctx
        .open_read_only()
        .ok()
        .and_then(|s| Some((s.read().ok()?, s)))
    {
        errors.extend(super::notify::sender_trouble(&st.meta, s.scope()));
        errors.extend(super::notify::silence(&s, &st, super::clock::now_secs()));
    }
    let mark = !(a.no_mark || a.print);
    let scope_dir = crate::skill::scope_dir(ctx).or_else(die)?;
    if !facts.is_empty() {
        ctx.open().or_else(die)?.edit(&github::reader(), |st| {
            derived::apply_pr_facts(st, &facts);
            Ok(())
        })?;
    }
    let (st, news) = super::write(ctx, |st, _| {
        super::config::apply_page_policies(st, &scope_dir)?;
        let news = derived::since_last_build(st, mark);
        Ok((st.clone(), news))
    })?;
    let machines: Vec<Value> = if a.no_hosts {
        Vec::new()
    } else {
        let hosts = machine::hosts_or_here().map_err(|e| invalid(&e))?;
        machine::hosts::probe_all(
            &machine::exec::Real,
            &hosts,
            machine::hosts::Limits::of(ctx),
        )
        .into_iter()
        .map(|r| {
            let reachable = r["reachable"] == json!(true);
            let warnings = match r.get("warnings") {
                Some(w) if is_set(Some(w)) => w.clone(),
                _ if reachable => json!([]),
                _ => json!([r
                    .get("error")
                    .cloned()
                    .unwrap_or_else(|| json!("unreachable"))]),
            };
            json!({"name": r["name"], "reachable": reachable, "uptime": r.get("uptime"),
                       "t3": r.get("t3"), "warnings": warnings})
        })
        .collect()
    };
    let bypass_on = machine::security::setting("bypass_warning", Some(&scope)) != json!("off");
    let lim = limits(&st);
    let doc = derived::build_status(
        &st,
        &scope,
        machines,
        &errors,
        bypass_on,
        lim,
        super::clock::now_secs(),
    )?;
    let errs = status::validate(&doc);
    if !errs.is_empty() {
        return die(format!("built an invalid status: {}", dumps(&json!(errs))));
    }
    if a.print {
        return Ok(doc);
    }
    status::atomic_write(&dir.join("status.json"), &doc).map_err(|e| invalid(&e))?;
    let count = |k: &str| doc.get(k).and_then(Value::as_array).map_or(0, Vec::len);
    Ok(json!({
        "url": status::page_state(&dir).get("url"),
        "headline": doc["headline"],
        "needs_you": count("needs_you"),
        "todos": count("todos"),
        "inbox_unread": derived::inbox_unread(&st)?,
        "since_last_build": news,
        "problems": doc.get("problems").cloned().unwrap_or_else(|| json!([])),
    }))
}

pub(super) fn run_build(a: &BuildArgs, ctx: &Ctx) -> Res {
    let v = build(ctx, a)?;
    if a.print {
        println!("{}", outside::json(&crate::messages::indented(&v, 2)));
    } else {
        out(&v);
    }
    Ok(())
}

fn pyfloat(h: f64) -> String {
    serde_json::Number::from_f64(h).map_or_else(|| h.to_string(), |n| n.to_string())
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|x| x.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Central's scheduled check. Exit 3 when nothing was new or stalled.
pub(super) fn run_pull(a: &PullArgs, ctx: &Ctx) -> Res<ExitCode> {
    let scope = ctx.scope().map_err(|e| invalid(&e))?.to_string();
    if a.status {
        let st = super::read(ctx)?.read()?;
        out(&derived::pull_status(&st));
        return Ok(ExitCode::SUCCESS);
    }
    let built = build(
        ctx,
        &BuildArgs {
            no_hosts: true,
            print: false,
            no_mark: false,
            local: false,
        },
    )?;
    let events: Vec<podio_state::Event> = {
        let store = super::read(ctx)?;
        [
            "message.refused",
            "message.escalated",
            "message.would_refuse",
        ]
        .iter()
        .map(|k| store.events(Some(k), 0))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect()
    };
    let by_page = super::notify::turned_on(ctx.scope().or_else(die)?).is_some();
    let (r, new, status, notify) = super::write(ctx, |st, _| {
        let mut lim = limits(st);
        if let Some(h) = a.stale_hours {
            lim.stale = h;
        }
        if let Some(h) = a.stall_hours {
            lim.stall = h;
        }
        let r = derived::pull_report(st, lim, super::clock::now_secs(), &events)?;
        let notify = if by_page {
            vec![]
        } else {
            let mut es = super::notify::take_queued(st);
            es.extend(super::notify::pending(
                st,
                built.get("url").and_then(Value::as_str),
            ));
            es
        };
        let mut stalled: Vec<String> = strings(&r["stalled"])
            .iter()
            .map(|x| x.split_once(':').map_or(x.as_str(), |(n, _)| n).to_string())
            .collect();
        stalled.sort();
        let before = st.meta.get("pull_stalled").cloned().unwrap_or(Value::Null);
        let new = is_set(r.get("inbox"))
            || is_set(built.get("since_last_build"))
            || !notify.is_empty()
            || (!stalled.is_empty() && json!(stalled) != before);
        st.meta.insert("pull_stalled".into(), json!(stalled));
        let was_idle = if new || a.resume {
            st.meta.shift_remove("idle_since")
        } else {
            st.meta.get("idle_since").cloned()
        };
        let cadence = st.meta.get("central_pull").and_then(Value::as_str);
        if !new && !a.resume && cadence == Some("hourly-until-idle") && !is_set(was_idle.as_ref()) {
            st.meta.insert("idle_since".into(), json!(now()));
            log_change(
                st,
                "Central's hourly pull found nothing new and paused until you prompt it.",
            );
        }
        Ok((r, new, derived::pull_status(st), notify))
    })?;
    // The items are already marked pushed; failing to log them must not drop the notice itself.
    let unlogged = if notify.is_empty() {
        None
    } else {
        log_emitted(ctx, &notify).err()
    };
    let previous = r["previous_pull"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("never");
    println!(
        "pull {scope}: {} (previous pull {previous})",
        outside::line(text(&built, "headline").unwrap_or(""))
    );
    for x in built
        .get("since_last_build")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        println!("answered: {}", outside::json(&dumps(x)));
    }
    let inbox = strings(&r["inbox"]);
    println!("inbox: {} unread", inbox.len());
    for line in &inbox {
        println!("  {}", outside::line(line));
    }
    let undelivered = strings(&r["undelivered"]);
    println!("owed: {}; undelivered: {}", r["owed"], undelivered.len());
    for line in &undelivered {
        println!("  {}", outside::line(line));
    }
    let trying = strings(&r["delivery_pending"]);
    if !trying.is_empty() {
        println!("delivery pending, podio is still trying: {}", trying.len());
        for line in &trying {
            println!("  {}", outside::line(line));
        }
    }
    let section = |title: String, key: &str| {
        let lines = strings(&r[key]);
        if !lines.is_empty() {
            println!("{title}");
            for line in lines {
                println!("  {}", outside::line(&line));
            }
        }
    };
    section(
        format!(
            "older than {}h:",
            pyfloat(r["stale_hours"].as_f64().unwrap_or(0.0))
        ),
        "stale",
    );
    section(
        "stalled (nudge, take the blocker to the person, or park with a note):".into(),
        "stalled",
    );
    section(
        "open PRs with no Merge card, by owning domain (tell it; unowned ones are yours to assign):".into(),
        "uncovered",
    );
    println!("direct: {}", outside::json(&dumps(&r["direct"])));
    println!("notify: {}", outside::json(&dumps(&json!(notify))));
    for p in strings(built.get("problems").unwrap_or(&Value::Null)) {
        println!("problem: {}", outside::line(&p));
    }
    if let Some(why) = &unlogged {
        println!(
            "problem: notify sent but not logged for the page feed: {}",
            outside::line(why)
        );
    }
    let idle = if status["idle"] == json!(true) {
        let since: String = text(&status, "idle_since")
            .unwrap_or("")
            .chars()
            .take(16)
            .collect();
        format!("; idle since {since}, so pause the schedule")
    } else {
        String::new()
    };
    println!(
        "cadence: {}{idle}",
        text(&status, "central_pull").unwrap_or("ask")
    );
    if !new {
        println!("nothing new since the last pull");
        if !a.resume {
            return Ok(ExitCode::from(3));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn log_emitted(ctx: &Ctx, notify: &[Value]) -> Result<(), String> {
    let actor = super::actor(ctx).map_err(|e| e.to_string())?;
    let store = ctx.open()?;
    let mut failed = 0;
    let mut last = String::new();
    for e in notify {
        let payload = super::notify::emitted(e);
        if let Err(err) =
            store.append_event(&actor, "notify.emitted", payload["key"].as_str(), &payload)
        {
            failed += 1;
            last = err.to_string();
        }
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("{failed} of {}: {last}", notify.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls() -> Vec<String> {
        [
            "https://github.com/o/r/pull/1",
            "https://github.com/o/r/pull/2",
            "https://example.com/o/r/pull/3",
            "https://github.com/o/r/pull/4",
        ]
        .map(String::from)
        .to_vec()
    }

    fn check_run(name: &str, conclusion: &str, started: &str) -> Value {
        json!({"__typename": "CheckRun", "name": name, "status": "COMPLETED",
               "conclusion": conclusion, "startedAt": started,
               "completedAt": started,
               "checkSuite": {"workflowRun": {"workflow": {"name": "CI"}}}})
    }

    fn node(number: u64, contexts: Vec<Value>) -> Value {
        json!({"number": number, "title": "t", "state": "OPEN", "isDraft": false,
               "mergedAt": null, "reviewDecision": null, "mergeable": "MERGEABLE",
               "commits": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {"nodes": contexts}}}}]}})
    }

    #[test]
    fn a_batch_maps_each_alias_to_its_facts_or_its_error() {
        let body = json!({
            "data": {
                "p0": {"pullRequest": node(1, vec![
                    check_run("test", "FAILURE", "2026-01-01T00:00:00Z"),
                    check_run("test", "SUCCESS", "2026-01-02T00:00:00Z"),
                    json!({"__typename": "StatusContext", "context": "deploy", "state": "PENDING",
                           "createdAt": "2026-01-02T00:00:00Z"}),
                ])},
                "p1": {"pullRequest": null},
                "p3": {"pullRequest": node(4, vec![check_run("test", "SUCCESS", "2026-01-01T00:00:00Z")])},
            },
            "errors": [{"type": "NOT_FOUND", "path": ["p1", "pullRequest"],
                        "message": "Could not resolve to a PullRequest with the number of 2."}],
        });
        let got = prs_from_response(&urls(), true, &body.to_string(), "");
        assert_eq!(got[0].as_ref().unwrap()["state"], "running");
        assert_eq!(
            got[1].as_ref().unwrap_err(),
            "Could not resolve to a PullRequest with the number of 2."
        );
        assert_eq!(got[2].as_ref().unwrap_err(), "not a GitHub PR url");
        assert_eq!(got[3].as_ref().unwrap()["state"], "green");
        assert_eq!(got[3].as_ref().unwrap()["number"], 4);
    }

    #[test]
    fn a_failed_query_gives_every_pr_the_reason() {
        let got = prs_from_response(&urls(), false, "", "HTTP 502: Bad Gateway");
        for (i, r) in got.iter().enumerate() {
            let want = if i == 2 {
                "not a GitHub PR url"
            } else {
                "HTTP 502: Bad Gateway"
            };
            assert_eq!(r.as_ref().unwrap_err(), want);
        }
    }

    #[test]
    fn the_graphql_shape_gives_the_facts_gh_pr_view_gave() {
        let gql = node(
            1,
            vec![
                check_run("test", "FAILURE", "2026-01-01T00:00:00Z"),
                check_run("test", "SUCCESS", "2026-01-02T00:00:00Z"),
                json!({"__typename": "StatusContext", "context": "deploy", "state": "SUCCESS",
                       "createdAt": "2026-01-02T00:00:00Z"}),
            ],
        );
        let gh_view = json!({"number": 1, "title": "t", "state": "OPEN", "isDraft": false,
            "mergedAt": null, "reviewDecision": "", "mergeable": "MERGEABLE",
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
                 "startedAt": "2026-01-01T00:00:00Z", "completedAt": "2026-01-01T00:00:00Z", "workflowName": "CI"},
                {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "SUCCESS",
                 "startedAt": "2026-01-02T00:00:00Z", "completedAt": "2026-01-02T00:00:00Z", "workflowName": "CI"},
                {"__typename": "StatusContext", "context": "deploy", "state": "SUCCESS",
                 "startedAt": "2026-01-02T00:00:00Z"}]});
        assert_eq!(
            derived::pr_facts(&pr_view_shape(&gql)),
            derived::pr_facts(&gh_view)
        );
        assert_eq!(derived::pr_facts(&gh_view)["state"], "green");
    }
}
