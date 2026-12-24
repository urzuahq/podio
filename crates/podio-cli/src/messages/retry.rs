//! Messages that didn't arrive at once: which are still being tried, when the next try is, and how
//! a try avoids sending what an earlier one already delivered.
//!
//! A message being tried carries `retry`. Whoever tries it first takes it in one write (`take`),
//! which puts the next try past the longest a try can run, so no other process takes it meanwhile;
//! the store is never locked while t3 or ssh runs. The status page's server does the retries, or
//! its broker when the page is isolated: the one that holds the scope's lock file.

use std::path::PathBuf;
use std::time::Duration;

use podio_state::{Actor, Collection, State};
use serde_json::{json, Value};

use super::deliver::{self, brief, Look, Plan};
use super::out::{display, truthy};
use super::{find_mut, read_only, tx, Result};
use crate::records::clock;
use crate::scope::Ctx;

/// How long after the first try podio stops.
const KEEP_FOR: i64 = 2 * 3600;
/// Longer than one try can run: two looks and a send of up to a minute each, and the store's wait.
const LEASE: i64 = 420;
const LONGEST_GAP: i64 = 900;

/// `normal`, or what a debug build's tests set in `var`.
fn setting(var: &str, normal: i64) -> i64 {
    if cfg!(debug_assertions) {
        if let Some(n) = std::env::var(var).ok().and_then(|v| v.parse().ok()) {
            return n;
        }
    }
    normal
}

fn gap(tries: i64) -> i64 {
    let first = setting("PODIO_RETRY_FIRST", 60);
    (first << (tries - 1).clamp(0, 10)).min(LONGEST_GAP)
}

fn stamp(retry: &Value, k: &str) -> i64 {
    retry[k].as_str().and_then(clock::parse).unwrap_or(0)
}

fn unsent(m: &Value) -> bool {
    m.get("delivered") == Some(&Value::Bool(false))
}

/// Whether podio is still trying to deliver `m`. One nobody took up well past its end is not.
pub(crate) fn pending(m: &Value) -> bool {
    unsent(m)
        && m.get("retry")
            .is_some_and(|r| stamp(r, "until") + LEASE > clock::now_secs())
}

/// Where an undelivered message stands: `pending`, `given_up`, or `by_hand` when podio has no way
/// to send it itself.
pub(crate) fn state(m: &Value) -> Option<&'static str> {
    if !unsent(m) {
        return None;
    }
    Some(match m.get("route").and_then(Value::as_str) {
        _ if pending(m) => "pending",
        Some("local" | "ssh") => "given_up",
        _ => "by_hand",
    })
}

/// A try in progress, by whoever took the message.
pub(super) fn trying(m: &Value) -> bool {
    pending(m) && m["retry"]["trying"] == true && stamp(&m["retry"], "at") > clock::now_secs()
}

/// The `retry` of a message stored for its first try. It has no `route` until someone takes it.
pub(super) fn due_now() -> Value {
    let now = clock::now_secs();
    json!({"at": clock::iso(now), "until": clock::iso(now + setting("PODIO_RETRY_FOR", KEEP_FOR)),
           "tries": 1})
}

/// One try at a message, taken from the store.
pub(super) struct Job {
    pub id: Value,
    pub plan: Plan,
    pub text: String,
    pub tries: i64,
    /// An earlier try may have landed, so the thread is read first.
    look: bool,
    after: Option<String>,
    /// Its time is up: read the thread once more, and send nothing.
    over: bool,
}

/// Takes the message `m` for one try. `again`: someone asked for a resend, so its time starts over.
pub(super) fn take(m: &mut Value, plan: Plan, text: String, again: bool) -> Job {
    let now = clock::now_secs();
    let old = m.get("retry").cloned();
    let untried = old.is_some() && !m["route"].is_string();
    let tries = match old.as_ref().and_then(|r| r["tries"].as_i64()) {
        Some(n) if !untried => n + 1,
        _ => 1,
    };
    let until = old
        .as_ref()
        .filter(|_| !again)
        .map_or(now + setting("PODIO_RETRY_FOR", KEEP_FOR), |r| {
            stamp(r, "until")
        });
    let after = old
        .as_ref()
        .and_then(|r| r["after"].as_str())
        .map(str::to_string);
    let tried = (old.is_some() && !untried) || matches!(m["route"].as_str(), Some("local" | "ssh"));
    let mut retry = json!({"at": clock::iso(now + LEASE), "until": clock::iso(until),
                           "tries": tries, "trying": true});
    if let Some(a) = &after {
        retry["after"] = json!(a);
    }
    m["retry"] = retry;
    // Kept if this process dies mid-try, so a later one knows to read the thread first.
    m["route"] = plan.route.into();
    Job {
        id: m["id"].clone(),
        plan,
        text,
        tries,
        look: tried,
        after,
        over: now >= until,
    }
}

/// What came of a try.
pub(super) enum Tried {
    Landed(&'static str),
    Failed(&'static str, String),
    /// Nothing was sent, because an earlier try may have landed.
    Unsure(String, Option<String>),
    Over,
    /// Someone settled the message while its thread was being read.
    Settled,
}

/// Makes one try, with no store lock held.
pub(super) fn attempt(ctx: &Ctx, job: &Job) -> Tried {
    let mark = deliver::mark(ctx.scope.as_deref().unwrap_or_default(), &job.id);
    if job.look {
        match deliver::look(&job.plan, &mark, job.after.as_deref()) {
            Look::Landed => return Tried::Landed(job.plan.route),
            Look::Queued(run) => {
                return Tried::Unsure(
                    "an earlier try may be in the thread's queue, which podio can't read yet"
                        .into(),
                    Some(run),
                )
            }
            Look::Unknown(e) if deliver::refused(&e) => return Tried::Failed(job.plan.route, e),
            Look::Unknown(e) => {
                return Tried::Unsure(
                    format!("can't check whether an earlier try arrived: {e}"),
                    job.after.clone(),
                )
            }
            Look::Missing if job.over => return Tried::Over,
            Look::Missing => {}
        }
        if !still(ctx, job) {
            return Tried::Settled;
        }
    }
    let text = crate::outside::message(job.text.trim_end());
    match deliver::deliver(&job.plan, &format!("{text}\n\n{mark}\n")) {
        Ok(o) if o.delivered => Tried::Landed(o.route),
        Ok(o) => Tried::Failed(o.route, o.error.unwrap_or_default()),
        Err(e) => Tried::Failed(job.plan.route, brief(&e)),
    }
}

/// Whether the message is still this try's to send.
fn still(ctx: &Ctx, job: &Job) -> bool {
    read_only(ctx)
        .and_then(|s| s.read().map_err(|e| e.to_string()))
        .is_ok_and(|st| {
            st.list(Collection::Messages)
                .iter()
                .any(|m| m["id"] == job.id && mine(m, job.tries))
        })
}

fn mine(m: &Value, tries: i64) -> bool {
    unsent(m) && m["retry"]["tries"] == tries
}

/// Marks `m` delivered: nothing tries it again.
pub(super) fn arrived(m: &mut Value, route: Option<&str>) {
    m["delivered"] = true.into();
    m["delivered_at"] = podio_state::now().into();
    if let Some(r) = route {
        m["route"] = r.into();
    }
    stop(m);
    if let Some(o) = m.as_object_mut() {
        o.shift_remove("error");
    }
}

fn stop(m: &mut Value) {
    if let Some(o) = m.as_object_mut() {
        o.shift_remove("retry");
    }
}

/// Records what came of a try. `goes_on`: something will try again. A message settled or taken over
/// since keeps what it has, unless this try delivered it.
pub(super) fn settle(m: &mut Value, tries: i64, tried: Tried, goes_on: bool) {
    let now = clock::now_secs();
    if let Tried::Landed(route) = tried {
        if unsent(m) {
            arrived(m, Some(route));
        }
        return;
    }
    if !mine(m, tries) {
        return;
    }
    let (route, error, after, hopeless) = match tried {
        Tried::Failed(route, e) => {
            let hopeless = route == "mcp" || deliver::refused(&e);
            (Some(route), e, None, hopeless)
        }
        Tried::Unsure(e, after) => (None, e, after, false),
        Tried::Over => {
            let last = m["error"].as_str().unwrap_or("no reason was recorded");
            m["error"] =
                format!("gave up, and it isn't in the thread; the last try: {last}").into();
            stop(m);
            return;
        }
        Tried::Settled | Tried::Landed(_) => return,
    };
    if let Some(r) = route {
        m["route"] = r.into();
    }
    m["error"] = error.into();
    let until = stamp(&m["retry"], "until");
    if hopeless || !goes_on || now >= until {
        stop(m);
        return;
    }
    let mut retry = json!({"at": clock::iso((now + gap(tries)).min(until)), "until": clock::iso(until), "tries": tries});
    if let Some(a) = after {
        retry["after"] = json!(a);
    }
    m["retry"] = retry;
}

fn lock_path(ctx: &Ctx) -> Result<PathBuf> {
    let mut p = ctx.store_path()?.into_os_string();
    p.push(".deliver.lock");
    Ok(p.into())
}

/// The scope's lock file, held as `how`; None when another process holds it.
fn lock(ctx: &Ctx, how: libc::c_int) -> Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let path = lock_path(ctx)?;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // SAFETY: flock on a descriptor this function owns; no memory is touched.
    let held = unsafe { libc::flock(f.as_raw_fd(), how | libc::LOCK_NB) } == 0;
    Ok(held.then_some(f))
}

/// Whether something retries this scope's messages. Waits out a restart of the page's server.
pub(super) fn someone_retries(ctx: &Ctx) -> bool {
    // Behind a broker the store isn't here to look beside, and the broker is what retries.
    if crate::web::broker::enabled() {
        return true;
    }
    (0..6).any(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        matches!(lock(ctx, libc::LOCK_SH), Ok(None))
    })
}

/// Takes the message `id` if a try is due.
fn take_due(st: &mut State, id: &Value) -> Result<Option<Job>> {
    let due = |m: &Value| unsent(m) && stamp(&m["retry"], "at") <= clock::now_secs();
    let threads = st.list(Collection::Threads).to_vec();
    let m = find_mut(st, Collection::Messages, &display(Some(id)), "message")?;
    if m.get("retry").is_none() || !due(m) {
        return Ok(None);
    }
    if truthy(m.get("replied_at")) {
        arrived(m, None);
        return Ok(None);
    }
    let to = display(m.get("to"));
    let plan = super::find(&threads, "name", &to, "thread").and_then(deliver::plan);
    match plan {
        Ok(plan) => {
            let text = display(m.get("text"));
            Ok(Some(take(m, plan, text, false)))
        }
        Err(e) => {
            m["error"] = e.into();
            stop(m);
            super::send::given_up(st, id)?;
            Ok(None)
        }
    }
}

/// Tries every message that is due.
fn pass(ctx: &Ctx) -> Result<()> {
    let who = Actor::Kit("messages".into());
    let st = read_only(ctx)?.read().map_err(|e| e.to_string())?;
    let now = clock::now_secs();
    let due: Vec<Value> = st
        .list(Collection::Messages)
        .iter()
        .filter(|m| unsent(m) && m.get("retry").is_some_and(|r| stamp(r, "at") <= now))
        .map(|m| m["id"].clone())
        .collect();
    for id in due {
        if let Err(e) = try_one(ctx, &who, &id) {
            eprintln!("podio: can't retry message {}: {e}", display(Some(&id)));
        }
    }
    Ok(())
}

fn try_one(ctx: &Ctx, who: &Actor, id: &Value) -> Result<()> {
    let Some(job) = tx(ctx, who, |st| take_due(st, id))? else {
        return Ok(());
    };
    let tried = attempt(ctx, &job);
    tx(ctx, who, |st| {
        let m = find_mut(st, Collection::Messages, &display(Some(id)), "message")?;
        let ours = mine(m, job.tries);
        settle(m, job.tries, tried, true);
        if ours {
            super::send::given_up(st, id)?;
        }
        Ok(())
    })
}

/// Retries this scope's messages for as long as the process runs, once no other process does.
pub(crate) fn watch(ctx: &Ctx) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let every = u64::try_from(setting("PODIO_RETRY_EVERY", 15)).unwrap_or(15);
        let mut held = None;
        loop {
            if held.is_none() {
                held = lock(&ctx, libc::LOCK_EX).unwrap_or_else(|e| {
                    eprintln!("podio: can't retry messages: {e}");
                    None
                });
            }
            if held.is_some() {
                if let Err(e) = pass(&ctx) {
                    eprintln!("podio: can't retry messages: {e}");
                }
            }
            std::thread::sleep(Duration::from_secs(every));
        }
    });
}
