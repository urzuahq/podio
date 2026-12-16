//! The Apply judge (`page.apply_judge`), urzuahq decision 4282 and central's answers in reply to
//! 4311. Before a domain's patch becomes an Apply card, a judge that reads urzua's
//! `urzua.judge/1` schema (the decision agent kit's `dak judge edit`) is asked about each path the
//! patch touches, once per path. Only when every path is `allow` may the domain's own podio apply
//! it; anything else is an Apply card that shows why.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

use super::github::{gh_read, run_bounded_input};
use crate::proof::tool_env;

/// One path's ceiling. urzua's harness gives the judge 10 s; podio allows more, since a slow
/// answer here only delays a card.
const JUDGE_TIMEOUT: Duration = Duration::from_secs(30);
/// The most of a reason kept on the card.
const REASON_MAX: usize = 600;
/// The schema `dak judge edit` reads.
pub(crate) const SCHEMA: &str = "urzua.judge/1";

/// Whether an `allow` applies the patch (`on`) or only shows on the card (`shadow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Shadow,
    On,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::Shadow => "shadow",
            Mode::On => "on",
        }
    }
}

/// `page.apply_judge` from the repo's config on its default branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Judge {
    pub command: String,
    pub mode: Mode,
}

/// `page.apply_judge`: absent or null is no judge; else `{command, mode}`, `mode` `shadow`
/// (the default) or `on`. `off` turns a written judge off.
pub(crate) fn parse(page: &serde_json::Map<String, Value>) -> Result<Option<Judge>, String> {
    let v = match page.get("apply_judge") {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    let Some(o) = v.as_object() else {
        return Err("page.apply_judge must be a map with `command` and `mode`".into());
    };
    if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "command" | "mode")) {
        return Err(format!("page.apply_judge: unknown key `{k}`"));
    }
    let mode = match o.get("mode").map(|m| m.as_str()) {
        None | Some(Some("shadow")) => Mode::Shadow,
        Some(Some("on")) => Mode::On,
        Some(Some("off")) => return Ok(None),
        _ => return Err("page.apply_judge.mode must be shadow, on or off".into()),
    };
    let argv = o
        .get("command")
        .and_then(Value::as_str)
        .and_then(shlex::split)
        .filter(|a| !a.is_empty());
    if argv.as_ref().is_some_and(|a| a[0].contains('/')) {
        return Err(
            "page.apply_judge.command must name an installed command on PATH, not a path".into(),
        );
    }
    match o.get("command").and_then(Value::as_str).map(str::trim) {
        Some(c) if argv.is_some() => Ok(Some(Judge {
            command: c.to_string(),
            mode,
        })),
        _ => Err("page.apply_judge.command must be a command line".into()),
    }
}

/// One path of the patch: its bytes at the base and after the patch (None when absent), and the
/// patch's section for it.
pub(crate) struct Edit {
    pub path: String,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
    pub diff: String,
}

/// What the judge is told about the repo and urzua, the same for every path of one patch.
pub(crate) struct Context<'a> {
    pub root: &'a str,
    pub head: &'a str,
    pub remote: &'a str,
    pub urzua_version: Option<String>,
    pub released: Vec<String>,
}

fn clip(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= REASON_MAX {
        return s.to_string();
    }
    let mut out: String = s.chars().take(REASON_MAX).collect();
    out.push('…');
    out
}

/// The patch's section for `file`: from its `diff --git` line to the next one.
pub(crate) fn file_diff(patch: &str, file: &str) -> String {
    let (a, b) = (format!("a/{file}"), format!("b/{file}"));
    let mut out = String::new();
    let mut on = false;
    for ln in patch.split_inclusive('\n') {
        if let Some(paths) = ln.strip_prefix("diff --git ") {
            let mut it = paths.split_whitespace();
            on = matches!((it.next(), it.next(), it.next()), (Some(x), Some(y), None) if x == a || y == b);
        }
        if on {
            out.push_str(ln);
        }
    }
    out
}

fn text_of(b: Option<&Vec<u8>>) -> Option<Value> {
    match b {
        None => Some(Value::Null),
        Some(b) => String::from_utf8(b.clone()).ok().map(Value::String),
    }
}

/// The `urzua.judge/1` input for one path. `harness_update` says the installed urzua writes no
/// such file until `urzua harness update --dry-run` reports what it would write (MILE-392).
pub(crate) fn input(edit: &Edit, ctx: &Context<'_>) -> Result<Value, String> {
    let (Some(before), Some(after)) = (text_of(edit.before.as_ref()), text_of(edit.after.as_ref()))
    else {
        return Err(format!("{} is not UTF-8 text", edit.path));
    };
    let mut v = json!({
        "schema": SCHEMA,
        "path": edit.path,
        "tool": "Edit",
        "actor": "agent",
        "repo": {"root": ctx.root, "head": ctx.head, "remote": ctx.remote},
        "gate": null,
        "before": before,
        "after": after,
        "diff": edit.diff,
        "released_versions": ctx.released,
    });
    if let Some(ver) = &ctx.urzua_version {
        v["urzua_version"] = json!(ver);
        v["harness_update"] =
            json!({"version": ver, "writes_path": false, "content": null, "after_matches": false});
    }
    Ok(v)
}

/// Reads one answer: `allow` only for exit 0 and `{"verdict": "allow"}`; anything else escalates
/// with the judge's reason, or with what went wrong.
pub(crate) fn read_answer(ok: bool, stdout: &str, stderr: &str) -> Result<(), String> {
    let answer: Option<Value> = serde_json::from_str(stdout.trim())
        .ok()
        .filter(Value::is_object);
    let Some(a) = answer else {
        let tail = stderr.trim();
        return Err(if tail.is_empty() {
            "the judge gave no answer".into()
        } else {
            format!("the judge gave no answer: {tail}")
        });
    };
    let verdict = a.get("verdict").and_then(Value::as_str).unwrap_or("");
    let reason = a.get("reason").and_then(Value::as_str).unwrap_or("").trim();
    match (ok, verdict) {
        (true, "allow") => Ok(()),
        (false, "allow") => Err("the judge said allow but exited non-zero".into()),
        (_, v) if reason.is_empty() => Err(format!("the judge's verdict is {v:?}, with no reason")),
        (_, _) => Err(reason.to_string()),
    }
}

/// The verdict as the card keeps it: `allow`, or `escalate` with one reason per path.
fn verdict(reasons: Vec<String>, judge: &Judge, base: Option<&str>) -> Value {
    json!({
        "kind": if reasons.is_empty() { "allow" } else { "escalate" },
        "reasons": reasons,
        "command": judge.command,
        "mode": judge.mode.as_str(),
        "base": base,
        "at": super::common::now(),
    })
}

/// What an Apply card carries until the page has asked its judge.
pub(crate) fn pending(judge: &Judge) -> Value {
    json!({
        "kind": "pending",
        "reasons": [],
        "command": judge.command,
        "mode": judge.mode.as_str(),
        "base": null,
        "at": super::common::now(),
    })
}

/// The verdict for a patch podio could not put to the judge.
pub(crate) fn unjudged(judge: &Judge, base: Option<&str>, why: &str) -> Value {
    verdict(vec![clip(why)], judge, base)
}

/// The released urzua versions, newest first, from GitHub; empty when GitHub won't say, which
/// leaves the judge nothing to match a version update against, so it escalates.
pub(crate) fn released_urzua() -> Vec<String> {
    let (ok, so, _) = gh_read(&[
        "api",
        "repos/urzuahq/urzua/releases?per_page=50",
        "--jq",
        ".[] | select(.draft | not) | select(.prerelease | not) | .tag_name",
    ]);
    if !ok {
        return Vec::new();
    }
    so.lines()
        .map(|t| t.trim().trim_start_matches('v').to_string())
        .filter(|v| is_version(v))
        .collect()
}

/// The installed urzua's version, from `urzua --version`.
pub(crate) fn urzua_version() -> Option<String> {
    let mut cmd = Command::new("urzua");
    cmd.arg("--version");
    tool_env(&mut cmd);
    let (ok, so, _) = run_bounded_input(cmd, Duration::from_secs(10), None);
    let v = so
        .split_whitespace()
        .nth(1)?
        .trim_start_matches('v')
        .to_string();
    (ok && is_version(&v)).then_some(v)
}

fn is_version(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Asks the judge about each path; one path not allowed escalates the patch. The judge runs in an
/// empty directory, found on PATH, so nothing in the domain's checkout can stand in for it.
pub(crate) fn run(judge: &Judge, ctx: &Context<'_>, edits: &[Edit]) -> Value {
    let Some(argv) = shlex::split(&judge.command).filter(|a| !a.is_empty() && !a[0].contains('/'))
    else {
        return unjudged(
            judge,
            Some(ctx.head),
            "page.apply_judge.command is not a command line",
        );
    };
    let dir = match super::card::Scratch::new("podio-judge-") {
        Ok(d) => d,
        Err(e) => {
            return unjudged(
                judge,
                Some(ctx.head),
                &format!("can't make the judge's directory: {e}"),
            )
        }
    };
    let cwd: &Path = &dir.0;
    let mut reasons = Vec::new();
    for e in edits {
        let res = input(e, ctx).and_then(|q| {
            let mut cmd = Command::new(crate::web::isolated::program(&argv[0])?);
            cmd.args(&argv[1..]).current_dir(cwd);
            tool_env(&mut cmd);
            let (ok, out, err) =
                run_bounded_input(cmd, JUDGE_TIMEOUT, Some(q.to_string().into_bytes()));
            read_answer(ok, &out, &err)
        });
        if let Err(why) = res {
            let why = if why.starts_with(&e.path) {
                why
            } else {
                format!("{}: {why}", e.path)
            };
            reasons.push(clip(&why));
        }
    }
    verdict(reasons, judge, Some(ctx.head))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Context<'static> {
        Context {
            root: "/w/r",
            head: "0123456789012345678901234567890123456789",
            remote: "https://github.com/o/r",
            urzua_version: Some("0.4.30".into()),
            released: vec!["0.4.30".into(), "0.4.29".into()],
        }
    }

    #[test]
    fn the_judge_is_read_from_page_apply_judge() {
        let page = |v: Value| v.as_object().cloned().unwrap_or_default();
        assert_eq!(parse(&page(json!({}))), Ok(None));
        assert_eq!(
            parse(&page(json!({"apply_judge": {"command": "dak judge edit"}}))),
            Ok(Some(Judge {
                command: "dak judge edit".into(),
                mode: Mode::Shadow
            }))
        );
        assert_eq!(
            parse(&page(
                json!({"apply_judge": {"command": "j", "mode": "on"}})
            ))
            .map(|j| j.map(|j| j.mode)),
            Ok(Some(Mode::On))
        );
        assert_eq!(
            parse(&page(
                json!({"apply_judge": {"command": "j", "mode": "off"}})
            )),
            Ok(None)
        );
        for bad in [
            json!({"apply_judge": "dak judge edit"}),
            json!({"apply_judge": {"command": ""}}),
            json!({"apply_judge": {"command": "j", "mode": "yes"}}),
            json!({"apply_judge": {"command": "j", "allow": true}}),
            json!({"apply_judge": {"command": "./node_modules/.bin/dak judge edit"}}),
            json!({"apply_judge": {"command": "/opt/dak judge edit"}}),
        ] {
            assert!(parse(&page(bad.clone())).is_err(), "{bad}");
        }
    }

    #[test]
    fn each_path_is_one_urzua_judge_input() {
        let e = Edit {
            path: ".github/workflows/ci.yml".into(),
            before: Some(b"uses: urzuahq/urzua-action@v0.4.29\n".to_vec()),
            after: Some(b"uses: urzuahq/urzua-action@v0.4.30\n".to_vec()),
            diff: "diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml\n".into(),
        };
        let q = input(&e, &ctx()).unwrap_or_default();
        assert_eq!(q["schema"], "urzua.judge/1");
        assert_eq!(q["path"], ".github/workflows/ci.yml");
        assert_eq!(q["actor"], "agent");
        assert_eq!(q["before"], "uses: urzuahq/urzua-action@v0.4.29\n");
        assert_eq!(q["repo"]["head"], ctx().head);
        assert_eq!(q["released_versions"], json!(["0.4.30", "0.4.29"]));
        assert_eq!(q["urzua_version"], "0.4.30");
        assert_eq!(q["harness_update"]["writes_path"], false);
        let new = Edit {
            before: None,
            after: Some(b"x\n".to_vec()),
            ..e
        };
        assert_eq!(
            input(&new, &ctx()).unwrap_or_default()["before"],
            Value::Null
        );
        let binary = Edit {
            path: "a.bin".into(),
            before: None,
            after: Some(vec![0xff, 0xfe]),
            diff: String::new(),
        };
        assert!(input(&binary, &ctx()).is_err());
    }

    #[test]
    fn a_file_diff_is_its_own_section_of_the_patch() {
        let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-c\n+d\n";
        assert_eq!(
            file_diff(patch, "y"),
            "diff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-c\n+d\n"
        );
        assert!(file_diff(patch, "x").ends_with("+b\n"));
        assert_eq!(
            file_diff("diff --git a/x b/y\n+1\n", "y"),
            "diff --git a/x b/y\n+1\n"
        );
        assert_eq!(file_diff("diff --git a/xy b/xy\n+1\n", "y"), "");
    }

    #[test]
    fn only_an_allow_with_exit_zero_is_allow() {
        assert_eq!(
            read_answer(true, r#"{"verdict":"allow","reason":"ci-pin: ok"}"#, ""),
            Ok(())
        );
        assert_eq!(
            read_answer(
                true,
                r#"{"verdict":"escalate","reason":"needs-person: a changed command"}"#,
                ""
            ),
            Err("needs-person: a changed command".into())
        );
        assert!(read_answer(false, r#"{"verdict":"allow","reason":"x"}"#, "").is_err());
        assert!(read_answer(true, "allow", "").is_err());
        assert!(read_answer(false, "", "usage").is_err_and(|e| e.contains("usage")));
        assert!(read_answer(true, r#"{"verdict":"refuse"}"#, "").is_err());
    }

    #[test]
    fn released_versions_are_plain_semver() {
        assert!(is_version("0.4.30"));
        assert!(is_version("1.2.3-rc.1"));
        assert!(!is_version("0.4"));
        assert!(!is_version("latest"));
    }
}
