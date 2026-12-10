//! Where this engine keeps its files on a machine. During the cutover each can be pointed at the
//! running engine's: `PODIO_STATE_ROOT`/`PODIO_STATE_FILE` at its stores, `PODIO_CONFIG_ROOT` at
//! its configuration (launch vars, hosts) and `PODIO_KIT` at its prompt templates and profiles.

use std::path::PathBuf;

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn home() -> Option<PathBuf> {
    var("HOME")
}

/// `PODIO_STATE_ROOT`, else `~/.local/share/podio`: each scope's folder, plus `marks` and `guard`.
pub(crate) fn state_root() -> Result<PathBuf, String> {
    var("PODIO_STATE_ROOT")
        .or_else(|| home().map(|h| h.join(".local/share/podio")))
        .ok_or_else(|| "no HOME and no PODIO_STATE_ROOT".to_string())
}

/// `PODIO_STATE_FILE`, else `state.db`: the store's file name inside its scope's folder.
pub(crate) fn state_file() -> Result<String, String> {
    let file = std::env::var("PODIO_STATE_FILE")
        .ok()
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| "state.db".into());
    if file == "." || file == ".." || file.contains('/') || file.contains('\\') {
        return Err(format!(
            "PODIO_STATE_FILE {file:?}: a file name, not a path"
        ));
    }
    Ok(file)
}

/// `PODIO_CONFIG_ROOT`, else `~/.config/podio`: `launch/<scope>/<thread>.json` and `hosts.json`.
pub(crate) fn config_root() -> Option<PathBuf> {
    var("PODIO_CONFIG_ROOT").or_else(|| home().map(|h| h.join(".config/podio")))
}

/// `PODIO_KIT`, else `<config root>/kit`: the tier templates, `prompt-profiles/` and `profiles.json`.
pub(crate) fn kit() -> Option<PathBuf> {
    var("PODIO_KIT").or_else(|| config_root().map(|c| c.join("kit")))
}

/// `~/.cache/podio`: per-session caches the hooks keep.
pub(crate) fn cache_root() -> Option<PathBuf> {
    home().map(|h| h.join(".cache/podio"))
}

/// `PODIO_FALLBACK_LOG`, else `$XDG_STATE_HOME/podio/fallback.jsonl`, else
/// `~/.local/state/podio/fallback.jsonl`: one line per hand-off to `PODIO_FALLBACK`.
pub(crate) fn fallback_log() -> Option<PathBuf> {
    var("PODIO_FALLBACK_LOG").or_else(|| {
        var("XDG_STATE_HOME")
            .or_else(|| home().map(|h| h.join(".local/state")))
            .map(|s| s.join("podio/fallback.jsonl"))
    })
}
