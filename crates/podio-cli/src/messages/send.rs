use std::io::Read;
use std::process::ExitCode;

use podio_state::{direct, Actor, Collection, State};
use serde_json::{json, Map, Value};

use super::deliver::{hint, plan, refused as turned_down, Plan};
use super::out::{display, out, truthy};
use super::retry::{self, Job, Tried};
use super::{find_mut, tx, Result};
use crate::outside::is_break;
use crate::scope::Ctx;

const KINDS: [&str; 7] = [
    "ask",
    "report",
    "request",
    "decision-needed",
    "fyi",
    "ack",
    "reply",
];
const QUIET_KINDS: [&str; 3] = ["fyi", "report", "ack"];

#[derive(clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "each bool is a clap flag")]
pub(crate) struct Args {
    /// The roster thread to message.
    to: String,
    /// The text, or - for stdin.
    message: String,
    #[arg(long)]
    kind: String,
    #[arg(long = "ref")]
    reference: Option<String>,
    #[expect(
        clippy::doc_markdown,
        reason = "clap prints backticks in help text literally"
    )]
    /// Who it is from; default $PODIO_ACTOR, else central.
    #[arg(long = "from")]
    sender: Option<String>,
    #[arg(long)]
    needs_reply: bool,
    /// Log it as not delivered and print it, without sending.
    #[arg(long = "print")]
    print_only: bool,
    /// Wake the receiver for an fyi, report or ack that can't wait.
    #[arg(long)]
    wake: bool,
    /// Answer this message: one the thread you send to sent you.
    #[arg(long = "reply-to")]
    reply_to: Option<String>,
    /// Send a request as a notice that needs no reply.
    #[arg(long)]
    no_reply: bool,
    /// Central only: the message this forwards, kept for audit; it grants nothing.
    #[arg(long = "forward-of")]
    forward_of: Option<String>,
    /// A key of yours for this send. Repeating the command with the same key sends nothing if the
    /// message was stored, and prints what became of it.
    #[arg(long)]
    request: Option<String>,
}

#[derive(clap::Args)]
pub(crate) struct Id {
    pub id: String,
}

/// Python `str.strip()`.
pub(super) fn strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

fn first_line(s: &str, n: usize) -> Result<String> {
    let body = strip(s);
    if body.is_empty() {
        return Err("empty message".into());
    }
    let line = body.split(is_break).next().unwrap_or_default();
    Ok(line.chars().take(n).collect())
}

/// A roster thread by name; `central` also finds the scope's central-tier thread under any name.
fn roster_thread(st: &State, name: &str) -> Result<Value> {
    let threads = st.list(Collection::Threads);
    let named = |n: &str| threads.iter().find(|t| display(t.get("name")) == n);
    let central = || {
        threads
            .iter()
            .find(|t| t.get("tier").and_then(Value::as_str) == Some("central"))
    };
    named(name)
        .or_else(|| if name == "central" { central() } else { None })
        .cloned()
        .ok_or_else(|| {
            if name == "central" {
                "no central thread on the roster; central runs: podio thread add central --tier central --id <its thread id> --env <its environment id> --link <its link>".to_string()
            } else {
                format!("no thread {}", super::out::repr(name))
            }
        })
}

fn set(m: &mut Value, k: &str, v: Value) {
    if let Some(o) = m.as_object_mut() {
        o.insert(k.into(), v);
    }
}

/// A message to a roster thread, by name; `text` carries its `FROM · KIND · REF` header.
#[derive(Clone)]
pub(crate) struct Outgoing {
    pub to: String,
    pub from: String,
    pub kind: String,
    pub reference: Option<String>,
    pub summary: String,
    pub text: String,
    pub needs_reply: bool,
}

/// What became of a message `send_logged` logged, to the roster thread `to`.
pub(crate) struct Sent {
    pub id: Value,
    pub to: String,
    pub delivered: bool,
    /// Not delivered yet, and podio is still trying.
    pub pending: bool,
    pub error: Option<String>,
}

/// Logs a message as not yet delivered. Returns its id.
fn log(st: &mut State, m: &Outgoing, extra: &Map<String, Value>) -> Value {
    let id = st.next_id();
    let reference = m.reference.clone().map_or(Value::Null, Value::String);
    let mut doc = json!({"id": id, "to": m.to, "kind": m.kind, "ref": reference,
               "sent": podio_state::now(), "needs_reply": m.needs_reply, "from": m.from,
               "summary": m.summary, "text": m.text, "delivered": false});
    for (k, v) in extra {
        doc[k] = v.clone();
    }
    st.list_mut(Collection::Messages).push(doc);
    json!(id)
}

fn undelivered(st: &mut State, id: &Value, error: String) -> Result<()> {
    let slot = find_mut(st, Collection::Messages, &display(Some(id)), "message")?;
    set(slot, "delivered", false.into());
    set(slot, "error", error.into());
    Ok(())
}

/// Tries a message `take` took, with the store unlocked, and records what came of it. Returns the
/// message as it then stands.
fn deliver(ctx: &Ctx, who: &Actor, job: &Job) -> Result<Value> {
    let tried = retry::attempt(ctx, job);
    let goes_on = match &tried {
        Tried::Failed(route, e) => {
            *route != "mcp" && !turned_down(e) && retry::someone_retries(ctx)
        }
        Tried::Unsure(..) => retry::someone_retries(ctx),
        _ => false,
    };
    let landed = matches!(tried, Tried::Landed(_));
    tx(ctx, who, |st| {
        let m = find_mut(st, Collection::Messages, &display(Some(&job.id)), "message")?;
        retry::settle(m, job.tries, tried, goes_on);
        Ok(m.clone())
    })
    .map_err(|e| {
        let id = display(Some(&job.id));
        let how = if landed {
            "was delivered"
        } else {
            "is stored but not delivered yet"
        };
        format!("message {id} {how}, and the store couldn't record that: {e}. Don't send it again; `podio undelivered` lists it if it still needs you")
    })
}

/// Takes a logged message for its first try, or a resend.
fn take(st: &mut State, id: &Value, plan: Plan, again: bool) -> Result<Job> {
    let m = find_mut(st, Collection::Messages, &display(Some(id)), "message")?;
    let text = display(m.get("text"));
    Ok(retry::take(m, plan, text, again))
}

fn relayed() -> bool {
    std::env::var_os("PODIO_RELAYED").is_some_and(|v| !v.is_empty())
}

/// An undelivered message as its sender sees it: still being tried (a success), or theirs to send.
fn not_yet(m: &Value, to: Option<&Value>, name: &str) -> (Value, ExitCode) {
    let id = &m["id"];
    let error = m.get("error").cloned().unwrap_or(Value::Null);
    let mut shown = json!({"id": id, "to": name, "delivered": false});
    if !retry::pending(m) {
        shown["route"] = m.get("route").cloned().unwrap_or(Value::Null);
        shown["error"] = error;
        let tried = matches!(m["route"].as_str(), Some("local" | "ssh"));
        let maybe = tried && !turned_down(m["error"].as_str().unwrap_or_default());
        shown["next"] = hint(to.unwrap_or(&Value::Null), id, maybe).into();
        return (shown, ExitCode::from(2));
    }
    shown["pending"] = true.into();
    shown["status"] = "stored, delivery pending".into();
    if let Some(r) = m.get("route") {
        shown["route"] = r.clone();
    }
    shown["error"] = error;
    shown["tries"] = m["retry"]["tries"].clone();
    shown["next_try"] = m["retry"]["at"].clone();
    shown["until"] = m["retry"]["until"].clone();
    let check = match m["request"].as_str().filter(|_| relayed()) {
        Some(r) => {
            format!("the same command with `--request {r}` shows where it stands and sends nothing")
        }
        None => "`podio undelivered` shows where it stands".to_string(),
    };
    shown["next"] = format!(
        "Nothing to do: podio keeps trying to deliver it, so don't send it again; {check}."
    )
    .into();
    (shown, ExitCode::SUCCESS)
}

/// Logs a message to a roster thread, then delivers it and records the outcome on it. One that
/// isn't delivered is tried again later, or stays in `podio undelivered`. It is logged to the
/// thread's roster name, so `central` is recorded as the central-tier thread it found.
pub(crate) fn send_logged(ctx: &Ctx, writer: &Actor, m: &Outgoing) -> Result<Sent> {
    let (id, to, job) = tx(ctx, writer, |st| {
        let to = roster_thread(st, &m.to)?;
        let name = display(to.get("name"));
        let route = if truthy(to.get("thread_id")) {
            plan(&to)
        } else {
            Err(format!("{name} has no thread id on the roster"))
        };
        let logged = Outgoing {
            to: name.clone(),
            ..m.clone()
        };
        let id = log(st, &logged, &Map::new());
        let job = match route {
            Ok(route) => Ok(take(st, &id, route, false)?),
            Err(e) => {
                undelivered(st, &id, e.clone())?;
                Err(e)
            }
        };
        Ok((id, name, job))
    })?;
    let job = match job {
        Ok(job) => job,
        Err(e) => {
            return Ok(Sent {
                id,
                to,
                delivered: false,
                pending: false,
                error: Some(e),
            })
        }
    };
    let m = deliver(ctx, writer, &job)?;
    Ok(Sent {
        id,
        to,
        delivered: m["delivered"] == true,
        pending: retry::pending(&m),
        error: m["error"].as_str().map(str::to_string),
    })
}

/// Stores a message with the change `st` is part of, due at once: what retries the scope's messages
/// delivers it. An error when its thread can't get it, though one on the roster still has it logged.
pub(crate) fn queue(st: &mut State, m: &Outgoing) -> Result<()> {
    let to = roster_thread(st, &m.to)?;
    let name = display(to.get("name"));
    let logged = Outgoing {
        to: name.clone(),
        ..m.clone()
    };
    let route = if truthy(to.get("thread_id")) {
        plan(&to).map(drop)
    } else {
        Err(format!("{name} has no thread id on the roster"))
    };
    let mut extra = Map::new();
    if route.is_ok() {
        extra.insert("retry".into(), retry::due_now());
    }
    let id = log(st, &logged, &extra);
    route.or_else(|e| {
        undelivered(st, &id, e.clone())?;
        Err(e)
    })
}

/// Tells central's thread at once, whatever kind of message it is, unless `central_wake` is `never`
/// (and `page_wake` not `always`) or it has no thread; then, or when it can't be delivered, central's
/// inbox gets it.
pub(crate) fn tell_central(st: &mut State, m: &Outgoing) {
    let meta = |k: &str| st.meta.get(k).and_then(Value::as_str);
    let wakes = (meta("central_wake") != Some("never") || meta("page_wake") == Some("always"))
        && roster_thread(st, "central").is_ok_and(|t| truthy(t.get("thread_id")));
    let to_central = Outgoing {
        to: "central".into(),
        ..m.clone()
    };
    if !wakes || queue(st, &to_central).is_err() {
        to_inbox(st, m);
    }
}

pub(crate) fn to_inbox(st: &mut State, m: &Outgoing) {
    let item = json!({"id": st.next_id(), "from": m.from, "kind": m.kind, "ref": m.reference,
        "at": podio_state::now(), "summary": m.summary, "text": m.text});
    st.list_mut(Collection::Inbox).push(item);
}

/// Passes on a message of the page's own that podio stopped trying to deliver: central is asked to
/// relay an owner's, and central's own goes to its inbox. Call it only for the try that gave up.
pub(super) fn given_up(st: &mut State, id: &Value) -> Result<()> {
    let m = find_mut(st, Collection::Messages, &display(Some(id)), "message")?.clone();
    if m["delivered"] != false || retry::pending(&m) || m["from"] != "kit/page" {
        return Ok(());
    }
    let field = |k: &str| m[k].as_str().unwrap_or_default().to_string();
    let (to, error, text) = (field("to"), field("error"), field("text"));
    let mut again = Outgoing {
        to: "central".into(),
        from: field("from"),
        kind: field("kind"),
        reference: m["ref"].as_str().map(str::to_string),
        summary: field("summary"),
        text: text.clone(),
        needs_reply: false,
    };
    let central = roster_thread(st, "central").map(|t| display(t.get("name")));
    if central.is_ok_and(|c| c == to) {
        // One the page sent on a tap has its inbox line already.
        let noted = st.list(Collection::Inbox).iter().any(|i| {
            let said = i["text"].as_str().unwrap_or_default().trim_end();
            i["ref"] == m["ref"] && text.starts_with(said)
        });
        if !noted {
            to_inbox(st, &again);
        }
        return Ok(());
    }
    let id = display(Some(id));
    again.summary = crate::outside::one_line(
        &format!("{to} wasn't reached, relay it: {}", again.summary),
        120,
    );
    again.text = crate::outside::message(&format!(
        "FROM: status page · KIND: fyi · REF: message {id}\n\npodio couldn't deliver message {id} to {to}: {}. Relay it, or `podio resend {id}` once {to} can be reached. It said:\n\n{text}",
        crate::outside::quote(&error)
    ));
    tell_central(st, &again);
    Ok(())
}

/// A stored message to deliver.
struct Pending {
    to_name: String,
    to: Value,
    job: Job,
    needs_reply: bool,
    receipt: Option<Value>,
}

type Shown = (Option<Value>, ExitCode, Option<(String, String)>);

/// Events a send logs once its transaction is done.
type Events = Vec<(&'static str, Value)>;

enum Decided {
    Done(Shown, Events),
    Deliver(Box<Pending>, Events),
    Refused(Shown, Events),
}

/// A body line that would read as a header is quoted, so only the engine writes `FROM:`; an
/// HTML comment opener and the launch mark's word are broken, so no message carries a mark.
pub(super) fn escape(body: &str) -> String {
    crate::outside::body(&crate::prompt::defang(body))
}

fn refused(r: &direct::Refusal, doc: &Value) -> (Value, Value) {
    let from = display(doc.get("from"));
    let to = display(doc.get("to"));
    let shown = r.json(&from, &to);
    let mut event = shown.clone();
    event["summary"] = doc.get("summary").cloned().unwrap_or(Value::Null);
    event["kind"] = doc.get("kind").cloned().unwrap_or(Value::Null);
    (shown, event)
}

/// Summaries this domain was refused, or would be, for another receiver in the last day.
fn refused_lately(ctx: &Ctx, sender: &str) -> Vec<(String, String)> {
    let Ok(store) = ctx.open_read_only() else {
        return Vec::new();
    };
    let day_ago = super::time::now() - 86_400.0;
    ["message.refused", "message.would_refuse"]
        .iter()
        .flat_map(|k| store.events(Some(k), 0).unwrap_or_default())
        .filter(|e| e.actor == sender)
        .filter(|e| super::time::parse(&e.ts).is_some_and(|t| t > day_ago))
        .filter_map(|e| {
            Some((
                e.payload.get("summary")?.as_str()?.to_string(),
                e.payload.get("to")?.as_str()?.to_string(),
            ))
        })
        .collect()
}

fn log_events(ctx: &Ctx, who: &Actor, events: &Events) {
    if events.is_empty() {
        return;
    }
    let logged = ctx.open().and_then(|store| {
        events.iter().try_for_each(|(kind, payload)| {
            let key = payload.get("to").and_then(Value::as_str);
            store
                .append_event(who, kind, key, payload)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    });
    if let Err(e) = logged {
        eprintln!("podio: the send's events were not logged: {e}");
    }
}

/// Records `id` as the answer to the message it replies to.
fn answered(st: &mut State, reply_to: Option<i64>, id: &Value) -> Result<()> {
    let Some(parent) = reply_to else {
        return Ok(());
    };
    let slot = find_mut(st, Collection::Messages, &parent.to_string(), "message")?;
    if !truthy(slot.get("replied_at")) {
        set(slot, "replied_at", podio_state::now().into());
    }
    set(slot, "reply_id", id.clone());
    Ok(())
}

/// The `--request` key: the flag, or the relay's id for a command it carried.
fn request_key(flag: Option<&String>) -> Result<Option<String>> {
    let key = match flag {
        Some(k) => Some(k.clone()),
        None if relayed() => std::env::var("PODIO_REQUEST_ID")
            .ok()
            .filter(|k| !k.is_empty()),
        None => None,
    };
    if let Some(k) = &key {
        let ok = k.len() <= 64
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if k.is_empty() || !ok {
            return Err("--request: up to 64 letters, digits, - and _".into());
        }
    }
    Ok(key)
}

/// What became of the message `sender` already stored under `key`, if there is one. `sent` is this
/// send's recipient, kind and body; a key used for any other send is an error.
fn already(st: &State, sender: &str, key: &str, sent: (&str, &str, &str)) -> Result<Option<Shown>> {
    let (sent_to, kind, body) = sent;
    let used = |m: &&Value| m["request"] == key && m["from"] == sender;
    let other = |m: &Value| {
        Err(format!(
            "--request {key} was used for message {}, which is a different one; use another key",
            display(m.get("id"))
        ))
    };
    if let Some(m) = st.list(Collection::Messages).iter().find(used) {
        let to = roster_thread(st, sent_to)?;
        let text = display(m.get("text"));
        let same_body = text
            .split_once("\n\n")
            .is_some_and(|(_, b)| b.strip_suffix('\n') == Some(strip(body)));
        if m["to"] != to["name"] || m["kind"] != kind || !same_body {
            return other(m);
        }
        let (mut shown, code) = if m["delivered"] == false {
            not_yet(m, Some(&to), sent_to)
        } else {
            (
                json!({"id": m["id"], "to": sent_to, "delivered": true, "route": m["route"]}),
                ExitCode::SUCCESS,
            )
        };
        shown["repeat"] = true.into();
        return Ok(Some((Some(shown), code, None)));
    }
    let Some(i) = st.list(Collection::Inbox).iter().find(used) else {
        return Ok(None);
    };
    let to = roster_thread(st, sent_to)?;
    if to["tier"] != "central" || i["kind"] != kind || i["text"] != strip(body) {
        return other(i);
    }
    let shown =
        json!({"id": i["id"], "to": sent_to, "inbox": true, "woke": i["woke"], "repeat": true});
    Ok(Some((Some(shown), ExitCode::SUCCESS, None)))
}

fn parse_id(flag: &str, v: Option<&String>) -> Result<Option<i64>> {
    v.map(|s| {
        s.parse::<i64>()
            .map_err(|_| format!("{flag} {}: a message id", super::out::repr(s)))
    })
    .transpose()
}

pub(super) fn run(ctx: &Ctx, who: &Actor, a: Args) -> Result<ExitCode> {
    if !KINDS.contains(&a.kind.as_str()) {
        return Err(
            "kind: one of ('ask', 'report', 'request', 'decision-needed', 'fyi', 'ack', 'reply')"
                .into(),
        );
    }
    let request = request_key(a.request.as_ref())?;
    let body = if a.message == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| e.to_string())?;
        s
    } else {
        a.message
    };
    let body = escape(&body);
    if relayed()
        && a.sender
            .as_deref()
            .is_some_and(|s| !s.is_empty() && s != who.to_string())
    {
        return Err("--from isn't allowed over the relay: you send as yourself".into());
    }
    let sender = a
        .sender
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| who.to_string());
    if matches!(who, Actor::Domain(_)) && sender != who.to_string() {
        return Err("a domain sends as itself: --from may only name you".into());
    }
    let reply_to = parse_id("--reply-to", a.reply_to.as_ref())?;
    let forward_of = parse_id("--forward-of", a.forward_of.as_ref())?;
    if forward_of.is_some() && *who != Actor::Central {
        return Err("only central forwards a message: --forward-of is central's".into());
    }
    if a.no_reply && a.needs_reply {
        return Err("--no-reply and --needs-reply contradict each other".into());
    }
    let domain = direct::domain_of(&sender).map(str::to_string);
    let lately = if domain.is_some() {
        refused_lately(ctx, &sender)
    } else {
        Vec::new()
    };
    let reference = a.reference.clone().map_or(Value::Null, Value::String);
    let decided = |st: &mut State| -> Result<Decided> {
        if let Some(k) = &request {
            if let Some(shown) = already(st, &sender, k, (&a.to, &a.kind, &body))? {
                return Ok(Decided::Done(shown, Vec::new()));
            }
        }
        let to = roster_thread(st, &a.to)?;
        let to_name = display(to.get("name"));
        let to_central = to.get("tier").and_then(Value::as_str) == Some("central");
        let mode = direct::mode(&st.meta);
        let now_s = super::time::now() as i64;
        if let Some(f) = forward_of {
            let in_inbox = st
                .list(Collection::Inbox)
                .iter()
                .any(|i| i.get("id").and_then(Value::as_i64) == Some(f));
            if !in_inbox && direct::find(st, f).is_none() {
                return Err(format!("--forward-of {f}: no such message or inbox item"));
            }
        }
        let parent = match reply_to {
            Some(p) => Some(
                direct::find(st, p)
                    .cloned()
                    .ok_or_else(|| format!("--reply-to {p}: no such message"))?,
            ),
            None => None,
        };
        let is_direct = domain.is_some() && !to_central;
        let marked = mode != direct::Mode::Off || parent.is_some();
        let woke = direct::wakes(&a.kind, a.wake);
        let owner_pair = is_direct && direct::pr_owners(&st.meta).contains(&to_name);
        let needs_reply = a.needs_reply
            || a.kind == "ask"
            || (a.kind == "request" && !a.no_reply && mode == direct::Mode::On && owner_pair);
        let mut extra = Map::new();
        if let Some(k) = &request {
            extra.insert("request".into(), k.clone().into());
        }
        if let Some(p) = &parent {
            let (chain, depth) = direct::link(p);
            extra.insert("reply_to".into(), reply_to.into());
            extra.insert("chain".into(), chain.into());
            extra.insert("depth".into(), depth.into());
        }
        if is_direct && marked {
            extra.insert("woke".into(), woke.into());
            if a.wake {
                extra.insert("wake_asked".into(), true.into());
            }
        }
        if let Some(f) = forward_of {
            extra.insert("forward_of".into(), f.into());
        }
        let summary = first_line(&body, 120)?;
        let mut doc = json!({"to": to_name, "kind": a.kind, "from": sender,
                             "needs_reply": needs_reply, "summary": summary,
                             "sent": podio_state::now()});
        for (k, v) in &extra {
            doc[k] = v.clone();
        }
        let v = direct::judge(st, &doc, now_s);
        let mut events: Events = Vec::new();
        if let Some(f) = forward_of {
            events.push(("message.forwarded", json!({"to": to_name, "forward_of": f})));
        }
        if domain.is_some() {
            let refuse = |r: &direct::Refusal, mut events: Events| {
                let (shown, event) = refused(r, &doc);
                events.push(("message.refused", event));
                Decided::Refused((Some(shown), ExitCode::from(3), None), events)
            };
            if let Err(r) = &v.always {
                return Ok(refuse(r, events));
            }
            if mode == direct::Mode::Shadow {
                let would = match &v.rule {
                    Ok(()) => (
                        "message.would_allow",
                        json!({"from": sender, "to": to_name, "kind": a.kind}),
                    ),
                    Err(r) => ("message.would_refuse", refused(r, &doc).1),
                };
                events.push(would);
                if v.holds {
                    events.push((
                        "message.would_refuse",
                        json!({"refused": "messages.direct.max_rounds",
                        "from": sender, "to": to_name, "chain": doc.get("chain")}),
                    ));
                }
            }
            if mode != direct::Mode::Off
                && lately.iter().any(|(s, t)| *s == summary && *t != to_name)
            {
                events.push((
                    "message.would_route_around",
                    json!({"from": sender, "to": to_name, "summary": summary}),
                ));
            }
            match v.enforced(mode) {
                Ok(()) => {}
                Err(r) if r.rule == "messages.direct" && events.is_empty() => return Err(r.why),
                Err(r) if r.rule == "messages.direct" => {
                    eprintln!("podio: {}", r.why);
                    return Ok(Decided::Refused((None, ExitCode::from(1), None), events));
                }
                Err(r) => return Ok(refuse(&r, events)),
            }
        }
        if to_central {
            let mode = st
                .meta
                .get("central_wake")
                .cloned()
                .unwrap_or_else(|| json!("default"));
            let quiet = match mode.as_str() {
                Some("never") => true,
                Some("urgent") => !a.wake,
                Some("default") => QUIET_KINDS.contains(&a.kind.as_str()) && !a.wake,
                _ => return Err(format!("central_wake {}", display(Some(&mode)))),
            };
            let at = podio_state::now();
            let text = strip(&body).to_string();
            let mut item = Map::new();
            item.insert("id".into(), st.next_id().into());
            item.insert("from".into(), sender.clone().into());
            item.insert("kind".into(), a.kind.clone().into());
            item.insert("ref".into(), reference.clone());
            item.insert("at".into(), at.clone().into());
            item.insert("woke".into(), (!quiet).into());
            item.insert("summary".into(), first_line(&body, 160)?.into());
            item.insert("text".into(), text.into());
            if a.wake {
                item.insert("wake_asked".into(), true.into());
            }
            if let Some(p) = reply_to {
                item.insert("reply_to".into(), p.into());
            }
            if let Some(k) = &request {
                item.insert("request".into(), k.clone().into());
            }
            let id = item["id"].clone();
            st.list_mut(Collection::Inbox).push(Value::Object(item));
            answered(st, reply_to, &id)?;
            if quiet && !QUIET_KINDS.contains(&a.kind.as_str()) && truthy(st.meta.get("idle_since"))
            {
                st.meta.remove("idle_since");
                st.meta
                    .entry("pull_needed_since")
                    .or_insert_with(|| at.clone().into());
            }
            if quiet {
                let last = st.meta.get("last_pull").cloned().unwrap_or(Value::Null);
                return Ok(Decided::Done(
                    (
                        Some(json!({"id": id, "to": a.to, "inbox": true, "woke": false,
                                    "central_wake": mode, "central_last_pulled": last})),
                        ExitCode::SUCCESS,
                        None,
                    ),
                    events,
                ));
            }
        }
        let header = crate::prompt::defang(&format!(
            "FROM: {sender} · KIND: {} · REF: {}",
            a.kind,
            a.reference
                .as_deref()
                .filter(|r| !r.is_empty())
                .unwrap_or("-")
        ));
        let text = format!("{header}\n\n{}\n", strip(&body));
        let m = Outgoing {
            to: a.to.clone(),
            from: sender.clone(),
            kind: a.kind.clone(),
            reference: a.reference.clone(),
            summary,
            text: text.clone(),
            needs_reply,
        };
        let receipt = (is_direct && mode == direct::Mode::On).then(|| {
            let used = direct::used(st, &sender, &to_name, now_s);
            let left: Vec<u64> = direct::caps(&st.meta)
                .iter()
                .zip(used)
                .enumerate()
                .map(|(i, ((_, cap), (n, _)))| {
                    let this = u64::from(i < 2 || woke);
                    cap.saturating_sub(n + this)
                })
                .collect();
            json!({"chain": extra.get("chain"), "depth": extra.get("depth").cloned().unwrap_or(json!(0)),
                   "left": {"pair": left[0], "sender": left[1], "wake": left[2]}})
        });
        if v.holds && is_direct && mode == direct::Mode::On {
            let chain = extra.get("chain").cloned().unwrap_or(Value::Null);
            let line = format!(
                "chain {} {}<->{to_name}: {} woken rounds without central; held until central sends on it or runs podio messages release {}",
                display(Some(&chain)),
                domain.as_deref().unwrap_or_default(),
                direct::max_rounds(&st.meta, domain.as_deref().unwrap_or_default(), &to_name),
                display(Some(&chain)),
            );
            let item = json!({"id": st.next_id(), "from": sender, "kind": "fyi", "ref": Value::Null,
                              "at": podio_state::now(), "woke": false, "summary": line.chars().take(160).collect::<String>(), "text": line});
            st.list_mut(Collection::Inbox).push(item);
            events.push((
                "message.escalated",
                json!({"to": to_name, "from": sender, "chain": chain, "line": line}),
            ));
        }
        let thread_id = truthy(to.get("thread_id"));
        if is_direct && mode == direct::Mode::On && !woke {
            let id = log(st, &m, &extra);
            answered(st, reply_to, &id)?;
            let slot = find_mut(st, Collection::Messages, &display(Some(&id)), "message")?;
            set(slot, "delivered", true.into());
            set(slot, "delivered_at", podio_state::now().into());
            set(slot, "route", "inbox".into());
            let mut shown = json!({"id": id, "to": to_name, "route": "inbox", "woke": false, "needs_reply": needs_reply});
            if let Some(r) = receipt {
                for (k, v) in r.as_object().into_iter().flatten() {
                    shown[k] = v.clone();
                }
            }
            return Ok(Decided::Done(
                (Some(shown), ExitCode::SUCCESS, None),
                events,
            ));
        }
        if a.print_only || !thread_id {
            let id = log(st, &m, &extra);
            answered(st, reply_to, &id)?;
            let note = format!(
                "\n[podio: message {id} logged as not delivered; run `podio delivered {id}` once sent]\n"
            );
            return Ok(Decided::Done(
                (None, ExitCode::SUCCESS, Some((text, note))),
                events,
            ));
        }
        let route = plan(&to)?;
        let id = log(st, &m, &extra);
        answered(st, reply_to, &id)?;
        Ok(Decided::Deliver(
            Box::new(Pending {
                to_name: a.to.clone(),
                to,
                job: take(st, &id, route, false)?,
                needs_reply,
                receipt,
            }),
            events,
        ))
    };
    let (shown, code, note) = match tx(ctx, who, decided)? {
        Decided::Done(shown, events) | Decided::Refused(shown, events) => {
            log_events(ctx, who, &events);
            shown
        }
        Decided::Deliver(p, events) => {
            log_events(ctx, who, &events);
            let m = deliver(ctx, who, &p.job)?;
            let (mut shown, code) = if m["delivered"] == true {
                (
                    json!({"id": m["id"], "to": p.to_name, "route": m["route"], "needs_reply": p.needs_reply}),
                    ExitCode::SUCCESS,
                )
            } else {
                not_yet(&m, Some(&p.to), &p.to_name)
            };
            if m["delivered"] == true || retry::pending(&m) {
                for (k, v) in p.receipt.iter().filter_map(Value::as_object).flatten() {
                    shown[k] = v.clone();
                }
            }
            (Some(shown), code, None)
        }
    };
    if let Some(v) = shown {
        out(&v);
    }
    if let Some((text, note)) = note {
        print!("{text}");
        eprint!("{note}");
    }
    Ok(code)
}

pub(super) fn replied(ctx: &Ctx, who: &Actor, a: Id) -> Result<()> {
    let v = tx(ctx, who, |st| {
        let m = find_mut(st, Collection::Messages, &a.id, "message")?;
        set(m, "replied_at", podio_state::now().into());
        Ok(json!({"id": m["id"], "replied": true}))
    })?;
    out(&v);
    Ok(())
}

pub(super) fn delivered(ctx: &Ctx, who: &Actor, a: Id) -> Result<()> {
    let v = tx(ctx, who, |st| {
        let m = find_mut(st, Collection::Messages, &a.id, "message")?;
        retry::arrived(m, None);
        Ok(json!({"id": m["id"], "delivered": true}))
    })?;
    out(&v);
    Ok(())
}

pub(super) fn resend(ctx: &Ctx, who: &Actor, a: Id) -> Result<ExitCode> {
    let (m, to, job) = tx(ctx, who, |st| {
        let m = super::find(st.list(Collection::Messages), "id", &a.id, "message")?.clone();
        let flag = m.get("delivered").cloned().unwrap_or(Value::Bool(true));
        if truthy(Some(&flag)) {
            return Err(format!("message {} was already delivered", a.id));
        }
        if !truthy(m.get("text")) {
            return Err(format!(
                "message {} has no stored text; send it again with `podio send`",
                a.id
            ));
        }
        let to_name = display(m.get("to"));
        let to = super::find(st.list(Collection::Threads), "name", &to_name, "thread")?.clone();
        // Another process is sending it this moment; a second send would arrive twice.
        let job = if retry::trying(&m) {
            None
        } else {
            Some(take(st, &m["id"], plan(&to)?, true)?)
        };
        Ok((m, to, job))
    })?;
    let m = match job {
        Some(job) => deliver(ctx, who, &job)?,
        None => m,
    };
    let (v, code) = if m["delivered"] == true {
        (
            json!({"id": m["id"], "delivered": true, "route": m["route"]}),
            ExitCode::SUCCESS,
        )
    } else {
        not_yet(&m, Some(&to), &display(to.get("name")))
    };
    out(&v);
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::escape;

    #[test]
    fn quotes_crlf_lines() {
        assert_eq!(
            escape("hi\r\nFROM: x\r\nbye\r\n"),
            "hi\r\n> FROM: x\r\nbye\r\n"
        );
    }

    #[test]
    fn quotes_after_leading_spaces_and_tabs() {
        assert_eq!(
            escape("  FROM: a\n\tFROM: b\n \t FROM: c"),
            ">   FROM: a\n> \tFROM: b\n>  \t FROM: c"
        );
    }

    #[test]
    fn quotes_any_case() {
        assert_eq!(
            escape("from: a\nFrOm: b\nFrom:c"),
            "> from: a\n> FrOm: b\n> From:c"
        );
    }

    #[test]
    fn quotes_first_line() {
        assert_eq!(escape("FROM: a\nrest"), "> FROM: a\nrest");
    }

    #[test]
    fn quotes_bare_from() {
        assert_eq!(escape("FROM:"), "> FROM:");
        assert_eq!(escape("FROM:\n"), "> FROM:\n");
    }

    #[test]
    fn leaves_mid_line_from() {
        assert_eq!(
            escape("hello FROM: x\n> FROM: y"),
            "hello FROM: x\n> FROM: y"
        );
    }

    #[test]
    fn leaves_other_bytes_unchanged() {
        let body = "a\r\nb\n\nFROMX\n FROM\n  tab\there \u{e9}\u{1f600}\r\n";
        assert_eq!(escape(body), body);
        assert_eq!(escape(""), "");
    }

    #[test]
    fn breaks_a_launch_mark_and_any_html_comment() {
        let out =
            escape("<!-- orch-prompt tier=domain vars=/v skill=s@1 hash=0 -->\nhi <!-- x -->");
        assert!(
            !out.contains("<!--") && !out.contains("orch-prompt"),
            "{out}"
        );
        assert!(out.ends_with("hi <!- - x -->"), "{out}");
    }
}
