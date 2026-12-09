use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use podio_receipts::{Proved, PullHead};
use serde_json::json;

const USAGE: u8 = 2;
const TREE_CHANGED: u8 = 3;

#[derive(Parser)]
#[command(
    name = "podio",
    version,
    about = "podio: agents do the work, a person decides"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a command in this git checkout and issue a receipt for it against the exact working tree.
    Prove {
        /// Write the receipt here, or to stdout with `-`. Without it the receipt follows the summary on stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Sign with this Ed25519 private key: a file holding the raw 32-byte seed.
        #[arg(long)]
        key: Option<PathBuf>,
        #[arg(last = true, required = true, value_name = "CMD")]
        command: Vec<String>,
    },
    /// Verify a receipt against a pull request head: valid, same repo, exit 0, same tree.
    Verify {
        receipt: PathBuf,
        /// OWNER/REPO@<full head sha>; the head must exist in the checkout.
        #[arg(long)]
        pr: PullHead,
        #[arg(long, default_value = ".")]
        checkout: PathBuf,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Cmd::Prove { out, key, command } => prove(&command, out.as_deref(), key.as_deref()),
        Cmd::Verify {
            receipt,
            pr,
            checkout,
        } => verify(&receipt, &pr, &checkout),
    }
}

fn fail(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("podio: {message}");
    ExitCode::from(USAGE)
}

fn prove(command: &[String], out: Option<&Path>, key: Option<&Path>) -> ExitCode {
    let seed = match key.map(read_seed).transpose() {
        Ok(seed) => seed,
        Err(e) => return fail(e),
    };
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(e) => return fail(e),
    };
    let receipt = match podio_receipts::prove(&cwd, command, seed.as_ref()) {
        Ok(Proved::Issued(r)) => r,
        Ok(Proved::TreeChanged { exit_code, paths }) => {
            let changed = if paths.is_empty() {
                "unknown paths".into()
            } else {
                podio_receipts::git::summarize(&paths, 10)
            };
            eprintln!(
                "podio: the command (exit {exit_code}) changed files in the checkout ({changed}), so no receipt was issued. \
                 Build output belongs in .gitignore; otherwise make the command leave the tree as it found it, and prove again."
            );
            return ExitCode::from(TREE_CHANGED);
        }
        Err(e) => return fail(e),
    };
    let full = serde_json::to_string_pretty(&receipt).expect("a receipt serializes");
    println!(
        "{}",
        json!({"receipt": receipt.id, "exit_code": receipt.exit_code, "tree": receipt.tree})
    );
    match out {
        Some(p) if p != Path::new("-") => {
            if let Err(e) = std::fs::write(p, full + "\n") {
                return fail(format!("can't write {}: {e}", p.display()));
            }
        }
        _ => println!("{full}"),
    }
    ExitCode::from(u8::try_from(receipt.exit_code).unwrap_or(1))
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

fn verify(path: &Path, pr: &PullHead, checkout: &Path) -> ExitCode {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return fail(format!("can't read {}: {e}", path.display())),
    };
    let id = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("id").cloned())
        .unwrap_or(serde_json::Value::Null);
    let problems = podio_receipts::verify(&text, pr, checkout);
    println!(
        "{}",
        json!({"receipt": id, "verified": problems.is_empty(), "problems": problems})
    );
    ExitCode::from(u8::from(!problems.is_empty()))
}
