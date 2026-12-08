//! Receipt v1 (spec/receipt.md): validation, the content id and the optional Ed25519 signature.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signature as DalekSignature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::check::{self, present};
use crate::{jcs, Error};

pub const SIG_CONTEXT: &[u8] = b"podio-receipt-v1:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub receipt: u64,
    pub id: String,
    pub repo: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub commit: Option<String>,
    pub tree: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cwd: Option<String>,
    pub command: Vec<String>,
    pub exit_code: i64,
    pub started_at: String,
    pub duration_ms: u64,
    pub output_sha256: String,
    pub runner: Runner,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub signature: Option<Signature>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runner {
    pub tool: String,
    pub version: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub host: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    pub key: String,
    pub sig: String,
}

impl Receipt {
    /// Parses and checks the schema rules. The id and signature are checked by [`Receipt::verify`].
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let value: Value = serde_json::from_str(text)?;
        jcs::integers_only(&value)?;
        let receipt: Receipt = check::typed(value)?;
        receipt.validate()?;
        Ok(receipt)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.receipt != 1 {
            return Err(Error::field("receipt", "must be 1"));
        }
        check::receipt_id("id", &self.id)?;
        if !check::owner_name(&self.repo) {
            return Err(Error::field("repo", "must be OWNER/NAME"));
        }
        if let Some(commit) = &self.commit {
            check::sha("commit", commit)?;
        }
        check::sha("tree", &self.tree)?;
        if let Some(cwd) = &self.cwd {
            check::length("cwd", cwd, 0, 500)?;
            if !relative_inside(cwd) {
                return Err(Error::field(
                    "cwd",
                    "must be relative to the repo root, without ..",
                ));
            }
        }
        if self.command.is_empty() || self.command.len() > 200 {
            return Err(Error::field("command", "must have 1 to 200 arguments"));
        }
        for (i, arg) in self.command.iter().enumerate() {
            check::length(&format!("command.{i}"), arg, 0, 4000)?;
        }
        if !(-255..=255).contains(&self.exit_code) {
            return Err(Error::field("exit_code", "must be between -255 and 255"));
        }
        check::date_time("started_at", &self.started_at)?;
        if !check::lower_hex(&self.output_sha256, 64) {
            return Err(Error::field(
                "output_sha256",
                "must be 64 lowercase hex characters",
            ));
        }
        check::length("runner.tool", &self.runner.tool, 1, 100)?;
        check::length("runner.version", &self.runner.version, 1, 100)?;
        if let Some(host) = &self.runner.host {
            check::length("runner.host", host, 0, 200)?;
        }
        if let Some(sig) = &self.signature {
            check::ed25519_key("signature.key", &sig.key)?;
            if !check::base64url(&sig.sig, 86) {
                return Err(Error::field(
                    "signature.sig",
                    "must be an 86-character base64url signature",
                ));
            }
        }
        Ok(())
    }

    /// The canonical (RFC 8785) bytes the id hashes: the receipt without `id` and `signature`.
    pub fn canonical_body(&self) -> Result<Vec<u8>, Error> {
        let mut value = serde_json::to_value(self)?;
        if let Value::Object(map) = &mut value {
            map.remove("id");
            map.remove("signature");
        }
        jcs::canonicalize(&value)
    }

    pub fn compute_id(&self) -> Result<String, Error> {
        let digest = Sha256::digest(self.canonical_body()?);
        let mut id = String::from("sha256:");
        for b in digest {
            id.push_str(&format!("{b:02x}"));
        }
        Ok(id)
    }

    /// Every integrity problem: an id that doesn't recompute, and a signature that doesn't verify.
    pub fn problems(&self) -> Vec<Error> {
        let mut out = Vec::new();
        match self.compute_id() {
            Ok(computed) if computed != self.id => out.push(Error::IdMismatch {
                stated: self.id.clone(),
                computed,
            }),
            Ok(_) => {}
            Err(e) => out.push(e),
        }
        if let Some(sig) = &self.signature {
            if !sig.verifies(&self.id) {
                out.push(Error::Signature);
            }
        }
        out
    }

    pub fn verify(&self) -> Result<(), Error> {
        match self.problems().into_iter().next() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Signature {
    pub fn verifies(&self, id: &str) -> bool {
        let Some(key) = self.key.strip_prefix("ed25519:") else {
            return false;
        };
        let (Ok(key), Ok(sig)) = (
            URL_SAFE_NO_PAD.decode(key),
            URL_SAFE_NO_PAD.decode(&self.sig),
        ) else {
            return false;
        };
        let (Ok(key), Ok(sig)) = (<[u8; 32]>::try_from(key), DalekSignature::from_slice(&sig))
        else {
            return false;
        };
        let Ok(key) = VerifyingKey::from_bytes(&key) else {
            return false;
        };
        let mut message = SIG_CONTEXT.to_vec();
        message.extend_from_slice(id.as_bytes());
        key.verify_strict(&message, &sig).is_ok()
    }
}

fn relative_inside(cwd: &str) -> bool {
    !cwd.starts_with('/')
        && !cwd.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
        && cwd.split('/').all(|segment| segment != "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cwd_rules() {
        for ok in ["", "api", "packages/api", "a/..b", "...", "a/b..", "./x"] {
            assert!(relative_inside(ok), "{ok}");
        }
        for bad in ["/abs", "..", "../x", "a/../b", "a/..", "a\nb"] {
            assert!(!relative_inside(bad), "{bad}");
        }
    }
}
