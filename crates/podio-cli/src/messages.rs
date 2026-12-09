use std::process::ExitCode;

use crate::scope::Ctx;

#[derive(clap::Subcommand)]
pub enum Cmd {
    #[command(hide = true, name = "__messages")]
    Placeholder,
}

pub fn run(cmd: Cmd, _ctx: &Ctx) -> ExitCode {
    match cmd {
        Cmd::Placeholder => ExitCode::SUCCESS,
    }
}
