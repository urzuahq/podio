//! The Accept and Apply cards a todo carries (`todo add|set --accept` and `--apply`): what the
//! page's button will accept or apply, checked against the repo's config before it is stored.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::common::{die, repr, Res};
use super::github::{
    config_label, config_paths, gh_read, page_section, repo_config_found, run_bounded_input,
    yaml11_bool,
};
use crate::proof::{
    filter_note, git_bare, needs_no_filter, no_relative_program, no_repo_code, origin_repo,
    repo_arg, tool_env,
};

/// The largest patch an Apply card holds; the page refuses anything bigger.
const APPLY_MAX: usize = 64 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(60);
const COMMIT_TIMEOUT: Duration = Duration::from_secs(300);
const PUSH_TIMEOUT: Duration = Duration::from_secs(120);
const GARITA_CONFIGS: [&str; 2] = [".garita/config.yaml", ".garita/config.yml"];
const FIELD_DEFAULTS: [(&str, &str); 2] = [("decider", "Deciders"), ("date", "Accepted")];
const MANAGED_FIELDS: [&str; 3] = ["status", "accepted", "deciders"];

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("pattern compiles")
}

static BRANCH: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Za-z0-9._/-]{1,200}$"));
static RECORD: LazyLock<Regex> =
    LazyLock::new(|| re(r"^([A-Z]+-[0-9]+)(?:-[A-Za-z0-9._-]*)?\.md$"));
static FIELD_KEY: LazyLock<Regex> =
    LazyLock::new(|| re(r"^[A-Za-z][A-Za-z0-9-]*(?: [A-Za-z][A-Za-z0-9-]*)?$"));
static DIFF_GIT: LazyLock<Regex> = LazyLock::new(|| re(r"^diff --git a/(\S+) b/(\S+)$"));
static SPECIAL_MODE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?:(?:new|deleted) file mode|old mode|new mode|index \S+) (120000|160000)\b")
});
static SPECIAL_ANY: LazyLock<Regex> = LazyLock::new(|| re(r"\b(120000|160000)\b"));
static NUMSTAT: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)^(-|\d+)\t(-|\d+)\t(.*)"));

fn checkout(repo: &str, flag: &str) -> Res<PathBuf> {
    repo_arg(repo, flag).or_else(|e| die(e.0))
}

fn shown(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn valid_branch(branch: &str) -> bool {
    BRANCH.is_match(branch)
        && !branch.starts_with('-')
        && !branch.contains("..")
        && tool_env(Command::new("git").args(["check-ref-format", "--branch", branch]))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

fn default_branch(path: &Path, repo: &str) -> Option<String> {
    let (ok, so, _) = gh_read(&["api", &format!("repos/{repo}"), "--jq", ".default_branch"]);
    if ok && !so.trim().is_empty() {
        return Some(so.trim().to_string());
    }
    let (ok, so, _) = git_bare(
        path,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        GIT_TIMEOUT,
    );
    (ok && !so.is_empty()).then(|| so.strip_prefix("origin/").unwrap_or(&so).to_string())
}

/// Why the page may not push to `branch`, and the repo's default branch.
fn branch_problem(path: &Path, repo: &str, branch: &str) -> (Option<String>, Option<String>) {
    if !valid_branch(branch) {
        return (
            Some(format!("{} is not a valid branch name", repr(branch))),
            None,
        );
    }
    let Some(default) = default_branch(path, repo) else {
        return (Some(format!("can't tell {repo}'s default branch")), None);
    };
    if branch == "main" || branch == "master" || branch == default {
        return (
            Some(format!(
                "{branch} is a default branch; the page pushes only to a working branch"
            )),
            Some(default),
        );
    }
    (None, Some(default))
}

fn origin_of(path: &Path) -> Result<String, String> {
    if !path.join(".git").exists() {
        return Err(format!(
            "{} is not a git checkout on this machine",
            shown(path)
        ));
    }
    origin_repo(path).ok_or_else(|| format!("{}'s origin is not a GitHub repo", shown(path)))
}

/// Each header field `page.accept.decider` and `page.accept.date` name, as `(record folder,
/// field)` pairs; the folder is empty for the field every record uses.
type FieldMaps = Vec<(&'static str, Vec<(String, String)>)>;

/// The checkout's GitHub repo and the field names its `page.accept` sets, once the config on its
/// default branch turns the Accept button on.
fn accept_setup(path: &Path) -> Result<(String, FieldMaps), String> {
    let repo = origin_of(path)?;
    let label = config_label();
    let (text, _) = repo_config_found(&repo)?
        .ok_or_else(|| format!("{repo} has no {label} on its default branch"))?;
    let page = page_section(&repo, &text)?;
    let acc = match page.get("accept") {
        Some(Value::Object(m)) => m.clone(),
        Some(v) if yaml11_bool(v, &text, "accept") == Some(true) => Map::new(),
        _ => return Err(format!("{repo}'s {label} doesn't set page.accept")),
    };
    for k in ["check", "prepare"] {
        if acc.get(k).is_some_and(|v| !v.is_null() && !v.is_string()) {
            return Err(format!(
                "{repo}'s {label}: page.accept.{k} must be a command string"
            ));
        }
    }
    let from_ok = match acc.get("from") {
        None => true,
        Some(Value::Array(a)) => {
            !a.is_empty()
                && a.iter()
                    .all(|x| x.as_str().is_some_and(|s| !s.is_empty() && s != "Accepted"))
        }
        Some(_) => false,
    };
    if !from_ok {
        return Err(format!(
            "{repo}'s {label}: page.accept.from must be a list of statuses other than Accepted"
        ));
    }
    let mut fields = Vec::new();
    for (name, default) in FIELD_DEFAULTS {
        let v = acc.get(name).cloned().unwrap_or_else(|| json!(default));
        let pairs: Vec<(String, Value)> = match v {
            Value::Object(m) => m.into_iter().collect(),
            other => vec![(String::new(), other)],
        };
        let mut maps = Vec::new();
        for (folder, field) in pairs {
            match field.as_str().filter(|f| FIELD_KEY.is_match(f)) {
                Some(f) => maps.push((folder, f.to_string())),
                None => {
                    return Err(format!("{repo}'s {label}: page.accept.{name} must be a field name, or a map of record folder to field name"))
                }
            }
        }
        fields.push((name, maps));
    }
    Ok((repo, fields))
}

/// The field `page.accept.<name>` names for `record`: its longest matching folder, else the default.
fn record_field(fields: &FieldMaps, name: &str, record: &str) -> String {
    let default = FIELD_DEFAULTS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or("", |(_, d)| d);
    let Some((_, maps)) = fields.iter().find(|(n, _)| *n == name) else {
        return default.to_string();
    };
    let mut best: Option<&(String, String)> = None;
    for pair in maps {
        let k = &pair.0;
        let matches = k.is_empty()
            || record == k
            || record.starts_with(&format!("{}/", k.trim_end_matches('/')));
        if matches && best.is_none_or(|b| k.chars().count() > b.0.chars().count()) {
            best = Some(pair);
        }
    }
    best.map_or_else(|| default.to_string(), |(_, f)| f.clone())
}

/// A record path inside the repo, as Python's `pathlib` writes it, when its file name is a
/// record's: `<PREFIX>-<n>[-slug].md`.
fn record_path(record: &str) -> Option<String> {
    if record.starts_with('/') {
        return None;
    }
    let parts: Vec<&str> = record
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let last = parts.last()?;
    if parts.contains(&"..") || !RECORD.is_match(last) {
        return None;
    }
    Some(parts.join("/"))
}

fn py_strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

/// Python's `str.isprintable` for one character, without the unassigned code points.
fn printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    let format = matches!(c,
        '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}'
        | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
        | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}');
    let private = matches!(c,
        '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}');
    !(c.is_control() || c.is_whitespace() || format || private)
}

/// A header line `key: value` that stays one line and one field.
fn field_ok(key: &str, value: &str) -> bool {
    FIELD_KEY.is_match(key)
        && key.chars().count() <= 40
        && !value.is_empty()
        && value == py_strip(value)
        && value.chars().count() <= 300
        && value.chars().all(printable)
        && !value.starts_with(['|', '>', '&', '*', '!', '{', '['])
}

fn strings(v: &Value, n: usize) -> Option<Vec<&str>> {
    let a = v.as_array().filter(|a| a.len() == n)?;
    a.iter().map(Value::as_str).collect()
}

/// Why a stored Accept card can't be written as the page would write it: its record, branch,
/// `set` and `also` are checked again as `--accept` checked them, since the store is not the
/// only writer. `reserved` adds the header fields the repo's config gives the button itself.
pub(crate) fn accept_problem(acc: &Value, reserved: &[String]) -> Option<String> {
    let record = acc
        .get("record")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if record_path(record).as_deref() != Some(record) {
        return Some(format!("{} is not a record path", repr(record)));
    }
    let branch = acc
        .get("branch")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !BRANCH.is_match(branch) || branch.starts_with('-') || branch.contains("..") {
        return Some(format!("{} is not a valid branch name", repr(branch)));
    }
    let mut managed: Vec<String> = MANAGED_FIELDS.iter().map(|f| (*f).to_string()).collect();
    managed.extend(reserved.iter().map(|r| r.to_lowercase()));
    for (name, n, rows) in [("set", 2, acc.get("set")), ("also", 3, acc.get("also"))] {
        let rows = match rows {
            None | Some(Value::Null) => continue,
            Some(Value::Array(rows)) => rows,
            Some(_) => return Some(format!("{name} is not a list")),
        };
        for row in rows {
            let Some(row) = strings(row, n) else {
                return Some(format!("a {name} entry is malformed"));
            };
            let (key, value) = (row[n - 2], row[n - 1]);
            if !field_ok(key, value) {
                return Some(format!(
                    "{name}: {} is not one header line \"Key: value\"",
                    repr(&format!("{key}: {value}"))
                ));
            }
            if n == 2 && managed.contains(&key.to_lowercase()) {
                return Some(format!("set: {key} is set by the Accept button itself"));
            }
            if n == 3 {
                let path = row[0];
                if record_path(path).as_deref() != Some(path) || path == record {
                    return Some(format!("also: {} is not another record's path", repr(path)));
                }
                if key.eq_ignore_ascii_case("status") {
                    return Some(format!("also: {key} can't be changed on another record"));
                }
            }
        }
    }
    None
}

/// `[key, value]` from a `--set` or `--also` value, `Key: value` on one line.
fn parse_field(flag: &str, v: &str, reserved: &[String]) -> Res<Value> {
    let bad = || {
        die(format!(
            "{flag}: expected \"Key: value\" on one line, got {}",
            repr(v)
        ))
    };
    let Some((key, value)) = v.split_once(':') else {
        return bad();
    };
    let (key, value) = (py_strip(key), py_strip(value));
    if !field_ok(key, value) {
        return bad();
    }
    if reserved.contains(&key.to_lowercase()) {
        return die(format!("{flag}: {key} is set by the Accept button itself"));
    }
    Ok(json!([key, value]))
}

/// `--accept REPO BRANCH RECORD` with its `--set` and `--also` values: the record the page's
/// Accept button accepts on the branch's tip.
pub(super) fn parse_accept(args: &[String], sets: &[String], also: &[String]) -> Res<Value> {
    let [repo, branch, record] = args else {
        return die("--accept takes REPO BRANCH RECORD");
    };
    let path = checkout(repo, "--accept")?;
    let (gh_repo, fields) = match accept_setup(&path) {
        Ok(s) => s,
        Err(e) => {
            return die(format!(
                "--accept: {e}. The repo turns the Accept button on with `page: {{accept: {{check: \"<command> {{record}}\"}}}}` in {}",
                config_label()
            ))
        }
    };
    if !valid_branch(branch) {
        return die(format!(
            "--accept: {} is not a valid branch name",
            repr(branch)
        ));
    }
    if let (Some(e), _) = branch_problem(&path, &gh_repo, branch) {
        return die(format!("--accept: {e}"));
    }
    let Some(record) = record_path(record) else {
        return die(format!(
            "--accept: expected a record path inside the repo such as docs/adr/ADR-0001-slug.md, got {}",
            repr(record)
        ));
    };
    let name = record.rsplit('/').next().unwrap_or(&record);
    let id = RECORD
        .captures(name)
        .map(|c| c[1].to_string())
        .unwrap_or_default();
    let mut acc = Map::new();
    acc.insert("repo".into(), json!(shown(&path)));
    acc.insert("github".into(), json!(gh_repo));
    acc.insert("branch".into(), json!(branch));
    acc.insert("record".into(), json!(record));
    acc.insert("id".into(), json!(id));
    if !sets.is_empty() {
        let mut managed: Vec<String> = MANAGED_FIELDS.iter().map(|f| (*f).to_string()).collect();
        for (n, _) in FIELD_DEFAULTS {
            managed.push(record_field(&fields, n, &record).to_lowercase());
        }
        let set: Res<Vec<Value>> = sets
            .iter()
            .map(|v| parse_field("--set", v, &managed))
            .collect();
        acc.insert("set".into(), Value::Array(set?));
    }
    if !also.is_empty() {
        let mut out = Vec::new();
        for pair in also.chunks(2) {
            let [other, v] = pair else {
                return die("--also takes RECORD \"KEY: VALUE\"");
            };
            let Some(other_path) = record_path(other).filter(|p| *p != record) else {
                return die(format!(
                    "--also: expected another record's path inside the repo, got {}",
                    repr(other)
                ));
            };
            let field = parse_field("--also", v, &["status".to_string()])?;
            let mut row = vec![json!(other_path)];
            row.extend(field.as_array().cloned().unwrap_or_default());
            out.push(Value::Array(row));
        }
        acc.insert("also".into(), Value::Array(out));
    }
    Ok(Value::Object(acc))
}

/// How far the repo has turned Apply on: no config yet, a config without `page.apply: true`
/// (text and path), or on (with `page.accept.check`, the command a patch must pass, and
/// `page.apply_judge`, the judge asked before a card is filed).
enum Bootstrap {
    NoConfig,
    Enable {
        config: String,
        path: String,
    },
    Off {
        check: Option<String>,
        judge: Option<super::judge::Judge>,
    },
}

fn apply_setup(path: &Path) -> Result<(String, Bootstrap), String> {
    let repo = origin_of(path)?;
    let Some((text, cfg_path)) = repo_config_found(&repo)? else {
        return Ok((repo, Bootstrap::NoConfig));
    };
    let page = page_section(&repo, &text)?;
    if page
        .get("apply")
        .and_then(|v| yaml11_bool(v, &text, "apply"))
        != Some(true)
    {
        return Ok((
            repo,
            Bootstrap::Enable {
                config: text,
                path: cfg_path,
            },
        ));
    }
    let check = match page.get("accept").and_then(|a| a.get("check")) {
        None | Some(Value::Null) => None,
        Some(Value::String(c)) => Some(c.clone()),
        Some(_) => {
            return Err(format!(
                "{repo}'s {}: page.accept.check must be a command string",
                config_label()
            ))
        }
    };
    let judge =
        super::judge::parse(&page).map_err(|e| format!("{repo}'s {}: {e}", config_label()))?;
    Ok((repo, Bootstrap::Off { check, judge }))
}

fn safe_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains("..")
        && !p.contains('\\')
        && !p.contains("//")
        && !p.split('/').any(|s| s == ".git")
        && p.chars().all(printable)
}

fn head(ln: &str) -> String {
    repr(&ln.chars().take(120).collect::<String>())
}

/// The files a git-format patch touches, sorted, once it passes the safety rules.
fn patch_files(text: &str) -> Result<Vec<String>, String> {
    if text.len() > APPLY_MAX {
        return Err("the patch is over 64 KB".into());
    }
    let mut files = BTreeSet::new();
    let (mut header, mut seen) = (false, false);
    for ln in text.split('\n') {
        if ln.starts_with("GIT binary patch") || ln.starts_with("Binary files ") {
            return Err("binary patches are refused".into());
        }
        let paths: Vec<&str> = if ln.starts_with("diff --git ") {
            let Some(m) = DIFF_GIT.captures(ln) else {
                return Err(format!(
                    "can't read the paths in {}; paths with spaces or quotes are refused",
                    head(ln)
                ));
            };
            header = true;
            seen = true;
            vec![
                m.get(1).map_or("", |x| x.as_str()),
                m.get(2).map_or("", |x| x.as_str()),
            ]
        } else if !header {
            if !seen && (ln.starts_with("--- ") || ln.starts_with("+++ ") || ln.starts_with("@@")) {
                return Err("only git-format patches are accepted: make it with `git diff` in a scratch worktree, not `diff -u`".into());
            }
            continue;
        } else if ln.starts_with("@@") {
            header = false;
            continue;
        } else if SPECIAL_MODE.is_match(ln) {
            return Err("symlinks and submodules are refused".into());
        } else if ["rename from ", "rename to ", "copy from ", "copy to "]
            .iter()
            .any(|p| ln.starts_with(p))
        {
            vec![ln.splitn(3, ' ').nth(2).unwrap_or("")]
        } else if ln.starts_with("--- ") || ln.starts_with("+++ ") {
            let v = &ln[4..];
            if v == "/dev/null" {
                continue;
            }
            match v.strip_prefix("a/").or_else(|| v.strip_prefix("b/")) {
                Some(p) => vec![p],
                None => return Err(format!("unexpected path line {}", head(ln))),
            }
        } else {
            continue;
        };
        for p in paths {
            if !safe_path(p) {
                return Err(format!(
                    "unsafe path {}: absolute, '..', '.git' or odd characters",
                    repr(p)
                ));
            }
            files.insert(p.to_string());
        }
    }
    if files.is_empty() {
        return Err("the patch changes no files".into());
    }
    // git's own reading of the patch must name no file the headers above don't, so nothing hides from that parse.
    let mut cmd = Command::new("git");
    cmd.args(["apply", "--numstat", "--summary", "-z", "-"])
        .current_dir(std::env::temp_dir());
    tool_env(&mut cmd);
    let (ok, out, err) = run_bounded_input(cmd, GIT_TIMEOUT, Some(text.as_bytes().to_vec()));
    if !ok {
        return Err(format!(
            "git can't read the patch: {}",
            last_chars(err.trim(), 500)
        ));
    }
    if SPECIAL_ANY.is_match(&out) {
        return Err("symlinks and submodules are refused".into());
    }
    let fields: Vec<&str> = out.split('\0').collect();
    let mut got = BTreeSet::new();
    let mut i = 0;
    while i < fields.len() {
        match NUMSTAT.captures(fields[i]) {
            None => i += 1,
            Some(m) if &m[1] == "-" => return Err("binary patches are refused".into()),
            Some(m) if !m[3].is_empty() => {
                got.insert(m[3].to_string());
                i += 1;
            }
            Some(_) => {
                got.extend(
                    fields[(i + 1).min(fields.len())..(i + 3).min(fields.len())]
                        .iter()
                        .map(|s| (*s).to_string()),
                );
                i += 3;
            }
        }
    }
    let hidden: Vec<&String> = got.difference(&files).collect();
    if !hidden.is_empty() {
        let names: Vec<&str> = hidden.iter().map(|s| s.as_str()).collect();
        return Err(format!(
            "git reads paths the patch headers don't name: {}",
            names.join(", ")
        ));
    }
    Ok(files.into_iter().collect())
}

fn last_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

fn bootstrap_problem(repo: &str, setup: &Bootstrap, files: &[String]) -> Option<String> {
    let label = config_label();
    if let Bootstrap::Enable { path, .. } = setup {
        if !files.contains(path) {
            return Some(format!("{repo}'s {label} doesn't set page.apply: true; a patch here must add it (and may also change only .garita/config.yaml)"));
        }
    }
    let allowed: Vec<String> = config_paths()
        .into_iter()
        .chain(GARITA_CONFIGS.iter().map(|s| (*s).to_string()))
        .collect();
    let other: Vec<&str> = match setup {
        Bootstrap::Off { .. } => Vec::new(),
        _ => files
            .iter()
            .filter(|f| !allowed.contains(f))
            .map(String::as_str)
            .collect(),
    };
    if other.is_empty() {
        return None;
    }
    let other = other.join(", ");
    Some(match setup {
        Bootstrap::Enable { .. } => format!("{repo}'s {label} doesn't set page.apply: true, so Apply may only add it and touch .garita/config.yaml; this patch also touches {other}"),
        _ => format!("{repo} has no {label} on its default branch, so by the bootstrap rule Apply may only touch {label} and .garita/config.yaml until it has one; this patch also touches {other}"),
    })
}

fn fetch_branch(path: &Path, branch: &str) -> Result<String, String> {
    let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    let (ok, _, err) = git_bare(path, &["fetch", "--quiet", "origin", &refspec], GIT_TIMEOUT);
    if !ok {
        return Err(format!("fetch failed: {err}"));
    }
    let (ok, so, err) = git_bare(
        path,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{branch}^{{commit}}"),
        ],
        GIT_TIMEOUT,
    );
    if ok {
        Ok(so)
    } else {
        Err(err)
    }
}

/// The branch tip on origin, else (a new branch) the default branch's tip, and whether it is new.
fn apply_base(path: &Path, branch: &str, default: &str) -> Result<(String, bool), String> {
    let (ok, so, err) = git_bare(
        path,
        &[
            "ls-remote",
            "--heads",
            "origin",
            &format!("refs/heads/{branch}"),
        ],
        GIT_TIMEOUT,
    );
    if !ok {
        return Err(format!("can't reach origin: {err}"));
    }
    let new = so.is_empty();
    fetch_branch(path, if new { default } else { branch }).map(|sha| (sha, new))
}

/// A directory that is removed when dropped.
pub(super) struct Scratch(pub(super) PathBuf);

impl Scratch {
    pub(super) fn new(prefix: &str) -> std::io::Result<Self> {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}{}-{n}", std::process::id()));
        std::fs::create_dir(&dir)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `file`'s text after the patch is applied to commit `base`, through a throwaway index: the
/// checkout is never touched.
fn patched_text(path: &Path, base: &str, patch: &str, file: &str) -> Result<String, String> {
    let show = format!(":{file}");
    in_scratch_index(
        path,
        &[
            (&["read-tree", base], None),
            (&["apply", "--cached", "-"], Some(patch)),
            (&["show", &show], None),
        ],
    )
}

/// None when the patch applies to commit `base`, else why not; the checkout is never touched.
fn patch_applies(path: &Path, base: &str, patch: &str) -> Option<String> {
    in_scratch_index(
        path,
        &[
            (&["read-tree", base], None),
            (&["apply", "--cached", "--check", "-"], Some(patch)),
        ],
    )
    .err()
    .map(|e| format!("the patch doesn't apply: {e}"))
}

/// Runs git `steps`, without hooks or a file monitor, against a throwaway index; the last step's
/// stdout, or the failing step's stderr.
fn in_scratch_index(path: &Path, steps: &[(&[&str], Option<&str>)]) -> Result<String, String> {
    let tmp = Scratch::new("podio-apply-read-").map_err(|e| e.to_string())?;
    let index = tmp.0.join("index");
    let mut last = String::new();
    for &(args, input) in steps {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(path).args(args);
        // After tool_env, which clears the environment in an isolated page.
        no_repo_code(tool_env(&mut cmd), path)?.env("GIT_INDEX_FILE", &index);
        let (ok, so, se) =
            run_bounded_input(cmd, GIT_TIMEOUT, input.map(|i| i.as_bytes().to_vec()));
        if !ok {
            return Err(last_chars(se.trim(), 500));
        }
        last = so;
    }
    Ok(last)
}

fn yaml_doc(text: &str) -> Result<Value, String> {
    let doc: Value = yaml_serde::from_str(text).map_err(|e| e.to_string())?;
    Ok(if doc.is_null() { json!({}) } else { doc })
}

/// None when `new_text` is `old_text`'s config with `page.apply: true` added and nothing else
/// changed, else why not.
fn enables_apply_only(old_text: &str, new_text: &str) -> Option<String> {
    let label = config_label();
    let (old, mut new) = match (yaml_doc(old_text), yaml_doc(new_text)) {
        (Ok(o), Ok(n)) => (o, n),
        (Err(e), _) | (_, Err(e)) => {
            return Some(format!("{label} doesn't parse after the patch: {e}"))
        }
    };
    let mut want = if old.is_object() { old } else { json!({}) };
    if !want.get("page").is_some_and(Value::is_object) {
        want["page"] = json!({});
    }
    want["page"]["apply"] = json!(true);
    if let Some(apply) = new.get_mut("page").and_then(|p| p.get_mut("apply")) {
        if yaml11_bool(apply, new_text, "apply") == Some(true) {
            *apply = json!(true);
        }
    }
    (new != want).then(|| format!("this repo's {label} lacks page.apply, so Apply may change it only by adding page.apply: true and nothing else"))
}

/// Python's `OSError` text: `[Errno 2] No such file or directory: 'name'`.
fn os_error(e: &std::io::Error, name: &str) -> String {
    match e.raw_os_error() {
        Some(n) => {
            let text = e.to_string();
            let reason = text
                .strip_suffix(&format!(" (os error {n})"))
                .unwrap_or(&text);
            format!("[Errno {n}] {reason}: {}", repr(name))
        }
        None => e.to_string(),
    }
}

fn read_patch(patch: &str) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    if patch == "-" {
        std::io::stdin()
            .take(APPLY_MAX as u64 + 1)
            .read_to_end(&mut raw)
            .map_err(|e| e.to_string())?;
        return Ok(raw);
    }
    let name = match (patch.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) if patch != "~" => format!("{}/{rest}", home.trim_end_matches('/')),
        _ if patch == "~" => std::env::var("HOME").unwrap_or_else(|_| patch.into()),
        _ => patch.to_string(),
    };
    std::fs::read(&name).map_err(|e| os_error(&e, &name))
}

/// `--apply REPO BRANCH PATCH`: the patch the page's Apply button commits as the person who
/// clicks, to a working branch.
pub(super) fn parse_apply(args: &[String]) -> Res<Value> {
    let [repo, branch, patch] = args else {
        return die("--apply takes REPO BRANCH PATCH");
    };
    let path = checkout(repo, "--apply")?;
    let (gh_repo, setup) = match apply_setup(&path) {
        Ok(s) => s,
        Err(e) => {
            return die(format!(
            "--apply: {e}. The repo turns the Apply button on with `page: {{apply: true}}` in {}",
            config_label()
        ))
        }
    };
    let raw = match read_patch(patch) {
        Ok(r) => r,
        Err(e) => return die(format!("--apply: can't read the patch: {e}")),
    };
    if raw.len() > APPLY_MAX {
        return die("--apply: the patch is over 64 KB");
    }
    let Ok(text) = String::from_utf8(raw.clone()) else {
        return die("--apply: the patch is not UTF-8 text");
    };
    let mut err = match patch_files(&text) {
        Ok(files) => bootstrap_problem(&gh_repo, &setup, &files).map_or(Ok(files), Err),
        Err(e) => Err(e),
    };
    let (berr, default) = branch_problem(&path, &gh_repo, branch);
    if let (Ok(_), Some(b)) = (&err, berr) {
        err = Err(b);
    }
    if let (Ok(_), Bootstrap::Enable { config, path: cfg }, Some(default)) =
        (&err, &setup, &default)
    {
        let enabled = apply_base(&path, branch, default).and_then(|(base, _)| {
            let new = patched_text(&path, &base, &text, cfg)
                .map_err(|e| format!("the patch doesn't apply: {e}"))?;
            enables_apply_only(config, &new).map_or(Ok(()), Err)
        });
        if let Err(e) = enabled {
            err = Err(e);
        }
    }
    let files = match err {
        Ok(f) => f,
        Err(e) => return die(format!("--apply: {e}")),
    };
    let sha = Sha256::digest(&raw);
    let sha256: String = sha.iter().map(|b| format!("{b:02x}")).collect();
    let mut ap = json!({
        "repo": shown(&path),
        "github": gh_repo,
        "branch": branch,
        "patch": text,
        "sha256": sha256,
        "files": files,
    });
    if let Bootstrap::Off { judge: Some(j), .. } = &setup {
        // The page asks the judge, as its own user with its own tools: an agent never does.
        ap["judge"] = super::judge::pending(j);
    }
    Ok(ap)
}

/// Asks the repo's judge about each path of the patch at the branch's tip (else the default
/// branch's), in `urzua.judge/1`. A path podio can't read, or a file mode change (which the
/// judge's before and after texts can't show), escalates without asking.
fn judge_patch(
    j: &super::judge::Judge,
    path: &Path,
    branch: &str,
    default: &str,
    patch: &str,
    files: &[String],
) -> Value {
    let base = match apply_base(path, branch, default) {
        Ok((base, _)) => base,
        Err(e) => return super::judge::unjudged(j, None, &format!("can't read the base: {e}")),
    };
    if let Some(e) = patch_applies(path, &base, patch) {
        return super::judge::unjudged(j, Some(&base), &e);
    }
    if let Some(ln) = patch.lines().find(|l| {
        l.starts_with("old mode ")
            || l.starts_with("new mode ")
            || (l.starts_with("new file mode ") && *l != "new file mode 100644")
    }) {
        return super::judge::unjudged(
            j,
            Some(&base),
            &format!("the patch sets a file mode ({ln}); a judge only sees file text"),
        );
    }
    let mut edits = Vec::new();
    for f in files {
        let read = blob_at(path, &base, f)
            .and_then(|before| patched_bytes(path, &base, patch, f).map(|after| (before, after)));
        match read {
            Ok((before, after)) => edits.push(super::judge::Edit {
                path: f.clone(),
                before,
                after,
                diff: super::judge::file_diff(patch, f),
            }),
            Err(e) => {
                return super::judge::unjudged(j, Some(&base), &format!("can't read {f}: {e}"))
            }
        }
    }
    let remote = origin_of(path)
        .map(|r| format!("https://github.com/{r}"))
        .unwrap_or_default();
    let root = shown(path);
    let ctx = super::judge::Context {
        root: &root,
        head: &base,
        remote: &remote,
        urzua_version: super::judge::urzua_version(),
        released: super::judge::released_urzua(),
    };
    super::judge::run(j, &ctx, &edits)
}

/// Runs git in `path` (with `index` as its index when given), without hooks or a file monitor; its
/// stdout bytes, or why it failed.
fn git_bytes(
    path: &Path,
    args: &[&str],
    index: Option<&Path>,
    input: Option<&str>,
) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(path).args(args);
    // After tool_env, which clears the environment in an isolated page.
    no_repo_code(tool_env(&mut cmd), path)?;
    if let Some(i) = index {
        cmd.env("GIT_INDEX_FILE", i);
    }
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("can't run git: {e}"))?;
    if let (Some(mut pipe), Some(text)) = (child.stdin.take(), input) {
        std::io::Write::write_all(&mut pipe, text.as_bytes())
            .map_err(|e| format!("can't write to git: {e}"))?;
    }
    let o = child
        .wait_with_output()
        .map_err(|e| format!("git failed: {e}"))?;
    if o.status.success() {
        Ok(o.stdout)
    } else {
        Err(last_chars(String::from_utf8_lossy(&o.stderr).trim(), 300))
    }
}

/// `file`'s bytes at commit `base`: None when the commit has no such file, an error when git
/// can't say.
fn blob_at(path: &Path, base: &str, file: &str) -> Result<Option<Vec<u8>>, String> {
    let listed = git_bytes(path, &["ls-tree", "-z", base, "--", file], None, None)?;
    if listed.is_empty() {
        return Ok(None);
    }
    git_bytes(
        path,
        &["cat-file", "blob", &format!("{base}:{file}")],
        None,
        None,
    )
    .map(Some)
}

/// `file`'s bytes after the patch is applied to `base`, through a throwaway index: None when the
/// patch leaves no file there, an error when git can't say.
fn patched_bytes(
    path: &Path,
    base: &str,
    patch: &str,
    file: &str,
) -> Result<Option<Vec<u8>>, String> {
    let tmp = Scratch::new("podio-judge-read-").map_err(|e| e.to_string())?;
    let index = tmp.0.join("index");
    git_bytes(path, &["read-tree", base], Some(&index), None)?;
    git_bytes(path, &["apply", "--cached", "-"], Some(&index), Some(patch))?;
    let listed = git_bytes(path, &["ls-files", "-z", "--", file], Some(&index), None)?;
    if listed.is_empty() {
        return Ok(None);
    }
    git_bytes(
        path,
        &["cat-file", "blob", &format!(":{file}")],
        Some(&index),
        None,
    )
    .map(Some)
}

fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// A stored Apply card, once its patch still matches its sha256 and names exactly the files the
/// card lists, and the repo's config and the branch allow it.
struct Plan<'a> {
    path: PathBuf,
    branch: &'a str,
    patch: &'a str,
    sha256: &'a str,
    files: Vec<String>,
    setup: Bootstrap,
    default: String,
}

fn plan(ap: &Value) -> Result<Plan<'_>, String> {
    let field = |k: &str| ap.get(k).and_then(Value::as_str);
    let (Some(repo), Some(branch), Some(patch), Some(sha256)) = (
        field("repo"),
        field("branch"),
        field("patch"),
        field("sha256"),
    ) else {
        return Err("this task has no patch to apply".into());
    };
    let path = if crate::web::isolated::install().is_some() {
        // The isolated page works only in its own clone, named by the card's GitHub repo.
        let Some(name) = field("github") else {
            return Err("this card names no GitHub repo; file it again".into());
        };
        repo_arg(name, "--apply").map_err(|e| e.0)?
    } else {
        let path = PathBuf::from(repo);
        if !path.is_absolute() {
            return Err(format!("{repo} is not a git checkout on this machine"));
        }
        path
    };
    if sha256_hex(patch.as_bytes()) != sha256 {
        return Err("the stored patch doesn't match its sha256".into());
    }
    let files = patch_files(patch)?;
    let listed: Vec<&str> = ap
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if files != listed {
        return Err("the patch touches other files than the card lists".into());
    }
    let (gh_repo, setup) = apply_setup(&path)?;
    if let Some(e) = bootstrap_problem(&gh_repo, &setup, &files) {
        return Err(e);
    }
    let (berr, default) = branch_problem(&path, &gh_repo, branch);
    let default = match (berr, default) {
        (None, Some(d)) => d,
        (Some(e), _) => return Err(e),
        (None, None) => return Err(format!("can't tell {gh_repo}'s default branch")),
    };
    Ok(Plan {
        path,
        branch,
        patch,
        sha256,
        files,
        setup,
        default,
    })
}

/// Whether a todo's stored patch applies now: `{ok, blocked, head, new_branch}`. `head` is the
/// branch's tip on origin, else (a new branch) the default branch's; the page's Apply button
/// carries it, and a click on another head is refused.
pub(crate) fn apply_check(ap: &Value) -> Value {
    let checked = plan(ap).and_then(|p| {
        let (head, new) = apply_base(&p.path, p.branch, &p.default)?;
        match patch_applies(&p.path, &head, p.patch) {
            Some(e) => Err(e),
            None => Ok((head, new)),
        }
    });
    match checked {
        Ok((head, new)) => {
            json!({"ok": true, "blocked": [], "head": head, "new_branch": new})
        }
        Err(e) => json!({"ok": false, "blocked": [last_chars(&e, 1000)], "head": null}),
    }
}

/// A pushed Apply: the commit, the repo's GitHub name and the branch.
pub(crate) struct Applied {
    pub commit: String,
    pub repo: String,
    pub branch: String,
    pub files: usize,
}

/// Commits a todo's stored patch to its branch with `head` (the head the page showed) as its
/// parent, in a throwaway worktree, and pushes it without local hooks. Every check `todo --apply`
/// made when the card was stored runs again first, and `still` right before the push.
pub(crate) fn run_apply(
    ap: &Value,
    title: &str,
    todo_id: &str,
    by: &str,
    head: &str,
    still: Still<'_>,
) -> Result<Applied, String> {
    apply_via(ap, title, todo_id, by, head, Via::Page(still))
}

/// Whether the card is still the one the page showed; its error is why nothing is pushed.
type Still<'a> = &'a dyn Fn() -> Result<(), String>;

/// Who applies: the person from the page, or the domain itself on the judge's `allow`.
#[derive(Clone, Copy)]
enum Via<'a> {
    Page(Still<'a>),
    Judge,
}

/// The page's own judging of a stored Apply card: the repo's judge, as the repo's config on its
/// default branch names it now, asked about each path of the patch at the branch's tip. On an
/// `allow` with `mode: on`, the patch is applied at the head the judge read. The verdict, and
/// the apply when there was one; Err when the card can't be planned at all.
pub(crate) fn judge_and_apply(
    ap: &Value,
    title: &str,
    todo_id: &str,
    by: &str,
) -> Result<(Value, Option<Result<Applied, String>>), String> {
    let p = plan(ap)?;
    let Bootstrap::Off { judge: Some(j), .. } = &p.setup else {
        return Err(format!(
            "the repo's {} no longer sets page.apply_judge",
            config_label()
        ));
    };
    let verdict = judge_patch(j, &p.path, p.branch, &p.default, p.patch, &p.files);
    if verdict["kind"] != "allow" || j.mode != super::judge::Mode::On {
        return Ok((verdict, None));
    }
    let Some(head) = verdict["base"].as_str() else {
        return Ok((verdict, None));
    };
    let mut ap = ap.clone();
    ap["judge"] = verdict.clone();
    let applied = apply_via(&ap, title, todo_id, by, head, Via::Judge);
    Ok((verdict, Some(applied)))
}

fn apply_via(
    ap: &Value,
    title: &str,
    todo_id: &str,
    by: &str,
    head: &str,
    via: Via<'_>,
) -> Result<Applied, String> {
    let p = plan(ap)?;
    if let Via::Judge = via {
        // The repo's config on its default branch, read again now, must still turn the same
        // judge on: a stored allow never outlives a judge set to shadow, off or another command.
        let live = match &p.setup {
            Bootstrap::Off { judge: Some(j), .. } => Some(j),
            _ => None,
        };
        let same = live.is_some_and(|j| {
            j.mode == super::judge::Mode::On && ap["judge"]["command"] == j.command.as_str()
        });
        if !same {
            return Err(format!(
                "the repo's page.apply_judge no longer turns `{}` on; the person applies it",
                ap["judge"]["command"].as_str().unwrap_or("")
            ));
        }
    }
    let (tip, new) = apply_base(&p.path, p.branch, &p.default)?;
    if tip != head {
        let at = if new { &p.default } else { p.branch };
        return Err(format!(
            "{at} moved from {} to {} since the page checked it; reload and look again",
            short(head),
            short(&tip)
        ));
    }
    let lease = lease(p.branch, (!new).then_some(head));
    let commit = apply_on(&p, &tip, &lease, title, todo_id, by, via)?;
    Ok(Applied {
        commit,
        repo: origin_of(&p.path).unwrap_or_default(),
        branch: p.branch.to_string(),
        files: p.files.len(),
    })
}

/// A detached worktree that is removed, with its `node_modules` link, when dropped.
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
        let dir = shown(&self.dir);
        let _ = git_bare(
            self.repo,
            &["worktree", "remove", "--force", &dir],
            GIT_TIMEOUT,
        );
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = git_bare(self.repo, &["worktree", "prune"], GIT_TIMEOUT);
    }
}

/// Why `rel` is not a path inside `root` (canonical) reached through no symlink, else None. A
/// path that doesn't exist yet is checked as far as it does.
pub(crate) fn outside(root: &Path, rel: &str) -> Option<String> {
    let mut at = root.to_path_buf();
    for part in Path::new(rel).components() {
        let std::path::Component::Normal(part) = part else {
            return Some(format!("{rel} is not a plain relative path"));
        };
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                return Some(format!("{rel} goes through a symlink"))
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => return Some(format!("can't check {rel}: {e}")),
        }
    }
    match at.canonicalize() {
        Ok(c) if c.starts_with(root) => None,
        Ok(_) => Some(format!("{rel} resolves outside the worktree")),
        Err(e) => Some(format!("can't check {rel}: {e}")),
    }
}

fn any_outside(root: &Path, files: &[String]) -> Option<String> {
    files.iter().find_map(|f| outside(root, f))
}

/// The tree staged in `wt`. Refused when a path that differs from `base` isn't one of `files`, is a
/// symlink or submodule, or needs a git filter.
pub(crate) fn staged_tree(wt: &Path, base: &str, files: &[String]) -> Result<String, String> {
    let (ok, so, err) = git_bare(
        wt,
        &["diff", "--cached", "--raw", "-z", "--no-renames", base],
        GIT_TIMEOUT,
    );
    if !ok {
        return Err(format!("can't read the staged change: {err}"));
    }
    let fields: Vec<&str> = so.split('\0').collect();
    for pair in fields.chunks(2) {
        let [meta, p] = pair else { continue };
        let modes: Vec<&str> = meta
            .trim_start_matches(':')
            .split_whitespace()
            .take(2)
            .collect();
        if modes.iter().any(|m| matches!(*m, "120000" | "160000")) {
            return Err(format!("{p} would be a symlink or submodule"));
        }
        if !files.iter().any(|f| f == p) {
            return Err(format!("{p} is staged but the card doesn't name it"));
        }
    }
    needs_no_filter(wt, files)?;
    let (ok, tree, err) = git_bare(wt, &["write-tree"], GIT_TIMEOUT);
    if ok {
        Ok(tree)
    } else {
        Err(format!("can't read the staged change: {err}"))
    }
}

/// The commit checked out in `wt`. Refused unless it holds exactly `tree` and `base` is its parent,
/// by the commit's own text: `.git/info/grafts` can give git another parent.
pub(crate) fn commit_of(wt: &Path, base: &str, tree: &str) -> Result<String, String> {
    let read = |args: &[&str]| {
        let (ok, so, err) = git_bare(wt, args, GIT_TIMEOUT);
        if ok {
            Ok(so)
        } else {
            Err(format!("can't read the commit: {err}"))
        }
    };
    let sha = read(&["rev-parse", "HEAD"])?;
    let text = read(&["cat-file", "commit", &sha])?;
    let of = |key: &str| -> Vec<&str> {
        text.lines()
            .take_while(|l| !l.is_empty())
            .filter_map(|l| l.strip_prefix(key))
            .collect()
    };
    if of("tree ") == [tree] && of("parent ") == [base] {
        Ok(sha)
    } else {
        Err("the commit isn't the change the card showed; nothing was pushed".into())
    }
}

/// The push option that lets `branch` move only from `at`, its tip on origin when the card was
/// checked; without `at`, only while origin has no such branch.
pub(crate) fn lease(branch: &str, at: Option<&str>) -> String {
    format!(
        "--force-with-lease=refs/heads/{branch}:{}",
        at.unwrap_or_default()
    )
}

/// garita has no validate command; its doctor reads the config and reports a bad one as a config
/// error.
fn garita_validate(wt: &Path) -> Option<String> {
    let exe = match crate::web::isolated::garita() {
        Ok(p) => p,
        Err(why) => return Some(format!("garita didn't run: {why}")),
    };
    let mut cmd = Command::new(exe);
    cmd.arg("doctor").current_dir(wt);
    if let Err(why) = no_repo_code(tool_env(&mut cmd), wt) {
        return Some(format!("garita didn't run: {why}"));
    }
    let (_, out, _) = run_bounded_input(cmd, GIT_TIMEOUT, None);
    let rep: Value = serde_json::from_str(&out).ok()?;
    let config = rep
        .get("error_kinds")
        .and_then(Value::as_array)
        .is_some_and(|k| k.iter().any(|x| x == "config"));
    config.then(|| {
        format!(
            "garita rejects the config: {}",
            super::common::py_str(rep.get("error"))
        )
    })
}

/// The error findings of a JSON check report (`{"findings": [...]}`), one per line; else the raw
/// tail.
fn check_findings(out: &str, err: &str) -> String {
    let items: Vec<Value> = serde_json::from_str::<Value>(out)
        .ok()
        .and_then(|r| r.get("findings").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let level = |f: &Value| {
        f.get("level")
            .or_else(|| f.get("severity"))
            .and_then(Value::as_str)
            .is_some_and(|l| matches!(l, "error" | "warning"))
    };
    let shown_items: Vec<&Value> = if items.iter().any(level) {
        items.iter().filter(|f| level(f)).collect()
    } else {
        items.iter().collect()
    };
    let lines: Vec<String> = shown_items
        .iter()
        .map(|f| {
            let rule = f
                .get("rule")
                .or_else(|| f.get("rule_id"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let msg = f
                .get("message")
                .and_then(Value::as_str)
                .map_or_else(|| f.to_string(), str::to_string);
            format!("{rule}: {msg}")
        })
        .collect();
    if lines.is_empty() {
        last_chars(format!("{err}{out}").trim(), 3000)
    } else {
        last_chars(&lines.join("\n"), 3000)
    }
}

pub(super) fn run_check(wt: &Path, check: &str) -> Option<String> {
    let Some(argv) = shlex::split(check).filter(|a| !a.is_empty()) else {
        return Some(format!("`{check}` did not run: not a command line"));
    };
    let prog = match crate::web::isolated::program(&argv[0]) {
        Ok(p) => p,
        Err(why) => return Some(format!("`{check}` did not run: {why}")),
    };
    let mut cmd = Command::new(prog);
    cmd.args(&argv[1..]).current_dir(wt);
    if let Err(why) = no_repo_code(tool_env(&mut cmd), wt) {
        return Some(format!("`{check}` did not run: {why}"));
    }
    // A repo's own command: what it asks GitHub can't be seen from here.
    super::github::note_asked();
    let (ok, out, err) = run_bounded_input(cmd, GIT_TIMEOUT, None);
    (!ok).then(|| {
        format!(
            "`{check}` failed:\n{}{}",
            check_findings(&out, &err),
            filter_note(wt)
        )
    })
}

fn apply_on(
    p: &Plan<'_>,
    base: &str,
    lease: &str,
    title: &str,
    todo_id: &str,
    by: &str,
    via: Via<'_>,
) -> Result<String, String> {
    let tmp = Scratch::new("podio-apply-").map_err(|e| e.to_string())?;
    let pf = tmp.0.join("change.patch");
    std::fs::write(&pf, p.patch).map_err(|e| format!("can't write the patch: {e}"))?;
    let pf = shown(&pf);
    let wt = Worktree {
        repo: &p.path,
        dir: tmp.0.join("wt"),
    };
    let dir = shown(&wt.dir);
    let (ok, _, err) = git_bare(
        &p.path,
        &["worktree", "add", "--detach", "--quiet", &dir, base],
        GIT_TIMEOUT,
    );
    if !ok {
        return Err(format!("worktree failed: {err}"));
    }
    let root = wt
        .dir
        .canonicalize()
        .map_err(|e| format!("can't read the worktree: {e}"))?;
    if let Some(e) = any_outside(&root, &p.files) {
        return Err(e);
    }
    let (mut ok, _, mut err) = git_bare(&wt.dir, &["apply", "--check", &pf], GIT_TIMEOUT);
    if ok {
        (ok, _, err) = git_bare(&wt.dir, &["apply", "--index", &pf], GIT_TIMEOUT);
    }
    if !ok {
        return Err(format!(
            "the patch doesn't apply to {} at {}:\n{err}",
            p.branch,
            short(base)
        ));
    }
    let tree = staged_tree(&wt.dir, base, &p.files)?;
    if let Some(e) = any_outside(&root, &p.files) {
        return Err(e);
    }
    // The repo's check may run tools from node_modules, which a fresh worktree lacks.
    let modules = p.path.join("node_modules");
    if modules.is_dir() {
        let _ = std::os::unix::fs::symlink(&modules, wt.dir.join("node_modules"));
    }
    let problem = match &p.setup {
        Bootstrap::Off { check, .. } => check
            .as_deref()
            .filter(|c| !c.contains("{record}"))
            .and_then(|c| run_check(&wt.dir, c)),
        setup => {
            let enable = match setup {
                Bootstrap::Enable { config, path } => {
                    let new = std::fs::read_to_string(wt.dir.join(path))
                        .map_err(|e| format!("can't read {path}: {e}"))?;
                    enables_apply_only(config, &new)
                }
                _ => None,
            };
            enable.or_else(|| {
                p.files
                    .iter()
                    .any(|f| GARITA_CONFIGS.contains(&f.as_str()))
                    .then(|| garita_validate(&wt.dir))
                    .flatten()
            })
        }
    };
    if let Some(e) = problem {
        return Err(e);
    }
    no_relative_program(&wt.dir)?;
    let sha = p.sha256.get(..12).unwrap_or(p.sha256);
    let trailer = match via {
        Via::Page(_) => {
            format!("Applied-from-page: todo {todo_id}, sha256 {sha}\nApplied-by: {by}")
        }
        Via::Judge => format!("Applied-on-judge: todo {todo_id}, sha256 {sha}\nApplied-by: {by}"),
    };
    let (ok, _, err) = git_bare(
        &wt.dir,
        &["commit", "--quiet", "-m", title, "-m", &trailer],
        COMMIT_TIMEOUT,
    );
    if !ok {
        return Err(format!("commit failed:\n{err}"));
    }
    // Read before the push, so nothing that fails after it can hide that it was pushed.
    let sha = commit_of(&wt.dir, base, &tree)?;
    let refspec = format!("{sha}:refs/heads/{}", p.branch);
    crate::web::broker::room_for_push()?;
    if let Via::Page(still) = via {
        still()?;
    }
    super::github::note_asked();
    let (ok, _, err) = git_bare(
        &wt.dir,
        &["push", "--quiet", "--no-verify", lease, "origin", &refspec],
        PUSH_TIMEOUT,
    );
    if !ok {
        return Err(format!("push failed:\n{err}"));
    }
    Ok(sha)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::git;

    #[test]
    fn record_paths_are_normalized_like_pathlib() {
        assert_eq!(
            record_path("./docs//adr/ADR-1-x.md/").as_deref(),
            Some("docs/adr/ADR-1-x.md")
        );
        assert_eq!(record_path("RFC-12.md").as_deref(), Some("RFC-12.md"));
        for bad in [
            "/docs/ADR-1.md",
            "docs/../ADR-1.md",
            "docs/adr-1.md",
            "",
            "ADR-1.txt",
        ] {
            assert_eq!(record_path(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn fields_are_one_line_and_never_the_buttons_own() {
        let reserved = vec!["status".to_string(), "deciders".to_string()];
        assert_eq!(
            parse_field("--set", " Supersedes :  ADR-2 ", &reserved).ok(),
            Some(json!(["Supersedes", "ADR-2"]))
        );
        for bad in [
            "no colon",
            "Key:",
            "1a: x",
            "Key: |block",
            "Key: a\u{200b}b",
            "Key: [x]",
        ] {
            assert!(parse_field("--set", bad, &reserved).is_err(), "{bad:?}");
        }
        let e = parse_field("--set", "Status: Done", &reserved).err();
        assert!(e.is_some_and(|e| e
            .to_string()
            .contains("Status is set by the Accept button itself")));
    }

    #[test]
    fn the_longest_matching_folder_names_the_field() {
        let fields: FieldMaps = vec![(
            "decider",
            vec![
                (String::new(), "Deciders".into()),
                ("docs/rfc".into(), "Approvers".into()),
                ("docs/rfc/old/".into(), "Owner".into()),
            ],
        )];
        assert_eq!(
            record_field(&fields, "decider", "docs/rfc/RFC-1.md"),
            "Approvers"
        );
        assert_eq!(
            record_field(&fields, "decider", "docs/rfc/old/RFC-1.md"),
            "Owner"
        );
        assert_eq!(
            record_field(&fields, "decider", "docs/rfcs/RFC-1.md"),
            "Deciders"
        );
        assert_eq!(
            record_field(&fields, "date", "docs/rfc/RFC-1.md"),
            "Accepted"
        );
    }

    #[test]
    fn a_patch_names_its_files_or_is_refused() {
        let ok = "diff --git a/.podio/config.yml b/.podio/config.yml\nnew file mode 100644\n--- /dev/null\n+++ b/.podio/config.yml\n@@ -0,0 +1 @@\n+page: {apply: true}\n";
        assert_eq!(patch_files(ok), Ok(vec![".podio/config.yml".to_string()]));
        let plain = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(patch_files(plain).is_err_and(|e| e.starts_with("only git-format patches")));
        let link = "diff --git a/l b/l\nnew file mode 120000\n";
        assert_eq!(
            patch_files(link),
            Err("symlinks and submodules are refused".into())
        );
        let escape = "diff --git a/../x b/../x\n";
        assert!(patch_files(escape).is_err_and(|e| e.starts_with("unsafe path '../x'")));
        assert_eq!(
            patch_files("hello\n"),
            Err("the patch changes no files".into())
        );
    }

    #[test]
    fn a_stored_patch_must_match_its_sha256_and_its_listed_files() {
        let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
        let card = |sha: &str, files: Value| json!({"repo": "/nowhere", "branch": "b", "patch": patch, "sha256": sha, "files": files});
        let sha = sha256_hex(patch.as_bytes());
        let why = |v: &Value| plan(v).err().unwrap_or_default();
        assert_eq!(
            why(&card(&"0".repeat(64), json!(["x"]))),
            "the stored patch doesn't match its sha256"
        );
        assert_eq!(
            why(&card(&sha, json!(["x", "y"]))),
            "the patch touches other files than the card lists"
        );
        assert_eq!(
            why(&json!({"repo": "rel", "branch": "b", "patch": patch, "sha256": sha})),
            "rel is not a git checkout on this machine"
        );
        let check = apply_check(&card(&"0".repeat(64), json!(["x"])));
        assert_eq!(check["ok"], false);
        assert!(check["head"].is_null());
    }

    #[test]
    fn a_worktree_path_through_a_symlink_or_out_of_the_root_is_refused() {
        let tmp = Scratch::new("podio-card-test-").unwrap();
        let root = tmp.0.canonicalize().unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/a.md"), "x").unwrap();
        std::os::unix::fs::symlink("/etc", root.join("etc")).unwrap();
        std::os::unix::fs::symlink("a.md", root.join("docs/link.md")).unwrap();
        assert_eq!(outside(&root, "docs/a.md"), None);
        assert_eq!(outside(&root, "docs/new/b.md"), None, "not there yet");
        assert_eq!(
            outside(&root, "etc/passwd"),
            Some("etc/passwd goes through a symlink".into())
        );
        assert_eq!(
            outside(&root, "docs/link.md"),
            Some("docs/link.md goes through a symlink".into())
        );
        assert!(outside(&root, "../x").is_some());
        assert!(outside(&root, "/etc/passwd").is_some());
    }

    #[test]
    fn a_stored_accept_card_writes_only_known_one_line_fields() {
        let ok = json!({"record": "docs/rfc/RFC-5-x.md", "branch": "rfc-5",
            "set": [["Review", "2027-06"]], "also": [["docs/rfc/RFC-4-y.md", "Superseded-by", "RFC-5"]]});
        assert_eq!(accept_problem(&ok, &[]), None);
        let with = |k: &str, v: Value| {
            let mut a = ok.clone();
            a[k] = v;
            accept_problem(&a, &["Approvers".into()])
        };
        for bad in [
            json!([["Review", "a\nStatus: Rejected"]]),
            json!([["Review", "a\rb"]]),
            json!([["Review", "a\u{0}"]]),
            json!([["Review", " padded"]]),
            json!([["Status", "Rejected"]]),
            json!([["accepted", "2020-01-01"]]),
            json!([["approvers", "someone"]]),
            json!([["Bad: key", "x"]]),
            json!([["Review", 5]]),
            json!([["Review"]]),
            json!("Review: x"),
        ] {
            assert!(with("set", bad.clone()).is_some(), "set {bad}");
        }
        for bad in [
            json!([["docs/rfc/RFC-4-y.md", "Superseded-by", "x\ny"]]),
            json!([["docs/rfc/RFC-4-y.md", "status", "Draft"]]),
            json!([["docs/rfc/RFC-5-x.md", "Superseded-by", "RFC-5"]]),
            json!([["../RFC-4-y.md", "Superseded-by", "RFC-5"]]),
            json!([["docs/rfc/notes.md", "Superseded-by", "RFC-5"]]),
        ] {
            assert!(with("also", bad.clone()).is_some(), "also {bad}");
        }
        assert!(with("record", json!("./docs/rfc/RFC-5-x.md")).is_some());
        assert!(with("branch", json!("-rf")).is_some());
    }

    #[test]
    fn a_check_report_names_its_error_findings() {
        let rep = r#"{"findings": [{"level": "info", "message": "fine"}, {"level": "error", "rule": "r1", "message": "bad"}]}"#;
        assert_eq!(check_findings(rep, ""), "r1: bad");
        assert_eq!(check_findings("plain", "oops\n"), "oops\nplain");
    }

    #[test]
    fn enabling_apply_may_add_only_that_key() {
        assert_eq!(
            enables_apply_only(
                "page:\n  merge: true\n",
                "page:\n  merge: true\n  apply: yes\n"
            ),
            None
        );
        assert_eq!(enables_apply_only("", "page: {apply: true}\n"), None);
        assert!(enables_apply_only(
            "page:\n  merge: true\n",
            "page:\n  merge: false\n  apply: true\n"
        )
        .is_some());
    }
    /// A bare origin and a clone of it standing in for the repo's main checkout, on `main`, with a
    /// working branch `notes` on origin.
    struct Fixture {
        tmp: Scratch,
        origin: PathBuf,
        repo: PathBuf,
        tip: String,
    }

    fn sh(dir: &Path, args: &[&str]) -> String {
        let (ok, so, err) = git(dir, args, &[], GIT_TIMEOUT);
        assert!(ok, "git {args:?} in {}: {err}", dir.display());
        so
    }

    impl Fixture {
        fn new() -> Self {
            let tmp = Scratch::new("podio-fixture-").unwrap();
            let origin = tmp.0.join("origin.git");
            let repo = tmp.0.join("repo");
            sh(
                &tmp.0,
                &["init", "-q", "--bare", "-b", "main", "origin.git"],
            );
            sh(&tmp.0, &["init", "-q", "-b", "main", "repo"]);
            for (k, v) in [
                ("user.name", "Apply Test"),
                ("user.email", "apply@example.com"),
                ("commit.gpgsign", "false"),
            ] {
                sh(&repo, &["config", k, v]);
            }
            sh(&repo, &["remote", "add", "origin", &shown(&origin)]);
            std::fs::write(repo.join("a.txt"), "one\n").unwrap();
            sh(&repo, &["add", "."]);
            sh(&repo, &["commit", "-qm", "init"]);
            sh(&repo, &["push", "-q", "origin", "main"]);
            sh(&repo, &["branch", "notes"]);
            sh(&repo, &["push", "-q", "origin", "notes"]);
            let tip = sh(&repo, &["rev-parse", "notes"]);
            Fixture {
                tmp,
                origin,
                repo,
                tip,
            }
        }

        fn patch(&self, from: &str, to: &str) -> String {
            let at = self.tmp.0.join("scratch-tree");
            sh(
                &self.tmp.0,
                &["clone", "-q", &shown(&self.repo), &shown(&at)],
            );
            std::fs::write(at.join("a.txt"), to).unwrap();
            let patch = format!(
                "{}\n",
                sh(&at, &["diff", "--src-prefix=a/", "--dst-prefix=b/"])
            );
            assert!(patch.contains(from.trim_end()), "{patch}");
            std::fs::remove_dir_all(&at).unwrap();
            patch
        }

        fn run(&self, patch: &str, check: Option<&str>) -> Result<String, String> {
            let sha = sha256_hex(patch.as_bytes());
            let plan = Plan {
                path: self.repo.clone(),
                branch: "notes",
                patch,
                sha256: &sha,
                files: vec!["a.txt".to_string()],
                setup: Bootstrap::Off {
                    check: check.map(str::to_string),
                    judge: None,
                },
                default: "main".to_string(),
            };
            let lease = lease("notes", Some(&self.tip));
            let via = Via::Page(&|| Ok(()));
            apply_on(&plan, &self.tip, &lease, "Edit a", "7", "me", via)
        }

        fn checkout(&self) -> [String; 5] {
            [
                sh(&self.repo, &["status", "--porcelain"]),
                sh(&self.repo, &["rev-parse", "HEAD"]),
                sh(&self.repo, &["symbolic-ref", "HEAD"]),
                sh(&self.repo, &["worktree", "list", "--porcelain"]),
                std::fs::read_to_string(self.repo.join("a.txt")).unwrap(),
            ]
        }

        fn origin_notes(&self) -> String {
            sh(&self.origin, &["rev-parse", "notes"])
        }
    }

    fn apply_dirs() -> Vec<String> {
        let prefix = format!("podio-apply-{}-", std::process::id());
        let mut dirs: Vec<String> = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .flatten()
            .map(|d| d.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(&prefix))
            .collect();
        dirs.sort();
        dirs
    }

    fn one_apply_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(unix)]
    #[test]
    fn reading_a_card_runs_no_hook_monitor_or_filter_of_the_checkout() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new();
        let patch = f.patch("one", "two\n");
        let hooks = f.tmp.0.join("hooks");
        let ran = f.tmp.0.join("ran");
        std::fs::create_dir(&hooks).unwrap();
        for name in ["reference-transaction", "post-index-change", "fsmonitor"] {
            let hook = hooks.join(name);
            let text = format!("#!/bin/sh\necho {name} >> {}\n", ran.display());
            std::fs::write(&hook, text).unwrap();
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        sh(&f.repo, &["update-ref", "-d", "refs/remotes/origin/notes"]);
        sh(&f.repo, &["config", "core.hooksPath", &shown(&hooks)]);
        let attributes = f.repo.join(".git/info/attributes");
        std::fs::write(attributes, "* filter=own\n").unwrap();
        let filter = format!("echo filter >> {}; cat", ran.display());
        for command in ["filter.own.smudge", "filter.own.clean"] {
            sh(&f.repo, &["config", command, &filter]);
        }
        let monitor = shown(&hooks.join("fsmonitor"));
        sh(&f.repo, &["config", "core.fsmonitor", &monitor]);
        let tip = f.tip.as_str();
        assert_eq!(
            apply_base(&f.repo, "notes", "main"),
            Ok((tip.to_string(), false))
        );
        assert_eq!(patch_applies(&f.repo, tip, &patch), None);
        let two = patched_text(&f.repo, tip, &patch, "a.txt");
        assert_eq!(two.as_deref().map(str::trim), Ok("two"));
        assert_eq!(blob_at(&f.repo, tip, "a.txt"), Ok(Some(b"one\n".to_vec())));
        let two = patched_bytes(&f.repo, tip, &patch, "a.txt");
        assert_eq!(two, Ok(Some(b"two\n".to_vec())));
        assert!(!ran.exists(), "{:?}", std::fs::read_to_string(&ran));
    }

    #[test]
    fn apply_pushes_from_its_own_worktree_and_leaves_the_main_checkout_alone() {
        let _one = one_apply_at_a_time();
        let f = Fixture::new();
        let patch = f.patch("one", "one\ntwo\n");
        let before = f.checkout();
        let commit = f.run(&patch, Some("true")).unwrap();
        assert_eq!(f.origin_notes(), commit);
        assert_eq!(sh(&f.origin, &["rev-parse", "notes^"]), f.tip);
        assert_eq!(f.checkout(), before, "the main checkout is untouched");
        assert_eq!(before[3].matches("worktree ").count(), 1);
        assert_eq!(apply_dirs(), Vec::<String>::new());
    }

    #[test]
    fn apply_with_the_branch_checked_out_in_another_worktree_still_leaves_the_main_checkout_alone()
    {
        let _one = one_apply_at_a_time();
        let f = Fixture::new();
        let other = f.tmp.0.join("other");
        sh(&f.repo, &["worktree", "add", "-q", &shown(&other), "notes"]);
        let patch = f.patch("one", "one\ntwo\n");
        let before = f.checkout();
        let other_head = sh(&other, &["rev-parse", "HEAD"]);
        let commit = f.run(&patch, None).unwrap();
        assert_eq!(f.origin_notes(), commit, "pushed from its own worktree");
        assert_eq!(f.checkout(), before, "the main checkout is untouched");
        assert_eq!(before[3].matches("worktree ").count(), 2, "{}", before[3]);
        assert_eq!(sh(&other, &["rev-parse", "HEAD"]), other_head);
        assert_eq!(sh(&other, &["status", "--porcelain"]), "");
        assert_eq!(apply_dirs(), Vec::<String>::new());
    }

    #[test]
    fn a_patch_that_does_not_apply_changes_nothing_and_leaves_nothing() {
        let _one = one_apply_at_a_time();
        let f = Fixture::new();
        let patch = f.patch("one", "uno\n").replace("-one", "-zzz");
        let before = f.checkout();
        let err = f.run(&patch, None).unwrap_err();
        assert!(err.starts_with("the patch doesn't apply to notes"), "{err}");
        assert_eq!(f.origin_notes(), f.tip);
        assert_eq!(f.checkout(), before);
        assert_eq!(apply_dirs(), Vec::<String>::new());
    }

    #[test]
    fn a_failing_check_changes_nothing_and_leaves_nothing() {
        let _one = one_apply_at_a_time();
        let f = Fixture::new();
        let patch = f.patch("one", "one\ntwo\n");
        let before = f.checkout();
        let err = f.run(&patch, Some("false")).unwrap_err();
        assert!(err.starts_with("`false` failed"), "{err}");
        assert_eq!(f.origin_notes(), f.tip);
        assert_eq!(f.checkout(), before);
        assert_eq!(apply_dirs(), Vec::<String>::new());
    }

    #[test]
    fn a_rejected_push_changes_nothing_and_leaves_nothing() {
        let _one = one_apply_at_a_time();
        let f = Fixture::new();
        let patch = f.patch("one", "one\ntwo\n");
        let tree = sh(&f.repo, &["rev-parse", "notes^{tree}"]);
        let rival = sh(
            &f.repo,
            &["commit-tree", &tree, "-p", &f.tip, "-m", "rival"],
        );
        sh(
            &f.repo,
            &["push", "-q", "origin", &format!("{rival}:refs/heads/notes")],
        );
        let before = f.checkout();
        let (ran, asked) = crate::records::github::asked_during(|| f.run(&patch, None));
        let err = ran.unwrap_err();
        assert!(err.starts_with("push failed"), "{err}");
        assert!(asked, "a push that failed was still asked for");
        assert_eq!(f.origin_notes(), rival, "the rival commit stands");
        assert_eq!(f.checkout(), before);
        assert_eq!(apply_dirs(), Vec::<String>::new());
    }
}
