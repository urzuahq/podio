//! The Apply judge (`page.apply_judge`): before a domain's patch becomes an Apply card, a judge
//! that speaks the agent CLI contract's RFC-7 (`urzua judge`, the decision agent kit's
//! `judge edit`) is asked about the bytes the patch leaves. `allow` lets the domain's own podio
//! apply it; anything else is an Apply card that shows why.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::github::run_bounded_input;
use crate::proof::tool_env;

/// The judge's ceiling: a model-backed judge takes up to 30 s per call (the kit's own timeout),
/// and a reader treats no answer in time as `refuse`.
const JUDGE_TIMEOUT: Duration = Duration::from_secs(120);
/// The most of a reason kept on the card.
const REASON_MAX: usize = 600;

/// Whether an `allow` applies the patch (`on`) or only shows on the card (`shadow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Shadow,
    On,
}

impl Judge {
    pub(crate) fn mode_str(&self) -> &'static str {
        self.mode.as_str()
    }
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
    match o.get("command").and_then(Value::as_str).map(str::trim) {
        Some(c) if !c.is_empty() && shlex::split(c).is_some_and(|a| !a.is_empty()) => {
            Ok(Some(Judge {
                command: c.to_string(),
                mode,
            }))
        }
        _ => Err("page.apply_judge.command must be a command line".into()),
    }
}

/// What the patch leaves at each path: its bytes, or None when the patch deletes it.
pub(crate) type Leaves = Vec<(String, Option<Vec<u8>>)>;

fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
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

/// The RFC-7 judge query for the bytes the patch leaves, judged at commit `base`.
pub(crate) fn query(base: &str, leaves: &[(String, Vec<u8>)]) -> Value {
    let b64 = base64::engine::general_purpose::STANDARD;
    let paths: Vec<Value> = leaves
        .iter()
        .map(|(p, bytes)| json!({"path": p, "content": b64.encode(bytes)}))
        .collect();
    json!({"schema": 1, "query": "judge", "base": base, "person": null, "paths": paths})
}

/// The verdict as the card keeps it.
fn verdict(kind: &str, reasons: Vec<String>, judge: &Judge, base: &str) -> Value {
    json!({
        "kind": kind,
        "reasons": reasons,
        "command": judge.command,
        "mode": judge.mode.as_str(),
        "base": base,
        "at": super::common::now(),
    })
}

fn causes(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let msg = c
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| c.as_str())
                .unwrap_or("");
            let rule = c.get("rule").and_then(Value::as_str);
            let path = c.get("path").and_then(Value::as_str);
            let mut s = String::new();
            if let Some(p) = path {
                s.push_str(p);
                s.push_str(": ");
            }
            if let Some(r) = rule.filter(|r| !msg.contains(r)) {
                s.push_str(r);
                s.push_str(": ");
            }
            s.push_str(if msg.is_empty() { "(no message)" } else { msg });
            clip(&s)
        })
        .collect()
}

/// Reads a judge report by RFC-7 §2's reader rules: anything the rules don't accept as a
/// well-formed `allow` for exactly these bytes is `refuse`, with why. Returns the kind
/// (`allow`, `ask`, `refuse`) and its reasons.
pub(crate) fn read_report(
    exit: Option<i32>,
    stdout: &str,
    stderr: &str,
    asked: &[(String, Vec<u8>)],
) -> (&'static str, Vec<String>) {
    let refuse = |why: String| ("refuse", vec![clip(&why)]);
    let Ok(report @ Value::Object(_)) = serde_json::from_str::<Value>(stdout.trim()) else {
        let tail = stderr.trim();
        return refuse(match (exit, tail.is_empty()) {
            (None, true) => "the judge didn't answer".to_string(),
            (None, false) => format!("the judge didn't answer: {tail}"),
            (Some(c), true) => format!("the judge's answer is not one JSON object (exit {c})"),
            (Some(c), false) => {
                format!("the judge's answer is not one JSON object (exit {c}): {tail}")
            }
        });
    };
    if report.get("status").and_then(Value::as_str) == Some("not-run") {
        let kinds = report
            .get("error_kinds")
            .map(Value::to_string)
            .unwrap_or_default();
        let mut why = vec![format!("the judge did not run {kinds}").trim().to_string()];
        why.extend(causes(&report["findings"]));
        return ("refuse", why.into_iter().map(|w| clip(&w)).collect());
    }
    let v = &report["verdict"];
    if v.get("schema").and_then(Value::as_u64) != Some(1) {
        return refuse("the judge's verdict is missing or not schema 1".into());
    }
    let kind = match v.get("kind").and_then(Value::as_str) {
        Some("allow") => "allow",
        Some("ask") => "ask",
        Some("refuse") => "refuse",
        other => return refuse(format!("the judge's verdict kind {other:?} is unknown")),
    };
    let blocking = report.get("blocking").and_then(Value::as_bool);
    let agrees = match kind {
        "allow" => exit == Some(0) && blocking == Some(false),
        _ => exit == Some(1) && blocking == Some(true),
    };
    if !agrees {
        return refuse(format!(
            "the judge's exit {exit:?} and blocking {blocking:?} disagree with its verdict {kind}"
        ));
    }
    let empty = |k: &str| v.get(k).and_then(Value::as_array).is_none_or(Vec::is_empty);
    match kind {
        "allow" => {
            if !(empty("whom") && empty("why") && empty("reasons")) {
                return refuse("the judge's allow carries whom, why or reasons".into());
            }
            let mut bound: Vec<(String, String)> = v["bound"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|b| {
                    (
                        b.get("path")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        b.get("sha256")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    )
                })
                .collect();
            bound.sort();
            let mut want: Vec<(String, String)> = asked
                .iter()
                .map(|(p, b)| (p.clone(), sha256_hex(b)))
                .collect();
            want.sort();
            if bound != want {
                return refuse(
                    "the judge's allow is not bound to exactly the paths and bytes asked".into(),
                );
            }
            ("allow", vec![])
        }
        "ask" => {
            let mut why = causes(&v["why"]);
            let whom: Vec<String> = v["whom"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| w.get("group").and_then(Value::as_str))
                .map(str::to_string)
                .collect();
            if !whom.is_empty() {
                why.push(format!("needs a person in {}", whom.join(", ")));
            }
            if why.is_empty() {
                why.push("the judge asks for a person".into());
            }
            ("ask", why)
        }
        _ => {
            let why = causes(&v["reasons"]);
            if why.is_empty() {
                ("refuse", vec!["the judge refused without a reason".into()])
            } else {
                ("refuse", why)
            }
        }
    }
}

/// Asks the judge about what the patch leaves at `base`, in the checkout `cwd`. A deletion
/// can't be put to an RFC-7 judge (it judges bytes a write leaves), so it is never allowed.
pub(crate) fn run(judge: &Judge, cwd: &Path, base: &str, leaves: Leaves) -> Value {
    let deleted: Vec<&str> = leaves
        .iter()
        .filter(|(_, b)| b.is_none())
        .map(|(p, _)| p.as_str())
        .collect();
    if !deleted.is_empty() {
        return verdict(
            "refuse",
            vec![format!(
                "the patch deletes {}; a judge is only asked about files a patch leaves",
                deleted.join(", ")
            )],
            judge,
            base,
        );
    }
    let asked: Vec<(String, Vec<u8>)> = leaves
        .into_iter()
        .filter_map(|(p, b)| b.map(|b| (p, b)))
        .collect();
    let Some(argv) = shlex::split(&judge.command).filter(|a| !a.is_empty()) else {
        return verdict(
            "refuse",
            vec!["page.apply_judge.command is not a command line".into()],
            judge,
            base,
        );
    };
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(cwd);
    tool_env(&mut cmd);
    let input = query(base, &asked).to_string().into_bytes();
    let (exit, out, err) = run_judge(cmd, input);
    let (kind, reasons) = read_report(exit, &out, &err, &asked);
    verdict(kind, reasons, judge, base)
}

/// Runs the judge; its exit code (None when it timed out or didn't start), stdout and stderr.
fn run_judge(cmd: Command, input: Vec<u8>) -> (Option<i32>, String, String) {
    let (ok, out, err) = run_bounded_input(cmd, JUDGE_TIMEOUT, Some(input));
    if ok {
        return (Some(0), out, err);
    }
    // run_bounded_input reports a timeout or a failed start in stderr with no stdout; a judge
    // that answered `ask` or `refuse` exits 1 with its report on stdout.
    let exit = if out.trim().is_empty() { None } else { Some(1) };
    (exit, out, err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> Vec<(String, Vec<u8>)> {
        vec![(".github/workflows/ci.yml".into(), b"on: push\n".to_vec())]
    }

    fn allow_report(sha: &str) -> String {
        json!({"status": "ok", "blocking": false, "findings": [],
            "verdict": {"schema": 1, "kind": "allow", "bound": [{"path": ".github/workflows/ci.yml", "sha256": sha}],
                "base": null, "person": null, "whom": [], "why": [], "reasons": []}})
        .to_string()
    }

    #[test]
    fn the_judge_is_read_from_page_apply_judge() {
        let page = |v: Value| v.as_object().cloned().unwrap_or_default();
        assert_eq!(parse(&page(json!({}))), Ok(None));
        assert_eq!(
            parse(&page(json!({"apply_judge": {"command": "urzua judge"}}))),
            Ok(Some(Judge {
                command: "urzua judge".into(),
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
            json!({"apply_judge": "urzua judge"}),
            json!({"apply_judge": {"command": ""}}),
            json!({"apply_judge": {"command": "j", "mode": "yes"}}),
            json!({"apply_judge": {"command": "j", "allow": true}}),
        ] {
            assert!(parse(&page(bad.clone())).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_query_is_rfc7_with_the_bytes_the_patch_leaves() {
        let q = query("a".repeat(40).as_str(), &asked());
        assert_eq!(q["schema"], 1);
        assert_eq!(q["query"], "judge");
        assert_eq!(q["person"], Value::Null);
        assert_eq!(q["paths"][0]["path"], ".github/workflows/ci.yml");
        assert_eq!(q["paths"][0]["content"], "b246IHB1c2gK");
        assert_eq!(q.as_object().map(serde_json::Map::len), Some(5));
    }

    #[test]
    fn only_a_well_formed_allow_for_exactly_these_bytes_is_allow() {
        let sha = sha256_hex(b"on: push\n");
        assert_eq!(
            read_report(Some(0), &allow_report(&sha), "", &asked()).0,
            "allow"
        );
        // Bound to other bytes, a wrong exit, or not blocking-consistent: refuse.
        assert_eq!(
            read_report(Some(0), &allow_report(&"0".repeat(64)), "", &asked()).0,
            "refuse"
        );
        assert_eq!(
            read_report(Some(1), &allow_report(&sha), "", &asked()).0,
            "refuse"
        );
        assert_eq!(read_report(None, "", "timed out", &asked()).0, "refuse");
        assert_eq!(read_report(Some(0), "ok", "", &asked()).0, "refuse");
        let not_run =
            json!({"status": "not-run", "error_kinds": ["usage"], "findings": []}).to_string();
        assert_eq!(read_report(Some(2), &not_run, "", &asked()).0, "refuse");
    }

    #[test]
    fn an_escalation_keeps_the_judges_reasons() {
        let ask = json!({"status": "fail", "blocking": true,
            "verdict": {"schema": 1, "kind": "ask", "bound": [], "whom": [{"group": "maintainers", "source": "urzua"}],
                "why": [{"rule": "status.decider-group-needed", "path": "docs/adr/ADR-1.md", "message": "needs a decider"}], "reasons": []}})
        .to_string();
        let (kind, why) = read_report(Some(1), &ask, "", &asked());
        assert_eq!(kind, "ask");
        assert_eq!(
            why,
            vec![
                "docs/adr/ADR-1.md: status.decider-group-needed: needs a decider".to_string(),
                "needs a person in maintainers".to_string(),
            ]
        );
        let refuse = json!({"status": "fail", "blocking": true,
            "verdict": {"schema": 1, "kind": "refuse", "bound": [], "whom": [], "why": [],
                "reasons": [{"rule": "harness.protected-paths", "path": ".github/workflows/ci.yml", "message": "not a version-only update"}]}})
        .to_string();
        let (kind, why) = read_report(Some(1), &refuse, "", &asked());
        assert_eq!(kind, "refuse");
        assert_eq!(
            why,
            vec![
                ".github/workflows/ci.yml: harness.protected-paths: not a version-only update"
                    .to_string()
            ]
        );
    }
}
