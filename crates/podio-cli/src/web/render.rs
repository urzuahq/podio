//! The page: HTML rendered on the server from the `page cards` document. Every value from the store
//! or GitHub is escaped; links are kept only when they are http(s).

use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::status::{self, CHEVRON};
use crate::records::clock;
use crate::records::common::py_str;
use crate::records::tz::Zone;

pub(super) const CSS: &str = include_str!("page.css");
pub(super) const JS: &str = concat!(
    include_str!("patch.js"),
    "\n",
    include_str!("hand.js"),
    "\n",
    include_str!("page.js")
);

/// What a page and its server must agree on for the page to keep taking updates in place. A page
/// that is already open runs the script it loaded, so raise this only when that script can no longer
/// show this server's markup or call its routes: every open page then asks to be reloaded.
pub(super) const PAGE: u32 = 1;

pub(super) fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

pub(super) fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn link(url: &str, label: &str) -> String {
    let safe = url.starts_with("https://") || url.starts_with("http://");
    if safe {
        format!(
            "<a href=\"{}\" rel=\"noopener noreferrer\" target=\"_blank\">{}</a>",
            esc(url),
            esc(label)
        )
    } else {
        esc(label)
    }
}

fn when(v: &Value, k: &str) -> String {
    let t = s(v, k);
    if t.is_empty() {
        String::new()
    } else {
        status::rel(t, false)
    }
}

static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\$ )?((gh|git|cd|jq|sed|printf|curl|cargo|make|npm|npx|pnpm|podio|orch|ssh|ssh-keygen|scp|export|mkdir|rm|echo|cat|sudo|python3?|bash|sh|for|if|while|chmod|cp|mv|ls|tailscale)(\s|$)|[A-Za-z_][A-Za-z0-9_]*=\S)")
        .expect("pattern compiles")
});
static PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"github\.com/[^/]+/[^/]+/(pull|issues)/(\d+)").expect("pattern compiles")
});
static BLOB_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"github\.com/[^/]+/[^/]+/blob/[^#?]*/([^/#?]+)").expect("pattern compiles")
});
static SIZE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\d+(?:\.\d+)?)\s*(min|m\b|h|hour|hr|d\b|day)").expect("pattern compiles")
});

fn is_command(step: &str) -> bool {
    COMMAND.is_match(step.trim())
}

fn command_of(step: &str) -> &str {
    let t = step.trim();
    t.strip_prefix("$ ").unwrap_or(t)
}

/// A link's own label, else "PR #n", "Issue #n" or the file's name, else its URL.
fn link_label(url: &str, label: &str) -> String {
    if !label.is_empty()
        && !label.eq_ignore_ascii_case("url")
        && !label.eq_ignore_ascii_case("link")
    {
        return label.to_string();
    }
    if let Some(m) = PR_URL.captures(url) {
        let what = if &m[1] == "pull" { "PR" } else { "Issue" };
        return format!("{what} #{}", &m[2]);
    }
    if let Some(m) = BLOB_URL.captures(url) {
        return m[1].to_string();
    }
    url.to_string()
}

/// Minutes a card should take, for "Quickest first": a decision 1, one click 0, a size read as a
/// duration, anything else last.
pub(super) fn minutes(card: &Value) -> i64 {
    if s(card, "kind") == "decision" {
        return 1;
    }
    if one_click(card) {
        return 0;
    }
    let size = s(card, "size").to_lowercase();
    if size.contains("click") {
        return 0;
    }
    let Some(m) = SIZE.captures(&size) else {
        return 1_000_000;
    };
    let n: f64 = m[1].parse().unwrap_or(0.0);
    let unit = match &m[2] {
        u if u.starts_with('h') => 60.0,
        u if u.starts_with('d') => 1440.0,
        _ => 1.0,
    };
    (n * unit).round() as i64
}

fn actions_list(card: &Value) -> impl Iterator<Item = &str> {
    card.get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

pub(super) fn one_click(card: &Value) -> bool {
    actions_list(card).any(|a| matches!(a, "accept" | "apply" | "approve"))
        || super::merge::ready_step(card).is_some()
}

pub(super) fn informational(card: &Value) -> bool {
    s(card, "kind") == "stale"
}

fn button(action: &str, card: &Value, label: &str, extra: &[(&str, &str)]) -> String {
    let two_tap = matches!(action, "answer" | "accept" | "apply" | "approve");
    // A card's replies are equals; the row's button is the recommended one.
    let tone = if action == "answer" {
        ""
    } else {
        super::inbox::tone(action)
    };
    let confirm = if two_tap {
        format!(" data-confirm=\"{}\"", esc(&format!("Tap again: {label}")))
    } else {
        String::new()
    };
    let mut b = format!(
        "<button type=\"button\" class=\"uk-btn act{tone}\"{confirm} data-action=\"{}\" data-subject=\"{}\" data-card=\"{}\"",
        esc(action),
        esc(s(card, "subject")),
        esc(s(card, "id"))
    );
    for (k, v) in extra {
        let _ = write!(b, " data-{k}=\"{}\"", esc(v));
    }
    if super::inbox::risky(action, s(card, "category") == "policy") {
        b.push_str(" data-risky=\"1\"");
    }
    let _ = write!(b, " disabled>{}</button>", esc(label));
    b
}

fn steps_html(card: &Value) -> String {
    let steps: Vec<String> = card
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|st| py_str(Some(st)))
        .collect();
    if steps.is_empty() {
        return String::new();
    }
    let mut h = String::from("<div class=\"stepbox\">");
    let cmds: Vec<&str> = steps
        .iter()
        .filter(|t| is_command(t))
        .map(|t| command_of(t))
        .collect();
    if cmds.len() > 1 {
        let all = cmds
            .iter()
            .map(|c| format!("{{ {c}\n}}"))
            .collect::<Vec<_>>()
            .join(" &&\n");
        let _ = write!(
            h,
            "<button type=\"button\" class=\"uk-btn copy-all\" data-copy=\"{}\">Copy all commands</button>",
            esc(&all)
        );
    }
    h.push_str("<ol class=\"steps\">");
    for st in &steps {
        if is_command(st) {
            let _ = write!(
                h,
                "<li><div class=\"cmd\"><div class=\"uk-codeblock\"><pre><code>{0}</code></pre></div><button type=\"button\" class=\"uk-btn copy\" data-copy=\"{0}\" title=\"Copy command\">Copy</button></div></li>",
                esc(command_of(st))
            );
        } else {
            let _ = write!(h, "<li>{}</li>", esc(st));
        }
    }
    h.push_str("</ol></div>");
    h
}

fn is_one_click_record(card: &Value) -> bool {
    card.get("accept").is_some_and(Value::is_object)
        || card.get("apply").is_some_and(Value::is_object)
}

/// The steps of an Accept or Apply card, folded below its button.
fn by_hand_html(card: &Value) -> String {
    let steps = steps_html(card);
    if !is_one_click_record(card) || steps.is_empty() {
        return String::new();
    }
    format!("<details class=\"uk-disclosure by-hand\"><summary>{CHEVRON}Or do it by hand</summary>{steps}</details>")
}

/// A skill decision's facts, from its recorded policy and the files, never its editable text.
fn skill_html(f: &Value) -> String {
    let mut h = String::from("<div class=\"skill\">");
    let pre = |h: &mut String, label: &str, t: &str| {
        let _ = write!(
            h,
            "<p><b>{label}:</b></p><pre class=\"uk-code\">{}</pre>",
            esc(t)
        );
    };
    let v = |k: &str| py_str(f.get(k));
    if s(f, "kind") == "launch" {
        let _ = write!(
            h,
            "<p><b>Launch:</b> a domain with the {} skill v{} (files {}, launch {})</p><p><b>Project:</b> <code class=\"uk-code-inline\">{}</code> · <b>Roster:</b> {} · <b>Vars:</b> <code class=\"uk-code-inline\">{}</code></p>",
            esc(&v("skill")),
            esc(&v("version")),
            esc(v("hash").get(..12).unwrap_or("")),
            esc(v("skill_hash").get(..12).unwrap_or("")),
            esc(&v("project")),
            esc(&v("roster")),
            esc(&v("vars"))
        );
        if let Some(start) = f.get("start").filter(|x| x.is_object()) {
            let _ = write!(
                h,
                "<p><b>Start:</b> <code class=\"uk-code-inline\">{}</code></p>",
                esc(&start.to_string())
            );
        }
        if f.get("unchanged") != Some(&Value::Bool(true)) {
            h.push_str("<p class=\"error\">The skill, the vars or the scope's common.md changed since this was asked; the launch will be refused.</p>");
        }
        pre(&mut h, "Vars", s(f, "vars_text"));
        pre(&mut h, "Scope common.md", s(f, "common_text"));
    } else {
        let from = f
            .get("from")
            .filter(|x| !x.is_null())
            .map_or("no pin".to_string(), |x| format!("v{x}"));
        let _ = write!(
            h,
            "<p><b>Pin:</b> the {} skill from {} to v{}</p>",
            esc(&v("skill")),
            esc(&from),
            esc(&v("to"))
        );
        match f.get("diff").and_then(Value::as_object) {
            Some(d) if d.contains_key("error") => {
                let _ = write!(
                    h,
                    "<p class=\"error\">No diff: {}</p>",
                    esc(&py_str(d.get("error")))
                );
            }
            Some(d) => {
                for (file, text) in d {
                    pre(&mut h, file, text.as_str().unwrap_or(""));
                }
            }
            None => {}
        }
    }
    h.push_str("</div>");
    h
}

fn body_of(card: &Value) -> String {
    let mut h = String::new();
    if let Some(f) = card.get("skill").filter(|f| f.is_object()) {
        h.push_str(&skill_html(f));
    }
    let mut prose = String::new();
    for (k, label) in [
        ("what", "What"),
        ("why", "Why"),
        ("recommendation", "Recommendation"),
        ("reason", ""),
    ] {
        let t = s(card, k);
        if !t.is_empty() {
            if label.is_empty() {
                let _ = write!(prose, "<p>{}</p>", esc(t));
            } else {
                let _ = write!(prose, "<p><b>{label}:</b> {}</p>", esc(t));
            }
        }
    }
    if !prose.is_empty() {
        let _ = write!(h, "<div class=\"uk-prose\">{prose}</div>");
    }
    if let Some(req) = card
        .get("requires")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        h.push_str("<ul class=\"requires\">");
        for r in req {
            let _ = write!(
                h,
                "<li><code class=\"uk-code-inline\">{}</code> <span class=\"muted\">{}</span></li>",
                esc(s(r, "path")),
                esc(s(r, "pattern"))
            );
        }
        h.push_str("</ul>");
    }
    let setting = s(card, "setting");
    if !setting.is_empty() {
        let _ = write!(h, "<p class=\"muted\">Required by: {}</p>", esc(setting));
    }
    if let Some(links) = card.get("links").and_then(Value::as_array) {
        let ls: Vec<String> = links
            .iter()
            .map(|l| link(s(l, "url"), &link_label(s(l, "url"), s(l, "label"))))
            .collect();
        if !ls.is_empty() {
            let _ = write!(h, "<p class=\"links\">{}</p>", ls.join(" · "));
        }
    }
    if !is_one_click_record(card) {
        h.push_str(&steps_html(card));
    }
    if let Some(acc) = card.get("accept").filter(|a| a.is_object()) {
        h.push_str(&accept_html(card, acc));
    }
    if let Some(ap) = card.get("apply").filter(|a| a.is_object()) {
        h.push_str(&apply_html(card, ap));
    }
    h
}

fn diff_kind(line: &str) -> &'static str {
    const FILE: [&str; 11] = [
        "diff --git",
        "index ",
        "--- ",
        "+++ ",
        "new file",
        "deleted file",
        "old mode",
        "new mode",
        "rename ",
        "copy ",
        "similarity ",
    ];
    if FILE.iter().any(|p| line.starts_with(p)) {
        "file"
    } else if line.starts_with("@@") {
        "hunk"
    } else if line.starts_with('+') {
        "add"
    } else if line.starts_with('-') {
        "del"
    } else {
        "ctx"
    }
}

const DIFF_SHOWN: usize = 20;

fn diff_html(patch: &str) -> String {
    let lines: Vec<&str> = patch
        .strip_suffix('\n')
        .unwrap_or(patch)
        .split('\n')
        .collect();
    let long = lines.len() > DIFF_SHOWN;
    let mut h = format!(
        "<div class=\"uk-codeblock\"><pre class=\"diff{}\">",
        if long { " long" } else { "" }
    );
    for l in &lines {
        let _ = write!(
            h,
            "<span class=\"{}\">{}</span>",
            diff_kind(l),
            if l.is_empty() { " ".into() } else { esc(l) }
        );
    }
    h.push_str("</pre></div>");
    if long {
        h.push_str("<button type=\"button\" class=\"uk-btn show-all\">Show all</button>");
    }
    h
}

/// The last failed Accept or Apply, when the card's check carries one.
fn last_try(check: &Value) -> String {
    let e = s(check, "error");
    if e.is_empty() {
        String::new()
    } else {
        format!(
            "<p class=\"error try\">Last try failed: <span class=\"pre\">{}</span></p>",
            esc(e)
        )
    }
}

fn apply_html(card: &Value, ap: &Value) -> String {
    let check = &card["apply_check"];
    let head = s(check, "head");
    let at = if head.is_empty() {
        String::new()
    } else {
        let short: String = head.chars().take(7).collect();
        format!(
            " at <code class=\"uk-code-inline\" title=\"{}\">{}</code>",
            esc(head),
            esc(&short)
        )
    };
    let new = if check["new_branch"] == Value::Bool(true) {
        " <span class=\"new-branch\">(a new branch from the default branch)</span>"
    } else {
        ""
    };
    let files: Vec<String> = ap["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            format!(
                "<li><code class=\"uk-code-inline\">{}</code></li>",
                esc(&py_str(Some(f)))
            )
        })
        .collect();
    format!(
        "{}<p class=\"muted\">Applies to <code class=\"uk-code-inline\">{}</code>{at}{new}:</p><ul class=\"files\">{}</ul>{}{}",
        judge_html(&ap["judge"]),
        esc(&match s(ap, "github") {
            "" => s(ap, "branch").to_string(),
            repo => format!("{repo}:{}", s(ap, "branch")),
        }),
        files.join(""),
        diff_html(s(ap, "patch")),
        last_try(check)
    )
}

/// What the repo's Apply judge said, first on the card: why it escalated to the person, or (in
/// shadow mode) that it would have applied the patch itself.
fn judge_html(j: &Value) -> String {
    let Some(kind) = j.get("kind").and_then(Value::as_str) else {
        return String::new();
    };
    let shadow = s(j, "mode") == "shadow";
    let head = match kind {
        "allow" if shadow => {
            "The judge would allow this (shadow: it still waits on you)".to_string()
        }
        "allow" => "The judge allowed this, but applying it failed".to_string(),
        "pending" => "The page is asking the judge about this".to_string(),
        _ => "The judge escalated this to you".to_string(),
    };
    let mut reasons: Vec<String> = j["reasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|r| format!("<li>{}</li>", esc(r)))
        .collect();
    if let Some(e) = j.get("apply_error").and_then(Value::as_str) {
        reasons.push(format!("<li>{}</li>", esc(e)));
    }
    let list = if reasons.is_empty() {
        String::new()
    } else {
        format!("<ul class=\"judge-reasons\">{}</ul>", reasons.join(""))
    };
    format!(
        "<div class=\"judge\" data-judge=\"{}\"><p><strong>{}</strong> <span class=\"muted\">(<code class=\"uk-code-inline\">{}</code>)</span></p>{list}</div>",
        esc(kind),
        esc(&head),
        esc(s(j, "command"))
    )
}

/// Everything Accept writes, as its last check found it: the button writes nothing else.
fn accept_html(card: &Value, acc: &Value) -> String {
    let check = &card["accept_check"];
    let mut h = String::from("<dl class=\"accept\">");
    let mut row = |label: &str, value: String| {
        let _ = write!(h, "<dt>{label}</dt><dd>{value}</dd>");
    };
    let gh_repo = s(check, "repo");
    let path = format!(
        "<code class=\"uk-code-inline\">{}</code>",
        esc(s(acc, "repo"))
    );
    row(
        "Repo",
        if gh_repo.is_empty() {
            path
        } else {
            format!(
                "<code class=\"uk-code-inline\">{}</code> <span class=\"muted\">{path}</span>",
                esc(gh_repo)
            )
        },
    );
    let head = s(check, "head");
    let at = if head.is_empty() {
        String::new()
    } else {
        let short: String = head.chars().take(7).collect();
        format!(
            " at <code class=\"uk-code-inline\" title=\"{}\">{}</code>",
            esc(head),
            esc(&short)
        )
    };
    row(
        "Branch",
        format!(
            "<code class=\"uk-code-inline\">{}</code>{at}",
            esc(s(acc, "branch"))
        ),
    );
    let id = s(acc, "id");
    let id = if id.is_empty() {
        String::new()
    } else {
        format!(" ({})", esc(id))
    };
    row(
        "Record",
        format!(
            "<code class=\"uk-code-inline\">{}</code>{id}",
            esc(s(acc, "record"))
        ),
    );
    let title = s(check, "title");
    if !title.is_empty() {
        row("Title", esc(title));
    }
    if check["head"].is_string() {
        row(
            "Status",
            check["status"]
                .as_str()
                .map_or("<span class=\"muted\">missing</span>".into(), esc),
        );
    }
    let rows = |key: &str| -> Vec<Vec<String>> {
        acc.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_array)
            .map(|r| r.iter().map(|x| esc(&py_str(Some(x)))).collect())
            .collect()
    };
    let set: Vec<String> = rows("set")
        .iter()
        .map(|r| format!("<code class=\"uk-code-inline\">{}</code>", r.join(": ")))
        .collect();
    if !set.is_empty() {
        row("Also sets", set.join("<br>"));
    }
    let also: Vec<String> = rows("also")
        .iter()
        .map(|r| match r.split_first() {
            Some((path, line)) => format!("<code class=\"uk-code-inline\">{path}</code>: <code class=\"uk-code-inline\">{}</code>", line.join(": ")),
            None => String::new(),
        })
        .collect();
    if !also.is_empty() {
        row("In other records", also.join("<br>"));
    }
    h.push_str("</dl>");
    let summary = s(check, "summary");
    let url = s(check, "url");
    if !summary.is_empty() || !url.is_empty() {
        h.push_str("<div class=\"record\"><p class=\"record-label\">What you're accepting</p>");
        let _ = write!(h, "<div class=\"uk-prose\">{}</div>", record_text(summary));
        if !url.is_empty() {
            let _ = write!(h, "<p>{}</p>", link(url, "Read the full record on GitHub"));
        }
        h.push_str("</div>");
    }
    h.push_str(&last_try(check));
    h
}

/// A Markdown list item's text.
fn list_item(l: &str) -> Option<&str> {
    let l = l.trim_start();
    l.strip_prefix("- ")
        .or_else(|| l.strip_prefix("* "))
        .or_else(|| {
            let (n, rest) = l.split_once(". ")?;
            (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then_some(rest)
        })
        .map(str::trim_start)
}

/// A record's summary as paragraphs, and as a list where every line of a paragraph is an item.
fn record_text(text: &str) -> String {
    let mut h = String::new();
    for block in text.split("\n\n").map(str::trim).filter(|b| !b.is_empty()) {
        let lines: Vec<&str> = block.lines().collect();
        if lines.iter().all(|l| list_item(l).is_some()) {
            h.push_str("<ul>");
            for l in lines {
                let _ = write!(h, "<li>{}</li>", esc(list_item(l).unwrap_or(l)));
            }
            h.push_str("</ul>");
        } else {
            let _ = write!(h, "<p>{}</p>", esc(block));
        }
    }
    h
}

/// The Accept button, pinned to the branch tip its last check found; none while it can't run.
fn accept_button(card: &Value) -> String {
    let check = &card["accept_check"];
    let head = s(check, "head");
    if check["ok"] != Value::Bool(true) || head.is_empty() {
        let why: Vec<String> = check["blocked"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|b| esc(&py_str(Some(b))))
            .collect();
        return if why.is_empty() {
            "<span class=\"muted\">Checking the branch…</span>".into()
        } else {
            format!(
                "<span class=\"muted\">Accept is blocked: {}</span>",
                why.join("; ")
            )
        };
    }
    let short: String = head.chars().take(7).collect();
    let b = button(
        "accept",
        card,
        &format!("Accept at {short}"),
        &[("head", head), ("needs-gh", "1")],
    );
    format!("{b}<p class=\"as-you muted\" data-as=\"accept\"></p>")
}

/// The Apply button, pinned to the patch and the head its last check found; none while the patch
/// doesn't apply.
fn apply_button(card: &Value) -> String {
    let ap = &card["apply"];
    let check = &card["apply_check"];
    let head = s(check, "head");
    if check["ok"] != Value::Bool(true) || head.is_empty() {
        let why: Vec<String> = check["blocked"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|b| esc(&py_str(Some(b))))
            .collect();
        return if why.is_empty() {
            "<span class=\"muted\">Checking whether the patch applies…</span>".into()
        } else {
            format!(
                "<span class=\"muted\">Apply is blocked: {}</span>",
                why.join("; ")
            )
        };
    }
    let short: String = head.chars().take(7).collect();
    let b = button(
        "apply",
        card,
        &format!("Apply to {} at {short}", s(ap, "branch")),
        &[
            ("head", head),
            ("sha256", s(ap, "sha256")),
            ("needs-gh", "1"),
        ],
    );
    format!(
        "{b}<p class=\"as-you muted\" data-as=\"apply\" data-branch=\"{}\"></p>",
        esc(s(ap, "branch"))
    )
}

fn textarea(field: &str, rows: u8, wrap: &str, extra: &str) -> String {
    format!("<uk-textarea{wrap}><textarea class=\"uk-textarea\" data-field=\"{field}\" maxlength=\"1000\" rows=\"{rows}\"{extra}></textarea></uk-textarea>")
}

fn actions_of(card: &Value) -> String {
    let acts: Vec<&str> = card
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut h = String::new();
    let mut reason = false;
    for a in &acts {
        match *a {
            "approve" if s(card, "kind") == "merge" => {}
            "approve" => {
                let head = s(card, "head");
                let short: String = head.chars().take(7).collect();
                h.push_str(&button(
                    "approve",
                    card,
                    &if super::merge_html::over_changes(card) {
                        format!("Approve over changes requested {short}")
                    } else {
                        format!("Approve {short}")
                    },
                    &[("head", head), ("needs-gh", "1")],
                ));
            }
            "answer" if card.get("page") == Some(&Value::Bool(false)) => {
                for r in crate::records::common::offered_replies(card) {
                    let _ = write!(
                        h,
                        "<button type=\"button\" class=\"uk-btn copy\" data-copy=\"{0}\">{0}</button>",
                        esc(&r)
                    );
                }
                h.push_str("<span class=\"muted\">Answer in its thread</span>");
            }
            "answer" => {
                for r in crate::records::common::offered_replies(card) {
                    let mut extra = vec![("reply", r.as_str())];
                    if s(card, "category") == "policy" {
                        extra.push(("stepup", "1"));
                    }
                    h.push_str(&button("answer", card, &r, &extra));
                }
                let _ = write!(h, "<details class=\"uk-disclosure free\" data-key=\"free:{}\"><summary>{CHEVRON}Answer in your own words</summary>{}", esc(s(card, "id")), textarea("free", 3, "", ""));
                h.push_str(&button(
                    "answer",
                    card,
                    "Send",
                    &[("free", "1"), ("field", "free")],
                ));
                h.push_str("</details>");
            }
            "accept" => h.push_str(&accept_button(card)),
            "done" | "skip" => {
                if !reason {
                    reason = true;
                    h.push_str(&textarea(
                        "reason",
                        1,
                        " class=\"reason\"",
                        " placeholder=\"Reason (optional)\" aria-label=\"Reason\"",
                    ));
                }
                let label = if *a == "done" { "Done" } else { "Not doing" };
                h.push_str(&button(a, card, label, &[("field", "reason")]));
            }
            "note" => {
                let _ = write!(h, "<details class=\"uk-disclosure free\" data-key=\"note:{}\"><summary>{CHEVRON}Add a note</summary>{}", esc(s(card, "id")), textarea("note", 2, "", ""));
                h.push_str(&button("note", card, "Save note", &[("field", "note")]));
                h.push_str("</details>");
            }
            "apply" => h.push_str(&apply_button(card)),
            _ => {}
        }
    }
    if h.is_empty() {
        String::new()
    } else if s(card, "kind") == "merge" {
        format!("<details class=\"uk-disclosure more\"><summary>{CHEVRON}Other actions</summary><div class=\"actions\">{h}</div></details><p class=\"result\" role=\"status\"></p>")
    } else {
        format!("<div class=\"actions\">{h}</div><p class=\"result\" role=\"status\"></p>")
    }
}

/// A todo or decision's id in its subject (`todo:7`), for the `#7` badge.
fn record_id(card: &Value) -> Option<&str> {
    let (kind, id) = s(card, "subject").split_once(':')?;
    (matches!(kind, "todo" | "decision") && !id.is_empty()).then_some(id)
}

fn notes_html(card: &Value, now: i64) -> String {
    let mut h = String::new();
    for n in card
        .get("notes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let when = s(n, "when");
        let ago = clock::parse(when)
            .filter(|t| *t <= now)
            .map(|_| format!(" {}", status::rel(when, false)))
            .unwrap_or_default();
        let _ = write!(
            h,
            "<div class=\"note muted\">Note{}: {}</div>",
            ago,
            esc(s(n, "text"))
        );
    }
    h
}

pub(super) fn card_html(card: &Value, now: i64) -> String {
    card_with(card, now, "")
}

/// The card, with `standing` (how its PR stands) between its title and what it says.
pub(super) fn card_with(card: &Value, now: i64, standing: &str) -> String {
    let kind = s(card, "kind");
    let (title, names) = super::inbox::plain_title(card);
    let url = s(card, "url");
    // A click on a title never leaves the page; the link that does says where it goes.
    let out = if url.is_empty() {
        String::new()
    } else {
        let label = if url.contains("/pull/") {
            "Open PR on GitHub"
        } else if url.starts_with("https://github.com/") {
            "Open on GitHub"
        } else {
            "Open the link"
        };
        format!("<p class=\"links\">{}</p>", link(url, label))
    };
    let urgent = card.get("urgent") == Some(&Value::Bool(true));
    let record = record_id(card).is_some();
    let size = s(card, "size");
    let side = format!(
        "{}{}",
        if size.is_empty() {
            String::new()
        } else {
            status::tag(size)
        },
        record_id(card)
            .map(|id| format!("<span class=\"muted id\">#{}</span>", esc(id)))
            .unwrap_or_default()
    );
    let since = clock::parse(s(card, "since"));
    let mut meta: Vec<String> = Vec::new();
    let domain = s(card, "domain");
    meta.extend(names.iter().map(|n| esc(n)));
    if record {
        // A PR's name already carries its repo, usually the domain's own name.
        let named = names.iter().any(|n| n.starts_with(&format!("{domain}#")));
        if !domain.is_empty() && !named {
            meta.push(esc(domain));
        }
        let due = s(card, "due");
        if !due.is_empty() {
            meta.push(format!("Due {}", esc(due)));
        }
        if since.is_some() {
            meta.push(format!("waiting {}", status::rel(s(card, "since"), true)));
        }
    } else {
        meta.push(format!("since {}", when(card, "since")));
        if !domain.is_empty() {
            meta.push(esc(domain));
        }
    }
    format!(
        "<article class=\"card {kind}{urgent_class}\" data-id=\"{id}\" data-urgent=\"{urgent}\" data-since=\"{since}\" data-domain=\"{domain}\" data-mins=\"{mins}\" data-click=\"{click}\"><div class=\"title\">{tag}<span class=\"kind\">{cat}</span>{head}<span class=\"side\">{side}</span></div><div class=\"meta\">{meta}</div>{out}{standing}{cost}{notes}{body}{acts}{fold}</article>",
        kind = esc(kind),
        urgent_class = if urgent { " urgent" } else { "" },
        urgent = u8::from(urgent),
        id = esc(s(card, "id")),
        since = since.map(|t| t.to_string()).unwrap_or_default(),
        domain = esc(domain),
        mins = minutes(card),
        click = u8::from(one_click(card)),
        tag = if urgent {
            status::state_label("Urgent", "error", "failed")
        } else {
            String::new()
        },
        cat = esc(s(card, "category")),
        head = esc(&title),
        meta = meta.join(" · "),
        cost = super::approvals::cost_line(card),
        notes = notes_html(card, now),
        body = if kind == "merge" {
            let mut b = body_of(card);
            b.push_str(&super::merge_html::card(card));
            b
        } else {
            body_of(card)
        },
        acts = actions_of(card),
        fold = by_hand_html(card),
    )
}

/// "2 one click · 3 decisions · urgent first": what For you holds.
fn summary(cards: &[&Value]) -> String {
    let n = |f: &dyn Fn(&Value) -> bool| cards.iter().filter(|c| f(c)).count();
    let decisions = n(&|c| s(c, "kind") == "decision");
    let fyi = n(&informational);
    let clicks = n(&|c| s(c, "kind") != "decision" && one_click(c));
    let tasks = n(&|c| s(c, "kind") != "decision" && !informational(c) && !one_click(c));
    let mut parts: Vec<String> = Vec::new();
    if clicks > 0 {
        parts.push(format!("{clicks} one click"));
    }
    if decisions > 0 {
        parts.push(format!(
            "{decisions} decision{}",
            if decisions > 1 { "s" } else { "" }
        ));
    }
    if tasks > 0 {
        parts.push(format!("{tasks} task{}", if tasks > 1 { "s" } else { "" }));
    }
    if fyi > 0 {
        parts.push(format!("{fyi} FYI"));
    }
    if cards
        .iter()
        .any(|c| c.get("urgent") == Some(&Value::Bool(true)))
    {
        parts.push("urgent first".into());
    }
    parts.join(" · ")
}

fn merged_html(m: &Value) -> String {
    let title = s(m, "title");
    let title = if title.is_empty() {
        s(m, "subject")
    } else {
        title
    };
    let u = s(m, "url");
    let t = if u.is_empty() {
        esc(title)
    } else {
        link(u, title)
    };
    let answer = s(m, "answer");
    let mut answer = if answer.is_empty() {
        String::new()
    } else {
        format!(" — {}", esc(answer))
    };
    if let Some(o) = super::merge_html::overridden(m) {
        let _ = write!(answer, " — {}", esc(&o));
    }
    format!(
        "<li><span class=\"kind\">{}</span>{t}{answer} <span class=\"muted\">{}</span></li>",
        esc(s(m, "kind")),
        when(m, "at")
    )
}

/// The daily digest of protected PRs agents merged, absent when there were none.
fn agent_merged_html(doc: &Value) -> String {
    let rows: Vec<&Value> = doc
        .get("agent_merged")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    let mut h = format!(
        "<section><details class=\"fold\" data-key=\"sec:agent-merged\"><summary><h2>Merged by agents <span class=\"count\">{}</span></h2></summary><p class=\"muted\">since {}: protected workflow and agent-rules PRs, each green and independently reviewed at its head</p><ul class=\"list\">",
        rows.len(),
        when(doc, "merged_since")
    );
    for m in rows {
        let name = s(m, "subject").trim_start_matches("pr:").to_string();
        let title = s(m, "title");
        let label = if title.is_empty() {
            name.clone()
        } else {
            format!("{name} {title}")
        };
        let u = s(m, "url");
        let t = if u.is_empty() {
            esc(&label)
        } else {
            link(u, &label)
        };
        let _ = write!(
            h,
            "<li><span class=\"kind\">{}</span>{t} — reviewed by {} at <code>{}</code> <span class=\"muted\">{}</span></li>",
            esc(s(m, "files_class")),
            esc(s(m, "reviewer")),
            esc(s(m, "head")),
            when(m, "at")
        );
    }
    h.push_str("</ul></details></section>");
    h
}

fn item_html(i: &Value) -> String {
    let title = s(i, "title");
    let title = if title.is_empty() {
        s(i, "subject")
    } else {
        title
    };
    let u = s(i, "url");
    let t = if u.is_empty() {
        esc(title)
    } else {
        link(u, title)
    };
    let gate = i
        .get("gate")
        .and_then(|g| g.get("status"))
        .and_then(Value::as_str)
        .map(|g| {
            let (tone, glyph) = match g {
                "green" => ("done", "ready"),
                "unreadable" | "missing" => ("needs", "unverified"),
                _ => ("muted", "idle"),
            };
            format!(" {}", status::state_label(g, tone, glyph))
        })
        .unwrap_or_default();
    format!("<li><span class=\"kind\">{}</span>{t}{gate} <span class=\"muted\">last progress {}</span></li>", esc(s(i, "kind")), when(i, "last_progress"))
}

/// The whole page for one build of the cards document, without the status document's sections.
#[cfg(test)]
pub(super) fn page(scope: &str, doc: &Value, version: &str) -> String {
    page_in(scope, doc, &Value::Null, None, version)
}

/// The whole page: the cards document, then the status document's context sections.
pub(super) fn page_in(
    scope: &str,
    doc: &Value,
    status: &Value,
    headline: Option<&str>,
    version: &str,
) -> String {
    let zone = Zone::named(status.get("timezone").and_then(Value::as_str));
    status::with_clock(zone, crate::records::clock::now_secs(), || {
        page_at(scope, doc, status, headline, version)
    })
}

fn page_at(
    scope: &str,
    doc: &Value,
    status: &Value,
    headline: Option<&str>,
    version: &str,
) -> String {
    let scope = status
        .get("scope")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .unwrap_or(scope);
    let cards: Vec<&Value> = doc
        .get("cards")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let now = clock::parse(s(doc, "at")).unwrap_or(0);
    let merged: Vec<&Value> = doc
        .get("merged")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let domains: Vec<&Value> = doc
        .get("domain_items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let needs = super::inbox::needs_count(&cards);
    let mut h = String::new();
    let _ = write!(
        h,
        "<!doctype html><html lang=\"en\" data-theme=\"auto\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{}</title><link rel=\"stylesheet\" href=\"/ui-kit.css\"><link rel=\"stylesheet\" href=\"/page.css\"><script src=\"/page.js\" defer></script><script type=\"module\" src=\"/ui-kit.js\"></script></head><body class=\"uk-app\" data-version=\"{}\" data-page=\"{PAGE}\" data-ui-kit=\"{}\"><uk-toast-region id=\"notices\" position=\"bottom-end\"></uk-toast-region><div class=\"page-note\"><span id=\"live\" class=\"stale\" hidden>Not connected. Trying again…</span><span id=\"stale\" class=\"stale\" hidden>Updated. Reload when ready. <button type=\"button\" class=\"uk-btn uk-btn--sm\" id=\"reload\">Reload</button></span></div><main>",
        super::attention::title(scope, needs),
        esc(version),
        super::kit::tag()
    );
    let headline = if let Some(h) = headline {
        h.to_string()
    } else {
        match needs {
            0 => "Nothing needs you.".to_string(),
            1 => "1 needs you.".to_string(),
            n => format!("{n} need you."),
        }
    };
    let gh = doc
        .get("github")
        .map(|g| s(g, "status"))
        .unwrap_or_default();
    let gh_note = match gh {
        "unavailable" => format!(
            "<span class=\"error\">GitHub unavailable: {}</span>",
            esc(s(&doc["github"], "reason"))
        ),
        "off" => match s(&doc["github"], "paused") {
            "" => "<span class=\"stale\">GitHub not read</span>".to_string(),
            why => format!("<span class=\"stale\">GitHub off: {}</span>", esc(why)),
        },
        _ => String::new(),
    };
    let _ = write!(
        h,
        "<header><div class=\"scope\">{}</div><h1 class=\"headline\" title=\"{head}\">{head}</h1><div class=\"meta\">{}{}{}</div><div id=\"auth\" class=\"auth\"></div></header>{}",
        esc(scope),
        super::attention::badge(needs),
        status::updated(
            status
                .get("updated")
                .and_then(Value::as_str)
                .unwrap_or_else(|| s(doc, "at"))
        ),
        gh_note,
        super::inbox::views(&cards),
        head = esc(&headline),
    );
    if let Some(errs) = doc
        .get("config_errors")
        .and_then(Value::as_array)
        .filter(|e| !e.is_empty())
    {
        h.push_str("<section class=\"config-errors\"><h2>Config errors</h2><ul>");
        for e in errs {
            let _ = write!(h, "<li>{}</li>", esc(&py_str(Some(e))));
        }
        h.push_str("</ul></section>");
    }
    // Above the list in the PRs tab: the bars that merge or approve several at once.
    h.push_str("<div class=\"view\" id=\"view-prs\" data-in=\"prs\">");
    h.push_str(&super::merge_html::merge_all(doc));
    h.push_str(&super::merge_html::approve_all(doc));
    h.push_str("</div>");
    let _ = write!(
        h,
        "<div class=\"view\" id=\"view-needs\" data-in=\"needs decisions prs todo\"><section><h2>For you <span class=\"count\">{}</span></h2>",
        cards.len()
    );
    if cards.is_empty() {
        h.push_str("<p class=\"empty\">No exceptions. Domains are finishing their own work.</p>");
    }
    if !cards.is_empty() {
        let _ = write!(
            h,
            "<div class=\"for-you-bar\"><span class=\"muted\">{}</span><button type=\"button\" class=\"uk-btn uk-btn--quiet\" id=\"show-cleared\" hidden>Show cleared</button><button type=\"button\" class=\"uk-btn uk-btn--quiet\" id=\"keys\">Keyboard shortcuts</button></div>",
            esc(&summary(&cards))
        );
    }
    if !cards.is_empty() {
        h.push_str(&super::inbox::inbox(&cards, now));
        h.push_str(&super::attention::palette(&cards));
    }
    h.push_str("<p class=\"empty\" id=\"view-empty\" hidden></p></section></div>");
    h.push_str("<div class=\"view\" id=\"view-more\" data-in=\"more\">");
    let _ = write!(
        h,
        "<section class=\"settings-bar\"><h2>Settings</h2><div id=\"account\" class=\"auth\"></div>{}<uk-segmented id=\"theme\" class=\"uk-segmented theme\" aria-label=\"Theme\"><label><input type=\"radio\" name=\"theme\" value=\"auto\" checked>Auto</label><label><input type=\"radio\" name=\"theme\" value=\"dark\">Dark</label><label><input type=\"radio\" name=\"theme\" value=\"light\">Light</label></uk-segmented>{}</section>",
        status::policy(status),
        super::merge_html::bypass_head(doc)
    );
    h.push_str(&super::attention::feed(status));
    let _ = write!(
        h,
        "<section><details class=\"uk-disclosure fold\" data-key=\"sec:merged\"><summary>{CHEVRON}<h2>Merged and decided <span class=\"count\">{}</span></h2></summary><p class=\"muted\">since {}</p><ul class=\"list\">",
        merged.len(),
        when(doc, "merged_since")
    );
    for m in &merged {
        h.push_str(&merged_html(m));
    }
    h.push_str("</ul></details></section>");
    h.push_str(&super::approvals::trail_html(doc));
    h.push_str(&agent_merged_html(doc));
    h.push_str(&status::before_domains(status));
    if !domains.is_empty() {
        let _ = write!(h, "<section><details class=\"uk-disclosure fold\" data-key=\"sec:domains\"><summary>{CHEVRON}<h2>With the domains</h2></summary>");
        for d in &domains {
            let name = d
                .get("domain")
                .and_then(Value::as_str)
                .unwrap_or("no domain");
            let items: Vec<&Value> = d
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .collect();
            let _ = write!(h, "<details class=\"uk-disclosure domain\" data-key=\"domain:{0}\"><summary>{CHEVRON}{0} <span class=\"count\">{1}</span></summary><ul class=\"list\">", esc(name), items.len());
            for i in items {
                h.push_str(&item_html(i));
            }
            h.push_str("</ul></details>");
        }
        h.push_str("</details></section>");
    }
    h.push_str(&status::after_domains(status));
    h.push_str("</div></main></body></html>");
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_fold_draws_the_kit_chevron_not_its_placeholder() {
        let doc = json!({"at": "2026-12-10T12:00:00+00:00", "github": {"status": "ok"},
            "cards": [], "merged": [],
            "domain_items": [{"domain": "web", "kind": "pr", "title": "t", "subject": "pr:o/r#1"}]});
        let h = page("s", &doc, "v1");
        assert!(h.contains("With the domains"), "{h}");
        assert!(!h.contains("{CHEVRON}"), "{h}");
        assert!(h.contains(&format!(
            "<summary>{}<h2>With the domains</h2>",
            status::CHEVRON
        )));
    }

    #[test]
    fn a_page_says_what_it_speaks_and_its_script_reads_it_before_the_kit_draws() {
        let doc = json!({"at": "2026-12-10T12:00:00+00:00", "github": {"status": "ok"},
            "cards": [], "merged": [], "domain_items": []});
        let h = page("s", &doc, "v1");
        assert!(
            h.contains(&format!(" data-version=\"v1\" data-page=\"{PAGE}\"")),
            "{h}"
        );
        assert!(
            h.find("src=\"/page.js\" defer").unwrap() < h.find("src=\"/ui-kit.js\"").unwrap(),
            "the page's script runs first: {h}"
        );
        let start = JS.find("podioPatch.start();").unwrap();
        assert!(start < JS.find("customElements.").unwrap());
    }

    #[test]
    fn the_page_reloads_only_at_the_persons_own_press() {
        assert_eq!(JS.matches("location.reload()").count(), 1);
        let calls: Vec<&str> = JS
            .lines()
            .filter(|l| l.contains("reload") && !l.contains("//") && !l.contains("/**"))
            .filter(|l| l.contains("reload()") || l.contains("= reload"))
            .map(str::trim)
            .collect();
        assert_eq!(
            calls,
            [
                "function reload() {",
                "location.reload();",
                "if (rb) rb.onclick = reload;"
            ]
        );
    }

    #[test]
    fn values_are_escaped_and_only_web_links_kept() {
        let doc = json!({"at": "2026-12-10T12:00:00+00:00", "github": {"status": "ok"},
            "cards": [{"id": "todo:1@x", "subject": "todo:1", "kind": "todo", "category": "accept",
                "title": "<script>alert(1)</script>", "since": "2026-12-10T00:00:00+00:00",
                "links": [{"label": "bad", "url": "javascript:alert(1)"}, {"label": "ok", "url": "https://example.com/?a=\"b"}],
                "actions": ["done", "skip", "note"]}],
            "merged": [], "domain_items": []});
        let h = page("s<", &doc, "v1");
        assert!(!h.contains("<script>alert"), "title is escaped");
        assert!(h.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!h.contains("javascript:"), "non-web links are dropped");
        assert!(h.contains("href=\"https://example.com/?a=&quot;b\""));
        assert!(h.contains("data-action=\"done\""));
        assert!(h.contains("<title>(1) s&lt; · podio</title>"));
    }

    #[test]
    fn an_accept_card_shows_all_it_writes_and_a_button_only_when_checked() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        let card = |check: Value| {
            json!({"id": "todo:1@d", "subject": "todo:1", "kind": "todo", "category": "accept",
                "title": "Accept RFC-5", "actions": ["accept", "done"],
                "accept": {"repo": "/w/r", "branch": "rfc-5", "record": "docs/rfc/RFC-5-x.md", "id": "RFC-5",
                    "set": [["Review", "<b>2027</b>"]], "also": [["docs/rfc/RFC-4-y.md", "Superseded-by", "RFC-5"]]},
                "accept_check": check})
        };
        let ok = card_html(&card(json!({"ok": true, "head": head, "repo": "o/r"})), 0);
        for shown in [
            "<code class=\"uk-code-inline\">o/r</code> <span class=\"muted\"><code class=\"uk-code-inline\">/w/r</code></span>",
            "<code class=\"uk-code-inline\">rfc-5</code> at <code class=\"uk-code-inline\" title=\"0123456789abcdef0123456789abcdef01234567\">0123456</code>",
            "<code class=\"uk-code-inline\">docs/rfc/RFC-5-x.md</code> (RFC-5)",
            "<code class=\"uk-code-inline\">Review: &lt;b&gt;2027&lt;/b&gt;</code>",
            "<code class=\"uk-code-inline\">docs/rfc/RFC-4-y.md</code>: <code class=\"uk-code-inline\">Superseded-by: RFC-5</code>",
            "data-action=\"accept\"",
            "data-head=\"0123456789abcdef0123456789abcdef01234567\"",
        ] {
            assert!(ok.contains(shown), "{shown}: {ok}");
        }
        let blocked = card_html(
            &card(json!({"ok": false, "head": null, "blocked": ["rfc-5 is <gone>"]})),
            0,
        );
        assert!(!blocked.contains("data-action=\"accept\""), "{blocked}");
        assert!(
            blocked.contains("Accept is blocked: rfc-5 is &lt;gone&gt;"),
            "{blocked}"
        );
        assert!(!card_html(&card(Value::Null), 0).contains("data-action=\"accept\""));
    }

    #[test]
    fn an_apply_card_shows_why_the_judge_escalated_it() {
        let card = |judge: Value| {
            json!({"id": "todo:2@d", "subject": "todo:2", "kind": "todo", "title": "Apply",
                "actions": ["apply"], "apply": {"repo": "/w/r", "branch": "b", "sha256": "ab",
                "files": [".github/workflows/ci.yml"], "patch": "", "judge": judge},
                "apply_check": {"ok": true, "head": "0123456789abcdef0123456789abcdef01234567"}})
        };
        let h = card_html(
            &card(
                json!({"kind": "escalate", "mode": "on", "command": "dak judge edit",
            "reasons": [".github/workflows/ci.yml: not a <version-only> update"]}),
            ),
            0,
        );
        assert!(h.contains("The judge escalated this to you"), "{h}");
        assert!(h.contains("not a &lt;version-only&gt; update"), "{h}");
        assert!(h.contains("data-action=\"apply\""), "{h}");
        let h = card_html(
            &card(json!({"kind": "allow", "mode": "shadow", "command": "j", "reasons": []})),
            0,
        );
        assert!(h.contains("would allow this (shadow"), "{h}");
        let h = card_html(
            &card(
                json!({"kind": "allow", "mode": "on", "command": "j", "reasons": [],
            "apply_error": "push failed"}),
            ),
            0,
        );
        assert!(
            h.contains("applying it failed") && h.contains("push failed"),
            "{h}"
        );
        assert!(!card_html(&card(Value::Null), 0).contains("class=\"judge\""));
    }

    #[test]
    fn approve_needs_a_github_login_like_accept_and_apply() {
        let gate = json!({"id": "pr:o/r#7@h", "subject": "pr:o/r#7", "kind": "gate", "title": "PR",
            "actions": ["approve"], "head": "0123456789abcdef0123456789abcdef01234567"});
        let h = card_html(&gate, 0);
        assert!(
            h.contains("data-action=\"approve\"") && h.contains("data-needs-gh=\"1\""),
            "{h}"
        );
    }

    #[test]
    fn accept_and_apply_cards_say_who_they_run_as_and_show_the_last_failed_try() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        let accept = json!({"id": "todo:1@d", "subject": "todo:1", "kind": "todo", "title": "Accept",
            "actions": ["accept"], "steps": ["git fetch", "git log", "Read it"],
            "accept": {"repo": "/w/r", "branch": "rfc-5", "record": "r.md", "id": "RFC-5"},
            "accept_check": {"ok": true, "head": head, "error": "push <rejected>"}});
        let h = card_html(&accept, 0);
        for shown in [
            "data-needs-gh=\"1\"",
            "<p class=\"as-you muted\" data-as=\"accept\"></p>",
            "<p class=\"error try\">Last try failed: <span class=\"pre\">push &lt;rejected&gt;</span></p>",
            &format!("<details class=\"uk-disclosure by-hand\"><summary>{CHEVRON}Or do it by hand</summary><div class=\"stepbox\"><button type=\"button\" class=\"uk-btn copy-all\" data-copy="),
        ] {
            assert!(h.contains(shown), "{shown}: {h}");
        }
        assert!(
            h.find("Accept at 0123456").unwrap() < h.find("by-hand").unwrap(),
            "the fold follows the button"
        );
        let apply = json!({"id": "todo:2@d", "subject": "todo:2", "kind": "todo", "title": "Apply",
            "actions": ["apply"], "apply": {"repo": "/w/r", "branch": "new-one", "sha256": "ab", "files": ["a.txt"],
                "patch": "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-x\n+y\n context\n"},
            "apply_check": {"ok": true, "head": head, "new_branch": true}});
        let h = card_html(&apply, 0);
        for shown in [
            "(a new branch from the default branch)",
            "<span class=\"file\">diff --git a/a.txt b/a.txt</span>",
            "<span class=\"del\">-x</span><span class=\"add\">+y</span><span class=\"ctx\"> context</span>",
            "data-as=\"apply\" data-branch=\"new-one\"",
        ] {
            assert!(h.contains(shown), "{shown}: {h}");
        }
        assert!(
            !h.contains("Last try failed") && !h.contains("by-hand"),
            "{h}"
        );
    }

    #[test]
    fn labels_sizes_and_waits_read_like_the_old_page() {
        assert_eq!(link_label("https://github.com/o/r/pull/9", ""), "PR #9");
        assert_eq!(
            link_label("https://github.com/o/r/issues/4", "Link"),
            "Issue #4"
        );
        assert_eq!(
            link_label("https://github.com/o/r/blob/main/a/b.md?plain=1", "URL"),
            "b.md"
        );
        assert_eq!(link_label("https://x.test/p", ""), "https://x.test/p");
        assert_eq!(link_label("https://github.com/o/r/pull/9", "Mine"), "Mine");
        let m = |c: Value| minutes(&c);
        assert_eq!(m(json!({"kind": "decision", "size": "2 h"})), 1);
        assert_eq!(m(json!({"kind": "todo", "actions": ["accept"]})), 0);
        assert_eq!(m(json!({"kind": "todo", "size": "One click"})), 0);
        assert_eq!(m(json!({"kind": "todo", "size": "1.5 h"})), 90);
        assert_eq!(m(json!({"kind": "todo", "size": "2 days"})), 2880);
        assert_eq!(m(json!({"kind": "todo", "size": "15 min"})), 15);
        assert_eq!(m(json!({"kind": "todo"})), 1_000_000);
    }

    #[test]
    fn the_summary_counts_one_clicks_decisions_and_tasks() {
        let cards = [
            json!({"kind": "gate", "actions": ["review", "approve"]}),
            json!({"kind": "todo", "actions": ["accept", "done"]}),
            json!({"kind": "decision", "actions": ["answer"], "urgent": true}),
            json!({"kind": "decision", "actions": ["answer"]}),
            json!({"kind": "todo", "actions": ["done"]}),
        ];
        let refs: Vec<&Value> = cards.iter().collect();
        assert_eq!(
            summary(&refs),
            "2 one click · 2 decisions · 1 task · urgent first"
        );
    }

    #[test]
    fn informational_cards_are_not_counted_as_needing_you() {
        let cards = [
            json!({"kind": "stale", "actions": []}),
            json!({"kind": "todo", "actions": ["done"]}),
        ];
        let refs: Vec<&Value> = cards.iter().collect();
        assert_eq!(summary(&refs), "1 task · 1 FYI");
        let doc = json!({"at": "2026-12-10T10:00:00Z", "cards": [cards[0].clone()]});
        let h = page("podio", &doc, "v");
        assert!(h.contains("Nothing needs you."), "{h}");
    }

    #[test]
    fn a_ready_merge_card_counts_as_one_click_and_sorts_first() {
        let ready = json!({"kind": "merge", "actions": ["merge", "done"],
            "merge": {"head": "abc"}, "merge_check": {"ok": true}});
        let waiting =
            json!({"kind": "merge", "actions": ["merge", "done"], "merge": {"head": "abc"}});
        assert_eq!(minutes(&ready), 0);
        assert!(!one_click(&waiting));
        let refs = [&ready, &waiting];
        assert_eq!(summary(&refs), "1 one click · 1 task");
    }

    #[test]
    fn accept_apply_and_approve_buttons_carry_go_and_others_do_not() {
        let card = json!({"id": "c1", "subject": "s1"});
        for action in ["accept", "apply", "approve"] {
            let h = button(action, &card, "Label", &[]);
            assert!(
                h.contains("class=\"uk-btn act uk-btn--go\""),
                "{action}: {h}"
            );
        }
        let done = button("done", &card, "Done", &[]);
        assert!(
            done.contains("class=\"uk-btn act uk-btn--primary\""),
            "{done}"
        );
        for action in ["skip", "gate"] {
            let h = button(action, &card, "Label", &[]);
            assert!(h.contains("class=\"uk-btn act\""), "{action}: {h}");
            assert!(!h.contains("data-confirm"), "{action}: {h}");
            assert!(!h.contains("uk-btn--go"), "{action}: {h}");
        }
    }
}
