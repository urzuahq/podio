#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const PODIO: &str = env!("CARGO_BIN_EXE_podio");

/// Both ends on this machine: a far spool, central's stores and the ssh stand-in, all in one temp dir.
struct Pair {
    dir: PathBuf,
    relays: Vec<Child>,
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
            &format!(
                "pwd > '{cwd}'; ls -ld . | cut -c1-10 >> '{cwd}'; ls -A >> '{cwd}'\n\
                 if [ \"$1\" = settle ]; then cat > '{stdin}'; fi\n\
                 printf 'actor=%s scope=%s via=%s relayed=%s argv=%s\\n' \"$PODIO_ACTOR\" \"$PODIO_SCOPE\" \"$PODIO_VIA\" \"$PODIO_RELAYED\" \"$*\"\n\
                 if [ \"$1\" = send ]; then echo $$ > '{pid}'; printf '%s' \"$PODIO_REQUEST_ID\" > '{request}'; exec sleep 300; fi\n\
                 if [ \"$3\" = wedge ]; then sleep 300 & echo $! > '{}'; fi\n\
                 exit 7\n",
                dir.join("bg").display(),
                cwd = dir.join("cwd").display(),
                stdin = dir.join("stdin").display(),
                request = dir.join("request").display(),
                pid = dir.join("engine-pid").display()
            ),
        );
        let mut pair = Pair {
            dir,
            relays: Vec::new(),
        };
        pair.add_relay("work", actors);
        pair
    }

    fn add_relay(&mut self, scope: &str, actors: &[&str]) {
        let dir = &self.dir;
        let mut args = vec!["--scope", scope, "relay", "far", "--once", "--remote"];
        let remote = format!("'{PODIO}' spool-serve");
        args.push(&remote);
        for a in actors {
            args.extend(["--actor", a]);
        }
        let relay = Command::new(PODIO)
            .args(&args)
            .env("PODIO_RELAY_SSH", dir.join("ssh"))
            .env("PODIO_SPOOL", dir.join("spool"))
            .env("PODIO_RELAY_EXE", dir.join("engine"))
            .env("PODIO_STATE_ROOT", dir.join("state"))
            .env("PODIO_ACTOR", "central")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        self.relays.push(relay);
    }

    fn send(&self, actor: &str, scope: &str, argv: &[&str], stdin: &str) -> Output {
        let mut c = Command::new(PODIO);
        c.arg("relay-send")
            .args(argv)
            .env("PODIO_SPOOL", self.dir.join("spool"))
            .env("PODIO_ACTOR", actor)
            .env("PODIO_SCOPE", scope);
        if actor.is_empty() {
            c.env_remove("PODIO_ACTOR");
        }
        let mut c = c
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
        for r in &mut self.relays {
            // The whole group: a spool-serve left behind would make the spool again after the removal.
            // SAFETY: killpg takes plain integers and has no memory preconditions.
            unsafe { libc::killpg(r.id() as libc::pid_t, libc::SIGKILL) };
            let _ = r.wait();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn runs_a_far_command_as_the_configured_actor() {
    let p = Pair::start("runs", &["domain/web"]);
    let out = p.send("domain/web", "work", &["pr", "list", "hello there"], "");
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via=local relayed=far argv=pr list hello there\n"
    );
    let out = p.send("domain/web", "work", &["settle", "-"], "the report");
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via=local relayed=far argv=settle -\n",
        "{}",
        text(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(p.dir.join("stdin")).unwrap(),
        "the report"
    );
    let ran = fs::read_to_string(p.dir.join("cwd")).unwrap();
    let mut ran = ran.lines();
    let cwd = ran.next().unwrap();
    assert!(cwd.contains("podio-relay-run-"), "{cwd}");
    assert_eq!(ran.next(), Some("drwx------"), "a private directory");
    assert_eq!(ran.next(), None, "an empty one");
    assert!(!Path::new(cwd).exists(), "removed after the command");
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
        ("domain/web", "work", &["config", "set"], "carries only"),
        (
            "domain/web",
            "work",
            &["send", "--fro=central", "x"],
            "--from",
        ),
        ("domain/web", "work", &["audit", "r1"], "carries only"),
        (
            "domain/web",
            "work",
            &["settle", "-", "/etc/x"],
            "local paths",
        ),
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
    let out = p.send("domain/web", "other", &["send", "x"], "");
    assert_eq!(
        out.status.code(),
        Some(1),
        "another scope's request is left unclaimed"
    );
    assert!(text(&out.stdout).is_empty());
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
            .env_remove("PODIO_VIA")
            .stdin(Stdio::null());
        if let Some(v) = via {
            c.env("PODIO_VIA", v);
        }
        c.output().unwrap()
    };

    let out = run(&["pr", "list", "hi"], None);
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via=local relayed=far argv=pr list hi\n",
        "no store here: routed; {}",
        text(&out.stderr)
    );

    let out = run(&["pull"], None);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("relay carries only"));

    let out = run(&["pr", "list"], Some("local"));
    assert!(
        text(&out.stderr).contains("no store"),
        "via=local never routes: {}",
        text(&out.stderr)
    );
    assert!(!text(&out.stdout).contains("relayed="));

    fs::create_dir_all(far_root.join("work")).unwrap();
    fs::write(far_root.join("work/state.db"), "").unwrap();
    let out = run(&["pr", "list"], None);
    assert!(
        !text(&out.stderr).contains("no store") && !text(&out.stdout).contains("relayed="),
        "store here: runs locally, not through the relay: {}",
        text(&out.stderr)
    );
}

#[test]
fn a_far_host_without_an_actor_gets_the_single_configured_one() {
    let p = Pair::start("noactor", &["domain/web"]);
    let out = p.send("", "work", &["pr", "list", "hi"], "");
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via=local relayed=far argv=pr list hi\n",
        "{}",
        text(&out.stderr)
    );
    let out = p.send("central", "work", &["send", "hi"], "");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_send_with_no_result_says_how_to_check_it_and_not_to_send_again() {
    let p = Pair::start("lost-send", &["domain/web"]);
    std::thread::scope(|s| {
        let out = s.spawn(|| p.send("domain/web", "work", &["send", "central", "hi"], ""));
        let id = loop {
            match fs::read_to_string(p.dir.join("request")) {
                Ok(id) if !id.is_empty() => break id,
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        // SAFETY: killpg takes plain integers and has no memory preconditions.
        unsafe { libc::killpg(p.relays[0].id() as libc::pid_t, libc::SIGKILL) };
        let again = Command::new(PODIO)
            .args(["--scope", "work", "spool-serve"])
            .env("PODIO_SPOOL", p.dir.join("spool"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(again.success());
        let out = out.join().unwrap();
        assert_eq!(out.status.code(), Some(75));
        let said = text(&out.stderr);
        assert!(said.contains(&format!("--request {id}")), "{said}");
        assert!(said.contains("don't just send it again"), "{said}");
    });
    let engine = fs::read_to_string(p.dir.join("engine-pid")).unwrap();
    let _ = Command::new("kill").arg(engine.trim()).status();
}

#[test]
fn a_command_that_leaves_a_child_holding_its_output_doesnt_wedge_the_relay() {
    let p = Pair::start("wedge", &["domain/web"]);
    let start = Instant::now();
    let out = p.send("domain/web", "work", &["pr", "list", "wedge"], "");
    assert_eq!(out.status.code(), Some(7), "{}", text(&out.stderr));
    assert!(start.elapsed() < Duration::from_secs(30));
    let pid = fs::read_to_string(p.dir.join("bg")).unwrap();
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!alive.success(), "the backgrounded sleep was left running");
    let out = p.send("domain/web", "work", &["pr", "list", "next"], "");
    assert_eq!(out.status.code(), Some(7));
}

#[test]
fn relays_sharing_a_spool_take_only_their_own_scope() {
    let mut p = Pair::start("shared", &["domain/web"]);
    let other_claims = p.dir.join("spool/claimed/scope-6f74686572");
    fs::create_dir_all(&other_claims).unwrap();
    fs::write(other_claims.join("x1.json"), "{}").unwrap();
    fs::write(p.dir.join("spool/claimed/y1.json"), "{}").unwrap();
    p.add_relay("third", &["domain/web"]);
    for _ in 0..3 {
        for scope in ["work", "third"] {
            let out = p.send("domain/web", scope, &["pr", "list", "hi"], "");
            assert_eq!(
                text(&out.stdout),
                format!("actor=domain/web scope={scope} via=local relayed=far argv=pr list hi\n"),
                "{}",
                text(&out.stderr)
            );
        }
    }
    assert!(other_claims.join("x1.json").exists());
    assert!(p.dir.join("spool/claimed/y1.json").exists());
    assert!(!p.dir.join("spool/res/x1.json").exists());
    assert!(!p.dir.join("spool/res/y1.json").exists());
}

#[test]
fn routes_with_leading_globals_and_survives_non_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let p = Pair::start("globals", &["domain/web"]);
    let start = Instant::now();
    while !p.dir.join("spool/req").exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }
    let run = |args: &[&std::ffi::OsStr]| {
        Command::new(PODIO)
            .args(args)
            .env("PODIO_SPOOL", p.dir.join("spool"))
            .env("PODIO_STATE_ROOT", p.dir.join("far-state"))
            .env_remove("PODIO_ACTOR")
            .env_remove("PODIO_SCOPE")
            .env_remove("PODIO_VIA")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let os = |s: &'static str| std::ffi::OsStr::new(s);
    let out = run(&[
        os("--scope"),
        os("work"),
        os("--as"),
        os("domain/web"),
        os("pr"),
        os("list"),
        os("hi"),
    ]);
    assert_eq!(
        text(&out.stdout),
        "actor=domain/web scope=work via=local relayed=far argv=pr list hi\n",
        "{}",
        text(&out.stderr)
    );
    let bad = std::ffi::OsStr::from_bytes(b"\xff");
    let out = run(&[os("-s"), os("work"), os("pr"), os("list"), bad]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("UTF-8"));
    for args in [&[bad][..], &[os("task"), os("check"), bad]] {
        let out = run(args);
        assert_ne!(out.status.code(), Some(101), "{}", text(&out.stderr));
    }
}
