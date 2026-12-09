use std::process::{Command, Stdio};
use std::sync::LazyLock;

use base64::Engine;
use regex::{Regex, RegexBuilder};
use serde_json::Value;

use super::common::{die, repr, Res};

const CONFIG_LABEL: &str = ".podio/config.yml";
const MERGE_VIA: [&str; 4] = ["auto", "queue", "auto-merge", "watch"];

fn ci(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .expect("pattern compiles")
}

static GITHUB_ASK: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\bapprove\b.*\bon github\b",
        r"\b(?:approve|merge)\s+(?:the\s+|this\s+|that\s+)?(?:pr|pull request)\b",
        r"\b(?:approve|merge)\s+(?:[\w.-]+/)?[\w.-]+#\d+",
        r"\bplease\s+(?:approve|merge)\b",
        r"github\.com/[^\s/]+/[^\s/]+/pull/\d+.*\b(?:approve|merge)\b|\b(?:approve|merge)\b.*github\.com/[^\s/]+/[^\s/]+/pull/\d+",
    ]
    .into_iter()
    .map(ci)
    .collect()
});

static PREAPPROVAL: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\bmerge\b[\w\s,'-]{0,40}?\b(?:on|when|once|after|if)\s+(?:(?:ci|checks?|it|they)\s+(?:is|are|goes?|turns?)\s+)?green\b",
        r"\b(?:ok(?:ay)?|fine|go ahead|safe|clear(?:ed)?|good)\s+to\s+(?:auto-?)?merge\b",
        r"\b(?:approve|authori[sz]e|allow)\s+(?:auto-?)?merging\b",
        r"\bpre-?approv\w*\b",
        r"\b(?:can|may|should)\s+(?:i|we|you)\s+(?:auto-?)?merge\b",
    ]
    .into_iter()
    .map(ci)
    .collect()
});

static OWNER_REPO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"github\.com/([A-Za-z0-9-]+)/([A-Za-z0-9._-]+)/pull/\d+|\b([A-Za-z0-9-]+)/([A-Za-z0-9._-]+)#\d+")
        .expect("pattern compiles")
});

static MERGE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([A-Za-z0-9](?:[A-Za-z0-9-]{0,38}))/([A-Za-z0-9._-]{1,100})/pull/([1-9][0-9]{0,9})$")
        .expect("pattern compiles")
});

fn owner_repo(text: &str) -> Option<String> {
    let m = OWNER_REPO.captures(text)?;
    let pick = |a, b| m.get(a).or_else(|| m.get(b)).map(|x| x.as_str());
    Some(format!("{}/{}", pick(1, 3)?, pick(2, 4)?))
}

/// `gh` with an argv list: whether it succeeded, its stdout and the tail of its stderr.
pub fn gh(args: &[&str]) -> (bool, String, String) {
    let out = Command::new("gh").args(args).stdin(Stdio::null()).output();
    match out {
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            let tail: Vec<char> = err.chars().collect();
            let err = tail[tail.len().saturating_sub(1000)..].iter().collect();
            (
                o.status.success(),
                String::from_utf8_lossy(&o.stdout).into_owned(),
                err,
            )
        }
        Err(e) => (false, String::new(), format!("cannot run gh: {e}")),
    }
}

/// `None` if `<owner>/<repo>` lets the page merge its PRs, else why not.
pub fn merge_enabled(repo: &str) -> Option<String> {
    let path = ".podio/config.yml";
    let (ok, so, se) = gh(&["api", &format!("repos/{repo}/contents/{path}")]);
    if !ok {
        if se.contains("404") || se.contains("Not Found") {
            return Some(format!(
                "{repo} has no {CONFIG_LABEL} on its default branch"
            ));
        }
        return Some(format!("can't read {repo}'s {path}: {se}"));
    }
    let text = serde_json::from_str::<Value>(&so)
        .ok()
        .and_then(|v| v.get("content")?.as_str().map(str::to_string))
        .and_then(|c| {
            let c: String = c.split_whitespace().collect();
            base64::engine::general_purpose::STANDARD.decode(c).ok()
        })
        .and_then(|b| String::from_utf8(b).ok());
    let Some(text) = text else {
        return Some(format!("can't read {repo}'s {path}: not a file"));
    };
    let doc: Result<Value, _> = yaml_serde::from_str(&text);
    let doc = match doc {
        Ok(d) => d,
        Err(e) => return Some(format!("{repo}'s {CONFIG_LABEL} doesn't parse: {e}")),
    };
    let page = doc.get("page").filter(|p| p.is_object());
    let via = page.and_then(|p| p.get("merge_via"));
    if let Some(v) = via {
        if !v.as_str().is_some_and(|v| MERGE_VIA.contains(&v)) {
            return Some(format!(
                "{repo}'s {CONFIG_LABEL}: page.merge_via must be one of {}",
                MERGE_VIA.join(", ")
            ));
        }
    }
    if page.and_then(|p| p.get("merge")) == Some(&Value::Bool(true)) {
        None
    } else {
        Some(format!(
            "{repo}'s {CONFIG_LABEL} doesn't set page.merge: true"
        ))
    }
}

/// `<owner>/<repo>` when a task title asks the person to approve or merge a PR on GitHub.
pub fn github_ask_repo(title: &str, why: Option<&str>) -> Option<String> {
    if !GITHUB_ASK.iter().any(|r| r.is_match(title)) {
        return None;
    }
    [Some(title), why]
        .into_iter()
        .flatten()
        .find_map(owner_repo)
}

fn preapproval_repo(texts: &[&str]) -> Option<String> {
    let joined = texts.join("\n");
    if !PREAPPROVAL
        .iter()
        .chain(GITHUB_ASK.iter())
        .any(|r| r.is_match(&joined))
    {
        return None;
    }
    owner_repo(&joined)
}

/// The scope's `decision_merge_asks` setting: `refuse` unless a security file named by
/// `PODIO_SECURITY_FILE` says otherwise.
fn merge_asks_mode(scope: &str) -> String {
    let doc = std::env::var_os("PODIO_SECURITY_FILE")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let key = "decision_merge_asks";
    let get = |section: Option<&Value>| section.and_then(|s| s.get(key)).cloned();
    doc.as_ref()
        .and_then(|d| get(d.get("scopes").and_then(|s| s.get(scope))))
        .or_else(|| doc.as_ref().and_then(|d| get(d.get("machine"))))
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "refuse".into())
}

/// Refuses a decision that asks the person to pre-approve merging a PR of a repo whose page
/// merges from a card.
pub fn refuse_merge_preapproval(scope: &str, texts: &[&str]) -> Res {
    let mode = merge_asks_mode(scope);
    if mode == "allow" {
        return Ok(());
    }
    let Some(repo) = preapproval_repo(texts) else {
        return Ok(());
    };
    if merge_enabled(&repo).is_some() {
        return Ok(());
    }
    if mode == "warn" {
        eprintln!(
            "warning: this decision asks to pre-approve merging a {repo} PR; a text answer never authorizes a merge. Prefer `podio ready <pr url>@<head>`"
        );
        return Ok(());
    }
    die(format!(
        "{repo} merges from the page's Merge card, so a decision can't pre-approve a merge: a text answer never authorizes one. Use `podio ready <pr url>@<head>`; its \"Merge when green\" pins the head the person approves"
    ))
}

/// `{url, head}` for `--merge URL@SHA`, once the repo has turned the Merge button on.
pub fn parse_merge(v: &str) -> Res<Value> {
    let (url, head) = v.rsplit_once('@').unzip();
    let m = url.and_then(|u| MERGE_URL.captures(u));
    let (Some(url), Some(head), Some(m)) = (url, head, m) else {
        return die(format!(
            "--merge: expected https://github.com/<owner>/<repo>/pull/<n>@<sha>, got {}",
            repr(v)
        ));
    };
    if head.len() != 40 || !head.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
        return die("--merge: the head must be the full 40-character lowercase hex sha");
    }
    if let Some(why) = merge_enabled(&format!("{}/{}", &m[1], &m[2])) {
        return die(format!(
            "--merge: {why}. The repo turns the Merge button on with `page: {{merge: true}}` in {CONFIG_LABEL}"
        ));
    }
    Ok(serde_json::json!({"url": url, "head": head}))
}
