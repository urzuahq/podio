use std::process::{Command, ExitCode};

use serde_json::{json, Value};

use crate::scope::Ctx;

/// Top-level verbs older threads still type; each runs the command that replaced it.
#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// Replaced by `podio inbox <id>`: one inbox item in full; a domain is refused.
    Read { id: String },
    /// Replaced by `podio inbox <id> --peek`: one inbox item in full; a domain is refused.
    Show { id: String },
    /// Replaced by `podio page cards`.
    Card {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Replaced by `podio messages list`.
    Sent,
    /// Replaced by `podio todo list --all`.
    Todos,
    /// Replaced by `podio learn`: the domain's lessons, or adds one.
    Lesson {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Replaced by `podio pr hold <pr> ...`; `hold list` is `podio pr list`.
    Hold {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Replaced by `podio send --kind ask <to> <message>`.
    Ask {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Retired: a charter is a kit skill, read with `podio skill show <name>`.
    Charter {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    let domain = matches!(ctx.actor(), Ok(podio_state::Actor::Domain(_)));
    match cmd {
        Cmd::Read { .. } | Cmd::Show { .. } if domain => {
            println!(
                "{}",
                json!({
                    "refused": "read",
                    "why": "a domain's inbox has no per-item view; it is read whole",
                    "replaced_by": "podio inbox --peek",
                })
            );
            ExitCode::from(2)
        }
        Cmd::Read { id } => replace(ctx, &["inbox", &id]),
        Cmd::Show { id } => replace(ctx, &["inbox", &id, "--peek"]),
        Cmd::Card { args } => {
            let rest = args.strip_prefix(&["show".to_string()]).unwrap_or(&args);
            replace(ctx, &prefixed(&["page", "cards"], rest))
        }
        Cmd::Sent => replace(ctx, &["messages", "list"]),
        Cmd::Todos => replace(ctx, &["todo", "list", "--all"]),
        Cmd::Lesson { args } => replace(ctx, &prefixed(&["learn"], &args)),
        Cmd::Hold { args } if args.first().map(String::as_str) == Some("list") => {
            replace(ctx, &prefixed(&["pr", "list"], &args[1..]))
        }
        Cmd::Hold { args } => replace(ctx, &prefixed(&["pr", "hold"], &args)),
        Cmd::Ask { args } => replace(ctx, &prefixed(&["send", "--kind", "ask"], &args)),
        Cmd::Charter { .. } => {
            println!(
                "{}",
                json!({
                    "refused": "charter",
                    "why": "a charter is part of a kit skill's prompt; there is no charter command",
                    "replaced_by": "podio skill show <name>",
                })
            );
            ExitCode::from(2)
        }
    }
}

fn prefixed<'a>(head: &[&'a str], tail: &'a [String]) -> Vec<&'a str> {
    head.iter()
        .copied()
        .chain(tail.iter().map(String::as_str))
        .collect()
}

fn replace(ctx: &Ctx, args: &[&str]) -> ExitCode {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("podio: {e}");
            return ExitCode::from(2);
        }
    };
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .env_remove("PODIO_FALLBACK")
        .stdin(std::process::Stdio::inherit());
    if let Some(s) = &ctx.scope {
        cmd.env("PODIO_SCOPE", s);
    }
    if let Some(a) = &ctx.actor {
        cmd.env("PODIO_ACTOR", a);
    }
    let out = match cmd.stderr(std::process::Stdio::inherit()).output() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("podio: {e}");
            return ExitCode::from(2);
        }
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let output = serde_json::from_str::<Value>(text.trim()).unwrap_or_else(|_| json!(text));
    let code = out.status.code().unwrap_or(2);
    println!(
        "{}",
        json!({
            "replaced_by": format!("podio {}", args.join(" ")),
            "exit": code,
            "output": output,
        })
    );
    ExitCode::from(u8::try_from(code).unwrap_or(2))
}
