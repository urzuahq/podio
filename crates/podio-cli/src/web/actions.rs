//! The page's actions (RFC-5): answer a decision, Done / Not doing / a note on a todo, Accept a
//! record, and approve a PR whose gate needs the person. Each re-reads the store, finds the card it
//! acts on with that action, and writes as `user/<login>`, which the store checks is an answerer.

use std::sync::LazyLock;

use podio_state::{Actor, Collection, Store};
use regex::Regex;
use serde_json::{json, Value};

use super::auth::{StepUp, STEP_UP_AUTH};
use super::{accept, Agent};
use crate::messages::deliver;
use crate::records::clock;
use crate::records::common::{is_set, log_change, now, obj, py_str, text};
use crate::records::derive::{settled, todo_open};
use crate::records::github::{gh, merge_enabled};
use crate::records::page::{self, Github};

pub(super) type Outcome = (u16, Value);

const FREE_MAX: usize = 1000;

static HEAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{40}$").expect("pattern compiles"));
static SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^pr:([A-Za-z0-9._-]+)/([A-Za-z0-9._-]+)#([1-9][0-9]{0,9})$")
        .expect("pattern compiles")
});
static GH_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9-]{1,39}$").expect("pattern compiles"));

fn no(status: u16, message: impl Into<String>) -> Outcome {
    (status, json!({"error": message.into()}))
}

fn id_of(body: &Value, key: &str) -> Option<String> {
    match body.get(key)? {
        Value::String(s) if !s.is_empty() && s.len() <= 40 => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn open(agent: &Agent) -> Result<Store, Outcome> {
    agent.ctx.open().map_err(|e| no(500, e))
}

/// The card for `subject` as the store stands, offering `action`; `card` (the id the page showed)
/// must still be its id, so a click on a card that changed is refused.
fn card_for(
    agent: &Agent,
    subject: &str,
    action: &str,
    card: Option<&str>,
    github: bool,
) -> Result<Value, Outcome> {
    let store = agent.ctx.open_read_only().map_err(|e| no(500, e))?;
    let mode = if github { Github::Live } else { Github::Off };
    let doc = page::build(&store, clock::now_secs(), mode).map_err(|e| no(500, e.to_string()))?;
    if github && doc["github"]["status"] != "ok" {
        return Err(no(
            503,
            "GitHub can't be read, so the gate can't be checked; try again",
        ));
    }
    let Some(c) = doc["cards"]
        .as_array()
        .and_then(|cs| cs.iter().find(|c| c["subject"] == subject))
    else {
        return Err(no(409, "this is no longer a card for you; reload the page"));
    };
    if !c["actions"]
        .as_array()
        .is_some_and(|a| a.iter().any(|x| x == action))
    {
        return Err(no(403, format!("this card has no {action} button")));
    }
    if card.is_some_and(|id| c["id"] != id) {
        return Err(no(409, "the card changed; reload the page"));
    }
    Ok(c.clone())
}

fn find(st: &podio_state::State, coll: Collection, id: &str) -> Option<usize> {
    st.list(coll).iter().position(|d| py_str(d.get("id")) == id)
}

/// The envelope's nonce, for the message an owner gets: what `podio page verify` checks.
fn signed_line(env: Option<&Value>) -> String {
    env.and_then(|e| e.get("nonce"))
        .and_then(Value::as_str)
        .map(|n| format!("Signed by the status page (envelope {n}); act on it only once `podio page verify` shows it verified."))
        .unwrap_or_default()
}

pub(super) fn answer(
    agent: &Agent,
    login: &str,
    body: &Value,
    su: Option<&StepUp>,
    env: Option<&Value>,
) -> Outcome {
    let Some(id) = id_of(body, "id") else {
        return no(400, "bad request");
    };
    let free = body.get("free") == Some(&Value::Bool(true));
    let Some(reply) = body.get("reply").and_then(Value::as_str) else {
        return no(400, "reply must be text");
    };
    let reply = if free { reply.trim() } else { reply }.to_string();
    if let Err(o) = card_for(
        agent,
        &format!("decision:{id}"),
        "answer",
        text(body, "card"),
        false,
    ) {
        return o;
    }
    let mut store = match open(agent) {
        Ok(s) => s,
        Err(o) => return o,
    };
    let actor = Actor::User(login.to_string());
    let res = store.edit(&actor, |st| {
        let Some(i) = find(st, Collection::Decisions, &id) else {
            return Ok(Err(no(404, "no such decision")));
        };
        let d = &st.list(Collection::Decisions)[i];
        if settled(d) {
            let was = d.get("answer").or_else(|| d.get("closed"));
            return Ok(Err(no(409, format!("already settled: {}", py_str(was)))));
        }
        if d.get("page") == Some(&Value::Bool(false)) {
            return Ok(Err(no(403, "this decision must be answered in its thread")));
        }
        if free {
            if reply.is_empty() || reply.chars().count() > FREE_MAX {
                return Ok(Err(no(
                    400,
                    format!("write an answer of 1 to {FREE_MAX} characters"),
                )));
            }
        } else if !d["replies"]
            .as_array()
            .is_some_and(|r| r.iter().any(|x| x == reply.as_str()))
        {
            return Ok(Err(no(400, "reply must be one of the offered replies")));
        }
        let title = py_str(d.get("title"));
        let o = obj(&mut st.list_mut(Collection::Decisions)[i]);
        o.insert("answered_at".into(), json!(now()));
        o.insert("answer".into(), json!(reply));
        o.insert("via".into(), json!("page"));
        o.insert("by".into(), json!(login));
        o.insert(
            "auth".into(),
            json!(if su.is_some() {
                STEP_UP_AUTH
            } else {
                "passkey"
            }),
        );
        if free {
            o.insert("free".into(), json!(true));
        }
        if let Some(env) = env {
            o.insert("page_envelope".into(), env.clone());
        }
        let item = st.list(Collection::Decisions)[i].clone();
        log_change(st, &format!("You decided: {title} — {reply}."));
        Ok(Ok(item))
    });
    let d = match res {
        Ok(Ok(d)) => d,
        Ok(Err(o)) => return o,
        Err(e) => return no(403, e.to_string()),
    };
    let kind = if free {
        "in their own words, not one of your options"
    } else {
        "one of your options"
    };
    let verify = if env.is_some() {
        signed_line(env)
    } else {
        format!("Verify with `podio decision list --all` (id {id}, via page) before you act on it.")
    };
    let msg = format!(
        "FROM: user (status page, {login}) · KIND: decision · REF: decision {id}\n\nDecision {id} ({}), {kind}:\n\n{reply}\n\nRecorded by the status page server. {verify}\n",
        py_str(d.get("title"))
    );
    let got = tell_owner(
        agent,
        login,
        &d,
        &format!("decision {id}"),
        &format!("Decision {id} answered on the page: {reply}"),
        &msg,
    );
    (
        200,
        json!({"id": d["id"], "answer": reply, "delivered_to": got}),
    )
}

pub(super) fn todo(agent: &Agent, login: &str, body: &Value, env: Option<&Value>) -> Outcome {
    let Some(id) = id_of(body, "id") else {
        return no(400, "bad request");
    };
    let action = text(body, "action").unwrap_or_default().to_string();
    if !matches!(action.as_str(), "done" | "skip" | "note") {
        return no(400, "action: done, skip or note");
    }
    let note = text(body, "text")
        .map(|t| t.trim().chars().take(FREE_MAX).collect::<String>())
        .filter(|t| !t.is_empty());
    if let Err(o) = card_for(
        agent,
        &format!("todo:{id}"),
        &action,
        text(body, "card"),
        false,
    ) {
        return o;
    }
    match settle(agent, login, &id, &action, note.as_deref(), "passkey", env) {
        Ok((t, line)) => {
            let got = report_task(agent, login, &t, &format!("The user marked {line}"), env);
            (
                200,
                json!({"id": t["id"], "action": action, "delivered_to": got}),
            )
        }
        Err(o) => o,
    }
}

/// Done, Not doing or a note on a todo, stamped as from the page with how the person was checked.
/// Returns the todo and the line for its owner.
fn settle(
    agent: &Agent,
    login: &str,
    id: &str,
    action: &str,
    note: Option<&str>,
    auth: &str,
    env: Option<&Value>,
) -> Result<(Value, String), Outcome> {
    let mut store = open(agent)?;
    let actor = Actor::User(login.to_string());
    let res = store.edit(&actor, |st| {
        let Some(i) = find(st, Collection::Todos, id) else {
            return Ok(Err(no(404, "no such task")));
        };
        let when = now();
        let mut stamp = json!({"when": when, "via": "page", "by": login, "auth": auth});
        if let Some(n) = note {
            stamp["text"] = json!(n);
        }
        if let Some(env) = env {
            stamp["page_envelope"] = env.clone();
        }
        let t = &mut st.list_mut(Collection::Todos)[i];
        let title = py_str(t.get("title"));
        let push_note = |t: &mut Value| {
            let o = obj(t);
            let notes = o.entry("notes").or_insert_with(|| json!([]));
            if let Some(a) = notes.as_array_mut() {
                a.push(stamp.clone());
            }
        };
        let (line, change) = match action {
            "note" => {
                let Some(n) = note else {
                    return Ok(Err(no(400, "a note needs text")));
                };
                push_note(t);
                (
                    format!("note on task {id} ({title}): {n}"),
                    format!("Note on a task of yours: {title}."),
                )
            }
            _ if !todo_open(t) => return Ok(Err(no(409, "already settled"))),
            "done" => {
                let o = obj(t);
                o.insert("done_at".into(), json!(when));
                o.insert("done_via".into(), json!("page"));
                o.insert("done_by".into(), json!(login));
                o.insert("done_auth".into(), json!(auth));
                if let Some(env) = env {
                    o.insert("page_envelope".into(), env.clone());
                }
                if note.is_some() {
                    push_note(t);
                }
                let tail = note.map(|n| format!(": {n}")).unwrap_or_default();
                (
                    format!("task {id} done ({title}){tail}"),
                    format!("You did: {title}."),
                )
            }
            _ => {
                let o = obj(t);
                o.insert("skipped_at".into(), json!(when));
                o.insert("skipped_via".into(), json!("page"));
                o.insert("skipped".into(), json!(note.unwrap_or("not doing it")));
                o.insert("skipped_by".into(), json!(login));
                o.insert("skipped_auth".into(), json!(auth));
                if let Some(env) = env {
                    o.insert("page_envelope".into(), env.clone());
                }
                let tail = note.map(|n| format!(": {n}")).unwrap_or_default();
                (
                    format!("task {id} not doing ({title}){tail}"),
                    format!("You're not doing: {title}."),
                )
            }
        };
        let t = t.clone();
        log_change(st, &change);
        Ok(Ok((t, line)))
    });
    match res {
        Ok(r) => r,
        Err(e) => Err(no(403, e.to_string())),
    }
}

/// The GitHub login a page login stands for: `github_logins`, else a Tailscale GitHub identity.
fn github_login(st: &podio_state::State, login: &str) -> Option<String> {
    if let Some(m) = st
        .meta
        .get("github_logins")
        .and_then(|m| m.get(login))
        .and_then(Value::as_str)
    {
        return Some(m.to_string()).filter(|m| GH_NAME.is_match(m));
    }
    let (name, provider) = login.rsplit_once('@')?;
    (provider == "github" && GH_NAME.is_match(name)).then(|| name.to_string())
}

pub(super) fn accept(
    agent: &Agent,
    login: &str,
    body: &Value,
    su: &StepUp,
    env: Option<&Value>,
) -> Outcome {
    let Some(id) = id_of(body, "id") else {
        return no(400, "bad request");
    };
    if let Err(o) = card_for(
        agent,
        &format!("todo:{id}"),
        "accept",
        text(body, "card"),
        false,
    ) {
        return o;
    }
    let st = match agent
        .ctx
        .open_read_only()
        .and_then(|s| s.read().map_err(|e| e.to_string()))
    {
        Ok(st) => st,
        Err(e) => return no(500, e),
    };
    let Some(t) = find(&st, Collection::Todos, &id).map(|i| st.list(Collection::Todos)[i].clone())
    else {
        return no(404, "no such task");
    };
    if !todo_open(&t) {
        return no(409, "already settled");
    }
    let Some(acc) = t.get("accept").filter(|a| is_set(Some(a))) else {
        return no(400, "this task has no record to accept");
    };
    let Some(decider) = github_login(&st, login) else {
        return no(
            403,
            format!(
                "no GitHub login for {login}; podio config github_logins={login}=<github login>"
            ),
        );
    };
    let Some(_busy) = agent.claim(&format!("accept:{id}")) else {
        return no(409, "an acceptance for this task is already running");
    };
    let day = clock::iso_local(clock::now_secs())
        .chars()
        .take(10)
        .collect::<String>();
    let result = accept::run(acc, &decider, &day, &id);
    let key = format!(
        "{}:{}:{}",
        py_str(acc.get("repo")),
        py_str(acc.get("branch")),
        py_str(acc.get("record"))
    );
    let (sha, error) = match &result {
        Ok(done) => (Some(done.commit.clone()), None),
        Err(e) => (None, Some(e.clone())),
    };
    log_event(
        agent,
        login,
        "accept.run",
        &key,
        &with_envelope(
            json!({"todo": id, "by": login, "decider": decider, "commit": sha, "error": error,
            "auth": STEP_UP_AUTH, "stepup_passkey": su.credential}),
            env,
        ),
    );
    let done = match result {
        Ok(d) => d,
        Err(e) => return no(409, e),
    };
    let rec_id = py_str(acc.get("id"));
    let branch = py_str(acc.get("branch"));
    let short_sha: String = done.commit.chars().take(7).collect();
    let line = format!("{rec_id} accepted as {decider} in {short_sha}, pushed to {branch} without local push hooks (CI runs the checks); pull before you push to it again");
    let mut out = json!({"id": t["id"], "commit": done.commit, "auth": STEP_UP_AUTH});
    if let Some(u) = done.url {
        out["url"] = json!(u);
    }
    match settle(agent, login, &id, "done", Some(&line), STEP_UP_AUTH, env) {
        Ok((t, l)) => {
            out["delivered_to"] = json!(report_task(
                agent,
                login,
                &t,
                &format!("The user accepted {rec_id} from the page: {l}"),
                env,
            ));
        }
        Err((_, e)) => {
            out["warning"] = json!(format!(
                "accepted, but the task was not settled: {}",
                py_str(e.get("error"))
            ));
        }
    }
    (200, out)
}

/// Approves a PR at the exact head of its gate card, as central's gh login, which must be the
/// clicking answerer's GitHub login. Never merges: once the gate is green the owning domain does.
pub(super) fn approve(
    agent: &Agent,
    login: &str,
    body: &Value,
    su: &StepUp,
    env: Option<&Value>,
) -> Outcome {
    let subject = text(body, "subject").unwrap_or_default().to_string();
    let head = text(body, "head").unwrap_or_default().to_string();
    let Some(m) = SUBJECT.captures(&subject) else {
        return no(400, "subject: pr:<owner>/<repo>#<number>");
    };
    if !HEAD.is_match(&head) {
        return no(400, "head: the full 40-character commit the card showed");
    }
    let repo = format!("{}/{}", &m[1], &m[2]);
    let number = m[3].to_string();
    let Some(_busy) = agent.claim(&subject) else {
        return no(409, "an approval for this PR is already running");
    };
    let card = match card_for(agent, &subject, "approve", text(body, "card"), true) {
        Ok(c) => c,
        Err(o) => return o,
    };
    if card["kind"] != "gate" || card["head"] != head.as_str() {
        return no(409, "the card is for another head; reload the page");
    }
    let st = match agent
        .ctx
        .open_read_only()
        .and_then(|s| s.read().map_err(|e| e.to_string()))
    {
        Ok(st) => st,
        Err(e) => return no(500, e),
    };
    let (ok, me, err) = gh(&["api", "user", "--jq", ".login"]);
    let me = me.trim().to_ascii_lowercase();
    if !ok || me.is_empty() {
        return no(502, format!("can't tell central's gh login: {err}"));
    }
    let mine = github_login(&st, login).map(|g| g.to_ascii_lowercase());
    if mine.as_deref() != Some(me.as_str()) {
        return no(
            403,
            format!(
                "approving uses central's gh login ({me}), so only {me} may click it; you are {}",
                mine.as_deref().unwrap_or("not mapped to a GitHub login")
            ),
        );
    }
    if let Some(why) = merge_enabled(&repo) {
        return no(403, why);
    }
    let url = format!("https://github.com/{repo}/pull/{number}");
    let (ok, so, se) = gh(&[
        "pr",
        "view",
        &url,
        "--json",
        "state,headRefOid,latestReviews",
    ]);
    let pr: Value = serde_json::from_str(&so).unwrap_or(Value::Null);
    if !ok || !pr.is_object() {
        return no(
            502,
            format!("GitHub: {}", if se.is_empty() { "no answer" } else { &se }),
        );
    }
    if pr["state"] != "OPEN" {
        return no(
            409,
            format!(
                "the PR is {}, not open",
                py_str(pr.get("state")).to_lowercase()
            ),
        );
    }
    if pr["headRefOid"] != head.as_str() {
        return no(409, "head moved: reload the page");
    }
    let already = pr["latestReviews"].as_array().is_some_and(|rs| {
        rs.iter().any(|r| {
            r["state"] == "APPROVED"
                && r["commit"]["oid"] == head.as_str()
                && text(&r["author"], "login").is_some_and(|a| a.eq_ignore_ascii_case(&me))
        })
    });
    if !already {
        let (ok, _, se) = gh(&[
            "api",
            "-X",
            "POST",
            &format!("repos/{repo}/pulls/{number}/reviews"),
            "-f",
            "event=APPROVE",
            "-f",
            &format!("commit_id={head}"),
        ]);
        if !ok {
            log_event(
                agent,
                login,
                "approve.failed",
                &url,
                &with_envelope(
                    json!({"head": head, "by": login, "as": me, "error": se,
                    "auth": STEP_UP_AUTH, "stepup_passkey": su.credential}),
                    env,
                ),
            );
            return no(
                502,
                if se.is_empty() {
                    "approving failed".into()
                } else {
                    se
                },
            );
        }
    }
    log_event(
        agent,
        login,
        "approve.done",
        &url,
        &with_envelope(
            json!({"head": head, "by": login, "as": me, "already": already,
            "auth": STEP_UP_AUTH, "stepup_passkey": su.credential}),
            env,
        ),
    );
    (
        200,
        json!({"subject": subject, "approved": head, "already": already, "as": me, "auth": STEP_UP_AUTH}),
    )
}

fn with_envelope(mut payload: Value, env: Option<&Value>) -> Value {
    if let Some(env) = env {
        payload["page_envelope"] = env.clone();
    }
    payload
}

fn log_event(agent: &Agent, login: &str, kind: &str, key: &str, payload: &Value) {
    let actor = Actor::User(login.to_string());
    let res = agent.ctx.open().and_then(|s| {
        s.append_event(&actor, kind, Some(key), payload)
            .map_err(|e| e.to_string())
    });
    if let Err(e) = res {
        eprintln!("podio serve: can't log {kind}: {e}");
    }
}

fn report_task(
    agent: &Agent,
    login: &str,
    t: &Value,
    line: &str,
    env: Option<&Value>,
) -> Option<String> {
    let id = py_str(t.get("id"));
    let owned = is_set(t.get("owner")) || is_set(t.get("domain"));
    let relay = if owned {
        String::new()
    } else {
        format!(
            " Relay it to {}.",
            text(t, "domain").unwrap_or("whoever owns it")
        )
    };
    let signed = if env.is_some() {
        format!(" {}", signed_line(env))
    } else {
        String::new()
    };
    let msg = format!(
        "FROM: user (status page, {login}) · KIND: task · REF: task {id}\n\n{line}\n\nRecorded by the status page server; `podio todo list --all` shows it (id {id}, via page).{signed}{relay}\n"
    );
    tell_owner(agent, login, t, &format!("task {id}"), line, &msg)
}

/// Delivers a page outcome to the item's domain thread, else to central's; when central isn't
/// the one told, a line goes to central's inbox. Returns who got it.
fn tell_owner(
    agent: &Agent,
    login: &str,
    item: &Value,
    reference: &str,
    summary: &str,
    msg: &str,
) -> Option<String> {
    let st = agent.ctx.open_read_only().ok()?.read().ok()?;
    let owner = text(item, "owner")
        .or_else(|| text(item, "domain"))
        .filter(|o| !o.is_empty());
    let send = |th: &Value| {
        deliver::plan(th)
            .and_then(|p| deliver::deliver(&p, msg))
            .is_ok_and(|o| o.delivered)
    };
    let threads = st.list(Collection::Threads);
    let mut got = owner.and_then(|o| {
        threads
            .iter()
            .find(|t| text(t, "name") == Some(o) && is_set(t.get("thread_id")))
            .filter(|t| send(t))
            .map(|_| o.to_string())
    });
    if got.is_none() {
        let wake_ok = st
            .meta
            .get("central_wake")
            .and_then(Value::as_str)
            .is_none_or(|w| w == "default")
            || st.meta.get("page_wake").and_then(Value::as_str) == Some("always");
        if wake_ok
            && threads
                .iter()
                .find(|t| text(t, "tier") == Some("central") && is_set(t.get("thread_id")))
                .is_some_and(send)
        {
            got = Some("central".into());
        }
    }
    if got.as_deref() != Some("central") {
        let tail = got
            .as_ref()
            .map(|g| format!(" (sent to {g})"))
            .unwrap_or_default();
        note_inbox(agent, login, reference, &format!("{summary}{tail}"), msg);
    }
    got
}

fn note_inbox(agent: &Agent, login: &str, reference: &str, summary: &str, msg: &str) {
    let actor = Actor::User(login.to_string());
    let first: String = summary
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(160)
        .collect();
    let res = agent.ctx.open().and_then(|mut s| {
        s.edit(&actor, |st| {
            let id = st.next_id();
            st.list_mut(Collection::Inbox)
                .push(json!({"id": id, "from": format!("user (page, {login})"),
                "kind": "fyi", "ref": reference, "at": now(), "summary": first, "text": msg}));
            Ok(())
        })
        .map_err(|e| e.to_string())
    });
    if let Err(e) = res {
        eprintln!("podio serve: can't note the inbox: {e}");
    }
}
