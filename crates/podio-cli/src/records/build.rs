//! `podio build` writes the scope's status page from state, GitHub and the machines; `podio pull`
//! is central's scheduled check on top of it.

use std::process::ExitCode;

use podio_state::{Collection, State};
use serde_json::{json, Value};

use super::common::{die, dumps, invalid, is_set, log_change, now, out, text, Res};
use super::derived::{self, Limits};
use super::github::gh;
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
    let (ok, stdout, _) = gh(&["api", "rate_limit"]);
    let ratio = super::github::budget_ratio(&stdout);
    match ratio {
        Some(r) if ok => r * 100.0 >= reserve_percent as f64,
        _ => true,
    }
}

/// Every open PR's facts from GitHub, read in parallel; the errors as `<url>: <why>`.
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
    let read = |url: &String| {
        let (ok, stdout, stderr) = gh(&[
            "pr",
            "view",
            url,
            "--json",
            "number,title,state,isDraft,mergedAt,reviewDecision,statusCheckRollup,mergeable",
        ]);
        match serde_json::from_str::<Value>(&stdout) {
            Ok(d) if ok => Ok(derived::pr_facts(&d)),
            _ => Err(machine::tail(&stderr, 120)),
        }
    };
    let results: Vec<Result<Value, String>> = urls
        .chunks(workers.max(1))
        .flat_map(|chunk| {
            std::thread::scope(|s| {
                let hs: Vec<_> = chunk.iter().map(|u| s.spawn(move || read(u))).collect();
                hs.into_iter()
                    .map(|h| h.join().unwrap_or_else(|_| Err("gh read failed".into())))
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
    let (facts, errors) = match &snap {
        Some(s) if !a.local && machine::which("gh", &[]).is_some() && gh_budget_ok(reserve) => {
            refresh_prs(s, workers)
        }
        _ => (Vec::new(), Vec::new()),
    };
    let mark = !(a.no_mark || a.print);
    let scope_dir = crate::skill::scope_dir(ctx).or_else(die)?;
    let (st, news) = super::write(ctx, |st, _| {
        derived::apply_pr_facts(st, &facts);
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
        println!("{}", crate::messages::indented(&v, 2));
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
    let (r, new, status, notify) = super::write(ctx, |st, _| {
        let mut lim = limits(st);
        if let Some(h) = a.stale_hours {
            lim.stale = h;
        }
        if let Some(h) = a.stall_hours {
            lim.stall = h;
        }
        let r = derived::pull_report(st, lim, super::clock::now_secs(), &events)?;
        let notify = super::notify::pending(st, built.get("url").and_then(Value::as_str));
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
    let previous = r["previous_pull"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("never");
    println!(
        "pull {scope}: {} (previous pull {previous})",
        text(&built, "headline").unwrap_or("")
    );
    for x in built
        .get("since_last_build")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        println!("answered: {}", dumps(x));
    }
    let inbox = strings(&r["inbox"]);
    println!("inbox: {} unread", inbox.len());
    for line in &inbox {
        println!("  {line}");
    }
    let undelivered = strings(&r["undelivered"]);
    println!("owed: {}; undelivered: {}", r["owed"], undelivered.len());
    for line in &undelivered {
        println!("  {line}");
    }
    let section = |title: String, key: &str| {
        let lines = strings(&r[key]);
        if !lines.is_empty() {
            println!("{title}");
            for line in lines {
                println!("  {line}");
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
    println!("direct: {}", dumps(&r["direct"]));
    println!("notify: {}", dumps(&json!(notify)));
    for p in strings(built.get("problems").unwrap_or(&Value::Null)) {
        println!("problem: {p}");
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
