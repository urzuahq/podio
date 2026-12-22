//! podio's receipts (spec/receipt.md): issue one for a command run against the working tree, and verify one against a pull request head.

pub mod git;
pub mod prove;
pub mod settle;
pub mod verify;

mod time;

pub use prove::{hostname_command, prove, sign, Proved};
pub use settle::{settle, settle_by, Check, Rule, Settled, Status};
pub use verify::{verify, PullHead};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Git(String),
    #[error("can't run {program}: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Contract(#[from] podio_contracts::Error),
    #[error("{0}")]
    Usage(String),
}
