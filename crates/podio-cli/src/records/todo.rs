use podio_state::{Actor, Collection};
use serde_json::{json, Map, Value};

use super::common::{
    claim, die, domain_of, find, guard_owner, is_set, links, log_change, now, obj, out, py_str,
    repr, text, Res,
};
use super::derive::todo_open;
use super::github::{github_ask_repo, merge_repo, parse_merge, Probe};
use super::{card, clock};
use crate::scope::Ctx;

#[derive(clap::Args, Clone)]
pub(crate) struct Fields {
    #[arg(long)]
    why: Option<String>,
    #[arg(long)]
    domain: Option<String>,
    #[arg(long)]
    due: Option<String>,
    /// label=url
    #[arg(long)]
    link: Vec<String>,
    /// One step per flag, in order.
    #[arg(long)]
    step: Vec<String>,
    /// e.g. '5 min', 'needs the Mac'.
    #[arg(long)]
    size: Option<String>,
    #[arg(long)]
    urgent: bool,
    /// The PR the page's Merge button merges, at this exact head sha.
    #[arg(long, value_name = "URL@SHA")]
    merge: Option<String>,
    /// The record the page's Accept button accepts, as the person who clicks it, on the branch's tip.
    #[arg(long, num_args = 3, allow_hyphen_values = true, value_names = ["REPO", "BRANCH", "RECORD"])]
    accept: Option<Vec<String>>,
    /// With --accept: also set this field on the record; repeatable.
    #[arg(long = "set", value_name = "KEY: VALUE")]
    sets: Vec<String>,
    /// With --accept: add VALUE to KEY on another record (an inverse relation); repeatable.
    #[arg(long, num_args = 2, allow_hyphen_values = true, value_names = ["RECORD", "KEY: VALUE"])]
    also: Vec<String>,
    /// The patch the page's Apply button commits as the person who clicks it; PATCH is a file or -.
    #[arg(long, num_args = 3, allow_hyphen_values = true, value_names = ["REPO", "BRANCH", "PATCH"])]
    apply: Option<Vec<String>>,
}

#[derive(clap::Subcommand)]
pub(crate) enum Verb {
    /// Add a task for the person.
    Add {
        title: Option<String>,
        #[command(flatten)]
        f: Fields,
    },
    /// Change a task.
    Set {
        id: String,
        /// A new title.
        text: Option<String>,
        #[command(flatten)]
        f: Fields,
    },
    /// The person did it.
    Done { id: String, text: Option<String> },
    /// The person is not doing it.
    Skip { id: String, text: Option<String> },
    /// Undo `skip`: the task is open again.
    Unskip { id: String },
    /// Add a note from the person.
    Note { id: String, text: Option<String> },
    /// Remove a task.
    Rm { id: String },
    /// Things only the person can do; open ones unless --all.
    List {
        #[arg(long)]
        all: bool,
    },
}

/// The `--accept` and `--apply` values, checked against their repos before the transaction opens.
#[derive(Default)]
struct Cards {
    accept: Option<Res<Value>>,
    apply: Option<Res<Value>>,
}

impl Cards {
    fn of(f: &Fields) -> Self {
        Cards {
            accept: f
                .accept
                .as_deref()
                .map(|a| card::parse_accept(a, &f.sets, &f.also)),
            apply: f.apply.as_deref().map(card::parse_apply),
        }
    }
}

fn todo_fields(t: &mut Value, f: &Fields, probe: &Probe, cards: Cards) -> Res {
    let o = obj(t);
    for (k, v) in [
        ("why", &f.why),
        ("domain", &f.domain),
        ("due", &f.due),
        ("size", &f.size),
    ] {
        if let Some(v) = v {
            o.insert(k.into(), json!(v));
        }
    }
    if let Some(due) = f.due.as_deref().filter(|d| !d.is_empty()) {
        if clock::parse(due).is_none() {
            return die(format!("invalid isoformat string: {}", repr(due)));
        }
    }
    if f.urgent {
        o.insert("urgent".into(), json!(true));
    }
    if !f.step.is_empty() {
        o.insert("steps".into(), json!(f.step));
    }
    if !f.link.is_empty() {
        o.insert("links".into(), links(&f.link)?);
    }
    if let Some(m) = f.merge.as_deref().filter(|m| !m.is_empty()) {
        o.insert("merge".into(), parse_merge(m, probe)?);
    }
    if let Some(accept) = cards.accept {
        o.insert("accept".into(), accept?);
    } else if !f.sets.is_empty() || !f.also.is_empty() {
        return die("--set and --also go with --accept");
    }
    if let Some(apply) = cards.apply {
        o.insert("apply".into(), apply?);
    }
    Ok(())
}

fn push_note(t: &mut Value, stamp: &Value) {
    let o = obj(t);
    match o.get_mut("notes").and_then(Value::as_array_mut) {
        Some(a) => a.push(stamp.clone()),
        None => {
            o.insert("notes".into(), json!([stamp]));
        }
    }
}

/// Mark a todo done, skipped or noted, from chat.
fn settle(st: &mut podio_state::State, i: usize, action: &str, text_arg: Option<String>) -> Res {
    let text_arg = text_arg.filter(|t| !t.is_empty());
    let (id, title) = {
        let t = &st.list(Collection::Todos)[i];
        (py_str(t.get("id")), py_str(t.get("title")))
    };
    let when = now();
    let mut stamp = Map::new();
    stamp.insert("when".into(), json!(when));
    stamp.insert("via".into(), json!("chat"));
    if let Some(x) = &text_arg {
        stamp.insert("text".into(), json!(x));
    }
    let stamp = Value::Object(stamp);
    let line;
    {
        let t = &mut st.list_mut(Collection::Todos)[i];
        if action == "note" {
            if text_arg.is_none() {
                return die(format!("todo {id}: a note needs text"));
            }
            push_note(t, &stamp);
            line = format!("Note on a task of yours: {title}.");
        } else {
            if !todo_open(t) {
                return die(format!("todo {id}: already settled"));
            }
            let o = obj(t);
            if action == "done" {
                o.insert("done_at".into(), json!(when));
                o.insert("done_via".into(), json!("chat"));
                if text_arg.is_some() {
                    push_note(t, &stamp);
                }
                line = format!("You did: {title}.");
            } else {
                o.insert("skipped_at".into(), json!(when));
                o.insert("skipped_via".into(), json!("chat"));
                o.insert(
                    "skipped".into(),
                    json!(text_arg.as_deref().unwrap_or("not doing it")),
                );
                line = format!("You're not doing: {title}.");
            }
        }
    }
    log_change(st, &line);
    Ok(())
}

const SKIP_FIELDS: [&str; 5] = [
    "skipped_at",
    "skipped_via",
    "skipped",
    "skipped_by",
    "skipped_auth",
];

fn unskip(st: &mut podio_state::State, i: usize) -> Res {
    let (id, title) = {
        let t = &st.list(Collection::Todos)[i];
        if !is_set(t.get("skipped_at")) {
            return die(format!("todo {}: not skipped", py_str(t.get("id"))));
        }
        (py_str(t.get("id")), py_str(t.get("title")))
    };
    let o = obj(&mut st.list_mut(Collection::Todos)[i]);
    for k in SKIP_FIELDS {
        o.remove(k);
    }
    log_change(st, &format!("You're doing again: {title} (task {id})."));
    Ok(())
}

fn asks_for_github(title: Option<&str>, f: &Fields) -> Option<String> {
    let title = title.filter(|t| !t.is_empty())?;
    if f.merge.as_deref().is_some_and(|m| !m.is_empty()) {
        return None;
    }
    github_ask_repo(title, f.why.as_deref())
}

/// Reads GitHub before the transaction opens, for the repos this command will check.
fn probe(verb: &Verb) -> Probe {
    let (f, asked) = match verb {
        Verb::Add { title, f } => (f, asks_for_github(title.as_deref(), f)),
        Verb::Set { f, .. } => (f, None),
        _ => return Probe::default(),
    };
    let merge = f
        .merge
        .as_deref()
        .filter(|m| !m.is_empty())
        .and_then(merge_repo);
    Probe::fetch(asked.into_iter().chain(merge))
}

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    if let Verb::List { all } = verb {
        let docs = super::read(ctx)?.list(Collection::Todos)?;
        let docs: Vec<Value> = docs.into_iter().filter(|t| all || todo_open(t)).collect();
        out(&Value::Array(docs));
        return Ok(());
    }
    let probe = probe(&verb);
    let cards = match &verb {
        Verb::Add { title: Some(t), f } if !t.is_empty() => Cards::of(f),
        Verb::Set { f, .. } => Cards::of(f),
        _ => Cards::default(),
    };
    let result = super::write(ctx, |st, actor| match verb {
        Verb::Add { title, f } => {
            let Some(title) = title.filter(|t| !t.is_empty()) else {
                return die("todo add needs a title: podio todo add \"<what the user must do>\" [--why ...] [--step ...] [--size ...]");
            };
            crate::outside::plain("title", &title).or_else(die)?;
            if let Some(repo) = asks_for_github(Some(&title), &f) {
                if probe.merge_enabled(&repo)?.is_none() {
                    return die(format!("{repo} lets the page approve and merge its PRs, so don't ask for that as a task. Use `podio ready <pr url>@<head>` (Merge card) or `podio ready <pr url>@<head> --approve-only` (Approve card)"));
                }
            }
            let id = st.next_id();
            let mut t = json!({"id": id, "title": title, "since": now()});
            todo_fields(&mut t, &f, &probe, cards)?;
            claim(actor, &mut t, "todo")?;
            let recorded = match t.get("merge").and_then(|m| text(m, "url")) {
                Some(url) => {
                    let dom = text(&t, "domain").filter(|d| !d.is_empty());
                    super::pr::record_unclassified(st, url, dom)
                }
                None => false,
            };
            st.list_mut(Collection::Todos).push(t);
            let mut res = json!({"id": id});
            if recorded {
                res["recorded"] = json!(true);
            }
            Ok(res)
        }
        Verb::Set { id, text: new, f } => {
            if let Some(new) = &new {
                crate::outside::plain("title", new).or_else(die)?;
            }
            let i = find(st, Collection::Todos, "id", &id, "todo")?;
            guard_owner(actor, &st.list(Collection::Todos)[i], "todo")?;
            let mut t = st.list(Collection::Todos)[i].clone();
            if let Some(new) = new.filter(|n| !n.is_empty()) {
                obj(&mut t).insert("title".into(), json!(new));
            }
            todo_fields(&mut t, &f, &probe, cards)?;
            if let Some(dom) = domain_of(actor) {
                if text(&t, "domain") != Some(dom) {
                    return die("a domain can't hand its task to another domain; ask central");
                }
            }
            obj(&mut t).insert("edited".into(), json!(now()));
            st.list_mut(Collection::Todos)[i] = t.clone();
            Ok(t)
        }
        Verb::Done { id, text } => settle_cmd(st, actor, &id, "done", text),
        Verb::Skip { id, text } => settle_cmd(st, actor, &id, "skip", text),
        Verb::Note { id, text } => settle_cmd(st, actor, &id, "note", text),
        Verb::Unskip { id } => {
            let i = find(st, Collection::Todos, "id", &id, "todo")?;
            guard_owner(actor, &st.list(Collection::Todos)[i], "todo")?;
            unskip(st, i)?;
            Ok(json!({"id": st.list(Collection::Todos)[i]["id"], "unskipped": true}))
        }
        Verb::Rm { id } => {
            let i = find(st, Collection::Todos, "id", &id, "todo")?;
            guard_owner(actor, &st.list(Collection::Todos)[i], "todo")?;
            let t = st.list_mut(Collection::Todos).remove(i);
            Ok(json!({"removed": t.get("id")}))
        }
        Verb::List { .. } => unreachable!(),
    })?;
    out(&result);
    Ok(())
}

/// The page's run of the repo's judge on an Apply card filed while `page.apply_judge` was set
/// (`apply.judge.kind` "pending"). The page asks the judge itself, from its own clone and its own
/// tools, and applies only on the allow it just got, at the head the judge read: a verdict in the
/// store, which an agent could have written, is never acted on. With `mode: on` an allow is
/// applied and the task settled; anything else leaves the Apply card, with the judge's reasons.
/// A failed apply is kept as `judge.apply_error` and the card stays for the person.
pub(crate) fn judge_pending(ctx: &Ctx, tid: &str, by: &str) -> Res<Value> {
    let t = super::read(ctx)?
        .list(Collection::Todos)?
        .into_iter()
        .find(|t| py_str(t.get("id")) == tid);
    let Some(t) = t else {
        return Ok(json!({"id": tid, "judged": false, "why": "no such task"}));
    };
    if !todo_open(&t) || t["apply"]["judge"]["kind"] != "pending" {
        return Ok(json!({"id": tid, "judged": false, "why": "nothing waits on the judge"}));
    }
    let ap = &t["apply"];
    let title = py_str(t.get("title"));
    let sha = ap["sha256"].clone();
    let (verdict, applied) = match card::judge_and_apply(ap, &title, tid, by) {
        Ok(v) => v,
        Err(e) => (
            json!({"kind": "escalate", "reasons": [format!("the page couldn't put it to the judge: {e}")],
                "command": ap["judge"]["command"], "mode": ap["judge"]["mode"], "base": null,
                "at": super::common::now()}),
            None,
        ),
    };
    let mut stored = verdict.clone();
    if let Some(Err(e)) = &applied {
        stored["apply_error"] = json!(e);
    }
    super::write(ctx, |st, _| {
        let i = find(st, Collection::Todos, "id", tid, "todo")?;
        let t = &mut st.list_mut(Collection::Todos)[i];
        if t["apply"]["sha256"] == sha && applied.is_none() {
            t["apply"]["judge"] = stored.clone();
        }
        Ok(())
    })?;
    let mut res = json!({"id": tid, "judged": true, "verdict": verdict});
    let Some(applied) = applied else {
        return Ok(res);
    };
    let tid = tid.to_string();
    let ap = &json!({"sha256": sha, "repo": ap["repo"], "branch": ap["branch"],
        "files": ap["files"], "judge": verdict});
    let key = format!("{}:{}", py_str(ap.get("repo")), py_str(ap.get("branch")));
    let (commit, error) = match &applied {
        Ok(a) => (Some(a.commit.clone()), None),
        Err(e) => (None, Some(e.clone())),
    };
    match &applied {
        Ok(done) => {
            let short: String = done.commit.chars().take(7).collect();
            let line = format!(
                "the judge allowed it; applied {} file(s) in {short}, pushed to {} without local push hooks (CI runs the checks)",
                done.files, done.branch
            );
            let settled = super::write(ctx, |st, _| {
                let i = find(st, Collection::Todos, "id", &tid, "todo")?;
                let t = &mut st.list_mut(Collection::Todos)[i];
                if t["apply"]["sha256"] != sha || !todo_open(t) {
                    // The push stands; say so on the task rather than settle a changed one.
                    let when = now();
                    push_note(
                        t,
                        &json!({"when": when, "via": "judge",
                        "text": format!("pushed {short} to {} on the judge's allow, but the task changed meanwhile and was not settled", done.branch)}),
                    );
                    return Ok(false);
                }
                t["apply"]["judge"] = ap["judge"].clone();
                let when = now();
                let o = obj(t);
                o.insert("done_at".into(), json!(when));
                o.insert("done_via".into(), json!("judge"));
                o.insert("done_auth".into(), json!("judge:allow"));
                push_note(t, &json!({"when": when, "via": "judge", "text": line}));
                log_change(st, &format!("Applied on the judge's allow: {title}."));
                Ok(true)
            });
            res["applied"] =
                json!({"commit": done.commit, "branch": done.branch, "repo": done.repo});
            match settled {
                Ok(true) => {}
                Ok(false) => {
                    res["warning"] =
                        json!("pushed, but the task changed meanwhile and was not settled");
                }
                Err(e) => {
                    res["warning"] = json!(format!("pushed, but the task was not settled: {e:?}"));
                }
            }
        }
        Err(e) => {
            super::write(ctx, |st, _| {
                let i = find(st, Collection::Todos, "id", &tid, "todo")?;
                let t = &mut st.list_mut(Collection::Todos)[i];
                if t["apply"]["sha256"] == sha {
                    t["apply"]["judge"] = ap["judge"].clone();
                    t["apply"]["judge"]["apply_error"] = json!(e);
                }
                Ok(())
            })?;
            res["apply_error"] = json!(e);
        }
    }
    // Logged once the store says what became of the task; the push itself is the event.
    let payload = json!({"todo": tid, "by": by, "via": "judge", "auth": "judge:allow",
        "judge": ap["judge"]["command"], "sha256": ap["sha256"], "head": ap["judge"]["base"],
        "files": ap["files"], "commit": commit, "error": error});
    let kind = if error.is_some() {
        "apply.failed"
    } else {
        "apply.done"
    };
    if let Err(e) = ctx.open().and_then(|s| {
        s.append_event(
            &Actor::Kit("apply-judge".into()),
            kind,
            Some(&key),
            &payload,
        )
        .map_err(|e| e.to_string())
    }) {
        eprintln!("podio: can't log {kind}: {e}");
        res["warning"] = json!(format!(
            "{} (and {kind} was not logged: {e})",
            res.get("warning").and_then(Value::as_str).unwrap_or("done")
        ));
    }
    Ok(res)
}

/// Files the Merge card for a confirmed outsourced task, as `todo add --merge <url>@<head>` does,
/// owned by the domain that dispatched it. One card per task attempt: a re-run finds it.
pub(crate) fn merge_card(
    ctx: &Ctx,
    task: &str,
    attempt: u64,
    domain: &str,
    url: &str,
    head: &str,
) -> Res<Value> {
    let target = format!("{url}@{head}");
    let probe = Probe::fetch(merge_repo(&target));
    let tag = format!("{task}#{attempt}");
    super::write(ctx, |st, _| {
        if let Some(t) = st
            .list(Collection::Todos)
            .iter()
            .find(|t| text(t, "task") == Some(tag.as_str()))
        {
            return Ok(json!({"filed": true, "already": true, "id": t["id"]}));
        }
        let merge = parse_merge(&target, &probe)?;
        let id = st.next_id();
        let card = json!({
            "id": id, "since": now(), "task": tag, "domain": domain, "owner": domain, "merge": merge,
            "title": format!("Merge the reviewed pull request of task {task}"),
            "why": format!("podio task confirm verified task {task} (attempt {attempt}) by its review at {head}; merge exactly that head"),
        });
        let recorded = super::pr::record_unclassified(st, url, Some(domain));
        st.list_mut(Collection::Todos).push(card);
        Ok(json!({"filed": true, "already": false, "id": id, "recorded": recorded}))
    })
}

fn settle_cmd(
    st: &mut podio_state::State,
    actor: &podio_state::Actor,
    id: &str,
    action: &str,
    text: Option<String>,
) -> Res<Value> {
    let i = find(st, Collection::Todos, "id", id, "todo")?;
    guard_owner(actor, &st.list(Collection::Todos)[i], "todo")?;
    settle(st, i, action, text)?;
    let mut out = Map::new();
    out.insert("id".into(), st.list(Collection::Todos)[i]["id"].clone());
    out.insert(action.into(), json!(true));
    Ok(Value::Object(out))
}
