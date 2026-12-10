//! Accept: set a record's Status to Accepted on its working branch, in a throwaway worktree, as
//! the clicking answerer's GitHub login, and push. The repo turns it on with `page.accept` in its
//! config on the default branch, so a branch can't switch its own repo on.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value};

use crate::records::common::py_str;
use crate::records::github::{config_label, gh, repo_config_text, run_bounded};

const GIT_TIMEOUT: Duration = Duration::from_secs(60);
const COMMIT_TIMEOUT: Duration = Duration::from_secs(300);
const PUSH_TIMEOUT: Duration = Duration::from_secs(120);

static BRANCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._/-]{1,200}$").expect("pattern compiles"));
static RECORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Z]+-[0-9]+)(?:-[A-Za-z0-9._-]*)?\.md$").expect("pattern compiles")
});
static FIELD_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z][A-Za-z0-9-]*(?: [A-Za-z][A-Za-z0-9-]*)?$").expect("pattern compiles")
});
static GITHUB_REMOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:git@github\.com:|(?:https|ssh)://(?:git@)?github\.com/)([^/]+)/([^/]+?)(?:\.git)?/?$",
    )
    .expect("pattern compiles")
});

#[derive(Debug)]
pub(super) struct Done {
    pub commit: String,
    pub url: Option<String>,
}

#[derive(Debug)]
struct Setup {
    from: Vec<String>,
    check: Option<String>,
    prepare: Option<String>,
    decider: Map<String, Value>,
    date: Map<String, Value>,
}

/// What git and the repo's check commands run with: a user service starts with a bare PATH.
fn tool_path() -> String {
    let mut path: Vec<PathBuf> = std::env::var_os("PATH").map_or_else(
        || vec!["/usr/bin".into(), "/bin".into()],
        |p| std::env::split_paths(&p).collect(),
    );
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for extra in [home.join(".local/bin"), home.join(".cargo/bin")] {
            if !path.contains(&extra) {
                path.push(extra);
            }
        }
    }
    std::env::join_paths(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn git(dir: &Path, args: &[&str], limit: Duration) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("PATH", tool_path())
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    let (ok, out, err) = run_bounded(cmd, limit);
    if ok {
        Ok(out)
    } else {
        let all = format!("{err}{out}");
        let all = all.trim();
        let start = all.len().saturating_sub(3000);
        Err(all.get(start..).unwrap_or(all).to_string())
    }
}

fn valid_branch(b: &str) -> bool {
    BRANCH.is_match(b)
        && !b.starts_with('-')
        && !b.contains("..")
        && Command::new("git")
            .args(["check-ref-format", "--branch", b])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

fn record_ok(p: &str) -> bool {
    let path = Path::new(p);
    !p.is_empty()
        && !path.is_absolute()
        && !path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| RECORD.is_match(n))
}

fn origin_repo(dir: &Path) -> Option<String> {
    let url = git(dir, &["config", "--get", "remote.origin.url"], GIT_TIMEOUT).ok()?;
    let m = GITHUB_REMOTE.captures(url.trim())?;
    Some(format!("{}/{}", &m[1], &m[2]))
}

fn setup(repo: &str) -> Result<Setup, String> {
    let label = config_label();
    let text = repo_config_text(repo)?
        .ok_or_else(|| format!("{repo} has no {label} on its default branch"))?;
    let doc: Value =
        yaml_serde::from_str(&text).map_err(|e| format!("{repo}'s {label} doesn't parse: {e}"))?;
    let acc = match doc.get("page").and_then(|p| p.get("accept")) {
        Some(Value::Bool(true)) => Value::Object(Map::new()),
        Some(v @ Value::Object(_)) => v.clone(),
        _ => return Err(format!("{repo}'s {label} doesn't set page.accept")),
    };
    let command = |k: &str| -> Result<Option<String>, String> {
        match acc.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!(
                "{repo}'s {label}: page.accept.{k} must be a command string"
            )),
        }
    };
    let from = match acc.get("from") {
        None => vec!["Proposed".to_string()],
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| x.as_str().unwrap_or_default().to_string())
            .collect(),
        Some(_) => Vec::new(),
    };
    if from.is_empty() || from.iter().any(|f| f.is_empty() || f == "Accepted") {
        return Err(format!(
            "{repo}'s {label}: page.accept.from must be a list of statuses other than Accepted"
        ));
    }
    let fields = |name: &str, default: &str| -> Result<Map<String, Value>, String> {
        let v = acc
            .get(name)
            .cloned()
            .unwrap_or_else(|| Value::String(default.into()));
        let map = match v {
            Value::Object(m) => m,
            other => Map::from_iter([(String::new(), other)]),
        };
        if map
            .values()
            .all(|x| x.as_str().is_some_and(|s| FIELD_KEY.is_match(s)))
        {
            Ok(map)
        } else {
            Err(format!("{repo}'s {label}: page.accept.{name} must be a field name, or a map of record folder to field name"))
        }
    };
    Ok(Setup {
        check: command("check")?,
        prepare: command("prepare")?,
        from,
        decider: fields("decider", "Deciders")?,
        date: fields("date", "Accepted")?,
    })
}

/// The header field a `page.accept.<name>` map names for `record`: its longest matching folder.
fn field_for(map: &Map<String, Value>, record: &str, default: &str) -> String {
    map.iter()
        .filter(|(k, _)| {
            k.is_empty()
                || record == *k
                || record.starts_with(&format!("{}/", k.trim_end_matches('/')))
        })
        .max_by_key(|(k, _)| k.len())
        .and_then(|(_, v)| v.as_str())
        .unwrap_or(default)
        .to_string()
}

fn default_branch(dir: &Path, repo: &str) -> Option<String> {
    let (ok, out, _) = gh(&["api", &format!("repos/{repo}"), "--jq", ".default_branch"]);
    if ok && !out.trim().is_empty() {
        return Some(out.trim().to_string());
    }
    git(
        dir,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        GIT_TIMEOUT,
    )
    .ok()
    .map(|s| s.trim().trim_start_matches("origin/").to_string())
    .filter(|s| !s.is_empty())
}

fn fetch(dir: &Path, branch: &str) -> Result<String, String> {
    git(
        dir,
        &[
            "fetch",
            "--quiet",
            "origin",
            &format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"),
        ],
        GIT_TIMEOUT,
    )
    .map_err(|e| format!("fetch failed: {e}"))?;
    git(
        dir,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{branch}^{{commit}}"),
        ],
        GIT_TIMEOUT,
    )
    .map(|s| s.trim().to_string())
}

/// A branch with no commits of its own moves to the default branch's tip, so the page works from
/// current policy; one ahead and behind keeps its tip, with a note for any error.
fn catch_up(dir: &Path, branch: &str, sha: String, default: &str) -> (String, Option<String>) {
    let Ok(tip) = fetch(dir, default) else {
        return (sha, None);
    };
    let count = |range: String| {
        git(dir, &["rev-list", "--count", &range], GIT_TIMEOUT)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
    };
    let (Some(ahead), Some(behind)) = (
        count(format!("{tip}..{sha}")),
        count(format!("{sha}..{tip}")),
    ) else {
        return (sha, None);
    };
    match (ahead, behind) {
        (_, 0) => (sha, None),
        (0, _) => (tip, None),
        _ => (sha, Some(format!("{branch} is {behind} commit(s) behind {default}; if {default} already fixes this, rebase {branch} and try again"))),
    }
}

fn front_matter(text: &str) -> Option<(Vec<String>, usize)> {
    let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.first().map(|l| l.trim()) != Some("---") {
        return None;
    }
    let end = (1..lines.len()).find(|&i| lines[i].trim() == "---")?;
    Some((lines, end))
}

fn field(lines: &[String], end: usize, key: &str) -> Option<usize> {
    (1..end).find(|&i| {
        lines[i]
            .strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with(':'))
    })
}

fn status_of(lines: &[String], end: usize) -> Option<String> {
    let i = field(lines, end, "Status")?;
    let v = lines[i].split_once(':')?.1.trim();
    Some(v.trim_matches(|c| c == '\'' || c == '"').to_string())
}

fn set_field(lines: &mut Vec<String>, end: usize, key: &str, value: &str) -> usize {
    if let Some(i) = field(lines, end, key) {
        lines[i] = format!("{key}: {value}");
        end
    } else {
        lines.insert(end, format!("{key}: {value}"));
        end + 1
    }
}

/// The record with Status Accepted, its accepted date, its decider and any extra fields set.
fn accept_text(
    text: &str,
    decider: &str,
    day: &str,
    from: &[String],
    sets: &[(String, String)],
    decider_key: &str,
    date_key: &str,
) -> Result<String, String> {
    let (mut lines, mut end) = front_matter(text).ok_or("the record has no front matter")?;
    let status = status_of(&lines, end);
    if !status.as_ref().is_some_and(|s| from.contains(s)) {
        return Err(format!(
            "Status is {}, not {}",
            status.as_deref().unwrap_or("missing"),
            from.join(" or ")
        ));
    }
    let si = field(&lines, end, "Status").ok_or("no Status")?;
    lines[si] = "Status: Accepted".into();
    if let Some(i) = field(&lines, end, date_key) {
        lines[i] = format!("{date_key}: {day}");
    } else {
        let at = field(&lines, end, "Date").unwrap_or(si) + 1;
        lines.insert(at, format!("{date_key}: {day}"));
        end += 1;
    }
    end = set_field(&mut lines, end, decider_key, decider);
    for (k, v) in sets {
        end = set_field(&mut lines, end, k, v);
    }
    Ok(lines.join("\n"))
}

fn add_to_field(text: &str, key: &str, value: &str) -> Result<String, String> {
    let (mut lines, end) = front_matter(text).ok_or("the record has no front matter")?;
    let Some(i) = field(&lines, end, key) else {
        lines.insert(end, format!("{key}: {value}"));
        return Ok(lines.join("\n"));
    };
    let cur = lines[i]
        .split_once(':')
        .map_or("", |x| x.1)
        .trim()
        .to_string();
    if cur.starts_with(['[', '|', '>']) {
        return Err(format!("{key} is not a one-line list"));
    }
    if !cur.split(',').any(|x| x.trim() == value) {
        lines[i] = if cur.is_empty() {
            format!("{key}: {value}")
        } else {
            format!("{key}: {cur}, {value}")
        };
    }
    Ok(lines.join("\n"))
}

fn pairs(v: Option<&Value>) -> Vec<Vec<String>> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .map(|a| a.iter().map(|x| py_str(Some(x))).collect())
        .collect()
}

fn shell_step(wt: &Path, cmd: &str, record: &str) -> Option<String> {
    let Some(argv) = shlex::split(cmd).filter(|a| !a.is_empty()) else {
        return Some(format!("`{cmd}` did not run: not a command line"));
    };
    let argv: Vec<String> = argv.iter().map(|a| a.replace("{record}", record)).collect();
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..])
        .current_dir(wt)
        .env("PATH", tool_path())
        .stdin(Stdio::null());
    let (ok, out, err) = run_bounded(c, GIT_TIMEOUT);
    if ok {
        return None;
    }
    let all = format!("{err}{out}");
    let all = all.trim();
    let start = all.len().saturating_sub(3000);
    Some(format!(
        "`{cmd}` failed:\n{}",
        all.get(start..).unwrap_or(all)
    ))
}

struct Worktree<'a> {
    repo: &'a Path,
    dir: PathBuf,
}

impl Drop for Worktree<'_> {
    fn drop(&mut self) {
        let link = self.dir.join("node_modules");
        if link.is_symlink() {
            let _ = std::fs::remove_file(&link);
        }
        let dir = self.dir.to_string_lossy().into_owned();
        let _ = git(
            self.repo,
            &["worktree", "remove", "--force", &dir],
            GIT_TIMEOUT,
        );
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = git(self.repo, &["worktree", "prune"], GIT_TIMEOUT);
    }
}

/// Accepts the record a todo's `accept` names. Returns the pushed commit.
pub(super) fn run(acc: &Value, decider: &str, day: &str, todo_id: &str) -> Result<Done, String> {
    let repo_path = acc.get("repo").and_then(Value::as_str).unwrap_or_default();
    let branch = acc
        .get("branch")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let record = acc
        .get("record")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let rec_id = acc.get("id").and_then(Value::as_str).unwrap_or_default();
    if !valid_branch(branch) || !record_ok(record) || rec_id.is_empty() {
        return Err("this task has no record to accept".into());
    }
    let repo = Path::new(repo_path);
    if !repo.is_absolute() || !repo.join(".git").exists() {
        return Err(format!("{repo_path} is not a git checkout on this machine"));
    }
    let gh_repo =
        origin_repo(repo).ok_or_else(|| format!("{repo_path}'s origin is not a GitHub repo"))?;
    let setup = setup(&gh_repo)?;
    let default = default_branch(repo, &gh_repo)
        .ok_or_else(|| format!("can't tell {gh_repo}'s default branch"))?;
    if ["main", "master", default.as_str()].contains(&branch) {
        return Err(format!(
            "{branch} is a default branch; the page pushes only to a working branch"
        ));
    }
    let sha = fetch(repo, branch)?;
    let (sha, behind) = catch_up(repo, branch, sha, &default);
    let done =
        accept_on(repo, &sha, acc, &setup, decider, day, todo_id).map_err(|e| match &behind {
            Some(b) => format!("{e}\n{b}"),
            None => e,
        })?;
    Ok(Done {
        url: Some(format!("https://github.com/{gh_repo}/commit/{done}")),
        commit: done,
    })
}

fn accept_on(
    repo: &Path,
    sha: &str,
    acc: &Value,
    setup: &Setup,
    decider: &str,
    day: &str,
    todo_id: &str,
) -> Result<String, String> {
    let branch = py_str(acc.get("branch"));
    let record = py_str(acc.get("record"));
    let rec_id = py_str(acc.get("id"));
    let dir = std::env::temp_dir().join(format!(
        "podio-accept-{}-{}",
        std::process::id(),
        super::auth::b64u(&super::auth::random(6).map_err(|e| e.0)?)
    ));
    let wt = Worktree {
        repo,
        dir: dir.clone(),
    };
    git(
        repo,
        &[
            "worktree",
            "add",
            "--detach",
            "--quiet",
            &dir.to_string_lossy(),
            sha,
        ],
        GIT_TIMEOUT,
    )
    .map_err(|e| format!("worktree failed: {e}"))?;
    let rec = wt.dir.join(&record);
    if !rec.is_file() || rec.is_symlink() {
        return Err(format!("{record} is not on {branch}"));
    }
    let text = std::fs::read_to_string(&rec).map_err(|e| format!("can't read {record}: {e}"))?;
    let sets: Vec<(String, String)> = pairs(acc.get("set"))
        .into_iter()
        .filter_map(|p| Some((p.first()?.clone(), p.get(1)?.clone())))
        .collect();
    let text = accept_text(
        &text,
        decider,
        day,
        &setup.from,
        &sets,
        &field_for(&setup.decider, &record, "Deciders"),
        &field_for(&setup.date, &record, "Accepted"),
    )?;
    std::fs::write(&rec, text).map_err(|e| format!("can't write {record}: {e}"))?;
    let also = pairs(acc.get("also"));
    let mut named = vec![record.clone()];
    for a in &also {
        let (Some(path), Some(key), Some(value)) = (a.first(), a.get(1), a.get(2)) else {
            return Err("an --also entry is malformed".into());
        };
        if !record_ok(path) {
            return Err(format!("{path} is not a record path"));
        }
        let other = wt.dir.join(path);
        if !other.is_file() || other.is_symlink() {
            return Err(format!("{path} is not on {branch}"));
        }
        let t = std::fs::read_to_string(&other).map_err(|e| format!("can't read {path}: {e}"))?;
        let t = add_to_field(&t, key, value).map_err(|e| format!("{path}: {e}"))?;
        std::fs::write(&other, t).map_err(|e| format!("can't write {path}: {e}"))?;
        named.push(path.clone());
    }
    // The repo's pre-commit hook runs formatters from node_modules, which a fresh worktree lacks.
    let modules = repo.join("node_modules");
    if modules.is_dir() {
        let _ = std::os::unix::fs::symlink(&modules, wt.dir.join("node_modules"));
    }
    if let Some(p) = &setup.prepare {
        if let Some(e) = shell_step(&wt.dir, p, &record) {
            return Err(e);
        }
    }
    let status = git(
        &wt.dir,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ],
        GIT_TIMEOUT,
    )
    .map_err(|e| format!("can't read the worktree: {e}"))?;
    let dirs: HashSet<String> = named
        .iter()
        .map(|p| {
            Path::new(p)
                .parent()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    let mut paths = Vec::new();
    for entry in status.split('\0').filter(|e| e.len() > 3) {
        let (code, path) = (&entry[..2], &entry[3..]);
        if path == "node_modules" {
            continue;
        }
        let parent = Path::new(path)
            .parent()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        if code.trim() != "M" || (!named.iter().any(|n| n == path) && !dirs.contains(&parent)) {
            return Err(format!(
                "{path} changed outside the records named on the card; nothing was committed"
            ));
        }
        paths.push(path.to_string());
    }
    if let Some(c) = &setup.check {
        if let Some(e) = shell_step(&wt.dir, c, &record) {
            return Err(e);
        }
    }
    let mut add = vec!["add", "--"];
    add.extend(paths.iter().map(String::as_str));
    git(&wt.dir, &add, GIT_TIMEOUT).map_err(|e| format!("commit failed:\n{e}"))?;
    let trailer = format!("Accepted-from-page: todo {todo_id}\nAccepted-by: {decider}");
    git(
        &wt.dir,
        &[
            "commit",
            "--quiet",
            "-m",
            &format!("Accept {rec_id}"),
            "-m",
            &trailer,
        ],
        COMMIT_TIMEOUT,
    )
    .map_err(|e| format!("commit failed:\n{e}"))?;
    git(
        &wt.dir,
        &[
            "push",
            "--quiet",
            "--no-verify",
            "origin",
            &format!("HEAD:refs/heads/{branch}"),
        ],
        PUSH_TIMEOUT,
    )
    .map_err(|e| format!("push failed:\n{e}"))?;
    git(&wt.dir, &["rev-parse", "HEAD"], GIT_TIMEOUT).map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepting_sets_status_date_and_decider() {
        let t = "---\nStatus: Proposed\nDate: 2026-12-01\n---\n# X\n";
        let out = accept_text(
            t,
            "octo",
            "2026-12-10",
            &["Proposed".into()],
            &[],
            "Deciders",
            "Accepted",
        )
        .unwrap();
        assert_eq!(out, "---\nStatus: Accepted\nDate: 2026-12-01\nAccepted: 2026-12-10\nDeciders: octo\n---\n# X\n");
        assert!(accept_text(
            "---\nStatus: Draft\n---\n",
            "o",
            "d",
            &["Proposed".into()],
            &[],
            "Deciders",
            "Accepted"
        )
        .is_err());
        assert!(accept_text(
            "no front matter",
            "o",
            "d",
            &["Proposed".into()],
            &[],
            "Deciders",
            "Accepted"
        )
        .is_err());
    }

    #[test]
    fn also_adds_to_a_one_line_list_once() {
        let t = "---\nSuperseded-by: RFC-1\n---\n";
        assert_eq!(
            add_to_field(t, "Superseded-by", "RFC-2").unwrap(),
            "---\nSuperseded-by: RFC-1, RFC-2\n---\n"
        );
        assert_eq!(add_to_field(t, "Superseded-by", "RFC-1").unwrap(), t);
    }

    #[test]
    fn record_paths_stay_inside_the_repo() {
        assert!(record_ok("docs/rfc/RFC-5-x.md"));
        assert!(!record_ok("../docs/RFC-5.md"));
        assert!(!record_ok("/etc/RFC-5.md"));
        assert!(!record_ok("docs/notes.md"));
    }

    #[test]
    fn the_longest_folder_names_the_field() {
        let m = Map::from_iter([
            (String::new(), Value::from("Deciders")),
            ("docs/rfc".into(), Value::from("Approvers")),
        ]);
        assert_eq!(field_for(&m, "docs/rfc/RFC-1.md", "D"), "Approvers");
        assert_eq!(field_for(&m, "docs/adr/ADR-1.md", "D"), "Deciders");
    }
}
