//! Passkey (`WebAuthn`) sign-in for the page servers on this machine: one credential file and one
//! session file under `~/.config/podio`, shared by every scope's page, so a passkey enrolled on one
//! page signs in to every page on the same host name (the rpId is the host name, and cookies
//! ignore ports). A session counts only on the rpId of the passkey that opened it.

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

pub(crate) const COOKIE: &str = "podio_session";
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
    /// The rpId the code enrolls on; None only for the machine's first passkey, on any rpId.
    #[serde(default)]
    rp_id: Option<String>,
}

impl Enroll {
    fn live(&self, now: i64) -> bool {
        self.expires > now && self.tries < ENROLL_TRIES
    }

    fn fits(&self, creds: &[Cred], rp_id: &str) -> bool {
        match &self.rp_id {
            None => creds.is_empty(),
            Some(r) => r == rp_id && !creds.iter().any(|c| c.rp_id == rp_id),
        }
    }
}

/// The files that hold credentials, sessions and the first-enrollment code.
#[derive(Debug, Clone)]
pub(crate) struct Files {
    dir: PathBuf,
}

impl Files {
    pub(crate) fn from_env() -> Result<Files> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .ok_or_else(|| AuthError("no HOME".into()))?;
        Ok(Files {
            dir: PathBuf::from(home).join(".config/podio"),
        })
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

    /// A one-time code that lets the first passkey enroll: the machine's first, on any rpId, or
    /// with `rp_id` the first on that host name, which a page moving to a new name needs since a
    /// session on its old name never counts there. It replaces any earlier code.
    pub(crate) fn new_enroll_code(&self, now: i64, rp_id: Option<&str>) -> Result<String> {
        let _l = self.lock()?;
        let creds = self.credentials()?;
        match rp_id {
            None if !creds.is_empty() => {
                return err("a passkey exists: add another from the page while signed in with it, or make a code for a new host name with --origin");
            }
            Some(r) if creds.iter().any(|c| c.rp_id == r) => {
                return err(format!(
                    "a passkey exists on {r}: add another from the page while signed in with it"
                ));
            }
            _ => {}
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
                rp_id: rp_id.map(str::to_string),
            },
        )?;
        Ok(code)
    }

    fn enroll_pending(&self, creds: &[Cred], rp_id: &str, now: i64) -> bool {
        self.read::<Option<Enroll>>("page-enroll.json")
            .ok()
            .flatten()
            .is_some_and(|e| e.live(now) && e.fits(creds, rp_id))
    }

    /// Spends one try of the code; true only for the right, live code made for this rpId, which
    /// is then used up.
    fn take_enroll_code(&self, code: &str, creds: &[Cred], rp_id: &str, now: i64) -> Result<bool> {
        let Some(mut e) = self.read::<Option<Enroll>>("page-enroll.json")? else {
            return Ok(false);
        };
        if !e.live(now) {
            let _ = std::fs::remove_file(self.path("page-enroll.json"));
            return Ok(false);
        }
        if !e.fits(creds, rp_id) {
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

    /// The live session a cookie names, for this login on this rpId: a cookie from the page's old
    /// host name, where other servers may have seen it, opens nothing on the new one.
    pub(crate) fn session_of(
        &self,
        token: Option<&str>,
        login: Option<&str>,
        rp_id: &str,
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
            .any(|c| c.id == s.credential && c.login == s.login && c.rp_id == rp_id)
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

fn user_id(login: &str) -> Uuid {
    let d = Sha256::digest(format!("podio:{login}").as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&d[..16]);
    Uuid::from_bytes(b)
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

    /// Whether this rpId has no passkey yet, and whether a code that enrolls one is pending.
    pub(crate) fn needs_code(&self, site: &Site, now: i64) -> Result<(bool, bool)> {
        let creds = self.files.credentials()?;
        let first = !creds.iter().any(|c| c.rp_id == site.rp_id);
        Ok((
            first,
            first && self.files.enroll_pending(&creds, &site.rp_id, now),
        ))
    }

    pub(crate) fn register_options(
        &self,
        site: &Site,
        login: &str,
        has_session: bool,
        now: i64,
    ) -> Result<(String, CreationChallengeResponse)> {
        let creds = self.files.credentials()?;
        if !creds.iter().any(|c| c.rp_id == site.rp_id) {
            if !self.files.enroll_pending(&creds, &site.rp_id, now) {
                return err(if creds.is_empty() {
                    "no passkey is set up yet: run `podio page passkeys --enroll-code` on the machine and enter the code it prints".to_string()
                } else {
                    format!("no passkey is set up on {} yet: run `podio page passkeys --enroll-code --origin {}` on the machine and enter the code it prints", site.rp_id, site.origin_text())
                });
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
        let first = !doc.credentials.iter().any(|c| c.rp_id == site.rp_id);
        if first {
            let code = body.code.as_deref().unwrap_or_default();
            if !self
                .files
                .take_enroll_code(code, &doc.credentials, &site.rp_id, now)?
            {
                return err(format!("wrong or expired enrollment code: run `podio page passkeys --enroll-code --origin {}` for a new one", site.origin_text()));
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

    pub(crate) fn login_options(
        &self,
        site: &Site,
        login: &str,
    ) -> Result<(String, RequestChallengeResponse)> {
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
        let (rcr, state) = site
            .webauthn()?
            .start_passkey_authentication(&mine)
            .map_err(|e| AuthError(format!("can't start sign-in: {e}")))?;
        let id = self
            .attempts
            .put(Pending::Login(Box::new(state)), site, login)?;
        Ok((id, rcr))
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
        let res = site
            .webauthn()?
            .finish_passkey_authentication(&body.credential, &state)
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
        cred.passkey.update_credential(&res);
        cred.last_used = Some(crate::records::clock::iso(now));
        let id = cred.id.clone();
        self.files.write("passkeys.json", &doc)?;
        self.files.mint_session(login, &id, now, ttl)
    }
}
