use std::path::PathBuf;

use podio_state::{Actor, Store};

/// The scope and actor a record command runs as, and where its store lives.
#[derive(Debug, Clone, clap::Args)]
pub(crate) struct Ctx {
    /// The scope whose store to open.
    #[arg(long, short = 's', global = true, env = "PODIO_SCOPE")]
    pub scope: Option<String>,
    /// Who is acting: central (the default), or domain/<name>, task/<name>, user/<login>, kit/<part>.
    #[arg(long = "as", global = true, env = "PODIO_ACTOR")]
    pub actor: Option<String>,
}

impl Ctx {
    pub(crate) fn actor(&self) -> Result<Actor, String> {
        match self.actor.as_deref().filter(|a| !a.is_empty()) {
            None => Ok(Actor::Central),
            Some(a) => Actor::parse(a).map_err(|e| e.to_string()),
        }
    }

    pub(crate) fn scope(&self) -> Result<&str, String> {
        self.scope
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "no scope: pass --scope or set PODIO_SCOPE".to_string())
    }

    /// `<root>/<scope>/<file>`: root from `PODIO_STATE_ROOT`, else `~/.local/share/podio`;
    /// file from `PODIO_STATE_FILE`, else `state.db`.
    pub(crate) fn store_path(&self) -> Result<PathBuf, String> {
        let root = crate::paths::state_root()?;
        let file = crate::paths::state_file()?;
        Ok(root.join(self.scope()?).join(file))
    }

    /// Read-write, unless `PODIO_READ_ONLY` is set: then every write through the store fails,
    /// which is how `podio shadow` runs the candidate engine against the live store.
    pub(crate) fn open(&self) -> Result<Store, String> {
        if std::env::var_os("PODIO_READ_ONLY").is_some_and(|v| !v.is_empty()) {
            return self.open_read_only();
        }
        if let Some(s) = crate::web::broker::open(self.scope()?, false) {
            return s;
        }
        Store::open(self.store_path()?, self.scope()?).map_err(|e| e.to_string())
    }

    /// Opens without creating, so a read never makes an empty store.
    pub(crate) fn open_read_only(&self) -> Result<Store, String> {
        if let Some(s) = crate::web::broker::open(self.scope()?, true) {
            return s;
        }
        let path = self.store_path()?;
        if !path.exists() {
            return Err(format!("no store at {}", path.display()));
        }
        Store::open_read_only(path, self.scope()?).map_err(|e| e.to_string())
    }
}
