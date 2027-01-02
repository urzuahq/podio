//! Accept: set a record's Status to Accepted on its working branch, in a throwaway worktree, as
//! the clicking answerer's GitHub login, and push. The repo turns it on with `page.accept` in its
//! config on the default branch, so a branch can't switch its own repo on.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::proof::{filter_note, no_relative_program, no_repo_code, tool_env};
use crate::records::card::{accept_problem, commit_of, lease, outside, staged_tree};
use crate::records::common::py_str;
use crate::records::github::{config_label, gh_read, repo_config_text, run_bounded};

const GIT_TIMEOUT: Duration = Duration::from_secs(60);
const COMMIT_TIMEOUT: Duration = Duration::from_secs(300);
const PUSH_TIMEOUT: Duration = Duration::from_secs(120);

static BRANCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._/-]{1,200}$").expect("pattern compiles"));
static RECORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Z]+-[0-9]+)(?:-[A-Za-z0-9._-]*)?\.md$").expect("pattern compiles")
});
static OID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{40}$").expect("pattern compiles"));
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

fn git(dir: &Path, args: &[&str], limit: Duration) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args).stdin(Stdio::null());
    no_repo_code(tool_env(&mut cmd), dir)?;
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
        && tool_env(Command::new("git").args(["check-ref-format", "--branch", b]))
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
    let (ok, out, _) = gh_read(&["api", &format!("repos/{repo}"), "--jq", ".default_branch"]);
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
    let prog = match crate::web::isolated::program(&argv[0]) {
        Ok(p) => p,
        Err(why) => return Some(format!("`{cmd}` did not run: {why}")),
    };
    let mut c = Command::new(prog);
    c.args(&argv[1..]).current_dir(wt).stdin(Stdio::null());
    if let Err(why) = no_repo_code(tool_env(&mut c), wt) {
        return Some(format!("`{cmd}` did not run: {why}"));
    }
    // A repo's own command: what it asks GitHub can't be seen from here.
    crate::records::github::note_asked();
    let (ok, out, err) = run_bounded(c, GIT_TIMEOUT);
    if ok {
        return None;
    }
    let all = format!("{err}{out}");
    let all = all.trim();
    let start = all.len().saturating_sub(3000);
    Some(format!(
        "`{cmd}` failed:\n{}{}",
        all.get(start..).unwrap_or(all),
        filter_note(wt)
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

/// The records Accept writes: the record, then each `also` record, once each.
fn named(acc: &Value) -> Vec<String> {
    let mut out = vec![py_str(acc.get("record"))];
    for row in acc
        .get("also")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let p = row.get(0).and_then(Value::as_str).unwrap_or_default();
        if !out.iter().any(|x| x == p) {
            out.push(p.to_string());
        }
    }
    out
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// A stored Accept card, once every check `todo --accept` made still holds: the checkout and its
/// GitHub repo, the repo's config, and the branch, which must be a working branch.
struct Plan<'a> {
    repo: PathBuf,
    gh_repo: String,
    branch: &'a str,
    setup: Setup,
    default: String,
}

fn plan(acc: &Value) -> Result<Plan<'_>, String> {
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
    if let Some(why) = accept_problem(acc, &[]) {
        return Err(why);
    }
    let (repo, gh_repo) = if crate::web::isolated::install().is_some() {
        // The isolated page works only in its own clone, named by the card's GitHub repo.
        let Some(name) = acc.get("github").and_then(Value::as_str) else {
            return Err("this card names no GitHub repo; file it again".into());
        };
        let path = crate::proof::repo_arg(name, "--accept").map_err(|e| e.0)?;
        (path, name.to_string())
    } else {
        let repo = Path::new(repo_path);
        if !repo.is_absolute() || !repo.join(".git").exists() {
            return Err(format!("{repo_path} is not a git checkout on this machine"));
        }
        let gh_repo = origin_repo(repo)
            .ok_or_else(|| format!("{repo_path}'s origin is not a GitHub repo"))?;
        (repo.to_path_buf(), gh_repo)
    };
    let setup = setup(&gh_repo)?;
    let reserved = [
        field_for(&setup.decider, record, "Deciders"),
        field_for(&setup.date, record, "Accepted"),
    ];
    if let Some(why) = accept_problem(acc, &reserved) {
        return Err(why);
    }
    let default = default_branch(&repo, &gh_repo)
        .ok_or_else(|| format!("can't tell {gh_repo}'s default branch"))?;
    if ["main", "master", default.as_str()].contains(&branch) {
        return Err(format!(
            "{branch} is a default branch; the page pushes only to a working branch"
        ));
    }
    Ok(Plan {
        repo,
        gh_repo,
        branch,
        setup,
        default,
    })
}

/// Whether a todo's Accept card can run now: `{ok, blocked, head, repo, config, status, title,
/// summary, url}`. `head` is the branch's tip on origin and `repo` its GitHub repo; the page's
/// Accept button carries `head`, and a click on another head is refused. `status`, `title`,
/// `summary` and `url` describe the record at `head`, so the card id's `head` already binds them.
pub(crate) fn accept_check(acc: &Value) -> Value {
    let record = py_str(acc.get("record"));
    let checked = plan(acc).and_then(|p| {
        let head = fetch(&p.repo, p.branch)?;
        blobs_at(&p.repo, &head, &named(acc))?;
        let text = git(&p.repo, &["show", &format!("{head}:{record}")], GIT_TIMEOUT)
            .map_err(|e| format!("can't read {record}: {e}"))?;
        Ok((head, p.gh_repo, config_of(&p.setup), p.setup.from, text))
    });
    match checked {
        Ok((head, repo, config, from, text)) => {
            let status = front_matter(&text).and_then(|(l, end)| status_of(&l, end));
            let blocked: Vec<String> = if status.as_ref().is_some_and(|s| from.contains(s)) {
                Vec::new()
            } else {
                vec![format!(
                    "Status is {}, not {}",
                    status.as_deref().unwrap_or("missing"),
                    from.join(" or ")
                )]
            };
            let (title, summary) = record_summary(&text);
            json!({"ok": blocked.is_empty(), "blocked": blocked, "head": head, "repo": repo,
                   "config": config, "status": status, "title": title, "summary": summary,
                   "url": format!("https://github.com/{repo}/blob/{head}/{}", url_path(&record))})
        }
        Err(e) => {
            let start = e.len().saturating_sub(1000);
            let e = e.get(start..).unwrap_or(&e).to_string();
            json!({"ok": false, "blocked": [e], "head": null})
        }
    }
}

fn config_of(setup: &Setup) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("{setup:?}").as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

static TRANSIENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)timed out|push failed|fetch failed|worktree failed|could not read from remote|permission denied|index\.lock|by a relative path")
        .expect("pattern compiles")
});

/// The check carrying the last try's error. A failure that would recur at the same head and
/// config disarms the button until either changes.
pub(crate) fn with_last_error(mut check: Value, err: &str) -> Value {
    check["error"] = json!(err);
    if check["ok"] == Value::Bool(true) && !TRANSIENT.is_match(err) {
        check["ok"] = json!(false);
        check["blocked"] = json!(["the last try failed at this head with the default branch's current page.accept config; it re-arms when the branch or that config changes"]);
    }
    check
}

/// A repo path for a URL: every byte but unreserved ones and `/` percent-encoded.
fn url_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

static SUMMARY_HEADS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^##\s+(decision|summary|proposal|recommendation|outcome)\b")
        .expect("pattern compiles")
});
static LIST_ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([-*]|\d+\.)\s").expect("pattern compiles"));
static BLANKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").expect("pattern compiles"));

/// A decision record's title and summary: its `# ` heading (else its `title` field) and its
/// Decision, Summary, Proposal, Recommendation or Outcome section (else its first paragraphs),
/// with wrapped lines joined and clipped to 700 characters.
fn record_summary(text: &str) -> (Option<String>, Option<String>) {
    let fm = front_matter(text);
    let all: Vec<&str> = text.split('\n').collect();
    let body: &[&str] = match &fm {
        Some((_, end)) => all.get(end + 1..).unwrap_or_default(),
        None => &all,
    };
    let title = body
        .iter()
        .find_map(|l| l.strip_prefix("# ").map(|t| t.trim().to_string()))
        .or_else(|| {
            let (lines, end) = fm.as_ref()?;
            let i = field(lines, *end, "title")?;
            let v = lines[i].split_once(':')?.1.trim();
            Some(v.trim_matches(|c| c == '\'' || c == '"').to_string())
        });
    let start = body
        .iter()
        .position(|l| SUMMARY_HEADS.is_match(l))
        .map(|i| i + 1)
        .or_else(|| {
            body.iter()
                .position(|l| !l.trim().is_empty() && !l.starts_with('#'))
        })
        .unwrap_or(body.len());
    let mut section: Vec<&str> = Vec::new();
    for l in &body[start..] {
        if l.starts_with("## ") || (!section.is_empty() && l.starts_with("# ")) {
            break;
        }
        section.push(l);
    }
    let mut out: Vec<String> = Vec::new();
    for l in section {
        let l = l.trim_end();
        match out.last_mut() {
            Some(last) if !last.is_empty() && !l.is_empty() && !LIST_ITEM.is_match(l) => {
                last.push(' ');
                last.push_str(l.trim());
            }
            _ => out.push(l.trim().to_string()),
        }
    }
    let summary = BLANKS
        .replace_all(out.join("\n").trim(), "\n\n")
        .into_owned();
    (title, (!summary.is_empty()).then(|| clip(&summary, 700)))
}

/// `text` cut to `n` characters, at the last sentence end past half way, else the last word.
fn clip(text: &str, n: usize) -> String {
    let Some((cut_at, _)) = text.char_indices().nth(n) else {
        return text.to_string();
    };
    let cut = &text[..cut_at];
    let end = cut.rfind(". ").max(cut.rfind(".\n"));
    match end {
        Some(e) if cut[..e].chars().count() > n / 2 => cut[..=e].to_string(),
        _ => format!("{}…", cut.rsplit_once(' ').map_or(cut, |x| x.0)),
    }
}

/// The acceptance a commit records, and whether its card is still the one the page showed.
pub(super) struct By<'a> {
    pub decider: &'a str,
    pub day: &'a str,
    pub todo_id: &'a str,
    /// Asked right before the push; its error is why nothing was pushed.
    pub still: &'a dyn Fn() -> Result<(), String>,
}

/// Accepts the record a todo's `accept` names on `head`, the branch tip the page showed, and
/// only while each named record is still the file it was there. Returns the pushed commit.
pub(super) fn run(acc: &Value, head: &str, by: &By<'_>) -> Result<Done, String> {
    if !OID.is_match(head) {
        return Err("the card showed no commit; reload the page".into());
    }
    let p = plan(acc)?;
    let sha = fetch(&p.repo, p.branch)?;
    if sha != head {
        return Err(format!(
            "{} moved from {} to {} since the page checked it; nothing was pushed. Reload and look again",
            p.branch,
            short(head),
            short(&sha)
        ));
    }
    let (base, behind) = catch_up(&p.repo, p.branch, sha, &p.default);
    let named = named(acc);
    let seen = blobs_at(&p.repo, head, &named)?;
    if base != head && blobs_at(&p.repo, &base, &named)? != seen {
        let e = format!(
            "a record changed on {} since the page checked {}; nothing was pushed. Reload and look again",
            p.default, p.branch
        );
        return Err(behind.map_or(e.clone(), |b| format!("{e}\n{b}")));
    }
    let done = accept_on(&p.repo, &base, head, acc, &p.setup, by).map_err(|e| match &behind {
        Some(b) => format!("{e}\n{b}"),
        None => e,
    })?;
    Ok(Done {
        url: Some(format!("https://github.com/{}/commit/{done}", p.gh_repo)),
        commit: done,
    })
}

/// The file `rel` names under the worktree, reached through no symlink, so a write can't leave
/// the worktree through a link the branch carries.
fn inside(wt: &Path, rel: &str) -> Result<PathBuf, String> {
    let root = wt
        .canonicalize()
        .map_err(|e| format!("can't read the worktree: {e}"))?;
    if let Some(why) = outside(&root, rel) {
        return Err(why);
    }
    let p = root.join(rel);
    if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_file()) {
        return Err(format!("{rel} is not a file on the branch"));
    }
    Ok(p)
}

/// The blob of each named record at `sha`; each must be a regular file there.
fn blobs_at(repo: &Path, sha: &str, named: &[String]) -> Result<Vec<String>, String> {
    named
        .iter()
        .map(|path| {
            let out = git(repo, &["ls-tree", "-z", sha, "--", path], GIT_TIMEOUT)
                .map_err(|e| format!("can't read {path}: {e}"))?;
            let meta = out
                .split('\0')
                .filter_map(|e| e.split_once('\t'))
                .find(|(_, p)| p == path)
                .map(|(m, _)| m.split(' ').collect::<Vec<_>>())
                .unwrap_or_default();
            match meta.as_slice() {
                [mode, "blob", oid] if matches!(*mode, "100644" | "100755") => {
                    Ok((*oid).to_string())
                }
                _ => Err(format!("{path} is not a file on the branch")),
            }
        })
        .collect()
}

fn accept_on(
    repo: &Path,
    sha: &str,
    head: &str,
    acc: &Value,
    setup: &Setup,
    by: &By<'_>,
) -> Result<String, String> {
    let By {
        decider,
        day,
        todo_id,
        still,
    } = *by;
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
    let rec = inside(&wt.dir, &record).map_err(|e| format!("{e} ({branch})"))?;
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
        let other = inside(&wt.dir, path).map_err(|e| format!("{e} ({branch})"))?;
        let t = std::fs::read_to_string(&other).map_err(|e| format!("can't read {path}: {e}"))?;
        let t = add_to_field(&t, key, value).map_err(|e| format!("{path}: {e}"))?;
        std::fs::write(&other, t).map_err(|e| format!("can't write {path}: {e}"))?;
        if !named.contains(path) {
            named.push(path.clone());
        }
    }
    // The repo's prepare and check may run tools from node_modules, which a fresh worktree lacks.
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
    let mut paths = Vec::new();
    for entry in status.split('\0').filter(|e| e.len() > 3) {
        let (code, path) = (&entry[..2], &entry[3..]);
        if path == "node_modules" {
            continue;
        }
        if code.trim() != "M" || !named.iter().any(|n| n == path) {
            return Err(format!(
                "{path} changed outside the records named on the card; nothing was committed"
            ));
        }
        paths.push(path.to_string());
    }
    let mut add = vec!["add", "--"];
    add.extend(paths.iter().map(String::as_str));
    git(&wt.dir, &add, GIT_TIMEOUT).map_err(|e| format!("commit failed:\n{e}"))?;
    let tree = staged_tree(&wt.dir, sha, &named)?;
    if let Some(c) = &setup.check {
        if let Some(e) = shell_step(&wt.dir, c, &record) {
            return Err(e);
        }
    }
    no_relative_program(&wt.dir)?;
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
    // Read before the push, so nothing that fails after it can hide that it was pushed.
    let commit = commit_of(&wt.dir, sha, &tree)?;
    super::broker::room_for_push()?;
    still()?;
    crate::records::github::note_asked();
    git(
        &wt.dir,
        &[
            "push",
            "--quiet",
            "--no-verify",
            &lease(&branch, Some(head)),
            "origin",
            &format!("{commit}:refs/heads/{branch}"),
        ],
        PUSH_TIMEOUT,
    )
    .map_err(|e| format!("push failed:\n{e}"))?;
    Ok(commit)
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
    fn a_record_behind_a_symlink_is_never_written() {
        let root = std::env::temp_dir().join(format!("podio-accept-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs/rfc")).unwrap();
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        std::fs::write(root.join("docs/rfc/RFC-1.md"), "x").unwrap();
        std::fs::write(root.join("elsewhere/RFC-1.md"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("docs/ext")).unwrap();
        std::os::unix::fs::symlink("RFC-1.md", root.join("docs/rfc/RFC-2.md")).unwrap();
        let got = inside(&root, "docs/rfc/RFC-1.md");
        let ext = inside(&root, "docs/ext/RFC-1.md");
        let link = inside(&root, "docs/rfc/RFC-2.md");
        let missing = inside(&root, "docs/rfc/RFC-3.md");
        let dir = inside(&root, "docs/rfc");
        let _ = std::fs::remove_dir_all(&root);
        assert!(got.is_ok_and(|p| p.ends_with("docs/rfc/RFC-1.md")));
        assert!(ext.is_err_and(|e| e.contains("symlink")));
        assert!(link.is_err_and(|e| e.contains("symlink")));
        assert!(missing.is_err());
        assert!(dir.is_err());
    }

    #[test]
    fn a_click_without_the_shown_head_or_with_a_bad_field_never_reaches_the_repo() {
        let acc = json!({"repo": "/nonexistent/podio-accept", "branch": "rfc-5",
            "record": "docs/rfc/RFC-5-x.md", "id": "RFC-5", "set": [["Review", "a\nStatus: Rejected"]]});
        let head = "a".repeat(40);
        let by = By {
            decider: "octo",
            day: "2026-12-10",
            todo_id: "1",
            still: &|| Ok(()),
        };
        let e = run(&acc, "HEAD", &by).unwrap_err();
        assert!(e.contains("no commit"), "{e}");
        let e = run(&acc, &head, &by).unwrap_err();
        assert!(e.contains("not one header line"), "{e}");
    }

    #[test]
    fn a_record_summary_is_its_heading_and_decision_section() {
        let t = "---\nStatus: Proposed\n---\n# RFC-5 \u{2014} X\n\nIntro.\n\n## Decision\n\nWe do\nthe thing.\n\n- one\n- two\n\n## Why\nBecause.\n";
        let (title, summary) = record_summary(t);
        assert_eq!(title.as_deref(), Some("RFC-5 \u{2014} X"));
        assert_eq!(summary.as_deref(), Some("We do the thing.\n\n- one\n- two"));
        let (title, summary) = record_summary("---\ntitle: 'Y'\n---\nFirst para\nwraps.\n");
        assert_eq!(title.as_deref(), Some("Y"));
        assert_eq!(summary.as_deref(), Some("First para wraps."));
        assert_eq!(record_summary("---\n---\n"), (None, None));
    }

    #[test]
    fn clipping_ends_at_a_sentence_or_a_word() {
        assert_eq!(clip("short", 10), "short");
        assert_eq!(
            clip("One two three. Four five six seven", 20),
            "One two three."
        );
        assert_eq!(clip("aaaa bbbb cccc dddd", 12), "aaaa bbbb…");
    }

    #[test]
    fn a_failure_that_would_recur_disarms_and_a_transient_one_does_not() {
        let ok = json!({"ok": true, "blocked": [], "head": "a"});
        let c = with_last_error(ok.clone(), "`check` failed:\nbad");
        assert_eq!(
            (c["ok"].clone(), c["error"].clone()),
            (json!(false), json!("`check` failed:\nbad"))
        );
        let c = with_last_error(ok.clone(), "push failed:\nconnection reset");
        assert_eq!(c["ok"], true);
        for local in [
            "git commit failed: fatal: Unable to create '/w/.git/index.lock': File exists.",
            "can't write /w/docs/rfc/x.md: Permission denied (os error 13)",
        ] {
            assert_eq!(with_last_error(ok.clone(), local)["ok"], true, "{local}");
        }
        assert_eq!(c["error"], "push failed:\nconnection reset");
    }

    #[test]
    fn a_record_url_encodes_its_path() {
        assert_eq!(
            url_path("docs/rfc/RFC 5 #1?é.md"),
            "docs/rfc/RFC%205%20%231%3F%C3%A9.md"
        );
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
