//! The git plumbing a receipt needs: the checkout's top and origin, and the working tree's id.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::Error;

pub fn git(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> Result<String, Error> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args).stdin(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().map_err(|source| Error::Spawn {
        program: "git".into(),
        source,
    })?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(Error::Git(format!(
            "git {}: {}",
            args.join(" "),
            err.trim()
        )))
    }
}

pub fn toplevel(cwd: &Path) -> Result<PathBuf, Error> {
    git(cwd, &["rev-parse", "--show-toplevel"], &[])
        .map(PathBuf::from)
        .map_err(|_| Error::Usage(format!("{} is not inside a git checkout", cwd.display())))
}

/// `OWNER/NAME` of a GitHub remote URL, in its https, ssh or scp-like form.
pub fn github_repo(url: &str) -> Option<String> {
    let path = [
        "git@github.com:",
        "https://github.com/",
        "https://git@github.com/",
        "ssh://git@github.com/",
        "ssh://github.com/",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))?;
    let path = path.strip_suffix('/').unwrap_or(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/'))
        .then(|| format!("{owner}/{name}"))
}

pub fn origin_repo(top: &Path) -> Result<String, Error> {
    let url = git(top, &["config", "--get", "remote.origin.url"], &[])
        .map_err(|_| Error::Usage(format!("{} has no origin remote", top.display())))?;
    github_repo(&url)
        .ok_or_else(|| Error::Usage(format!("origin {url} is not a GitHub repository")))
}

/// The tree of the working directory, uncommitted changes included and ignored files excluded, without touching the real index.
pub fn working_tree(top: &Path) -> Result<String, Error> {
    let index = TempIndex::new()?;
    let real = PathBuf::from(git(top, &["rev-parse", "--git-path", "index"], &[])?);
    let real = if real.is_absolute() {
        real
    } else {
        top.join(real)
    };
    if real.is_file() {
        std::fs::copy(&real, &index.0)?;
    }
    let env = [("GIT_INDEX_FILE", index.0.as_path())];
    git(top, &["add", "-A"], &env)?;
    git(top, &["write-tree"], &env)
}

/// The paths that differ between two trees.
pub fn changed_paths(dir: &Path, a: &str, b: &str) -> Vec<String> {
    git(dir, &["diff-tree", "-r", "--name-only", a, b], &[])
        .map(|out| out.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

pub fn summarize(paths: &[String], limit: usize) -> String {
    let mut s = paths
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if paths.len() > limit {
        s.push_str(&format!(" and {} more", paths.len() - limit));
    }
    s
}

struct TempIndex(PathBuf);

impl TempIndex {
    fn new() -> Result<Self, Error> {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-index-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(TempIndex(dir.join("index")))
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        if let Some(dir) = self.0.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_urls() {
        for url in [
            "git@github.com:o/r.git",
            "https://github.com/o/r",
            "https://github.com/o/r.git",
            "https://github.com/o/r/",
            "ssh://git@github.com/o/r.git",
        ] {
            assert_eq!(github_repo(url).as_deref(), Some("o/r"), "{url}");
        }
        for url in [
            "https://gitlab.com/o/r",
            "git@github.com:o",
            "https://github.com/o/r/x",
        ] {
            assert_eq!(github_repo(url), None, "{url}");
        }
    }

    #[test]
    fn summary() {
        let paths: Vec<String> = (0..12).map(|i| format!("f{i}")).collect();
        assert_eq!(summarize(&paths[..2], 10), "f0, f1");
        assert!(summarize(&paths, 10).ends_with("f9 and 2 more"));
    }
}
