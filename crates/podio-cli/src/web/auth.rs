//! Passkey (`WebAuthn`) sign-in for the page servers on this machine: one credential file and one
//! session file in the page's state directory (`~/.config/podio` unless set), shared by every
//! scope's page, so a passkey enrolled on one page signs in to all of them (the rpId is the host
//! name, and cookies ignore ports).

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
    CreationChallengeResponse, Passkey, PasskeyAuthentication, PasskeyRegistration,
    PublicKeyCredential, RegisterPublicKeyCredential, RequestChallengeResponse, Url, Uuid,
    Webauthn, WebauthnBuilder,
};

pub(crate) const COOKIE: &str = "__Host-podio_session";
/// Actions that need a fresh passkey assertion bound to the request, on top of the session.
pub(crate) const STEP_UP_PATHS: &[&str] = &["/accept", "/approve", "/apply"];
/// The same while the page signs its actions: an answer steers agents, so it takes one too.
pub(crate) const SIGNED_STEP_UP_PATHS: &[&str] = &["/accept", "/approve", "/apply", "/answer"];
/// The `auth` stamp of an action taken with a step-up.
pub(crate) const STEP_UP_AUTH: &str = "passkey+stepup";
const CHALLENGE_TTL: Duration = Duration::from_secs(120);
const MAX_PENDING: usize = 256;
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
}

impl Files {
    pub(crate) fn from_env() -> Result<Files> {
        super::envelope::state_dir(None)
            .map(Files::at)
            .map_err(AuthError)
    }

    pub(crate) fn at(dir: PathBuf) -> Files {
        Files { dir }
    }

    /// The page's signing key, created on first use, with the public keys written beside it.
    pub(crate) fn page_key(&self) -> Result<super::envelope::PageKey> {
        let key = super::envelope::PageKey::load_or_create(&self.dir).map_err(AuthError)?;
        super::envelope::export(&self.dir, &key, &self.credentials()?).map_err(AuthError)?;
        Ok(key)
    }

    /// Rewrites the public passkey list after a change, once the page has started signing.
    pub(crate) fn refresh_public(&self) {
        if !super::envelope::public_dir(&self.dir).is_dir() {
            return;
        }
        if let Err(e) = self.page_key() {
            eprintln!("podio: can't update the page's public keys: {e}");
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn lock(&self) -> Result<Lock> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| AuthError(format!("can't create {}: {e}", self.dir.display())))?;
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.path(".passkeys.lock"))
            .map_err(|e| AuthError(format!("can't open the passkey lock: {e}")))?;
        flock(&f, libc::LOCK_EX)?;
        Ok(Lock(f))
    }

    fn read<T: Default + for<'de> Deserialize<'de>>(&self, name: &str) -> Result<T> {
        let p = self.path(name);
        match std::fs::read_to_string(&p) {
            Ok(t) => serde_json::from_str(&t)
                .map_err(|e| AuthError(format!("{} is not valid: {e}", p.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => err(format!("can't read {}: {e}", p.display())),
        }
    }

    fn write<T: Serialize>(&self, name: &str, doc: &T) -> Result<()> {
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
        let (token, login) = (token?, login?);
        if token.is_empty() || token.len() > 200 || login.is_empty() {
            return None;
        }
        let s = self
            .read::<Sessions>("page-sessions.json")
            .ok()?
            .sessions
            .remove(&hash_hex(token))?;
        if s.expires <= now || !same(s.login.as_bytes(), login.as_bytes()) {
            return None;
        }
        let creds = self.credentials().ok()?;
        creds
            .iter()
            .any(|c| c.id == s.credential && c.login == s.login)
            .then_some(s)
    }

    fn mint_session(&self, login: &str, cred: &str, now: i64, ttl: i64) -> Result<(String, i64)> {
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
            },
        );
        self.write("page-sessions.json", &doc)?;
        Ok((token, now + ttl))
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
    /// session it opened. The last passkey goes only with a session, so no agent can drop it.
    pub(crate) fn remove(&self, id: &str, has_session: bool) -> Result<Cred> {
        let _l = self.lock()?;
        let mut doc = self.read::<Creds>("passkeys.json")?;
        if doc.credentials.len() == 1 && !has_session {
            return err("removing the last passkey leaves the page open to a new enrollment: remove it from the page with your passkey");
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
        self.write("passkeys.json", &doc)?;
        let mut s = self.read::<Sessions>("page-sessions.json")?;
        s.sessions.retain(|_, x| x.credential != gone.id);
        self.write("page-sessions.json", &s)?;
        Ok(gone)
    }

    pub(crate) fn public_list(&self) -> Result<Vec<Value>> {
        Ok(self
            .credentials()?
            .iter()
            .map(|c| {
                json!({"id": short(&c.id), "label": c.label, "login": c.login, "rp_id": c.rp_id,
                    "created": c.created, "last_used": c.last_used})
            })
            .collect())
    }
}

pub(crate) fn short(id: &str) -> String {
    id.chars().take(12).collect()
}

struct Lock(File);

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
/// action's exact body, which names the card id and, for approve, the head. While the page signs,
/// also the envelope whose hash is the challenge.
struct Bound {
    session: String,
    path: String,
    body: Value,
    envelope: Option<Value>,
}

struct Attempt {
    pending: Pending,
    site: Site,
    login: String,
    expires: Instant,
}

/// Sign-in attempts in flight: in memory, single use, two minutes.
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
        if m.len() >= MAX_PENDING {
            return err("too many sign-in attempts in flight; wait two minutes");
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
}

#[derive(Debug, Deserialize)]
pub(crate) struct LoginBody {
    pub attempt: String,
    pub credential: PublicKeyCredential,
}

/// The `stepup` field of an action: an assertion over a challenge from `/auth/stepup/options`.
pub(crate) type StepUpBody = LoginBody;

/// A verified step-up: the passkey that made it, as its short id, and, while the page signs, the
/// envelope it was bound to with the assertion added.
#[derive(Debug, Clone)]
pub(crate) struct StepUp {
    pub credential: String,
    pub envelope: Option<Value>,
}

/// The action a step-up is for: its path and its exact body, without `stepup`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Target<'a> {
    pub path: &'a str,
    pub body: &'a Value,
}

pub(crate) fn step_up_paths(signing: bool) -> &'static [&'static str] {
    if signing {
        SIGNED_STEP_UP_PATHS
    } else {
        STEP_UP_PATHS
    }
}

pub(crate) fn needs_step_up(path: &str, signing: bool) -> bool {
    step_up_paths(signing).contains(&path)
}

/// Sets the challenge an authentication expects; webauthn-rs only makes random ones.
fn bind_challenge(
    state: PasskeyAuthentication,
    challenge: &[u8; 32],
) -> Result<PasskeyAuthentication> {
    let mut v = serde_json::to_value(&state).map_err(|e| AuthError(e.to_string()))?;
    let Some(slot) = v.pointer_mut("/ast/challenge") else {
        return err("the passkey state has no challenge to bind");
    };
    *slot = json!(b64u(challenge));
    serde_json::from_value(v).map_err(|e| AuthError(format!("can't bind the challenge: {e}")))
}

pub(crate) struct Registered {
    pub cred: Cred,
    pub first: bool,
}

impl Auth {
    pub(crate) fn new(files: Files) -> Auth {
        Auth {
            files,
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
        let exclude = creds.iter().map(|c| c.passkey.cred_id().clone()).collect();
        let (ccr, state) = site
            .webauthn()?
            .start_passkey_registration(user_id(login), login, login, Some(exclude))
            .map_err(|e| AuthError(format!("can't start enrollment: {e}")))?;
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
        };
        doc.credentials.push(cred.clone());
        self.files.write("passkeys.json", &doc)?;
        Ok(Registered { cred, first })
    }

    fn assertion_options(
        &self,
        site: &Site,
        login: &str,
    ) -> Result<(RequestChallengeResponse, PasskeyAuthentication)> {
        let mine: Vec<Passkey> = self
            .files
            .credentials()?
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
        let (rcr, state) = self.assertion_options(site, login)?;
        let id = self
            .attempts
            .put(Pending::Login(Box::new(state)), site, login)?;
        Ok((id, rcr))
    }

    /// A challenge for one action: single use, two minutes, only for this session, path and body.
    /// With an envelope the challenge is its hash, so the assertion signs that exact action.
    pub(crate) fn step_up_options(
        &self,
        site: &Site,
        login: &str,
        token: &str,
        target: Target<'_>,
        envelope: Option<Value>,
    ) -> Result<(String, RequestChallengeResponse)> {
        let Target { path, body: action } = target;
        if !needs_step_up(path, envelope.is_some()) {
            return err("this action takes no step-up");
        }
        if !action.is_object()
            || action
                .get("card")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            return err("a step-up names the card it acts on");
        }
        let (mut rcr, mut state) = self.assertion_options(site, login)?;
        if let Some(env) = &envelope {
            if env.get("action") != Some(action) || env.get("login") != Some(&json!(login)) {
                return err("the envelope is for another action");
            }
            let digest = super::envelope::challenge(env).map_err(AuthError)?;
            state = bind_challenge(state, &digest)?;
            rcr.public_key.challenge = digest.to_vec().into();
        }
        let bound = Bound {
            session: hash_hex(token),
            path: path.to_string(),
            body: action.clone(),
            envelope,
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
        let envelope = bound.envelope.map(|mut env| {
            env["assertion"] = super::envelope::assertion_of(&body.credential);
            env
        });
        Ok(StepUp {
            credential: short(&id),
            envelope,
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

    /// Verifies a sign-in and opens a session; returns the cookie token and its expiry.
    pub(crate) fn login(
        &self,
        body: &LoginBody,
        site: &Site,
        login: &str,
        now: i64,
        ttl: i64,
    ) -> Result<(String, i64)> {
        let Pending::Login(state) = self.attempts.take(&body.attempt, site, login)? else {
            return err("the sign-in attempt was started for another step");
        };
        let id = self.verify(&state, &body.credential, site, login, now)?;
        let _l = self.files.lock()?;
        self.files.mint_session(login, &id, now, ttl)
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
        let auth = Auth::new(Files { dir: dir.clone() });
        let site = Site {
            rp_id: "page.example.ts.net".into(),
            origin: Url::parse(ORIGIN).unwrap(),
        };
        let code = auth.files.new_enroll_code(0).unwrap();
        let (attempt, ccr) = auth.register_options(&site, "me", false, 0).unwrap();
        let mut key = WebauthnAuthenticator::new(SoftPasskey::new(true));
        let credential = key
            .do_registration(Url::parse(ORIGIN).unwrap(), ccr)
            .unwrap();
        let body = RegisterBody {
            attempt,
            credential,
            label: None,
            code: Some(code),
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
                None,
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
                None,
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
                None,
            )
            .unwrap();
        let body = sign(&mut key, attempt, rcr);
        assert!(auth.login(&body, &site, "me", 0, 60).is_err());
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
                None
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
                None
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
                None
            )
            .is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_signed_step_up_signs_the_envelope_and_verifies_without_the_server() {
        use super::super::envelope;
        let (auth, site, mut key, dir) = enrolled();
        let action = json!({"id": "5", "reply": "yes", "card": "decision:5@v"});
        let target = Target {
            path: "/answer",
            body: &action,
        };
        assert!(
            auth.step_up_options(&site, "me", "tok", target, None)
                .is_err(),
            "an unsigned answer takes no step-up"
        );
        let env = envelope::new("t", "answer", "me", 0, &action).unwrap();
        let (attempt, rcr) = auth
            .step_up_options(&site, "me", "tok", target, Some(env.clone()))
            .unwrap();
        assert_eq!(
            rcr.public_key.challenge.as_slice(),
            envelope::challenge(&env).unwrap().as_slice(),
            "the challenge is the action's hash"
        );
        let body = sign(&mut key, attempt, rcr);
        let su = auth.step_up(&body, &site, "me", "tok", target, 0).unwrap();
        let mut signed = su.envelope.unwrap();
        let page = auth.files.page_key().unwrap();
        page.sign(&mut signed).unwrap();
        let keys = envelope::Keys::load(&envelope::public_dir(&dir)).unwrap();
        let ok = envelope::verify(&signed, &keys);
        assert!(ok.as_ref().is_ok_and(|c| c.credential.is_some()), "{ok:?}");

        let mut forged = signed.clone();
        forged["action"]["reply"] = json!("no");
        page.sign(&mut forged).unwrap();
        let e = envelope::verify(&forged, &keys).unwrap_err();
        assert!(
            e.contains("another action"),
            "the page key alone can't change an answer: {e}"
        );

        let mut other = keys;
        other.passkeys[0].login = "you".into();
        assert!(
            envelope::verify(&signed, &other).is_err(),
            "another login's passkey"
        );
        other.passkeys.clear();
        assert!(
            envelope::verify(&signed, &other).is_err(),
            "an unregistered passkey"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
