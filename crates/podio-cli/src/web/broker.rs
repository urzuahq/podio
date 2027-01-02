//! The page broker (spec/page.md, The broker; MILE-8 D3): the agents' side of a page that never
//! opens a store. `podio page broker` serves one scope's store on a Unix socket to the page user
//! alone, and writes only what a page-signed envelope covers. `podio serve --broker <dir>` makes
//! every store the page opens a broker store.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use podio_state::remote::Remote;
use podio_state::{Collection, Error, Once, State, Store};
use serde_json::{json, Value};

use super::covers::{self, Signed};
use super::envelope::{self, PageKey};
use crate::records::clock;
use crate::scope::Ctx;

/// How far an envelope's `at` may be from the broker's clock when the write comes in.
const FRESH: i64 = 1800;
/// How long an action the broker took in may go on writing: each of its writes rides the page's own
/// envelope over the person's, signed as it is made. A batch of 20 slow items, or an Accept
/// checking many records, can run past `FRESH` but not past this.
pub(crate) const MAX_ACTION: i64 = 6 * 3600;

/// A window, or a shorter one a debug build's tests set in `var`.
fn window(var: &str, normal: i64) -> i64 {
    if cfg!(debug_assertions) {
        if let Some(s) = std::env::var(var).ok().and_then(|v| v.parse().ok()) {
            return s;
        }
    }
    normal
}

fn fresh() -> i64 {
    window("PODIO_ENVELOPE_FRESH", FRESH)
}

fn max_action() -> i64 {
    window("PODIO_ENVELOPE_MAX_ACTION", MAX_ACTION)
}

/// Whether an action signed at `at` still has room, at `now`, for an outside effect (a push)
/// and the writes that record it: a twelfth of the longest run (30 minutes of 6 hours).
fn room_for_effect(at: i64, now: i64, max: i64) -> bool {
    now - at + max / 12 <= max
}

/// Refuses an outside effect the action running on this thread could no longer record: a push
/// so late in a long action that its record and `page.action` would be refused. A page not
/// served through the broker, or a thread running no action, is never refused.
pub(crate) fn room_for_push() -> Result<(), String> {
    if BROKERED.get().is_none() {
        return Ok(());
    }
    let at = CURRENT.with(|c| {
        c.borrow()
            .as_ref()
            .and_then(|e| e["at"].as_str().and_then(clock::parse))
    });
    match at {
        Some(at) if !room_for_effect(at, clock::now_secs(), max_action()) => Err(
            "this action has run too long to record a push; nothing was pushed. Tap again".into(),
        ),
        _ => Ok(()),
    }
}

/// One write at a time through this broker, so a check and the write it allows can't interleave
/// with another's (a page action's nonce, a policy answer's decisions).
static WRITING: Mutex<()> = Mutex::new(());
/// The actions whose writes need the person's own passkey assertion.
const ASSERTED: [&str; 7] = [
    "accept",
    "apply",
    "approve",
    "merge",
    "approve-merge",
    "merge-batch",
    "approve-batch",
];
/// The longest line either side reads: the whole state, or a patch of its largest collection,
/// with room.
const MAX_LINE: u64 = 256 * 1024 * 1024;
/// How long the page waits on the broker for one request.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

// ---------------------------------------------------------------------------------------------
// The page's side.

/// Where the page's brokers listen, and the key it signs its writes with. Set once, by
/// `podio serve --broker`.
struct Brokered {
    dir: PathBuf,
    key: Arc<PageKey>,
    public: PathBuf,
}

static BROKERED: OnceLock<Brokered> = OnceLock::new();

thread_local! {
    /// The envelope of the action this thread is running, if any.
    static CURRENT: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) };
    /// The person's envelope a later step of their action rides (a queued merge, a rule).
    static ON: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) };
}

/// Makes every store this process opens a broker store: `<dir>/<scope>/page.sock`.
pub(crate) fn enable(dir: PathBuf, key: Arc<PageKey>, public: PathBuf) {
    let _ = BROKERED.set(Brokered { dir, key, public });
}

/// Keeps the running action's envelope with something the page will act on later (a queued
/// merge, an allow rule), so that later step can show the person asked for it.
pub(crate) fn hold(entry: &mut Value) {
    if !enabled() {
        return;
    }
    let env = CURRENT
        .with(|c| c.borrow().clone())
        .or_else(|| ON.with(|c| c.borrow().clone()));
    if let Some(env) = env {
        entry["envelope"] = env;
    }
}

/// What a kept entry is for, as the page signs it: the task, the fields that say what the person
/// approved, and the action they signed. It is no envelope, so it authorizes no write. None when a
/// field it must say is missing or malformed: such an entry is neither signed nor taken as signed.
fn seal_core(scope: &str, task: &str, entry: &Value) -> Option<Value> {
    let nonce = entry["envelope"]["nonce"]
        .as_str()
        .filter(|n| !n.is_empty());
    let mut kept = json!({"task": task, "scope": scope, "for": nonce?});
    for k in ["by", "head", "url", "class", "tapped_at"] {
        kept[k] = json!(entry[k].as_str().filter(|v| !v.is_empty())?);
    }
    clock::parse(entry["tapped_at"].as_str()?)?;
    let names = |v: &Value| Some(v.as_array()?.iter().all(Value::is_string)).filter(|all| *all);
    names(&entry["clears"])?;
    kept["clears"] = entry["clears"].clone();
    // Kept only when there are any.
    if let Some(over) = entry.get("over") {
        names(over)?;
        kept["over"] = over.clone();
    }
    (!task.is_empty()).then(|| json!({"v": 1, "kept": kept}))
}

/// Signs what a kept entry was given for, so an edit of the store can't widen it. Call it once the
/// entry has its envelope and all it was given for.
pub(crate) fn seal(scope: &str, task: &str, entry: &mut Value) {
    let Some(b) = BROKERED.get() else {
        return;
    };
    let Some(core) = seal_core(scope, task, entry) else {
        eprintln!(
            "podio serve: not signing what task {task} was approved for: it doesn't say all of it"
        );
        return;
    };
    match b.key.sign(&core) {
        Ok(s) => entry["seal"] = s,
        Err(e) => eprintln!("podio serve: can't sign what task {task} was approved for: {e}"),
    }
}

/// Whether a kept entry still says what the page signed. A page not served through the broker
/// signs nothing, and checks nothing here.
pub(crate) fn sealed(scope: &str, task: &str, entry: &Value) -> bool {
    let Some(b) = BROKERED.get() else {
        return true;
    };
    seal_holds(scope, task, entry, &envelope::read_public(&b.public))
}

/// Whether `entry`'s seal is a page's over what it says it was given for.
pub(super) fn seal_holds(
    scope: &str,
    task: &str,
    entry: &Value,
    public: &envelope::Public,
) -> bool {
    let Some(mut signed) = seal_core(scope, task, entry) else {
        return false;
    };
    signed["page"] = entry["seal"].clone();
    envelope::check_page(&signed, public) == "ok"
}

/// The actions whose envelope may carry out a merge later.
pub(crate) const MERGES: &[&str] = &["merge", "approve-merge", "merge-batch"];
/// The actions whose envelope may carry out an approval later.
pub(crate) const APPROVALS: &[&str] = &[
    "approve",
    "approve-batch",
    "merge",
    "approve-merge",
    "merge-batch",
];
/// The action that saves an "always allow" rule.
pub(crate) const RULES: &[&str] = &["security/set"];
/// How long a kept envelope may drive a later step.
const KEPT_FOR: i64 = 30 * 86400;

/// What the page is about to do for a person, which the envelope they signed must name.
pub(crate) struct Expect<'a> {
    pub scope: &'a str,
    pub kinds: &'a [&'a str],
    /// The task and head it acts on; None for a rule, which names none.
    pub task: Option<(&'a str, &'a str)>,
    /// Anything else the signed action must say for this step: a rule's key, a merge's
    /// override.
    pub action: &'a dyn Fn(&Value) -> bool,
}

/// An `Expect::action` that asks nothing more.
pub(crate) fn any_action(_: &Value) -> bool {
    true
}

/// Whether an action's body names task `id` at `head`: on its own, or in a batch's items.
pub(super) fn names_task(action: &Value, id: &str, head: &str) -> bool {
    let text = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    if text(&action["todo"]).as_deref() == Some(id) && action["head"].as_str() == Some(head) {
        return true;
    }
    action["items"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|it| text(&it[0]).as_deref() == Some(id) && it[1].as_str() == Some(head))
}

/// While the returned guard lives, this thread's writes as `by` ride the envelope `entry` kept,
/// once the page has checked it names this very step: its own signature, this scope, `by`, one
/// of `expect.kinds`, the task and head, at most 30 days old, and a passkey still enrolled. A
/// page not served through the broker checks nothing here.
pub(crate) fn on_behalf(entry: &Value, by: &str, expect: &Expect<'_>) -> Result<OnBehalf, String> {
    let Some(b) = BROKERED.get() else {
        return Ok(OnBehalf);
    };
    let env = &entry["envelope"];
    let public = envelope::read_public(&b.public);
    let at = env["at"].as_str().and_then(clock::parse);
    let fits = envelope::check_page(env, &public) == "ok"
        && env["scope"].as_str() == Some(expect.scope)
        && env["login"].as_str() == Some(by)
        && env["kind"]
            .as_str()
            .is_some_and(|k| expect.kinds.contains(&k))
        && at.is_some_and(|a| clock::now_secs() - a <= KEPT_FOR)
        && expect
            .task
            .is_none_or(|(id, head)| names_task(&env["action"], id, head))
        && (expect.action)(&env["action"])
        && envelope::assertion_live(env, &public);
    if !fits {
        return Err(format!("no request signed by {by} for this"));
    }
    ON.with(|c| *c.borrow_mut() = Some(env.clone()));
    Ok(OnBehalf)
}

pub(crate) struct OnBehalf;

impl Drop for OnBehalf {
    fn drop(&mut self) {
        ON.with(|c| *c.borrow_mut() = None);
    }
}

/// Whether `actor` is the page's own, not a person's: `kit/...`, or the page's `user/page`.
fn page_own(actor: &str) -> bool {
    actor.starts_with("kit/") || actor == "user/page"
}

pub(crate) fn enabled() -> bool {
    BROKERED.get().is_some()
}

/// The scopes a brokered page can reach: each with a socket under the broker folder.
pub(crate) fn scopes() -> Option<Vec<String>> {
    let b = BROKERED.get()?;
    let mut out: Vec<String> = std::fs::read_dir(&b.dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("page.sock").exists())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    out.sort();
    Some(out)
}

/// The broker store for `scope`, when the page is brokered.
pub(crate) fn open(scope: &str, read_only: bool) -> Option<Result<Store, String>> {
    let b = BROKERED.get()?;
    let client = Client {
        socket: b.dir.join(scope).join("page.sock"),
        scope: scope.to_string(),
        key: Arc::clone(&b.key),
        conn: Mutex::new(None),
        timeout: TIMEOUT,
    };
    Some(Store::remote(Arc::new(client), scope, read_only).map_err(|e| e.to_string()))
}

/// While the returned guard lives, this thread's writes carry `env`.
pub(crate) fn acting(env: Value) -> Acting {
    CURRENT.with(|c| *c.borrow_mut() = Some(env));
    Acting
}

pub(crate) struct Acting;

impl Drop for Acting {
    fn drop(&mut self) {
        CURRENT.with(|c| *c.borrow_mut() = None);
    }
}

#[derive(Debug)]
struct Client {
    socket: PathBuf,
    scope: String,
    key: Arc<PageKey>,
    conn: Mutex<Option<BufReader<UnixStream>>>,
    /// How long one request waits on the broker: `TIMEOUT`, shorter in tests.
    timeout: std::time::Duration,
}

fn broker_err(message: impl Into<String>) -> Error {
    Error::Invalid {
        field: "broker".into(),
        message: message.into(),
    }
}

impl Client {
    /// The envelope a write carries: the page's own, of kind `kit`, signed now with a nonce used for
    /// this one write. A person's write names the action this thread runs, or the one a later step
    /// rides.
    fn envelope_for(&self, req: &Value) -> Result<Value, Error> {
        let current = CURRENT.with(|c| c.borrow().clone());
        let on = ON.with(|c| c.borrow().clone());
        let actor = req["actor"].as_str().unwrap_or_default();
        let for_nonce = current.as_ref().map(|e| e["nonce"].clone());
        let on = current.filter(|_| !page_own(actor)).or(on);
        if !page_own(actor) && on.is_none() {
            return Err(broker_err(format!(
                "a write as {actor} outside an action the page signed"
            )));
        }
        let at = clock::iso(clock::now_secs());
        let nonce = envelope::nonce().map_err(broker_err)?;
        let core = envelope::Core {
            scope: &self.scope,
            kind: "kit",
            login: actor,
            origin: "",
            at: &at,
            nonce: &nonce,
            action: &json!({"op": req["op"], "for": for_nonce, "on": on}),
        }
        .value();
        let page = self.key.sign(&core).map_err(broker_err)?;
        Ok(envelope::envelope(&core, page, None))
    }

    /// Sends one request and reads its reply, and once more on a fresh connection when none came
    /// (the broker may have restarted). A write goes on connections of its own. Sent again it has
    /// the same nonce, so the broker writes it once and answers as it did, or would have.
    fn exchange(&self, line: &str, write: bool) -> Result<Value, Error> {
        let connect = || -> Result<BufReader<UnixStream>, Error> {
            let s = UnixStream::connect(&self.socket)
                .map_err(|e| broker_err(format!("{}: {e}", self.socket.display())))?;
            s.set_read_timeout(Some(self.timeout))
                .and_then(|()| s.set_write_timeout(Some(self.timeout)))
                .map_err(|e| broker_err(e.to_string()))?;
            Ok(BufReader::new(s))
        };
        if write {
            let once = || round(&mut connect()?, line);
            return once().or_else(|_| once()).map_err(|e| {
                broker_err(format!("no answer, so this may or may not be written: {e}"))
            });
        }
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| broker_err("the broker connection is poisoned"))?;
        for attempt in 0..2 {
            let c = match conn.as_mut() {
                Some(c) => c,
                None => conn.insert(connect()?),
            };
            match round(c, line) {
                Ok(v) => return Ok(v),
                Err(e) if attempt == 1 => {
                    // A reply that comes late must not answer the next request.
                    *conn = None;
                    return Err(e);
                }
                Err(_) => *conn = None,
            }
        }
        Err(broker_err("the broker didn't answer"))
    }
}

/// One request and its reply line, read up to `MAX_LINE`.
fn round(c: &mut BufReader<UnixStream>, line: &str) -> Result<Value, Error> {
    c.get_mut()
        .write_all(format!("{line}\n").as_bytes())
        .map_err(|e| broker_err(e.to_string()))?;
    let mut reply = String::new();
    let n = std::io::Read::take(&mut *c, MAX_LINE)
        .read_line(&mut reply)
        .map_err(|e| broker_err(e.to_string()))?;
    if n == 0 || !reply.ends_with('\n') {
        return Err(broker_err("the broker closed the connection"));
    }
    serde_json::from_str(&reply).map_err(|e| broker_err(format!("bad reply: {e}")))
}

impl Remote for Client {
    fn call(&self, mut req: Value) -> Result<Value, Error> {
        if matches!(req["op"].as_str(), Some("patch" | "event")) {
            req["envelope"] = self.envelope_for(&req)?;
        }
        let write = matches!(req["op"].as_str(), Some("patch" | "event"));
        if req["op"] == "patch" {
            super::actions::test_stop("PODIO_TEST_BEFORE_PATCH");
        }
        let reply = self.exchange(&req.to_string(), write)?;
        if let Some(e) = reply.get("error") {
            return Err(broker_err(e.as_str().unwrap_or("the broker refused")));
        }
        Ok(reply.get("ok").cloned().unwrap_or(Value::Null))
    }
}

// ---------------------------------------------------------------------------------------------
// The broker's side.

/// `podio page broker`.
pub(crate) struct Args {
    pub socket: PathBuf,
    pub peer_uid: Option<u32>,
    pub public: Option<PathBuf>,
}

/// The uid of the peer on a Unix socket, from `SO_PEERCRED`.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_uid(s: &UnixStream) -> Option<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>()).ok()?;
    // SAFETY: `cred` and `len` are valid for writes of the size passed, and the fd is open for
    // the call's duration.
    let rc = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            std::ptr::addr_of_mut!(cred).cast(),
            &raw mut len,
        )
    };
    (rc == 0).then_some(cred.uid)
}

/// The uid of the peer on a Unix socket, from `getpeereid`.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn peer_uid(s: &UnixStream) -> Option<u32> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: `uid` and `gid` are valid for writes, and the fd is open for the call's duration.
    let rc = unsafe { libc::getpeereid(s.as_raw_fd(), &raw mut uid, &raw mut gid) };
    (rc == 0).then_some(uid)
}

pub(crate) fn run(ctx: &Ctx, args: &Args) -> Result<(), String> {
    let install = crate::machine::seal::read_install().ok();
    let peer = args
        .peer_uid
        .or(install.as_ref().map(|i| i.uid))
        .ok_or("no page user: pass --peer-uid, or seal the box (podio seal)")?;
    let public = args
        .public
        .clone()
        .or_else(|| install.as_ref().and_then(|i| i.public_dir.clone()))
        .ok_or("no public folder: pass --public, or seal the box (podio seal)")?;
    let scope = ctx.scope()?.to_string();
    ctx.open()?;
    let listener = listen(&args.socket)?;
    println!(
        "{}",
        json!({"listening": args.socket, "scope": scope, "peer_uid": peer})
    );
    let _ = std::io::stdout().flush();
    crate::messages::retry::watch(ctx);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if peer_uid(&stream) != Some(peer) {
            eprintln!(
                "{}",
                json!({"refused": "peer", "uid": peer_uid(&stream), "scope": scope})
            );
            continue;
        }
        let ctx = ctx.clone();
        let public = public.clone();
        std::thread::spawn(move || {
            if let Err(e) = session(&ctx, stream, &public) {
                eprintln!("{}", json!({"error": e, "scope": ctx.scope}));
            }
        });
    }
    Ok(())
}

/// Binds `path`, replacing a socket left by an earlier broker but never any other file.
fn listen(path: &Path) -> Result<UnixListener, String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() => {
            if UnixStream::connect(path).is_ok() {
                return Err(format!("another broker listens on {}", path.display()));
            }
            std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(_) => return Err(format!("{} exists and isn't a socket", path.display())),
        Err(_) => {}
    }
    let l = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(l)
}

fn session(ctx: &Ctx, stream: UnixStream, public: &Path) -> Result<(), String> {
    let mut store = ctx.open()?;
    let mut out = stream.try_clone().map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(stream);
    loop {
        let mut line = String::new();
        let n = std::io::Read::take(&mut lines, MAX_LINE)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        if !line.ends_with('\n') {
            return Err("a request longer than the broker reads".into());
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(req) => match answer(&mut store, &req, public) {
                Ok(v) => json!({"ok": v}),
                Err(e) => json!({"error": e}),
            },
            Err(e) => json!({"error": format!("not a request: {e}")}),
        };
        out.write_all(format!("{reply}\n").as_bytes())
            .map_err(|e| e.to_string())?;
    }
}

fn answer(store: &mut Store, req: &Value, public: &Path) -> Result<Value, String> {
    if matches!(req["op"].as_str(), Some("patch" | "event")) {
        let _one = WRITING
            .lock()
            .map_err(|_| "the broker's write lock is poisoned")?;
        let public = envelope::read_public(public);
        let env = &req["envelope"];
        if envelope::check_page(env, &public) != "ok" {
            return Err("refused: the write carries no envelope the page signed".into());
        }
        let nonce = env["nonce"].as_str().unwrap_or_default();
        let request = podio_state::remote::digest(req);
        if let Some((was, reply)) = store.answered(nonce).map_err(|e| e.to_string())? {
            if was == request {
                return Ok(reply);
            }
            return Err("refused: this envelope was used for another write".into());
        }
        allowed(store, req, &public)?;
        let at = clock::now_secs();
        // An envelope may be as far ahead of this clock as behind it.
        let since = at - 2 * fresh();
        let once = Once {
            nonce,
            request: &request,
            at,
            since,
        };
        return podio_state::remote::serve_once(store, req, Some(&once)).map_err(|e| e.to_string());
    }
    podio_state::remote::serve(store, req).map_err(|e| e.to_string())
}

/// Whether a write may go in: its envelope, which the page signed, is fresh, and covers its actor and kind.
fn allowed(store: &Store, req: &Value, public: &envelope::Public) -> Result<(), String> {
    let env = &req["envelope"];
    if env["nonce"].as_str().is_none_or(str::is_empty) {
        return Err("refused: the envelope has no nonce".into());
    }
    if env["scope"].as_str() != Some(store.scope()) {
        return Err("refused: the envelope is for another scope".into());
    }
    let at = env["at"].as_str().and_then(clock::parse);
    if at.is_none_or(|a| (clock::now_secs() - a).abs() > fresh()) {
        return Err("refused: the envelope is stale".into());
    }
    let actor = req["actor"].as_str().unwrap_or_default();
    let kind = env["kind"].as_str().unwrap_or_default();
    let login = env["login"].as_str().unwrap_or_default();
    if page_own(actor) {
        if kind != "kit" || login != actor {
            return Err(format!(
                "refused: a write as {actor} needs the page's own envelope"
            ));
        }
        return check_tail(store, req, env, public, kind);
    }
    if let Some(user) = actor.strip_prefix("user/") {
        if kind == "kit" {
            // The person's own action, written on by the page, as one of two things, each judged
            // only by its own rule. Its continuation names the action as the one it writes for:
            // within MAX_ACTION of the action's start, with the passkey its kind needs (one
            // removed since still counts: the action was taken in while it was enrolled). A
            // later step on the watch names none: at most KEPT_FOR old, with a passkey still
            // enrolled.
            let on = &env["action"]["on"];
            let on_kind = on["kind"].as_str().unwrap_or_default();
            let age = on["at"]
                .as_str()
                .and_then(clock::parse)
                .map(|a| (clock::now_secs() - a).abs());
            let authorized = if env["action"]["for"].is_null() {
                age.is_some_and(|a| a <= KEPT_FOR) && envelope::assertion_live(on, public)
            } else {
                env["action"]["for"] == on["nonce"]
                    && age.is_some_and(|a| a <= max_action())
                    && (!ASSERTED.contains(&on_kind)
                        || envelope::check_assertion(on, public) == "ok")
            };
            if login != actor
                || envelope::check_page(on, public) != "ok"
                || on["scope"].as_str() != Some(store.scope())
                || on["login"].as_str() != Some(user)
                || !authorized
            {
                return Err(format!(
                    "refused: a write as {actor} needs that person's signed request"
                ));
            }
            return check_tail(store, req, env, public, kind);
        }
        if user != login {
            return Err(format!(
                "refused: a write as {actor} needs that person's action"
            ));
        }
    } else if actor.starts_with("kit/") {
        if kind != "kit" || login != actor {
            return Err(format!(
                "refused: a write as {actor} needs the page's own envelope"
            ));
        }
    } else {
        return Err(format!("refused: the page doesn't write as {actor}"));
    }
    check_tail(store, req, env, public, kind)
}

/// The checks every write passes after its actor's: the person's passkey where the action needs
/// it, that the action covers what the write does, and a page action recorded with its own
/// envelope.
fn check_tail(
    store: &Store,
    req: &Value,
    env: &Value,
    public: &envelope::Public,
    kind: &str,
) -> Result<(), String> {
    let on = &env["action"]["on"];
    let signed = if kind == "kit" { on } else { env };
    let asserted = envelope::check_assertion(signed, public) == "ok";
    if ASSERTED.contains(&kind) && !asserted {
        return Err(format!(
            "refused: {kind} needs the person's passkey over this action"
        ));
    }
    let own = page_own(req["actor"].as_str().unwrap_or_default());
    let act = Signed {
        env: signed,
        login: signed["login"].as_str().unwrap_or_default(),
        kind: signed["kind"].as_str().unwrap_or_default(),
        action: &signed["action"],
        asserted,
        later: kind == "kit" && env["action"]["for"].is_null(),
        public,
    };
    let st = store.read().map_err(|e| e.to_string())?;
    if req["op"] == "patch" {
        let after = podio_state::remote::patched(&st, &req["patch"]).map_err(|e| e.to_string())?;
        if !own {
            act.covers_patch(&st, &after)?;
        } else if answers_policy(&st, &after) || covers::sets_policy(&st, &after) {
            return Err("refused: a policy answer needs the person's passkey over it".into());
        }
    }
    for e in req["events"].as_array().into_iter().flatten() {
        if e["kind"] == envelope::EVENT {
            return Err("refused: a page action is recorded on its own".into());
        }
        if !own {
            let what = e["kind"].as_str().unwrap_or_default();
            act.covers_event(&st, what, e["key"].as_str(), &e["payload"])?;
        }
    }
    if req["op"] == "event" && req["kind"] == envelope::EVENT {
        // Its own envelope, or (written late) the page's continuation over it.
        let own = req["payload"] == *env
            || (kind == "kit"
                && req["payload"].is_object()
                && req["payload"] == env["action"]["on"]
                && env["action"]["for"] == req["payload"]["nonce"]);
        if !own {
            return Err("refused: a page action is recorded with its own envelope".into());
        }
        let seen = store
            .events(Some(envelope::EVENT), 0)
            .map_err(|e| e.to_string())?
            .iter()
            .any(|e| e.payload["nonce"] == req["payload"]["nonce"]);
        if seen {
            return Err("refused: this page action is already recorded".into());
        }
    } else if req["op"] == "event" && !own {
        let what = req["kind"].as_str().unwrap_or_default();
        act.covers_event(&st, what, req["key"].as_str(), &req["payload"])?;
    }
    Ok(())
}

/// Whether a write changes a policy decision: one that drops the `policy` mark, or the whole
/// decision, changes it too.
fn answers_policy(before: &State, after: &State) -> bool {
    let c = Collection::Decisions;
    let (was, is) = (before.list(c), after.list(c));
    let made = is.iter().filter(|d| !was.contains(d));
    let undone = was.iter().filter(|d| !is.contains(d));
    let policy = |d: &Value| d.get("policy").is_some_and(|p| !p.is_null());
    made.chain(undone).any(policy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::time::Duration;

    /// A broker that drops the first connection unanswered, answers the second too late, and
    /// answers every later one at once with the connection's number.
    fn flaky_broker(sock: &Path) {
        let l = UnixListener::bind(sock).unwrap();
        std::thread::spawn(move || {
            for (n, stream) in l.incoming().enumerate() {
                let mut s = stream.unwrap();
                let mut line = String::new();
                let mut r = BufReader::new(s.try_clone().unwrap());
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                match n {
                    0 => drop(s),
                    1 => {
                        std::thread::sleep(Duration::from_millis(400));
                        let _ = writeln!(s, "{}", json!({"ok": "late"}));
                        // Hold the connection, answering nothing more.
                        let _ = r.read_to_end(&mut Vec::new());
                    }
                    _ => {
                        let _ = writeln!(s, "{}", json!({"ok": n}));
                        let _ = r.read_to_end(&mut Vec::new());
                    }
                }
            }
        });
    }

    #[test]
    fn a_push_needs_room_left_in_the_action_to_record_it() {
        let max = 6 * 3600;
        assert!(room_for_effect(0, 0, max));
        assert!(room_for_effect(0, max - max / 12, max));
        assert!(!room_for_effect(0, max - max / 12 + 1, max));
        assert!(!room_for_effect(0, max + 1, max));
    }

    #[test]
    fn a_read_that_failed_twice_leaves_no_connection_for_a_late_reply_to_answer() {
        let dir = std::env::temp_dir().join(format!("podio-broker-client-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("page.sock");
        flaky_broker(&sock);
        let client = Client {
            socket: sock,
            scope: "s".into(),
            key: Arc::new(PageKey::load_or_create(&dir).unwrap()),
            conn: Mutex::new(None),
            timeout: Duration::from_millis(150),
        };
        let line = json!({"op": "meta"}).to_string();
        assert!(client.exchange(&line, false).is_err());
        // Let the late reply arrive on the connection the failed read used.
        std::thread::sleep(Duration::from_millis(400));
        let next = client.exchange(&line, false).unwrap();
        assert_eq!(next, json!({"ok": 2}), "a fresh connection answers");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_write_whose_answer_was_lost_is_sent_again_as_it_was_and_then_fails_aloud() {
        let dir = std::env::temp_dir().join(format!("podio-broker-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("page.sock");
        let l = UnixListener::bind(&sock).unwrap();
        let (tx, sent) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (n, stream) in l.incoming().take(4).enumerate() {
                let mut s = stream.unwrap();
                let mut line = String::new();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let _ = r.read_line(&mut line);
                tx.send(line).unwrap();
                if n == 1 {
                    let _ = writeln!(s, "{}", json!({"ok": 7}));
                }
            }
        });
        let client = Client {
            socket: sock,
            scope: "s".into(),
            key: Arc::new(PageKey::load_or_create(&dir).unwrap()),
            conn: Mutex::new(None),
            timeout: Duration::from_secs(5),
        };
        let log = json!({"op": "event", "actor": "kit/page", "kind": "k", "payload": {}});
        assert_eq!(client.call(log.clone()).unwrap(), json!(7));
        let (first, again) = (sent.recv().unwrap(), sent.recv().unwrap());
        assert_eq!(first, again);
        let e = client.call(log).unwrap_err().to_string();
        assert!(e.contains("may or may not be written"), "{e}");
        let next = sent.recv().unwrap();
        assert_ne!(first, next, "another write has a nonce of its own");
        assert_eq!(next, sent.recv().unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_patch_that_takes_the_policy_mark_off_still_answers_a_policy() {
        let dir = std::env::temp_dir().join(format!("podio-broker-policy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = Store::open(dir.join("state.db"), "s").unwrap();
        let doc = |id: i64| json!({"id": id, "title": "t", "since": "2026-12-17T00:00:00+00:00"});
        let mut policy = doc(1);
        policy["policy"] = json!({"key": "k", "on": {"yes": 1}});
        store
            .edit(&podio_state::Actor::Central, |st| {
                st.list_mut(Collection::Decisions)
                    .extend([policy.clone(), doc(2)]);
                Ok(())
            })
            .unwrap();
        let now = store.list(Collection::Decisions).unwrap();
        let st = store.read().unwrap();
        let of = |p: Value| {
            let p = json!({"colls": {"decisions": p}, "meta": {}});
            podio_state::remote::patched(&st, &p).map(|after| answers_policy(&st, &after))
        };
        let sum = podio_state::remote::digest;
        let (one, two) = (sum(&now[0]), sum(&now[1]));
        let mut marked = doc(2);
        marked["policy"] = policy["policy"].clone();
        let mut renamed = doc(2);
        renamed["title"] = json!("u");
        for (p, is) in [
            (
                json!({"docs": {"1": {"before": one, "after": doc(1)}}}),
                true,
            ),
            (json!({"docs": {"1": {"before": one, "gone": true}}}), true),
            (
                json!({"docs": {"2": {"before": two, "after": marked}}}),
                true,
            ),
            (
                json!({"docs": {"2": {"before": two, "after": renamed}}}),
                false,
            ),
        ] {
            assert_eq!(of(p.clone()).unwrap(), is, "{p}");
        }
        let before = sum(&json!(now));
        for (after, is) in [
            (json!([doc(1), now[1]]), true),
            (json!([now[1]]), true),
            (json!([now[1], now[0]]), false),
        ] {
            assert_eq!(of(json!({"before": before, "after": after})).unwrap(), is);
        }
        assert!(of(json!({"before": before})).is_err());
        assert!(of(json!({"docs": "x"})).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_entry_that_doesnt_say_all_it_was_given_for_is_never_signed() {
        let whole = json!({"by": "me@github", "head": "a", "url": "u", "class": "standard",
            "clears": ["ci"], "over": ["r"], "tapped_at": "2026-12-24T00:00:00+00:00",
            "envelope": {"nonce": "n"}});
        assert!(seal_core("s", "1", &whole).is_some());
        assert!(seal_core("s", "", &whole).is_none());
        let mut plain = whole.clone();
        plain.as_object_mut().unwrap().remove("over");
        assert!(seal_core("s", "1", &plain).is_some());
        for k in [
            "by",
            "head",
            "url",
            "class",
            "clears",
            "tapped_at",
            "envelope",
        ] {
            let mut e = whole.clone();
            e.as_object_mut().unwrap().remove(k);
            assert!(seal_core("s", "1", &e).is_none(), "no {k}");
        }
        for (k, v) in [
            ("by", json!("")),
            ("head", Value::Null),
            ("class", json!(["standard"])),
            ("clears", json!("ci")),
            ("clears", json!([1])),
            ("over", Value::Null),
            ("tapped_at", json!("soon")),
            ("envelope", json!({"nonce": null})),
        ] {
            let mut e = whole.clone();
            e[k] = v.clone();
            assert!(seal_core("s", "1", &e).is_none(), "{k}: {v}");
        }
    }
}
