//! Asking the repo's gate whether a write needs a person: `garita policy` per path, against the
//! default branch as last fetched (no fetch: the hook runs before every write).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::records::github::run_bounded;

const GIT_LIMIT: Duration = Duration::from_secs(3);
const GARITA_LIMIT: Duration = Duration::from_secs(10);
const BASES: [&str; 3] = ["origin/HEAD", "origin/main", "origin/master"];

/// What the gate says about one write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// No person needed, or the path is outside any repository.
    Allow,
    /// The gate couldn't read its policy, which it answers as allow: logged, not refused.
    Warn(String),
    /// A person decides before the write.
    Ask {
        class: String,
    },
    Refuse {
        reason: String,
        class: String,
    },
    /// podio couldn't get an answer; under `writes.refuse_before` that refuses.
    Unanswered(String),
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    crate::proof::tool_env(&mut cmd);
    let (ok, out, _) = run_bounded(cmd, GIT_LIMIT);
    ok.then(|| out.trim().to_string()).filter(|o| !o.is_empty())
}

fn nearest_dir(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|a| a.is_dir())
        .map(Path::to_path_buf)
}

#[cfg(unix)]
fn root_id(dir: &Path) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(format!("{}:{}", m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn root_id(_: &Path) -> Result<String, String> {
    Err("the gate's root id needs a unix filesystem".into())
}

fn garita() -> String {
    std::env::var("PODIO_GARITA")
        .ok()
        .filter(|g| !g.is_empty())
        .unwrap_or_else(|| "garita".into())
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// The gate's answer for writing `path` (absolute and resolved).
pub(super) fn ask(path: &Path) -> Answer {
    let Some(dir) = nearest_dir(path) else {
        return Answer::Allow;
    };
    let Some(top) = git(&dir, &["rev-parse", "--show-toplevel"]) else {
        return Answer::Allow;
    };
    let top = PathBuf::from(top);
    let Ok(rel) = path.strip_prefix(&top) else {
        return Answer::Unanswered(format!(
            "{} is not under its work tree {}",
            path.display(),
            top.display()
        ));
    };
    let Some(git_dir) = git(&top, &["rev-parse", "--absolute-git-dir"]) else {
        return Answer::Unanswered(format!("no git dir for {}", top.display()));
    };
    let base = BASES.iter().find_map(|b| {
        git(
            &top,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/remotes/{b}^{{commit}}"),
            ],
        )
    });
    let Some(base) = base else {
        return Answer::Warn(format!(
            "{} has no fetched default branch ({}), so its gate policy can't be read",
            top.display(),
            BASES.join(", ")
        ));
    };
    let id = match root_id(&top) {
        Ok(id) => id,
        Err(e) => return Answer::Unanswered(e),
    };
    let mut cmd = Command::new(garita());
    cmd.arg("policy")
        .arg("--git-dir")
        .arg(&git_dir)
        .arg("--work-tree")
        .arg(&top)
        .args(["--root-id", &id, "--base", &base, "--path"])
        .arg(rel);
    crate::proof::tool_env(&mut cmd);
    let (_, out, err) = run_bounded(cmd, GARITA_LIMIT);
    read(&out, &err)
}

/// One `garita policy` report, for a single path.
fn read(out: &str, err: &str) -> Answer {
    let Ok(v) = serde_json::from_str::<Value>(out) else {
        let why = err.trim();
        return Answer::Unanswered(format!(
            "garita policy gave no report{}",
            if why.is_empty() {
                String::new()
            } else {
                format!(": {why}")
            }
        ));
    };
    if v.get("status").and_then(Value::as_str) == Some("not-run") {
        let e = v.get("error").cloned().unwrap_or(Value::Null);
        let why = format!("garita policy did not run: {}", text(&e, "message"));
        return if text(&e, "kind") == "environment" {
            Answer::Warn(why)
        } else {
            Answer::Unanswered(why)
        };
    }
    let Some(p) = v.pointer("/policy/paths/0") else {
        return Answer::Unanswered("garita policy's report has no path".into());
    };
    let class = p
        .get("class")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .to_string();
    match p
        .get("kind")
        .or_else(|| p.get("mode"))
        .and_then(Value::as_str)
    {
        Some("allow") => match p.get("source").and_then(Value::as_str) {
            Some("not-read") => Answer::Warn("garita couldn't read the policy at the base".into()),
            _ => Answer::Allow,
        },
        Some("ask") => Answer::Ask { class },
        Some("refuse") => Answer::Refuse {
            reason: text(p, "reason"),
            class,
        },
        other => Answer::Unanswered(format!("garita policy answered {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_garitas_answers() {
        let one = |path: &str| {
            format!(r#"{{"schema_version":1,"status":"fail","policy":{{"paths":[{path}]}}}}"#)
        };
        assert_eq!(
            read(
                &one(r#"{"path":"README.md","kind":"allow","class":"routine","source":"matched"}"#),
                ""
            ),
            Answer::Allow
        );
        assert_eq!(
            read(
                &one(
                    r#"{"path":"LICENSE","kind":"refuse","reason":"needs-person","class":"protected"}"#
                ),
                ""
            ),
            Answer::Refuse {
                reason: "needs-person".into(),
                class: "protected".into()
            }
        );
        assert_eq!(
            read(&one(r#"{"path":"x","kind":"ask","class":"guarded"}"#), ""),
            Answer::Ask {
                class: "guarded".into()
            }
        );
        assert!(matches!(
            read(
                r#"{"status":"not-run","error":{"kind":"environment","message":"git failed"}}"#,
                ""
            ),
            Answer::Warn(_)
        ));
        assert!(matches!(read("", "boom"), Answer::Unanswered(e) if e.contains("boom")));
    }
}
