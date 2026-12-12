#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_state::{Actor, Collection, Store};
use serde_json::{json, Value};

const THREAD: &str = "mcp:abc-1";

/// A throwaway HOME, state root and kit with the sample skill, and a fake `t3` on PATH.
struct Env(PathBuf);

impl Env {
    fn new() -> Env {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-skill-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let e = Env(dir);
        e.write("kit/domain.md", "# Domain {{DOMAIN}}\n");
        e.write("kit/common.md", "Common.\n");
        e.write("kit/prompt-profiles/code.md", "Code.\n");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/skills/sample");
        for f in ["skill.json", "charter.md", "vars.schema.json"] {
            e.write(
                &format!("kit/skills/sample/{f}"),
                &fs::read_to_string(fixture.join(f)).unwrap(),
            );
        }
        e.write("launch/t/rel.json", &json!({"DOMAIN": "rel"}).to_string());
        e.write("launch/t/common.md", "Scope rule.\n");
        e.write(
            "bin/t3",
            &format!(
                "#!/bin/sh\ncat > \"$HOME/t3.stdin\"\necho '{{\"threadId\": \"{THREAD}\"}}'\n"
            ),
        );
        fs::set_permissions(e.0.join("bin/t3"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir_all(e.0.join("home")).unwrap();
        e.ok(&["note", "start"]);
        e
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn vars(&self) -> String {
        self.0.join("launch/t/rel.json").display().to_string()
    }

    fn run_with(&self, args: &[&str], env: &[(&str, &str)], stdin: &str) -> Output {
        let path = format!(
            "{}:{}",
            self.0.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.0.join("home"))
            .env("PODIO_KIT", self.0.join("kit"))
            .env("PODIO_STATE_ROOT", self.0.join("state"))
            .env("PODIO_CONFIG_ROOT", self.0.join("config"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_VIA", "local")
            .env("PODIO_FALLBACK", "/bin/false")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[], "")
    }

    fn ok(&self, args: &[&str]) -> Value {
        let o = self.run(args);
        assert!(o.status.success(), "{args:?}: {}", err(&o));
        serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
    }

    fn refused(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert_eq!(
            o.status.code(),
            Some(1),
            "{args:?} should be refused: {}",
            out(&o)
        );
        err(&o)
    }

    fn launch(&self, extra: &[&str]) -> Output {
        let vars = self.vars();
        let mut args = vec![
            "launch",
            "domain",
            "--vars",
            &vars,
            "--project",
            "/p",
            "--skill",
            "sample",
        ];
        args.extend(extra);
        self.run(&args)
    }

    fn store(&self) -> Store {
        Store::open(self.0.join("state/t/state.db"), "t").unwrap()
    }

    /// What the page's answer writes, as the answerer `alice` with a step-up.
    fn answer_on_page(&self, id: &Value, reply: &str) {
        let mut s = self.store();
        s.edit(&Actor::User("alice".into()), |st| {
            let d = st
                .list_mut(Collection::Decisions)
                .iter_mut()
                .find(|d| d.get("id") == Some(id))
                .unwrap()
                .as_object_mut()
                .unwrap();
            d.insert("answer".into(), json!(reply));
            d.insert("answered_at".into(), json!(podio_state::now()));
            d.insert("via".into(), json!("page"));
            d.insert("by".into(), json!("alice"));
            d.insert("auth".into(), json!("passkey+stepup"));
            d.insert("stepup_passkey".into(), json!("cred-1"));
            Ok(())
        })
        .unwrap();
    }

    fn meta(&self) -> serde_json::Map<String, Value> {
        self.store().read().unwrap().meta
    }

    fn hook(&self, env: &[(&str, &str)]) -> String {
        let mark = fs::read_to_string(self.0.join("home/t3.stdin"))
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_string();
        let line = json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "text", "text": format!("{mark}\nGo.")}
        ]}});
        self.write("t.jsonl", &format!("{line}\n"));
        let input = json!({"source": "compact", "session_id": "s1",
                           "transcript_path": self.0.join("t.jsonl").display().to_string()});
        let o = self.run_with(&["prompt-hook"], env, &input.to_string());
        assert!(o.status.success(), "{}", err(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn json_of(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", out(o)))
}

/// Opens the launch decision, approves it on the page and launches with `--roster rel`.
fn approved_launch(e: &Env) -> Value {
    e.ok(&["config", "answerers=alice"]);
    let asked = e.launch(&["--roster", "rel"]);
    assert!(asked.status.success(), "{}", err(&asked));
    let id = json_of(&asked)["awaiting_page"]["decision"].clone();
    e.answer_on_page(&id, "approve");
    let o = e.launch(&["--roster", "rel", "--approved", &id.to_string()]);
    assert!(o.status.success(), "{}", err(&o));
    json_of(&o)
}

#[test]
fn prompt_puts_the_charter_after_the_tier_and_the_limits_line_last() {
    let e = Env::new();
    let vars = e.vars();
    let o = e.run(&["prompt", "domain", "--vars", &vars, "--skill", "sample"]);
    assert!(o.status.success(), "{}", err(&o));
    let t = out(&o);
    let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{s:?} not in {t}"));
    assert!(at("# Domain rel") < at("# Sample skill for rel"));
    assert!(at("# Sample skill for rel") < at("Common."));
    assert!(at("Common.") < at("Scope rule."));
    assert!(at("Scope rule.") < at("# The sample skill's limits"));
    assert!(
        t.trim_end()
            .ends_with("changes its policy keys, not its text."),
        "{t}"
    );
    let plain = out(&e.run(&["prompt", "domain", "--vars", &vars]));
    assert!(!plain.contains("Sample skill"), "{plain}");
}

#[test]
fn a_render_with_a_hash_that_does_not_match_the_files_is_refused() {
    let e = Env::new();
    let vars = e.vars();
    let zeros = "0".repeat(64);
    let o = e.run(&[
        "prompt",
        "domain",
        "--vars",
        &vars,
        "--skill",
        "sample",
        "--skill-hash",
        &zeros,
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("SKILL MISMATCH"), "{}", err(&o));
    let o = e.run(&[
        "prompt",
        "domain",
        "--vars",
        &vars,
        "--skill",
        "sample",
        "--skill-version",
        "2",
    ]);
    assert!(err(&o).contains("SKILL MISMATCH"), "{}", err(&o));
    e.write("launch/t/rel.json", "{}");
    let o = e.run(&[
        "prompt",
        "domain",
        "--vars",
        &vars,
        "--skill",
        "sample",
        "--allow-unfilled",
    ]);
    assert!(err(&o).contains("needs these vars: DOMAIN"), "{}", err(&o));
    let o = e.run(&["prompt", "central", "--vars", &vars, "--skill", "sample"]);
    assert!(err(&o).contains("skills are for domains"), "{}", err(&o));
}

#[test]
fn config_refuses_the_pin_and_sets_the_release_option() {
    let e = Env::new();
    let msg = e.refused(&["config", "set", "skills.release.pin", "x"]);
    assert!(
        msg.contains("moves only through podio skill update"),
        "{msg}"
    );
    let msg = e.refused(&["config", "skills.release.pin=x"]);
    assert!(
        msg.contains("moves only through podio skill update"),
        "{msg}"
    );
    let v = e.ok(&["config", "set", "skills.release.nudge_after", "12h"]);
    assert_eq!(v["value"], "12h");
    let v = e.ok(&["config", "get", "skills.sample.pin"]);
    assert_eq!(
        (v["type"].as_str(), v["value"].is_null()),
        (Some("pin"), true)
    );
}

#[test]
fn a_skill_launch_without_answerers_is_refused_and_starts_nothing() {
    let e = Env::new();
    let o = e.launch(&[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("set answerers first"), "{}", err(&o));
    assert!(!e.0.join("home/t3.stdin").exists());
    assert!(e.store().list(Collection::Decisions).unwrap().is_empty());
}

#[test]
fn a_skill_launch_waits_for_the_page_then_runs_once() {
    let e = Env::new();
    e.ok(&["config", "answerers=alice"]);
    let asked = e.launch(&["--roster", "rel"]);
    assert!(asked.status.success(), "{}", err(&asked));
    let v = json_of(&asked);
    let id = v["awaiting_page"]["decision"].clone();
    assert!(id.is_number(), "{v}");
    assert!(
        !e.0.join("home/t3.stdin").exists(),
        "no thread before the person approves"
    );
    let again = json_of(&e.launch(&["--roster", "rel"]));
    assert_eq!(
        again["awaiting_page"]["decision"], id,
        "the open decision is reused"
    );
    let d = e
        .store()
        .get(Collection::Decisions, &id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(d["policy"]["key"], "skills.sample.launch");
    assert_eq!(d["page"], true);
    let msg = e.refused(&["decision", "answer", &id.to_string(), "approve"]);
    assert!(msg.contains("only on the status page"), "{msg}");

    let ids = id.to_string();
    let o = e.launch(&["--roster", "rel", "--approved", &ids]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).contains("not approved on the page yet"),
        "{}",
        err(&o)
    );
    e.answer_on_page(&id, "approve");
    let o = e.launch(&["--roster", "other", "--approved", &ids]);
    assert!(
        err(&o).contains("approved a different launch"),
        "{}",
        err(&o)
    );

    let o = e.launch(&["--roster", "rel", "--approved", &ids]);
    assert!(o.status.success(), "{}", err(&o));
    let v = json_of(&o);
    assert_eq!(v["threadId"], THREAD);
    assert_eq!(v["roster"], "rel");
    let hash = v["skill"]["skill_hash"].as_str().unwrap().to_string();
    assert_eq!(hash.len(), 64);
    let sent = fs::read_to_string(e.0.join("home/t3.stdin")).unwrap();
    assert!(
        sent.starts_with("<!-- orch-prompt tier=domain vars="),
        "{sent}"
    );
    assert!(sent
        .lines()
        .next()
        .unwrap()
        .ends_with(&format!(" skill=sample@1 hash={hash} -->")));
    assert!(sent.contains("# Sample skill for rel"));
    let mark: Value =
        serde_json::from_str(&fs::read_to_string(e.0.join("state/marks/mcp_abc-1.json")).unwrap())
            .unwrap();
    assert_eq!(
        (mark["skill"].clone(), mark["skill_version"].clone()),
        (json!("sample"), json!(1))
    );
    assert_eq!(mark["skill_hash"], hash.as_str());
    let row = e.store().get(Collection::Threads, "rel").unwrap().unwrap();
    assert_eq!(
        (
            row["skill"].clone(),
            row["skill_version"].clone(),
            row["skill_hash"].clone()
        ),
        (json!("sample"), json!(1), json!(hash))
    );
    let pin = &e.meta()["skills"]["sample"]["pin"];
    assert_eq!(pin["version"], 1, "the first launch records the pin");
    let list = e.ok(&["thread", "list"]);
    assert_eq!(list[0]["skill_shown"], "sample@1");

    let o = e.launch(&["--roster", "rel", "--approved", &ids]);
    assert!(err(&o).contains("already launched"), "{}", err(&o));
}

#[test]
fn the_hook_re_renders_at_the_launch_hash_and_refuses_loudly_when_the_files_moved() {
    let e = Env::new();
    approved_launch(&e);
    let ctx = e.hook(&[]);
    assert!(ctx.contains("# Sample skill for rel"), "{ctx}");
    assert!(ctx.contains("# The sample skill's limits"), "{ctx}");
    e.write("kit/skills/sample/charter.md", "Edited in place.\n");
    let ctx = e.hook(&[]);
    assert!(ctx.contains("refused to re-load"), "{ctx}");
    assert!(ctx.contains("SKILL MISMATCH"), "{ctx}");
    assert!(!ctx.contains("Edited in place."), "{ctx}");
}

#[test]
fn skill_update_diffs_and_moves_the_pin_by_who_may_take_the_change() {
    let e = Env::new();
    approved_launch(&e);
    let v = e.ok(&["skill", "update", "sample"]);
    assert_eq!(v["current"], true, "{v}");

    let fixture = fs::read_to_string(e.0.join("kit/skills/sample/skill.json")).unwrap();
    let mut doc: Value = serde_json::from_str(&fixture).unwrap();
    doc["summary"] = json!("Other words.");
    e.write("kit/skills/sample/skill.json", &doc.to_string());
    let msg = e.refused(&["skill", "update", "sample"]);
    assert!(msg.contains("without a version bump"), "{msg}");
    doc["version"] = json!(2);
    e.write("kit/skills/sample/skill.json", &doc.to_string());
    let v = e.ok(&["skill", "update", "sample"]);
    assert_eq!(v["needs_person"], false, "{v}");
    assert!(
        v["diff"]["skill.json"].as_str().unwrap().contains('+'),
        "{v}"
    );
    assert_eq!(
        e.meta()["skills"]["sample"]["pin"]["version"],
        1,
        "no --accept, no move"
    );
    let v = e.ok(&["skill", "update", "sample", "--accept"]);
    assert_eq!(v["pinned"]["version"], 2, "{v}");
    assert_eq!(
        e.ok(&["thread", "list"])[0]["skill_shown"],
        "sample@1 stale"
    );

    let ctx = e.hook(&[]);
    assert!(
        ctx.contains("SKILL MISMATCH"),
        "the old mark no longer matches: {ctx}"
    );
    let v = e.ok(&["skill", "reload", "rel"]);
    assert_eq!(v["skill_version"], 2, "{v}");
    assert_eq!(e.ok(&["thread", "list"])[0]["skill_shown"], "sample@2");
    let ctx = e.hook(&[("T3CODE_THREAD_ID", THREAD)]);
    assert!(
        ctx.contains("# Sample skill for rel"),
        "the reload reaches the next render: {ctx}"
    );

    e.write(
        "kit/skills/sample/charter.md",
        "# Sample v3 for {{DOMAIN}}\n\n## Never does\n\nMerge.\n",
    );
    doc["version"] = json!(3);
    e.write("kit/skills/sample/skill.json", &doc.to_string());
    let v = e.ok(&["skill", "update", "sample"]);
    assert_eq!(v["needs_person"], true, "{v}");
    assert!(
        v["diff"]["charter.md"]
            .as_str()
            .unwrap()
            .contains("+# Sample v3"),
        "{v}"
    );
    let v = e.ok(&["skill", "update", "sample", "--accept"]);
    let id = v["awaiting_page"]["decision"].clone();
    assert!(id.is_number(), "{v}");
    assert_eq!(
        e.meta()["skills"]["sample"]["pin"]["version"],
        2,
        "waits for the person"
    );
    let d = e
        .store()
        .get(Collection::Decisions, &id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(d["policy"]["key"], "skills.sample.pin");
    assert_eq!(d["replies"], json!(["apply", "keep v2"]));
    e.answer_on_page(&id, "apply");
    e.ok(&["policy"]);
    assert_eq!(e.meta()["skills"]["sample"]["pin"]["version"], 3);
    let snap = e.0.join("state/t/skills/sample");
    assert_eq!(
        fs::read_dir(snap).unwrap().count(),
        3,
        "a snapshot per pinned version"
    );
}

#[test]
fn a_charter_change_without_answerers_leaves_the_pin_and_says_so() {
    let e = Env::new();
    let msg = e.refused(&["skill", "update", "sample", "--accept"]);
    assert!(msg.contains("the pin stays where it is"), "{msg}");
    assert!(e.meta().get("skills").is_none());
    let msg = e.refused(&["--as", "domain/rel", "skill", "update", "sample"]);
    assert!(msg.contains("central's"), "{msg}");
}

#[test]
fn doctor_checks_the_kit_skills_and_the_pins() {
    let e = Env::new();
    approved_launch(&e);
    let checks = |e: &Env| -> Vec<Value> {
        let o = e.run(&["doctor"]);
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let failed = v["failed"].as_array().unwrap().clone();
        failed
            .into_iter()
            .filter(|c| c["check"].as_str().unwrap().starts_with("skill "))
            .collect()
    };
    assert_eq!(checks(&e), Vec::<Value>::new());
    let mut doc: Value = serde_json::from_str(
        &fs::read_to_string(e.0.join("kit/skills/sample/skill.json")).unwrap(),
    )
    .unwrap();
    doc["commands"] = json!(["ready", "merge now"]);
    e.write("kit/skills/sample/skill.json", &doc.to_string());
    let failed: Vec<String> = checks(&e)
        .iter()
        .map(|c| c["check"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        failed,
        [
            "skill sample names only podio commands",
            "skill sample in t matches its pin v1"
        ]
    );
}
