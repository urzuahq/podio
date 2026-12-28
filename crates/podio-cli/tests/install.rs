#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

const SHA: &str = "abc1234";
const OLD_WRAPPER: &str = "#!/bin/sh\nexport PODIO_FALLBACK=/opt/engine/entry\nexport PODIO_STATE_ROOT=\"$HOME/.local/share/orchestration\"   \nexport  ODD='a b'\nexec \"$HOME/.local/lib/podio/podio-86fe364\" \"$@\"\n";

/// A throwaway HOME for this machine, with far machines' homes under `far/<host>` behind stub ssh and scp.
struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-install-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let home = Home(dir);
        home.script(
            "ssh",
            r#"while [ $# -gt 0 ]; do case "$1" in -o) shift 2 ;; --) shift; break ;; *) break ;; esac; done
host=$1; shift
echo "ssh $host" >> "$HOME/calls.log"
mkdir -p "$HOME/far/$host"
HOME="$HOME/far/$host" exec sh -c "$1""#,
        );
        home.script(
            "scp",
            r#"while [ $# -gt 0 ]; do case "$1" in -q) shift ;; -o) shift 2 ;; --) shift; break ;; *) break ;; esac; done
src=$1; dest=$2; host=${dest%%:*}; rel=${dest#*:}
echo "scp $host $rel" >> "$HOME/calls.log"
mkdir -p "$HOME/far/$host/$(dirname "$rel")"
cp "$src" "$HOME/far/$host/$rel"
[ "$host" != bad ] || printf x >> "$HOME/far/$host/$rel""#,
        );
        home
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let p = self.0.join("bin").join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn release(&self, sha: &str) -> PathBuf {
        self.script(
            "release",
            &format!("[ \"$1\" = --version ] && echo 'podio 0.1.0 ({sha})'"),
        )
    }

    fn hosts(&self, names: &[&str]) {
        let list: Vec<Value> = names
            .iter()
            .map(|n| {
                if *n == "here" {
                    serde_json::json!({"name": "here", "local": true})
                } else {
                    serde_json::json!({"name": n, "ssh": n})
                }
            })
            .collect();
        let p = self.0.join(".config/podio/hosts.json");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, Value::Array(list).to_string()).unwrap();
    }

    fn root(&self, host: &str) -> PathBuf {
        if host == "here" {
            self.0.clone()
        } else {
            self.0.join("far").join(host)
        }
    }

    fn file(&self, host: &str, rel: &str) -> PathBuf {
        self.root(host).join(rel)
    }

    fn put_wrapper(&self, host: &str, text: &str) {
        let p = self.file(host, ".local/bin/podio");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn wrapper(&self, host: &str) -> String {
        fs::read_to_string(self.file(host, ".local/bin/podio")).unwrap()
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.0.join("calls.log")).unwrap_or_default()
    }

    fn podio(&self, args: &[&str]) -> Output {
        let path = format!(
            "{}:{}",
            self.0.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        Command::new(env!("CARGO_BIN_EXE_podio"))
            .arg("install")
            .args(args)
            .env("HOME", &self.0)
            .env("PATH", path)
            .env_remove("PODIO_HOSTS_FILE")
            .env_remove("PODIO_RELAY_SSH")
            .env_remove("PODIO_FALLBACK")
            .env_remove("PODIO_SCOPE")
            .output()
            .unwrap()
    }

    fn install(&self, extra: &[&str]) -> (Output, Vec<Value>) {
        let release = self.release(SHA);
        let mut args = vec!["--binary", release.to_str().unwrap()];
        args.extend_from_slice(extra);
        let o = self.podio(&args);
        let lines = String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
            .collect();
        (o, lines)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn host<'a>(lines: &'a [Value], name: &str) -> &'a Value {
    lines.iter().find(|l| l["host"] == name).unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn a_fresh_machine_needs_init_and_then_gets_the_default_wrapper() {
    let h = Home::new();
    h.hosts(&["here", "far"]);

    let (o, lines) = h.install(&[]);
    assert_eq!(o.status.code(), Some(1));
    for name in ["here", "far"] {
        let l = host(&lines, name);
        assert_eq!(l["ok"], false);
        assert!(l["error"].as_str().unwrap().contains("--init"), "{l}");
        assert!(!h.file(name, ".local/lib/podio").exists());
    }
    assert!(!h.calls().contains("scp"), "nothing was copied");

    let (o, lines) = h.install(&["--init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    for name in ["here", "far"] {
        let l = host(&lines, name);
        assert_eq!(l["ok"], true, "{l}");
        assert_eq!(l["sha"], SHA);
        assert_eq!(l["previous"], Value::Null);
        assert_eq!(l["rollback"], "rm ~/.local/bin/podio");
        assert!(l["version"].as_str().unwrap().contains(SHA));
        let w = h.wrapper(name);
        assert_eq!(
            w,
            format!("#!/bin/sh\nexec \"$HOME/.local/lib/podio/podio-{SHA}\" \"$@\"\n"),
            "podio's own default folders"
        );
        let bin = h.file(name, &format!(".local/lib/podio/podio-{SHA}"));
        assert_eq!(
            fs::metadata(&bin).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(fs::read(&bin).unwrap(), fs::read(h.release(SHA)).unwrap());
        let log = fs::read_to_string(h.file(name, ".local/lib/podio/ROLLBACK")).unwrap();
        assert!(
            log.trim_end()
                .ends_with(&format!("none -> podio-{SHA}: rm ~/.local/bin/podio")),
            "{log}"
        );
    }
}

const OLD_FOLDERS: [&str; 2] = [".local/share/orchestration", ".config/orchestration"];

#[test]
fn init_again_changes_no_folder_a_machine_already_uses() {
    let h = Home::new();
    h.hosts(&["here", "far"]);
    for name in ["here", "far"] {
        h.put_wrapper(name, OLD_WRAPPER);
        for dir in OLD_FOLDERS {
            fs::create_dir_all(h.file(name, dir)).unwrap();
            fs::write(h.file(name, dir).join("kept"), "as it was").unwrap();
        }
    }
    for _ in 0..2 {
        let (o, _) = h.install(&["--init"]);
        assert!(o.status.success(), "{}", stderr(&o));
        for name in ["here", "far"] {
            assert_eq!(
                h.wrapper(name),
                OLD_WRAPPER.replace("podio-86fe364", &format!("podio-{SHA}"))
            );
            for dir in OLD_FOLDERS {
                let kept = fs::read_to_string(h.file(name, dir).join("kept")).unwrap();
                assert_eq!(kept, "as it was");
            }
            assert!(!h.file(name, ".local/share/podio").exists());
        }
    }
}

#[test]
fn a_lost_wrapper_comes_back_with_the_folders_the_machine_has() {
    let h = Home::new();
    h.hosts(&["state", "config", "foreign", "new"]);
    fs::create_dir_all(h.file("state", OLD_FOLDERS[0])).unwrap();
    fs::create_dir_all(h.file("config", OLD_FOLDERS[1])).unwrap();
    fs::create_dir_all(h.file("foreign", OLD_FOLDERS[0])).unwrap();
    h.put_wrapper("foreign", "#!/bin/sh\nexec /usr/bin/other \"$@\"\n");
    let (o, lines) = h.install(&["--init", "--dry-run"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let says = |name: &str| {
        host(&lines, name)["plan"]
            .to_string()
            .contains("orchestration")
    };
    assert!(says("state") && says("config") && says("foreign") && !says("new"));
    let (o, _) = h.install(&["--init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    for name in ["state", "config", "foreign"] {
        let w = h.wrapper(name);
        assert!(
            w.contains(
                "PODIO_STATE_ROOT=\"$HOME/.local/share/orchestration\" PODIO_STATE_FILE=orch.db"
            ) && w.contains("PODIO_CONFIG_ROOT=\"$HOME/.config/orchestration\""),
            "{name}: {w}"
        );
    }
    assert!(!h.wrapper("new").contains("export"));
}

/// Runs `--init` on machine `far`, which must be refused for a reason that names `why` and leave
/// the machine as it was.
fn refused(h: &Home, why: &[&str]) -> String {
    let tree = || {
        let o = Command::new("sh")
            .args([
                "-c",
                "find . -exec ls -ld {} + ; find . -type f -exec cat {} +",
            ])
            .current_dir(h.root("far"))
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let before = tree();
    for args in [&["--init", "--dry-run"][..], &["--init"], &[]] {
        let (o, lines) = h.install(args);
        assert_eq!(o.status.code(), Some(1), "{args:?} is refused");
        let l = host(&lines, "far");
        assert_eq!(l["ok"], false, "{l}");
        let said = l["error"].as_str().unwrap();
        assert!(why.iter().all(|w| said.contains(w)), "{said}");
        assert!(!said.contains("pass --init"), "{said}");
        assert_eq!(
            stderr(&o),
            format!("far: {said}\n"),
            "readable as it stands"
        );
        assert_eq!(tree(), before, "{args:?} changes nothing");
    }
    assert!(!h.calls().contains("scp"), "nothing was copied");
    let (o, _) = h.install(&["--init"]);
    stderr(&o)
}

/// Installs on `far` without `--init` once its wrapper is `text`, and returns the wrapper then.
fn advised(h: &Home, text: &str) -> String {
    let w = h.file("far", ".local/bin/podio");
    let _ = fs::remove_file(&w);
    h.put_wrapper("far", text);
    let (o, _) = h.install(&[]);
    assert!(o.status.success(), "{}", stderr(&o));
    h.wrapper("far")
}

const NO_SHA: &str = "exec \"$HOME/.local/lib/podio/podio-none\" \"$@\"";

#[test]
fn init_refuses_a_machine_with_folders_of_both_kinds() {
    for old in OLD_FOLDERS {
        for (own, held) in [
            (".local/share/podio", "demo/state.db"),
            (".config/podio", "hosts.json"),
            (".config/podio", "launch/demo/central.json"),
            (".config/podio", "kit/central.md"),
        ] {
            let h = Home::new();
            h.hosts(&["far"]);
            fs::create_dir_all(h.file("far", old)).unwrap();
            let held = h.file("far", own).join(held);
            fs::create_dir_all(held.parent().unwrap()).unwrap();
            fs::write(held, "").unwrap();
            let exports = "export PODIO_STATE_ROOT=\"$HOME/.local/share/orchestration\"";
            let said = refused(&h, &[old, own, "holds your stores", NO_SHA, exports]);
            let between = |a: &str, b: &str| {
                let rest = &said[said.find(a).unwrap() + a.len()..];
                rest[..rest.find(b).unwrap()].to_string()
            };
            let two = between("write ~/.local/bin/podio as\n", "For ~/.local/share/orch");
            let w = advised(&h, &two);
            assert_eq!(w, two.replace("podio-none", &format!("podio-{SHA}")));
            let lines = between("between the two:\n", "Make the file");
            let w = advised(&h, &two.replacen('\n', &format!("\n{lines}"), 1));
            assert!(w.contains(exports) && w.contains(SHA), "{w}");
        }
    }
}

#[test]
fn a_lost_wrapper_is_copied_back_from_the_newest_one_kept() {
    let h = Home::new();
    h.hosts(&["far"]);
    for dir in [".local/share/orchestration", ".config/podio/launch"] {
        fs::create_dir_all(h.file("far", dir)).unwrap();
    }
    let lib = h.file("far", ".local/lib/podio");
    fs::create_dir_all(&lib).unwrap();
    let last = OLD_WRAPPER.replace(
        "export  ODD",
        "export PODIO_KIT=\"$HOME/my kit\"\nexport  ODD",
    );
    let foreign = "#!/bin/sh\nexport PODIO_KIT=/no\nexec /usr/bin/other\n";
    for (name, text, day) in [
        ("wrapper-zzz9999.sh", OLD_WRAPPER, "01"),
        ("wrapper-86fe364.sh", last.as_str(), "02"),
        ("wrapper-aaa1111.sh", foreign, "03"),
        ("wrapper-before-bbb2222.sh", OLD_WRAPPER, "04"),
    ] {
        fs::write(lib.join(name), text).unwrap();
        let at = format!("202601{day}0000");
        let set = Command::new("touch")
            .args(["-t", &at])
            .arg(lib.join(name))
            .status()
            .unwrap();
        assert!(set.success());
    }
    symlink(h.file("far", "gone"), lib.join("wrapper-ccc3333.sh")).unwrap();
    let said = refused(
        &h,
        &[
            "~/.local/lib/podio/wrapper-86fe364.sh",
            "export PODIO_KIT=\"$HOME/my kit\"",
            "by hand since the last install",
        ],
    );
    let start = said.find("mkdir ").unwrap();
    let copy = &said[start..said.find("and run podio").unwrap()];
    let done = Command::new("sh")
        .args(["-ec", copy])
        .env("HOME", h.root("far"))
        .status()
        .unwrap();
    assert!(done.success());
    let (o, _) = h.install(&[]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(h.wrapper("far"), last.replace("86fe364", SHA));
}

#[test]
fn restored_folders_come_with_a_word_about_the_kit() {
    let h = Home::new();
    h.hosts(&["far", "new"]);
    fs::create_dir_all(h.file("far", OLD_FOLDERS[0])).unwrap();
    for args in [&["--init", "--dry-run"][..], &["--init"]] {
        let (o, lines) = h.install(args);
        assert!(o.status.success(), "{}", stderr(&o));
        let note = host(&lines, "far")["note"].as_str().unwrap();
        assert!(note.starts_with("no PODIO_KIT is set: if this machine used a kit, add it"));
        assert_eq!(stderr(&o), format!("far: {note}\n"));
        assert!(host(&lines, "new").get("note").is_none());
    }
    let w = h.wrapper("far");
    let at = w.trim_end().rfind('\n').unwrap() + 1;
    let kit = "export PODIO_KIT=/my/kit\n";
    let w = advised(&h, &format!("{}{kit}{}", &w[..at], &w[at..]));
    assert!(w.contains(kit) && w.contains(SHA), "{w}");
    let (_, lines) = h.install(&["--init"]);
    assert!(
        host(&lines, "far").get("note").is_none(),
        "a wrapper is there"
    );
}

#[test]
fn a_used_old_machine_gets_its_folders_back() {
    let h = Home::new();
    h.hosts(&["far"]);
    for file in [
        ".config/podio/github.json",
        ".config/podio/page-key",
        ".config/podio/page-sessions.json",
        ".config/podio/passkeys.json",
        ".config/podio/public/demo.html",
        ".config/podio/security.json",
        ".config/podio/tools/0123",
        ".local/share/podio/exec/journal.jsonl",
        ".config/orchestration/hosts.json",
        ".config/orchestration/launch/demo/central.json",
        ".config/orchestration/security.json",
        ".local/share/orchestration/demo/orch.db",
        ".local/share/orchestration/exec/journal.jsonl",
        ".local/share/orchestration/guard/log.jsonl",
        ".local/share/orchestration/marks/thread.json",
    ] {
        let p = h.file("far", file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, file).unwrap();
    }
    let (o, _) = h.install(&["--init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let w = h.wrapper("far");
    assert!(w.contains("PODIO_STATE_FILE=orch.db"), "{w}");
    assert!(w.contains("PODIO_CONFIG_ROOT=\"$HOME/.config/orchestration\""));
    let store = h.file("far", ".local/share/orchestration/demo/orch.db");
    assert_eq!(
        fs::read_to_string(store).unwrap(),
        ".local/share/orchestration/demo/orch.db"
    );
}

#[test]
fn init_refuses_to_drop_podio_settings_from_what_it_replaces() {
    let edited = format!("{OLD_WRAPPER}# my note\n");
    let kept = &OLD_WRAPPER[..OLD_WRAPPER.find("exec ").unwrap()];
    let latin: Vec<u8> = [b"#!/bin/sh\n# caf\xe9\n", &edited.as_bytes()[10..]].concat();
    for text in [edited.as_bytes(), &latin] {
        let h = Home::new();
        h.hosts(&["far"]);
        h.put_wrapper("far", "");
        fs::write(h.file("far", ".local/bin/podio"), text).unwrap();
        refused(&h, &["PODIO_ variables", NO_SHA]);
        let w = advised(&h, &format!("{kept}# my note\n{NO_SHA}\n"));
        assert!(w.contains("export PODIO_FALLBACK=") && w.contains(SHA));
    }
}

#[test]
fn init_refuses_a_link_to_a_script_with_podio_settings() {
    let h = Home::new();
    h.hosts(&["far"]);
    let target = h.file("far", "mine/podio");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, OLD_WRAPPER).unwrap();
    let w = h.file("far", ".local/bin/podio");
    fs::create_dir_all(w.parent().unwrap()).unwrap();
    symlink(&target, &w).unwrap();
    refused(
        &h,
        &["Replace the link with a copy of the file it points to"],
    );
    let w = advised(&h, OLD_WRAPPER);
    assert_eq!(w, OLD_WRAPPER.replace("86fe364", SHA));
    assert_eq!(fs::read_to_string(target).unwrap(), OLD_WRAPPER);
}

#[test]
fn init_refuses_a_link_whose_target_is_not_there() {
    let h = Home::new();
    h.hosts(&["far"]);
    let w = h.file("far", ".local/bin/podio");
    fs::create_dir_all(w.parent().unwrap()).unwrap();
    symlink(h.file("far", "disk/podio"), &w).unwrap();
    refused(&h, &["isn't there"]);
}

#[test]
fn init_counts_a_folder_on_a_disk_that_is_not_mounted() {
    for dir in OLD_FOLDERS {
        let h = Home::new();
        h.hosts(&["far"]);
        let link = h.file("far", dir);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(h.file("far", "disk/data"), &link).unwrap();
        let (o, _) = h.install(&["--init"]);
        assert!(o.status.success(), "{}", stderr(&o));
        assert!(h.wrapper("far").contains("PODIO_STATE_FILE=orch.db"));
        assert!(link.is_symlink());
    }
    let h = Home::new();
    h.hosts(&["far"]);
    fs::create_dir_all(h.file("far", OLD_FOLDERS[1])).unwrap();
    let own = h.file("far", ".local/share/podio");
    fs::create_dir_all(own.parent().unwrap()).unwrap();
    symlink(h.file("far", "disk/data"), &own).unwrap();
    refused(&h, &[OLD_FOLDERS[1], ".local/share/podio"]);
}

#[test]
fn an_upgrade_keeps_the_exports_and_writes_the_rollback() {
    let h = Home::new();
    h.hosts(&["here", "far"]);
    for name in ["here", "far"] {
        h.put_wrapper(name, OLD_WRAPPER);
    }
    let (o, lines) = h.install(&[]);
    assert!(o.status.success(), "{}", stderr(&o));
    for name in ["here", "far"] {
        let l = host(&lines, name);
        assert_eq!(l["ok"], true, "{l}");
        assert_eq!(l["previous"], "86fe364");
        let cmd = "cp -p ~/.local/lib/podio/wrapper-86fe364.sh ~/.local/bin/podio";
        assert_eq!(l["rollback"], cmd);
        assert_eq!(
            h.wrapper(name),
            OLD_WRAPPER.replace("podio-86fe364", &format!("podio-{SHA}"))
        );
        let backup = h.file(name, ".local/lib/podio/wrapper-86fe364.sh");
        assert_eq!(fs::read_to_string(backup).unwrap(), OLD_WRAPPER);
        let log = fs::read_to_string(h.file(name, ".local/lib/podio/ROLLBACK")).unwrap();
        assert!(
            log.trim_end()
                .ends_with(&format!("podio-86fe364 -> podio-{SHA}: {cmd}")),
            "{log}"
        );
        let done = Command::new("sh")
            .args(["-c", cmd])
            .env("HOME", h.root(name))
            .status()
            .unwrap();
        assert!(done.success());
        assert_eq!(
            h.wrapper(name),
            OLD_WRAPPER,
            "the rollback command restores it"
        );
    }
}

#[test]
fn a_symlink_to_another_engine_is_refused_unless_init() {
    let h = Home::new();
    h.hosts(&["far"]);
    let other = h.file("far", "engine/other");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "#!/bin/sh\n").unwrap();
    let link = h.file("far", ".local/bin/podio");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(&other, &link).unwrap();
    let target = fs::canonicalize(&other).unwrap();

    let (o, lines) = h.install(&[]);
    assert_eq!(o.status.code(), Some(1));
    let l = host(&lines, "far");
    assert_eq!(l["ok"], false);
    assert!(l["error"].as_str().unwrap().contains("symlink"), "{l}");
    assert_eq!(fs::read_link(&link).unwrap(), other);
    assert!(!h.file("far", ".local/lib/podio").exists());

    let (o, lines) = h.install(&["--init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let cmd = format!("ln -sfn {} ~/.local/bin/podio", target.display());
    assert_eq!(host(&lines, "far")["rollback"], cmd.as_str());
    assert!(!link.is_symlink());
    assert!(h.wrapper("far").contains(&format!("podio-{SHA}")));
    let done = Command::new("sh")
        .args(["-c", &cmd])
        .env("HOME", h.root("far"))
        .status()
        .unwrap();
    assert!(done.success());
    assert_eq!(fs::read_link(&link).unwrap(), target);
}

#[test]
fn a_plain_script_is_refused_and_backed_up_under_init() {
    let h = Home::new();
    h.hosts(&["far"]);
    h.put_wrapper("far", "#!/bin/sh\nexec /usr/bin/other \"$@\"\n");
    let (o, lines) = h.install(&[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(host(&lines, "far")["error"]
        .as_str()
        .unwrap()
        .contains("not a podio wrapper"));
    let (o, lines) = h.install(&["--init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let cmd = format!("cp -p ~/.local/lib/podio/wrapper-before-{SHA}.sh ~/.local/bin/podio");
    assert_eq!(host(&lines, "far")["rollback"], cmd.as_str());
    let backup = h.file("far", &format!(".local/lib/podio/wrapper-before-{SHA}.sh"));
    assert_eq!(
        fs::read_to_string(backup).unwrap(),
        "#!/bin/sh\nexec /usr/bin/other \"$@\"\n"
    );
}

#[test]
fn a_shadow_wrapper_is_refused_even_with_init() {
    let h = Home::new();
    h.hosts(&["far"]);
    let shadow = "#!/bin/sh\nexport PODIO_SHADOW_PRIMARY=/x/primary\nexec \"$HOME/.local/lib/podio/podio-86fe364\" \"$@\"\n";
    h.put_wrapper("far", shadow);
    let (o, lines) = h.install(&["--init"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(host(&lines, "far")["error"]
        .as_str()
        .unwrap()
        .contains("shadow"));
    assert_eq!(h.wrapper("far"), shadow);
}

#[test]
fn a_checksum_mismatch_fails_that_host_and_leaves_it_as_it_was() {
    let h = Home::new();
    h.hosts(&["here", "bad", "good"]);
    for name in ["here", "bad", "good"] {
        h.put_wrapper(name, OLD_WRAPPER);
    }
    let (o, lines) = h.install(&[]);
    assert_eq!(o.status.code(), Some(1));
    let bad = host(&lines, "bad");
    assert_eq!(bad["ok"], false);
    assert!(
        bad["error"].as_str().unwrap().contains("checksum mismatch"),
        "{bad}"
    );
    assert_eq!(bad["rollback"], Value::Null);
    assert_eq!(h.wrapper("bad"), OLD_WRAPPER);
    let lib = h.file("bad", ".local/lib/podio");
    assert!(!lib.join(format!("podio-{SHA}")).exists());
    assert!(!lib.join(format!(".podio-{SHA}.part")).exists());
    assert!(!lib.join("ROLLBACK").exists());
    for name in ["here", "good"] {
        assert_eq!(host(&lines, name)["ok"], true);
        assert!(h.wrapper(name).contains(&format!("podio-{SHA}")));
    }
}

#[test]
fn a_dry_run_changes_nothing() {
    let h = Home::new();
    h.hosts(&["here", "far", "fresh"]);
    h.put_wrapper("here", OLD_WRAPPER);
    h.put_wrapper("far", OLD_WRAPPER);
    let (o, lines) = h.install(&["--dry-run", "--init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    for name in ["here", "far", "fresh"] {
        let l = host(&lines, name);
        assert_eq!(l["ok"], true, "{l}");
        assert_eq!(l["dry_run"], true);
        assert_eq!(l["sha"], SHA);
        assert!(!l["plan"].as_array().unwrap().is_empty());
        assert!(!h
            .file(name, &format!(".local/lib/podio/podio-{SHA}"))
            .exists());
        assert!(!h.file(name, ".local/lib/podio/ROLLBACK").exists());
    }
    assert_eq!(host(&lines, "far")["previous"], "86fe364");
    assert_eq!(h.wrapper("here"), OLD_WRAPPER);
    assert_eq!(h.wrapper("far"), OLD_WRAPPER);
    assert!(!h.file("fresh", ".local").exists());
    assert!(!h.calls().contains("scp"), "{}", h.calls());

    let (o, _) = h.install(&["--dry-run"]);
    assert_eq!(o.status.code(), Some(1), "a dry run reports a refusal too");
}

#[test]
fn host_picks_machines_and_an_unknown_one_is_an_error() {
    let h = Home::new();
    h.hosts(&["here", "far"]);
    h.put_wrapper("here", OLD_WRAPPER);
    h.put_wrapper("far", OLD_WRAPPER);
    let (o, lines) = h.install(&["--host", "far"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(lines.len(), 1);
    assert_eq!(h.wrapper("here"), OLD_WRAPPER);
    assert!(h.wrapper("far").contains(SHA));

    let (o, _) = h.install(&["--host", "nowhere"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("nowhere"));
}

#[test]
fn a_binary_with_no_build_sha_is_refused_before_any_machine_is_touched() {
    let h = Home::new();
    h.hosts(&["far"]);
    let blind = h.script("blind", "echo 'podio 0.1.0'");
    let o = h.podio(&["--binary", blind.to_str().unwrap(), "--init"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("no build sha"), "{}", stderr(&o));
    assert_eq!(h.calls(), "");
}

#[test]
fn the_running_binary_is_the_default_and_reports_its_sha() {
    let h = Home::new();
    h.hosts(&["here"]);
    let o = h.podio(&["--init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let l: Value = serde_json::from_slice(&o.stdout).unwrap();
    let sha = l["sha"].as_str().unwrap();
    assert!(l["version"].as_str().unwrap().contains(&format!("({sha})")));
    assert!(h
        .file("here", &format!(".local/lib/podio/podio-{sha}"))
        .exists());
}
