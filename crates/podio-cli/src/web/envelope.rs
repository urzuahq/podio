//! Page envelopes (RFC-7 §4): the record of one page action that the page signs with its own
//! Ed25519 key and, for the actions that matter, the person's passkey signs too. Anyone holding the
//! public keys can check one without asking the page.

use std::io::Write as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use openssl::hash::MessageDigest;
use openssl::pkey::{Id, PKey};
use openssl::sign::Verifier;
use podio_contracts::jcs;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use webauthn_rs::prelude::{PublicKeyCredential, Url};

use super::auth::{self, Cred};
use crate::records::clock;

pub(crate) const CONTEXT: &[u8] = b"podio-page-v1:";
pub(crate) const KINDS: &[&str] = &["answer", "todo", "accept", "approve", "passkey"];
/// Kinds the person's passkey must sign as well as the page.
pub(crate) const ASSERTED: &[&str] = &["answer", "accept", "approve"];
/// Where the page's public keys live once it runs as its own user.
pub(crate) const SYSTEM_KEYS: &str = "/var/lib/podio-page/public";
const KEY_FILE: &str = "page-key.json";
const PUBLIC_DIR: &str = "public";
const NONCE_BYTES: usize = 16;
const ES256: i64 = -7;
const EDDSA: i64 = -8;
const RS256: i64 = -257;
const FLAG_UP: u8 = 0x01;
const FLAG_UV: u8 = 0x04;

fn b64u(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}

fn unb64u(field: &str, s: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .map_err(|_| format!("{field} is not base64url"))
}

/// The envelope kind of a page route.
pub(crate) fn kind_of(path: &str) -> Option<&'static str> {
    match path {
        "/answer" => Some("answer"),
        "/todo" => Some("todo"),
        "/accept" => Some("accept"),
        "/approve" => Some("approve"),
        _ => None,
    }
}

/// A new, unsigned envelope for one action: its body is exactly what the person clicked.
pub(crate) fn new(
    scope: &str,
    kind: &str,
    login: &str,
    now: i64,
    action: &Value,
) -> Result<Value, String> {
    if !action.is_object() {
        return Err("an action is an object".into());
    }
    let nonce = auth::random(NONCE_BYTES).map_err(|e| e.0)?;
    let env = json!({"v": 1, "scope": scope, "kind": kind, "login": login,
        "at": clock::iso(now), "nonce": b64u(&nonce), "action": action});
    canonical(&env)?;
    Ok(env)
}

fn body(env: &Value) -> Value {
    let mut b = env.clone();
    if let Some(o) = b.as_object_mut() {
        o.remove("page");
        o.remove("assertion");
    }
    b
}

/// The RFC 8785 form of the envelope without `page` and `assertion`.
pub(crate) fn canonical(env: &Value) -> Result<Vec<u8>, String> {
    jcs::canonicalize(&body(env)).map_err(|e| format!("the action can't be signed: {e}"))
}

/// `sha256:<hex>` of the canonical form, as a receipt's id is made; the page signs this.
pub(crate) fn content_id(env: &Value) -> Result<String, String> {
    jcs::content_id(&body(env)).map_err(|e| format!("the action can't be signed: {e}"))
}

/// The `WebAuthn` challenge for the envelope: the SHA-256 of its canonical form.
pub(crate) fn challenge(env: &Value) -> Result<[u8; 32], String> {
    Ok(Sha256::digest(canonical(env)?).into())
}

fn page_message(env: &Value) -> Result<Vec<u8>, String> {
    let mut m = CONTEXT.to_vec();
    m.extend_from_slice(content_id(env)?.as_bytes());
    Ok(m)
}

/// The assertion a step-up produced, in the envelope's form.
pub(crate) fn assertion_of(c: &PublicKeyCredential) -> Value {
    json!({
        "credential": b64u(c.raw_id.as_slice()),
        "authenticator_data": b64u(c.response.authenticator_data.as_slice()),
        "client_data_json": b64u(c.response.client_data_json.as_slice()),
        "signature": b64u(c.response.signature.as_slice()),
    })
}

/// `--state-dir`, else `PODIO_PAGE_DIR`, else `~/.config/podio`: the page's own files.
pub(crate) fn state_dir(flag: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = flag {
        return Ok(p.to_path_buf());
    }
    match std::env::var_os("PODIO_PAGE_DIR").filter(|p| !p.is_empty()) {
        Some(p) => Ok(PathBuf::from(p)),
        None => crate::machine::config_dir(),
    }
}

pub(crate) fn public_dir(state: &Path) -> PathBuf {
    state.join(PUBLIC_DIR)
}

/// Where a verifier reads public keys: `--keys`, else `PODIO_PAGE_KEYS`, else the page user's
/// directory when it exists, else the same-user page's. Never from the store, which agents write.
pub(crate) fn keys_dir(flag: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = flag {
        return Ok(p.to_path_buf());
    }
    if let Some(p) = std::env::var_os("PODIO_PAGE_KEYS").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    if Path::new(SYSTEM_KEYS).is_dir() {
        return Ok(PathBuf::from(SYSTEM_KEYS));
    }
    Ok(public_dir(&state_dir(None)?))
}

/// Whether the running user owns the keys directory, so its keys prove nothing about the page.
pub(crate) fn keys_are_mine(dir: &Path) -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    std::fs::metadata(dir).is_ok_and(|m| m.uid() == me)
}

/// The page's Ed25519 key, kept in `page-key.json` (mode 600) in the page's state directory.
pub(crate) struct PageKey {
    key: SigningKey,
}

impl std::fmt::Debug for PageKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PageKey({})", self.public())
    }
}

#[derive(Serialize, Deserialize)]
struct KeyFile {
    v: u64,
    seed: String,
    created: String,
}

impl PageKey {
    pub(crate) fn load_or_create(dir: &Path) -> Result<PageKey, String> {
        let path = dir.join(KEY_FILE);
        match Self::load(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("can't read {}: {e}", path.display())),
            Ok(k) => return k,
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        let seed = auth::random(32).map_err(|e| e.0)?;
        let doc = KeyFile {
            v: 1,
            seed: b64u(&seed),
            created: clock::iso(clock::now_secs()),
        };
        let text = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
        let made = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| f.write_all(&text).and_then(|()| f.sync_all()));
        match made {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("can't write {}: {e}", path.display())),
        }
        Self::load(&path).map_err(|e| format!("can't read {}: {e}", path.display()))?
    }

    fn load(path: &Path) -> std::io::Result<Result<PageKey, String>> {
        let meta = std::fs::metadata(path)?;
        if meta.permissions().mode() & 0o077 != 0 {
            return Ok(Err(format!(
                "{} is readable by others: chmod 600 it",
                path.display()
            )));
        }
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str::<KeyFile>(&text)
            .map_err(|e| format!("{} is not valid: {e}", path.display()))
            .and_then(|k| {
                let seed = unb64u("seed", &k.seed)?;
                let seed = <[u8; 32]>::try_from(seed.as_slice())
                    .map_err(|_| format!("{}: the seed is not 32 bytes", path.display()))?;
                Ok(PageKey {
                    key: SigningKey::from_bytes(&seed),
                })
            }))
    }

    pub(crate) fn public(&self) -> String {
        format!("ed25519:{}", b64u(self.key.verifying_key().as_bytes()))
    }

    /// Adds `page: {key, sig}`: Ed25519 over `podio-page-v1:` and the envelope's content id.
    pub(crate) fn sign(&self, env: &mut Value) -> Result<(), String> {
        let sig = self.key.sign(&page_message(env)?);
        env["page"] = json!({"key": self.public(), "sig": b64u(&sig.to_bytes())});
        Ok(())
    }
}

/// A passkey's public half, as a verifier needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PublicPasskey {
    pub credential: String,
    pub login: String,
    pub rp_id: String,
    pub alg: i64,
    pub spki: String,
}

pub(crate) fn public_of(c: &Cred) -> Result<PublicPasskey, String> {
    let key = c.passkey.get_public_key();
    let spki = key
        .get_openssl_pkey()
        .and_then(|k| k.public_key_to_der().map_err(Into::into))
        .map_err(|e| format!("passkey {}: no usable public key: {e}", auth::short(&c.id)))?;
    Ok(PublicPasskey {
        credential: b64u(c.passkey.cred_id().as_slice()),
        login: c.login.clone(),
        rp_id: c.rp_id.clone(),
        alg: i64::from(key.type_ as i32),
        spki: b64u(&spki),
    })
}

/// The keys a verifier trusts: the page's and every registered passkey's.
#[derive(Debug, Default, Clone)]
pub(crate) struct Keys {
    pub page: Option<String>,
    pub passkeys: Vec<PublicPasskey>,
}

impl Keys {
    pub(crate) fn load(dir: &Path) -> Result<Keys, String> {
        let read = |name: &str| -> Result<Option<Value>, String> {
            let p = dir.join(name);
            match std::fs::read_to_string(&p) {
                Ok(t) => serde_json::from_str(&t)
                    .map(Some)
                    .map_err(|e| format!("{} is not valid: {e}", p.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("can't read {}: {e}", p.display())),
            }
        };
        let page = read("page.json")?
            .and_then(|d| d.get("key").and_then(Value::as_str).map(str::to_string));
        let passkeys = match read("passkeys.json")? {
            Some(d) => serde_json::from_value(d.get("passkeys").cloned().unwrap_or(json!([])))
                .map_err(|e| format!("{}: {e}", dir.join("passkeys.json").display()))?,
            None => Vec::new(),
        };
        Ok(Keys { page, passkeys })
    }
}

fn write_public(path: &Path, doc: &Value) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(doc).map_err(|e| e.to_string())?;
    if std::fs::read(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let res = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&tmp)
        .and_then(|mut f| f.write_all(&text).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("can't write {}: {e}", path.display()));
    }
    Ok(())
}

/// Writes the page's public key and every passkey's public key to `<state>/public/`.
pub(crate) fn export(state: &Path, key: &PageKey, creds: &[Cred]) -> Result<(), String> {
    let dir = public_dir(state);
    std::fs::create_dir_all(&dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("can't set {}'s mode: {e}", dir.display()))?;
    let passkeys = creds.iter().map(public_of).collect::<Result<Vec<_>, _>>()?;
    write_public(
        &dir.join("page.json"),
        &json!({"v": 1, "key": key.public()}),
    )?;
    write_public(
        &dir.join("passkeys.json"),
        &json!({"v": 1, "passkeys": passkeys}),
    )
}

/// What a valid envelope proved: the passkey that signed it, when one did.
#[derive(Debug, Clone)]
pub(crate) struct Checked {
    pub credential: Option<String>,
}

fn text<'a>(v: &'a Value, field: &str) -> Result<&'a str, String> {
    v.get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{field} is missing"))
}

/// Checks the page's signature against the page key in `keys` and, for an asserted kind (or any
/// envelope that carries one), the person's assertion over the exact action.
pub(crate) fn verify(env: &Value, keys: &Keys) -> Result<Checked, String> {
    if !env.is_object() {
        return Err("not an envelope".into());
    }
    if env.get("v") != Some(&json!(1)) {
        return Err("not a v1 envelope".into());
    }
    for f in ["scope", "login", "at", "nonce"] {
        text(env, f)?;
    }
    let kind = text(env, "kind")?;
    if !KINDS.contains(&kind) {
        return Err(format!("unknown kind {kind}"));
    }
    if !env.get("action").is_some_and(Value::is_object) {
        return Err("action is missing".into());
    }
    let page = env.get("page").ok_or("no page signature")?;
    let want = keys.page.as_deref().ok_or("no page key to check against")?;
    if text(page, "key")? != want {
        return Err("signed by a key that is not the page's".into());
    }
    page_signature(want, text(page, "sig")?, &page_message(env)?)?;
    let assertion = env.get("assertion").filter(|a| !a.is_null());
    match assertion {
        None if ASSERTED.contains(&kind) => Err("no passkey assertion over the action".into()),
        None => Ok(Checked { credential: None }),
        Some(a) => assertion_ok(env, a, keys).map(|c| Checked {
            credential: Some(c),
        }),
    }
}

fn page_signature(key: &str, sig: &str, message: &[u8]) -> Result<(), String> {
    let raw = key
        .strip_prefix("ed25519:")
        .ok_or("the page key is not ed25519")?;
    let raw = <[u8; 32]>::try_from(unb64u("page.key", raw)?.as_slice())
        .map_err(|_| "the page key is not 32 bytes")?;
    let vk = VerifyingKey::from_bytes(&raw).map_err(|_| "the page key is not a valid key")?;
    let sig = Signature::from_slice(&unb64u("page.sig", sig)?)
        .map_err(|_| "page.sig is not an Ed25519 signature")?;
    vk.verify_strict(message, &sig)
        .map_err(|_| "the page's signature doesn't verify".to_string())
}

fn assertion_ok(env: &Value, a: &Value, keys: &Keys) -> Result<String, String> {
    let cred = text(a, "credential").map_err(|e| format!("assertion: {e}"))?;
    let pk = keys
        .passkeys
        .iter()
        .find(|p| p.credential == cred)
        .ok_or("signed by a passkey that is not registered")?;
    if pk.login != text(env, "login")? {
        return Err("the passkey belongs to another login".into());
    }
    let cdj = unb64u(
        "assertion.client_data_json",
        text(a, "client_data_json").map_err(|e| format!("assertion: {e}"))?,
    )?;
    let ad = unb64u(
        "assertion.authenticator_data",
        text(a, "authenticator_data").map_err(|e| format!("assertion: {e}"))?,
    )?;
    let sig = unb64u(
        "assertion.signature",
        text(a, "signature").map_err(|e| format!("assertion: {e}"))?,
    )?;
    let cd: Value = serde_json::from_slice(&cdj).map_err(|_| "client data is not JSON")?;
    if cd.get("type").and_then(Value::as_str) != Some("webauthn.get") {
        return Err("the assertion is not a webauthn.get".into());
    }
    if cd.get("crossOrigin") == Some(&Value::Bool(true)) {
        return Err("the assertion was made cross-origin".into());
    }
    let sent = cd
        .get("challenge")
        .and_then(Value::as_str)
        .ok_or("client data has no challenge")?;
    if !auth::same(&unb64u("challenge", sent)?, &challenge(env)?) {
        return Err("the passkey signed another action".into());
    }
    let origin = cd
        .get("origin")
        .and_then(Value::as_str)
        .and_then(|o| Url::parse(o).ok())
        .ok_or("client data has no origin")?;
    let host = origin.host_str().unwrap_or_default().to_ascii_lowercase();
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1");
    if host != pk.rp_id || !(origin.scheme() == "https" || (local && origin.scheme() == "http")) {
        return Err(format!(
            "signed on {origin}, not the passkey's site {}",
            pk.rp_id
        ));
    }
    if ad.len() < 37 {
        return Err("authenticator data is too short".into());
    }
    if !auth::same(&ad[..32], &Sha256::digest(pk.rp_id.as_bytes())) {
        return Err("authenticator data is for another site".into());
    }
    if ad[32] & FLAG_UP == 0 || ad[32] & FLAG_UV == 0 {
        return Err("the passkey didn't verify the user".into());
    }
    let mut message = ad;
    message.extend_from_slice(&Sha256::digest(&cdj));
    passkey_signature(pk, &message, &sig)?;
    Ok(cred.to_string())
}

fn passkey_signature(pk: &PublicPasskey, message: &[u8], sig: &[u8]) -> Result<(), String> {
    let der = unb64u("spki", &pk.spki)?;
    let key = PKey::public_key_from_der(&der).map_err(|_| "the passkey's key is not valid")?;
    let ok = match (pk.alg, key.id()) {
        (ES256, Id::EC) | (RS256, Id::RSA) => Verifier::new(MessageDigest::sha256(), &key)
            .and_then(|mut v| {
                v.update(message)?;
                v.verify(sig)
            }),
        (EDDSA, Id::ED25519) => {
            Verifier::new_without_digest(&key).and_then(|mut v| v.verify_oneshot(sig, message))
        }
        _ => return Err(format!("unsupported passkey algorithm {}", pk.alg)),
    };
    match ok {
        Ok(true) => Ok(()),
        _ => Err("the passkey's signature doesn't verify".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "podio-envelope-test-{}-{}",
            std::process::id(),
            b64u(&auth::random(6).unwrap())
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn signed(dir: &Path) -> (Value, Keys) {
        let key = PageKey::load_or_create(dir).unwrap();
        let mut env = new(
            "t",
            "todo",
            "me",
            0,
            &json!({"id": "5", "action": "done", "card": "todo:5@v"}),
        )
        .unwrap();
        key.sign(&mut env).unwrap();
        export(dir, &key, &[]).unwrap();
        (env, Keys::load(&public_dir(dir)).unwrap())
    }

    #[test]
    fn a_page_signature_round_trips_and_any_change_is_refused() {
        let dir = tmp();
        let (env, keys) = signed(&dir);
        assert!(verify(&env, &keys).is_ok(), "{:?}", verify(&env, &keys));

        for (path, value) in [
            ("/action/action", json!("skip")),
            ("/action/id", json!("6")),
            ("/login", json!("you")),
            ("/scope", json!("other")),
            ("/nonce", json!("AAAA")),
            ("/kind", json!("note")),
        ] {
            let mut bad = env.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(verify(&bad, &keys).is_err(), "{path} changed but verified");
        }
        let mut extra = env.clone();
        extra["action"]["text"] = json!("added");
        assert!(verify(&extra, &keys).is_err(), "an added field verified");

        let mut unsigned = env;
        unsigned.as_object_mut().unwrap().remove("page");
        assert!(verify(&unsigned, &keys).is_err(), "unsigned verified");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_signature_by_another_key_is_refused_even_when_it_is_valid() {
        let dir = tmp();
        let (env, keys) = signed(&dir);
        let other = tmp();
        let forger = PageKey::load_or_create(&other).unwrap();
        let mut forged = env;
        forged["action"]["action"] = json!("skip");
        forger.sign(&mut forged).unwrap();
        let e = verify(&forged, &keys).unwrap_err();
        assert!(e.contains("not the page's"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(other);
    }

    #[test]
    fn asserted_kinds_need_a_passkey_assertion() {
        let dir = tmp();
        let key = PageKey::load_or_create(&dir).unwrap();
        export(&dir, &key, &[]).unwrap();
        let keys = Keys::load(&public_dir(&dir)).unwrap();
        for kind in ASSERTED {
            let mut env = new("t", kind, "me", 0, &json!({"id": "5"})).unwrap();
            key.sign(&mut env).unwrap();
            let e = verify(&env, &keys).unwrap_err();
            assert!(e.contains("assertion"), "{kind}: {e}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_signature_is_over_the_content_id_like_a_receipt() {
        let dir = tmp();
        let (env, _) = signed(&dir);
        let id = content_id(&env).unwrap();
        assert!(id.starts_with("sha256:"), "{id}");
        let hex: String = challenge(&env)
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            id,
            format!("sha256:{hex}"),
            "the challenge is the id's digest"
        );
        let mut with_assertion = env;
        with_assertion["assertion"] = json!({"credential": "x"});
        assert_eq!(
            content_id(&with_assertion).unwrap(),
            id,
            "page and assertion are outside what is signed"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_key_file_others_can_read_is_refused() {
        let dir = tmp();
        PageKey::load_or_create(&dir).unwrap();
        let p = dir.join(KEY_FILE);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = PageKey::load_or_create(&dir).unwrap_err();
        assert!(e.contains("chmod 600"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
