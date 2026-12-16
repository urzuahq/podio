use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::exec::{Call, Sys};
use super::{home, Exit};
use crate::scope::Ctx;

pub(crate) const TIERS: &[&str] = &["central", "domain", "deploy", "host"];

#[derive(Default)]
struct Report {
    checks: Vec<Value>,
    notes: Vec<Value>,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool, fix: &str) {
        let mut c = Map::new();
        c.insert("check".into(), json!(name));
        c.insert("ok".into(), json!(ok));
        if !ok && !fix.is_empty() {
            c.insert("fix".into(), json!(fix));
        }
        self.checks.push(Value::Object(c));
    }
}

fn have(binary: &str) -> bool {
    super::which(binary, &[&format!(".local/bin/{binary}")]).is_some()
}

/// Whether every `{{` in `text` is closed: the prompt's placeholders can be read.
pub(crate) fn balanced(text: &str) -> bool {
    let mut depth = 0usize;
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("{{") {
            depth += 1;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("}}") {
            depth = depth.saturating_sub(1);
            rest = r;
        } else {
            let n = rest.chars().next().map_or(1, char::len_utf8);
            rest = &rest[n..];
        }
    }
    depth == 0
}

/// A tier's prompt as launch assembles it parses: the tier, central's default profile, and the
/// common rules.
fn tier_parses(kit: &Path, tier: &str) -> bool {
    let mut parts = vec![kit.join(format!("{tier}.md"))];
    if tier == "central" {
        parts.push(kit.join("prompt-profiles/code.md"));
    }
    parts.push(kit.join("common.md"));
    let mut text = String::new();
    for p in parts {
        match std::fs::read_to_string(p) {
            Ok(t) => text.push_str(&t),
            Err(_) => return false,
        }
    }
    balanced(&text)
}

fn registers_cell(file: &Path) -> bool {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|d| d.get("mcpServers").and_then(|m| m.get("cell")).is_some())
}

fn serving(port: u64) -> bool {
    let Ok(port) = u16::try_from(port) else {
        return false;
    };
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(1),
    )
    .is_ok()
}

fn page_port(dir: &Path) -> Option<u64> {
    std::fs::read_to_string(dir.join(".orch.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|d| d.get("port").and_then(Value::as_u64))
        .filter(|p| *p > 0)
}

/// Each skill, framework or kit override, loads, and every command its `commands` names exists in this binary.
fn skills(r: &mut Report) {
    use clap::CommandFactory;
    let root = crate::Cli::command();
    let names = match crate::skill::kit_names() {
        Ok(n) => n,
        Err(e) => {
            r.check("kit skills readable", false, &e);
            return;
        }
    };
    for name in names {
        match crate::skill::from_kit(&name) {
            Ok(s) => {
                let missing = crate::skill::missing_commands(&root, &s.commands());
                r.check(
                    &format!("skill {name} names only podio commands"),
                    missing.is_empty(),
                    &format!("no such podio command: {}", missing.join(", ")),
                );
            }
            Err(e) => r.check(&format!("skill {name} loads"), false, &e),
        }
    }
}

/// The kit's files for each skill a scope pins hash to the pin, and the pin's snapshot is there.
fn skill_pins(r: &mut Report, dir: &Path, scope: &str, meta: &Map<String, Value>) {
    let Some(pins) = meta.get("skills").and_then(Value::as_object) else {
        return;
    };
    for (name, entry) in pins {
        let Some(raw) = entry.get("pin") else {
            continue;
        };
        let Some((v, hash)) = crate::skill::pin_of(meta, name) else {
            r.check(
                &format!("skill {name} in {scope} has a well-formed pin"),
                false,
                &format!("skills.{name}.pin is {raw}, not {{version, hash}}: podio skill update {name} --scope {scope}"),
            );
            continue;
        };
        let kit = crate::skill::from_kit(name);
        let fix = match &kit {
            Ok(s) if s.files_hash() == hash => String::new(),
            Ok(s) => format!(
                "the {name} skill is v{} but {scope} pins v{v}: podio skill update {name} --scope {scope}, or restore its files",
                s.version
            ),
            Err(e) => e.clone(),
        };
        r.check(
            &format!("skill {name} in {scope} matches its pin v{v}"),
            fix.is_empty(),
            &fix,
        );
        let snap = dir.join("skills").join(name).join(&hash);
        r.check(
            &format!("skill {name} in {scope} has its pinned snapshot"),
            crate::skill::load(&snap, name).is_ok_and(|s| s.files_hash() == hash),
            &format!("{} is missing or changed", snap.display()),
        );
    }
}

pub(super) fn run(sys: &dyn Sys, _ctx: &Ctx) -> Result<(), Exit> {
    let home = home()?;
    let mut r = Report::default();
    r.check(
        "t3 CLI",
        have("t3") || home.join(".t3/bin/t3").exists(),
        "install T3 Code",
    );
    let gh = super::which("gh", &[]).is_some()
        && sys
            .run(&Call::new(&["gh", "auth", "status"]))
            .is_ok_and(|x| x.ok());
    r.check("gh signed in", gh, "gh auth login");
    let node = super::which("node", &[]).is_some()
        || std::fs::read_dir(home.join(".nvm/versions/node"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().join("bin/node").exists());
    r.check("node (for the exec tool)", node, "install node");
    if !have("devbox-serve") {
        r.notes.push(json!(
            "no devbox-serve here: status pages on this machine won't be reachable from other devices"
        ));
    }
    let kit = super::kit_dir()?;
    r.check(
        "kit found",
        kit.join("common.md").exists(),
        &format!(
            "set PODIO_KIT to the kit folder, or link it at {}",
            kit.display()
        ),
    );
    let root = crate::paths::state_root()?;
    if crate::relay::spool_root().is_ok_and(|s| s.exists()) {
        let mut stray: Vec<String> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("state.db"))
            .filter(|p| p.exists())
            .map(|p| p.display().to_string())
            .collect();
        stray.sort();
        r.check(
            "relayed to central (no local store)",
            stray.is_empty(),
            &format!(
                "move {} aside: a local store stops this machine relaying that scope to central",
                stray.join(", ")
            ),
        );
    } else {
        let hosts = super::hosts_file()?;
        r.check(
            "hosts.json",
            hosts.exists(),
            &format!("copy hosts.example.json to {}", hosts.display()),
        );
    }
    let mut configs = vec![home.join(".claude")];
    let mut others: Vec<_> = std::fs::read_dir(&home)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".claude-"))
        })
        .collect();
    others.sort();
    configs.extend(others);
    for cfg in configs {
        let name = cfg
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let is_link = cfg
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink());
        if cfg.is_dir() && !is_link && !["bak", "backup", ".lock"].iter().any(|x| name.contains(x))
        {
            r.check(
                &format!("exec tool registered in {name}"),
                registers_cell(&cfg.join(".claude.json")),
                "run install.sh",
            );
        }
    }
    for tier in TIERS {
        r.check(
            &format!("prompt {tier}.md parses"),
            tier_parses(&kit, tier),
            "",
        );
    }
    skills(&mut r);
    let mut dirs: Vec<_> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for d in &dirs {
        if let Some(port) = page_port(d) {
            let name = d.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            r.check(
                &format!("status page {name} is serving on {port}"),
                serving(port),
                &format!("podio status init {name}"),
            );
        }
    }
    let file = crate::paths::state_file().unwrap_or_else(|_| "state.db".into());
    for d in &dirs {
        let Some(scope) = d.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let path = d.join(&file);
        if !path.exists() {
            continue;
        }
        let Ok(st) = podio_state::Store::open_read_only(path, scope).and_then(|s| s.read()) else {
            continue;
        };
        skill_pins(&mut r, d, scope, &st.meta);
        for (key, what) in [
            ("notify.skill", "notifications won't say how to send"),
            ("publish.skill", "`podio publish` has no default skill"),
        ] {
            let unset =
                crate::settings::resolve(key, None, &st.meta).is_ok_and(|v| v.value.is_null());
            if unset {
                r.notes.push(json!(format!(
                    "{key} isn't set in {scope}: {what}; podio config {key}=<skill>"
                )));
            }
        }
        let orphans = crate::records::derive::unrecorded_merge_cards(&st);
        let urls: Vec<String> = orphans.into_iter().map(|(_, u)| u).collect();
        r.check(
            &format!("merge cards in {scope} have their PR recorded"),
            urls.is_empty(),
            &format!(
                "podio pr add <url> --garita - --scope {scope}, or the owning domain re-runs `podio ready <url>@<head>`, for: {}",
                urls.join(", ")
            ),
        );
    }
    merge_credential(sys, &mut r, &dirs, &file);
    decision_tools(sys, &mut r);
    let failed: Vec<Value> = r
        .checks
        .iter()
        .filter(|c| c["ok"] == json!(false))
        .cloned()
        .collect();
    let passed = r.checks.len() - failed.len();
    let ok = failed.is_empty();
    println!(
        "{}",
        crate::messages::pretty(
            &json!({"ok": ok, "failed": failed, "passed": passed, "notes": r.notes})
        )
    );
    if ok {
        Ok(())
    } else {
        Err(Exit {
            code: 1,
            message: None,
        })
    }
}

/// The page's files that hold or govern the merging credential's use: whoever can write them can
/// sign in, open a step-up window or loosen a security setting without the person.
const PAGE_FILES: [&str; 3] = ["passkeys.json", "page-sessions.json", "security.json"];

/// What lets the user running this command (an agent's user) act as the merging GitHub login
/// without the page, by spec/page.md's guarantee ("Agents on an untrusted box"):
/// - the page server runs as this same user, so the credential it merges with is this user's;
/// - this user's `gh` is signed in as a login the page approves and merges as (`github_logins`);
/// - this user owns the page's passkeys, sessions or security settings.
fn seal_problems(
    my_uid: u32,
    page_uids: &[u32],
    my_login: Option<&str>,
    merging: &[String],
    owned: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    if page_uids.contains(&my_uid) {
        out.push(format!(
            "the status page runs as this user (uid {my_uid}): its merging GitHub credential is this user's, so any agent running as this user can merge, approve and change protection without the page"
        ));
    }
    if let Some(l) = my_login.filter(|l| merging.iter().any(|m| m.eq_ignore_ascii_case(l))) {
        out.push(format!(
            "this user's gh is signed in as {l}, a login the page merges and approves as: agents here can use it directly"
        ));
    }
    if !owned.is_empty() {
        out.push(format!(
            "this user owns the page's {}: an agent could plant a session or a step-up window, or loosen a setting",
            owned.join(", ")
        ));
    }
    out
}

/// The uids of running `podio serve` processes, from /proc.
fn page_uids() -> Vec<u32> {
    let mut uids = Vec::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(cmd) = std::fs::read(e.path().join("cmdline")) else {
            continue;
        };
        let args: Vec<&[u8]> = cmd.split(|b| *b == 0).collect();
        let podio = args
            .first()
            .and_then(|a| std::str::from_utf8(a).ok())
            .and_then(|a| a.rsplit('/').next())
            .is_some_and(|n| n == "podio" || n.starts_with("podio-"));
        if !podio || !args.iter().any(|a| *a == b"serve") {
            continue;
        }
        if let Ok(m) = std::fs::metadata(e.path()) {
            uids.push(std::os::unix::fs::MetadataExt::uid(&m));
        }
    }
    uids.sort_unstable();
    uids.dedup();
    uids
}

/// Checks that the merging GitHub credential is out of this user's reach (spec/page.md, Agents
/// on an untrusted box). Run as the agents' user, a failure is critical.
fn merge_credential(sys: &dyn Sys, r: &mut Report, dirs: &[std::path::PathBuf], file: &str) {
    // SAFETY: getuid has no preconditions and cannot fail.
    let my_uid = unsafe { libc::getuid() };
    let my_login = sys
        .run(&Call::new(&["gh", "api", "user", "--jq", ".login"]))
        .ok()
        .filter(super::exec::Ran::ok)
        .map(|x| x.stdout.trim().to_string())
        .filter(|l| !l.is_empty());
    let mut merging: Vec<String> = Vec::new();
    for d in dirs {
        let Some(scope) = d.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let path = d.join(file);
        let Ok(st) = podio_state::Store::open_read_only(path, scope).and_then(|s| s.read()) else {
            continue;
        };
        if let Some(m) = st.meta.get("github_logins").and_then(Value::as_object) {
            merging.extend(m.values().filter_map(Value::as_str).map(str::to_string));
        }
    }
    let owned: Vec<String> = super::config_dir()
        .map(|dir| {
            PAGE_FILES
                .iter()
                .map(|f| dir.join(f))
                .filter(|p| {
                    std::fs::metadata(p)
                        .is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == my_uid)
                })
                .map(|p| p.display().to_string())
                .collect()
        })
        .unwrap_or_default();
    let problems = seal_problems(my_uid, &page_uids(), my_login.as_deref(), &merging, &owned);
    let ok = problems.is_empty();
    r.check(
        "merging GitHub credential sealed from this user (critical)",
        ok,
        &if ok {
            String::new()
        } else {
            format!(
                "{}. Run the page as its own Unix user holding the merging credential (MILE-8), give agents a GitHub identity that can't merge or approve, and revoke the exposed token; see spec/page.md, Agents on an untrusted box",
                problems.join("; ")
            )
        },
    );
}

/// The first of `path` and its ancestors this user may write (so may replace `path`), if any.
fn writable_on_the_way(
    path: &std::path::Path,
    can_write: &dyn Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    path.ancestors()
        .find(|p| !p.as_os_str().is_empty() && can_write(p))
        .map(std::path::Path::to_path_buf)
}

fn can_write(p: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path that outlives the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// The tools whose answers decide merges and Apply cards (podio, urzua and the Apply judge,
/// `dak`), each with the path or directory on the way that this user could replace.
fn tools_problems(
    tools: &[(&str, Option<std::path::PathBuf>)],
    can_write: &dyn Fn(&std::path::Path) -> bool,
) -> Vec<String> {
    tools
        .iter()
        .filter_map(|(name, path)| {
            let path = path.as_ref()?;
            let real = path.canonicalize().unwrap_or_else(|_| path.clone());
            let w = writable_on_the_way(&real, can_write)
                .or_else(|| writable_on_the_way(path, can_write))?;
            Some(format!(
                "{name} ({}) can be replaced by this user through {}",
                real.display(),
                w.display()
            ))
        })
        .collect()
}

/// Checks that an agent's user can't choose a verdict by replacing a decision tool, and can't
/// become another user without a password (spec/page.md, Agents on an untrusted box).
fn decision_tools(sys: &dyn Sys, r: &mut Report) {
    let sudo = sys
        .run(&Call::new(&["sudo", "-n", "true"]))
        .is_ok_and(|x| x.ok());
    r.check(
        "no passwordless sudo for this user (critical)",
        !sudo,
        "this user can run sudo without a password, so it can read or become the page's user: remove NOPASSWD for it",
    );
    let exe = std::env::current_exe().ok();
    let tools = [
        ("podio", exe),
        ("urzua", super::which("urzua", &[])),
        ("dak", super::which("dak", &[])),
    ];
    let problems = tools_problems(&tools, &can_write);
    r.check(
        "decision tools sealed from this user (critical)",
        problems.is_empty(),
        &format!(
            "{}. Install podio, urzua and the Apply judge root-owned for the page (podio page install --print); see spec/page.md, Agents on an untrusted box",
            problems.join("; ")
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decision_tool_is_sealed_only_when_nothing_on_its_path_is_writable() {
        let mine = |p: &std::path::Path| p.starts_with("/home/agent");
        let tools = [
            (
                "podio",
                Some(std::path::PathBuf::from("/usr/local/lib/podio/podio-abc")),
            ),
            (
                "urzua",
                Some(std::path::PathBuf::from("/home/agent/.local/bin/urzua")),
            ),
            ("dak", None),
        ];
        let p = tools_problems(&tools, &mine);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].starts_with("urzua"), "{p:?}");
        // A root-owned file in a directory this user can write is not sealed either.
        let dir_mine = |p: &std::path::Path| p == std::path::Path::new("/opt/tools");
        let p = tools_problems(&[("dak", Some("/opt/tools/dak".into()))], &dir_mine);
        assert!(p[0].contains("/opt/tools"), "{p:?}");
        assert!(tools_problems(&[("podio", Some("/usr/bin/podio".into()))], &|_| false).is_empty());
    }

    #[test]
    fn the_merge_credential_is_sealed_only_when_no_path_reaches_it() {
        let merging = vec!["Person".to_string()];
        // Sealed: the page runs as another user, this user's gh is the agents' own identity, and
        // the page's files are not this user's.
        assert!(seal_problems(1000, &[998], Some("urzuahq-agents"), &merging, &[]).is_empty());
        assert!(seal_problems(1000, &[], None, &merging, &[]).is_empty());
        // Each way in is reported.
        let page_here = seal_problems(1000, &[998, 1000], Some("urzuahq-agents"), &merging, &[]);
        assert_eq!(page_here.len(), 1);
        assert!(page_here[0].contains("runs as this user"));
        let gh_is_person = seal_problems(1000, &[998], Some("person"), &merging, &[]);
        assert!(
            gh_is_person[0].contains("signed in as person"),
            "{gh_is_person:?}"
        );
        let files = seal_problems(
            1000,
            &[998],
            None,
            &merging,
            &["/h/.config/podio/passkeys.json".into()],
        );
        assert!(files[0].contains("passkeys.json"));
        // Today's devbox: all three.
        assert_eq!(
            seal_problems(1000, &[1000], Some("Person"), &merging, &["x".into()]).len(),
            3
        );
    }

    #[test]
    fn braces_balance_as_the_prompt_scanner_reads_them() {
        assert!(balanced("a {{X: y}} b {{IF Z: {{W}} }}"));
        assert!(!balanced("a {{X"));
        assert!(balanced("no slots, é"));
    }
}
