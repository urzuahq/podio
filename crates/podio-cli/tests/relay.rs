#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const PODIO: &str = env!("CARGO_BIN_EXE_podio");

/// Both ends on this machine: a far spool, central's stores and the ssh stand-in, all in one temp dir.
struct Pair {
    dir: PathBuf,
    relay: Child,
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

impl Pair {
    fn start(name: &str, actors: &[&str]) -> Pair {
        let dir = std::env::temp_dir().join(format!("podio-relay-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        script(
            &dir.join("ssh"),
            "for a; do last=$a; done\nexec sh -c \"$last\"\n",
        );
        script(
            &dir.join("engine"),
            "printf 'actor=%s scope=%s via=%s argv=%s\\n' \"$PODIO_ACTOR\" \"$PODIO_SCOPE\" \"$PODIO_VIA\" \"$*\"\nif [ \"$1\" = settle ]; then cat; fi\nexit 7\n",
        );
        let mut args = vec!["--scope", "work", "relay", "far", "--once", "--remote"];
        let remote = format!("'{PODIO}' spool-serve");
        args.push(&remote);
        for a in actors {
            args.extend(["--actor", a]);
        }
        let relay = Command::new(PODIO)
            .args(&args)
            .env("PODIO_RELAY_SSH", dir.join("ssh"))
            .env("PODIO_SPOOL", dir.join("spool"))
            .env("PODIO_FALLBACK", dir.join("engine"))
            .env("PODIO_STATE_ROOT", dir.join("state"))
            .env("PODIO_ACTOR", "central")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Pair { dir, relay }
    }

    fn send(&self, actor: &str, scope: &str, argv: &[&str], stdin: &str) -> Output {
        let mut c = Command::new(PODIO)
            .arg("relay-send")
            .args(argv)
            .env("PODIO_SPOOL", self.dir.join("spool"))
            .env("PODIO_ACTOR", actor)
            .env("PODIO_SCOPE", scope)
            .env_remove("PODIO_FALLBACK")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        c.wait_with_output().unwrap()
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = self.relay.kill();
        let _ = self.relay.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn runs_a_far_command_as_the_configured_actor() {
    let p = Pair::start("runs", &["domain/web"]);
    let out = p.send("domain/web", "work", &["send", "hello there"], "");
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via=local argv=send hello there\n"
    );
    let out = p.send("domain/web", "work", &["settle", "-"], "the report\n");
    assert!(text(&out.stdout).ends_with("argv=settle -\nthe report\n"));
    let mode = fs::metadata(p.dir.join("spool/req"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn refuses_before_running() {
    let p = Pair::start("refuses", &["domain/web"]);
    let cases: &[(&str, &str, &[&str], &str)] = &[
        ("central", "work", &["send", "x"], "doesn't carry"),
        ("domain/api", "work", &["send", "x"], "doesn't carry"),
        ("domain/web", "other", &["send", "x"], "scope"),
        ("domain/web", "work", &["config", "set"], "carries only"),
        ("domain/web", "work", &["todo", "rm", "1"], "only"),
        (
            "domain/web",
            "work",
            &["send", "--as", "central", "x"],
            "--as",
        ),
        ("domain/web", "work", &["send", "-s", "other", "x"], "--as"),
        (
            "domain/web",
            "work",
            &["thread", "set", "api", "next=x"],
            "own row",
        ),
    ];
    for (actor, scope, argv, want) in cases {
        let out = p.send(actor, scope, argv, "");
        assert_eq!(out.status.code(), Some(2), "{argv:?}");
        assert!(
            text(&out.stderr).contains(want),
            "{argv:?}: {}",
            text(&out.stderr)
        );
        assert!(text(&out.stdout).is_empty(), "{argv:?} ran");
    }
}

#[test]
fn answers_a_planted_bad_request_without_running_it() {
    let p = Pair::start("planted", &["domain/web"]);
    let req = p.dir.join("spool/req");
    let start = Instant::now();
    while !req.exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
    fs::write(req.join("a1.json"), r#"{"id":"../../x","argv":["send"]}"#).unwrap();
    let res = p.dir.join("spool/res/a1.json");
    while !res.exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(fs::read_to_string(res).unwrap().contains("malformed"));
    assert!(!p.dir.join("x.json").exists());
}

#[test]
fn a_state_command_routes_only_when_the_store_is_not_here() {
    let p = Pair::start("route", &["domain/web"]);
    fs::create_dir_all(p.dir.join("spool")).unwrap();
    let far_root = p.dir.join("far-state");
    let run = |argv: &[&str], via: Option<&str>| {
        let mut c = Command::new(PODIO);
        c.args(argv)
            .env("PODIO_SPOOL", p.dir.join("spool"))
            .env("PODIO_STATE_ROOT", &far_root)
            .env("PODIO_ACTOR", "domain/web")
            .env("PODIO_SCOPE", "work")
            .env("PODIO_FALLBACK", p.dir.join("engine"))
            .env_remove("PODIO_VIA")
            .stdin(Stdio::null());
        if let Some(v) = via {
            c.env("PODIO_VIA", v);
        }
        c.output().unwrap()
    };

    let out = run(&["send", "hi"], None);
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via=local argv=send hi\n",
        "no store here: routed; {}",
        text(&out.stderr)
    );

    let out = run(&["pull"], None);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("relay carries only"));

    let out = run(&["send", "hi"], Some("local"));
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via=local argv=send hi\n"
    );

    fs::create_dir_all(far_root.join("work")).unwrap();
    fs::write(far_root.join("work/state.db"), "").unwrap();
    let out = run(&["send", "hi"], None);
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via= argv=send hi\n",
        "store here: runs locally"
    );
}
