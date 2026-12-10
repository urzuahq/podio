use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};
use podio_contracts::Task;
use podio_receipts::PullHead;
use serde_json::json;

mod fallback;
mod guard;
mod messages;
mod paths;
mod prompt;
mod proof;
mod record;
mod records;
mod relay;
mod scope;
mod settings;

const USAGE: u8 = 2;

#[derive(Parser)]
#[command(
    name = "podio",
    version,
    about = "podio: agents do the work, a person decides"
)]
struct Cli {
    #[command(flatten)]
    ctx: scope::Ctx,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(flatten)]
    Records(records::Cmd),
    #[command(flatten)]
    Messages(messages::Cmd),
    #[command(flatten)]
    Relay(relay::Cmd),
    #[command(flatten)]
    Proof(proof::Cmd),
    #[command(flatten)]
    Prompt(prompt::Cmd),
    #[command(flatten)]
    Guard(guard::Cmd),
    /// Every configuration key with its default, and the effective value and where it came from.
    Config(settings::Args),
    /// Verify a receipt against a pull request head: valid, same repo, exit 0, same tree.
    Verify {
        receipt: PathBuf,
        /// OWNER/REPO@<full head sha>; the head must exist in the checkout.
        #[arg(long)]
        pr: PullHead,
        #[arg(long, default_value = ".")]
        checkout: PathBuf,
    },
    /// Work with task contracts (task.v1).
    Task {
        #[command(subcommand)]
        command: TaskCmd,
    },
}

#[derive(Subcommand)]
enum TaskCmd {
    /// Validate a task and print its content id, or the errors.
    Check {
        /// A task file, or `-` for stdin.
        file: PathBuf,
    },
    /// Print the task as an executor receives it: `internal` removed.
    Redact {
        /// A task file, or `-` for stdin.
        file: PathBuf,
    },
}

fn main() -> ExitCode {
    if let Some(code) = record::wrap(&Cli::command()) {
        return code;
    }
    if let Some(code) = relay::route() {
        return code;
    }
    if let Some(e) = fallback::maybe_exec(&Cli::command()) {
        return fail(format!("can't run PODIO_FALLBACK: {e}"));
    }
    let cli = Cli::parse();
    match cli.command {
        Cmd::Records(c) => records::run(c, &cli.ctx),
        Cmd::Messages(c) => messages::run(c, &cli.ctx),
        Cmd::Relay(c) => relay::run(c, &cli.ctx),
        Cmd::Proof(c) => proof::run(c, &cli.ctx),
        Cmd::Prompt(c) => prompt::run(c),
        Cmd::Guard(c) => guard::run(c, &cli.ctx),
        Cmd::Config(a) => settings::run(a, &cli.ctx),
        Cmd::Verify {
            receipt,
            pr,
            checkout,
        } => verify(&receipt, &pr, &checkout),
        Cmd::Task { command } => match command {
            TaskCmd::Check { file } => task_check(&file),
            TaskCmd::Redact { file } => task_redact(&file),
        },
    }
}

fn fail(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("podio: {message}");
    ExitCode::from(USAGE)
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

fn read_task(file: &Path) -> Result<Task, String> {
    let mut text = String::new();
    if file == Path::new("-") {
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("can't read stdin: {e}"))?;
    } else {
        text = std::fs::read_to_string(file)
            .map_err(|e| format!("can't read {}: {e}", file.display()))?;
    }
    Task::from_json(&text).map_err(|e| e.to_string())
}

fn task_failed(error: String) -> ExitCode {
    println!("{}", json!({"ok": false, "errors": [error]}));
    ExitCode::from(1)
}

fn task_check(file: &Path) -> ExitCode {
    match read_task(file).and_then(|t| t.id().map_err(|e| e.to_string())) {
        Ok(id) => {
            println!("{}", json!({"ok": true, "id": id}));
            ExitCode::SUCCESS
        }
        Err(e) => task_failed(e),
    }
}

fn task_redact(file: &Path) -> ExitCode {
    match read_task(file) {
        Ok(task) => {
            let redacted =
                serde_json::to_string_pretty(&task.redacted()).expect("a task serializes");
            println!("{redacted}");
            ExitCode::SUCCESS
        }
        Err(e) => task_failed(e),
    }
}
