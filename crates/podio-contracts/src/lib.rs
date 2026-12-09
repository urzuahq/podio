//! podio's contracts: settlement v1, receipt v1, repo config v1 and task v1, as specified in `spec/`.

pub mod jcs;
pub mod receipt;
pub mod repo_config;
pub mod settlement;
pub mod task;

mod check;

pub use receipt::Receipt;
pub use repo_config::RepoConfig;
pub use settlement::Settlement;
pub use task::Task;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not valid YAML: {0}")]
    Yaml(#[from] yaml_serde::Error),
    #[error("{field}: {message}")]
    Field { field: String, message: String },
    #[error("id is {stated}, contents hash to {computed}")]
    IdMismatch { stated: String, computed: String },
    #[error("signature doesn't verify")]
    Signature,
}

impl Error {
    pub(crate) fn field(field: impl Into<String>, message: impl Into<String>) -> Self {
        Error::Field {
            field: field.into(),
            message: message.into(),
        }
    }
}
