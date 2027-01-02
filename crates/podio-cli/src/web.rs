//! `podio serve`: the status page server (MILE-4): renders `page cards`, signs the person in with
//! a passkey, and takes the page's actions.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::time::Duration;

use podio_state::State;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

use crate::records::page::{self, Github, LiveCache};
use crate::records::{clock, github};
use crate::scope::Ctx;
use crate::settings::{self, Span};

mod accept;
mod actions;
mod allow;
mod apply_judge;
mod approvals;
mod attention;
pub(crate) mod auth;
pub(crate) mod broker;
mod covers;
pub(crate) mod envelope;
mod fell;
mod gates;
mod github_app;
mod http;
mod inbox;
pub(crate) mod isolated;
mod kit;
mod merge;
pub(crate) mod merge_gh;
mod merge_html;
mod notify;
mod queue;
mod render;
mod security;
mod status;
mod tabs;

#[derive(clap::Args, Debug)]
pub(crate) struct Args {
    /// The scope to serve; else `--scope` or `PODIO_SCOPE`.
    scope: Option<String>,
    /// Port on 127.0.0.1; 0 picks a free one. The first stdout line names the address.
    #[arg(long)]
    port: u16,
    /// The page's public origin, `https://<host>[:<port>]`; repeat for more. Required: only these
    /// hosts (and 127.0.0.1) are answered.
    #[arg(long, value_name = "URL", required = true)]
    origin: Vec<String>,
    /// Another scope to serve as a tab beside the first; repeat for more. Each tab answers at
    /// `/s/<scope>` and acts only in its own store.
    #[arg(long = "tab", value_name = "SCOPE")]
    tabs: Vec<String>,
    /// Serve as the isolated page `/etc/podio-page/page.json` records: refuse to start unless
    /// nothing it trusts can be changed by anyone but root or its own user, then run tools only
    /// from root-owned directories and work only in its own clones (spec/page.md).
    #[arg(long)]
    isolated: bool,
    /// Reach every scope through its page broker, `<DIR>/<scope>/page.sock`, never opening a
    /// store (spec/page.md, The broker).
    #[arg(long, value_name = "DIR")]
    broker: Option<PathBuf>,
}

/// One built page: its cards document and a version that changes with its content.
#[derive(Debug, Clone)]
pub(crate) struct Snap {
    pub version: String,
    pub doc: Value,
    /// The derived status document, built from the store alone.
    pub status: Value,
    /// `headline` from the scope's config, when set: it replaces the page's own count.
    pub headline: Option<String>,
}

#[derive(Debug)]
pub(crate) struct App {
    pub ctx: Ctx,
    pub scope: String,
    pub port: u16,
    pub origins: Vec<auth::Site>,
    pub auth: auth::Auth,
    /// The key the page signs each accepted action with (spec/page.md, Signed page actions).
    pub page_key: Arc<envelope::PageKey>,
    /// Where this page publishes its public keys.
    pub public_dir: PathBuf,
    pub snap: RwLock<Snap>,
    pub changed: tokio::sync::watch::Sender<String>,
    cache: Mutex<LiveCache>,
    kick: (Mutex<bool>, Condvar),
    busy: Mutex<HashSet<String>>,
    apply_checks: Mutex<HashMap<String, CardCheck>>,
    accept_checks: Mutex<HashMap<String, CardCheck>>,
    budget: Mutex<Option<(i64, Option<f64>)>>,
    tries: Mutex<HashMap<String, LastTry>>,
    /// Every tab of a page that serves several scopes, this one included; unset for one scope.
    tabs: OnceLock<Vec<Weak<App>>>,
}

/// A failed Accept or Apply click, shown on its card while the head and config it ran against
/// stay the same.
#[derive(Debug)]
struct LastTry {
    head: String,
    config: String,
    error: String,
}

impl LastTry {
    /// A failure to keep; none without a config, since it could never be matched to one.
    fn new(head: &str, config: Option<String>, error: &str) -> Option<Self> {
        Some(LastTry {
            head: head.to_string(),
            config: config?,
            error: clip_tail(error, 500).to_string(),
        })
    }

    /// The error, when the card now shows this head and config.
    fn at(&self, head: Option<&str>, config: Option<&str>) -> Option<&str> {
        (head == Some(self.head.as_str()) && config == Some(self.config.as_str()))
            .then_some(self.error.as_str())
    }
}

/// An Apply or Accept card's last check, kept for `page.github_every` while what it checked (its
/// patch, or its `accept` object) has the same sha256.
#[derive(Debug)]
struct CardCheck {
    sha256: String,
    at: i64,
    check: Value,
}

/// A todo's cached check from `checks`, else a fresh one from `run`, which is then cached.
fn checked(
    checks: &Mutex<HashMap<String, CardCheck>>,
    id: &str,
    sha256: String,
    now: i64,
    every: i64,
    paused: bool,
    run: impl FnOnce() -> Value,
) -> Value {
    let cached = checks.lock().ok().and_then(|m| {
        m.get(id)
            .filter(|k| k.sha256 == sha256 && (paused || now - k.at < every))
            .map(|k| k.check.clone())
    });
    if paused && cached.is_none() {
        return json!({"ok": false, "head": null,
                      "blocked": ["GitHub reads are paused: the rate limit is under build.github_reserve_percent"]});
    }
    cached.unwrap_or_else(|| {
        let check = run();
        if let Ok(mut m) = checks.lock() {
            m.insert(
                id.to_string(),
                CardCheck {
                    sha256,
                    at: now,
                    check: check.clone(),
                },
            );
        }
        check
    })
}

/// A subject an action is running on; dropping it frees the subject.
pub(crate) struct Busy<'a> {
    app: &'a App,
    key: String,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        if let Ok(mut b) = self.app.busy.lock() {
            b.remove(&self.key);
        }
    }
}

impl App {
    /// Claims `key` for one action at a time; None while another holds it.
    pub(crate) fn claim(&self, key: &str) -> Option<Busy<'_>> {
        let mut b = self.busy.lock().ok()?;
        b.insert(key.to_string()).then(|| Busy {
            app: self,
            key: key.to_string(),
        })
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

    /// Records how a todo's last `kind` (`accept` or `apply`) click ended: a failure is kept, with
    /// the head and config it ran against, until a click succeeds or either changes.
    pub(crate) fn note_try(
        &self,
        kind: &str,
        id: &str,
        head: &str,
        config: Option<String>,
        error: Option<&str>,
    ) {
        let Ok(mut m) = self.tries.lock() else {
            return;
        };
        let key = format!("{kind}:{id}");
        match error.and_then(|e| LastTry::new(head, config, e)) {
            Some(l) => {
                m.insert(key, l);
            }
            None => {
                m.remove(&key);
            }
        }
    }

    /// The error of a todo's last failed `kind` click, when it ran at this head and config.
    fn last_try(
        &self,
        kind: &str,
        id: &str,
        head: Option<&str>,
        config: Option<&str>,
    ) -> Option<String> {
        let m = self.tries.lock().ok()?;
        m.get(&format!("{kind}:{id}"))?
            .at(head, config)
            .map(str::to_string)
    }

    /// Drops a todo's Apply check, so the next build checks its patch again.
    pub(crate) fn forget_apply_check(&self, id: &str) {
        if let Ok(mut m) = self.apply_checks.lock() {
            m.remove(id);
        }
    }

    /// Adds `apply_check` to each card with an Apply button: whether its patch applies, and at
    /// which head, checked at most once per `every` seconds per patch.
    fn add_apply_checks(&self, doc: &mut Value, now: i64, every: i64, paused: bool) {
        let Some(cards) = doc.get_mut("cards").and_then(Value::as_array_mut) else {
            return;
        };
        let mut live = HashSet::new();
        for c in cards.iter_mut() {
            let offers = c["actions"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == "apply"));
            let (Some(id), Some(ap)) = (
                c["subject"].as_str().and_then(|s| s.strip_prefix("todo:")),
                c.get("apply").filter(|a| a.is_object()),
            ) else {
                continue;
            };
            if !offers {
                continue;
            }
            let id = id.to_string();
            let sha256 = ap["sha256"].as_str().unwrap_or_default().to_string();
            let mut check = checked(&self.apply_checks, &id, sha256, now, every, paused, || {
                crate::records::card::apply_check(ap)
            });
            if let Some(e) =
                self.last_try("apply", &id, check["head"].as_str(), ap["sha256"].as_str())
            {
                check["error"] = json!(e);
            }
            c["id"] = json!(id_at_tip(c, check["head"].as_str()));
            c["apply_check"] = check;
            live.insert(id);
        }
        if let Ok(mut m) = self.apply_checks.lock() {
            m.retain(|k, _| live.contains(k));
        }
        if let Ok(mut m) = self.tries.lock() {
            m.retain(|k, _| k.strip_prefix("apply:").is_none_or(|i| live.contains(i)));
        }
    }

    /// Drops a todo's Accept check, so the next build reads its branch again, and returns the
    /// config it was checked against.
    pub(crate) fn forget_accept_check(&self, id: &str) -> Option<String> {
        self.accept_checks.lock().ok().and_then(|mut m| {
            m.remove(id)
                .and_then(|k| k.check["config"].as_str().map(str::to_string))
        })
    }

    /// Adds `accept_check` to each card with an Accept button: whether it can run, and on which
    /// branch tip, checked at most once per `every` seconds per `accept` object.
    fn add_accept_checks(&self, doc: &mut Value, now: i64, every: i64, paused: bool) {
        let Some(cards) = doc.get_mut("cards").and_then(Value::as_array_mut) else {
            return;
        };
        let mut live = HashSet::new();
        for c in cards.iter_mut() {
            let offers = c["actions"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == "accept"));
            let (Some(id), Some(acc)) = (
                c["subject"].as_str().and_then(|s| s.strip_prefix("todo:")),
                c.get("accept").filter(|a| a.is_object()),
            ) else {
                continue;
            };
            if !offers {
                continue;
            }
            let id = id.to_string();
            let sha256 = hex(&Sha256::digest(acc.to_string().as_bytes()));
            let mut check = checked(&self.accept_checks, &id, sha256, now, every, paused, || {
                accept::accept_check(acc)
            });
            if let Some(last) = self.last_try(
                "accept",
                &id,
                check["head"].as_str(),
                check["config"].as_str(),
            ) {
                check = accept::with_last_error(check, &last);
            }
            c["id"] = json!(id_at_tip(c, check["head"].as_str()));
            c["accept_check"] = check;
            live.insert(id);
        }
        if let Ok(mut m) = self.accept_checks.lock() {
            m.retain(|k, _| live.contains(k));
        }
        if let Ok(mut m) = self.tries.lock() {
            m.retain(|k, _| k.strip_prefix("accept:").is_none_or(|i| live.contains(i)));
        }
    }

    /// Whether the read token's rate limit is under `build.github_reserve_percent`, read at most
    /// once a minute; an unreadable limit doesn't pause reads.
    fn budget_low(&self, st: &State, now: i64) -> bool {
        if github::reads_limited().is_some() {
            return true;
        }
        let reserve = settings::resolve("build.github_reserve_percent", None, &st.meta)
            .ok()
            .and_then(|r| r.value.as_u64())
            .unwrap_or(5);
        let Ok(mut b) = self.budget.lock() else {
            return false;
        };
        let ratio = match *b {
            Some((at, ratio)) if (0..60).contains(&(now - at)) => ratio,
            _ => {
                let (ok, out, _) = github::gh_read(&["api", "rate_limit"]);
                let ratio = if ok { github::budget_ratio(&out) } else { None };
                *b = Some((now, ratio));
                ratio
            }
        };
        ratio.is_some_and(|r| r * 100.0 < reserve as f64)
    }

    /// Builds the page and returns `page.github_every`, read from the same store snapshot.
    fn build_once(&self) -> Result<i64, String> {
        let store = self.ctx.open_read_only()?;
        let now = clock::now_secs();
        let (mut doc, made, status, headline, every, paused) = {
            let mut cache = self.cache.lock().map_err(|_| "page cache poisoned")?;
            let st = store.read().map_err(|e| e.to_string())?;
            let every = secs(&st.meta, "page.github_every", 60);
            crate::records::ratelimit::set_write_gap(
                u64::try_from(secs(&st.meta, "page.github_write_gap", 1)).unwrap_or(1),
            );
            let paused = self.budget_low(&st, now);
            *cache = std::mem::take(&mut *cache).every(every);
            let mode = if paused {
                Github::Paused
            } else {
                Github::Cached(&mut cache)
            };
            let mut doc = page::build_from(&store, &st, now, mode).map_err(|e| e.to_string())?;
            let made = doc["cards"].clone();
            approvals::add_costs(&st, &mut doc);
            doc["approvals"] = Value::Array(approvals::trail(&store));
            let mut status = crate::records::build::page_status(&st, &self.scope, now)
                .map_err(|e| e.to_string())?;
            let notified = store
                .events_tail(
                    &podio_state::EventFilter {
                        kind_like: Some("notify.emitted"),
                        ..Default::default()
                    },
                    Some(50),
                )
                .unwrap_or_else(|e| {
                    if let Some(ps) = status.get_mut("problems").and_then(Value::as_array_mut) {
                        ps.push(Value::String(format!(
                            "can't read the notification feed: {e}"
                        )));
                    }
                    Vec::new()
                });
            status["notified"] = Value::Array(
                notified
                    .into_iter()
                    .rev()
                    .map(|e| {
                        let mut v = crate::records::notify::emitted(&e.payload);
                        v["at"] = Value::String(e.ts);
                        v
                    })
                    .collect(),
            );
            let headline = st
                .meta
                .get("headline")
                .and_then(Value::as_str)
                .filter(|h| !h.is_empty())
                .map(str::to_string);
            (doc, made, status, headline, every, paused)
        };
        self.add_apply_checks(&mut doc, now, every, paused);
        self.add_accept_checks(&mut doc, now, every, paused);
        merge::add_checks(self, &mut doc, now, every, paused);
        allow::add(self, &mut doc);
        debug_assert_eq!(
            uncovered(&made, &doc["cards"]),
            Vec::<String>::new(),
            "fields no card id covers and ADDED doesn't name"
        );
        tabs::scope_cards(self, &mut doc);
        let version = version_of(&doc, &status, headline.as_deref());
        let new = {
            let mut s = self.snap.write().map_err(|_| "page snapshot poisoned")?;
            let new = s.version != version;
            *s = Snap {
                version: version.clone(),
                doc,
                status,
                headline,
            };
            new
        };
        if new {
            self.changed.send_replace(version);
        }
        Ok(every)
    }

    /// Rebuilds when the store changes, when GitHub is due, or when an action asks.
    fn builder(self: &Arc<Self>) {
        let app = Arc::clone(self);
        std::thread::spawn(move || {
            let mut seen = None;
            let mut last = 0;
            let mut every = 60;
            loop {
                let marker = app
                    .ctx
                    .open_read_only()
                    .ok()
                    .and_then(|s| Some((s.version().ok()?, s.last_event_id().ok()?)));
                let now = clock::now_secs();
                if marker != seen || now - last >= every {
                    match app.build_once() {
                        Ok(e) => every = e,
                        Err(e) => eprintln!("podio serve: can't build the page: {e}"),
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

/// Everything a card says that is added after its id is made (`page::Scan::card`), so no id covers
/// it, with why that is safe. Each field is named down to its last part (`*` for any key or item);
/// naming an object names none of its fields. Anything else a card says belongs in
/// `records/page.rs`, before the id: a debug build stops on a field that is on neither side.
const ADDED: &[(&str, &[&str])] = &[
    ("an Accept or Apply id gains the branch tip", &["id"]),
    (
        "spend so far, which grows while agents work",
        &[
            "cost.tasks",
            "cost.spend",
            "cost.rewards",
            "cost.rewards.*.*",
            "cost.tokens",
            "cost.tokens.*",
            "cost.messages",
        ],
    ),
    (
        "read at the tip in the id, and again before the push",
        &[
            "apply_check.ok",
            "apply_check.blocked",
            "apply_check.head",
            "apply_check.new_branch",
            "apply_check.error",
            "accept_check.ok",
            "accept_check.blocked",
            "accept_check.head",
            "accept_check.config",
            "accept_check.repo",
            "accept_check.status",
            "accept_check.title",
            "accept_check.summary",
            "accept_check.url",
            "accept_check.error",
        ],
    ),
    (
        "GitHub's word at the head in the id, read again before a merge; an override names what it saw",
        &[
            "merge_check.ok",
            "merge_check.at",
            "merge_check.blocked",
            "merge_check.verdict_note",
            "merge_check.waiting",
            "merge_check.failing",
            "merge_check.until_approval",
            "merge_check.needs_approval",
            "merge_check.unmet",
            "merge_check.past",
            "merge_check.checks_red",
            "merge_check.checks_running",
            "merge_check.changes_requested",
            "merge_check.changes_by",
            "merge_check.changes_held",
            "merge_check.stacked",
        ],
    ),
    (
        "what the head in the id changes",
        &[
            "merge_check.detail.additions",
            "merge_check.detail.deletions",
            "merge_check.detail.changed_files",
            "merge_check.detail.files",
            "merge_check.detail.files.*.path",
            "merge_check.detail.files.*.additions",
            "merge_check.detail.files.*.deletions",
        ],
    ),
    (
        "how this repo merges, which no tap decides",
        &[
            "merge_check.via.via",
            "merge_check.via.why",
            "merge_check.bypass.repo",
            "merge_check.bypass.login",
            "merge_check.bypass.reasons",
            "merge_check.bypass.level",
        ],
    ),
    (
        "gate states, read again before a merge or an approval",
        &["gates.*.*"],
    ),
    (
        "the rule Always allow saves, sent back whole and compared",
        &["allow.key", "allow.rule"],
    ),
    ("read again before a merge", &["waits_on"]),
];

/// The fields of `shown` that differ from `made`, the cards as their ids were made, and that
/// `ADDED` doesn't name.
pub(crate) fn uncovered(made: &Value, shown: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let cards = shown.as_array().into_iter().flatten().enumerate();
    for (i, card) in cards {
        differing(&mut Vec::new(), Some(&made[i]), card, &mut out);
    }
    out
}

fn differing(at: &mut Vec<String>, a: Option<&Value>, b: &Value, out: &mut Vec<String>) {
    if a == Some(b) {
        return;
    }
    let parts: Vec<(String, Option<&Value>, &Value)> = match b {
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| (k.clone(), a.and_then(|a| a.get(k)), v))
            .collect(),
        Value::Array(l) if l.iter().any(Value::is_object) => {
            l.iter().map(|v| ("*".to_string(), None, v)).collect()
        }
        _ => {
            let named = |p: &&str| {
                p.split('.').count() == at.len()
                    && p.split('.').zip(&*at).all(|(p, k)| p == "*" || p == k)
            };
            if !ADDED.iter().flat_map(|(_, ps)| *ps).any(named) {
                out.push(at.join("."));
            }
            return;
        }
    };
    for (k, a, v) in parts {
        at.push(k);
        differing(at, a, v, out);
        at.pop();
    }
}

/// An Accept or Apply card's id: the store's card id, which covers everything the card shows and
/// the click writes, then the branch tip it was checked on (`-` for none), so a click on a card
/// whose content or tip moved is refused.
pub(crate) fn id_at_tip(card: &Value, tip: Option<&str>) -> String {
    let id = card["id"].as_str().unwrap_or_default();
    format!("{id}:{}", tip.unwrap_or("-"))
}

/// The store's card id in one `id_at_tip` made; None when `shown` isn't one.
pub(crate) fn without_tip(shown: &str) -> Option<&str> {
    let (id, tip) = shown.rsplit_once(':')?;
    let commit = tip.len() == 40 && tip.bytes().all(|b| b.is_ascii_hexdigit());
    (commit || tip == "-").then_some(id)
}

/// The last `max` bytes of `s`, starting on a character boundary.
fn clip_tail(s: &str, max: usize) -> &str {
    let mut start = s.len().saturating_sub(max);
    while !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn version_of(doc: &Value, status: &Value, headline: Option<&str>) -> String {
    let mut d = doc.clone();
    if let Some(o) = d.as_object_mut() {
        // Times that move with the clock alone: the build's own, and the merged list's start when
        // it trails now by a window. Neither is a change the page should reload for.
        o.remove("at");
        o.remove("merged_since");
    }
    let mut stat = status.clone();
    if let Some(o) = stat.as_object_mut() {
        o.remove("updated");
    }
    Sha256::digest(json!([d, stat, headline]).to_string().as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A duration key's effective value in seconds, from the scope's config.
pub(crate) fn secs(meta: &serde_json::Map<String, Value>, name: &str, fallback: i64) -> i64 {
    let v = settings::resolve(name, None, meta)
        .ok()
        .filter(|r| !r.invalid)
        .map_or_else(|| settings::default_value(name), |r| r.value);
    match settings::duration(&v, false) {
        Some(Span::Secs(n)) => i64::try_from(n).unwrap_or(fallback),
        _ => fallback,
    }
}

pub(crate) fn parse_origin(s: &str) -> Result<auth::Site, String> {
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
    if args.isolated {
        let install = isolated::enter()?;
        // The isolated page opens no store: it reaches each through the broker the seal set up.
        match (&args.broker, &install.broker_dir) {
            (Some(b), Some(d)) if b == d => {}
            (_, None) => {
                return Err(
                    "won't serve isolated: the install records no broker_dir; run podio seal again"
                        .into(),
                )
            }
            (_, Some(d)) => {
                return Err(format!(
                    "won't serve isolated without its brokers: pass --broker {}",
                    d.display()
                ))
            }
        }
    }
    let mut ctx = ctx.clone();
    if let Some(s) = args.scope {
        ctx.scope = Some(s);
    }
    let scope = ctx.scope()?.to_string();
    let mut served = vec![scope.clone()];
    for t in &args.tabs {
        if !served.contains(t) {
            served.push(t.clone());
        }
    }
    let several = served.len() > 1;
    let files = auth::Files::from_env().map_err(|e| e.0)?;
    let page_key = Arc::new(envelope::PageKey::load_or_create(files.dir())?);
    // Only the isolated page writes the install's public folder; any other publishes its own.
    let public_dir = if args.isolated {
        envelope::public_dir(files.dir())
    } else {
        files.dir().join("public")
    };
    publish_keys(&files, Some(&page_key), &public_dir)?;
    if let Some(dir) = &args.broker {
        broker::enable(dir.clone(), Arc::clone(&page_key), public_dir.clone());
    }
    let mut ctxs = Vec::new();
    for s in &served {
        if several && !tabs::valid_name(s) {
            return Err(format!(
                "--tab {s}: a scope name of letters, digits, '.', '_' or '-'"
            ));
        }
        let mut c = ctx.clone();
        c.scope = Some(s.clone());
        c.open_read_only().map_err(|e| format!("{s}: {e}"))?;
        ctxs.push(c);
    }
    // The read token is process-wide, so a page of several scopes reads on the machine's setting.
    if !several {
        github::read_as_scope(&scope);
    }
    let origins = args
        .origin
        .iter()
        .map(|o| parse_origin(o))
        .collect::<Result<Vec<_>, _>>()?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("can't start the server runtime: {e}"))?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port))
            .await
            .map_err(|e| format!("can't listen on 127.0.0.1:{}: {e}", args.port))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let apps: Vec<Arc<App>> = ctxs
            .into_iter()
            .map(|c| {
                let s = c.scope.clone().unwrap_or_default();
                let files = if several {
                    files.clone().for_tab(&s)
                } else {
                    files.clone()
                };
                Arc::new(App::new(
                    c,
                    s,
                    port,
                    origins.clone(),
                    files,
                    Arc::clone(&page_key),
                    public_dir.clone(),
                ))
            })
            .collect();
        if several {
            for app in &apps {
                let _ = app.tabs.set(apps.iter().map(Arc::downgrade).collect());
            }
        }
        apps.iter().for_each(merge::watch_time);
        for app in &apps {
            let first = Arc::clone(app);
            tokio::task::spawn_blocking(move || first.build_once())
                .await
                .map_err(|e| e.to_string())??;
            app.builder();
            merge::watch(app);
            merge::watch_verdicts(app);
            apply_judge::watch(app);
            notify::watch(app);
            if !broker::enabled() {
                crate::messages::retry::watch(&app.ctx);
            }
        }
        let mut hello = json!({"listening": format!("127.0.0.1:{port}"), "scope": scope});
        if several {
            hello["tabs"] = json!(served);
        }
        println!("{hello}");
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        let router = if several {
            tabs::router(&apps)
        } else {
            http::router(Arc::clone(&apps[0]))
        };
        match isolated::install().and_then(|i| i.proxy_uid) {
            // Isolated: only the tailnet proxy's connections reach a handler.
            Some(uid) => axum::serve(
                isolated::ProxyOnly {
                    inner: listener,
                    uid,
                    refused: 0,
                },
                router,
            )
            .await
            .map_err(|e| format!("server stopped: {e}")),
            // Not isolated: an isolated page always has a proxy_uid, since `refusals` requires one.
            None => axum::serve(listener, router)
                .await
                .map_err(|e| format!("server stopped: {e}")),
        }
    })
}

impl App {
    fn new(
        ctx: Ctx,
        scope: String,
        port: u16,
        origins: Vec<auth::Site>,
        files: auth::Files,
        page_key: Arc<envelope::PageKey>,
        public_dir: PathBuf,
    ) -> App {
        let (changed, _) = tokio::sync::watch::channel(String::new());
        App {
            ctx,
            scope,
            port,
            origins,
            auth: auth::Auth::new(files),
            page_key,
            public_dir,
            snap: RwLock::new(Snap {
                version: String::new(),
                doc: json!({"cards": [], "merged": [], "domain_items": [], "status": "starting"}),
                status: Value::Null,
                headline: None,
            }),
            changed,
            cache: Mutex::new(LiveCache::new(60)),
            kick: (Mutex::new(false), Condvar::new()),
            busy: Mutex::new(HashSet::new()),
            apply_checks: Mutex::new(HashMap::new()),
            accept_checks: Mutex::new(HashMap::new()),
            budget: Mutex::new(None),
            tries: Mutex::new(HashMap::new()),
            tabs: OnceLock::new(),
        }
    }

    /// The live tabs of a page that serves several scopes, in their served order.
    pub(crate) fn tabs(&self) -> Option<Vec<Arc<App>>> {
        self.tabs
            .get()
            .map(|t| t.iter().filter_map(Weak::upgrade).collect())
    }
}

/// Writes the page's public key (with `key`) and every enrolled passkey's to the public folder.
pub(crate) fn publish_keys(
    files: &auth::Files,
    key: Option<&envelope::PageKey>,
    dir: &Path,
) -> Result<(), String> {
    let passkeys = files.public_passkeys().map_err(|e| e.0)?;
    envelope::publish(dir, key, &passkeys)
}

/// How long after its core's `at` an action may be recorded: as long as the broker lets an action
/// go on writing, since the page records it once the action is done.
const RECORD_SLACK: i64 = broker::MAX_ACTION;

/// `podio page verify`: each `page.action` event checked against the public folder's keys.
pub(crate) fn verify(ctx: &Ctx, since: Option<&str>, public: Option<&Path>) -> Result<(), String> {
    let since = since
        .map(|t| clock::parse(t).ok_or_else(|| format!("--since {t}: not an RFC 3339 time")))
        .transpose()?;
    let dir = match public {
        Some(d) => d.to_path_buf(),
        None => envelope::public_dir(auth::Files::from_env().map_err(|e| e.0)?.dir()),
    };
    let public = envelope::read_public(&dir);
    let scope = ctx.scope()?.to_string();
    let store = ctx.open_read_only()?;
    let events = store
        .events(Some(envelope::EVENT), 0)
        .map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    let (mut checked, mut failed) = (0, 0);
    for e in events {
        let p = &e.payload;
        // Every nonce counts towards repeats, even before --since.
        let fresh = p["nonce"]
            .as_str()
            .is_some_and(|n| seen.insert(n.to_string()));
        if since.is_some_and(|s| clock::parse(&e.ts).is_some_and(|t| t < s)) {
            continue;
        }
        checked += 1;
        let page = envelope::check_page(p, &public);
        let assertion = envelope::check_assertion(p, &public);
        let mut problems = Vec::new();
        // The event's actor must be the login the page signed for.
        let by = e.actor.strip_prefix("user/");
        if by.is_none() || by != p["login"].as_str() {
            problems.push(format!("recorded by {}", e.actor));
        }
        if p["scope"].as_str() != Some(scope.as_str()) {
            problems.push("signed for another scope".to_string());
        }
        if !fresh {
            problems.push("a repeat of an earlier action".to_string());
        }
        let at = p["at"].as_str().and_then(clock::parse);
        let ts = clock::parse(&e.ts);
        if !matches!((at, ts), (Some(a), Some(t)) if t >= a - 5 && t <= a + RECORD_SLACK) {
            problems.push("recorded at another time than signed".to_string());
        }
        if page != "ok" || assertion == "bad" || !problems.is_empty() {
            failed += 1;
        }
        let mut line = json!({"id": e.id, "at": p["at"], "kind": p["kind"],
            "login": p["login"], "page": page, "assertion": assertion});
        if !problems.is_empty() {
            line["problems"] = json!(problems);
        }
        println!("{line}");
    }
    if failed > 0 {
        return Err(format!("{failed} of {checked} page action(s) don't verify"));
    }
    Ok(())
}

/// Every scope under the state root that has a store, for machine-wide announcements; for a page
/// served through the broker, every scope it has a broker for.
fn scopes(ctx: &Ctx) -> Vec<String> {
    let own = ctx.scope.clone().into_iter().collect::<Vec<_>>();
    if let Some(reach) = broker::scopes() {
        return reach;
    }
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
fn announce(ctx: &Ctx, kind: &str, key: &str, payload: &Value, line: &str) {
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

pub(crate) fn announce_passkey(ctx: &Ctx, cred: &auth::Cred, login: Option<&str>, kind: &str) {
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
    let payload = json!({"label": cred.label, "at": clock::iso(clock::now_secs()), "login": login, "rp_id": cred.rp_id});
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
        let actor = ctx.actor()?;
        if !matches!(
            actor,
            podio_state::Actor::Central | podio_state::Actor::User(_)
        ) {
            return Err(format!(
                "{actor} may not remove a passkey; the person or central does"
            ));
        }
        let gone = files.remove(id, None).map_err(|e| e.0)?;
        github_app::passkey_removed(&files, &auth::short(&gone.id));
        announce_passkey(ctx, &gone, Some(&actor.to_string()), "page.passkey_removed");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_moves_with_what_the_page_shows_not_with_the_clock() {
        let status = json!({"updated": "x"});
        let at = |t: &str| json!({"at": t, "merged_since": t, "cards": [{"id": "a"}]});
        assert_eq!(
            version_of(&at("2026-12-17T13:00:02+00:00"), &status, None),
            version_of(&at("2026-12-17T13:00:03+00:00"), &status, None)
        );
        let other = json!({"at": "x", "merged_since": "x", "cards": [{"id": "b"}]});
        assert_ne!(
            version_of(&at("x"), &status, None),
            version_of(&other, &status, None)
        );
    }

    #[test]
    fn a_field_added_after_the_id_is_named_or_found() {
        let made = json!([{"id": "a", "title": "T"}]);
        let named = json!([{"id": "a:-", "title": "T", "merge_check": {"ok": true},
            "gates": {"bot": {"state": "pending"}}}]);
        assert!(uncovered(&made, &named).is_empty());
        let inside = json!([{"id": "a", "title": "T", "merge_check": {"ok": true, "advice": "go",
            "detail": {"files": [{"path": "p", "mode": "x"}]}}, "cost": 1}]);
        assert_eq!(
            uncovered(&made, &inside),
            [
                "merge_check.advice",
                "merge_check.detail.files.*.mode",
                "cost"
            ]
        );
        let other = json!([{"id": "a", "title": "U", "advice": "merge"}]);
        assert_eq!(uncovered(&made, &other), ["title", "advice"]);
    }

    #[test]
    fn a_last_try_shows_only_at_its_head_and_config() {
        let l = LastTry::new("h1", Some("c1".into()), "push failed").unwrap();
        assert_eq!(l.at(Some("h1"), Some("c1")), Some("push failed"));
        assert_eq!(l.at(Some("h2"), Some("c1")), None);
        assert_eq!(l.at(Some("h1"), Some("c2")), None);
        assert_eq!(l.at(Some("h1"), None), None);
        assert!(
            LastTry::new("h1", None, "push failed").is_none(),
            "no config means no match"
        );
    }

    #[test]
    fn a_last_try_keeps_the_last_500_bytes_on_a_char_boundary() {
        let long = format!("{}é{}", "x".repeat(600), "y".repeat(499));
        let l = LastTry::new("h", Some("c".into()), &long).unwrap();
        assert_eq!(l.error, "y".repeat(499));
        let l = LastTry::new("h", Some("c".into()), &"z".repeat(900)).unwrap();
        assert_eq!(l.error.len(), 500);
    }
}
