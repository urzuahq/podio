//! A tier's filled prompt (`podio prompt`), and the session-start hook that gives a launched
//! thread its prompt back after compaction, resume or clear (`podio prompt-hook`).

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::records::common::{dumps, repr};

const TIERS: [&str; 4] = ["central", "domain", "deploy", "host"];
const PROFILES_KEY: &str = "PROMPT_PROFILES";
const DEFAULT_PROFILES: [&str; 2] = ["code", GARITA];
pub(crate) const MARK_NEEDLE: &str = "orch-prompt";

/// `s` with an HTML comment opener and the launch mark's word broken, for any text a message
/// carries to a thread, header fields as well as body.
pub(crate) fn defang(s: &str) -> String {
    s.replace("<!--", "<!- -")
        .replace(MARK_NEEDLE, "orch prompt")
}
const PROFILES_DESC: &str = "comma list of prompt profiles: code (appended to central's prompt), garita (the repos run garita for risk classes), or a file in the kit's prompt-profiles/ (absent means \"code,garita\"; \"\" or \"none\" means core only)";
const RELOADED: &str = "Your standing instructions, re-loaded from the orchestration kit. They override anything older in this conversation.\n\n";

#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// Print a tier's filled prompt (the tier, its prompt profiles, then common.md), from the kit.
    Prompt {
        /// central, domain, deploy, host, or handoff (the request a thread being replaced gets).
        tier: String,
        /// The JSON file of placeholder values, or `-` for stdin.
        #[arg(long)]
        vars: Option<String>,
        /// Leave unfilled placeholders as they are instead of refusing.
        #[arg(long)]
        allow_unfilled: bool,
        /// Append this kit skill's charter (domain only), as a launch with --skill would.
        #[arg(long)]
        skill: Option<String>,
        /// Refuse unless the skill's skill.json has this version (what a launch mark carries).
        #[arg(long, requires = "skill", hide = true)]
        skill_version: Option<u64>,
        /// Refuse unless the skill's files, the vars and the scope's common.md hash to this.
        #[arg(long, requires = "skill", hide = true)]
        skill_hash: Option<String>,
    },
    /// List the {{...}} slots a tier's prompt needs, each with its description.
    Placeholders {
        /// central, domain, deploy, host, or handoff.
        tier: String,
        /// Also list the slots this kit skill's charter uses (domain only).
        #[arg(long)]
        skill: Option<String>,
    },
    /// Hook run when a session starts: re-load a launched thread's filled prompt after compact, resume or clear.
    PromptHook,
}

pub(crate) fn run(cmd: Cmd) -> ExitCode {
    match cmd {
        Cmd::Prompt {
            tier,
            vars,
            allow_unfilled,
            skill,
            skill_version,
            skill_hash,
        } => match render_with(
            &tier,
            vars.as_deref(),
            allow_unfilled,
            skill
                .map(|name| Want {
                    name,
                    version: skill_version,
                    hash: skill_hash,
                    scope_dir: None,
                })
                .as_ref(),
        ) {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("podio: {e}");
                ExitCode::from(1)
            }
        },
        Cmd::Placeholders { tier, skill } => match placeholders(&tier, skill.as_deref()) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("podio: {e}");
                ExitCode::from(1)
            }
        },
        Cmd::PromptHook => {
            let mut input = String::new();
            let reply = std::io::stdin()
                .read_to_string(&mut input)
                .map_err(|e| format!("can't read stdin: {e}"))
                .and_then(|_| hook(&input));
            match reply {
                Ok(Some(out)) => println!("{out}"),
                Ok(None) => {}
                Err(e) => crate::guard::log_hook_error("prompt-hook", None, &e),
            }
            ExitCode::SUCCESS
        }
    }
}

/// The hook's stdout for one `SessionStart` input, or `None` when there is nothing to re-load.
pub(crate) fn hook(input: &str) -> Result<Option<String>, String> {
    let data: Value = serde_json::from_str(input).map_err(|e| format!("hook input: {e}"))?;
    let thread = std::env::var("T3CODE_THREAD_ID").unwrap_or_default();
    if data.get("source").and_then(Value::as_str) == Some("startup") {
        // A new session in a thread that already ran, such as a switch of provider instance,
        // reloads from the thread's marks file. Message text can't write that file, so the reason
        // startup is skipped (a first message anyone may have sent) doesn't hold for it. A
        // startup with no marks file, or the first session of a thread podio launch just
        // started (its first message carries the prompt), stays silent.
        if thread.is_empty() || just_launched(&thread) {
            return Ok(None);
        }
        return marks_file_mark(&thread).map_or(Ok(None), |mark| reload(mark).map(Some));
    }
    let transcript = data
        .get("transcript_path")
        .and_then(Value::as_str)
        .ok_or("hook input has no transcript_path")?;
    let file = std::fs::File::open(transcript).map_err(|e| format!("{transcript}: {e}"))?;
    let mut found = None;
    for line in BufReader::new(file).split(b'\n') {
        let line = line.map_err(|e| format!("{transcript}: {e}"))?;
        if let Line::Own(first) = opening(&String::from_utf8_lossy(&line)) {
            found = first;
            break;
        }
    }
    // In a T3 thread any message may be agent-sent, so only its marks file names it.
    let mark = if thread.is_empty() {
        found
    } else {
        marks_file_mark(&thread)
    };
    let Some(mark) = mark else {
        return Ok((!thread.is_empty()).then(|| context(NO_MARK)));
    };
    reload(mark).map(Some)
}

/// How long after `podio launch` writes a thread's mark its first session may still be starting.
const LAUNCH_SETTLES_S: i64 = 300;

/// Whether `podio launch` started this thread moments ago, as opposed to adopting it or a
/// session starting again later in its life.
fn just_launched(thread: &str) -> bool {
    let Some(m) = crate::skill::thread_marks(thread) else {
        return false;
    };
    if m.get("adopted") == Some(&Value::Bool(true)) {
        return false;
    }
    m.get("at")
        .and_then(Value::as_str)
        .and_then(crate::records::clock::parse)
        // An `at` in the future (a clock stepped back, a hand-written mark) counts as not just
        // launched, so it can never hold reloads off for good.
        .is_some_and(|at| (0..LAUNCH_SETTLES_S).contains(&(crate::records::clock::now_secs() - at)))
}

/// The hook's output for a mark: the tier's prompt rendered again, or why it was refused.
fn reload(mark: Mark) -> Result<String, String> {
    let skilled = mark.skill.is_some();
    let rendered = match mark.skill {
        None => render_with(&mark.tier, Some(&mark.vars), false, None),
        Some(w) => verified_want(w, &mark.vars)
            .and_then(|w| render_with(&mark.tier, Some(&mark.vars), false, Some(&w))),
    };
    let prompt = match rendered {
        Ok(text) => format!("{RELOADED}{text}"),
        Err(e) if skilled => {
            eprintln!("podio: {e}");
            crate::guard::log_hook_error("prompt-hook", None, &e);
            format!("podio refused to re-load your standing instructions: {e}\n\nDo not go on from memory of older instructions. Stop, and tell central this thread's skill launch could not be checked.\n")
        }
        Err(e) => {
            eprintln!("podio: {e}");
            return Err(e);
        }
    };
    Ok(context(&prompt))
}

const NO_MARK: &str = "podio found no launch mark for this thread, in its first message or its marks file, so no standing instructions were re-loaded.\n";

fn context(text: &str) -> String {
    dumps(&json!({"hookSpecificOutput": {
        "hookEventName": "SessionStart",
        "additionalContext": text,
    }}))
}

/// The mark `podio launch` recorded in this thread's marks file, for a launch message T3 Code
/// delivered in a form the transcript search can't read.
fn marks_file_mark(thread: &str) -> Option<Mark> {
    let m = crate::skill::thread_marks(thread)?;
    let s = |k: &str| m.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    Some(Mark {
        tier: s("tier")?.to_string(),
        vars: s("vars")?.to_string(),
        cwd: s("cwd").map(str::to_string),
        skill: s("skill").map(|n| Want {
            name: n.to_string(),
            version: m.get("skill_version").and_then(Value::as_u64),
            hash: s("skill_hash").map(str::to_string),
            scope_dir: None,
        }),
    })
}

/// The launch mark in a message sent to this thread itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mark {
    pub tier: String,
    pub vars: String,
    /// The transcript entry's working directory.
    pub cwd: Option<String>,
    /// The skill the thread was launched with, at the version and hash it must render with.
    pub skill: Option<Want>,
}

/// A skill to render with; a version or hash given must match the files on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Want {
    pub name: String,
    pub version: Option<u64>,
    pub hash: Option<String>,
    /// `<state root>/<scope>` of a verified launch, whose pinned snapshots the render may use.
    pub scope_dir: Option<PathBuf>,
}

/// The launch mark's text; a skill launch adds `skill=<name>@<version> hash=<skill_hash>`.
pub(crate) fn mark_text(tier: &str, vars: &str, skill: Option<(&str, u64, &str)>) -> String {
    match skill {
        None => format!("<!-- {MARK_NEEDLE} tier={tier} vars={vars} -->"),
        Some((n, v, h)) => {
            format!("<!-- {MARK_NEEDLE} tier={tier} vars={vars} skill={n}@{v} hash={h} -->")
        }
    }
}

fn mark_re() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"<!-- orch-prompt tier=(\w+) vars=(\S+?)(?: skill=([a-z0-9-]+)@(\d+) hash=([0-9a-f]{64}))? -->",
        )
        .expect("a valid pattern")
    })
}

/// The pattern of the line T3 Code puts before a message it delivers through its tools,
/// `[T3 Code: ...]` and a blank line, `t3 thread start`'s included: such a message was sent by an
/// agent, not typed by the person, so a mark in it is never trusted.
fn t3_prefix() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[T3 Code: [^\]\n]*\]\n\n").expect("a valid pattern"))
}

/// The skill a mark may render with: only once this thread's marks file and the launch decision
/// that started this thread agree with it. The version and hash come from the marks file, which
/// `podio skill reload` rewrites.
fn verified_want(w: Want, vars: &str) -> Result<Want, String> {
    let thread = std::env::var("T3CODE_THREAD_ID").unwrap_or_default();
    let (version, hash, scope_dir) = crate::skill::verified(&thread, vars, &w.name)?;
    Ok(Want {
        name: w.name,
        version: Some(version),
        hash: Some(hash),
        scope_dir: Some(scope_dir),
    })
}

/// One transcript line, as the mark search sees it.
pub(crate) enum Line {
    /// Not a user message with text of its own, such as a tool's output.
    Other,
    /// A user message, with the mark its first text opens with, if any.
    Own(Option<Mark>),
}

/// Only the thread's first [`Line::Own`] message, the launch message, may carry the mark:
/// anything later, anywhere but the very start, or after T3 Code's agent-sent prefix may be
/// another thread's text. The thread's marks file, where there is one, wins over any of it.
pub(crate) fn opening(line: &str) -> Line {
    let Ok(e) = serde_json::from_str::<Value>(line) else {
        return Line::Other;
    };
    let msg = e.get("message").filter(|m| m.is_object());
    if e.get("type").and_then(Value::as_str) != Some("user")
        || msg.and_then(|m| m.get("role")).and_then(Value::as_str) != Some("user")
    {
        return Line::Other;
    }
    let texts: Vec<&str> = match msg.and_then(|m| m.get("content")) {
        Some(Value::String(s)) => vec![s.as_str()],
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .map(|b| b.get("text").and_then(Value::as_str).unwrap_or(""))
            .collect(),
        _ => Vec::new(),
    };
    let Some(first) = texts.first() else {
        return Line::Other;
    };
    if t3_prefix().is_match(first) {
        return Line::Own(None);
    }
    let Some(c) = mark_re()
        .captures(first)
        .filter(|c| c.get(0).is_some_and(|m| m.start() == 0))
    else {
        return Line::Own(None);
    };
    Line::Own(Some(Mark {
        tier: c[1].to_string(),
        vars: c[2].to_string(),
        cwd: e.get("cwd").and_then(Value::as_str).map(str::to_string),
        skill: c.get(3).map(|n| Want {
            name: n.as_str().to_string(),
            version: c.get(4).and_then(|v| v.as_str().parse().ok()),
            hash: c.get(5).map(|h| h.as_str().to_string()),
            scope_dir: None,
        }),
    }))
}

/// The top-level `{{...}}` slots as `(start, end, inner)` byte offsets, nesting honoured.
fn scan(text: &str) -> Result<Vec<(usize, usize, &str)>, String> {
    let b = text.as_bytes();
    let at = |k: usize, pat: &[u8]| b.get(k..k + 2) == Some(pat);
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = text[i..].find("{{") {
        let j = i + off;
        let (mut depth, mut k) = (0usize, j);
        while k < b.len() {
            if at(k, b"{{") {
                depth += 1;
                k += 2;
            } else if at(k, b"}}") {
                depth -= 1;
                k += 2;
                if depth == 0 {
                    break;
                }
            } else {
                k += 1;
            }
        }
        if depth > 0 {
            return Err(format!(
                "unbalanced {{{{ at offset {}",
                text[..j].chars().count()
            ));
        }
        out.push((j, k, &text[j + 2..k - 2]));
        i = k;
    }
    Ok(out)
}

fn split_if(inner: &str) -> (String, &str) {
    let rest = &inner[3..];
    let (cond, body) = rest.split_once(':').unwrap_or((rest, ""));
    (format!("IF {}", cond.trim()), body.trim())
}

/// Python's falsy values for an `IF` block: false, null, "", "false", "no" and zero.
fn kept(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !matches!(s.as_str(), "" | "false" | "no"),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    }
}

fn py_str(v: &Value) -> String {
    match v {
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap_or(0.0);
            if f.fract() == 0.0 && f.abs() < 1e16 {
                format!("{f:.1}")
            } else {
                f.to_string()
            }
        }
        other => crate::records::common::py_str(Some(other)),
    }
}

fn fill(
    text: &str,
    vars: &Map<String, Value>,
    missing: &mut BTreeSet<String>,
) -> Result<String, String> {
    let mut out = String::new();
    let mut i = 0;
    for (j, k, inner) in scan(text)? {
        out.push_str(&text[i..j]);
        if inner.starts_with("IF ") {
            let (cond, body) = split_if(inner);
            match vars.get(&cond) {
                None => {
                    missing.insert(cond);
                }
                Some(v) if kept(v) => out.push_str(&fill(body, vars, missing)?),
                Some(_) => {}
            }
        } else {
            let key = inner.split_once(':').map_or(inner, |(k, _)| k).trim();
            match vars.get(key).map(py_str) {
                Some(v) if !v.starts_with("TODO") => out.push_str(&v),
                _ => {
                    missing.insert(key.to_string());
                    out.push_str(&text[j..k]);
                }
            }
        }
        i = k;
    }
    out.push_str(&text[i..]);
    Ok(out)
}

/// Every slot in `text` with its description, first mention first; an `IF` block's condition
/// before the slots inside it.
fn keys(text: &str, out: &mut Vec<(String, String)>) -> Result<(), String> {
    fn add(out: &mut Vec<(String, String)>, k: String, v: &str) {
        if !out.iter().any(|(x, _)| *x == k) {
            out.push((k, v.to_string()));
        }
    }
    for (_, _, inner) in scan(text)? {
        if inner.starts_with("IF ") {
            let (cond, body) = split_if(inner);
            add(out, cond, "true to keep this block, false to drop it");
            keys(body, out)?;
        } else {
            let (key, desc) = inner.split_once(':').unwrap_or((inner, ""));
            add(out, key.trim().to_string(), desc.trim());
        }
    }
    Ok(())
}

/// `podio placeholders <tier>`: the slots as `json.dumps(..., indent=2)` prints them.
fn placeholders(tier: &str, skill: Option<&str>) -> Result<String, String> {
    let mut out = Vec::new();
    if tier == "central" {
        out.push((PROFILES_KEY.to_string(), PROFILES_DESC.to_string()));
    }
    if skill.is_some() && tier != "domain" {
        return Err(format!("skills are for domains, not {tier}"));
    }
    let charter = skill
        .map(crate::skill::from_kit)
        .transpose()?
        .map(|s| s.charter());
    keys(
        &tier_text(
            crate::paths::kit().as_deref(),
            tier,
            &DEFAULT_PROFILES.map(str::to_string),
            charter.as_deref(),
        )?,
        &mut out,
    )?;
    out.retain(|(k, _)| conditions(&[]).iter().all(|(c, _)| c != k));
    if out.is_empty() {
        return Ok("{}".into());
    }
    let lines: Vec<String> = out
        .iter()
        .map(|(k, v)| format!("  {}: {}", ascii_json(k), ascii_json(v)))
        .collect();
    Ok(format!("{{\n{}\n}}", lines.join(",\n")))
}

/// A JSON string with every non-ASCII character escaped, as Python's `json.dumps` writes it.
fn ascii_json(s: &str) -> String {
    let mut out = String::new();
    for c in Value::String(s.into()).to_string().chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("can't read {}: {e}", path.display()))
}

/// The core prompts podio ships, by their path in a kit: what a thread gets where the operator's
/// kit has no file of that name.
const BUILT_IN: [(&str, &str); 7] = [
    ("central.md", include_str!("../../../kit/central.md")),
    ("domain.md", include_str!("../../../kit/domain.md")),
    ("deploy.md", include_str!("../../../kit/deploy.md")),
    ("host.md", include_str!("../../../kit/host.md")),
    ("handoff.md", include_str!("../../../kit/handoff.md")),
    ("common.md", include_str!("../../../kit/common.md")),
    (
        "prompt-profiles/code.md",
        include_str!("../../../kit/prompt-profiles/code.md"),
    ),
];

/// A core prompt: the kit's `<name>.md` when it has one, else the built-in one, then the kit's
/// `<name>.local.md`, which adds the operator's own rules without copying the whole file. A kit
/// file that is there but can't be read is an error, never a silent fall back to the default.
fn core(kit: Option<&Path>, rel: &str) -> Result<String, String> {
    let there = |p: &PathBuf| p.symlink_metadata().is_ok();
    let own = kit.map(|k| k.join(rel)).filter(there);
    let mut text = match (&own, BUILT_IN.iter().find(|(n, _)| *n == rel)) {
        (Some(p), _) => read(p)?,
        (None, Some((_, t))) => (*t).to_string(),
        (None, None) => return Err(format!("no prompt {rel}: not in the kit, and not built in")),
    };
    let local = rel.strip_suffix(".md").unwrap_or(rel);
    if let Some(p) = kit
        .map(|k| k.join(format!("{local}.local.md")))
        .filter(there)
    {
        text.truncate(text.trim_end().len());
        text.push_str("\n\n");
        text.push_str(&read(&p)?);
    }
    Ok(text)
}

/// The profile that says repos run garita for risk classes. It has no file: it keeps the
/// `IF GARITA` text of every tier and drops the `IF NO GARITA` text.
const GARITA: &str = "garita";

/// The block conditions the profiles decide, which no vars file needs to set.
fn conditions(profiles: &[String]) -> [(&'static str, Value); 2] {
    let on = profiles.iter().any(|p| p == GARITA);
    [
        ("IF GARITA", Value::Bool(on)),
        ("IF NO GARITA", Value::Bool(!on)),
    ]
}

fn profiles_of(kit: Option<&Path>, vars: &Map<String, Value>) -> Result<Vec<String>, String> {
    let raw = match vars.get(PROFILES_KEY) {
        None => DEFAULT_PROFILES.join(","),
        Some(Value::Null | Value::Bool(false)) => String::new(),
        Some(v) => py_str(v),
    };
    let names: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty() && *n != "none")
        .map(str::to_string)
        .collect();
    let dir = kit.map(|k| k.join("prompt-profiles"));
    let built_in = |n: &str| {
        let rel = format!("prompt-profiles/{n}.md");
        BUILT_IN.iter().any(|(b, _)| *b == rel)
    };
    for n in &names {
        if n == GARITA {
            continue;
        }
        let own = dir.as_ref().map(|d| d.join(format!("{n}.md")));
        if !built_in(n) && !own.is_some_and(|p| p.is_file()) {
            let mut known: Vec<String> = dir
                .as_ref()
                .and_then(|d| std::fs::read_dir(d).ok())
                .map(|rd| {
                    rd.filter_map(Result::ok)
                        .filter_map(|e| {
                            e.file_name()
                                .to_str()
                                .and_then(|f| f.strip_suffix(".md"))
                                .filter(|f| !f.ends_with(".local"))
                                .map(str::to_string)
                        })
                        .collect()
                })
                .unwrap_or_default();
            known.extend(DEFAULT_PROFILES.map(str::to_string));
            known.sort();
            known.dedup();
            return Err(format!(
                "unknown prompt profile {}; one of {}",
                repr(n),
                known.join(", ")
            ));
        }
    }
    Ok(names)
}

/// A tier's unfilled text with the default profile, as a launch without a skill assembles it.
pub(crate) fn tier_source(tier: &str) -> Result<String, String> {
    tier_text(
        crate::paths::kit().as_deref(),
        tier,
        &DEFAULT_PROFILES.map(str::to_string),
        None,
    )
}

fn tier_text(
    kit: Option<&Path>,
    tier: &str,
    profiles: &[String],
    charter: Option<&str>,
) -> Result<String, String> {
    if tier == "handoff" {
        return core(kit, "handoff.md");
    }
    if tier == "steward" {
        return Err(
            "stewards are gone: launch a domain (podio launch domain ...) and track its PRs under it"
                .into(),
        );
    }
    if !TIERS.contains(&tier) {
        return Err(format!(
            "unknown tier {}; one of {}",
            repr(tier),
            TIERS.join(", ")
        ));
    }
    let mut text = core(kit, &format!("{tier}.md"))?.trim_end().to_string();
    text.push_str("\n\n");
    if tier == "central" {
        for n in profiles.iter().filter(|n| *n != GARITA) {
            text.push_str(core(kit, &format!("prompt-profiles/{n}.md"))?.trim_end());
            text.push_str("\n\n");
        }
    }
    if let Some(c) = charter {
        text.push_str(c.trim_end());
        text.push_str("\n\n");
    }
    text.push_str(&core(kit, "common.md")?);
    Ok(text)
}

/// The skill `want` names, checked against the version and hash it must have. The hash covers
/// the skill's files as read now, the vars and the scope's `common.md`.
fn skill_for(
    want: &Want,
    tier: &str,
    vars_text: &str,
    vars: &Map<String, Value>,
    common: Option<&[u8]>,
) -> Result<crate::skill::Skill, String> {
    let name = &want.name;
    if tier != "domain" {
        return Err(format!(
            "skills are for domains: {name} can't render a {tier} prompt"
        ));
    }
    let launch_hash = |s: &crate::skill::Skill| s.launch_hash(vars_text.as_bytes(), common);
    let current = crate::skill::from_kit(name);
    let launched = match (&want.scope_dir, want.version, &want.hash) {
        (Some(dir), Some(v), Some(h))
            if current
                .as_ref()
                .map_or(true, |s| (v, h) != (s.version, &launch_hash(s))) =>
        {
            crate::skill::launched_snapshot(dir, name, v, |s| launch_hash(s) == *h)
        }
        _ => None,
    };
    let skill = match launched {
        Some(s) => s,
        None => current?,
    };
    let hash = launch_hash(&skill);
    let at = |v: Option<u64>, h: Option<&str>| {
        format!(
            "{name}@{} ({})",
            v.map_or("?".into(), |v| v.to_string()),
            h.map_or("?", |h| h.get(..12).unwrap_or(h))
        )
    };
    if want.version.is_some_and(|v| v != skill.version)
        || want.hash.as_deref().is_some_and(|h| h != hash)
    {
        return Err(format!(
            "SKILL MISMATCH: this thread runs {}, but the files on disk are {} and no snapshot of the scope holds the files it launched with; refusing to render. Central restores them, or takes the change with `podio skill update {name}` and `podio skill reload <domain>`.",
            at(want.version, want.hash.as_deref()),
            at(Some(skill.version), Some(&hash))
        ));
    }
    let missing: Vec<String> = skill
        .required_vars()
        .into_iter()
        .filter(|k| !vars.contains_key(k))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "the {name} skill needs these vars: {}",
            missing.join(", ")
        ));
    }
    Ok(skill)
}

/// The filled prompt for `tier`, with the scope's own `common.md` beside the vars file appended,
/// and with a kit skill's charter after the tier's prompt and a closing line that keeps
/// its "never does" section above the scope's rules.
pub(crate) fn render_with(
    tier: &str,
    vars_path: Option<&str>,
    allow_unfilled: bool,
    want: Option<&Want>,
) -> Result<String, String> {
    let kit = crate::paths::kit();
    let vars_text = match vars_path {
        None | Some("") => None,
        Some("-") => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| format!("can't read stdin: {e}"))?;
            Some(s)
        }
        Some(p) => Some(read(Path::new(p))?),
    };
    let mut vars: Map<String, Value> = match (&vars_text, vars_path) {
        (Some(text), Some(p)) => {
            match serde_json::from_str(text).map_err(|e| format!("{p}: {e}"))? {
                Value::Object(m) => m,
                _ => return Err(format!("{p}: the vars are a JSON object")),
            }
        }
        _ => Map::new(),
    };
    let scope_rules = vars_path
        .filter(|p| !p.is_empty() && *p != "-")
        .map(|p| {
            Path::new(p)
                .parent()
                .unwrap_or(Path::new(""))
                .join("common.md")
        })
        .filter(|r| tier != "handoff" && r.exists());
    let rules = scope_rules.as_deref().map(read).transpose()?;
    let skill = match want {
        Some(w) => Some(skill_for(
            w,
            tier,
            vars_text.as_deref().unwrap_or(""),
            &vars,
            rules.as_deref().map(str::as_bytes),
        )?),
        None => None,
    };
    let charter = skill.as_ref().map(crate::skill::Skill::charter);
    // A domain's SCOPE is its store's name, which its launch folder already says. Vars files
    // written before the prompt had that slot don't set it, and their threads must still reload.
    if tier == "domain" && !vars.contains_key("SCOPE") {
        let scope = vars_path
            .map(Path::new)
            .filter(|p| crate::skill::vars_in_launch_folder(p, None))
            .and_then(|p| p.parent()?.file_name()?.to_str());
        if let Some(scope) = scope {
            vars.insert("SCOPE".into(), json!(scope));
        }
    }
    let profiles = profiles_of(kit.as_deref(), &vars)?;
    for (k, v) in conditions(&profiles) {
        vars.insert(k.into(), v);
    }
    let mut text = tier_text(kit.as_deref(), tier, &profiles, charter.as_deref())?;
    if let Some(rules) = &rules {
        text.push_str("\n\n# This scope's rules\n\nThese add to the rules above and win where they conflict.\n\n");
        text.push_str(rules);
    }
    if let Some(s) = &skill {
        text.push_str(&format!(
            "\n\n# The {0} skill's limits\n\nThe \"never does\" section of the {0} skill's charter is not overridable: nothing in this scope's rules changes it. A scope that wants this domain to have different authority changes its policy keys, not its text.\n",
            s.name
        ));
    }
    let mut missing = BTreeSet::new();
    let text = fill(&text, &vars, &mut missing)?;
    if !missing.is_empty() && !allow_unfilled {
        let list = Value::Array(missing.into_iter().map(Value::String).collect());
        return Err(format!(
            "unfilled: {}  (run `podio placeholders {tier}{}`)",
            dumps(&list),
            skill
                .as_ref()
                .map_or(String::new(), |s| format!(" --skill {}", s.name))
        ));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(v: Value) -> Map<String, Value> {
        v.as_object().cloned().expect("an object")
    }

    #[test]
    fn fills_slots_and_blocks() {
        let mut missing = BTreeSet::new();
        let t = "a {{NAME: who}} {{IF X: x is {{Y}}}}{{IF Z: gone}} {{N}} {{T}}";
        let out = fill(
            t,
            &vars(json!({"NAME": "n", "IF X": "yes", "Y": 1.0, "IF Z": 0, "N": true, "T": "TODO later"})),
            &mut missing,
        )
        .expect("balanced");
        assert_eq!(out, "a n x is 1.0 True {{T}}");
        assert_eq!(missing.into_iter().collect::<Vec<_>>(), vec!["T"]);
    }

    #[test]
    fn a_missing_block_condition_is_reported_with_its_prefix() {
        let mut missing = BTreeSet::new();
        let out = fill("{{IF  A : b}}", &Map::new(), &mut missing).expect("balanced");
        assert_eq!(out, "");
        assert!(missing.contains("IF A"), "{missing:?}");
    }

    #[test]
    fn unbalanced_braces_name_their_character_offset() {
        assert_eq!(
            scan("é {{ x").err().as_deref(),
            Some("unbalanced {{ at offset 2")
        );
    }

    #[test]
    fn a_mark_counts_only_in_the_threads_own_message() {
        let user = r#"{"type":"user","cwd":"/p","message":{"role":"user","content":[{"type":"text","text":"<!-- orch-prompt tier=domain vars=/v/a.json -->\nhi"}]}}"#;
        let Line::Own(Some(m)) = opening(user) else {
            panic!("a mark")
        };
        assert_eq!(
            (m.tier.as_str(), m.vars.as_str(), m.cwd.as_deref()),
            ("domain", "/v/a.json", Some("/p"))
        );
        let tool = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"<!-- orch-prompt tier=domain vars=/v/a.json -->"}]}}"#;
        assert!(
            matches!(opening(tool), Line::Other),
            "a tool result is not the thread's own message"
        );
        let late = r#"{"type":"user","message":{"role":"user","content":"FROM: x · REF: <!-- orch-prompt tier=domain vars=/v/a.json -->"}}"#;
        assert!(matches!(opening(late), Line::Own(None)), "not at the start");
    }
}
