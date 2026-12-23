//! Sign in with GitHub (spec/page.md): the person's own GitHub App, registered through its
//! manifest, and a short-lived user token the page can open only with a fresh passkey check.
//!
//! The App's client secret and the tokens rest in `github.json` under a data key, and the data key
//! rests wrapped by what the passkey's PRF extension returns, so the file alone opens nothing.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine as _;
use openssl::symm::{decrypt_aead, encrypt_aead, Cipher};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use super::actions::Outcome;
use super::auth::{b64u, random, AuthError, Files, Result, Site, StepUp};
use super::App;
use crate::records::clock;

const FILE: &str = "github.json";
const HOMEPAGE: &str = "https://github.com/urzuahq/podio";
pub(super) const CALLBACK: &str = "/github/callback";
/// GitHub gives an hour between registering an App and trading its code.
const FLOW_TTL: Duration = Duration::from_secs(3600);
const MAX_FLOWS: usize = 32;
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// A token this close to its end is refreshed first, so it outlives the action.
const SPARE_SECS: i64 = 300;
const TAG: usize = 16;
const UNREACHED: &str = "can't reach GitHub";
/// Lets another of the login's passkeys open the sign-in, with the ticket `UNLOCK` gave.
const SHARE: &str = "/github/share";
const UNLOCK: &str = "/github/unlock";
/// How long a passkey's confirmation waits for the passkey it lets in.
const TICKET_TTL: Duration = Duration::from_secs(120);
/// GitHub's limit on an App's callback URLs.
const MAX_CALLBACKS: usize = 10;

/// The actions that write to GitHub as the signed-in person.
const AS_PERSON: [&str; 5] = [
    "/approve",
    "/merge",
    "/approve-merge",
    "/merge-batch",
    "/approve-batch",
];

fn fail<T>(m: impl Into<String>) -> Result<T> {
    Err(AuthError(m.into()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Sealed {
    n: String,
    c: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    client_id: String,
    slug: String,
    created: String,
    salt: String,
    /// The data key, wrapped once for each passkey that opens it, by the passkey's short id.
    keys: BTreeMap<String, Sealed>,
    secret: Sealed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<Sealed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    github_login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_expires: Option<i64>,
}

/// One App and sign-in for each login of the page.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Doc {
    #[serde(default)]
    logins: BTreeMap<String, Entry>,
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    access: String,
    expires: i64,
    refresh: String,
}

/// The data key and what a passkey's PRF wraps it with never leave memory, and are wiped there.
pub(super) type Key = Zeroizing<[u8; 32]>;

fn key_of(bytes: Vec<u8>) -> Option<Key> {
    let bytes = Zeroizing::new(bytes);
    <[u8; 32]>::try_from(bytes.as_slice())
        .ok()
        .map(Zeroizing::new)
}

fn seal(key: &Key, about: &str, plain: &[u8]) -> Result<Sealed> {
    let nonce = random(12)?;
    let mut tag = [0u8; TAG];
    let mut c = encrypt_aead(
        Cipher::aes_256_gcm(),
        key.as_slice(),
        Some(&nonce),
        about.as_bytes(),
        plain,
        &mut tag,
    )
    .map_err(|e| AuthError(format!("can't seal {about}: {e}")))?;
    c.extend_from_slice(&tag);
    Ok(Sealed {
        n: b64u(&nonce),
        c: b64u(&c),
    })
}

fn open(key: &Key, about: &str, s: &Sealed) -> Result<Vec<u8>> {
    let bad = || AuthError("this passkey doesn't open the saved GitHub sign-in".into());
    let nonce = B64.decode(&s.n).map_err(|_| bad())?;
    let c = B64.decode(&s.c).map_err(|_| bad())?;
    if nonce.len() != 12 || c.len() < TAG {
        return Err(bad());
    }
    let (c, tag) = c.split_at(c.len() - TAG);
    decrypt_aead(
        Cipher::aes_256_gcm(),
        key.as_slice(),
        Some(&nonce),
        about.as_bytes(),
        c,
        tag,
    )
    .map_err(|_| bad())
}

fn about(login: &str, client_id: &str, what: &str) -> String {
    format!("podio github v1|{login}|{client_id}|{what}")
}

fn wrap_key(prf: &Key, salt: &str) -> Key {
    let mut h = Sha256::new();
    h.update(b"podio github wrap v1\0");
    h.update(salt.as_bytes());
    h.update([0]);
    h.update(prf.as_slice());
    Zeroizing::new(h.finalize().into())
}

/// What the page asks the passkey's PRF extension to evaluate. Public: the output is what's secret,
/// and each passkey gives its own.
pub(super) fn prf_input() -> String {
    b64u(&Sha256::digest(b"podio github prf v1"))
}

/// The PRF output sent with a step-up, taken out of it so nothing downstream can log it.
pub(super) fn take_prf(stepup: Option<&mut Value>) -> Option<Key> {
    let v = stepup?.as_object_mut()?.remove("prf")?;
    key_of(B64.decode(v.as_str()?).ok()?)
}

impl Entry {
    fn data_key(&self, login: &str, passkey: &str, prf: &Key) -> Result<Key> {
        let Some(wrapped) = self.keys.get(passkey) else {
            return fail("another passkey holds the GitHub sign-in: use that one, or sign out of GitHub and set it up again");
        };
        let what = about(login, &self.client_id, "key");
        key_of(open(&wrap_key(prf, &self.salt), &what, wrapped)?)
            .ok_or_else(|| AuthError("the saved GitHub key has the wrong length".into()))
    }

    fn secret(&self, login: &str, key: &Key) -> Result<String> {
        let plain = open(key, &about(login, &self.client_id, "secret"), &self.secret)?;
        String::from_utf8(plain).map_err(|_| AuthError("the saved GitHub secret isn't text".into()))
    }

    fn tokens(&self, login: &str, key: &Key) -> Result<Tokens> {
        let Some(t) = &self.token else {
            return fail("not signed in to GitHub");
        };
        let plain = open(key, &about(login, &self.client_id, "token"), t)?;
        serde_json::from_slice(&plain)
            .map_err(|_| AuthError("the saved GitHub token is not valid".into()))
    }

    fn keep(&mut self, login: &str, key: &Key, t: &Tokens, refresh_expires: i64) -> Result<()> {
        let plain = serde_json::to_vec(t).map_err(|e| AuthError(e.to_string()))?;
        self.token = Some(seal(key, &about(login, &self.client_id, "token"), &plain)?);
        self.refresh_expires = Some(refresh_expires);
        Ok(())
    }
}

/// What the passkey gave before a trip to GitHub, so coming back needs no second check.
#[derive(Clone)]
enum Held {
    /// Its PRF output, which locks the secret of an App that doesn't exist yet.
    Prf(String, Key),
    /// The data key of the sign-in it opened.
    Data(Key),
}

/// The data keys a passkey unlocked, by session (`page.stepup_ttl`), in this process's memory only.
/// A key counts only while the session's own step-up window is open and the sign-in it opens is
/// still there, so signing out, removing the sign-in or its passkey, or a restart ends it.
#[derive(Default)]
pub(crate) struct Unlocked(Mutex<HashMap<String, Open>>);

struct Open {
    login: String,
    passkey: String,
    key: Key,
    until: i64,
}

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unlocked")
    }
}

impl Unlocked {
    fn drop_where(&self, gone: impl Fn(&str, &Open) -> bool) {
        if let Ok(mut m) = self.0.lock() {
            m.retain(|s, o| !gone(s, o));
        }
    }
}

/// Keeps the key a passkey just opened for as long as the session's step-up window lasts; nothing
/// is kept when `page.stepup_ttl` allows no window.
fn remember(app: &App, session: &str, login: &str, passkey: &str, key: &Key, now: i64) {
    let id = super::auth::session_key(session);
    let Some(until) = window_end(app, &id, login, now) else {
        return;
    };
    if let Ok(mut m) = app.auth.unlocked.0.lock() {
        m.insert(
            id,
            Open {
                login: login.to_string(),
                passkey: passkey.to_string(),
                key: key.clone(),
                until,
            },
        );
    }
}

fn window_end(app: &App, session: &str, login: &str, now: i64) -> Option<i64> {
    app.auth
        .files
        .session_by(session, login, now)?
        .window_until(now, super::http::stepup_ttl(app))
}

/// Drops every key that no longer counts.
pub(super) fn relock(app: &App, now: i64) {
    app.auth.github.prune();
    let doc = app.auth.files.read::<Doc>(FILE).unwrap_or_default();
    app.auth.unlocked.drop_where(|session, o| {
        let opens = doc
            .logins
            .get(&o.login)
            .is_some_and(|e| e.keys.contains_key(&o.passkey) && e.secret(&o.login, &o.key).is_ok());
        o.until <= now || !opens || window_end(app, session, &o.login, now).is_none()
    });
}

/// The key `login` unlocked on this session, or on any of theirs, and until when.
fn unlocked_key(app: &App, session: Option<&str>, login: &str, now: i64) -> Option<(Key, i64)> {
    relock(app, now);
    let id = session.map(super::auth::session_key);
    let m = app.auth.unlocked.0.lock().ok()?;
    m.iter()
        .filter(|(s, o)| o.login == login && id.as_ref().is_none_or(|i| i == *s))
        .max_by_key(|(_, o)| o.until)
        .map(|(_, o)| (o.key.clone(), o.until))
}

pub(super) fn is_unlocked(app: &App, session: &str, login: &str, now: i64) -> bool {
    unlocked_key(app, Some(session), login, now).is_some()
}

/// Ends what a session unlocked and what its trips to GitHub hold.
pub(super) fn session_ended(app: &App, session: &str) {
    let id = super::auth::session_key(session);
    app.auth.unlocked.drop_where(|s, _| s == id);
    let mark = super::auth::csrf_for(session);
    if let Ok(mut m) = app.auth.github.0.lock() {
        for f in m.values_mut().filter(|f| f.session == mark) {
            f.held = None;
        }
    }
}

/// Unlocks the sign-in with the passkey that has just opened the session, so the first merge after
/// it asks for nothing. A passkey that doesn't open it only signs in.
pub(super) fn unlock_at_sign_in(
    app: &App,
    session: &str,
    login: &str,
    passkey: &str,
    prf: Option<&Key>,
    now: i64,
) {
    let entry = load(&app.auth.files, login).ok().flatten();
    if let (Some(e), Some(prf)) = (entry, prf) {
        if let Ok(key) = e.data_key(login, passkey, prf) {
            remember(app, session, login, passkey, &key, now);
        }
    }
}

/// Whether a passkey sign-in to the page should also ask for PRF output.
pub(super) fn sign_in_unlocks(app: &App, login: &str) -> bool {
    !super::broker::enabled() && super::http::stepup_ttl(app).is_some() && signed_in(app, login)
}

/// What a flow is for. One made for another purpose is refused, and stays for its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum For {
    /// Creating the App on GitHub.
    Register,
    SignIn,
    /// Letting another passkey open the sign-in; it never goes to GitHub.
    Share,
}

/// A trip to GitHub in progress, by its `state`: single use, for the session that started it.
struct Flow {
    what: For,
    held: Option<Held>,
    session: String,
    login: String,
    redirect: String,
    verifier: String,
    expires: Instant,
}

#[derive(Default)]
pub(crate) struct Flows(Mutex<HashMap<String, Flow>>);

impl std::fmt::Debug for Flows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Flows")
    }
}

impl Flows {
    fn start(
        &self,
        what: For,
        held: Option<Held>,
        session: &str,
        login: &str,
        site: &Site,
    ) -> Result<(String, String)> {
        let state = b64u(&random(24)?);
        let verifier = b64u(&random(32)?);
        let mut m = self
            .0
            .lock()
            .map_err(|_| AuthError("GitHub sign-in state is poisoned".into()))?;
        let now = Instant::now();
        let mark = super::auth::csrf_for(session);
        // A session has one ticket at a time, so asking again can't push out someone's trip.
        m.retain(|_, f| {
            f.expires > now && !(what == For::Share && f.what == For::Share && f.session == mark)
        });
        if m.len() >= MAX_FLOWS {
            if let Some(k) = m
                .iter()
                .min_by_key(|(_, f)| f.expires)
                .map(|(k, _)| k.clone())
            {
                m.remove(&k);
            }
        }
        m.insert(
            state.clone(),
            Flow {
                what,
                held,
                session: super::auth::csrf_for(session),
                login: login.to_string(),
                redirect: format!("{}{CALLBACK}", site.origin_text()),
                verifier: verifier.clone(),
                expires: now + FLOW_TTL,
            },
        );
        Ok((state, verifier))
    }

    fn end_within(&self, state: &str, ttl: Duration) {
        if let Ok(mut m) = self.0.lock() {
            if let Some(f) = m.get_mut(state) {
                f.expires = f.expires.min(Instant::now() + ttl);
            }
        }
    }

    /// Drops what has expired, and the keys it holds.
    fn prune(&self) {
        if let Ok(mut m) = self.0.lock() {
            let now = Instant::now();
            m.retain(|_, f| f.expires > now);
        }
    }

    /// Whether the passkey check made before this trip covers its end, on the same session.
    fn covers(&self, state: &str, session: &str, login: &str) -> bool {
        self.0.lock().is_ok_and(|m| {
            m.get(state).is_some_and(|f| {
                f.what != For::Share
                    && f.held.is_some()
                    && f.expires > Instant::now()
                    && f.login == login
                    && f.session == super::auth::csrf_for(session)
            })
        })
    }

    fn put_back(&self, state: &str, flow: Flow) {
        if let Ok(mut m) = self.0.lock() {
            m.insert(state.to_string(), flow);
        }
    }

    fn take(&self, state: &str, session: &str, login: &str, share: bool) -> Result<Flow> {
        let mut m = self
            .0
            .lock()
            .map_err(|_| AuthError("GitHub sign-in state is poisoned".into()))?;
        let fits = m
            .get(state)
            .is_some_and(|f| (f.what == For::Share) == share);
        let f = if fits { m.remove(state) } else { None };
        drop(m);
        let Some(mut f) = f.filter(|f| f.expires > Instant::now()) else {
            return fail("this GitHub sign-in has expired or was already used; start it again");
        };
        if f.session != super::auth::csrf_for(session) {
            f.held = None;
        }
        // A registration only needs the same person: an App whose trip can't be finished after a new
        // passkey sign-in would be left on GitHub with nothing holding its secret.
        if f.login != login
            || f.what != For::Register && f.session != super::auth::csrf_for(session)
        {
            return fail("this GitHub sign-in was started from another session; start it again");
        }
        Ok(f)
    }
}

/// One POST or GET through `curl`, which reads the URL, headers and body from stdin, so no secret
/// is in a command line other processes can list.
fn call(url: &str, bearer: Option<&str>, body: Option<&Value>) -> Result<Value> {
    use std::fmt::Write as _;
    let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    if [Some(url), bearer]
        .into_iter()
        .flatten()
        .any(|s| s.chars().any(char::is_control))
    {
        return fail("GitHub sent a value that isn't plain text");
    }
    let mut cfg = format!(
        "url = {}\nheader = \"Accept: application/json\"\nheader = \"User-Agent: podio\"\n",
        q(url)
    );
    if let Some(t) = bearer {
        let _ = writeln!(cfg, "header = {}", q(&format!("Authorization: Bearer {t}")));
    }
    if let Some(b) = body {
        let _ = writeln!(
            cfg,
            "header = \"Content-Type: application/json\"\ndata-raw = {}",
            q(&b.to_string())
        );
    }
    let mut cmd = std::process::Command::new("curl");
    // -q comes first: a ~/.curlrc could otherwise log or redirect the request.
    cmd.args(["-q", "-sS", "--proto", "=https", "-m", "25", "-K", "-"]);
    let (ok, so, se) =
        crate::records::github::run_bounded_input(cmd, HTTP_TIMEOUT, Some(cfg.into_bytes()));
    if !ok {
        return fail(format!("{UNREACHED}: {se}"));
    }
    let v: Value = serde_json::from_str(&so)
        .map_err(|_| AuthError("GitHub's answer isn't JSON; try again".into()))?;
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        let why = v
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or(e);
        return fail(format!("GitHub refused: {why} ({e})"));
    }
    Ok(v)
}

fn field(v: &Value, k: &str) -> Result<String> {
    if let Some(s) = v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return Ok(s.to_string());
    }
    let why = v.get("message").and_then(Value::as_str).unwrap_or_default();
    fail(format!("GitHub's answer has no {k}. {why}").trim())
}

/// The tokens in GitHub's answer, and when the refresh token ends. One that never expires is
/// refused: a short life is what this sign-in is for.
fn tokens_in(v: &Value, now: i64) -> Result<(Tokens, i64)> {
    let access = field(v, "access_token")?;
    let (Some(ttl), Some(refresh), Some(rttl)) = (
        v.get("expires_in").and_then(Value::as_i64),
        v.get("refresh_token").and_then(Value::as_str),
        v.get("refresh_token_expires_in").and_then(Value::as_i64),
    ) else {
        return fail("GitHub gave a token that never expires, so podio didn't keep it: turn on expiring user tokens in the App's settings, then sign in again");
    };
    Ok((
        Tokens {
            access,
            expires: now + ttl,
            refresh: refresh.to_string(),
        },
        now + rttl,
    ))
}

const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";

fn plain_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn may_act(scope: &str, login: &str) -> bool {
    let ctx = crate::scope::Ctx {
        scope: Some(scope.to_string()),
        actor: None,
    };
    let answerers = ctx
        .open_read_only()
        .ok()
        .and_then(|s| s.meta().ok())
        .and_then(|m| m.get("answerers").cloned());
    answerers
        .as_ref()
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|x| x == login))
}

/// The address of every page on this machine and host name `login` may act on, this one first: one
/// App serves them all. A passkey belongs to one host name, so a page on another can't open it.
fn callbacks(app: &App, site: &Site, login: &str) -> Vec<String> {
    let mut all = vec![site.origin_text()];
    all.extend(app.origins.iter().map(Site::origin_text));
    for (scope, origins) in crate::machine::status::recorded_origins() {
        if may_act(&scope, login) {
            all.extend(origins);
        }
    }
    let mut seen = Vec::new();
    for o in all {
        let u = format!("{}{CALLBACK}", o.trim_end_matches('/'));
        let here = webauthn_rs::prelude::Url::parse(&u)
            .is_ok_and(|u| u.scheme() == "https" && u.host_str() == Some(site.rp_id.as_str()));
        if here && !seen.contains(&u) {
            seen.push(u);
        }
    }
    seen.truncate(MAX_CALLBACKS);
    seen
}

fn manifest(app: &App, site: &Site, login: &str) -> Result<Value> {
    let tail: String = random(4)?.iter().map(|b| format!("{b:02x}")).collect();
    Ok(json!({
        "name": format!("podio page {tail}"),
        "url": HOMEPAGE,
        "description": "Merges and approves pull requests as you, from your own podio page.",
        "redirect_url": format!("{}{CALLBACK}", site.origin_text()),
        "callback_urls": callbacks(app, site, login),
        // Where GitHub returns after the person picks the App's repositories.
        "setup_url": format!("{}{CALLBACK}", site.origin_text()),
        "setup_on_update": true,
        // A private App can only be installed on the account that owns it, not on its other orgs.
        "public": true,
        "default_events": [],
        "default_permissions": {
            "metadata": "read",
            "contents": "write",
            "pull_requests": "write",
            "workflows": "write",
            "actions": "write",
            "checks": "read",
            "statuses": "read"
        }
    }))
}

fn sign_in_url(client_id: &str, redirect: &str, state: &str, verifier: &str) -> Result<String> {
    let mut u = webauthn_rs::prelude::Url::parse("https://github.com/login/oauth/authorize")
        .map_err(|e| AuthError(e.to_string()))?;
    u.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect)
        .append_pair("state", state)
        .append_pair("scope", "offline_access")
        .append_pair("code_challenge", &b64u(&Sha256::digest(verifier)))
        .append_pair("code_challenge_method", "S256");
    Ok(u.to_string())
}

fn load(files: &Files, login: &str) -> Result<Option<Entry>> {
    Ok(files.read::<Doc>(FILE)?.logins.remove(login))
}

fn store(files: &Files, login: &str, entry: Option<Entry>) -> Result<()> {
    let mut doc = files.read::<Doc>(FILE)?;
    match entry {
        Some(e) => doc.logins.insert(login.to_string(), e),
        None => doc.logins.remove(login),
    };
    files.write(FILE, &doc)
}

/// Whether `login` has a GitHub sign-in to open, so its merges and approvals ask for the passkey.
pub(super) fn signed_in(app: &App, login: &str) -> bool {
    load(&app.auth.files, login).is_ok_and(|e| e.is_some_and(|e| e.token.is_some()))
}

/// The short ids of the passkeys that open what `path` needs of `login`'s GitHub sign-in.
pub(super) fn opened_by(app: &App, login: &str, path: &str, body: &Value) -> Vec<String> {
    // Sharing the sign-in is confirmed with the passkey it is shared with, which doesn't open it yet.
    if path == SHARE {
        let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
        return vec![id.to_string()];
    }
    if !wants_prf(app, login, path) {
        return Vec::new();
    }
    load(&app.auth.files, login)
        .ok()
        .flatten()
        .map(|e| e.keys.into_keys().collect())
        .unwrap_or_default()
}

/// Whether the step-up for `path` should also ask the passkey for its PRF output.
pub(super) fn wants_prf(app: &App, login: &str, path: &str) -> bool {
    super::auth::GITHUB_STEP_UP.contains(&path)
        || AS_PERSON.contains(&path) && signed_in(app, login)
}

pub(super) fn acts_as_person(app: &App, login: &str, path: &str) -> bool {
    AS_PERSON.contains(&path) && signed_in(app, login)
}

/// What `/whoami` says about the GitHub sign-in.
pub(super) fn who(app: &App, login: Option<&str>, session: Option<&str>, now: i64) -> Value {
    if super::broker::enabled() {
        return Value::Null;
    }
    let entry = login.and_then(|l| load(&app.auth.files, l).ok().flatten());
    let live = |e: &Entry| e.token.is_some() && e.refresh_expires.is_some_and(|t| t > now);
    match entry {
        None => json!({"registered": false, "signed_in": false}),
        Some(e) => json!({
            "registered": true,
            "signed_in": live(&e),
            "login": e.github_login,
            "until": e.refresh_expires.map(clock::iso),
            "passkeys": e.keys.keys().collect::<Vec<_>>(),
            "unlocked_until": login
                .zip(session)
                .and_then(|(l, s)| unlocked_key(app, Some(s), l, now))
                .map(|(_, until)| clock::iso(until)),
            "install": format!("https://github.com/apps/{}/installations/new", e.slug),
        }),
    }
}

/// Whether this passkey, by its short id, is the only one that opens a saved GitHub sign-in.
pub(super) fn alone_opens(files: &Files, passkey: &str) -> bool {
    files.read::<Doc>(FILE).is_ok_and(|d| {
        d.logins
            .values()
            .any(|e| e.keys.len() == 1 && e.keys.contains_key(passkey))
    })
}

/// A removed passkey opens the sign-in no more; one that nothing opens is dropped.
pub(super) fn passkey_removed(files: &Files, passkey: &str) {
    let gone = (|| {
        let _l = files.lock_named(".github.lock")?;
        let mut doc = files.read::<Doc>(FILE)?;
        if !doc.logins.values().any(|e| e.keys.contains_key(passkey)) {
            return Ok(());
        }
        for e in doc.logins.values_mut() {
            e.keys.remove(passkey);
        }
        doc.logins.retain(|_, e| !e.keys.is_empty());
        files.write(FILE, &doc)
    })();
    if let Err(e) = gone {
        eprintln!("podio serve: can't drop the passkey from the GitHub sign-in: {e}");
    }
}

/// A person's token for one action, and what to tell them about it.
#[derive(Debug, PartialEq, Eq)]
struct Person {
    token: String,
    login: String,
    warning: Option<String>,
}

const ENDED: &str = "the GitHub sign-in ended; sign in to GitHub again";

/// The person's GitHub token for one confirmed action, refreshed when it is about to end; None
/// when they never signed in to GitHub, and an error once a sign-in has ended. The lock is held through a refresh: GitHub takes a refresh
/// token once, so a second action refreshing at the same time would end the sign-in.
fn token_for(files: &Files, login: &str, key: Option<&Key>, now: i64) -> Result<Option<Person>> {
    let _l = files.lock_named(".github.lock")?;
    let Some(mut e) = load(files, login)? else {
        return Ok(None);
    };
    if e.token.is_none() {
        return if e.github_login.is_some() {
            fail(ENDED)
        } else {
            Ok(None)
        };
    }
    let Some(key) = key else {
        return fail("this browser didn't unlock the GitHub sign-in");
    };
    let who = e.github_login.clone().unwrap_or_default();
    let t = e.tokens(login, key)?;
    if t.expires - SPARE_SECS > now {
        return Ok(Some(Person {
            token: t.access,
            login: who,
            warning: None,
        }));
    }
    let got = call(
        TOKEN_URL,
        None,
        Some(&json!({
            "client_id": e.client_id,
            "client_secret": e.secret(login, key)?,
            "grant_type": "refresh_token",
            "refresh_token": t.refresh,
        })),
    );
    let got = match got {
        Err(x) if x.0.contains("(bad_refresh_token)") => {
            e.token = None;
            e.refresh_expires = None;
            store(files, login, Some(e))?;
            return fail(ENDED);
        }
        r => r?,
    };
    let (t, until) = tokens_in(&got, now)?;
    // GitHub has already ended the old tokens, so a failed save loses the sign-in, not this action.
    let saved = e
        .keep(login, key, &t, until)
        .and_then(|()| store(files, login, Some(e)));
    Ok(Some(Person {
        token: t.access,
        login: who,
        warning: saved.err().map(|x| {
            format!("the renewed GitHub sign-in couldn't be saved, so sign in to GitHub again next time: {x}")
        }),
    }))
}

/// The GitHub account this scope maps the page login to, lowercased.
fn known_as(app: &App, login: &str) -> Option<String> {
    let meta = app.ctx.open_read_only().ok()?.meta().ok()?;
    super::actions::github_login(&meta, login).map(|g| g.to_lowercase())
}

/// The key for one action: what the passkey just gave, else what it unlocked earlier on this
/// session. One just opened is kept for the session's step-up window.
fn key_for(app: &App, c: &Caller<'_>) -> Result<Option<Key>> {
    let fresh = c.step_up.filter(|s| s.window_at.is_none());
    let (Some(su), Some(prf)) = (fresh, c.prf) else {
        return Ok(unlocked_key(app, Some(c.session), c.login, c.now).map(|(k, _)| k));
    };
    let Some(e) = load(&app.auth.files, c.login)?.filter(|e| e.token.is_some()) else {
        return Ok(None);
    };
    let key = e.data_key(c.login, &su.credential, prf)?;
    remember(app, c.session, c.login, &su.credential, &key, c.now);
    Ok(Some(key))
}

/// The person's token and whether the machine's own login is the same account, once the sign-in is
/// known to be for the account this page knows them as.
fn person_for(
    app: &App,
    login: &str,
    key: Option<&Key>,
    now: i64,
) -> Result<Option<(Person, bool)>> {
    let Some(p) = token_for(&app.auth.files, login, key, now)? else {
        return Ok(None);
    };
    let known = known_as(app, login);
    if known.as_deref() != Some(p.login.as_str()) {
        return fail(format!(
            "the GitHub sign-in is for {}, but this page knows you as {}",
            p.login,
            known.as_deref().unwrap_or("nobody on GitHub")
        ));
    }
    let same = crate::records::github::machine_login().as_deref() == Some(p.login.as_str());
    Ok(Some((p, same)))
}

/// A merge that finishes after the tap, run as the person while their sign-in is still unlocked;
/// None leaves it to this machine's own login.
pub(super) fn later(app: &App, login: &str) -> Option<crate::records::github::AsPerson> {
    if super::broker::enabled() {
        return None;
    }
    let now = clock::now_secs();
    let (key, _) = unlocked_key(app, None, login, now)?;
    let found = person_for(app, login, Some(&key), now)
        .inspect_err(|e| eprintln!("podio serve: a later merge can't run as {login}: {e}"));
    let (p, same) = found.ok()??;
    if let Some(w) = &p.warning {
        eprintln!("podio serve: {login}: {w}");
    }
    Some(crate::records::github::act_as(p.token, p.login, same))
}

/// Whether nothing here may finish an action in `login`'s name: they act on GitHub as themselves,
/// their sign-in is locked, and this machine's own login is someone else or nobody.
pub(super) fn needs_them_again(app: &App, login: &str) -> bool {
    use crate::records::{github, ratelimit};
    // While GitHub limits the machine's login, nobody can say whose it is: the merge is retried.
    !super::broker::enabled()
        && signed_in(app, login)
        && ratelimit::blocked("user", false).is_none()
        && github::machine_login() != known_as(app, login)
}

/// Runs `act` as the person on GitHub when they are signed in there and their passkey has unlocked
/// it. Otherwise it runs on this machine's own `gh` login, and the answer says why.
pub(super) fn acting(
    app: &App,
    path: &str,
    c: &Caller<'_>,
    act: impl FnOnce() -> Outcome,
) -> Outcome {
    if c.step_up.is_none() || !AS_PERSON.contains(&path) || super::broker::enabled() {
        return act();
    }
    let login = c.login;
    let used = |why: String| format!("Used this machine's GitHub login: {why}");
    let found = key_for(app, c).and_then(|key| {
        let Some((p, same)) = person_for(app, login, key.as_ref(), c.now)? else {
            return Ok(None);
        };
        // The person confirms a policy that names the machine's login, so no other may act on it.
        if path == "/approve-batch" && !same {
            return fail("Approve all approves as the login its policy names");
        }
        Ok(Some((p, same)))
    });
    let (person, mut note) = match found {
        Ok(p) => (p, None),
        Err(e) => (None, Some(used(e.0))),
    };
    let (status, mut out) = match person {
        Some((p, same)) => {
            let person = crate::records::github::act_as(p.token, p.login, same);
            let r = act();
            note = crate::records::github::fell_back().map(used).or(p.warning);
            drop(person);
            r
        }
        None => act(),
    };
    if let (Some(n), Some(o)) = (note, out.as_object_mut()) {
        eprintln!("podio serve: {path} by {login}: {n}");
        o.insert("github_note".into(), json!(n));
    }
    (status, out)
}

/// The caller's request, checked: a live session, and a fresh step-up where the path needs one.
pub(super) struct Caller<'a> {
    pub site: &'a Site,
    pub login: &'a str,
    pub session: &'a str,
    pub step_up: Option<&'a StepUp>,
    pub prf: Option<&'a Key>,
    pub now: i64,
}

/// The `/github/*` POSTs.
pub(super) fn route(app: &App, path: &str, body: &Value, c: &Caller<'_>) -> Outcome {
    if super::broker::enabled() {
        return (
            409,
            json!({"error": "a page served through the broker takes no GitHub sign-in"}),
        );
    }
    let r = match path {
        "/github/register" => register(app, c),
        "/github/start" => start(app, c),
        "/github/finish" => finish(app, body, c),
        "/github/test" => test(app, c),
        UNLOCK => unlock(app, c),
        SHARE => share(app, body, c),
        "/github/forget" => forget(app, c),
        _ => return (404, json!({"error": "not found"})),
    };
    match r {
        Ok(v) => (200, v),
        Err(e) => (409, json!({"error": e.0})),
    }
}

/// Whether a passkey check already made covers this step, so it asks for none.
pub(super) fn confirmed(app: &App, path: &str, body: &Value, c: &Caller<'_>) -> bool {
    match path {
        "/github/finish" => {
            let state = body
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or_default();
            app.auth.github.covers(state, c.session, c.login)
        }
        "/github/start" | "/github/test" | UNLOCK => is_unlocked(app, c.session, c.login, c.now),
        _ => false,
    }
}

/// The key of a sign-in that is already set up: unlocked before, or opened by this step-up.
fn open_now(app: &App, c: &Caller<'_>, e: &Entry) -> Result<Key> {
    if let Some((key, _)) = unlocked_key(app, Some(c.session), c.login, c.now) {
        return Ok(key);
    }
    let (passkey, prf) = unlocked(c)?;
    let key = e.data_key(c.login, passkey, prf)?;
    remember(app, c.session, c.login, passkey, &key, c.now);
    Ok(key)
}

fn unlocked<'a>(c: &Caller<'a>) -> Result<(&'a str, &'a Key)> {
    match (c.step_up, c.prf) {
        (Some(su), Some(prf)) => Ok((su.credential.as_str(), prf)),
        _ => fail(super::auth::OLDER_PASSKEY),
    }
}

fn register(app: &App, c: &Caller<'_>) -> Result<Value> {
    // An App registered with a passkey that can't lock its secret would be left on GitHub unused.
    let (passkey, prf) = unlocked(c)?;
    if load(&app.auth.files, c.login)?.is_some() {
        return fail("a GitHub App is already set up; remove it here first");
    }
    let held = Held::Prf(passkey.to_string(), prf.clone());
    let (state, _) =
        app.auth
            .github
            .start(For::Register, Some(held), c.session, c.login, c.site)?;
    Ok(json!({
        "action": format!("https://github.com/settings/apps/new?state={state}"),
        "manifest": manifest(app, c.site, c.login)?.to_string(),
    }))
}

fn start(app: &App, c: &Caller<'_>) -> Result<Value> {
    let Some(e) = load(&app.auth.files, c.login)? else {
        return fail("no GitHub App is set up yet");
    };
    let key = open_now(app, c, &e)?;
    sign_in_trip(app, c, &e, key)
}

/// A ticket that holds the opened key in memory until another passkey takes it, since `always`
/// keeps no key between two requests.
fn unlock(app: &App, c: &Caller<'_>) -> Result<Value> {
    let Some(e) = load(&app.auth.files, c.login)? else {
        return fail("no GitHub App is set up yet");
    };
    let key = open_now(app, c, &e)?;
    let held = Some(Held::Data(key));
    let (ticket, _) = app
        .auth
        .github
        .start(For::Share, held, c.session, c.login, c.site)?;
    app.auth.github.end_within(&ticket, TICKET_TTL);
    Ok(json!({"ticket": ticket}))
}

/// Wraps the key for the passkey that has just confirmed this, so it opens the sign-in as well.
fn share(app: &App, body: &Value, c: &Caller<'_>) -> Result<Value> {
    let (passkey, prf) = unlocked(c)?;
    let ticket = body
        .get("ticket")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let flow = app.auth.github.take(ticket, c.session, c.login, true)?;
    let Some(Held::Data(key)) = &flow.held else {
        return fail("open the GitHub sign-in with a passkey that already does, then try again");
    };
    let files = &app.auth.files;
    let _l = files.lock_named(".github.lock")?;
    let Some(mut e) = load(files, c.login)? else {
        return fail("no GitHub App is set up yet");
    };
    // The key is this entry's only if it opens it: the App may have been set up again meanwhile.
    e.secret(c.login, key)?;
    let what = about(c.login, &e.client_id, "key");
    let wrapped = seal(&wrap_key(prf, &e.salt), &what, key.as_slice())?;
    e.keys.insert(passkey.to_string(), wrapped);
    let all: Vec<String> = e.keys.keys().cloned().collect();
    store(files, c.login, Some(e))?;
    remember(app, c.session, c.login, passkey, key, c.now);
    log(app, c, "passkey", &Value::Null, &json!(passkey));
    Ok(json!({"passkeys": all}))
}

fn sign_in_trip(app: &App, c: &Caller<'_>, e: &Entry, key: Key) -> Result<Value> {
    let (state, verifier) = app.auth.github.start(
        For::SignIn,
        Some(Held::Data(key)),
        c.session,
        c.login,
        c.site,
    )?;
    let redirect = format!("{}{CALLBACK}", c.site.origin_text());
    Ok(json!({"next": sign_in_url(&e.client_id, &redirect, &state, &verifier)?}))
}

fn finish(app: &App, body: &Value, c: &Caller<'_>) -> Result<Value> {
    let of = |k: &str| body.get(k).and_then(Value::as_str).unwrap_or_default();
    let (state, code) = (of("state"), of("code"));
    if !plain_id(state) || !plain_id(code) {
        return fail("GitHub's return address is incomplete; start again");
    }
    let flow = app.auth.github.take(state, c.session, c.login, false)?;
    let r = if flow.what == For::Register {
        match (&flow.held, c.step_up.is_some()) {
            (Some(Held::Prf(passkey, prf)), _) => registered(app, c, code, passkey, prf),
            (_, true) => unlocked(c).and_then(|(k, prf)| registered(app, c, code, k, prf)),
            _ => fail(super::auth::OLDER_PASSKEY),
        }
    } else {
        signed(app, c, &flow, code)
    };
    // GitHub never saw the code, which it gives out once, so the same trip can be finished again.
    if r.as_ref().is_err_and(|e| e.0.starts_with(UNREACHED)) {
        app.auth.github.put_back(state, flow);
    }
    r
}

fn registered(app: &App, c: &Caller<'_>, code: &str, passkey: &str, prf: &Key) -> Result<Value> {
    let taken = || fail("a GitHub App is already set up; delete the extra one on GitHub");
    if load(&app.auth.files, c.login)?.is_some() {
        return taken();
    }
    let v = call(
        &format!("https://api.github.com/app-manifests/{code}/conversions"),
        None,
        Some(&json!({})),
    )?;
    let e = new_entry(&v, c.login, passkey, prf, c.now)?;
    let key = e.data_key(c.login, passkey, prf)?;
    {
        let _l = app.auth.files.lock_named(".github.lock")?;
        if load(&app.auth.files, c.login)?.is_some() {
            return taken();
        }
        store(&app.auth.files, c.login, Some(e.clone()))?;
    }
    remember(app, c.session, c.login, passkey, &key, c.now);
    log(app, c, "app", &Value::Null, &json!(e.slug));
    sign_in_trip(app, c, &e, key)
}

/// The entry for a new App. Its private key and webhook secret are dropped: podio acts as the
/// person, never as the App.
fn new_entry(v: &Value, login: &str, passkey: &str, prf: &Key, now: i64) -> Result<Entry> {
    let client_id = field(v, "client_id")?;
    let slug = field(v, "slug")?;
    let secret = field(v, "client_secret")?;
    if !plain_id(&client_id) || !plain_id(&slug) {
        return fail("GitHub's answer names the App in a form podio doesn't know");
    }
    let key = key_of(random(32)?).ok_or_else(|| AuthError("no random key".into()))?;
    let salt = b64u(&random(16)?);
    let wrapped = seal(
        &wrap_key(prf, &salt),
        &about(login, &client_id, "key"),
        key.as_slice(),
    )?;
    Ok(Entry {
        secret: seal(&key, &about(login, &client_id, "secret"), secret.as_bytes())?,
        keys: BTreeMap::from([(passkey.to_string(), wrapped)]),
        created: clock::iso(now),
        client_id,
        slug,
        salt,
        token: None,
        github_login: None,
        refresh_expires: None,
    })
}

fn signed(app: &App, c: &Caller<'_>, flow: &Flow, code: &str) -> Result<Value> {
    let files = &app.auth.files;
    let _l = files.lock_named(".github.lock")?;
    let Some(mut e) = load(files, c.login)? else {
        return fail("no GitHub App is set up yet");
    };
    let key = match &flow.held {
        Some(Held::Data(key)) => key.clone(),
        _ => open_now(app, c, &e)?,
    };
    let got = call(
        TOKEN_URL,
        None,
        Some(&json!({
            "client_id": e.client_id,
            "client_secret": e.secret(c.login, &key)?,
            "code": code,
            "redirect_uri": flow.redirect,
            "code_verifier": flow.verifier,
        })),
    )?;
    let (t, until) = tokens_in(&got, c.now)?;
    // The code is spent by now, so this isn't a trip that can be finished again.
    let user = call("https://api.github.com/user", Some(&t.access), None)
        .map_err(|e| AuthError(format!("sign in to GitHub again: {}", e.0)))?;
    let me = field(&user, "login")?.to_lowercase();
    match known_as(app, c.login) {
        Some(x) if x == me => {}
        Some(x) => return fail(format!(
            "GitHub signed you in as {me}, but this page knows you as {x}; switch accounts on GitHub and sign in again"
        )),
        None => return fail(format!(
            "this page doesn't know your GitHub login: run podio config github_logins={}={me}, then sign in again",
            c.login
        )),
    }
    e.keep(c.login, &key, &t, until)?;
    let old = json!(e.github_login);
    e.github_login = Some(me.clone());
    let slug = e.slug.clone();
    store(files, c.login, Some(e))?;
    log(app, c, "sign_in", &old, &json!(me));
    Ok(json!({
        "signed_in": me,
        "install": format!("https://github.com/apps/{slug}/installations/new"),
    }))
}

/// GitHub's page size, and how much of a long list the test reads.
const PER_PAGE: usize = 100;
const MAX_PAGES: usize = 3;
const MAX_INSTALLS: usize = 10;

/// Asks GitHub, as the person, which repositories the App reaches, and names this scope's that it
/// doesn't.
fn test(app: &App, c: &Caller<'_>) -> Result<Value> {
    let Some(e) = load(&app.auth.files, c.login)?.filter(|e| e.token.is_some()) else {
        return fail("not signed in to GitHub");
    };
    let key = open_now(app, c, &e)?;
    let Some((p, _)) = person_for(app, c.login, Some(&key), c.now)? else {
        return fail("not signed in to GitHub");
    };
    let list = |url: String, what: &str| -> Result<Vec<Value>> {
        let v = call(&url, Some(&p.token), None)?;
        let all = v.get(what).and_then(Value::as_array).cloned();
        all.ok_or_else(|| {
            let why = v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("no list");
            AuthError(format!("GitHub didn't list the App's {what}: {why}"))
        })
    };
    let api = "https://api.github.com/user/installations";
    let installs = list(format!("{api}?per_page={PER_PAGE}"), "installations")?;
    let mut whole = installs.len() <= MAX_INSTALLS;
    let mut reached = std::collections::BTreeSet::new();
    for id in installs
        .iter()
        .take(MAX_INSTALLS)
        .filter_map(|i| i["id"].as_u64())
    {
        for page in 1..=MAX_PAGES {
            let url = format!("{api}/{id}/repositories?per_page={PER_PAGE}&page={page}");
            let got = list(url, "repositories")?;
            reached.extend(
                got.iter()
                    .filter_map(|r| r["full_name"].as_str())
                    .map(str::to_lowercase),
            );
            if got.len() < PER_PAGE {
                break;
            }
            whole = whole && page < MAX_PAGES;
        }
    }
    let missing: Vec<String> = scope_repos(app)
        .into_iter()
        .filter(|r| whole && !reached.contains(&r.to_lowercase()))
        .collect();
    Ok(json!({"login": p.login, "repositories": reached.len(), "whole": whole, "missing": missing}))
}

/// The repositories this scope tracks pull requests in.
fn scope_repos(app: &App) -> std::collections::BTreeSet<String> {
    let st = app.ctx.open_read_only().ok().and_then(|s| s.read().ok());
    st.iter()
        .flat_map(|st| st.list(podio_state::Collection::Prs))
        .filter_map(|p| p["repo"].as_str().map(str::to_string))
        .collect()
}

fn forget(app: &App, c: &Caller<'_>) -> Result<Value> {
    let files = &app.auth.files;
    let _l = files.lock_named(".github.lock")?;
    let Some(e) = load(files, c.login)? else {
        return Ok(json!({"forgotten": Value::Null}));
    };
    store(files, c.login, None)?;
    app.auth.unlocked.drop_where(|_, o| o.login == c.login);
    log(app, c, "app", &json!(e.slug), &Value::Null);
    Ok(json!({"forgotten": e.slug}))
}

fn log(app: &App, c: &Caller<'_>, what: &str, old: &Value, new: &Value) {
    let change = crate::machine::security::Change {
        key: &format!("github.{what}"),
        old,
        new,
        scope: None,
        via: "page",
        auth: c.step_up.map_or("passkey", StepUp::auth),
        passkey: c.step_up.map(|s| s.credential.as_str()),
    };
    let who = podio_state::Actor::User(c.login.to_string());
    crate::machine::security::log_as(&app.ctx, &who, &change);
}

#[cfg(test)]
mod tests {
    use super::*;

    static PRF: std::sync::LazyLock<Key> = std::sync::LazyLock::new(|| Zeroizing::new([7; 32]));
    const LOGIN: &str = "you@example.com";

    fn entry() -> Entry {
        let v = json!({"client_id": "Iv1.abc", "slug": "podio-page-1", "client_secret": "s3cret", "pem": "PRIVATE"});
        new_entry(&v, LOGIN, "key-a", &PRF, 0).unwrap()
    }

    fn files(tag: &str) -> Files {
        let n = b64u(&random(6).unwrap());
        Files::at(std::env::temp_dir().join(format!("podio-{tag}-{}-{n}", std::process::id())))
    }

    #[test]
    fn the_file_holds_no_secret_and_only_the_passkey_opens_it() {
        let mut e = entry();
        let key = e.data_key(LOGIN, "key-a", &PRF).unwrap();
        let t = Tokens {
            access: "ghu_access".into(),
            expires: 10_000,
            refresh: "ghr_refresh".into(),
        };
        e.keep(LOGIN, &key, &t, 99).unwrap();
        let text = serde_json::to_string(&e).unwrap();
        for s in ["s3cret", "PRIVATE", "ghu_", "ghr_"] {
            assert!(!text.contains(s), "{s} in {text}");
        }
        assert_eq!(e.secret(LOGIN, &key).unwrap(), "s3cret");
        assert_eq!(e.tokens(LOGIN, &key).unwrap().access, "ghu_access");
        assert!(e
            .data_key(LOGIN, "key-a", &Zeroizing::new([8; 32]))
            .is_err());
        assert!(e.data_key(LOGIN, "key-b", &PRF).is_err());
        assert!(e.data_key("other@example.com", "key-a", &PRF).is_err());
        assert!(e.secret("other@example.com", &key).is_err());
    }

    #[test]
    fn a_live_token_opens_only_with_the_prf() {
        let f = files("gh-open");
        assert!(token_for(&f, LOGIN, None, 0).unwrap().is_none());
        let mut e = entry();
        let key = e.data_key(LOGIN, "key-a", &PRF).unwrap();
        let t = Tokens {
            access: "ghu_access".into(),
            expires: 10_000,
            refresh: "ghr_refresh".into(),
        };
        e.keep(LOGIN, &key, &t, 99).unwrap();
        e.github_login = Some("you".into());
        store(&f, LOGIN, Some(e)).unwrap();
        assert!(token_for(&f, LOGIN, None, 0).is_err());
        assert_eq!(
            token_for(&f, LOGIN, Some(&key), 0).unwrap(),
            Some(Person {
                token: "ghu_access".into(),
                login: "you".into(),
                warning: None
            })
        );
        passkey_removed(&f, "key-a");
        assert!(load(&f, LOGIN).unwrap().is_none());
    }

    #[test]
    fn a_token_that_never_expires_is_refused() {
        assert!(tokens_in(&json!({"access_token": "ghu_x"}), 0).is_err());
        let v = json!({"access_token": "ghu_x", "expires_in": 28800, "refresh_token": "ghr_x", "refresh_token_expires_in": 15_897_600});
        let (t, until) = tokens_in(&v, 100).unwrap();
        assert_eq!((t.expires, until), (28_900, 15_897_700));
    }

    #[test]
    fn a_trip_to_github_is_single_use_and_for_its_own_session() {
        let site = Site {
            rp_id: "page.example.ts.net".into(),
            origin: "https://page.example.ts.net:8443".parse().unwrap(),
        };
        let flows = Flows::default();
        let (state, verifier) = flows.start(For::SignIn, None, "tok", LOGIN, &site).unwrap();
        let f = flows.take(&state, "tok", LOGIN, false).unwrap();
        assert_eq!(f.verifier, verifier);
        assert_eq!(
            f.redirect,
            "https://page.example.ts.net:8443/github/callback"
        );
        assert!(flows.take(&state, "tok", LOGIN, false).is_err());
        let (state, _) = flows.start(For::SignIn, None, "tok", LOGIN, &site).unwrap();
        assert!(flows.take(&state, "other", LOGIN, false).is_err());
        let (state, _) = flows.start(For::SignIn, None, "tok", LOGIN, &site).unwrap();
        assert!(flows
            .take(&state, "tok", "other@example.com", false)
            .is_err());
        let held = || Some(Held::Prf("key-a".into(), PRF.clone()));
        let (state, _) = flows
            .start(For::Register, held(), "tok", LOGIN, &site)
            .unwrap();
        assert!(flows.covers(&state, "tok", LOGIN));
        assert!(!flows.covers(&state, "new session", LOGIN));
        let f = flows.take(&state, "new session", LOGIN, false).unwrap();
        assert!(f.held.is_none(), "another session confirms it again");
        let (state, _) = flows
            .start(For::Register, held(), "tok", LOGIN, &site)
            .unwrap();
        assert!(flows
            .take(&state, "tok", LOGIN, false)
            .unwrap()
            .held
            .is_some());
    }

    #[test]
    fn a_ticket_ends_soon_and_takes_its_key_with_it() {
        let site = Site {
            rp_id: "page.example.ts.net".into(),
            origin: "https://page.example.ts.net".parse().unwrap(),
        };
        let flows = Flows::default();
        let held = Some(Held::Data(PRF.clone()));
        let (ticket, _) = flows.start(For::Share, held, "tok", LOGIN, &site).unwrap();
        flows.end_within(&ticket, TICKET_TTL);
        flows.prune();
        assert!(!flows.covers(&ticket, "tok", LOGIN), "it confirms no trip");
        assert!(flows.take(&ticket, "tok", LOGIN, false).is_err());
        let (trip, _) = flows.start(For::SignIn, None, "tok", LOGIN, &site).unwrap();
        assert!(flows.take(&trip, "tok", LOGIN, true).is_err());
        assert!(
            flows.take(&trip, "tok", LOGIN, false).is_ok(),
            "a refusal spends nothing"
        );
        for _ in 0..MAX_FLOWS * 2 {
            let held = Some(Held::Data(PRF.clone()));
            flows.start(For::Share, held, "tok", LOGIN, &site).unwrap();
        }
        assert_eq!(flows.0.lock().unwrap().len(), 1, "one ticket a session");
        let held = Some(Held::Data(PRF.clone()));
        let (ticket, _) = flows.start(For::Share, held, "tok", LOGIN, &site).unwrap();
        flows.end_within(&ticket, Duration::ZERO);
        flows.prune();
        assert!(flows.0.lock().unwrap().is_empty());
        assert!(flows.take(&ticket, "tok", LOGIN, true).is_err());
    }

    #[test]
    fn the_sign_in_address_carries_state_and_a_hashed_verifier() {
        let u = sign_in_url(
            "Iv1.abc",
            "https://p.example:1/github/callback",
            "st",
            "ver",
        )
        .unwrap();
        assert!(u.contains("state=st") && u.contains("code_challenge_method=S256"));
        assert!(u.contains(&b64u(&Sha256::digest("ver"))) && !u.contains("ver&"));
    }

    #[test]
    fn the_prf_output_leaves_the_step_up() {
        let mut su = json!({"attempt": "a", "prf": b64u(PRF.as_slice())});
        assert_eq!(take_prf(Some(&mut su)), Some(PRF.clone()));
        assert_eq!(su, json!({"attempt": "a"}));
        assert_eq!(take_prf(Some(&mut json!({"prf": "short"}))), None);
    }
}
