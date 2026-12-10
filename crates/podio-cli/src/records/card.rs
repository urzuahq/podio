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
    config_label, config_paths, gh, page_section, repo_config_found, run_bounded_input, yaml11_bool,
};
use crate::proof::{git, origin_repo, repo_arg, tool_path};

/// The largest patch an Apply card holds; the page refuses anything bigger.
const APPLY_MAX: usize = 64 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(60);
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
        && Command::new("git")
            .args(["check-ref-format", "--branch", branch])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
}

fn default_branch(path: &Path, repo: &str) -> Option<String> {
    let (ok, so, _) = gh(&["api", &format!("repos/{repo}"), "--jq", ".default_branch"]);
    if ok && !so.trim().is_empty() {
        return Some(so.trim().to_string());
    }
    let (ok, so, _) = git(
        path,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        &[],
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
    if !FIELD_KEY.is_match(key)
        || key.chars().count() > 40
        || value.is_empty()
        || value.chars().count() > 300
        || !value.chars().all(printable)
        || value.starts_with(['|', '>', '&', '*', '!', '{', '['])
    {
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
/// (text and path), or on.
enum Bootstrap {
    NoConfig,
    Enable { config: String, path: String },
    Off,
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
    if let Some(Value::Object(acc)) = page.get("accept") {
        if acc
            .get("check")
            .is_some_and(|v| !v.is_null() && !v.is_string())
        {
            return Err(format!(
                "{repo}'s {}: page.accept.check must be a command string",
                config_label()
            ));
        }
    }
    Ok((repo, Bootstrap::Off))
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
    if let Some(p) = tool_path() {
        cmd.env("PATH", p);
    }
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
        Bootstrap::Off => Vec::new(),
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
    let (ok, _, err) = git(
        path,
        &["fetch", "--quiet", "origin", &refspec],
        &[],
        GIT_TIMEOUT,
    );
    if !ok {
        return Err(format!("fetch failed: {err}"));
    }
    let (ok, so, err) = git(
        path,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{branch}^{{commit}}"),
        ],
        &[],
        GIT_TIMEOUT,
    );
    if ok {
        Ok(so)
    } else {
        Err(err)
    }
}

/// The branch tip on origin, else the default branch's tip.
fn apply_base(path: &Path, branch: &str, default: &str) -> Result<String, String> {
    let (ok, so, err) = git(
        path,
        &[
            "ls-remote",
            "--heads",
            "origin",
            &format!("refs/heads/{branch}"),
        ],
        &[],
        GIT_TIMEOUT,
    );
    if !ok {
        return Err(format!("can't reach origin: {err}"));
    }
    fetch_branch(path, if so.is_empty() { default } else { branch })
}

/// A directory that is removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(prefix: &str) -> std::io::Result<Self> {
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
    let tmp = Scratch::new("podio-apply-read-").map_err(|e| e.to_string())?;
    let index = tmp.0.join("index");
    let show = format!(":{file}");
    let steps: [(&[&str], Option<&str>); 3] = [
        (&["read-tree", base], None),
        (&["apply", "--cached", "-"], Some(patch)),
        (&["show", &show], None),
    ];
    let mut last = String::new();
    for (args, input) in steps {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(path)
            .args(args)
            .env("GIT_INDEX_FILE", &index);
        if let Some(p) = tool_path() {
            cmd.env("PATH", p);
        }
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
        let enabled = apply_base(&path, branch, default).and_then(|base| {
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
    Ok(json!({
        "repo": shown(&path),
        "branch": branch,
        "patch": text,
        "sha256": sha256,
        "files": files,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
