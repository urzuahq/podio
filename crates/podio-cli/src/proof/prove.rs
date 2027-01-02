//! `podio prove`: run a command against the exact working tree, issue a receipt (signed with
//! `--key`), and record it in the scope's store, or write it to `--out` alone without a scope.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use podio_contracts::Receipt;
use podio_receipts::Proved;
use serde_json::{json, Map, Value};

use super::{actor, die, die_with, git, log_event, open, out, scope_of, Fail, GIT_TIMEOUT, R};
use crate::scope::Ctx;

const TREE_CHANGED: u8 = 3;
const NOT_RECORDED: u8 = 4;
const BAD_KEY: u8 = 2;

pub(super) fn run(
    ctx: &Ctx,
    out_path: Option<&Path>,
    key: Option<&Path>,
    command: Vec<String>,
) -> R<u8> {
    let scope = match scope_of(ctx) {
        Ok(s) => Some(s),
        Err(_) if out_path.is_some() && ctx.scope().is_err() => None,
        Err(e) => return Err(e),
    };
    let actor = actor(ctx, true)?;
    let seed = key
        .map(read_seed)
        .transpose()
        .map_err(|e| Fail(e, BAD_KEY))?;
    let command = match command.split_first() {
        Some((first, rest)) if first == "--" => rest.to_vec(),
        _ => command,
    };
    if command.is_empty() {
        return die("prove: give the command after --, e.g. podio prove -- pnpm test");
    }
    let cwd = std::env::current_dir().map_err(|e| Fail(format!("prove: {e}"), 1))?;
    let (ok, top, _) = git(&cwd, &["rev-parse", "--show-toplevel"], &[], GIT_TIMEOUT);
    if !ok {
        return die("prove: run it inside a git checkout");
    }
    if super::origin_repo(Path::new(&top)).is_none() {
        return die(format!("prove: {top}'s origin is not a GitHub repo"));
    }
    let receipt = match podio_receipts::prove(&cwd, &command, seed.as_ref()) {
        Ok(Proved::Issued(r)) => r,
        Ok(Proved::TreeChanged { paths, .. }) => {
            let changed = if paths.is_empty() {
                "unknown paths".into()
            } else {
                podio_receipts::git::summarize(&paths, 10)
            };
            return die_with(
                format!(
                    "prove: the command changed files in the checkout ({changed}), so no receipt was issued. \
                     Build output belongs in .gitignore; otherwise make the command leave the tree as it found it, and prove again."
                ),
                TREE_CHANGED,
            );
        }
        Err(e) => return die(format!("prove: {e}")),
    };
    let doc = stored_form(&receipt);
    if let Some(p) = out_path.filter(|p| *p != Path::new("-")) {
        let full = serde_json::to_string_pretty(&receipt).expect("a receipt serializes");
        std::fs::write(p, format!("{full}\n"))
            .map_err(|e| Fail(format!("can't write {}: {e}", p.display()), 1))?;
    }
    if scope.is_some() {
        record(ctx, &actor, &doc).map_err(|why| {
            Fail(
                format!(
                    "prove: the command ran (exit {}) but central didn't record receipt {}: {why}",
                    receipt.exit_code, receipt.id
                ),
                NOT_RECORDED,
            )
        })?;
    }
    out(&json!({"receipt": receipt.id, "exit_code": receipt.exit_code, "tree": receipt.tree}));
    if out_path == Some(Path::new("-")) {
        println!(
            "{}",
            serde_json::to_string_pretty(&receipt).expect("a receipt serializes")
        );
    }
    Ok(u8::try_from(receipt.exit_code).unwrap_or(1))
}

/// The receipt in the running engine's key order, as its `proof.receipt` events hold it.
fn stored_form(r: &Receipt) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), r.id.clone().into());
    m.insert("receipt".into(), r.receipt.into());
    m.insert("repo".into(), r.repo.clone().into());
    m.insert("tree".into(), r.tree.clone().into());
    m.insert("command".into(), json!(r.command));
    m.insert("exit_code".into(), r.exit_code.into());
    m.insert("started_at".into(), r.started_at.clone().into());
    m.insert("duration_ms".into(), r.duration_ms.into());
    m.insert("output_sha256".into(), r.output_sha256.clone().into());
    m.insert(
        "runner".into(),
        serde_json::to_value(&r.runner).expect("serializes"),
    );
    if let Some(c) = &r.commit {
        m.insert("commit".into(), c.clone().into());
    }
    if let Some(c) = &r.cwd {
        m.insert("cwd".into(), c.clone().into());
    }
    if let Some(s) = &r.signature {
        m.insert(
            "signature".into(),
            serde_json::to_value(s).expect("serializes"),
        );
    }
    Value::Object(m)
}

/// Logs the receipt here, or through the relay when central's store is on another machine.
fn record(ctx: &Ctx, actor: &podio_state::Actor, doc: &Value) -> Result<(), String> {
    let rid = doc["id"].as_str().unwrap_or_default();
    if !crate::relay::relays(ctx) {
        let store = open(ctx).map_err(|Fail(m, _)| m)?;
        return log_event(
            &store,
            actor,
            "proof.receipt",
            rid,
            &json!({"receipt": doc}),
        )
        .map_err(|Fail(m, _)| m);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.args(["receipt-add", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(s) = &ctx.scope {
        cmd.env("PODIO_SCOPE", s);
    }
    if let Some(a) = &ctx.actor {
        cmd.env("PODIO_ACTOR", a);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(doc.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let p = child.wait_with_output().map_err(|e| e.to_string())?;
    if p.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&p.stderr);
    let text = if err.trim().is_empty() {
        String::from_utf8_lossy(&p.stdout).into_owned()
    } else {
        err.into_owned()
    };
    Err(text.trim().to_string())
}

fn read_seed(path: &Path) -> Result<[u8; 32], String> {
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    <[u8; 32]>::try_from(bytes).map_err(|b| {
        format!(
            "{} holds {} bytes; a key is a raw 32-byte Ed25519 seed",
            path.display(),
            b.len()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stored_form_keeps_its_id() {
        let mut r = Receipt {
            receipt: 1,
            id: String::new(),
            repo: "o/r".into(),
            commit: Some("a".repeat(40)),
            tree: "b".repeat(40),
            cwd: Some("sub".into()),
            command: vec!["true".into()],
            exit_code: 0,
            started_at: "2026-12-10T00:00:00Z".into(),
            duration_ms: 3,
            output_sha256: "c".repeat(64),
            runner: podio_contracts::receipt::Runner {
                tool: "podio".into(),
                version: "0.1.0".into(),
                host: None,
            },
            signature: None,
        };
        r.id = r.compute_id().unwrap();
        let doc = stored_form(&r);
        assert_eq!(
            super::super::receipt_id(doc.as_object().unwrap()),
            Some(r.id)
        );
        assert_eq!(doc.as_object().unwrap().keys().next().unwrap(), "id");
    }
}
