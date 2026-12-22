//! Issuing a receipt: run a command in a git checkout and record how it ended against the exact working tree.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Instant, SystemTime};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use podio_contracts::receipt::{Runner, Signature, SIG_CONTEXT};
use podio_contracts::Receipt;
use sha2::{Digest, Sha256};

use crate::git;
use crate::time::rfc3339_utc;
use crate::Error;

#[derive(Debug)]
pub enum Proved {
    Issued(Box<Receipt>),
    /// The command changed tracked or untracked files, so no receipt was issued.
    TreeChanged {
        exit_code: i64,
        paths: Vec<String>,
    },
}

/// Runs `command` in `cwd`, streaming its output through, and issues a receipt signed with `seed` if given.
pub fn prove(cwd: &Path, command: &[String], seed: Option<&[u8; 32]>) -> Result<Proved, Error> {
    let Some(program) = command.first() else {
        return Err(Error::Usage("give the command after --".into()));
    };
    let top = git::toplevel(cwd)?;
    let repo = git::origin_repo(&top)?;
    let tree = git::working_tree(&top)?;
    let commit = git::git(&top, &["rev-parse", "--verify", "-q", "HEAD"], &[]).ok();

    let started_at = rfc3339_utc(SystemTime::now());
    let t0 = Instant::now();
    let mut child = Command::new(program)
        .args(&command[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| Error::Spawn {
            program: program.clone(),
            source,
        })?;
    let out = child.stdout.take().map(|s| pump(s, std::io::stdout()));
    let err = child.stderr.take().map(|s| pump(s, std::io::stderr()));
    let status = child.wait()?;
    let mut output = out.map(join).unwrap_or_default();
    output.extend(err.map(join).unwrap_or_default());
    let duration_ms = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
    let exit_code = exit_code(status);

    let after = git::working_tree(&top)?;
    if after != tree {
        return Ok(Proved::TreeChanged {
            exit_code,
            paths: git::changed_paths(&top, &tree, &after),
        });
    }

    let rel = relative(&top, cwd)?;
    let mut receipt = Receipt {
        receipt: 1,
        id: String::new(),
        repo,
        commit,
        tree,
        cwd: rel,
        command: command.to_vec(),
        exit_code,
        started_at,
        duration_ms,
        output_sha256: hex(&Sha256::digest(&output)),
        runner: Runner {
            tool: "podio".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            host: hostname(),
        },
        signature: None,
    };
    receipt.id = receipt.compute_id()?;
    if let Some(seed) = seed {
        sign(&mut receipt, seed);
    }
    receipt.validate()?;
    Ok(Proved::Issued(Box::new(receipt)))
}

/// Signs the receipt's id (spec/receipt.md, Signature) with a raw 32-byte Ed25519 seed.
pub fn sign(receipt: &mut Receipt, seed: &[u8; 32]) {
    let key = SigningKey::from_bytes(seed);
    let mut message = SIG_CONTEXT.to_vec();
    message.extend_from_slice(receipt.id.as_bytes());
    receipt.signature = Some(Signature {
        key: format!(
            "ed25519:{}",
            URL_SAFE_NO_PAD.encode(key.verifying_key().as_bytes())
        ),
        sig: URL_SAFE_NO_PAD.encode(key.sign(&message).to_bytes()),
    });
}

fn pump<R, W>(mut src: R, mut sink: W) -> thread::JoinHandle<Vec<u8>>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    thread::spawn(move || {
        let mut all = Vec::new();
        let mut buf = vec![0u8; 65536];
        loop {
            match src.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    all.extend_from_slice(&buf[..n]);
                    let _ = sink.write_all(&buf[..n]).and_then(|()| sink.flush());
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        all
    })
}

fn join(handle: thread::JoinHandle<Vec<u8>>) -> Vec<u8> {
    handle.join().unwrap_or_default()
}

#[cfg(unix)]
fn exit_code(status: ExitStatus) -> i64 {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => i64::from(code),
        (None, Some(signal)) => -i64::from(signal),
        (None, None) => -1,
    }
}

#[cfg(not(unix))]
fn exit_code(status: ExitStatus) -> i64 {
    i64::from(status.code().unwrap_or(-1))
}

fn relative(top: &Path, cwd: &Path) -> Result<Option<String>, Error> {
    let cwd = cwd.canonicalize()?;
    let top = top.canonicalize()?;
    let rel = cwd.strip_prefix(&top).map_err(|_| {
        Error::Usage(format!(
            "{} is outside the checkout {}",
            cwd.display(),
            top.display()
        ))
    })?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    Ok((!rel.is_empty()).then_some(rel))
}

/// What `hostname` prints, for a system with neither file, such as macOS.
pub fn hostname_command() -> Option<String> {
    let out = Command::new("hostname").output().ok()?;
    let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !name.is_empty()).then_some(name)
}

fn hostname() -> Option<String> {
    ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(hostname_command)
        .and_then(|h| h.trim().split('.').next().map(str::to_string))
        .filter(|h| !h.is_empty() && h.len() <= 200)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
