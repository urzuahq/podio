//! garita's risk verdict on a PR head, run in a temporary worktree of this machine's checkout.

use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use super::run::{git_bare, no_repo_code};
use super::{has_commit, repo_arg, tool_env, FETCH_TIMEOUT};

const GARITA_LIMIT: Duration = Duration::from_secs(60);

/// `garita risk` for `head` against the commit `base`: its `risk` object.
pub(crate) fn risk_at(repo: &str, number: &str, head: &str, base: &str) -> Result<Value, String> {
    let checkout = repo_arg(repo, "garita").map_err(|e| e.0)?;
    for (sha, spec) in [(head, format!("pull/{number}/head")), (base, base.into())] {
        if !has_commit(&checkout, sha) {
            let fetch = ["fetch", "--quiet", "origin", &spec];
            let (_, _, err) = git_bare(&checkout, &fetch, FETCH_TIMEOUT);
            if !has_commit(&checkout, sha) {
                return Err(format!("can't fetch {sha} from {repo}: {err}"));
            }
        }
    }
    let wt =
        super::audit::Worktree::at(&checkout, head, FETCH_TIMEOUT, "garita").map_err(|e| e.0)?;
    let garita = crate::web::isolated::garita()?;
    let mut cmd = Command::new(&garita);
    cmd.args(["risk", "--base", base]).current_dir(&wt.path);
    no_repo_code(tool_env(&mut cmd), &wt.path)?;
    let ran = super::run::bounded(cmd, GARITA_LIMIT);
    if let Some(e) = &ran.spawn_error {
        return Err(format!("can't run {}: {e}", garita.display()));
    }
    let doc: Value = serde_json::from_slice(&ran.out).unwrap_or(Value::Null);
    let risk = &doc["risk"];
    if risk["class"].as_str().is_none_or(str::is_empty)
        || !risk["needs_person"].is_boolean()
        || doc.get("commit").is_some_and(|c| c != head)
    {
        let why = doc["error"].as_str().map_or_else(
            || {
                if ran.timed_out {
                    "it timed out".into()
                } else {
                    ran.err_tail(400)
                }
            },
            str::to_string,
        );
        return Err(format!("garita gave no verdict: {why}"));
    }
    Ok(risk.clone())
}
