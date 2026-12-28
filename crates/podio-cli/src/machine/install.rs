use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::exec::{Call, Fail, Sys};
use super::hosts::sh_quote;
use super::{out, tail, Exit};
use crate::scope::Ctx;

const LIB: &str = ".local/lib/podio";

/// What a wrapper needs on a machine whose files lie in the older engine's folders.
const OLD_EXPORTS: &str = r#"export PODIO_STATE_ROOT="$HOME/.local/share/orchestration" PODIO_STATE_FILE=orch.db
export PODIO_HOSTS_FILE="$HOME/.config/orchestration/hosts.json"
export PODIO_SPOOL="$HOME/.local/share/orchestration/spool"
export PODIO_LEGACY_REPO_CONFIG=.orch/config.yml
export PODIO_CONFIG_ROOT="$HOME/.config/orchestration"
"#;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// The release binary to install. Default: the running executable.
    #[arg(long)]
    binary: Option<PathBuf>,
    /// Only this machine (a name or ssh host from hosts.json); repeatable.
    #[arg(long = "host")]
    hosts: Vec<String>,
    /// Write the default wrapper where ~/.local/bin/podio is missing or isn't a podio wrapper.
    #[arg(long)]
    init: bool,
    /// Print what each machine would get and change nothing.
    #[arg(long)]
    dry_run: bool,
}

struct Binary {
    path: PathBuf,
    sha: String,
    sum: String,
    bytes: usize,
}

#[derive(Clone, Copy)]
struct Limits {
    connect: Duration,
    step: Duration,
}

enum Target {
    Here,
    Far(String),
}

#[derive(Debug, PartialEq, Eq)]
enum Existing {
    Missing,
    Symlink(String),
    Wrapper { text: String, previous: String },
    Shadow,
    Foreign,
    Other,
}

/// What an install does on one machine.
struct Change {
    previous: Option<String>,
    new_wrapper: String,
    backup: Option<String>,
    rollback: String,
}

fn valid_sha(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s != "unknown"
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// The build sha in `podio 0.1.0 (<sha>)`.
fn parse_version(text: &str) -> Option<String> {
    let line = text.lines().next()?;
    let sha = line.rsplit_once('(')?.1.strip_suffix(')')?;
    valid_sha(sha).then(|| sha.to_string())
}

fn resolve_binary(sys: &dyn Sys, a: &Args) -> Result<Binary, String> {
    let (path, sha) = match &a.binary {
        None => {
            let exe =
                std::env::current_exe().map_err(|e| format!("can't find this binary: {e}"))?;
            (exe, env!("PODIO_BUILD_SHA").to_string())
        }
        Some(p) => {
            let probe = Call::new(&[
                "sh",
                "-c",
                r#"exec env -u PODIO_SHADOW_PRIMARY -u PODIO_FALLBACK -u PODIO_RECORD "$0" --version </dev/null"#,
            ])
            .timeout(Duration::from_secs(10));
            let mut call = probe;
            call.argv.push(p.display().to_string());
            let ran = sys
                .run(&call)
                .map_err(|_| format!("{} doesn't answer --version", p.display()))?;
            let sha = ran
                .ok()
                .then(|| parse_version(&ran.stdout))
                .flatten()
                .ok_or_else(|| {
                    format!(
                        "{} reports no build sha in --version (got {:?})",
                        p.display(),
                        tail(&ran.stdout, 80)
                    )
                })?;
            (p.clone(), sha)
        }
    };
    if !valid_sha(&sha) {
        return Err(format!(
            "this build has no usable sha ({sha:?}); build from a git checkout or set PODIO_BUILD_SHA"
        ));
    }
    let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Binary {
        sum: format!("{:x}", Sha256::digest(&data)),
        bytes: data.len(),
        path,
        sha,
    })
}

fn ssh_command(host: &str, connect: Duration, remote: &str) -> Vec<String> {
    let program = std::env::var("PODIO_RELAY_SSH")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ssh".to_string());
    let mut argv = vec![program];
    argv.extend(
        [
            "-o",
            "BatchMode=yes",
            "-o",
            &format!("ConnectTimeout={}", connect.as_secs()),
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "--",
            host,
            remote,
        ]
        .map(String::from),
    );
    argv
}

fn scp_command(host: &str, connect: Duration, from: &Path, rel: &str) -> Vec<String> {
    [
        "scp",
        "-q",
        "-o",
        "BatchMode=yes",
        "-o",
        &format!("ConnectTimeout={}", connect.as_secs()),
        "--",
        &from.display().to_string(),
        &format!("{host}:{rel}"),
    ]
    .map(String::from)
    .to_vec()
}

struct Machine<'a> {
    sys: &'a dyn Sys,
    target: Target,
    limits: Limits,
}

impl Machine<'_> {
    fn run(&self, call: Call) -> Result<String, String> {
        match self.sys.run(&call.timeout(self.limits.step)) {
            Ok(r) if r.ok() => Ok(r.stdout),
            Ok(r) => {
                let why = tail(&r.stderr, 300);
                Err(if why.is_empty() {
                    format!(
                        "exit {}",
                        r.code.map_or("by signal".into(), |c| c.to_string())
                    )
                } else {
                    why
                })
            }
            Err(Fail::Timeout) => Err("timeout".into()),
            Err(Fail::Spawn(e)) => Err(tail(&e, 300)),
        }
    }

    fn script(&self, text: &str) -> Result<String, String> {
        let call = match &self.target {
            Target::Here => Call::new(&["sh", "-s"]),
            Target::Far(h) => Call::new(&ssh_command(h, self.limits.connect, "sh -s")),
        };
        self.run(call.stdin(text))
    }

    fn put(&self, from: &Path, rel: &str) -> Result<(), String> {
        match &self.target {
            Target::Here => {
                let to = super::home()?.join(rel);
                std::fs::copy(from, &to)
                    .map(drop)
                    .map_err(|e| format!("{}: {e}", to.display()))
            }
            Target::Far(h) => self
                .run(Call::new(&scp_command(h, self.limits.connect, from, rel)))
                .map(drop),
        }
    }
}

const NO_KIT: &str = "no PODIO_KIT is set: if this machine used a kit, add it, as a line export PODIO_KIT=<kit> above the last line of ~/.local/bin/podio";

const READ_WRAPPER: &str = r#"w="$HOME/.local/bin/podio"
there() { [ -e "$1" ] || [ -L "$1" ]; }
gone() { [ -L "$1" ] && [ ! -e "$1" ]; }
for d in .local/share/orchestration .config/orchestration; do
  if there "$HOME/$d"; then echo "folder ~/$d"; fi
done
d="$HOME/.local/share/podio"
own=; if gone "$d"; then own=1; fi
for s in "$d"/*; do if gone "$s" || there "$s/state.db"; then own=1; fi; done
if [ "$own" ]; then echo 'folder ~/.local/share/podio'; fi
d="$HOME/.config/podio"
if gone "$d" || there "$d/hosts.json" || there "$d/launch" || there "$d/kit"; then echo 'folder ~/.config/podio'; fi
if [ -f "$w" ] && LC_ALL=C grep -Iq PODIO_ "$w"; then echo settings; fi
if [ -L "$w" ] && [ ! -e "$w" ]; then echo dangling; fi
if ! there "$w"; then ls -t "$HOME/.local/lib/podio" 2>/dev/null | sed -n 's/^wrapper-/backup wrapper-/p'; fi
echo wrapper
if [ -L "$w" ]; then printf 'symlink\n%s\n' "$(readlink -f "$w")"
elif [ -f "$w" ]; then printf 'file\n'; cat "$w"
elif [ -e "$w" ]; then echo other
else echo missing
fi
"#;

/// The `exec` line a podio wrapper ends with: its byte range, the path before `/.local`, and the sha.
fn exec_line(text: &str) -> Option<(usize, usize, &str, &str)> {
    if !text.starts_with("#!") {
        return None;
    }
    let end = text.trim_end().len();
    let start = text[..end].rfind('\n')? + 1;
    let inner = text[start..end]
        .strip_prefix("exec \"")?
        .strip_suffix("\" \"$@\"")?;
    let (prefix, sha) = inner.rsplit_once(&format!("/{LIB}/podio-"))?;
    let plain = |c: char| !matches!(c, '"' | '`' | '$' | '\\' | '\n');
    let prefix_ok = prefix == "$HOME" || (prefix.starts_with('/') && prefix.chars().all(plain));
    (prefix_ok && valid_sha(sha)).then_some((start, end, prefix, sha))
}

/// What a machine has: its podio folders, of either kind, and what stands at ~/.local/bin/podio.
/// podio's own folders count only with a store or a machine's lists in them: caches, passkeys and
/// security settings lie there on every machine.
struct Found {
    old_folders: Vec<String>,
    own_folders: Vec<String>,
    /// The file at ~/.local/bin/podio, or the one it links to, is text that names a `PODIO_` variable.
    settings: bool,
    dangling: bool,
    /// Where the wrapper is missing: the names of the copies earlier installs kept, newest first.
    backups: Vec<String>,
    /// The newest of them that is a podio wrapper, and its text.
    kept: Option<(String, String)>,
    wrapper: Existing,
}

impl Found {
    fn on(m: &Machine<'_>) -> Result<Found, String> {
        let mut found = Found::read(&m.script(READ_WRAPPER)?);
        for name in &found.backups {
            let text = m.script(&format!("cat \"$HOME/{LIB}/{name}\" || :\n"))?;
            if let Existing::Wrapper { text, .. } = classify(&format!("file\n{text}")) {
                found.kept = Some((name.clone(), text));
                break;
            }
        }
        Ok(found)
    }

    fn read(stdout: &str) -> Found {
        let (facts, wrapper) = stdout.split_once("wrapper\n").unwrap_or(("", stdout));
        let (old_folders, own_folders) = facts
            .lines()
            .filter_map(|l| l.strip_prefix("folder "))
            .map(str::to_string)
            .partition(|d| d.ends_with("/orchestration"));
        Found {
            old_folders,
            own_folders,
            settings: facts.lines().any(|l| l == "settings"),
            dangling: facts.lines().any(|l| l == "dangling"),
            backups: facts
                .lines()
                .filter_map(|l| l.strip_prefix("backup "))
                .filter(|n| {
                    n.strip_prefix("wrapper-")
                        .and_then(|n| n.strip_suffix(".sh"))
                        .is_some_and(|sha| valid_sha(sha) && !sha.starts_with("before-"))
                })
                .map(str::to_string)
                .collect(),
            kept: None,
            wrapper: classify(wrapper),
        }
    }

    /// Why `--init` can't write a wrapper here without guessing.
    fn unclear(&self) -> Option<String> {
        if self.dangling {
            return Some("~/.local/bin/podio links to a file that isn't there, so its settings can't be read. Mount its disk, or remove the link if nothing needs it, and run this again".into());
        }
        if self.settings {
            if matches!(self.wrapper, Existing::Symlink(_)) {
                return Some("~/.local/bin/podio is a link to a script that sets PODIO_ variables. Replace the link with a copy of the file it points to, and run podio install without --init".into());
            }
            return Some(format!(
                "~/.local/bin/podio sets PODIO_ variables, but isn't a wrapper podio can update. Make it UTF-8 text that starts with #! and ends, in place of its own exec line, with\n{}\nThen run podio install without --init: it fills in the version and keeps every other line",
                exec_of("none")
            ));
        }
        if let Some((name, text)) = &self.kept {
            let sets: Vec<&str> = text.lines().filter(|l| l.contains("PODIO_")).collect();
            let sets = if sets.is_empty() {
                String::new()
            } else {
                format!(" It sets:\n{}", sets.join("\n"))
            };
            return Some(format!(
                "podio's last wrapper here is kept as ~/{LIB}/{name}. Copy it back:\nmkdir -p ~/.local/bin\ncp -p ~/{LIB}/{name} ~/.local/bin/podio\nand run podio install without --init. A line added by hand since the last install isn't in it.{sets}"
            ));
        }
        (!self.old_folders.is_empty() && !self.own_folders.is_empty()).then(|| {
            format!(
                "this machine has podio folders of both kinds ({}), and nothing says which it uses. Choose the kind whose folder in ~/.local/share holds your stores. For ~/.local/share/podio, write ~/.local/bin/podio as\n#!/bin/sh\n{}\nFor ~/.local/share/orchestration, put these lines between the two:\n{OLD_EXPORTS}Make the file executable, and run podio install without --init: it fills in the version",
                [self.old_folders.as_slice(), &self.own_folders].concat().join(", "),
                exec_of("none")
            )
        })
    }
}

fn classify(stdout: &str) -> Existing {
    let (kind, rest) = stdout.split_once('\n').unwrap_or((stdout, ""));
    match kind {
        "missing" => Existing::Missing,
        "symlink" => Existing::Symlink(rest.trim().to_string()),
        "file" if rest.contains(char::REPLACEMENT_CHARACTER) => Existing::Foreign,
        "file" if rest.contains("PODIO_SHADOW_PRIMARY") => Existing::Shadow,
        "file" => match exec_line(rest) {
            Some((_, _, _, sha)) => Existing::Wrapper {
                previous: sha.to_string(),
                text: rest.to_string(),
            },
            None => Existing::Foreign,
        },
        _ => Existing::Other,
    }
}

fn wrapper_with(text: &str, sha: &str) -> String {
    let (start, end, prefix, _) = exec_line(text).expect("a classified wrapper has an exec line");
    format!(
        "{}exec \"{prefix}/{LIB}/podio-{sha}\" \"$@\"{}",
        &text[..start],
        &text[end..]
    )
}

fn default_wrapper(sha: &str, old_folders: bool) -> String {
    let exports = if old_folders { OLD_EXPORTS } else { "" };
    format!("#!/bin/sh\n{exports}{}\n", exec_of(sha))
}

fn exec_of(sha: &str) -> String {
    format!("exec \"$HOME/{LIB}/podio-{sha}\" \"$@\"")
}

fn decide(found: Found, sha: &str, init: bool) -> Result<Change, String> {
    let old_folders = !found.old_folders.is_empty();
    let unclear = found.unclear();
    let need_init = |what: &str| match &unclear {
        Some(why) => Err(why.clone()),
        None if init => Ok(()),
        None => Err(format!("{what}; pass --init to replace it")),
    };
    let backup_file = format!("wrapper-before-{sha}.sh");
    match found.wrapper {
        Existing::Wrapper { text, previous } => Ok(Change {
            new_wrapper: wrapper_with(&text, sha),
            backup: Some(format!("wrapper-{previous}.sh")),
            rollback: format!("cp -p ~/{LIB}/wrapper-{previous}.sh ~/.local/bin/podio"),
            previous: Some(previous),
        }),
        Existing::Missing => {
            need_init("~/.local/bin/podio doesn't exist")?;
            Ok(Change {
                previous: None,
                new_wrapper: default_wrapper(sha, old_folders),
                backup: None,
                rollback: "rm ~/.local/bin/podio".into(),
            })
        }
        Existing::Symlink(target) => {
            need_init(&format!(
                "~/.local/bin/podio is a symlink to {target}, not a podio wrapper"
            ))?;
            Ok(Change {
                previous: None,
                new_wrapper: default_wrapper(sha, old_folders),
                backup: None,
                rollback: format!("ln -sfn {} ~/.local/bin/podio", sh_quote(&target)),
            })
        }
        Existing::Foreign => {
            need_init("~/.local/bin/podio is not a podio wrapper")?;
            Ok(Change {
                previous: None,
                new_wrapper: default_wrapper(sha, old_folders),
                rollback: format!("cp -p ~/{LIB}/{backup_file} ~/.local/bin/podio"),
                backup: Some(backup_file),
            })
        }
        Existing::Shadow => Err(
            "~/.local/bin/podio is the shadow wrapper; its candidate is set by scripts/shadow_install.sh"
                .into(),
        ),
        Existing::Other => Err("~/.local/bin/podio is neither a file nor a symlink".into()),
    }
}

fn commit_script(bin: &Binary, c: &Change) -> String {
    let previous = c
        .previous
        .as_deref()
        .map_or("none".to_string(), |p| format!("podio-{p}"));
    let line = format!("{previous} -> podio-{}: {}", bin.sha, c.rollback);
    format!(
        r#"set -eu
lib="$HOME/{LIB}"; bin="$HOME/.local/bin"
sha={sha}; sum={sum}; backup={backup}; line={line}; new={new}
part="$lib/.podio-$sha.part"
if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$part" | cut -d' ' -f1); else got=$(shasum -a 256 "$part" | cut -d' ' -f1); fi
if [ "$got" != "$sum" ]; then rm -f "$part"; echo "checksum mismatch: sent $sum, far side has $got" >&2; exit 3; fi
chmod 755 "$part"
mv -f "$part" "$lib/podio-$sha"
[ -z "$backup" ] || cp -p "$bin/podio" "$lib/$backup"
printf '%s' "$new" > "$bin/.podio.new"
chmod 755 "$bin/.podio.new"
mv -f "$bin/.podio.new" "$bin/podio"
printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$line" >> "$lib/ROLLBACK"
"#,
        sha = sh_quote(&bin.sha),
        sum = sh_quote(&bin.sum),
        backup = sh_quote(c.backup.as_deref().unwrap_or("")),
        line = sh_quote(&line),
        new = sh_quote(&c.new_wrapper),
    )
}

fn plan_lines(bin: &Binary, c: &Change, old_folders: &[String]) -> Vec<String> {
    let mut plan = vec![
        format!(
            "copy {} ({} bytes, sha256 {}) to ~/{LIB}/podio-{}",
            bin.path.display(),
            bin.bytes,
            bin.sum,
            bin.sha
        ),
        "verify its sha256 on the machine, chmod 755, rename into place".to_string(),
    ];
    if let Some(b) = &c.backup {
        plan.push(format!("back up ~/.local/bin/podio to ~/{LIB}/{b}"));
    }
    plan.push(format!(
        "rewrite ~/.local/bin/podio to exec ~/{LIB}/podio-{}",
        bin.sha
    ));
    if c.previous.is_none() && !old_folders.is_empty() {
        plan.push(format!(
            "point it at the folders this machine has: {}",
            old_folders.join(", ")
        ));
    }
    plan.push(format!("append to ~/{LIB}/ROLLBACK: {}", c.rollback));
    plan.push("run ~/.local/bin/podio --version".to_string());
    plan
}

fn report(host: &str, ok: bool, bin: &Binary, c: Option<&Change>, error: Option<&str>) -> Value {
    let mut v = json!({
        "host": host,
        "ok": ok,
        "sha": bin.sha,
        "previous": c.and_then(|c| c.previous.clone()),
        "rollback": c.filter(|_| ok).map(|c| c.rollback.clone()),
    });
    if let Some(e) = error {
        v["error"] = json!(e);
    }
    v
}

fn target_of(host: &Value) -> Result<Target, String> {
    let local = match host.get("local") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) | None => false,
        Some(other) => !matches!(other, Value::String(s) if s.is_empty()),
    };
    if local {
        return Ok(Target::Here);
    }
    match host.get("ssh").and_then(Value::as_str) {
        Some(h) if !h.is_empty() && !h.starts_with('-') => Ok(Target::Far(h.to_string())),
        other => Err(format!("ssh host {:?}: not a host", other.unwrap_or(""))),
    }
}

fn install_host(sys: &dyn Sys, host: &Value, bin: &Binary, a: &Args, limits: Limits) -> Value {
    let name = host
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("?")
        .to_string();
    let fail = |c: Option<&Change>, e: &str| report(&name, false, bin, c, Some(e));
    let target = match target_of(host) {
        Ok(t) => t,
        Err(e) => return fail(None, &e),
    };
    let m = Machine {
        sys,
        target,
        limits,
    };
    let found = match Found::on(&m) {
        Ok(f) => f,
        Err(e) => return fail(None, &e),
    };
    let old_folders = found.old_folders.clone();
    let change = match decide(found, &bin.sha, a.init) {
        Ok(c) => c,
        Err(e) => return fail(None, &e),
    };
    let restored = change.previous.is_none() && !old_folders.is_empty();
    let done = || {
        let mut v = report(&name, true, bin, Some(&change), None);
        if restored {
            v["note"] = json!(NO_KIT);
        }
        v
    };
    if a.dry_run {
        let mut v = done();
        v["dry_run"] = json!(true);
        v["plan"] = json!(plan_lines(bin, &change, &old_folders));
        return v;
    }
    let part = format!("{LIB}/.podio-{}.part", bin.sha);
    let steps = || -> Result<String, String> {
        m.script(&format!(
            "set -eu\nmkdir -p \"$HOME/{LIB}\" \"$HOME/.local/bin\"\nrm -f \"$HOME/{part}\"\n"
        ))?;
        m.put(&bin.path, &part)?;
        m.script(&commit_script(bin, &change))?;
        m.script("exec \"$HOME/.local/bin/podio\" --version </dev/null\n")
    };
    match steps() {
        Err(e) => fail(Some(&change), &e),
        Ok(version) => {
            let version = version.trim().to_string();
            let mut v = done();
            if !version.contains(&bin.sha) {
                v["ok"] = json!(false);
                v["error"] = json!(format!(
                    "installed, but ~/.local/bin/podio --version says {:?}",
                    tail(&version, 120)
                ));
            }
            v["version"] = json!(version);
            v
        }
    }
}

pub(super) fn run(sys: &dyn Sys, ctx: &Ctx, a: &Args) -> Result<(), Exit> {
    let bin = resolve_binary(sys, a)?;
    let mut hosts = super::hosts_or_here()?;
    if !a.hosts.is_empty() {
        let names = |h: &Value| {
            ["name", "ssh"]
                .iter()
                .filter_map(|k| h.get(*k).and_then(Value::as_str).map(str::to_string))
                .collect::<Vec<_>>()
        };
        for want in &a.hosts {
            if !hosts.iter().any(|h| names(h).contains(want)) {
                return Err(format!("no host {want:?} in the hosts file").into());
            }
        }
        hosts.retain(|h| names(h).iter().any(|n| a.hosts.contains(n)));
    }
    if hosts.is_empty() {
        return Err("the hosts file lists no machines".into());
    }
    let limits = Limits {
        connect: super::seconds(ctx, "hosts.connect_timeout"),
        step: super::seconds(ctx, "install.timeout"),
    };
    let reports: Vec<Value> = std::thread::scope(|s| {
        let bin = &bin;
        let handles: Vec<_> = hosts
            .iter()
            .map(|h| s.spawn(move || install_host(sys, h, bin, a, limits)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("an install thread doesn't panic"))
            .collect()
    });
    let mut failed = false;
    for r in &reports {
        out(r);
        if let Some(why) = r["error"].as_str().or(r["note"].as_str()) {
            let plain = |c: char| if c.is_control() && c != '\n' { ' ' } else { c };
            let why: String = why.chars().map(plain).collect();
            eprintln!("{}: {why}", r["host"].as_str().unwrap_or("?"));
        }
        failed |= r["ok"] != json!(true);
    }
    if failed {
        return Err(Exit {
            code: 1,
            message: None,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRAPPER: &str = "#!/bin/sh\nexport PODIO_FALLBACK=/x/y\nexport  A=\"$HOME/a\"   \nexec \"$HOME/.local/lib/podio/podio-86fe364\" \"$@\"\n";

    #[test]
    fn only_the_exec_line_is_replaced() {
        let Existing::Wrapper { text, previous } = classify(&format!("file\n{WRAPPER}")) else {
            panic!("a podio wrapper");
        };
        assert_eq!(previous, "86fe364");
        assert_eq!(
            wrapper_with(&text, "abc1234"),
            WRAPPER.replace("86fe364", "abc1234")
        );
    }

    #[test]
    fn an_absolute_exec_path_and_a_missing_final_newline_are_kept() {
        let text = "#!/bin/sh\nexport A=1\nexec \"/home/u/.local/lib/podio/podio-aaa1111\" \"$@\"";
        let Existing::Wrapper { text, .. } = classify(&format!("file\n{text}")) else {
            panic!("a podio wrapper");
        };
        assert_eq!(
            wrapper_with(&text, "bbb2222"),
            "#!/bin/sh\nexport A=1\nexec \"/home/u/.local/lib/podio/podio-bbb2222\" \"$@\""
        );
    }

    #[test]
    fn what_is_not_a_plain_wrapper_is_not_taken_for_one() {
        for text in [
            "#!/bin/sh\nexec /usr/bin/other \"$@\"\n",
            "#!/bin/sh\nexec \"$HOME/.local/lib/podio/podio-abc\" \"$@\"\necho after\n",
            "exec \"$HOME/.local/lib/podio/podio-abc\" \"$@\"\n",
            "#!/bin/sh\nexec \"$HOME/.local/lib/podio/podio-a b\" \"$@\"\n",
        ] {
            assert_eq!(
                classify(&format!("file\n{text}")),
                Existing::Foreign,
                "{text}"
            );
        }
        assert_eq!(
            classify("file\n#!/bin/sh\nexport PODIO_SHADOW_PRIMARY=x\nexec \"$HOME/.local/lib/podio/podio-abc\" \"$@\"\n"),
            Existing::Shadow
        );
    }

    #[test]
    fn the_build_sha_is_read_from_version_output() {
        assert_eq!(
            parse_version("podio 0.1.0 (abc1234)\n").as_deref(),
            Some("abc1234")
        );
        assert_eq!(parse_version("podio 0.1.0 (unknown)\n"), None);
        assert_eq!(parse_version("podio 0.1.0\n"), None);
    }
}
