use std::path::PathBuf;

use podio_state::{Actor, Store};

/// The scope and actor a record command runs as, and where its store lives.
#[derive(Debug, Clone, clap::Args)]
pub struct Ctx {
    /// The scope whose store to open.
    #[arg(long, short = 's', global = true, env = "PODIO_SCOPE")]
    pub scope: Option<String>,
    /// Who is acting: central, or domain/<name>, task/<name>, user/<login>, kit/<part>.
    #[arg(
        long = "as",
        global = true,
        env = "PODIO_ACTOR",
        default_value = "central"
    )]
    pub actor: String,
}

#[expect(dead_code, reason = "the record and message commands use it")]
impl Ctx {
    pub fn actor(&self) -> Result<Actor, String> {
        if self.actor.is_empty() {
            return Ok(Actor::Central);
        }
        Actor::parse(&self.actor).map_err(|e| e.to_string())
    }

    pub fn scope(&self) -> Result<&str, String> {
        self.scope
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "no scope: pass --scope or set PODIO_SCOPE".to_string())
    }

    /// `<root>/<scope>/<file>`: root from `PODIO_STATE_ROOT`, else `~/.local/share/podio`;
    /// file from `PODIO_STATE_FILE`, else `state.db`.
    pub fn store_path(&self) -> Result<PathBuf, String> {
        let root = match std::env::var_os("PODIO_STATE_ROOT").filter(|r| !r.is_empty()) {
            Some(r) => PathBuf::from(r),
            None => std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(".local/share/podio"))
                .ok_or("no HOME and no PODIO_STATE_ROOT")?,
        };
        let file = std::env::var("PODIO_STATE_FILE")
            .ok()
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| "state.db".into());
        if file == "." || file == ".." || file.contains('/') || file.contains('\\') {
            return Err(format!(
                "PODIO_STATE_FILE {file:?}: a file name, not a path"
            ));
        }
        Ok(root.join(self.scope()?).join(file))
    }

    pub fn open(&self) -> Result<Store, String> {
        Store::open(self.store_path()?, self.scope()?).map_err(|e| e.to_string())
    }

    /// Opens without creating, so a read never makes an empty store.
    pub fn open_read_only(&self) -> Result<Store, String> {
        let path = self.store_path()?;
        if !path.exists() {
            return Err(format!("no store at {}", path.display()));
        }
        Store::open_read_only(path, self.scope()?).map_err(|e| e.to_string())
    }
}
