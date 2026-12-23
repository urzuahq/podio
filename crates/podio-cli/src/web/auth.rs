//! Passkey (`WebAuthn`) sign-in for the page servers on this machine: one credential file and one
//! session file under `~/.config/podio`, shared by every scope's page, so a passkey enrolled on one
//! page signs in to all of them (the rpId is the host name, and cookies ignore ports).

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use webauthn_rs::prelude::{
    AuthenticatorAttachment, CreationChallengeResponse, Passkey, PasskeyAuthentication,
    PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential,
    RequestChallengeResponse, Url, Uuid, Webauthn, WebauthnBuilder,
};
use webauthn_rs_core::proto::ResidentKeyRequirement;

pub(crate) const COOKIE: &str = "__Host-podio_session";
/// Actions that need a fresh passkey assertion bound to the request, on top of the session.
pub(crate) const STEP_UP_PATHS: &[&str] = &[
    "/accept",
    "/approve",
    "/apply",
    "/merge",
    "/approve-merge",
    "/merge-batch",
    "/approve-batch",
];
/// Actions where only some requests need a step-up (a policy decision's answer, a security
/// setting that loosens protection); the action decides.
const STEP_UP_SOME: &[&str] = &["/answer", SECURITY_SET];
/// The GitHub sign-in's paths that open or lock its secrets.
pub(crate) const GITHUB_STEP_UP: &[&str] = &[
    "/github/register",
    "/github/start",
    "/github/finish",
    "/github/test",
    "/github/unlock",
    "/github/share",
];
/// Removing a passkey asks for one each time, whatever window is open.
pub(crate) const REMOVE: &str = "/auth/passkey/remove";
/// The one step-up path that acts on a setting rather than a card.
pub(crate) const SECURITY_SET: &str = "/security/set";
/// The `auth` stamp of an action taken with a step-up.
pub(crate) const STEP_UP_AUTH: &str = "passkey+stepup";
/// The `auth` stamp of an action taken inside the window an earlier step-up opened.
pub(crate) const WINDOW_AUTH: &str = "passkey+window";
/// What to do when no passkey here can lock the GitHub sign-in.
pub(super) const OLDER_PASSKEY: &str =
    "Your passkey is an older kind. Add a new one under Settings, then try again";
const CHALLENGE_TTL: Duration = Duration::from_secs(120);
const MAX_PENDING: usize = 256;
const MAX_PENDING_PER_LOGIN: usize = 16;
const ENROLL_TTL_SECS: i64 = 15 * 60;
const ENROLL_TRIES: u32 = 5;
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTVWXYZ23456789";

#[derive(Debug)]
pub(crate) struct AuthError(pub String);

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub(crate) type Result<T> = std::result::Result<T, AuthError>;

fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(AuthError(m.into()))
}

/// The relying party a request speaks to: the rpId (host name) and the exact origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Site {
    pub rp_id: String,
    pub origin: Url,
}

impl Site {
    pub(crate) fn origin_text(&self) -> String {
        self.origin.as_str().trim_end_matches('/').to_string()
    }

    fn webauthn(&self) -> Result<Webauthn> {
        WebauthnBuilder::new(&self.rp_id, &self.origin)
            .and_then(|b| b.rp_name("podio status").timeout(CHALLENGE_TTL).build())
            .map_err(|e| AuthError(format!("can't set up passkeys for {}: {e}", self.rp_id)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Cred {
    pub id: String,
    pub passkey: Passkey,
    pub login: String,
    pub rp_id: String,
    pub label: String,
    #[serde(default)]
    pub user_agent: String,
    pub created: String,
    #[serde(default)]
    pub last_used: Option<String>,
    /// Whether it gives PRF output, which locks the GitHub sign-in; None while never asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prf: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Creds {
    #[serde(default)]
    credentials: Vec<Cred>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Session {
    pub login: String,
    pub credential: String,
    pub created: i64,
    pub expires: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stepped_up: Option<Window>,
}

/// The window a step-up opened on its session (`page.stepup_ttl`): the passkey that made it,
/// when, and until when the session's step-up actions accept without a new assertion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Window {
    pub credential: String,
    pub at: i64,
    pub until: i64,
    /// The served scope whose tab opened it, on a page that serves several; honoured only there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl Session {
    /// The live window as a step-up, if the session has one no longer than `ttl`, the window
    /// `page.stepup_ttl` allows now (None for `always`, which honours no window).
    pub(crate) fn window(&self, now: i64, ttl: Option<i64>) -> Option<StepUp> {
        self.live_window(now, ttl).map(|w| StepUp {
            credential: w.credential.clone(),
            window_at: Some(w.at),
            signed: None,
        })
    }

    pub(crate) fn window_until(&self, now: i64, ttl: Option<i64>) -> Option<i64> {
        self.live_window(now, ttl).map(|w| w.until)
    }

    fn live_window(&self, now: i64, ttl: Option<i64>) -> Option<&Window> {
        let (w, ttl) = (self.stepped_up.as_ref()?, ttl?);
        (w.until > now && w.until <= self.expires && w.until - w.at <= ttl && w.at <= now)
            .then_some(w)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Sessions {
    #[serde(default)]
    sessions: BTreeMap<String, Session>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Enroll {
    code_hash: String,
    expires: i64,
    tries: u32,
}

/// The files that hold credentials, sessions and the first-enrollment code.
#[derive(Debug, Clone)]
pub(crate) struct Files {
    dir: PathBuf,
    scope: Option<String>,
}

impl Files {
    pub(crate) fn from_env() -> Result<Files> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .ok_or_else(|| AuthError("no HOME".into()))?;
        Ok(Files {
            dir: PathBuf::from(home).join(".config/podio"),
            scope: None,
        })
    }

    /// The same files for one tab of a page that serves several scopes: a step-up window opens
    /// for that scope alone.
    pub(crate) fn for_tab(mut self, scope: &str) -> Files {
        self.scope = Some(scope.to_string());
        self
    }

    #[cfg(test)]
    pub(super) fn at(dir: PathBuf) -> Files {
        Files { dir, scope: None }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// The folder these files live in: the page's config folder.
    pub(crate) fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// Every enrolled passkey's public key, for the page's public folder.
    pub(crate) fn public_passkeys(&self) -> Result<Vec<super::envelope::PublicPasskey>> {
        self.credentials()?
            .into_iter()
            .map(|c| {
                let v = serde_json::to_value(&c.passkey).map_err(|e| AuthError(e.to_string()))?;
                let key = v["cred"]["cred"].clone();
                if key.is_null() {
                    return err("a passkey has no public key");
                }
                Ok(super::envelope::PublicPasskey {
                    id: c.id,
                    login: c.login,
                    rp_id: c.rp_id,
                    key,
                    removed: false,
                })
            })
            .collect()
    }

    fn lock(&self) -> Result<Lock> {
        self.lock_named(".passkeys.lock")
    }

    pub(super) fn lock_named(&self, name: &str) -> Result<Lock> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| AuthError(format!("can't create {}: {e}", self.dir.display())))?;
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.path(name))
            .map_err(|e| AuthError(format!("can't open {name}: {e}")))?;
        flock(&f, libc::LOCK_EX)?;
        Ok(Lock(f))
    }

    pub(super) fn read<T: Default + for<'de> Deserialize<'de>>(&self, name: &str) -> Result<T> {
        let p = self.path(name);
        match std::fs::read_to_string(&p) {
            Ok(t) => serde_json::from_str(&t)
                .map_err(|e| AuthError(format!("{} is not valid: {e}", p.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => err(format!("can't read {}: {e}", p.display())),
        }
    }

    pub(super) fn write<T: Serialize>(&self, name: &str, doc: &T) -> Result<()> {
        let p = self.path(name);
        let tmp = self.path(&format!(".{name}.{}.tmp", std::process::id()));
        let text = serde_json::to_vec_pretty(doc).map_err(|e| AuthError(e.to_string()))?;
        let res = (|| {
            let mut f = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(&text)?;
            f.sync_all()?;
            std::fs::rename(&tmp, &p)
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return err(format!("can't write {}: {e}", p.display()));
        }
        Ok(())
    }

    pub(crate) fn credentials(&self) -> Result<Vec<Cred>> {
        Ok(self.read::<Creds>("passkeys.json")?.credentials)
    }

    /// A one-time code that lets the first passkey enroll; it replaces any earlier code.
    pub(crate) fn new_enroll_code(&self, now: i64) -> Result<String> {
        let _l = self.lock()?;
        if !self.credentials()?.is_empty() {
            return err("a passkey exists: add another from the page while signed in with it");
        }
        let raw = random(12)?;
        let code: String = raw
            .iter()
            .map(|b| char::from(CODE_ALPHABET[usize::from(*b) % CODE_ALPHABET.len()]))
            .collect();
        let code = format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..]);
        self.write(
            "page-enroll.json",
            &Enroll {
                code_hash: hash_hex(&normal_code(&code)),
                expires: now + ENROLL_TTL_SECS,
                tries: 0,
            },
        )?;
        Ok(code)
    }

    fn enroll_pending(&self, now: i64) -> bool {
        self.read::<Option<Enroll>>("page-enroll.json")
            .ok()
            .flatten()
            .is_some_and(|e| e.expires > now && e.tries < ENROLL_TRIES)
    }

    /// Spends one try of the code; true only for the right, live code, which is then used up.
    fn take_enroll_code(&self, code: &str, now: i64) -> Result<bool> {
        let Some(mut e) = self.read::<Option<Enroll>>("page-enroll.json")? else {
            return Ok(false);
        };
        if e.expires <= now || e.tries >= ENROLL_TRIES {
            let _ = std::fs::remove_file(self.path("page-enroll.json"));
            return Ok(false);
        }
        if same(
            hash_hex(&normal_code(code)).as_bytes(),
            e.code_hash.as_bytes(),
        ) {
            std::fs::remove_file(self.path("page-enroll.json"))
                .map_err(|x| AuthError(format!("can't use up the enrollment code: {x}")))?;
            return Ok(true);
        }
        e.tries += 1;
        self.write("page-enroll.json", &e)?;
        Ok(false)
    }

    pub(crate) fn session_of(
        &self,
        token: Option<&str>,
        login: Option<&str>,
        now: i64,
    ) -> Option<Session> {
        let token = token.filter(|t| !t.is_empty() && t.len() <= 200)?;
        self.session_by(&session_key(token), login?, now)
    }

    /// The live session kept under `key` ([`session_key`]).
    pub(super) fn session_by(&self, key: &str, login: &str, now: i64) -> Option<Session> {
        if login.is_empty() {
            return None;
        }
        let mut s = self
            .read::<Sessions>("page-sessions.json")
            .ok()?
            .sessions
            .remove(key)?;
        if s.stepped_up.as_ref().is_some_and(|w| w.scope != self.scope) {
            s.stepped_up = None;
        }
        if s.expires <= now || !same(s.login.as_bytes(), login.as_bytes()) {
            return None;
        }
        let creds = self.credentials().ok()?;
        creds
            .iter()
            .any(|c| c.id == s.credential && c.login == s.login)
            .then_some(s)
    }

    fn mint_session(
        &self,
        login: &str,
        cred: &str,
        now: i64,
        ttl: i64,
        window: Option<i64>,
    ) -> Result<(String, i64)> {
        let token = b64u(&random(32)?);
        let mut doc = self.read::<Sessions>("page-sessions.json")?;
        doc.sessions.retain(|_, s| s.expires > now);
        doc.sessions.insert(
            hash_hex(&token),
            Session {
                login: login.to_string(),
                credential: cred.to_string(),
                created: now,
                expires: now + ttl,
                stepped_up: window.map(|w| Window {
                    credential: short(cred),
                    at: now,
                    until: (now + w).min(now + ttl),
                    scope: self.scope.clone(),
                }),
            },
        );
        self.write("page-sessions.json", &doc)?;
        Ok((token, now + ttl))
    }

    /// Opens (or renews) the step-up window on the session the token names, never past the
    /// session's end; returns the window's end, or None when the session is gone.
    pub(crate) fn open_window(
        &self,
        token: &str,
        login: &str,
        credential: &str,
        now: i64,
        ttl: i64,
    ) -> Result<Option<i64>> {
        let _l = self.lock()?;
        let mut doc = self.read::<Sessions>("page-sessions.json")?;
        let Some(s) = doc.sessions.get_mut(&hash_hex(token)) else {
            return Ok(None);
        };
        if s.expires <= now || !same(s.login.as_bytes(), login.as_bytes()) {
            return Ok(None);
        }
        let until = (now + ttl).min(s.expires);
        s.stepped_up = Some(Window {
            credential: credential.to_string(),
            at: now,
            until,
            scope: self.scope.clone(),
        });
        self.write("page-sessions.json", &doc)?;
        Ok(Some(until))
    }

    pub(crate) fn end_session(&self, token: Option<&str>) -> Result<()> {
        let Some(token) = token else { return Ok(()) };
        let _l = self.lock()?;
        let mut doc = self.read::<Sessions>("page-sessions.json")?;
        if doc.sessions.remove(&hash_hex(token)).is_some() {
            self.write("page-sessions.json", &doc)?;
        }
        Ok(())
    }

    /// Removes one passkey by its id or an unambiguous prefix of at least 6 characters, and every
    /// session it opened. Never the last one, which would leave the page open to a new enrollment,
    /// nor, from the page at `here`, the login's last for that host name.
    pub(crate) fn remove(&self, id: &str, here: Option<&str>) -> Result<Cred> {
        let _l = self.lock()?;
        let mut doc = self.read::<Creds>("passkeys.json")?;
        let last = || err("this is your last passkey: add another before you remove it");
        if doc.credentials.len() == 1 {
            return last();
        }
        let hits: Vec<usize> = doc
            .credentials
            .iter()
            .enumerate()
            .filter(|(_, c)| c.id == id || (id.len() >= 6 && c.id.starts_with(id)))
            .map(|(i, _)| i)
            .collect();
        let [i] = hits[..] else {
            return err(format!("no single passkey matches {id:?}"));
        };
        let gone = doc.credentials.remove(i);
        let stays = |rp: &str| {
            doc.credentials
                .iter()
                .any(|c| c.login == gone.login && c.rp_id == rp)
        };
        if here.is_some_and(|rp| gone.rp_id == rp && !stays(rp)) {
            return last();
        }
        self.write("passkeys.json", &doc)?;
        let mut s = self.read::<Sessions>("page-sessions.json")?;
        s.sessions.retain(|_, x| x.credential != gone.id);
        self.write("page-sessions.json", &s)?;
        Ok(gone)
    }

    /// Ties a session to the passkey that has just confirmed an action on it, by its short id, so
    /// removing the one it was opened with doesn't sign the person out.
    pub(super) fn rebind_session(&self, token: &str, passkey: &str) -> Result<()> {
        let _l = self.lock()?;
        let Some(cred) = self
            .credentials()?
            .into_iter()
            .find(|c| short(&c.id) == passkey)
        else {
            return Ok(());
        };
        let mut doc = self.read::<Sessions>("page-sessions.json")?;
        let Some(s) = doc.sessions.get_mut(&session_key(token)) else {
            return Ok(());
        };
        if s.login != cred.login {
            return Ok(());
        }
        s.credential = cred.id;
        self.write("page-sessions.json", &doc)
    }

    /// Records whether a passkey gave PRF output when asked, by its short id. What it just did
    /// outranks what the browser said when it was made, or a passkey that only claims to would be
    /// offered again and again.
    pub(super) fn set_prf(&self, passkey: &str, gives: bool) -> Result<()> {
        let _l = self.lock()?;
        let mut doc = self.read::<Creds>("passkeys.json")?;
        let Some(c) = doc.credentials.iter_mut().find(|c| short(&c.id) == passkey) else {
            return Ok(());
        };
        if c.prf == Some(gives) {
            return Ok(());
        }
        c.prf = Some(gives);
        self.write("passkeys.json", &doc)
    }

    pub(crate) fn public_list(&self) -> Result<Vec<Value>> {
        Ok(self
            .credentials()?
            .iter()
            .map(|c| {
                json!({"id": short(&c.id), "label": c.label, "name": plain_name(&c.label, &c.user_agent), "login": c.login, "rp_id": c.rp_id,
                    "created": c.created, "last_used": c.last_used, "prf": c.prf})
            })
            .collect())
    }
}

/// The device a browser says it runs on, and its own name.
pub(super) fn device_name(user_agent: &str) -> String {
    let find = |names: &[(&str, &'static str)]| {
        names
            .iter()
            .find(|(k, _)| user_agent.contains(k))
            .map(|(_, v)| *v)
    };
    let device = if user_agent.contains("Android") && !user_agent.contains("Mobile") {
        "Android tablet"
    } else {
        find(&[
            ("iPhone", "iPhone"),
            ("iPad", "iPad"),
            ("Android", "Android phone"),
            ("Macintosh", "Mac"),
            ("Windows", "Windows PC"),
            ("CrOS", "Chromebook"),
            ("Linux", "Linux computer"),
        ])
        .unwrap_or("Unnamed device")
    };
    let browser = find(&[
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    browser.map_or_else(|| device.to_string(), |b| format!("{device}, {b}"))
}

/// The label the person gave, or a readable name where the browser's own text was kept as one.
fn plain_name(label: &str, user_agent: &str) -> String {
    let machine = [
        "Mozilla/",
        "Linux x86",
        "Linux arm",
        "Linux aarch",
        "Win32",
        "MacIntel",
    ]
    .iter()
    .any(|p| label.starts_with(p));
    if label.is_empty() || machine {
        device_name(user_agent)
    } else {
        label.to_string()
    }
}

/// What a session is kept under: its token's hash, never the token.
pub(super) fn session_key(token: &str) -> String {
    hash_hex(token)
}

pub(crate) fn short(id: &str) -> String {
    id.chars().take(12).collect()
}

pub(super) struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = flock(&self.0, libc::LOCK_UN);
    }
}

fn flock(f: &File, op: libc::c_int) -> Result<()> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: the descriptor belongs to `f`, which outlives the call.
    let rc = unsafe { libc::flock(f.as_raw_fd(), op) };
    if rc == 0 {
        Ok(())
    } else {
        err(format!(
            "can't lock the passkey files: {}",
            std::io::Error::last_os_error()
        ))
    }
}

pub(crate) fn random(n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0u8; n];
    openssl::rand::rand_bytes(&mut b).map_err(|e| AuthError(format!("no randomness: {e}")))?;
    Ok(b)
}

pub(crate) fn b64u(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn hash_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn normal_code(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Constant-time equality; lengths are not secret here.
pub(crate) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && openssl::memcmp::eq(a, b)
}

/// The CSRF token for a session: derived from the cookie, so only a page that holds the cookie
/// and can read same-origin responses learns it.
pub(crate) fn csrf_for(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"podio-page-csrf\0");
    h.update(token.as_bytes());
    b64u(&h.finalize())
}

pub(crate) fn cookie_token(header: Option<&str>) -> Option<String> {
    header?.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k == COOKIE && !v.is_empty()).then(|| v.to_string())
    })
}

pub(crate) fn set_cookie(token: &str, max_age: i64) -> String {
    format!("{COOKIE}={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={max_age}")
}

enum Pending {
    Register(Box<PasskeyRegistration>),
    Login(Box<PasskeyAuthentication>),
    StepUp(Box<PasskeyAuthentication>, Box<Bound>),
}

/// What a step-up was issued for: the session (its token's hash), the action's path and the
/// action's exact body, which names the card id and, for approve, the head.
struct Bound {
    session: String,
    path: String,
    body: Value,
    /// The signed core the challenge is the hash of (spec/page.md, Signed page actions).
    core: Value,
}

struct Attempt {
    pending: Pending,
    site: Site,
    login: String,
    expires: Instant,
}

/// Sign-in attempts in flight: in memory, single use, two minutes. A full table, or a login over
/// its share, drops the oldest attempt, so a flood can't keep a real sign-in out.
#[derive(Default)]
pub(crate) struct Attempts {
    map: Mutex<HashMap<String, Attempt>>,
}

impl std::fmt::Debug for Attempts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Attempts")
    }
}

impl Attempts {
    fn put(&self, pending: Pending, site: &Site, login: &str) -> Result<String> {
        let id = b64u(&random(18)?);
        let mut m = self
            .map
            .lock()
            .map_err(|_| AuthError("sign-in state is poisoned".into()))?;
        let now = Instant::now();
        m.retain(|_, a| a.expires > now);
        let oldest = |m: &HashMap<String, Attempt>, login: Option<&str>| {
            m.iter()
                .filter(|(_, a)| login.is_none_or(|l| a.login == l))
                .min_by_key(|(_, a)| a.expires)
                .map(|(k, _)| k.clone())
        };
        while m.values().filter(|a| a.login == login).count() >= MAX_PENDING_PER_LOGIN {
            let Some(k) = oldest(&m, Some(login)) else {
                break;
            };
            m.remove(&k);
        }
        while m.len() >= MAX_PENDING {
            let Some(k) = oldest(&m, None) else { break };
            m.remove(&k);
        }
        m.insert(
            id.clone(),
            Attempt {
                pending,
                site: site.clone(),
                login: login.to_string(),
                expires: now + CHALLENGE_TTL,
            },
        );
        Ok(id)
    }

    fn take(&self, id: &str, site: &Site, login: &str) -> Result<Pending> {
        let a = self
            .map
            .lock()
            .map_err(|_| AuthError("sign-in state is poisoned".into()))?
            .remove(id);
        let Some(a) = a else {
            return err("unknown or already used sign-in attempt; try again");
        };
        if a.expires <= Instant::now() {
            return err("the sign-in attempt expired; try again");
        }
        if a.site != *site || a.login != login {
            return err("the sign-in attempt was started for another page or account");
        }
        Ok(a.pending)
    }
}

/// Asks for a discoverable passkey, which `webauthn-rs` discourages: Android makes a key bound to the
/// device otherwise, and those have no PRF. Android also offers its password manager only when the
/// page names a platform passkey, and doesn't know credential protection. `webauthn-rs` never checks
/// any of this in the answer.
fn discoverable(ccr: &mut CreationChallengeResponse, android: bool) {
    let pk = &mut ccr.public_key;
    if let Some(sel) = pk.authenticator_selection.as_mut() {
        sel.resident_key = Some(ResidentKeyRequirement::Required);
        sel.require_resident_key = true;
        if android {
            sel.authenticator_attachment = Some(AuthenticatorAttachment::Platform);
        }
    }
    if let Some(ext) = pk.extensions.as_mut().filter(|_| android) {
        ext.cred_protect = None;
    }
}

/// Replaces the random challenge `webauthn-rs` made with `challenge`, in what the browser gets and
/// in the state the answer is checked against. The library exposes the state only through serde.
fn with_challenge(
    rcr: RequestChallengeResponse,
    state: PasskeyAuthentication,
    challenge: &[u8],
) -> Result<(RequestChallengeResponse, PasskeyAuthentication)> {
    let text = Value::String(b64u(challenge));
    let swap = |mut v: Value, at: &[&str]| -> Result<Value> {
        let mut slot = &mut v;
        for k in at {
            slot = slot
                .get_mut(*k)
                .ok_or_else(|| AuthError(format!("no {k} in the challenge state")))?;
        }
        if !slot.is_string() {
            return err("the challenge state changed shape");
        }
        *slot = text.clone();
        Ok(v)
    };
    let ser = |e: serde_json::Error| AuthError(format!("can't set the challenge: {e}"));
    let rcr = swap(
        serde_json::to_value(rcr).map_err(ser)?,
        &["publicKey", "challenge"],
    )?;
    let state = swap(
        serde_json::to_value(state).map_err(ser)?,
        &["ast", "challenge"],
    )?;
    Ok((
        serde_json::from_value(rcr).map_err(ser)?,
        serde_json::from_value(state).map_err(ser)?,
    ))
}

fn user_id(login: &str) -> Uuid {
    let d = Sha256::digest(format!("podio:{login}").as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&d[..16]);
    Uuid::from_bytes(b)
}

/// The stored signature counter, which `webauthn-rs` exposes only through serde.
fn counter(p: &Passkey) -> Result<u32> {
    let v = serde_json::to_value(p).map_err(|e| AuthError(e.to_string()))?;
    v["cred"]["counter"]
        .as_u64()
        .and_then(|c| u32::try_from(c).ok())
        .ok_or_else(|| AuthError("the passkey has no counter".into()))
}

fn cred_key(p: &Passkey) -> Result<String> {
    match serde_json::to_value(p.cred_id()).map_err(|e| AuthError(e.to_string()))? {
        Value::String(s) => Ok(s),
        _ => err("credential id is not text"),
    }
}

/// The passkey service for one server.
#[derive(Debug)]
pub(crate) struct Auth {
    pub files: Files,
    pub github: super::github_app::Flows,
    pub unlocked: super::github_app::Unlocked,
    attempts: Attempts,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RegisterBody {
    pub attempt: String,
    pub credential: RegisterPublicKeyCredential,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    /// Whether the browser says the new passkey gives PRF output.
    #[serde(default)]
    pub prf: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct LoginBody {
    pub attempt: String,
    pub credential: PublicKeyCredential,
}

/// The `stepup` field of an action: an assertion over a challenge from `/auth/stepup/options`.
pub(crate) type StepUpBody = LoginBody;

/// A verified step-up: the passkey that made it, as its short id, and for one taken inside a
/// window, when the window's own step-up was made.
#[derive(Debug, Clone)]
pub(crate) struct StepUp {
    pub credential: String,
    pub window_at: Option<i64>,
    /// For a fresh step-up: the core its challenge signed, and the assertion as sent.
    pub signed: Option<(Value, Value)>,
}

impl StepUp {
    pub(crate) fn auth(&self) -> &'static str {
        if self.window_at.is_some() {
            WINDOW_AUTH
        } else {
            STEP_UP_AUTH
        }
    }

    pub(crate) fn at(&self) -> Option<String> {
        self.window_at.map(crate::records::clock::iso)
    }

    /// The payload with how the person was checked: `auth`, `stepup_passkey` and, for a window,
    /// `stepup_at`.
    pub(crate) fn stamped(&self, mut payload: Value) -> Value {
        payload["auth"] = json!(self.auth());
        payload["stepup_passkey"] = json!(self.credential);
        if let Some(at) = self.at() {
            payload["stepup_at"] = json!(at);
        }
        payload
    }
}

/// The action a step-up is for: its path and its exact body, without `stepup`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Target<'a> {
    pub path: &'a str,
    pub body: &'a Value,
}

pub(crate) fn needs_step_up(path: &str) -> bool {
    STEP_UP_PATHS.contains(&path)
}

fn takes_step_up(path: &str) -> bool {
    needs_step_up(path)
        || path == REMOVE
        || STEP_UP_SOME.contains(&path)
        || GITHUB_STEP_UP.contains(&path)
}

pub(crate) struct Registered {
    pub cred: Cred,
    pub first: bool,
}

impl Auth {
    pub(crate) fn new(files: Files) -> Auth {
        Auth {
            files,
            github: super::github_app::Flows::default(),
            unlocked: super::github_app::Unlocked::default(),
            attempts: Attempts::default(),
        }
    }

    pub(crate) fn needs_code(&self, now: i64) -> Result<(bool, bool)> {
        let empty = self.files.credentials()?.is_empty();
        Ok((empty, empty && self.files.enroll_pending(now)))
    }

    pub(crate) fn register_options(
        &self,
        site: &Site,
        login: &str,
        has_session: bool,
        android: bool,
        now: i64,
    ) -> Result<(String, CreationChallengeResponse)> {
        let creds = self.files.credentials()?;
        if creds.is_empty() {
            if !self.files.enroll_pending(now) {
                return err("no passkey is set up yet: run `podio page passkeys --enroll-code` on the machine and enter the code it prints");
            }
        } else if !has_session {
            return err("a passkey exists: sign in with it before adding another");
        }
        // A device that holds an excluded passkey refuses to make another, so one that can't lock
        // the GitHub sign-in must not stand in the way of one that can.
        let exclude = creds
            .iter()
            .filter(|c| c.prf == Some(true))
            .map(|c| c.passkey.cred_id().clone())
            .collect();
        // A device keeps one discoverable passkey per user handle: a later one gets a handle of its
        // own, or it would replace the first.
        let handle = if creds.is_empty() {
            user_id(login)
        } else {
            let mut b = [0u8; 16];
            b.copy_from_slice(&random(16)?);
            Uuid::from_bytes(b)
        };
        let (mut ccr, state) = site
            .webauthn()?
            .start_passkey_registration(handle, login, login, Some(exclude))
            .map_err(|e| AuthError(format!("can't start enrollment: {e}")))?;
        discoverable(&mut ccr, android);
        let id = self
            .attempts
            .put(Pending::Register(Box::new(state)), site, login)?;
        Ok((id, ccr))
    }

    pub(crate) fn register(
        &self,
        body: &RegisterBody,
        site: &Site,
        login: &str,
        has_session: bool,
        user_agent: &str,
        now: i64,
    ) -> Result<Registered> {
        let Pending::Register(state) = self.attempts.take(&body.attempt, site, login)? else {
            return err("the sign-in attempt was started for another step");
        };
        let passkey = site
            .webauthn()?
            .finish_passkey_registration(&body.credential, &state)
            .map_err(|e| AuthError(format!("the passkey was refused: {e}")))?;
        let id = cred_key(&passkey)?;
        let _l = self.files.lock()?;
        let mut doc = self.files.read::<Creds>("passkeys.json")?;
        let first = doc.credentials.is_empty();
        if first {
            let code = body.code.as_deref().unwrap_or_default();
            if !self.files.take_enroll_code(code, now)? {
                return err("wrong or expired enrollment code: run `podio page passkeys --enroll-code` for a new one");
            }
        } else if !has_session {
            return err("a passkey exists: sign in with it before adding another");
        }
        if doc.credentials.iter().any(|c| c.id == id) {
            return err("this passkey is already registered");
        }
        let label: String = body
            .label
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .unwrap_or(user_agent)
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect();
        let cred = Cred {
            id,
            passkey,
            login: login.to_string(),
            rp_id: site.rp_id.clone(),
            label: if label.is_empty() {
                "passkey".into()
            } else {
                label
            },
            user_agent: user_agent.chars().take(300).collect(),
            created: crate::records::clock::iso(now),
            last_used: None,
            prf: Some(body.prf),
        };
        doc.credentials.push(cred.clone());
        self.files.write("passkeys.json", &doc)?;
        Ok(Registered { cred, first })
    }

    /// The passkeys a step-up for `path` may use: for the GitHub steps the ones that give PRF
    /// output, or those not asked yet while none is known to, and for what runs as the person
    /// `opens`, the ones that open their GitHub sign-in. The browser would otherwise be free to
    /// pick an older passkey of the same device.
    fn step_up_keys(
        &self,
        site: &Site,
        login: &str,
        path: &str,
        opens: &[String],
    ) -> Result<Vec<Cred>> {
        let mine: Vec<Cred> = self
            .files
            .credentials()?
            .into_iter()
            .filter(|c| c.login == login && c.rp_id == site.rp_id)
            .collect();
        let only = |f: &dyn Fn(&Cred) -> bool| -> Vec<Cred> {
            mine.iter().filter(|c| f(c)).cloned().collect()
        };
        let opening = only(&|c| opens.iter().any(|k| *k == short(&c.id)));
        if !opening.is_empty() {
            return Ok(opening);
        }
        if !GITHUB_STEP_UP.contains(&path) {
            return Ok(mine);
        }
        let locks = only(&|c| c.prf == Some(true));
        if !locks.is_empty() {
            return Ok(locks);
        }
        let untried = only(&|c| c.prf.is_none());
        if untried.is_empty() && !mine.is_empty() {
            return err(OLDER_PASSKEY);
        }
        Ok(untried)
    }

    fn assertion_options(
        &self,
        site: &Site,
        login: &str,
        keys: Option<Vec<Cred>>,
    ) -> Result<(RequestChallengeResponse, PasskeyAuthentication)> {
        let keys = match keys {
            Some(k) => k,
            None => self.files.credentials()?,
        };
        let mine: Vec<Passkey> = keys
            .into_iter()
            .filter(|c| c.login == login && c.rp_id == site.rp_id)
            .map(|c| c.passkey)
            .collect();
        if mine.is_empty() {
            return err(format!("no passkey for {login} on {}", site.rp_id));
        }
        site.webauthn()?
            .start_passkey_authentication(&mine)
            .map_err(|e| AuthError(format!("can't start sign-in: {e}")))
    }

    pub(crate) fn login_options(
        &self,
        site: &Site,
        login: &str,
    ) -> Result<(String, RequestChallengeResponse)> {
        let (rcr, state) = self.assertion_options(site, login, None)?;
        let id = self
            .attempts
            .put(Pending::Login(Box::new(state)), site, login)?;
        Ok((id, rcr))
    }

    /// A challenge for one action: single use, two minutes, only for this session, path and body.
    /// The challenge is the hash of the action's signed core, so the passkey signs the action.
    #[expect(
        clippy::too_many_arguments,
        reason = "what the challenge is bound to, each part from the caller"
    )]
    pub(crate) fn step_up_options(
        &self,
        site: &Site,
        login: &str,
        token: &str,
        target: Target<'_>,
        scope: &str,
        opens: &[String],
        now: i64,
    ) -> Result<(String, RequestChallengeResponse)> {
        let Target { path, body: action } = target;
        if !takes_step_up(path) {
            return err("this action takes no step-up");
        }
        if !action.is_object() {
            return err("a step-up names the card it acts on");
        }
        let names = |k: &str| {
            action
                .get(k)
                .and_then(Value::as_str)
                .is_some_and(|v| !v.is_empty())
        };
        if path == SECURITY_SET {
            if !names("key") {
                return err("a step-up names the setting it changes");
            }
        } else if path == REMOVE {
            if !names("id") {
                return err("a step-up names the passkey it removes");
            }
        } else if !GITHUB_STEP_UP.contains(&path) && !names("card") {
            return err("a step-up names the card it acts on");
        }
        let keys = self.step_up_keys(site, login, path, opens)?;
        let (rcr, state) = self.assertion_options(site, login, Some(keys))?;
        let nonce = super::envelope::nonce().map_err(AuthError)?;
        let at = crate::records::clock::iso(now);
        let origin = site.origin_text();
        let core = super::envelope::Core {
            scope,
            kind: path.trim_start_matches('/'),
            login,
            origin: &origin,
            at: &at,
            nonce: &nonce,
            action,
        }
        .value();
        let challenge = super::envelope::challenge(&core).map_err(AuthError)?;
        let (rcr, state) = with_challenge(rcr, state, &challenge)?;
        let bound = Bound {
            session: hash_hex(token),
            path: path.to_string(),
            body: action.clone(),
            core,
        };
        let id = self.attempts.put(
            Pending::StepUp(Box::new(state), Box::new(bound)),
            site,
            login,
        )?;
        Ok((id, rcr))
    }

    /// Checks the step-up sent with an action: issued for this session, path and exact body, not
    /// used before, not expired, and signed with user verification by one of the login's passkeys.
    pub(crate) fn step_up(
        &self,
        body: &StepUpBody,
        site: &Site,
        login: &str,
        token: &str,
        target: Target<'_>,
        now: i64,
    ) -> Result<StepUp> {
        let Target { path, body: action } = target;
        let Pending::StepUp(state, bound) = self.attempts.take(&body.attempt, site, login)? else {
            return err("the sign-in attempt was started for another step");
        };
        if !same(bound.session.as_bytes(), hash_hex(token).as_bytes())
            || bound.path != path
            || bound.body != *action
        {
            return err("this passkey check was made for another action, card or session");
        }
        let id = self.verify(&state, &body.credential, site, login, now)?;
        Ok(StepUp {
            credential: short(&id),
            window_at: None,
            signed: Some((bound.core, super::envelope::assertion_of(&body.credential))),
        })
    }

    /// Verifies an assertion and records its use; returns the passkey's id. The counter is checked
    /// again under the lock, against the file, since another assertion may have landed meanwhile.
    fn verify(
        &self,
        state: &PasskeyAuthentication,
        credential: &PublicKeyCredential,
        site: &Site,
        login: &str,
        now: i64,
    ) -> Result<String> {
        let res = site
            .webauthn()?
            .finish_passkey_authentication(credential, state)
            .map_err(|e| AuthError(format!("sign-in refused: {e}")))?;
        let _l = self.files.lock()?;
        let mut doc = self.files.read::<Creds>("passkeys.json")?;
        let Some(cred) = doc
            .credentials
            .iter_mut()
            .find(|c| c.passkey.cred_id() == res.cred_id())
        else {
            return err("unknown passkey");
        };
        if cred.login != login || cred.rp_id != site.rp_id {
            return err("this passkey belongs to another account or page");
        }
        let stored = counter(&cred.passkey)?;
        if (res.counter() > 0 || stored > 0) && res.counter() <= stored {
            return err("the passkey's counter went backwards; it may be cloned");
        }
        cred.passkey.update_credential(&res);
        cred.last_used = Some(crate::records::clock::iso(now));
        let id = cred.id.clone();
        self.files.write("passkeys.json", &doc)?;
        Ok(id)
    }

    /// Verifies a sign-in and opens a session, with a step-up window of `window` seconds when
    /// `page.stepup_ttl` allows one; returns the cookie token, its expiry and the
    /// passkey's short id.
    pub(crate) fn login(
        &self,
        body: &LoginBody,
        site: &Site,
        login: &str,
        now: i64,
        ttl: i64,
        window: Option<i64>,
    ) -> Result<(String, i64, String)> {
        let Pending::Login(state) = self.attempts.take(&body.attempt, site, login)? else {
            return err("the sign-in attempt was started for another step");
        };
        let id = self.verify(&state, &body.credential, site, login, now)?;
        let _l = self.files.lock()?;
        let (token, expires) = self.files.mint_session(login, &id, now, ttl, window)?;
        Ok((token, expires, short(&id)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use webauthn_authenticator_rs::softpasskey::SoftPasskey;
    use webauthn_authenticator_rs::WebauthnAuthenticator;

    const ORIGIN: &str = "https://page.example.ts.net";

    fn enrolled() -> (Auth, Site, WebauthnAuthenticator<SoftPasskey>, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "podio-auth-test-{}-{}",
            std::process::id(),
            b64u(&random(6).unwrap())
        ));
        let auth = Auth::new(Files {
            dir: dir.clone(),
            scope: None,
        });
        let site = Site {
            rp_id: "page.example.ts.net".into(),
            origin: Url::parse(ORIGIN).unwrap(),
        };
        let code = auth.files.new_enroll_code(0).unwrap();
        let (attempt, mut ccr) = auth.register_options(&site, "me", false, false, 0).unwrap();
        let mut key = WebauthnAuthenticator::new(SoftPasskey::new(true));
        // The software key makes no discoverable passkey; the server doesn't check that it is one.
        let sel = ccr.public_key.authenticator_selection.as_mut().unwrap();
        sel.require_resident_key = false;
        let credential = key
            .do_registration(Url::parse(ORIGIN).unwrap(), ccr)
            .unwrap();
        let body = RegisterBody {
            attempt,
            credential,
            label: None,
            code: Some(code),
            prf: false,
        };
        auth.register(&body, &site, "me", false, "test", 0).unwrap();
        (auth, site, key, dir)
    }

    fn sign(
        key: &mut WebauthnAuthenticator<SoftPasskey>,
        attempt: String,
        rcr: RequestChallengeResponse,
    ) -> StepUpBody {
        let credential = key
            .do_authentication(Url::parse(ORIGIN).unwrap(), rcr)
            .unwrap();
        StepUpBody {
            attempt,
            credential,
        }
    }

    #[test]
    fn a_name_the_person_gave_is_kept_and_a_browsers_is_made_readable() {
        let ua =
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/140.0.0.0 Safari/537.36";
        for given in ["Linux computer, Chrome 2", "Linux box", "My phone"] {
            assert_eq!(plain_name(given, ua), given);
        }
        for made in ["Linux x86_64", "", ua] {
            assert_eq!(plain_name(made, ua), "Linux computer, Chrome");
        }
    }

    #[test]
    fn an_expired_step_up_is_refused_and_a_fresh_one_passes() {
        let (auth, site, mut key, dir) = enrolled();
        let action = json!({"subject": "pr:o/r#7", "head": "a", "card": "pr:o/r#7@a"});

        let (attempt, rcr) = auth
            .step_up_options(
                &site,
                "me",
                "tok",
                Target {
                    path: "/approve",
                    body: &action,
                },
                "s",
                &[],
                0,
            )
            .unwrap();
        auth.attempts
            .map
            .lock()
            .unwrap()
            .get_mut(&attempt)
            .unwrap()
            .expires = Instant::now();
        let body = sign(&mut key, attempt, rcr);
        let e = auth
            .step_up(
                &body,
                &site,
                "me",
                "tok",
                Target {
                    path: "/approve",
                    body: &action,
                },
                0,
            )
            .unwrap_err();
        assert!(e.0.contains("expired"), "{e}");

        let (attempt, rcr) = auth
            .step_up_options(
                &site,
                "me",
                "tok",
                Target {
                    path: "/approve",
                    body: &action,
                },
                "s",
                &[],
                0,
            )
            .unwrap();
        let body = sign(&mut key, attempt, rcr);
        let ok = auth.step_up(
            &body,
            &site,
            "me",
            "tok",
            Target {
                path: "/approve",
                body: &action,
            },
            0,
        );
        assert!(ok.is_ok(), "{:?}", ok.err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_sign_in_attempt_is_not_a_step_up_and_a_step_up_opens_no_session() {
        let (auth, site, mut key, dir) = enrolled();
        let action = json!({"id": 5, "card": "todo:5@v"});

        let (attempt, rcr) = auth.login_options(&site, "me").unwrap();
        let body = sign(&mut key, attempt, rcr);
        assert!(auth
            .step_up(
                &body,
                &site,
                "me",
                "tok",
                Target {
                    path: "/accept",
                    body: &action
                },
                0
            )
            .is_err());

        let (attempt, rcr) = auth
            .step_up_options(
                &site,
                "me",
                "tok",
                Target {
                    path: "/accept",
                    body: &action,
                },
                "s",
                &[],
                0,
            )
            .unwrap();
        let body = sign(&mut key, attempt, rcr);
        assert!(auth.login(&body, &site, "me", 0, 60, None).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_step_up_signs_the_action_and_anyone_can_check_it() {
        use super::super::envelope;
        let (auth, site, mut key, dir) = enrolled();
        let action = json!({"subject": "pr:o/r#7", "head": "a", "card": "pr:o/r#7@a"});
        let target = Target {
            path: "/approve",
            body: &action,
        };
        let (attempt, rcr) = auth
            .step_up_options(&site, "me", "tok", target, "s", &[], 0)
            .unwrap();
        let body = sign(&mut key, attempt, rcr);
        let su = auth.step_up(&body, &site, "me", "tok", target, 0).unwrap();
        let (core, assertion) = su.signed.expect("a fresh step-up is signed");
        assert_eq!(core["kind"], "approve");
        assert_eq!(core["action"], action);
        assert_eq!(core["origin"], ORIGIN);

        let page = envelope::PageKey::load_or_create(&dir).unwrap();
        let public_dir = dir.join("public");
        let passkeys = auth.files.public_passkeys().unwrap();
        envelope::publish(&public_dir, Some(&page), &passkeys).unwrap();
        let public = envelope::read_public(&public_dir);
        let env = envelope::envelope(&core, page.sign(&core).unwrap(), Some(assertion.clone()));
        assert_eq!(envelope::check_page(&env, &public), "ok");
        assert_eq!(envelope::check_assertion(&env, &public), "ok");

        // Changing the action breaks both signatures, even when the page re-signs the change.
        let mut changed = core.clone();
        changed["action"]["head"] = json!("b");
        let env = envelope::envelope(
            &changed,
            page.sign(&changed).unwrap(),
            Some(assertion.clone()),
        );
        assert_eq!(envelope::check_page(&env, &public), "ok");
        assert_eq!(envelope::check_assertion(&env, &public), "bad");
        // The same assertion claimed for another login is bad.
        let mut other = core;
        other["login"] = json!("you");
        let env = envelope::envelope(&other, page.sign(&other).unwrap(), Some(assertion));
        assert_eq!(envelope::check_assertion(&env, &public), "bad");

        // A removed passkey stays published, so what it signed still checks.
        auth.files
            .write("passkeys.json", &Creds::default())
            .unwrap();
        envelope::publish(
            &public_dir,
            Some(&page),
            &auth.files.public_passkeys().unwrap(),
        )
        .unwrap();
        assert_eq!(envelope::read_public(&public_dir).passkeys.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_step_up_needs_a_step_up_path_and_a_card() {
        let (auth, site, _key, dir) = enrolled();
        assert!(auth
            .step_up_options(
                &site,
                "me",
                "tok",
                Target {
                    path: "/todo",
                    body: &json!({"card": "c"})
                },
                "s",
                &[],
                0,
            )
            .is_err());
        assert!(auth
            .step_up_options(
                &site,
                "me",
                "tok",
                Target {
                    path: "/accept",
                    body: &json!({"id": 5})
                },
                "s",
                &[],
                0,
            )
            .is_err());
        assert!(auth
            .step_up_options(
                &site,
                "you",
                "tok",
                Target {
                    path: "/accept",
                    body: &json!({"card": "c"})
                },
                "s",
                &[],
                0,
            )
            .is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_security_step_up_names_the_setting_not_a_card() {
        let (auth, site, _key, dir) = enrolled();
        let ask = |body: Value| {
            auth.step_up_options(
                &site,
                "me",
                "tok",
                Target {
                    path: SECURITY_SET,
                    body: &body,
                },
                "s",
                &[],
                0,
            )
        };
        assert!(ask(json!({"key": "page_auth", "value": "off"})).is_ok());
        assert!(ask(json!({"value": "off", "card": "c"})).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_passkey_is_discoverable_and_android_is_told_where_to_keep_it() {
        let (auth, site, _, dir) = enrolled();
        let ask = |android| {
            let (_, ccr) = auth
                .register_options(&site, "me", true, android, 0)
                .unwrap();
            serde_json::to_value(ccr).unwrap()["publicKey"].clone()
        };
        for android in [false, true] {
            let pk = ask(android);
            let sel = &pk["authenticatorSelection"];
            assert_eq!(sel["residentKey"], "required", "{pk}");
            assert_eq!(sel["requireResidentKey"], true, "{pk}");
            assert_eq!(
                sel["authenticatorAttachment"] == "platform",
                android,
                "{pk}"
            );
            assert_eq!(
                pk["extensions"]["credentialProtectionPolicy"].is_null(),
                android,
                "{pk}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
