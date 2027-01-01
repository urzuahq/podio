use std::fmt::Write as _;
use std::sync::LazyLock;

use podio_state::{Actor, Collection, Event, State};
use regex::Regex;
use serde_json::{json, Map, Value};

use super::clock;
use super::common::{die, is_set, out, py_str, repr, text, Res};
use super::derive::{settled, todo_open};
use super::github::gh;
use crate::scope::Ctx;

const FRESHNESS_DEFAULT: &str = "always";
const KINDS: [&str; 4] = ["todo", "decision", "pr", "deploy"];

static PR_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:https://github\.com/)?([A-Za-z0-9._-]+)/([A-Za-z0-9._-]+)(?:/pull/|#)([1-9][0-9]{0,9})/?$",
    )
    .expect("pattern compiles")
});

#[derive(clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "one clap flag per option")]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct Args {
    #[command(subcommand)]
    cmd: Option<Sub>,
    /// todo:ID, decision:ID, deploy:ID, pr:OWNER/REPO#N or a PR URL; none briefs everything open.
    items: Vec<String>,
    /// Read the PRs' live state from GitHub, whatever `report.github` says.
    #[arg(long, conflicts_with = "no_github")]
    github: bool,
    /// Don't read GitHub, whatever `report.github` says.
    #[arg(long)]
    no_github: bool,
    /// What changed since this RFC 3339 time instead of since the caller's last brief.
    #[arg(long, value_name = "RFC3339")]
    since: Option<String>,
    /// Print the effective report policy as JSON and stop.
    #[arg(long)]
    policy: bool,
    /// Brief even when `report.freshness` says the last brief is still fresh.
    #[arg(long)]
    force: bool,
}

#[derive(clap::Subcommand)]
enum Sub {
    /// Set the scope's report config (central only); fields not given are kept.
    Config {
        /// always, on-pull or max-age:<minutes>.
        #[arg(long)]
        freshness: Option<String>,
        /// Whether a brief reads live PR state from GitHub by default.
        #[arg(long)]
        github: Option<bool>,
    },
}

fn set_config(freshness: Option<String>, github: Option<bool>, ctx: &Ctx) -> Res {
    if freshness.is_none() && github.is_none() {
        return die("brief config needs --freshness and/or --github");
    }
    if let Some(f) = freshness.as_deref() {
        if Freshness::parse(f).is_none() {
            return die(format!(
                "--freshness {}: always, on-pull or max-age:<minutes>",
                repr(f)
            ));
        }
    }
    let report = super::write(ctx, |st, _| {
        let mut report = match st.meta.get("report") {
            Some(Value::Object(o)) => o.clone(),
            _ => Map::new(),
        };
        if let Some(f) = &freshness {
            report.insert("freshness".into(), json!(f));
        }
        if let Some(g) = github {
            report.insert("github".into(), json!(g));
        }
        st.meta
            .insert("report".into(), Value::Object(report.clone()));
        Ok(report)
    })?;
    out(&json!({"report": report}));
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Freshness {
    Always,
    OnPull,
    MaxAge(i64),
}

impl Freshness {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "always" => Some(Self::Always),
            "on-pull" => Some(Self::OnPull),
            _ => {
                let n = s.strip_prefix("max-age:")?;
                let ok = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
                n.parse().ok().filter(|m| ok && *m > 0).map(Self::MaxAge)
            }
        }
    }
}

struct Config {
    freshness: Freshness,
    freshness_text: String,
    github: bool,
    errors: Vec<String>,
}

fn config(st: &State) -> Config {
    let mut c = Config {
        freshness: Freshness::Always,
        freshness_text: FRESHNESS_DEFAULT.into(),
        github: false,
        errors: Vec::new(),
    };
    let Some(report) = st.meta.get("report") else {
        return c;
    };
    let Some(report) = report.as_object() else {
        c.errors.push("report: an object".into());
        return c;
    };
    match report.get("freshness") {
        None => {}
        Some(v) => match v.as_str().and_then(|s| Freshness::parse(s).map(|f| (s, f))) {
            Some((s, f)) => {
                c.freshness = f;
                c.freshness_text = s.into();
            }
            None => c
                .errors
                .push("report.freshness: always, on-pull or max-age:<minutes>".into()),
        },
    }
    match report.get("github") {
        None => {}
        Some(Value::Bool(b)) => c.github = *b,
        Some(_) => c.errors.push("report.github: true or false".into()),
    }
    c
}

enum Item {
    Todo(String),
    Decision(String),
    Deploy(String),
    Pr { repo: String, number: String },
}

/// `(owner/repo, number)`; a number past GraphQL's Int is no PR the API can be asked about.
fn pr_parts(s: &str) -> Option<(String, String)> {
    let m = PR_REF.captures(s)?;
    m[3].parse::<i32>().ok()?;
    Some((format!("{}/{}", &m[1], &m[2]), m[3].to_string()))
}

fn parse_item(arg: &str) -> Res<Item> {
    let usage = || {
        die(format!(
            "{arg:?}: an item is todo:ID, decision:ID, deploy:ID, pr:OWNER/REPO#N or a PR URL"
        ))
    };
    let pr = |rest: &str| pr_parts(rest).map(|(repo, number)| Item::Pr { repo, number });
    let item = match arg.split_once(':') {
        Some(("pr", rest)) => pr(rest),
        Some((kind @ ("todo" | "decision" | "deploy"), id))
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) =>
        {
            let id = id.trim_start_matches('0').to_string();
            Some(match kind {
                "todo" => Item::Todo(id),
                "decision" => Item::Decision(id),
                _ => Item::Deploy(id),
            })
        }
        _ => pr(arg),
    };
    match item {
        Some(i) => Ok(i),
        None => usage(),
    }
}

fn pr_url(repo: &str, number: &str) -> String {
    format!("https://github.com/{repo}/pull/{number}")
}

fn pr_ref_of_url(url: &str) -> Option<String> {
    let m = PR_REF.captures(url)?;
    Some(format!("pr:{}/{}#{}", &m[1], &m[2], &m[3]))
}

fn find<'a>(st: &'a State, coll: Collection, id: &str) -> Option<&'a Value> {
    st.list(coll).iter().find(|d| match d.get("id") {
        Some(Value::Number(n)) => n.to_string() == id,
        Some(Value::String(s)) => s == id,
        _ => false,
    })
}

fn put(o: &mut Map<String, Value>, k: &str, v: Option<&Value>) {
    if let Some(v) = v.filter(|v| is_set(Some(v))) {
        o.insert(k.into(), v.clone());
    }
}

/// An item's state from the store, and the PR it hangs on, if any.
struct Brief {
    item: Map<String, Value>,
    pr: Option<String>,
}

fn stale(o: &mut Map<String, Value>, why: &str) {
    o.insert("stale".into(), json!(true));
    o.insert("stale_reason".into(), json!(why));
}

fn missing(reference: &str) -> Brief {
    let mut item = Map::new();
    item.insert("ref".into(), json!(reference));
    item.insert("state".into(), json!("missing"));
    stale(&mut item, "no longer in the store");
    Brief { item, pr: None }
}

fn todo_brief(t: &Value, reference: &str) -> Brief {
    let mut o = Map::new();
    o.insert("ref".into(), json!(reference));
    o.insert("kind".into(), json!("todo"));
    put(&mut o, "title", t.get("title"));
    let (state, at, by, via) = if is_set(t.get("done_at")) {
        ("done", "done_at", "done_by", "done_via")
    } else if is_set(t.get("skipped_at")) {
        ("skipped", "skipped_at", "skipped_by", "skipped_via")
    } else {
        ("open", "", "", "")
    };
    o.insert("state".into(), json!(state));
    o.insert("stale".into(), json!(!todo_open(t)));
    if !todo_open(t) {
        o.insert("stale_reason".into(), json!(state));
        put(&mut o, "at", t.get(at));
        put(&mut o, "by", t.get(by));
        put(&mut o, "via", t.get(via));
    }
    put(&mut o, "since", t.get("since"));
    put(&mut o, "due", t.get("due"));
    put(&mut o, "domain", t.get("domain"));
    if let Some(n) = t
        .get("notes")
        .and_then(Value::as_array)
        .and_then(|n| n.last())
    {
        o.insert("last_note".into(), n.clone());
    }
    let url = t.get("merge").and_then(|m| text(m, "url"));
    let pr = url
        .filter(|u| u.starts_with("https://github.com/") && pr_parts(u).is_some())
        .map(str::to_string);
    match (&pr, url) {
        (Some(u), _) => {
            o.insert("pr".into(), json!(u));
        }
        (None, Some(u)) => {
            o.insert("pr_skipped".into(), json!(u));
            o.insert("pr_skipped_reason".into(), json!("not a GitHub PR URL"));
        }
        (None, None) => {}
    }
    Brief { item: o, pr }
}

fn decision_brief(d: &Value, reference: &str) -> Brief {
    let mut o = Map::new();
    o.insert("ref".into(), json!(reference));
    o.insert("kind".into(), json!("decision"));
    put(&mut o, "title", d.get("title"));
    let (state, at) = if is_set(d.get("answered_at")) {
        ("answered", "answered_at")
    } else if is_set(d.get("closed_at")) {
        ("closed", "closed_at")
    } else {
        ("open", "")
    };
    o.insert("state".into(), json!(state));
    if is_set(d.get("superseded")) {
        o.insert("stale".into(), json!(true));
        o.insert("stale_reason".into(), json!("superseded"));
    } else {
        o.insert("stale".into(), json!(settled(d)));
        if settled(d) {
            o.insert("stale_reason".into(), json!(state));
        }
    }
    if settled(d) {
        put(&mut o, "at", d.get(at));
        put(&mut o, "by", d.get("by"));
        put(&mut o, "via", d.get("via"));
        put(&mut o, "answer", d.get("answer"));
        put(&mut o, "closed", d.get("closed"));
    }
    put(&mut o, "since", d.get("since"));
    put(&mut o, "domain", d.get("domain"));
    Brief { item: o, pr: None }
}

fn deploy_brief(d: &Value, reference: &str) -> Brief {
    let mut o = Map::new();
    o.insert("ref".into(), json!(reference));
    o.insert("kind".into(), json!("deploy"));
    put(&mut o, "title", d.get("title"));
    let state = text(d, "state").unwrap_or("queued");
    o.insert("state".into(), json!(state));
    let finished = matches!(state, "done" | "failed" | "rolled-back");
    o.insert("stale".into(), json!(finished));
    if finished {
        o.insert("stale_reason".into(), json!(state));
        put(&mut o, "at", d.get("finished"));
    }
    put(&mut o, "requested", d.get("requested"));
    put(&mut o, "domain", d.get("domain"));
    Brief { item: o, pr: None }
}

fn pr_brief(st: &State, url: &str, reference: &str) -> Brief {
    let mut o = Map::new();
    o.insert("ref".into(), json!(reference));
    o.insert("kind".into(), json!("pr"));
    o.insert("url".into(), json!(url));
    if let Some(p) = st.get(Collection::Prs, url) {
        put(&mut o, "title", p.get("title"));
        let state = text(p, "state").unwrap_or("tracked");
        o.insert("state".into(), json!(state));
        put(&mut o, "head", p.get("head"));
        put(&mut o, "domain", p.get("domain"));
        if matches!(state, "merged" | "closed") {
            stale(&mut o, state);
            put(&mut o, "at", p.get("merged_at"));
        } else {
            o.insert("stale".into(), json!(false));
        }
    } else {
        o.insert("state".into(), json!("untracked"));
        o.insert("stale".into(), json!(false));
    }
    Brief {
        item: o,
        pr: Some(url.to_string()),
    }
}

fn brief_of(st: &State, item: &Item) -> Brief {
    match item {
        Item::Todo(id) => {
            let r = format!("todo:{id}");
            find(st, Collection::Todos, id).map_or_else(|| missing(&r), |t| todo_brief(t, &r))
        }
        Item::Decision(id) => {
            let r = format!("decision:{id}");
            find(st, Collection::Decisions, id)
                .map_or_else(|| missing(&r), |d| decision_brief(d, &r))
        }
        Item::Deploy(id) => {
            let r = format!("deploy:{id}");
            find(st, Collection::Deploys, id).map_or_else(|| missing(&r), |d| deploy_brief(d, &r))
        }
        Item::Pr { repo, number } => {
            pr_brief(st, &pr_url(repo, number), &format!("pr:{repo}#{number}"))
        }
    }
}

/// Everything the person still has open, for a brief that names no items.
fn open_items(st: &State) -> Vec<Item> {
    let id = |d: &Value| py_str(d.get("id"));
    let mut v: Vec<Item> = Vec::new();
    v.extend(
        st.list(Collection::Todos)
            .iter()
            .filter(|t| todo_open(t))
            .map(|t| Item::Todo(id(t))),
    );
    v.extend(
        st.list(Collection::Decisions)
            .iter()
            .filter(|d| !settled(d) && !is_set(d.get("superseded")))
            .map(|d| Item::Decision(id(d))),
    );
    v.extend(
        st.list(Collection::Prs)
            .iter()
            .filter(|p| !matches!(text(p, "state"), Some("merged" | "closed")))
            .filter_map(|p| {
                let (repo, number) = pr_parts(text(p, "url")?)?;
                Some(Item::Pr { repo, number })
            }),
    );
    v.extend(
        st.list(Collection::Deploys)
            .iter()
            .filter(|d| matches!(text(d, "state"), Some("queued" | "waiting" | "deploying")))
            .map(|d| Item::Deploy(id(d))),
    );
    v
}

fn lower(v: Option<&Value>) -> Value {
    v.and_then(Value::as_str)
        .map_or(Value::Null, |s| json!(s.to_lowercase()))
}

/// One GraphQL call for every PR, aliased `p0`, `p1`, ...: the live fields of each, or why not.
pub(super) fn live(urls: &[String]) -> Result<Vec<Value>, String> {
    let mut q = String::from("query{");
    for (i, url) in urls.iter().enumerate() {
        let (repo, number) = pr_parts(url).ok_or("not a PR url")?;
        let (owner, name) = repo.split_once('/').ok_or("not a PR url")?;
        let _ = write!(
            q,
            "p{i}:repository(owner:\"{owner}\",name:\"{name}\"){{pullRequest(number:{number}){{state merged mergedAt headRefOid mergeable reviewDecision isDraft}}}}",
        );
    }
    q.push('}');
    let (ok, stdout, stderr) = gh(&["api", "graphql", "-f", &format!("query={q}")]);
    let doc: Option<Value> = serde_json::from_str(&stdout).ok();
    let data = doc.as_ref().and_then(|d| d.get("data"));
    let Some(data) = data.filter(|d| d.is_object()) else {
        let first_error = doc
            .as_ref()
            .and_then(|d| d.get("errors"))
            .and_then(|e| e.get(0))
            .and_then(|e| text(e, "message"));
        let why = first_error.map_or(stderr.as_str(), |m| m);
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
        .map(
            |i| match data.get(format!("p{i}")).and_then(|r| r.get("pullRequest")) {
                Some(pr) if pr.is_object() => json!({
                    "status": "ok",
                    "state": lower(pr.get("state")),
                    "merged": pr.get("merged").and_then(Value::as_bool).unwrap_or(false),
                    "merged_at": pr.get("mergedAt").cloned().unwrap_or(Value::Null),
                    "head": pr.get("headRefOid").cloned().unwrap_or(Value::Null),
                    "mergeable": lower(pr.get("mergeable")),
                    "review_decision": lower(pr.get("reviewDecision")),
                    "draft": pr.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
                }),
                _ => json!({"status": "unavailable", "reason": "not found on GitHub"}),
            },
        )
        .collect())
}

/// What the PR's live state, or the store's, means for the item hanging on it.
fn apply_pr(b: &mut Brief, st: &State, live: Option<&Value>) {
    let Some(url) = b.pr.clone() else { return };
    let item = &mut b.item;
    let is_pr = item.get("kind") == Some(&json!("pr"));
    if let Some(l) = live {
        item.insert("live".into(), l.clone());
    }
    let ended = live
        .filter(|l| l.get("status") == Some(&json!("ok")))
        .and_then(|l| text(l, "state").filter(|s| matches!(*s, "merged" | "closed")))
        .or_else(|| {
            st.get(Collection::Prs, &url)
                .and_then(|p| text(p, "state"))
                .filter(|s| matches!(*s, "merged" | "closed"))
        });
    let was_stale = item.get("stale") == Some(&json!(true));
    if let Some(state) = ended.filter(|_| !was_stale) {
        if is_pr {
            item.insert("state".into(), json!(state));
        }
        stale(
            item,
            &if is_pr {
                state.to_string()
            } else {
                format!("its PR is {state}")
            },
        );
    }
    if is_pr {
        if let Some(l) = live.filter(|l| l.get("status") == Some(&json!("ok"))) {
            if let Some(s) = text(l, "state") {
                item.insert("state".into(), json!(s));
            }
        }
    }
}

fn changed_entry(e: &Event) -> Option<(String, Vec<String>)> {
    let (item, verb) = e.kind.split_once('.')?;
    if !KINDS.contains(&item) {
        return None;
    }
    let key = e.key.as_deref()?;
    let reference = if item == "pr" {
        pr_ref_of_url(key).unwrap_or_else(|| format!("pr:{key}"))
    } else {
        format!("{item}:{key}")
    };
    let set = e.payload.get("set").and_then(Value::as_object);
    let has = |k: &str| set.is_some_and(|s| s.contains_key(k));
    let unset = |k: &str| {
        e.payload
            .get("unset")
            .and_then(Value::as_array)
            .is_some_and(|u| u.iter().any(|x| x.as_str() == Some(k)))
    };
    let mut labels: Vec<String> = Vec::new();
    match (item, verb) {
        (_, "add") => labels.push("added".into()),
        (_, "remove") => labels.push("removed".into()),
        ("todo", "update") => {
            for (field, label) in [
                ("done_at", "done"),
                ("skipped_at", "skipped"),
                ("merge", "repinned"),
                ("notes", "noted"),
            ] {
                if has(field) {
                    labels.push(label.into());
                }
            }
            if unset("done_at") || unset("skipped_at") {
                labels.push("reopened".into());
            }
            if labels.is_empty() {
                labels.push("edited".into());
            }
        }
        ("decision", "update") => {
            for (field, label) in [("answered_at", "answered"), ("closed_at", "closed")] {
                if has(field) {
                    labels.push(label.into());
                }
            }
            if labels.is_empty() {
                labels.push("edited".into());
            }
        }
        ("pr", "update") => {
            if let Some(s) = set.and_then(|s| s.get("state")).and_then(Value::as_str) {
                labels.push(s.into());
            }
            if has("head") {
                labels.push("repinned".into());
            }
        }
        ("deploy", "update") => {
            if let Some(s) = set.and_then(|s| s.get("state")).and_then(Value::as_str) {
                labels.push(s.into());
            }
        }
        _ => {}
    }
    (!labels.is_empty()).then_some((reference, labels))
}

fn changed(events: &[Event], me: &str) -> Vec<Value> {
    let mut rows: Vec<(String, Vec<String>, String, String)> = Vec::new();
    for e in events.iter().filter(|e| e.actor != me) {
        let Some((reference, labels)) = changed_entry(e) else {
            continue;
        };
        match rows.iter_mut().find(|r| r.0 == reference) {
            Some(r) => {
                for l in labels {
                    if !r.1.contains(&l) {
                        r.1.push(l);
                    }
                }
                r.2.clone_from(&e.actor);
                r.3.clone_from(&e.ts);
            }
            None => rows.push((reference, labels, e.actor.clone(), e.ts.clone())),
        }
    }
    rows.into_iter()
        .map(|(r, c, by, at)| json!({"ref": r, "changes": c, "by": by, "at": at}))
        .collect()
}

fn age_minutes(ts: &str) -> Option<i64> {
    Some((clock::now_secs() - clock::parse(ts)?).max(0) / 60)
}

fn base(status: &str, next: Option<(String, String)>) -> Map<String, Value> {
    let mut o = Map::new();
    o.insert("status".into(), json!(status));
    o.insert("next_action".into(), json!(next.as_ref().map(|n| &n.0)));
    o.insert(
        "next_action_reason".into(),
        json!(next.as_ref().map(|n| &n.1)),
    );
    o.insert("next_action_inputs".into(), json!([]));
    o
}

pub(super) fn run(a: Args, ctx: &Ctx) -> Res {
    if let Some(Sub::Config { freshness, github }) = a.cmd {
        return set_config(freshness, github, ctx);
    }
    let actor = super::actor(ctx)?;
    let me = actor.to_string();
    let store = super::read(ctx)?;
    let since_epoch = match a.since.as_deref().filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => match clock::parse(s) {
            Some(t) => Some(t),
            None => return die(format!("invalid isoformat string: {}", repr(s))),
        },
    };
    let upto = store.last_event_id()?;
    let previous = store.last_event("brief", &me)?;
    let st = store.read()?;
    let cfg = config(&st);

    if a.policy {
        let age = previous.as_ref().and_then(|p| age_minutes(&p.ts));
        let fresh = matches!((cfg.freshness, age), (Freshness::MaxAge(n), Some(m)) if m < n);
        let mut o = Map::new();
        o.insert("freshness".into(), json!(cfg.freshness_text));
        o.insert("github".into(), json!(cfg.github));
        o.insert("actor".into(), json!(me));
        o.insert("last_brief".into(), json!(previous.as_ref().map(|p| &p.ts)));
        o.insert("age_minutes".into(), json!(age));
        o.insert("fresh".into(), json!(fresh));
        if !cfg.errors.is_empty() {
            o.insert("config_errors".into(), json!(cfg.errors));
        }
        out(&Value::Object(o));
        return Ok(());
    }

    if let (Freshness::MaxAge(n), true, None, false, Some(p)) = (
        cfg.freshness,
        a.items.is_empty(),
        since_epoch,
        a.force,
        previous.as_ref(),
    ) {
        if let Some(m) = age_minutes(&p.ts).filter(|m| m < &n) {
            let mut o = base("fresh", None);
            o.insert("fresh".into(), json!(true));
            o.insert("last_brief".into(), json!(p.ts));
            o.insert("age_minutes".into(), json!(m));
            out(&Value::Object(o));
            return Ok(());
        }
    }

    let window: Option<(String, Vec<Event>)> = match (since_epoch, previous.as_ref()) {
        (Some(t), _) => Some((
            a.since.clone().unwrap_or_default(),
            store
                .events(None, 0)?
                .into_iter()
                .filter(|e| e.id <= upto && clock::parse(&e.ts).is_some_and(|x| x >= t))
                .collect(),
        )),
        (None, Some(p)) => {
            let from = p
                .payload
                .get("upto")
                .and_then(Value::as_i64)
                .unwrap_or(p.id);
            Some((
                p.ts.clone(),
                store
                    .events(None, from)?
                    .into_iter()
                    .filter(|e| e.id <= upto)
                    .collect(),
            ))
        }
        (None, None) => None,
    };

    let refs: Vec<Item> = if a.items.is_empty() {
        open_items(&st)
    } else {
        a.items
            .iter()
            .map(|i| parse_item(i))
            .collect::<Res<Vec<_>>>()?
    };
    let mut briefs: Vec<Brief> = refs.iter().map(|i| brief_of(&st, i)).collect();

    let github_on = a.github || (cfg.github && !a.no_github);
    let mut urls: Vec<String> = Vec::new();
    for u in briefs.iter().filter_map(|b| b.pr.clone()) {
        if !urls.contains(&u) {
            urls.push(u);
        }
    }
    let mut github = json!({"status": "off"});
    let mut results: Vec<Value> = Vec::new();
    if github_on {
        if urls.is_empty() {
            github = json!({"status": "ok", "prs": 0});
        } else {
            match live(&urls) {
                Ok(r) => {
                    github = json!({"status": "ok", "prs": urls.len()});
                    results = r;
                }
                Err(reason) => github = json!({"status": "unavailable", "reason": reason}),
            }
        }
    }
    for b in &mut briefs {
        let l =
            b.pr.as_ref()
                .and_then(|u| urls.iter().position(|x| x == u))
                .and_then(|i| results.get(i));
        apply_pr(b, &st, l);
    }

    let mut o = match github.get("reason").and_then(Value::as_str) {
        Some(why) => base(
            "partial",
            Some((
                "podio brief --github".into(),
                format!("GitHub was unavailable: {why}"),
            )),
        ),
        None => base("ok", None),
    };
    o.insert("actor".into(), json!(me));
    o.insert("since".into(), json!(window.as_ref().map(|w| &w.0)));
    o.insert(
        "items".into(),
        json!(briefs.into_iter().map(|b| b.item).collect::<Vec<_>>()),
    );
    o.insert(
        "changed".into(),
        Value::Array(window.map_or_else(Vec::new, |w| changed(&w.1, &me))),
    );
    o.insert("github".into(), github);
    o.insert(
        "recorded".into(),
        json!(record(
            ctx,
            &actor,
            previous.as_ref(),
            upto,
            o["items"].as_array().map_or(0, Vec::len)
        )),
    );
    if !cfg.errors.is_empty() {
        o.insert("config_errors".into(), json!(cfg.errors));
    }
    out(&Value::Object(o));
    Ok(())
}

/// The one event the next brief reads its "since last" from.
fn record(ctx: &Ctx, actor: &Actor, previous: Option<&Event>, upto: i64, items: usize) -> bool {
    let Ok(store) = ctx.open() else { return false };
    // Nothing but briefs since the last one: its baseline already stands.
    if previous.is_some_and(|p| p.payload.get("upto").and_then(Value::as_i64) == Some(upto)) {
        return false;
    }
    store
        .append_event(
            actor,
            "brief",
            Some(&actor.to_string()),
            &json!({"upto": upto, "items": items}),
        )
        .is_ok()
}
