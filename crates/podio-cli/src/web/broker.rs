//! The page broker (RFC-7 §3): the agent-side process that holds the store for a page that runs as
//! another user. It listens on one Unix socket, takes connections only from the page user's uid
//! (`SO_PEERCRED`), and answers three verbs: `cards`, `watch` and `act`. An action is written only
//! after its envelope verifies against the public keys, which come from outside the store.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use podio_state::{Actor, State};
use serde_json::{json, Value};

use super::auth::{self, StepUp};
use super::envelope::{self, Keys};
use super::{dispatch, setting, settings_of, store_marker, version_of, Agent, Settings};
use crate::records::clock;
use crate::records::page::LiveCache;
use crate::scope::Ctx;

const MAX_LINE: u64 = 256 * 1024;
/// How far an envelope's `at` may be from the broker's clock: a step-up lives two minutes.
const FRESH_SECS: i64 = 300;
const PING_SECS: i64 = 15;
const ACT_TIMEOUT: Duration = Duration::from_secs(300);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const PAGE_USER: &str = "podio-page";

/// One broker: the scope it writes, the only uid it talks to and where it reads public keys.
#[derive(Debug)]
pub(crate) struct Broker {
    agent: Agent,
    scope: String,
    uid: u32,
    keys: PathBuf,
    cache: Mutex<LiveCache>,
    acting: Mutex<HashMap<String, i64>>,
}

/// What `podio page broker` was given; each falls back to the scope's config, then the default.
#[derive(Debug, Default)]
pub(crate) struct Options {
    pub scope: Option<String>,
    pub socket: Option<PathBuf>,
    pub allow_uid: Option<u32>,
    pub keys: Option<PathBuf>,
}

/// `page.broker_socket`, else `/run/podio/<scope>/page.sock`.
pub(crate) fn socket_of(st: &State, scope: &str) -> PathBuf {
    match setting(st, "page.broker_socket") {
        Value::String(s) if !s.is_empty() => PathBuf::from(s),
        _ => PathBuf::from(format!("/run/podio/{scope}/page.sock")),
    }
}

/// `page.broker_uid`, else the `podio-page` user's uid.
pub(crate) fn uid_of(st: &State) -> Option<u32> {
    setting(st, "page.broker_uid")
        .as_u64()
        .and_then(|u| u32::try_from(u).ok())
        .or_else(|| user_uid(PAGE_USER))
}

fn user_uid(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: `name` is a valid C string that outlives the call; the result is read at once.
    let pw = unsafe { libc::getpwnam(name.as_ptr()) };
    if pw.is_null() {
        return None;
    }
    // SAFETY: getpwnam returned a non-null pointer to a passwd entry, valid until the next call.
    Some(unsafe { (*pw).pw_uid })
}

#[cfg(target_os = "linux")]
pub(crate) fn peer_uid(s: &UnixStream) -> Result<u32, String> {
    use std::os::fd::AsRawFd as _;
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the descriptor is the stream's; `cred` and `len` are valid for writes of their size.
    let rc = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut len,
        )
    };
    if rc != 0 || len as usize != std::mem::size_of::<libc::ucred>() {
        return Err(format!(
            "can't read the caller's uid: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(cred.uid)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn peer_uid(_: &UnixStream) -> Result<u32, String> {
    Err("the broker checks callers with SO_PEERCRED, which only Linux has".into())
}

fn bind(path: &Path) -> Result<UnixListener, String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() => {
            if UnixStream::connect(path).is_ok() {
                return Err(format!(
                    "a broker is already listening on {}",
                    path.display()
                ));
            }
            std::fs::remove_file(path)
                .map_err(|e| format!("can't remove the stale {}: {e}", path.display()))?;
        }
        Ok(_) => return Err(format!("{} exists and is not a socket", path.display())),
        Err(_) => {}
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    }
    let l =
        UnixListener::bind(path).map_err(|e| format!("can't listen on {}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))
        .map_err(|e| format!("can't set {}'s mode: {e}", path.display()))?;
    Ok(l)
}

/// `podio page broker`: serve one scope's page over its socket until killed.
pub(crate) fn run(ctx: &Ctx, o: Options) -> Result<(), String> {
    let mut ctx = ctx.clone();
    if let Some(s) = o.scope {
        ctx.scope = Some(s);
    }
    let scope = ctx.scope()?.to_string();
    let st = ctx.open_read_only()?.read().map_err(|e| e.to_string())?;
    let socket = o.socket.unwrap_or_else(|| socket_of(&st, &scope));
    let uid = o.allow_uid.or_else(|| uid_of(&st)).ok_or_else(|| {
        format!("no {PAGE_USER} user on this machine: set page.broker_uid or pass --allow-uid")
    })?;
    let keys = envelope::keys_dir(o.keys.as_deref())?;
    let broker = Arc::new(Broker {
        agent: Agent::new(ctx),
        scope: scope.clone(),
        uid,
        keys: keys.clone(),
        cache: Mutex::new(LiveCache::new(60)),
        acting: Mutex::new(HashMap::new()),
    });
    let listener = bind(&socket)?;
    println!(
        "{}",
        json!({"listening": socket.display().to_string(), "scope": scope, "allow_uid": uid,
            "keys": keys.display().to_string()})
    );
    let _ = std::io::stdout().flush();
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        let b = Arc::clone(&broker);
        std::thread::spawn(move || b.serve(stream));
    }
    Ok(())
}

fn send(stream: &mut UnixStream, v: &Value) -> std::io::Result<()> {
    let mut line = v.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

fn refusal(status: u16, error: &str) -> Value {
    json!({"ok": false, "status": status, "error": error})
}

impl Broker {
    fn serve(&self, mut stream: UnixStream) {
        let peer = match peer_uid(&stream) {
            Ok(uid) => uid,
            Err(e) => {
                let _ = send(&mut stream, &refusal(403, &e));
                return;
            }
        };
        if peer != self.uid {
            eprintln!("podio page broker: refused a caller with uid {peer}");
            let _ = send(
                &mut stream,
                &refusal(403, &format!("uid {peer} is not the page's user")),
            );
            return;
        }
        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
        let mut line = String::new();
        let read = stream
            .try_clone()
            .map(|s| BufReader::new(s.take(MAX_LINE)).read_line(&mut line));
        let req: Value = match read {
            Ok(Ok(_)) => serde_json::from_str(&line).unwrap_or(Value::Null),
            _ => Value::Null,
        };
        let reply = match req.get("verb").and_then(Value::as_str) {
            Some("cards") => self.cards(),
            Some("act") => self.act(req.get("envelope").unwrap_or(&Value::Null)),
            Some("watch") => {
                let since = req
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.watch(&mut stream, since);
                return;
            }
            _ => refusal(400, "expected {verb: cards|watch|act}"),
        };
        let _ = send(&mut stream, &reply);
    }

    fn snapshot(&self) -> Result<(String, Value, Settings), String> {
        let doc = super::build(&self.agent.ctx, &self.cache)?;
        let st = self
            .agent
            .ctx
            .open_read_only()?
            .read()
            .map_err(|e| e.to_string())?;
        Ok((version_of(&doc), doc, settings_of(&st)))
    }

    fn cards(&self) -> Value {
        match self.snapshot() {
            Ok((version, doc, s)) => json!({"ok": true, "version": version, "page": doc,
                "settings": {"answerers": s.answerers, "session_ttl": s.session_ttl, "sign": true}}),
            Err(e) => refusal(500, &e),
        }
    }

    /// Sends `{version}` each time the cards change, and a ping now and then so a page that
    /// went away is noticed; ends when the page hangs up.
    fn watch(&self, stream: &mut UnixStream, since: &str) {
        let mut last = since.to_string();
        let mut seen = None;
        let mut built = 0;
        let mut pinged = clock::now_secs();
        loop {
            let (marker, every) = store_marker(&self.agent.ctx);
            let now = clock::now_secs();
            if marker != seen || now - built >= every {
                if let Ok(doc) = super::build(&self.agent.ctx, &self.cache) {
                    let v = version_of(&doc);
                    if v != last {
                        if send(stream, &json!({"version": v})).is_err() {
                            return;
                        }
                        last = v;
                    }
                }
                seen = marker;
                built = now;
            }
            if now - pinged >= PING_SECS {
                if send(stream, &json!({"ping": now})).is_err() {
                    return;
                }
                pinged = now;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    fn act(&self, env: &Value) -> Value {
        let (status, out) = self.check_and_act(env);
        if status >= 400 {
            eprintln!(
                "podio page broker: {} by {}: {status}",
                env.get("kind").and_then(Value::as_str).unwrap_or("?"),
                env.get("login").and_then(Value::as_str).unwrap_or("?")
            );
        }
        json!({"ok": true, "status": status, "out": out})
    }

    fn check_and_act(&self, env: &Value) -> (u16, Value) {
        let no = |status: u16, e: String| (status, json!({"error": e}));
        let keys = match Keys::load(&self.keys) {
            Ok(k) => k,
            Err(e) => return no(500, format!("can't read the page's public keys: {e}")),
        };
        let checked = match envelope::verify(env, &keys) {
            Ok(c) => c,
            Err(e) => return no(403, format!("the action's signature doesn't verify: {e}")),
        };
        let field = |k: &str| env.get(k).and_then(Value::as_str).unwrap_or_default();
        if field("scope") != self.scope {
            return no(
                403,
                format!(
                    "the action is for scope {}, not {}",
                    field("scope"),
                    self.scope
                ),
            );
        }
        let now = clock::now_secs();
        match clock::parse(field("at")) {
            Some(at) if (now - at).abs() <= FRESH_SECS => {}
            _ => return no(403, "the action is too old or from the future".into()),
        }
        let (kind, login, nonce) = (field("kind"), field("login"), field("nonce"));
        let st = match self
            .agent
            .ctx
            .open_read_only()
            .and_then(|s| s.read().map_err(|e| e.to_string()))
        {
            Ok(st) => st,
            Err(e) => return no(500, e),
        };
        if !settings_of(&st).answerers.iter().any(|a| a == login) {
            return no(403, format!("{login} may not act from the page"));
        }
        if let Err(o) = self.spend_nonce(nonce, kind, login, env, now) {
            return o;
        }
        let action = env.get("action").cloned().unwrap_or(Value::Null);
        if kind == "passkey" {
            return passkey_event(&self.agent.ctx, login, &action, env);
        }
        let su = checked.credential.map(|c| StepUp {
            credential: auth::short(&c),
            envelope: Some(env.clone()),
        });
        dispatch(&self.agent, kind, login, &action, su.as_ref(), Some(env))
    }

    /// Records the nonce before acting, under one lock, so a replayed envelope is refused even
    /// after a restart.
    fn spend_nonce(
        &self,
        nonce: &str,
        kind: &str,
        login: &str,
        env: &Value,
        now: i64,
    ) -> Result<(), (u16, Value)> {
        let mut acting = self
            .acting
            .lock()
            .map_err(|_| (500, json!({"error": "broker state poisoned"})))?;
        acting.retain(|_, at| now - *at <= 2 * FRESH_SECS);
        if acting.contains_key(nonce) {
            return Err((409, json!({"error": "this action was already taken"})));
        }
        let store = self
            .agent
            .ctx
            .open()
            .map_err(|e| (500, json!({"error": e})))?;
        let used = store
            .last_event("page.act", nonce)
            .map_err(|e| (500, json!({"error": e.to_string()})))?;
        if used.is_some() {
            return Err((409, json!({"error": "this action was already taken"})));
        }
        let id = envelope::content_id(env).unwrap_or_default();
        store
            .append_event(
                &Actor::Kit("page".into()),
                "page.act",
                Some(nonce),
                &json!({"kind": kind, "login": login, "id": id}),
            )
            .map_err(|e| (500, json!({"error": e.to_string()})))?;
        acting.insert(nonce.to_string(), now);
        Ok(())
    }
}

/// A passkey change the page made, logged in every scope with its envelope.
fn passkey_event(ctx: &Ctx, login: &str, action: &Value, env: &Value) -> (u16, Value) {
    let text = |k: &str| action.get(k).and_then(Value::as_str).unwrap_or_default();
    let event = text("event");
    let what = match event {
        "page.passkey_added" => "added",
        "page.passkey_removed" => "removed",
        _ => return (400, json!({"error": "not a passkey event"})),
    };
    let line = format!(
        "Passkey {what} for this machine's status pages: {} ({}, by {login}).",
        text("label"),
        text("credential")
    );
    let payload = json!({"label": text("label"), "at": clock::iso(clock::now_secs()),
        "login": login, "rp_id": text("rp_id"), "page_envelope": env});
    super::announce(ctx, event, text("credential"), &payload, &line);
    (200, json!({"logged": event}))
}

fn request(sock: &Path, req: &Value, timeout: Duration) -> Result<Value, String> {
    let mut s = UnixStream::connect(sock)
        .map_err(|e| format!("can't reach the broker at {}: {e}", sock.display()))?;
    s.set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    send(&mut s, req).map_err(|e| format!("can't write to the broker: {e}"))?;
    let mut line = String::new();
    BufReader::new(s.take(16 * MAX_LINE))
        .read_line(&mut line)
        .map_err(|e| format!("no answer from the broker: {e}"))?;
    let v: Value = serde_json::from_str(&line).map_err(|_| "the broker's answer is not JSON")?;
    if v.get("ok") == Some(&Value::Bool(true)) {
        Ok(v)
    } else {
        Err(v
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("the broker refused")
            .to_string())
    }
}

/// The cards document, its version and the settings the page acts on, from the broker.
#[derive(Debug)]
pub(crate) struct Cards {
    pub version: String,
    pub doc: Value,
    pub settings: Settings,
}

pub(crate) fn cards(sock: &Path) -> Result<Cards, String> {
    let v = request(sock, &json!({"verb": "cards"}), READ_TIMEOUT)?;
    let s = &v["settings"];
    Ok(Cards {
        version: v["version"].as_str().unwrap_or_default().to_string(),
        doc: v["page"].clone(),
        settings: Settings {
            answerers: serde_json::from_value(s["answerers"].clone()).unwrap_or_default(),
            session_ttl: s["session_ttl"].as_i64().unwrap_or(12 * 3600),
            sign: true,
        },
    })
}

/// Sends one signed action; the answer is the action's own status and body.
pub(crate) fn act(sock: &Path, env: &Value) -> (u16, Value) {
    match request(sock, &json!({"verb": "act", "envelope": env}), ACT_TIMEOUT) {
        Ok(v) => (
            v["status"]
                .as_u64()
                .and_then(|s| u16::try_from(s).ok())
                .unwrap_or(500),
            v["out"].clone(),
        ),
        Err(e) => (502, json!({"error": e})),
    }
}

/// Calls `changed` each time the broker says the cards changed; returns when it hangs up.
pub(crate) fn watch(sock: &Path, version: &str, changed: impl Fn()) -> Result<(), String> {
    let mut s = UnixStream::connect(sock)
        .map_err(|e| format!("can't reach the broker at {}: {e}", sock.display()))?;
    s.set_read_timeout(Some(Duration::from_secs(4 * PING_SECS.unsigned_abs())))
        .map_err(|e| e.to_string())?;
    send(&mut s, &json!({"verb": "watch", "version": version}))
        .map_err(|e| format!("can't write to the broker: {e}"))?;
    let mut r = BufReader::new(s);
    loop {
        let mut line = String::new();
        match r.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(e.to_string()),
        }
        let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if v.get("ok") == Some(&Value::Bool(false)) {
            return Err(v["error"].as_str().unwrap_or("refused").to_string());
        }
        if v.get("version").is_some() {
            changed();
        }
    }
}
