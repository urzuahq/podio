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

use serde_json::{json, Value};

const ENGINE: &str = r#"#!/bin/sh
echo "engine $PODIO_SCOPE $PODIO_ACTOR $*"
echo "stdin bytes: $(wc -c)"
head -c 100000 /dev/zero | tr '\0' x
echo oops >&2
exit 7
"#;

struct Env(PathBuf);

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-record-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["home", "state"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let engine = dir.join("engine");
        fs::write(&engine, ENGINE).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
        Env(dir)
    }

    fn run(&self, args: &[&str], stdin: &str, record: bool) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
        c.args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.0.join("home"))
            .env("PODIO_STATE_ROOT", self.0.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_FALLBACK", self.0.join("engine"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if record {
            c.env("PODIO_RECORD", self.0.join("rec"));
        }
        let mut child = c.spawn().unwrap();
        let mut pipe = child.stdin.take().unwrap();
        let input = stdin.to_string();
        let writer = std::thread::spawn(move || {
            let _ = pipe.write_all(input.as_bytes());
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        out
    }

    fn log(&self, scope: &str) -> Vec<Value> {
        fs::read_to_string(self.0.join("rec").join(format!("{scope}.jsonl")))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn same(a: &Output, b: &Output) {
    assert_eq!(a.status.code(), b.status.code(), "exit codes differ");
    assert_eq!(a.stdout, b.stdout, "stdout differs");
    assert_eq!(a.stderr, b.stderr, "stderr differs");
}

#[test]
fn each_call_adds_a_line_and_behaviour_is_unchanged() {
    let e = Env::new();
    let first = e.run(&["todo", "add", "First"], "", true);
    assert!(first.status.success());
    // Reads and a usage error: the same with and without recording.
    for args in [
        &["todo", "list"][..],
        &["--as", "domain/web", "todo", "list"],
        &["todo", "add"],
    ] {
        same(&e.run(args, "", false), &e.run(args, "", true));
    }
    let log = e.log("t");
    assert_eq!(log.len(), 4);

    let write = &log[0];
    assert_eq!(write["v"], 1);
    assert_eq!(write["argv"], json!(["todo", "add", "First"]));
    assert_eq!(write["engine"], "rust");
    assert_eq!(write["scope"], "t");
    assert_eq!(write["actor"], Value::Null);
    assert_eq!(write["exit"], 0);
    assert!(write["ts"].as_str().unwrap().ends_with("+00:00"));
    assert_ne!(
        write["store_version_before"], write["store_version_after"],
        "a write moves the version"
    );
    assert_eq!(write["stdout"], "{\"id\": 1}\n");

    let read = &log[1];
    assert_eq!(read["store_version_before"], read["store_version_after"]);
    assert_eq!(read["store_version_before"], write["store_version_after"]);
    assert!(read["stdout"].as_str().unwrap().contains("First"));

    assert_eq!(log[2]["argv"], json!(["todo", "list"]));
    assert_eq!(log[2]["actor"], "domain/web");
    assert_ne!(log[3]["exit"], 0);
    assert!(!log[3]["stderr"].as_str().unwrap().is_empty());
}

#[test]
fn a_fallback_command_is_captured_and_bounded() {
    let e = Env::new();
    let args = ["--scope", "other", "--as", "central", "mystery", "go"];
    let plain = e.run(&args, "hello", false);
    let recorded = e.run(&args, "hello", true);
    same(&plain, &recorded);
    assert_eq!(recorded.status.code(), Some(7));
    assert_eq!(recorded.stdout.len(), plain.stdout.len());

    let log = e.log("other");
    assert_eq!(log.len(), 1);
    let l = &log[0];
    assert_eq!(l["engine"], "fallback");
    assert_eq!(l["argv"], json!(["mystery", "go"]));
    assert_eq!(l["scope"], "other");
    assert_eq!(l["exit"], 7);
    assert_eq!(l["stdin"], "hello");
    assert_eq!(l["stdin_truncated"], false);
    assert_eq!(l["stderr"], "oops\n");
    assert_eq!(l["stdout_truncated"], true);
    let stdout = l["stdout"].as_str().unwrap();
    assert_eq!(stdout.len(), 64 * 1024);
    assert!(stdout.starts_with("engine other central mystery go\n"));
    assert_eq!(l["store_version_before"], Value::Null);
}

#[test]
fn stdin_is_forwarded_whole_and_kept_bounded() {
    let e = Env::new();
    let big = "y".repeat(200_000);
    let o = e.run(&["mystery"], &big, true);
    assert!(String::from_utf8_lossy(&o.stdout).contains("stdin bytes: 200000"));
    let log = e.log("t");
    assert_eq!(log[0]["stdin"].as_str().unwrap().len(), 64 * 1024);
    assert_eq!(log[0]["stdin_truncated"], true);
}

#[test]
fn the_log_is_private_and_a_broken_log_dir_doesnt_fail_the_command() {
    let e = Env::new();
    e.run(&["todo", "list"], "", true);
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&e.0.join("rec")), 0o700);
    assert_eq!(mode(&e.0.join("rec/t.jsonl")), 0o600);

    fs::write(e.0.join("blocker"), "").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_podio"))
        .args(["task", "check", "-"])
        .env_clear()
        .env("PODIO_RECORD", e.0.join("blocker/inside"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("\"ok\":false"));
}
