//! Signed page actions (spec/page.md, Signed page actions; RFC-7 §4). The page signs every
//! action it accepts with its own Ed25519 key, and for a fresh step-up the person's passkey signs
//! the same bytes as its `WebAuthn` challenge. Anyone with the page's public folder can check both
//! without asking the page.

use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// What the page's signature and the passkey's challenge cover: this, then the core's canonical
/// (RFC 8785) bytes.
const CONTEXT: &[u8] = b"podio-page-v1:";
/// The private key's file in the page's config folder.
const KEY_FILE: &str = "page-key";
/// The store event that records one accepted action.
pub(crate) const EVENT: &str = "page.action";

/// The signed core of one action.
pub(crate) struct Core<'a> {
    pub scope: &'a str,
    pub kind: &'a str,
    pub login: &'a str,
    pub origin: &'a str,
    pub at: &'a str,
    pub nonce: &'a str,
    pub action: &'a Value,
}

impl Core<'_> {
    pub(crate) fn value(&self) -> Value {
        json!({"v": 1, "scope": self.scope, "kind": self.kind, "login": self.login,
            "origin": self.origin, "at": self.at, "nonce": self.nonce, "action": self.action})
    }
}

/// The bytes signed for a core: the context, then its canonical form.
fn signed_bytes(core: &Value) -> Result<Vec<u8>, String> {
    let mut m = CONTEXT.to_vec();
    m.extend(podio_contracts::jcs::canonicalize(core).map_err(|e| format!("{e:?}"))?);
    Ok(m)
}

/// The `WebAuthn` challenge for a core: the SHA-256 of its signed bytes.
pub(crate) fn challenge(core: &Value) -> Result<[u8; 32], String> {
    Ok(Sha256::digest(signed_bytes(core)?).into())
}

/// A fresh nonce for a core.
pub(crate) fn nonce() -> Result<String, String> {
    let mut b = [0u8; 16];
    openssl::rand::rand_bytes(&mut b).map_err(|e| format!("no randomness: {e}"))?;
    Ok(B64.encode(b))
}

/// The page's signing key.
pub(crate) struct PageKey(SigningKey);

impl std::fmt::Debug for PageKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PageKey({})", self.public())
    }
}

impl PageKey {
    /// The key in `dir/page-key`, made (mode 600) on first use: written whole to a temp file and
    /// linked into place, so a crash or a second server never leaves a partial key. A key file
    /// that isn't ours alone is refused.
    pub(crate) fn load_or_create(dir: &Path) -> Result<PageKey, String> {
        let path = dir.join(KEY_FILE);
        match std::fs::symlink_metadata(&path) {
            Ok(m) => {
                // SAFETY: geteuid has no preconditions and can't fail.
                let me = unsafe { libc::geteuid() };
                if !m.file_type().is_file() || m.permissions().mode() & 0o077 != 0 || m.uid() != me
                {
                    return Err(format!(
                        "{} must be a regular file of ours only we can read (mode 600)",
                        path.display()
                    ));
                }
                let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let seed: [u8; 32] = B64
                    .decode(raw.trim_ascii())
                    .ok()
                    .and_then(|b| b.try_into().ok())
                    .ok_or_else(|| format!("{}: not a key", path.display()))?;
                Ok(PageKey(SigningKey::from_bytes(&seed)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                let mut seed = [0u8; 32];
                openssl::rand::rand_bytes(&mut seed).map_err(|e| format!("no randomness: {e}"))?;
                let tmp = dir.join(format!(".{KEY_FILE}.{}.{}", std::process::id(), nonce()?));
                let made = (|| {
                    let mut f = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(&tmp)?;
                    std::io::Write::write_all(&mut f, B64.encode(seed).as_bytes())?;
                    f.sync_all()?;
                    std::fs::hard_link(&tmp, &path)
                })();
                let _ = std::fs::remove_file(&tmp);
                match made {
                    Ok(()) => Ok(PageKey(SigningKey::from_bytes(&seed))),
                    // Another server made it first: use theirs.
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        PageKey::load_or_create(dir)
                    }
                    Err(e) => Err(format!("{}: {e}", path.display())),
                }
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub(crate) fn public(&self) -> String {
        format!("ed25519:{}", B64.encode(self.0.verifying_key().as_bytes()))
    }

    /// `{key, sig}` over the core.
    pub(crate) fn sign(&self, core: &Value) -> Result<Value, String> {
        let sig = self.0.sign(&signed_bytes(core)?);
        Ok(json!({"key": self.public(), "sig": B64.encode(sig.to_bytes())}))
    }
}

/// One enrolled passkey, as the public folder lists it.
pub(crate) struct PublicPasskey {
    pub id: String,
    pub login: String,
    pub rp_id: String,
    /// The passkey's COSE public key, as webauthn-rs serialises it.
    pub key: Value,
    /// Removed since: what it signed still verifies, but nothing new acts on it.
    pub removed: bool,
}

/// Where verifiers read the page's keys: the install record's `public_dir`, else
/// `<config>/public`.
pub(crate) fn public_dir(config: &Path) -> PathBuf {
    super::isolated::install()
        .and_then(|i| i.public_dir.clone())
        .unwrap_or_else(|| config.join("public"))
}

/// Writes a file in the public folder by a temp file and a rename, readable by all.
fn put(dir: &Path, name: &str, doc: &Value) -> Result<(), String> {
    let tmp = dir.join(format!(".{name}.{}.{}", std::process::id(), nonce()?));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    let text = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut f, text.as_bytes())
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, dir.join(name)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", dir.display())
    })
}

/// One publisher at a time in this process; the scopes of one page share the folder.
static PUBLISHING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Publishes the page's key (when given) and every enrolled passkey's public key. A passkey
/// published before and since removed stays listed, marked `removed`, so the actions it signed
/// still verify.
pub(crate) fn publish(
    dir: &Path,
    key: Option<&PageKey>,
    passkeys: &[PublicPasskey],
) -> Result<(), String> {
    let _one = PUBLISHING
        .lock()
        .map_err(|_| "publishing is poisoned".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let m = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // SAFETY: geteuid has no preconditions and can't fail.
    let me = unsafe { libc::geteuid() };
    if !m.is_dir() || m.uid() != me {
        return Err(format!("{} must be a folder of ours", dir.display()));
    }
    // Only we write it, whatever the umask made it.
    if m.permissions().mode() & 0o022 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let old = read_public(dir);
    if let Some(key) = key {
        // A key the page signed with before stays listed, so what it signed still verifies.
        let now = key.public();
        let mut retired: Vec<String> = old.page_keys.into_iter().filter(|k| *k != now).collect();
        retired.dedup();
        put(dir, "page.json", &json!({"key": now, "retired": retired}))?;
    }
    let mut list: Vec<Value> = passkeys
        .iter()
        .map(|p| json!({"id": p.id, "login": p.login, "rp_id": p.rp_id, "key": p.key}))
        .collect();
    for old in old.passkeys {
        if !passkeys.iter().any(|p| p.id == old.id) {
            list.push(json!({"id": old.id, "login": old.login, "rp_id": old.rp_id,
                "key": old.key, "removed": true}));
        }
    }
    put(dir, "passkeys.json", &Value::Array(list))
}

/// The keys a verifier trusts, read from the public folder.
#[derive(Default)]
pub(crate) struct Public {
    /// The page's key, then any it signed with before.
    pub page_keys: Vec<String>,
    pub passkeys: Vec<PublicPasskey>,
}

pub(crate) fn read_public(dir: &Path) -> Public {
    let read = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    };
    let page = read("page.json").unwrap_or_default();
    let page_keys = std::iter::once(&page["key"])
        .chain(page["retired"].as_array().into_iter().flatten())
        .filter_map(|k| k.as_str().map(str::to_string))
        .collect();
    let passkeys = read("passkeys.json")
        .and_then(|d| d.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| {
            Some(PublicPasskey {
                id: p["id"].as_str()?.to_string(),
                login: p["login"].as_str()?.to_string(),
                rp_id: p["rp_id"].as_str()?.to_string(),
                key: p.get("key")?.clone(),
                removed: p["removed"] == true,
            })
        })
        .collect();
    Public {
        page_keys,
        passkeys,
    }
}

/// The parts of a passkey assertion a verifier needs, base64url as the browser sent them.
pub(crate) fn assertion_of(c: &webauthn_rs::prelude::PublicKeyCredential) -> Value {
    json!({
        "credential": B64.encode(c.raw_id.as_ref()),
        "authenticator_data": B64.encode(c.response.authenticator_data.as_ref()),
        "client_data_json": B64.encode(c.response.client_data_json.as_ref()),
        "signature": B64.encode(c.response.signature.as_ref()),
    })
}

/// The envelope for one action, signed before it runs: with `signed`, the core and assertion of
/// a fresh step-up; else a core made now.
pub(crate) fn prepare(
    app: &super::App,
    origin: &str,
    login: &str,
    path: &str,
    action: &Value,
    signed: Option<&(Value, Value)>,
) -> Result<Value, String> {
    let (core, assertion) = if let Some((core, assertion)) = signed {
        (core.clone(), Some(assertion.clone()))
    } else {
        let at = crate::records::clock::iso(crate::records::clock::now_secs());
        let nonce = nonce()?;
        let core = Core {
            scope: &app.scope,
            kind: path.trim_start_matches('/'),
            login,
            origin,
            at: &at,
            nonce: &nonce,
            action,
        }
        .value();
        (core, None)
    };
    Ok(envelope(&core, app.page_key.sign(&core)?, assertion))
}

/// Appends an accepted action's envelope to the scope's store as a `page.action` event.
pub(crate) fn record(app: &super::App, login: &str, env: &Value) {
    let res = app.ctx.open().and_then(|store| {
        let actor = podio_state::Actor::User(login.to_string());
        store
            .append_event(&actor, EVENT, env["nonce"].as_str(), env)
            .map_err(|e| e.to_string())
    });
    if let Err(e) = res {
        eprintln!("podio serve: can't record {} by {login}: {e}", env["kind"]);
    }
}

/// The envelope: the core, the page's signature and, after a fresh step-up, the assertion.
pub(crate) fn envelope(core: &Value, page: Value, assertion: Option<Value>) -> Value {
    let mut e = core.clone();
    e["page"] = page;
    if let Some(a) = assertion {
        e["assertion"] = a;
    }
    e
}

/// The core an envelope signs: the envelope without `page` and `assertion`.
fn core_of(env: &Value) -> Value {
    let mut c = env.clone();
    if let Some(o) = c.as_object_mut() {
        o.remove("page");
        o.remove("assertion");
    }
    c
}

/// `ok`, `bad` or `unknown key` for the page's signature.
pub(crate) fn check_page(env: &Value, public: &Public) -> &'static str {
    let key = env["page"]["key"].as_str().unwrap_or_default();
    if !public.page_keys.iter().any(|k| k == key) {
        return "unknown key";
    }
    let ok = (|| {
        let raw: [u8; 32] = B64
            .decode(key.strip_prefix("ed25519:")?)
            .ok()?
            .try_into()
            .ok()?;
        let vk = VerifyingKey::from_bytes(&raw).ok()?;
        let sig: [u8; 64] = B64
            .decode(env["page"]["sig"].as_str()?)
            .ok()?
            .try_into()
            .ok()?;
        let bytes = signed_bytes(&core_of(env)).ok()?;
        vk.verify(&bytes, &Signature::from_bytes(&sig)).ok()
    })();
    if ok.is_some() {
        "ok"
    } else {
        "bad"
    }
}

/// `ok`, `bad` or `none` for the person's assertion, as spec/page.md lists the checks.
pub(crate) fn check_assertion(env: &Value, public: &Public) -> &'static str {
    let Some(a) = env.get("assertion").filter(|a| a.is_object()) else {
        return "none";
    };
    if assertion_holds(env, a, public, false).is_some() {
        "ok"
    } else {
        "bad"
    }
}

/// Whether the person's assertion verifies with a passkey that is still enrolled: the check
/// before the page acts on an envelope later (spec/page.md, The broker).
pub(crate) fn assertion_live(env: &Value, public: &Public) -> bool {
    env.get("assertion")
        .filter(|a| a.is_object())
        .is_some_and(|a| assertion_holds(env, a, public, true).is_some())
}

fn assertion_holds(env: &Value, a: &Value, public: &Public, live: bool) -> Option<()> {
    let core = core_of(env);
    let bytes = |k: &str| B64.decode(a[k].as_str()?).ok();
    let (cred, ad, cdj, sig) = (
        a["credential"].as_str()?,
        bytes("authenticator_data")?,
        bytes("client_data_json")?,
        bytes("signature")?,
    );
    let client: Value = serde_json::from_slice(&cdj).ok()?;
    let want = B64.encode(challenge(&core).ok()?);
    if client["type"] != "webauthn.get"
        || client["challenge"].as_str()? != want
        || client["origin"].as_str()?.trim_end_matches('/')
            != core["origin"].as_str()?.trim_end_matches('/')
    {
        return None;
    }
    let pk = public.passkeys.iter().find(|p| {
        p.id == cred && Some(p.login.as_str()) == core["login"].as_str() && !(live && p.removed)
    })?;
    // rpId hash, then flags: user present (0x01) and user verified (0x04).
    if ad.len() < 37 || ad[..32] != Sha256::digest(pk.rp_id.as_bytes())[..] {
        return None;
    }
    if ad[32] & 0x05 != 0x05 {
        return None;
    }
    let key: webauthn_rs_core::proto::COSEKey = serde_json::from_value(pk.key.clone()).ok()?;
    let mut data = ad;
    data.extend(Sha256::digest(&cdj));
    key.verify_signature(&sig, &data).ok()?.then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("podio-envelope-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn core() -> Value {
        Core {
            scope: "s",
            kind: "todo",
            login: "person",
            origin: "https://page.example.ts.net",
            at: "2026-12-17T00:00:00+00:00",
            nonce: "n",
            action: &json!({"card": "todo:4", "action": "done"}),
        }
        .value()
    }

    #[test]
    fn a_signed_action_verifies_and_a_changed_one_doesnt() {
        let d = dir("sign");
        let key = PageKey::load_or_create(&d).unwrap();
        // The same key comes back.
        assert_eq!(PageKey::load_or_create(&d).unwrap().public(), key.public());
        publish(&d.join("public"), Some(&key), &[]).unwrap();
        let public = read_public(&d.join("public"));
        let env = envelope(&core(), key.sign(&core()).unwrap(), None);
        assert_eq!(check_page(&env, &public), "ok");
        assert_eq!(check_assertion(&env, &public), "none");
        let mut changed = env;
        changed["action"]["action"] = json!("skip");
        assert_eq!(check_page(&changed, &public), "bad");
        // A key that isn't the published one is unknown, however good its signature.
        let other = PageKey::load_or_create(&dir("other")).unwrap();
        let forged = envelope(&core(), other.sign(&core()).unwrap(), None);
        assert_eq!(check_page(&forged, &public), "unknown key");
        // Once the page moves to another key, what the old one signed still verifies.
        publish(&d.join("public"), Some(&other), &[]).unwrap();
        let public = read_public(&d.join("public"));
        assert_eq!(check_page(&forged, &public), "ok");
        let env = envelope(&core(), key.sign(&core()).unwrap(), None);
        assert_eq!(check_page(&env, &public), "ok");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_key_file_others_can_read_is_refused() {
        let d = dir("mode");
        PageKey::load_or_create(&d).unwrap();
        std::fs::set_permissions(d.join(KEY_FILE), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(PageKey::load_or_create(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_assertion_that_doesnt_name_this_core_is_bad() {
        let public = Public::default();
        let mut env = envelope(&core(), json!({}), None);
        env["assertion"] = json!({"credential": "x", "authenticator_data": "", "client_data_json": "", "signature": ""});
        assert_eq!(check_assertion(&env, &public), "bad");
    }
}
