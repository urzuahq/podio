//! The vendored ui-kit release the page serves; `ui-kit/MANIFEST` names its tag and file hashes.

pub(super) const MANIFEST: &str = include_str!("ui-kit/MANIFEST");
pub(super) const CSS: &str = include_str!("ui-kit/ui-kit.css");
pub(super) const JS: &str = include_str!("ui-kit/ui-kit.js");
pub(super) const MAP: &str = include_str!("ui-kit/ui-kit.js.map");

/// The pinned release tag, from the manifest's `tag` line.
pub(super) fn tag() -> &'static str {
    MANIFEST
        .lines()
        .find_map(|l| l.strip_prefix("tag "))
        .map_or("", str::trim)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn hex(s: &str) -> String {
        Sha256::digest(s.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn manifest_hashes_match_the_vendored_files() {
        for (name, body) in [
            ("ui-kit.css", CSS),
            ("ui-kit.js", JS),
            ("ui-kit.js.map", MAP),
        ] {
            let line = MANIFEST
                .lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(' '))
                .unwrap_or_else(|| panic!("{name} missing from the manifest"));
            assert_eq!(line.trim(), hex(body), "{name} differs from the pinned tag");
        }
        assert!(tag().starts_with('v'), "{MANIFEST}");
    }
}
