use std::sync::LazyLock;

use podio_state::Collection;
use regex::Regex;
use serde_json::{json, Number, Value};

use super::clock;
use super::common::{
    die, domain_of, find, log_change, now, obj, out, pairs, py_str, repr, text, Res,
};
use crate::scope::Ctx;

const TIERS: &str = "('central', 'domain', 'deploy', 'host', 'legacy')";
const STATES: &str = "('moving', 'waiting', 'blocked', 'idle', 'done')";
const SELF_FIELDS: [&str; 7] = [
    "finished",
    "next",
    "note",
    "outcome",
    "parked_until",
    "state",
    "waiting_on",
];
const NEXT_MAX: usize = 200;

static REPO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$").expect("pattern compiles"));
static BUDGET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*\$?\s*([0-9]+(?:\.[0-9]+)?)\s*(?:/\s*(week|month))?\s*$")
        .expect("pattern compiles")
});

#[derive(clap::Args)]
pub(crate) struct Flags {
    #[arg(long)]
    tier: Option<String>,
    #[arg(long)]
    id: Option<String>,
    #[arg(long)]
    env: Option<String>,
    #[arg(long)]
    link: Option<String>,
    #[arg(long)]
    machine: Option<String>,
    #[arg(long)]
    repo: Option<String>,
    #[arg(long)]
    outcome: Option<String>,
    /// Dollars, e.g. 60 or '$60 / week'.
    #[arg(long)]
    budget: Option<String>,
    #[arg(long, default_value = "week", value_parser = ["week", "month"])]
    period: String,
}

#[derive(clap::Subcommand)]
pub(crate) enum Verb {
    /// Add a thread to the roster.
    Add {
        name: String,
        #[command(flatten)]
        flags: Flags,
    },
    /// Set fields: key=value, e.g. state=blocked note=...
    Set {
        name: String,
        fields: Vec<String>,
        #[command(flatten)]
        flags: Flags,
    },
    /// Remove a thread.
    Rm { name: String },
    /// The roster.
    List,
    /// Retire the old steward threads and hand their PRs back to their domains.
    RetireStewards {
        /// Print what it would retire.
        #[arg(long)]
        dry_run: bool,
    },
}

fn parse_budget(v: &str) -> Res<(f64, Option<String>)> {
    match BUDGET.captures(v) {
        Some(m) => Ok((
            m[1].parse().unwrap_or(0.0),
            m.get(2).map(|p| p.as_str().to_string()),
        )),
        None => die(format!(
            "budget: a number of dollars, optionally with a period, e.g. 60 or '$60 / week'; got {}",
            repr(v)
        )),
    }
}

fn number(x: f64) -> Value {
    Number::from_f64(x).map_or(Value::Null, Value::Number)
}

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    if let Verb::RetireStewards { dry_run } = verb {
        return retire_stewards(ctx, dry_run);
    }
    if let Verb::List = verb {
        let st = super::read(ctx)?.read()?;
        let rows = st
            .list(Collection::Threads)
            .iter()
            .map(|t| {
                let mut t = t.clone();
                if let Some(label) = crate::skill::row_label(&st.meta, &t) {
                    obj(&mut t).insert("skill_shown".into(), json!(label));
                }
                t
            })
            .collect();
        out(&Value::Array(rows));
        return Ok(());
    }
    let actor = super::actor(ctx)?;
    let dom = domain_of(&actor).map(str::to_string);
    let (name, fields): (&str, &[String]) = match &verb {
        Verb::Add { name, .. } | Verb::Rm { name } => (name, &[]),
        Verb::Set { name, fields, .. } => (name, fields),
        Verb::List | Verb::RetireStewards { .. } => unreachable!(),
    };
    let budget = match &verb {
        Verb::Add { flags, .. } => flags
            .budget
            .as_deref()
            .map(parse_budget)
            .transpose()?
            .map(|b| b.0),
        _ => None,
    };
    if let Some(dom) = &dom {
        let own_only = matches!(verb, Verb::Set { .. })
            && name == dom
            && pairs(fields)?
                .iter()
                .all(|(k, _)| SELF_FIELDS.contains(&k.as_str()));
        if !own_only {
            return die(format!(
                "the roster is central's; a domain may only `podio thread set {dom} {}=...`",
                SELF_FIELDS.join("|")
            ));
        }
    }
    if let Verb::Add { flags, .. } | Verb::Set { flags, .. } = &verb {
        if flags.repo.as_deref().is_some_and(|r| !REPO.is_match(r)) {
            return die("--repo: <owner>/<repo>, as on GitHub");
        }
    }
    let result = super::write(ctx, |st, _| match verb {
        Verb::Add { name, flags } => {
            let tier = flags.tier.unwrap_or_default();
            if !["central", "domain", "deploy", "host", "legacy"].contains(&tier.as_str()) {
                return die(format!("tier: one of {TIERS}"));
            }
            if st
                .list(Collection::Threads)
                .iter()
                .any(|t| text(t, "name") == Some(&name))
            {
                return die(format!(
                    "thread {} exists; use `podio thread set`",
                    repr(&name)
                ));
            }
            let mut t = serde_json::Map::new();
            let mut put = |k: &str, v: Option<Value>| {
                if let Some(v) = v {
                    t.insert(k.into(), v);
                }
            };
            put("name", Some(json!(name)));
            put("tier", Some(json!(tier)));
            put("thread_id", flags.id.map(Value::from));
            put("env", flags.env.map(Value::from));
            put("link", flags.link.map(Value::from));
            put("machine", flags.machine.map(Value::from));
            put("repo", flags.repo.map(Value::from));
            put("outcome", flags.outcome.map(Value::from));
            put("state", Some(json!("moving")));
            put("budget", budget.map(number));
            put("period", Some(json!(flags.period)));
            put("added", Some(json!(now())));
            let t = Value::Object(t);
            st.list_mut(Collection::Threads).push(t.clone());
            log_change(st, &format!("{name} ({tier}) joined the roster."));
            Ok(t)
        }
        Verb::Set { name, fields, .. } => {
            let i = find(st, Collection::Threads, "name", &name, "thread")?;
            let roster: Vec<String> = st
                .list(Collection::Threads)
                .iter()
                .map(|t| py_str(t.get("name")))
                .collect();
            let given = pairs(&fields)?;
            let t = &mut st.list_mut(Collection::Threads)[i];
            for (k, v) in &given {
                set_field(obj(t), &roster, k, v)?;
            }
            if given.iter().any(|(k, _)| SELF_FIELDS.contains(&k.as_str())) {
                obj(t).insert("updated".into(), json!(now()));
            }
            Ok(t.clone())
        }
        Verb::Rm { name } => {
            let i = find(st, Collection::Threads, "name", &name, "thread")?;
            st.list_mut(Collection::Threads).remove(i);
            log_change(st, &format!("{name} left the roster."));
            Ok(json!({"removed": name}))
        }
        Verb::List | Verb::RetireStewards { .. } => unreachable!(),
    })?;
    out(&result);
    Ok(())
}

fn set_field(t: &mut serde_json::Map<String, Value>, roster: &[String], k: &str, v: &str) -> Res {
    if ["skill", "skill_version", "skill_hash"].contains(&k) {
        return die(format!(
            "{k} is set only by podio launch --skill and podio skill reload"
        ));
    }
    if k == "repo" && !REPO.is_match(v) {
        return die("repo: <owner>/<repo>, as on GitHub");
    }
    if k == "tier" && !["central", "domain", "deploy", "host", "legacy"].contains(&v) {
        return die(format!("tier: one of {TIERS}"));
    }
    if k == "state" && !["moving", "waiting", "blocked", "idle", "done"].contains(&v) {
        return die(format!("state: one of {STATES}"));
    }
    let mut v = v.to_string();
    if k == "parked_until" && !v.is_empty() {
        let full = if v.contains('T') {
            v
        } else {
            format!("{v}T23:59:59")
        };
        match clock::parse_local(&full) {
            Some(secs) => v = clock::iso_local(secs),
            None => {
                return die(
                    "parked_until: a date or time, e.g. 2026-12-09 or 2026-12-09T09:00 (empty clears it)",
                )
            }
        }
    }
    if k == "waiting_on" && !v.is_empty() {
        let who = v.split(':').next().unwrap_or("");
        if !roster.iter().any(|n| n == who) {
            return die(format!(
                "waiting_on: <roster thread>[:<milestone id>] (empty clears it), not {}",
                repr(&v)
            ));
        }
    }
    if k == "finished" {
        let mut done: Vec<Value> = if v.is_empty() {
            vec![]
        } else {
            let mut kept: Vec<Value> = t
                .get("finished")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|m| m.as_str() != Some(&v))
                .cloned()
                .collect();
            kept.push(json!(v));
            kept
        };
        let skip = done.len().saturating_sub(30);
        done.drain(..skip);
        t.insert("finished".into(), Value::Array(done));
        return Ok(());
    }
    if (k == "parked_until" || k == "waiting_on") && v.is_empty() {
        t.shift_remove(k);
        return Ok(());
    }
    if k == "next" && v.chars().count() > NEXT_MAX {
        return die(format!(
            "next: at most {NEXT_MAX} characters; put detail in the note"
        ));
    }
    if k == "budget" {
        let (amount, period) = parse_budget(&v)?;
        t.insert("budget".into(), number(amount));
        if let Some(p) = period {
            t.insert("period".into(), json!(p));
        }
        return Ok(());
    }
    t.insert(k.into(), json!(v));
    Ok(())
}

static STEWARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:steward/([a-z0-9][a-z0-9-]*?)(?:-\d+)?|([a-z0-9][a-z0-9-]*)-steward)$")
        .expect("pattern compiles")
});

fn old_steward(t: &Value) -> bool {
    let n = text(t, "name").unwrap_or("");
    text(t, "tier") == Some("steward") || n.starts_with("steward/") || n.ends_with("-steward")
}

fn old_steward_domain(t: &Value) -> Option<String> {
    if let Some(d) = text(t, "domain").filter(|d| !d.is_empty()) {
        return Some(d.to_string());
    }
    let m = STEWARD.captures(text(t, "name").unwrap_or(""))?;
    m.get(1)
        .or_else(|| m.get(2))
        .map(|g| g.as_str().to_string())
}

fn retire_stewards(ctx: &Ctx, dry_run: bool) -> Res {
    let scope = ctx
        .scope()
        .map_err(|e| super::common::invalid(&e))?
        .to_string();
    let res = super::write(ctx, |st, _| {
        let row = |t: &Value| {
            json!({"name": t.get("name"), "thread_id": t.get("thread_id"), "env": t.get("env"),
                   "link": t.get("link"), "domain": old_steward_domain(t),
                   "prs": t.get("prs").filter(|p| super::common::is_set(Some(p))).cloned().unwrap_or_else(|| json!([]))})
        };
        let gone: Vec<usize> = st
            .list(Collection::Threads)
            .iter()
            .enumerate()
            .filter(|(_, t)| old_steward(t) && text(t, "state") != Some("done"))
            .map(|(i, _)| i)
            .collect();
        let res: Vec<Value> = gone
            .iter()
            .map(|&i| row(&st.list(Collection::Threads)[i]))
            .collect();
        if dry_run {
            return Ok(res);
        }
        for (&i, r) in gone.iter().zip(&res) {
            let t = obj(&mut st.list_mut(Collection::Threads)[i]);
            t.insert("state".into(), json!("done"));
            t.insert(
                "note".into(),
                json!(format!(
                    "steward retired (decision 2140): PRs are back with {}",
                    r["domain"].as_str().unwrap_or("central")
                )),
            );
            t.insert("updated".into(), json!(now()));
        }
        if !gone.is_empty() {
            log_change(
                st,
                &format!(
                    "Retired {} steward thread{}; their PRs are back with their domains.",
                    gone.len(),
                    if gone.len() == 1 { "" } else { "s" }
                ),
            );
        }
        Ok(res)
    })?;
    if dry_run {
        out(&json!({"dry_run": true, "retired": res}));
        return Ok(());
    }
    let mut by: Vec<(String, Vec<String>)> = Vec::new();
    for r in &res {
        let dom = r["domain"].as_str().unwrap_or("").to_string();
        let prs = r["prs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(str::to_string));
        match by.iter_mut().find(|(d, _)| *d == dom) {
            Some(e) => e.1.extend(prs),
            None => by.push((dom, prs.collect())),
        }
    }
    let exe = std::env::current_exe().map_err(|e| super::common::invalid(&e.to_string()))?;
    let mut told = Vec::new();
    for (dom, prs) in by {
        if dom.is_empty() || prs.is_empty() {
            continue;
        }
        let mut unique: Vec<String> = Vec::new();
        for p in prs {
            if !unique.contains(&p) {
                unique.push(p);
            }
        }
        let msg = format!(
            "Stewards are retired (decision 2140). These PRs your stewards held are yours again: drive each to a Merge card or close it.\n{}",
            unique.iter().map(|u| format!("- {u}")).collect::<Vec<_>>().join("\n")
        );
        let exe = exe.display().to_string();
        let call = crate::machine::exec::Call::new(&[
            exe.as_str(),
            "send",
            &dom,
            "-",
            "--kind",
            "request",
            "--ref",
            "retire-stewards",
            "--scope",
            &scope,
        ])
        .stdin(msg);
        use crate::machine::exec::Sys;
        let r = crate::machine::exec::Real.run(&call);
        told.push(match r {
            Ok(r) if r.ok() => json!({"domain": dom, "delivered": true}),
            Ok(r) => {
                let why = if r.stderr.trim().is_empty() {
                    r.stdout
                } else {
                    r.stderr
                };
                json!({"domain": dom, "delivered": false, "error": crate::machine::tail(&why, 500)})
            }
            Err(e) => json!({"domain": dom, "delivered": false, "error": format!("{e:?}")}),
        });
    }
    out(&json!({"retired": res, "told": told}));
    Ok(())
}
