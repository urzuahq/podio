//! `podio serve`: the status page server (MILE-4): renders `page cards`, signs the person in with
//! a passkey, and takes the actions RFC-5 keeps.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Duration;

use podio_state::State;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

use crate::records::clock;
use crate::records::page::{self, Github, LiveCache};
use crate::scope::Ctx;
use crate::settings::{self, Span};

mod accept;
mod actions;
pub(crate) mod auth;
pub(crate) mod broker;
pub(crate) mod envelope;
mod http;
mod render;
pub(crate) mod verify;

#[derive(clap::Args, Debug)]
pub(crate) struct Args {
    /// The scope to serve; else `--scope` or `PODIO_SCOPE`.
    scope: Option<String>,
    /// Port on 127.0.0.1; 0 picks a free one. The first stdout line names the address.
    #[arg(long)]
    port: u16,
    /// The page's public origin, `https://<host>[:<port>]`; repeat for more. Without it, any
    /// `*.ts.net` host is its own origin.
    #[arg(long, value_name = "URL")]
    origin: Vec<String>,
    /// Never open the store: read cards from, and send signed actions to, the agent-side broker on
    /// this Unix socket (`podio page broker`, RFC-7).
    #[arg(long, value_name = "SOCKET")]
    broker: Option<PathBuf>,
    /// The page's own files (passkeys, sessions, its signing key and `public/`); else
    /// `PODIO_PAGE_DIR`, else `~/.config/podio`.
    #[arg(long, value_name = "DIR")]
    state_dir: Option<PathBuf>,
}

/// One built page: its cards document and a version that changes with its content.
#[derive(Debug, Clone)]
pub(crate) struct Snap {
    pub version: String,
    pub doc: Value,
}

/// The side that writes the store: the page itself, or the broker on the page's behalf.
#[derive(Debug)]
pub(crate) struct Agent {
    pub ctx: Ctx,
    busy: Mutex<HashSet<String>>,
}

/// A subject an action is running on; dropping it frees the subject.
pub(crate) struct Busy<'a> {
    agent: &'a Agent,
    key: String,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        if let Ok(mut b) = self.agent.busy.lock() {
            b.remove(&self.key);
        }
    }
}

impl Agent {
    pub(crate) fn new(ctx: Ctx) -> Agent {
        Agent {
            ctx,
            busy: Mutex::new(HashSet::new()),
        }
    }

    /// Claims `key` for one action at a time; None while another holds it.
    pub(crate) fn claim(&self, key: &str) -> Option<Busy<'_>> {
        let mut b = self.busy.lock().ok()?;
        b.insert(key.to_string()).then(|| Busy {
            agent: self,
            key: key.to_string(),
        })
    }
}

/// Where the page's cards come from and its actions go.
#[derive(Debug)]
pub(crate) enum Backend {
    Store(Agent),
    Broker(PathBuf),
}

/// The scope settings the page acts on: read from the store, or as the broker last sent them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub answerers: Vec<String>,
    pub session_ttl: i64,
    pub sign: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            answerers: Vec::new(),
            session_ttl: 12 * 3600,
            sign: false,
        }
    }
}

pub(crate) fn settings_of(st: &State) -> Settings {
    Settings {
        answerers: st
            .meta
            .get("answerers")
            .cloned()
            .and_then(|a| serde_json::from_value(a).ok())
            .unwrap_or_default(),
        session_ttl: secs(st, "page.session_ttl", 12 * 3600),
        sign: setting(st, "page.sign") == Value::Bool(true),
    }
}

/// A key's effective value; a malformed one reads as its default.
pub(crate) fn setting(st: &State, name: &str) -> Value {
    settings::resolve(name, None, &st.meta)
        .ok()
        .filter(|r| !r.invalid)
        .map_or_else(|| settings::default_value(name), |r| r.value)
}

#[derive(Debug)]
pub(crate) struct App {
    pub ctx: Ctx,
    pub scope: String,
    pub port: u16,
    pub origins: Vec<auth::Site>,
    pub auth: auth::Auth,
    pub snap: RwLock<Snap>,
    pub changed: tokio::sync::watch::Sender<String>,
    pub backend: Backend,
    sent: RwLock<Settings>,
    cache: Mutex<LiveCache>,
    kick: (Mutex<bool>, Condvar),
}

impl App {
    pub(crate) fn settings(&self) -> Settings {
        match &self.backend {
            Backend::Store(a) => a
                .ctx
                .open_read_only()
                .ok()
                .and_then(|s| s.read().ok())
                .map(|st| settings_of(&st))
                .unwrap_or_default(),
            Backend::Broker(_) => Settings {
                sign: true,
                ..self.sent.read().map(|s| s.clone()).unwrap_or_default()
            },
        }
    }

    /// Runs one action: here, or through the broker, which needs it signed.
    pub(crate) fn act(
        &self,
        kind: &str,
        login: &str,
        body: &Value,
        su: Option<&auth::StepUp>,
        env: Option<&Value>,
    ) -> (u16, Value) {
        match &self.backend {
            Backend::Store(agent) => dispatch(agent, kind, login, body, su, env),
            Backend::Broker(sock) => match env {
                Some(env) => broker::act(sock, env),
                None => (
                    500,
                    json!({"error": "the broker takes only signed actions"}),
                ),
            },
        }
    }

    /// Logs a passkey change, signed while the page signs; through the broker when there is one.
    pub(crate) fn announce_passkey(&self, cred: &auth::Cred, login: &str, kind: &str) {
        let s = self.settings();
        if !s.sign {
            announce_passkey(&self.ctx, cred, Some(login), kind, None);
            return;
        }
        let action = json!({"event": kind, "credential": auth::short(&cred.id),
            "label": cred.label, "rp_id": cred.rp_id});
        let signed = envelope::new(&self.scope, "passkey", login, clock::now_secs(), &action)
            .and_then(|mut env| {
                self.auth
                    .files
                    .page_key()
                    .map_err(|e| e.0)?
                    .sign(&mut env)?;
                Ok(env)
            });
        let env = match signed {
            Ok(env) => env,
            Err(e) => {
                eprintln!("podio serve: can't sign the passkey change: {e}");
                return;
            }
        };
        match &self.backend {
            Backend::Store(_) => announce_passkey(&self.ctx, cred, Some(login), kind, Some(&env)),
            Backend::Broker(sock) => {
                let (status, out) = broker::act(sock, &env);
                if status != 200 {
                    eprintln!("podio serve: the broker refused the passkey change: {out}");
                }
            }
        }
    }

    /// Asks the builder for a fresh page now; `github` also drops the cached GitHub reads.
    pub(crate) fn rebuild(&self, github: bool) {
        if github {
            if let Ok(mut c) = self.cache.lock() {
                c.invalidate();
            }
        }
        let (m, cv) = &self.kick;
        if let Ok(mut k) = m.lock() {
            *k = true;
            cv.notify_all();
        }
    }

    fn build_once(&self) -> Result<(), String> {
        let (version, doc) = match &self.backend {
            Backend::Store(_) => {
                let doc = build(&self.ctx, &self.cache)?;
                (version_of(&doc), doc)
            }
            Backend::Broker(sock) => {
                let c = broker::cards(sock)?;
                if let Ok(mut s) = self.sent.write() {
                    *s = c.settings;
                }
                (c.version, c.doc)
            }
        };
        let new = {
            let mut s = self.snap.write().map_err(|_| "page snapshot poisoned")?;
            let new = s.version != version;
            *s = Snap {
                version: version.clone(),
                doc,
            };
            new
        };
        if new {
            self.changed.send_replace(version);
        }
        Ok(())
    }

    /// Rebuilds when the store changes, when GitHub is due, or when an action asks.
    fn builder(self: &Arc<Self>) {
        if let Backend::Broker(sock) = &self.backend {
            let app = Arc::clone(self);
            let sock = sock.clone();
            std::thread::spawn(move || loop {
                let version = app
                    .snap
                    .read()
                    .map(|s| s.version.clone())
                    .unwrap_or_default();
                if let Err(e) = broker::watch(&sock, &version, || app.rebuild(false)) {
                    eprintln!("podio serve: the broker's watch ended: {e}");
                }
                std::thread::sleep(Duration::from_secs(1));
                app.rebuild(false);
            });
        }
        let app = Arc::clone(self);
        std::thread::spawn(move || {
            let mut seen = None;
            let mut last = 0;
            loop {
                let (marker, every) = match app.backend {
                    Backend::Store(_) => store_marker(&app.ctx),
                    Backend::Broker(_) => (None, 60),
                };
                let now = clock::now_secs();
                if marker != seen || now - last >= every {
                    if let Err(e) = app.build_once() {
                        eprintln!("podio serve: can't build the page: {e}");
                    }
                    seen = marker;
                    last = now;
                }
                let (m, cv) = &app.kick;
                let Ok(guard) = m.lock() else { return };
                let (mut guard, _) = cv
                    .wait_timeout_while(guard, Duration::from_secs(1), |k| !*k)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if *guard {
                    *guard = false;
                    seen = None;
                }
            }
        });
    }
}

/// The store's version and last event, and how often GitHub is due, for the builder's loop.
pub(crate) fn store_marker(ctx: &Ctx) -> (Option<(i64, i64)>, i64) {
    let Ok(s) = ctx.open_read_only() else {
        return (None, 60);
    };
    let marker = s
        .version()
        .ok()
        .and_then(|v| Some((v, s.last_event_id().ok()?)));
    let every = s
        .read()
        .ok()
        .map_or(60, |st| secs(&st, "page.github_every", 60));
    (marker, every)
}

/// The cards document from the store, GitHub read at most once per `page.github_every`.
pub(crate) fn build(ctx: &Ctx, cache: &Mutex<LiveCache>) -> Result<Value, String> {
    let store = ctx.open_read_only()?;
    let now = clock::now_secs();
    let mut cache = cache.lock().map_err(|_| "page cache poisoned")?;
    let st = store.read().map_err(|e| e.to_string())?;
    *cache = std::mem::take(&mut *cache).every(secs(&st, "page.github_every", 60));
    page::build(&store, now, Github::Cached(&mut cache)).map_err(|e| e.to_string())
}

/// Runs one page action against the store, as the page or the broker.
pub(crate) fn dispatch(
    agent: &Agent,
    kind: &str,
    login: &str,
    body: &Value,
    su: Option<&auth::StepUp>,
    env: Option<&Value>,
) -> (u16, Value) {
    match (kind, su) {
        ("answer", _) => actions::answer(agent, login, body, su, env),
        ("todo", _) => actions::todo(agent, login, body, env),
        ("accept", Some(su)) => actions::accept(agent, login, body, su, env),
        ("approve", Some(su)) => actions::approve(agent, login, body, su, env),
        _ => (404, json!({"error": "not found"})),
    }
}

pub(crate) fn version_of(doc: &Value) -> String {
    let mut d = doc.clone();
    if let Some(o) = d.as_object_mut() {
        o.remove("at");
    }
    Sha256::digest(d.to_string().as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A duration key's effective value in seconds, from the scope's config.
pub(crate) fn secs(st: &State, name: &str, fallback: i64) -> i64 {
    let v = settings::resolve(name, None, &st.meta)
        .ok()
        .filter(|r| !r.invalid)
        .map_or_else(|| settings::default_value(name), |r| r.value);
    match settings::duration(&v, false) {
        Some(Span::Secs(n)) => i64::try_from(n).unwrap_or(fallback),
        _ => fallback,
    }
}

fn parse_origin(s: &str) -> Result<auth::Site, String> {
    let url = webauthn_rs::prelude::Url::parse(s).map_err(|e| format!("--origin {s}: {e}"))?;
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| format!("--origin {s}: no host"))?
        .to_ascii_lowercase();
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1");
    if url.scheme() != "https" && !(local && url.scheme() == "http") {
        return Err(format!(
            "--origin {s}: https only (http only for localhost)"
        ));
    }
    if url.path() != "/" || url.query().is_some() || !url.username().is_empty() {
        return Err(format!(
            "--origin {s}: an origin, scheme://host[:port], no path"
        ));
    }
    Ok(auth::Site {
        rp_id: host,
        origin: url,
    })
}

pub(crate) fn run(args: Args, ctx: &Ctx) -> ExitCode {
    match serve(args, ctx) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("podio: {e}");
            ExitCode::from(1)
        }
    }
}

fn serve(args: Args, ctx: &Ctx) -> Result<(), String> {
    let mut ctx = ctx.clone();
    if let Some(s) = args.scope {
        ctx.scope = Some(s);
    }
    let scope = ctx.scope()?.to_string();
    let backend = if let Some(sock) = args.broker {
        Backend::Broker(sock)
    } else {
        ctx.open_read_only()?;
        Backend::Store(Agent::new(ctx.clone()))
    };
    let origins = args
        .origin
        .iter()
        .map(|o| parse_origin(o))
        .collect::<Result<Vec<_>, _>>()?;
    let files = auth::Files::at(envelope::state_dir(args.state_dir.as_deref())?);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("can't start the server runtime: {e}"))?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port))
            .await
            .map_err(|e| format!("can't listen on 127.0.0.1:{}: {e}", args.port))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (changed, _) = tokio::sync::watch::channel(String::new());
        let app = Arc::new(App {
            ctx,
            scope: scope.clone(),
            port,
            origins,
            auth: auth::Auth::new(files),
            snap: RwLock::new(Snap {
                version: String::new(),
                doc: json!({"cards": [], "merged": [], "domain_items": [], "status": "starting"}),
            }),
            changed,
            backend,
            sent: RwLock::new(Settings::default()),
            cache: Mutex::new(LiveCache::new(60)),
            kick: (Mutex::new(false), Condvar::new()),
        });
        let first = Arc::clone(&app);
        tokio::task::spawn_blocking(move || first.build_once())
            .await
            .map_err(|e| e.to_string())??;
        app.builder();
        println!(
            "{}",
            json!({"listening": format!("127.0.0.1:{port}"), "scope": scope})
        );
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        axum::serve(listener, http::router(app))
            .await
            .map_err(|e| format!("server stopped: {e}"))
    })
}

/// Every scope under the state root that has a store, for machine-wide announcements.
fn scopes(ctx: &Ctx) -> Vec<String> {
    let own = ctx.scope.clone().into_iter().collect::<Vec<_>>();
    let Ok(path) = ctx.store_path() else {
        return own;
    };
    let (Some(dir), Some(file)) = (path.parent().and_then(|p| p.parent()), path.file_name()) else {
        return own;
    };
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join(file).is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    out.sort();
    out
}

/// Logs a passkey change in every scope on this machine, so a change nobody expected shows on
/// every page and in every "what changed".
pub(crate) fn announce(ctx: &Ctx, kind: &str, key: &str, payload: &Value, line: &str) {
    for scope in scopes(ctx) {
        let mut c = ctx.clone();
        c.scope = Some(scope.clone());
        let actor = podio_state::Actor::Kit("page".into());
        let res = c.open().and_then(|mut store| {
            store
                .append_event(&actor, kind, Some(key), payload)
                .and_then(|_| {
                    store.edit(&actor, |st| {
                        crate::records::common::log_change(st, line);
                        Ok(())
                    })
                })
                .map_err(|e| e.to_string())
        });
        if let Err(e) = res {
            eprintln!("podio: can't log the passkey change in {scope}: {e}");
        }
    }
}

pub(crate) fn announce_passkey(
    ctx: &Ctx,
    cred: &auth::Cred,
    login: Option<&str>,
    kind: &str,
    env: Option<&Value>,
) {
    let what = if kind.ends_with("added") {
        "added"
    } else {
        "removed"
    };
    let by = login.map(|l| format!(", by {l}")).unwrap_or_default();
    let line = format!(
        "Passkey {what} for this machine's status pages: {} ({}{by}).",
        cred.label,
        auth::short(&cred.id)
    );
    let mut payload = json!({"label": cred.label, "at": clock::iso(clock::now_secs()), "login": login, "rp_id": cred.rp_id});
    if let Some(env) = env {
        payload["page_envelope"] = env.clone();
    }
    announce(ctx, kind, &auth::short(&cred.id), &payload, &line);
}

/// `podio page passkeys`: list this machine's page passkeys, remove one, or make the one-time
/// code the first enrollment needs.
pub(crate) fn passkeys(
    ctx: &Ctx,
    remove: Option<&str>,
    as_json: bool,
    enroll_code: bool,
) -> Result<(), String> {
    let files = auth::Files::from_env().map_err(|e| e.0)?;
    if enroll_code {
        let actor = ctx.actor()?;
        if !matches!(
            actor,
            podio_state::Actor::Central | podio_state::Actor::User(_)
        ) {
            return Err(format!(
                "{actor} may not make an enrollment code; the person or central does"
            ));
        }
        let now = clock::now_secs();
        let code = files.new_enroll_code(now).map_err(|e| e.0)?;
        announce(
            ctx,
            "page.enroll_code",
            "first",
            &json!({"by": actor.to_string(), "at": clock::iso(now)}),
            &format!("A one-time code to enroll the first page passkey was made by {actor}."),
        );
        println!("{}", json!({"code": code, "expires_in": "15m", "tries": 5}));
        return Ok(());
    }
    if let Some(id) = remove {
        let gone = files.remove(id, false).map_err(|e| e.0)?;
        files.refresh_public();
        announce_passkey(ctx, &gone, None, "page.passkey_removed", None);
        println!(
            "{}",
            json!({"removed": auth::short(&gone.id), "label": gone.label})
        );
        return Ok(());
    }
    let keys = files.public_list().map_err(|e| e.0)?;
    if as_json {
        println!("{}", Value::Array(keys));
    } else if keys.is_empty() {
        println!("no passkeys");
    } else {
        for k in keys {
            println!(
                "{}  {}  {}  {}",
                k["id"].as_str().unwrap_or_default(),
                k["created"].as_str().unwrap_or_default(),
                k["login"].as_str().unwrap_or_default(),
                k["label"].as_str().unwrap_or_default()
            );
        }
    }
    Ok(())
}
