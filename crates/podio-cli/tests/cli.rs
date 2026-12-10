#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use podio_contracts::Receipt;
use serde_json::Value;
use sha2::{Digest, Sha256};

const REPO: &str = "acme/widget";

struct Checkout(PathBuf);

impl Checkout {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-cli-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        let c = Checkout(dir);
        c.git(&["init", "-q", "-b", "main"]);
        c.git(&["config", "user.email", "test@example.com"]);
        c.git(&["config", "user.name", "test"]);
        c.git(&["config", "commit.gpgsign", "false"]);
        c.git(&[
            "remote",
            "add",
            "origin",
            &format!("git@github.com:{REPO}.git"),
        ]);
        c.write("tracked.txt", "one\n");
        c.write(".gitignore", "*.log\n");
        c.write("sub/keep.txt", "kept\n");
        c.commit("first");
        c
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        fs::write(self.path(rel), text).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.head()
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    fn podio(&self, dir: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .current_dir(self.path(dir))
            .env_remove("PODIO_SCOPE")
            .args(args)
            .output()
            .unwrap()
    }

    /// Proves `command` from `dir`, returning the process output and the receipt text if one was written.
    fn prove(&self, dir: &str, extra: &[&str], command: &[&str]) -> (Output, Option<String>) {
        let out = self.path("receipt.json.tmp");
        let _ = fs::remove_file(&out);
        let mut args = vec!["prove", "--out", out.to_str().unwrap()];
        args.extend_from_slice(extra);
        args.push("--");
        args.extend_from_slice(command);
        let output = self.podio(dir, &args);
        let text = fs::read_to_string(&out).ok();
        let _ = fs::remove_file(&out);
        (output, text)
    }

    fn save(&self, name: &str, text: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "{}-{name}",
            self.0.file_name().unwrap().to_string_lossy()
        ));
        fs::write(&path, text).unwrap();
        path
    }

    fn verify(&self, receipt: &str, pr: &str) -> (i32, Value) {
        let path = self.save("verify.json", receipt);
        let out = Command::new(env!("CARGO_BIN_EXE_podio"))
            .args(["verify", path.to_str().unwrap(), "--pr", pr, "--checkout"])
            .arg(&self.0)
            .output()
            .unwrap();
        let _ = fs::remove_file(path);
        let report = serde_json::from_slice(&out.stdout).unwrap();
        (out.status.code().unwrap(), report)
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn issued(text: Option<String>) -> (String, Receipt) {
    let text = text.expect("a receipt was written");
    let receipt = Receipt::from_json(&text).unwrap();
    receipt.verify().unwrap();
    (text, receipt)
}

fn summary(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.lines().last().unwrap()).unwrap()
}

fn problems(report: &Value) -> String {
    report["problems"].to_string()
}

#[test]
fn proves_a_passing_command() {
    let c = Checkout::new();
    let (output, text) = c.prove(".", &[], &["sh", "-c", "echo out; echo err >&2"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "err\n");
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("out\n"));
    let (_, r) = issued(text);
    assert_eq!(r.repo, REPO);
    assert_eq!(r.commit.as_deref(), Some(c.head().as_str()));
    assert_eq!(r.tree, c.git(&["rev-parse", "HEAD^{tree}"]));
    assert_eq!(r.cwd, None);
    assert_eq!(r.exit_code, 0);
    assert_eq!(r.runner.tool, "podio");
    assert_eq!(
        r.output_sha256,
        format!("{:x}", Sha256::digest(b"out\nerr\n"))
    );
    assert!(r.started_at.ends_with('Z'));
    assert_eq!(
        summary(&output),
        serde_json::json!({"receipt": r.id, "exit_code": 0, "tree": r.tree})
    );
}

#[test]
fn proves_true_and_false() {
    let c = Checkout::new();
    let (output, text) = c.prove(".", &[], &["true"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(issued(text).1.command, ["true"]);
    let (output, text) = c.prove(".", &[], &["false"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(issued(text).1.exit_code, 1);
}

#[test]
fn records_a_signal_as_a_negative_code() {
    let c = Checkout::new();
    let (output, text) = c.prove(".", &[], &["sh", "-c", "kill -9 $$"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(issued(text).1.exit_code, -9);
}

#[test]
fn records_the_working_directory() {
    let c = Checkout::new();
    let (_, text) = c.prove("sub", &[], &["ls", "keep.txt"]);
    let (_, r) = issued(text);
    assert_eq!(r.cwd.as_deref(), Some("sub"));
    assert_eq!(r.exit_code, 0);
}

#[test]
fn refuses_when_the_command_changes_a_tracked_file() {
    let c = Checkout::new();
    let index = fs::read(c.path(".git/index")).unwrap();
    let (output, text) = c.prove(".", &[], &["sh", "-c", "echo two >> tracked.txt"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(text.is_none());
    assert!(String::from_utf8_lossy(&output.stderr).contains("tracked.txt"));
    assert_eq!(
        fs::read(c.path(".git/index")).unwrap(),
        index,
        "the real index is untouched"
    );
}

#[test]
fn refuses_when_the_command_adds_an_untracked_file() {
    let c = Checkout::new();
    let (output, _) = c.prove(".", &[], &["sh", "-c", "echo x > new.txt"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("new.txt"));
}

#[test]
fn allows_ignored_output() {
    let c = Checkout::new();
    let (output, text) = c.prove(".", &[], &["sh", "-c", "echo x > build.log"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(issued(text).1.tree, c.git(&["rev-parse", "HEAD^{tree}"]));
}

#[test]
fn includes_uncommitted_changes_in_the_tree() {
    let c = Checkout::new();
    c.write("tracked.txt", "dirty\n");
    let (_, text) = c.prove(".", &[], &["true"]);
    let (_, r) = issued(text);
    assert_ne!(r.tree, c.git(&["rev-parse", "HEAD^{tree}"]));
    assert_eq!(c.git(&["status", "--porcelain"]), "M tracked.txt");
}

#[test]
fn verifies_against_the_head() {
    let c = Checkout::new();
    let (_, text) = c.prove(".", &[], &["true"]);
    let (text, r) = issued(text);
    let (code, report) = c.verify(&text, &format!("{REPO}@{}", c.head()));
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["verified"], true);
    assert_eq!(report["receipt"], r.id.as_str());
}

#[test]
fn rejects_a_failed_command() {
    let c = Checkout::new();
    let (_, text) = c.prove(".", &[], &["false"]);
    let (code, report) = c.verify(&text.unwrap(), &format!("{REPO}@{}", c.head()));
    assert_eq!(code, 1);
    assert!(problems(&report).contains("exited 1"), "{report}");
}

#[test]
fn rejects_a_different_tree() {
    let c = Checkout::new();
    let (_, text) = c.prove(".", &[], &["true"]);
    c.write("tracked.txt", "changed\n");
    let head = c.commit("second");
    let (code, report) = c.verify(&text.unwrap(), &format!("{REPO}@{head}"));
    assert_eq!(code, 1);
    assert!(
        problems(&report).contains("they differ in tracked.txt"),
        "{report}"
    );

    c.write("tracked.txt", "uncommitted\n");
    let (_, text) = c.prove(".", &[], &["true"]);
    let (code, report) = c.verify(&text.unwrap(), &format!("{REPO}@{head}"));
    assert_eq!(code, 1);
    assert!(problems(&report).contains("tree"), "{report}");
}

#[test]
fn rejects_a_tampered_receipt() {
    let c = Checkout::new();
    let (_, text) = c.prove(".", &[], &["false"]);
    let mut doc: Value = serde_json::from_str(&text.unwrap()).unwrap();
    doc["exit_code"] = 0.into();
    let (code, report) = c.verify(&doc.to_string(), &format!("{REPO}@{}", c.head()));
    assert_eq!(code, 1);
    assert!(problems(&report).contains("contents hash to"), "{report}");
}

#[test]
fn rejects_another_repo_and_a_missing_head() {
    let c = Checkout::new();
    let (_, text) = c.prove(".", &[], &["true"]);
    let text = text.unwrap();
    let (code, report) = c.verify(&text, &format!("acme/other@{}", c.head()));
    assert_eq!(code, 1);
    assert!(problems(&report).contains("not acme/other"), "{report}");
    let (code, report) = c.verify(&text, &format!("{REPO}@{}", "0".repeat(40)));
    assert_eq!(code, 1);
    assert!(problems(&report).contains("fetch it first"), "{report}");
}

#[test]
fn rejects_an_invalid_document() {
    let c = Checkout::new();
    let (code, report) = c.verify("{\"receipt\": 1}", &format!("{REPO}@{}", c.head()));
    assert_eq!(code, 1);
    assert!(
        problems(&report).contains("not a valid receipt"),
        "{report}"
    );
}

#[test]
fn signs_with_a_key() {
    let c = Checkout::new();
    let seed = [7u8; 32];
    let key = c.save("key", "");
    fs::write(&key, seed).unwrap();
    let (output, text) = c.prove(".", &["--key", key.to_str().unwrap()], &["true"]);
    let _ = fs::remove_file(&key);
    assert_eq!(output.status.code(), Some(0));
    let (text, r) = issued(text);
    let public = ed25519_dalek::SigningKey::from_bytes(&seed).verifying_key();
    use base64::Engine;
    let expected = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(public.as_bytes());
    assert_eq!(
        r.signature.as_ref().unwrap().key,
        format!("ed25519:{expected}")
    );
    assert_eq!(c.verify(&text, &format!("{REPO}@{}", c.head())).0, 0);

    let mut doc: Value = serde_json::from_str(&text).unwrap();
    let sig = doc["signature"]["sig"].as_str().unwrap().to_string();
    let flipped = if sig.starts_with('A') { "B" } else { "A" };
    doc["signature"]["sig"] = format!("{flipped}{}", &sig[1..]).into();
    let (code, report) = c.verify(&doc.to_string(), &format!("{REPO}@{}", c.head()));
    assert_eq!(code, 1);
    assert!(problems(&report).contains("signature"), "{report}");
}

#[test]
fn rejects_a_bad_key_file() {
    let c = Checkout::new();
    let key = c.save("short-key", "too short");
    let (output, text) = c.prove(".", &["--key", key.to_str().unwrap()], &["true"]);
    let _ = fs::remove_file(&key);
    assert_eq!(output.status.code(), Some(2));
    assert!(text.is_none());
}

#[test]
fn refuses_outside_a_checkout() {
    let dir = std::env::temp_dir().join(format!("podio-cli-bare-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_podio"))
        .current_dir(&dir)
        .args(["prove", "--out", "r.json", "--", "true"])
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir())
        .env_remove("PODIO_SCOPE")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "podio: prove: run it inside a git checkout\n"
    );
}

#[test]
fn matches_the_reference_receipt_id() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not found, skipping");
        return;
    }
    let c = Checkout::new();
    let (_, text) = c.prove("sub", &[], &["sh", "-c", "printf 'caf\u{e9} \\u2028\\n'"]);
    let (text, r) = issued(text);
    let path = c.save("reference.json", &text);
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/receipts.py");
    let out = Command::new("python3")
        .arg(script)
        .arg("id")
        .arg(&path)
        .output()
        .unwrap();
    let _ = fs::remove_file(path);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), r.id);
}

struct TaskRun {
    code: i32,
    stdout: String,
    stderr: String,
}

fn podio_task(verb: &str, file: &str, stdin: Option<&str>) -> TaskRun {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_podio"))
        .args(["task", verb, file])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    if let Some(text) = stdin {
        pipe.write_all(text.as_bytes()).unwrap();
    }
    drop(pipe);
    let out = child.wait_with_output().unwrap();
    TaskRun {
        code: out.status.code().unwrap(),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

fn task_example(rel: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/task")
        .join(rel)
        .to_str()
        .unwrap()
        .to_string()
}

#[test]
fn task_check_prints_the_content_id() {
    for name in ["minimal", "full"] {
        let path = task_example(&format!("valid/{name}.json"));
        let run = podio_task("check", &path, None);
        assert_eq!(run.code, 0);
        assert_eq!(run.stderr, "");
        assert!(run.stdout.ends_with('\n') && run.stdout.matches('\n').count() == 1);
        let report: Value = serde_json::from_str(&run.stdout).unwrap();
        let task = podio_contracts::Task::from_json(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            report,
            serde_json::json!({"ok": true, "id": task.id().unwrap()})
        );
    }
}

#[test]
fn task_check_reports_errors_on_stdout_only() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/task/invalid");
    let mut count = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let run = podio_task("check", path.to_str().unwrap(), None);
        assert_eq!(run.code, 1, "{}", path.display());
        assert_eq!(run.stderr, "", "{}", path.display());
        let report: Value = serde_json::from_str(&run.stdout).unwrap();
        assert_eq!(report["ok"], false);
        assert!(!report["errors"][0].as_str().unwrap().is_empty());
        count += 1;
    }
    assert!(count > 0);
}

#[test]
fn task_check_names_the_field_and_reads_stdin() {
    let text = fs::read_to_string(task_example("invalid/empty-command.json")).unwrap();
    let run = podio_task("check", "-", Some(&text));
    assert_eq!(run.code, 1);
    assert_eq!(run.stderr, "");
    let report: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(
        report["errors"][0],
        "checks.0.command: must have 1 to 200 arguments"
    );

    let text = fs::read_to_string(task_example("valid/minimal.json")).unwrap();
    let run = podio_task("check", "-", Some(&text));
    assert_eq!(run.code, 0);
    let from_file = podio_task("check", &task_example("valid/minimal.json"), None);
    assert_eq!(run.stdout, from_file.stdout);
}

#[test]
fn task_check_reports_an_unreadable_file_on_stdout() {
    let run = podio_task("check", "/nonexistent/task.json", None);
    assert_eq!(run.code, 1);
    assert_eq!(run.stderr, "");
    let report: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(report["ok"], false);
    assert!(report["errors"][0]
        .as_str()
        .unwrap()
        .starts_with("can't read /nonexistent/task.json"));
}

#[test]
fn task_redact_drops_only_internal() {
    let path = task_example("valid/full.json");
    let run = podio_task("redact", &path, None);
    assert_eq!(run.code, 0);
    assert_eq!(run.stderr, "");
    let redacted: Value = serde_json::from_str(&run.stdout).unwrap();
    let mut original: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(original
        .as_object_mut()
        .unwrap()
        .remove("internal")
        .is_some());
    assert_eq!(redacted, original);
    assert!(!run.stdout.contains("internal"));

    let text = fs::read_to_string(&path).unwrap();
    let stdin = podio_task("redact", "-", Some(&text));
    assert_eq!(stdin.stdout, run.stdout);

    let minimal = task_example("valid/minimal.json");
    let run = podio_task("redact", &minimal, None);
    let redacted: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(
        redacted,
        serde_json::from_str::<Value>(&fs::read_to_string(&minimal).unwrap()).unwrap()
    );
}

#[test]
fn task_redact_refuses_an_invalid_task() {
    let run = podio_task("redact", &task_example("invalid/unknown-field.json"), None);
    assert_eq!(run.code, 1);
    assert_eq!(run.stderr, "");
    let report: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(report["ok"], false);
    assert!(report["errors"][0]
        .as_str()
        .unwrap()
        .starts_with("priority: unknown field"));
}
