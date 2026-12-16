//! Whether this machine keeps the page's merging GitHub login and its decision tools out of the
//! agents' reach (spec/page.md, Agents on an untrusted box). Run as an agents' user by
//! `podio doctor`. Every check passes only on positive evidence: anything it can't verify fails.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::exec::{Call, Sys};

/// The root-owned record of the isolated page install, written by `podio page install`'s script.
pub(crate) const INSTALL_FILE: &str = "/etc/podio-page/page.json";

/// Groups whose members can become root without a password.
const ROOT_GROUPS: [&str; 6] = ["docker", "lxd", "incus", "libvirt", "disk", "root"];

/// What the install script recorded: the page's user, its home and config folder, the ports it
/// serves, the tools it runs and the GitHub logins it merges as.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Install {
    pub user: String,
    pub uid: u32,
    pub home: PathBuf,
    pub config_dir: PathBuf,
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default)]
    pub tools: BTreeMap<String, PathBuf>,
    #[serde(default)]
    pub merging_logins: Vec<String>,
}

/// What a check needs to know about this machine, as this user sees it.
pub(crate) trait Probe {
    fn uid(&self) -> u32;
    fn groups(&self) -> Vec<String>;
    fn can_write(&self, p: &Path) -> bool;
    /// The owner's uid, or None when the path doesn't exist or can't be read.
    fn owner(&self, p: &Path) -> Option<u32>;
    /// The uid that owns the socket listening on `port`, if one does.
    fn listener(&self, port: u16) -> Option<u32>;
    /// This user's GitHub identity as gh (and git through it) would use it.
    fn gh_login(&self) -> Result<String, String>;
    /// Whether this user can run anything through sudo without a password.
    fn sudo_nopasswd(&self) -> bool;
}

/// The page's files whose owner can sign in, open a step-up window or loosen a setting.
const PAGE_FILES: [&str; 3] = ["passkeys.json", "page-sessions.json", "security.json"];
/// Tools every isolated page must have.
const REQUIRED_TOOLS: [&str; 2] = ["podio", "urzua"];

/// The first of `path` and its ancestors this user may write, so could replace `path` through.
fn writable_on_the_way(path: &Path, probe: &dyn Probe) -> Option<PathBuf> {
    path.ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .find(|p| probe.can_write(p))
        .map(Path::to_path_buf)
}

/// The findings, as (check, problems): an empty list passes the check.
pub(crate) fn findings(
    install: Result<&Install, &str>,
    github_logins: &[String],
    probe: &dyn Probe,
) -> Vec<(&'static str, Vec<String>)> {
    let mut page = Vec::new();
    let mut cred = Vec::new();
    let mut tools = Vec::new();
    let mut root = Vec::new();
    let mut merging: Vec<String> = github_logins.to_vec();
    match install {
        Err(why) => {
            page.push(format!("no isolated page install recorded: {why}"));
            cred.push("with no install record, the page's files can't be located".into());
            tools.push("with no install record, the page's tools can't be located".into());
        }
        Ok(i) => {
            merging.extend(i.merging_logins.iter().cloned());
            if probe.uid() == i.uid {
                page.push(format!("this user is the page's user, {}", i.user));
            }
            if i.ports.is_empty() {
                page.push("the install records no page ports".into());
            }
            for port in &i.ports {
                match probe.listener(*port) {
                    Some(u) if u == i.uid => {}
                    Some(u) => page.push(format!(
                        "port {port} is served by uid {u}, not the page's user {} (uid {})",
                        i.user, i.uid
                    )),
                    None => page.push(format!("nothing listens on page port {port}")),
                }
            }
            let mut paths = vec![i.home.clone(), i.config_dir.clone()];
            paths.extend(PAGE_FILES.iter().map(|f| i.config_dir.join(f)));
            for p in paths {
                if let Some(w) = writable_on_the_way(&p, probe) {
                    cred.push(format!(
                        "{} can be changed through {}",
                        p.display(),
                        w.display()
                    ));
                }
            }
            for name in REQUIRED_TOOLS {
                if !i.tools.contains_key(name) {
                    tools.push(format!("the install records no {name}"));
                }
            }
            for (name, p) in &i.tools {
                match probe.owner(p) {
                    Some(0) => {}
                    Some(u) => tools.push(format!(
                        "{name} ({}) is owned by uid {u}, not root",
                        p.display()
                    )),
                    None => {
                        tools.push(format!("{name} ({}) is missing or unreadable", p.display()));
                    }
                }
                if let Some(w) = writable_on_the_way(p, probe) {
                    tools.push(format!(
                        "{name} ({}) can be replaced through {}",
                        p.display(),
                        w.display()
                    ));
                }
            }
        }
    }
    if merging.is_empty() {
        cred.push(
            "no merging GitHub login is recorded, so this user's identity can't be compared".into(),
        );
    }
    match probe.gh_login() {
        Ok(l) if merging.iter().any(|m| m.eq_ignore_ascii_case(&l)) => cred.push(format!(
            "this user's gh is signed in as {l}, a login the page merges and approves as"
        )),
        Ok(_) => {}
        Err(e) => cred.push(format!(
            "this user's GitHub identity can't be verified: {e}"
        )),
    }
    if probe.sudo_nopasswd() {
        root.push("this user has passwordless sudo".into());
    }
    for g in probe.groups() {
        if ROOT_GROUPS.contains(&g.as_str()) {
            root.push(format!("this user is in group {g}, which can become root"));
        }
    }
    vec![
        ("page runs isolated as its own user (critical)", page),
        (
            "merging GitHub credential sealed from this user (critical)",
            cred,
        ),
        ("decision tools sealed from this user (critical)", tools),
        (
            "no way to root or the page's user from this user (critical)",
            root,
        ),
    ]
}

/// Reads the install record.
fn read_install() -> Result<Install, String> {
    let path = std::env::var_os("PODIO_PAGE_INSTALL")
        .map_or_else(|| PathBuf::from(INSTALL_FILE), PathBuf::from);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// This machine as this user sees it.
struct Live<'a> {
    sys: &'a dyn Sys,
}

impl Probe for Live<'_> {
    fn uid(&self) -> u32 {
        // SAFETY: getuid has no preconditions and cannot fail.
        unsafe { libc::getuid() }
    }

    fn groups(&self) -> Vec<String> {
        self.sys
            .run(&Call::new(&["id", "-Gn"]))
            .ok()
            .filter(super::exec::Ran::ok)
            .map(|r| r.stdout.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    }

    fn can_write(&self, p: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c` is a valid NUL-terminated path that outlives the call.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }

    fn owner(&self, p: &Path) -> Option<u32> {
        std::fs::metadata(p)
            .ok()
            .map(|m| std::os::unix::fs::MetadataExt::uid(&m))
    }

    fn listener(&self, port: u16) -> Option<u32> {
        ["/proc/net/tcp", "/proc/net/tcp6"]
            .iter()
            .filter_map(|f| std::fs::read_to_string(f).ok())
            .find_map(|t| listener_in(&t, port))
    }

    fn gh_login(&self) -> Result<String, String> {
        let r = self
            .sys
            .run(&Call::new(&["gh", "api", "user", "--jq", ".login"]))
            .map_err(|e| format!("gh didn't run: {e:?}"))?;
        let login = r.stdout.trim().to_string();
        if r.ok() && !login.is_empty() {
            Ok(login)
        } else {
            Err(format!("gh api user failed: {}", r.stderr.trim()))
        }
    }

    fn sudo_nopasswd(&self) -> bool {
        let ok = |args: &[&str]| {
            self.sys
                .run(&Call::new(args))
                .ok()
                .filter(super::exec::Ran::ok)
        };
        ok(&["sudo", "-n", "true"]).is_some()
            || ok(&["sudo", "-n", "-l"]).is_some_and(|r| r.stdout.contains("NOPASSWD"))
    }
}

/// The uid owning the socket in state LISTEN on `port`, from a /proc/net/tcp table.
fn listener_in(table: &str, port: u16) -> Option<u32> {
    table.lines().skip(1).find_map(|ln| {
        let f: Vec<&str> = ln.split_whitespace().collect();
        let local = f.get(1)?;
        let p = u16::from_str_radix(local.rsplit(':').next()?, 16).ok()?;
        (p == port && f.get(3) == Some(&"0A")).then(|| f.get(7)?.parse().ok())?
    })
}

/// Adds the seal checks to doctor's report. `dirs` and `file` find the scope stores, for their
/// `github_logins`.
pub(super) fn checks(
    sys: &dyn Sys,
    dirs: &[PathBuf],
    file: &str,
    add: &mut dyn FnMut(&str, bool, &str),
) {
    let mut github_logins = Vec::new();
    for d in dirs {
        let Some(scope) = d.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(st) = podio_state::Store::open_read_only(d.join(file), scope).and_then(|s| s.read())
        else {
            continue;
        };
        if let Some(m) = st.meta.get("github_logins").and_then(Value::as_object) {
            github_logins.extend(m.values().filter_map(Value::as_str).map(str::to_string));
        }
    }
    let install = read_install();
    let probe = Live { sys };
    for (name, problems) in findings(
        install.as_ref().map_err(String::as_str),
        &github_logins,
        &probe,
    ) {
        let fix = if problems.is_empty() {
            String::new()
        } else {
            format!(
                "{}. See spec/page.md, Agents on an untrusted box",
                problems.join("; ")
            )
        };
        add(name, problems.is_empty(), &fix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine where the agents' user is uid 1000 and writes only under /home/agent.
    struct Fake {
        uid: u32,
        groups: Vec<String>,
        owners: BTreeMap<PathBuf, u32>,
        listeners: BTreeMap<u16, u32>,
        gh: Result<String, String>,
        sudo: bool,
    }

    impl Probe for Fake {
        fn uid(&self) -> u32 {
            self.uid
        }
        fn groups(&self) -> Vec<String> {
            self.groups.clone()
        }
        fn can_write(&self, p: &Path) -> bool {
            p.starts_with("/home/agent")
        }
        fn owner(&self, p: &Path) -> Option<u32> {
            self.owners.get(p).copied()
        }
        fn listener(&self, port: u16) -> Option<u32> {
            self.listeners.get(&port).copied()
        }
        fn gh_login(&self) -> Result<String, String> {
            self.gh.clone()
        }
        fn sudo_nopasswd(&self) -> bool {
            self.sudo
        }
    }

    fn sealed() -> (Install, Fake) {
        let install = Install {
            user: "podio-page".into(),
            uid: 998,
            home: "/var/lib/podio-page".into(),
            config_dir: "/var/lib/podio-page/config".into(),
            ports: vec![8782],
            tools: [
                (
                    "podio".to_string(),
                    PathBuf::from("/usr/local/lib/podio/podio-abc"),
                ),
                ("urzua".to_string(), PathBuf::from("/usr/local/bin/urzua")),
                ("dak".to_string(), PathBuf::from("/usr/local/bin/dak")),
            ]
            .into(),
            merging_logins: vec!["Person".into()],
        };
        let fake = Fake {
            uid: 1000,
            groups: vec!["agent".into()],
            owners: install.tools.values().map(|p| (p.clone(), 0)).collect(),
            listeners: [(8782, 998)].into(),
            gh: Ok("urzuahq-bot".into()),
            sudo: false,
        };
        (install, fake)
    }

    fn failing(f: &[(&str, Vec<String>)]) -> Vec<String> {
        f.iter().flat_map(|(_, p)| p.clone()).collect()
    }

    #[test]
    fn a_sealed_box_passes_every_check() {
        let (i, fake) = sealed();
        assert_eq!(failing(&findings(Ok(&i), &[], &fake)), Vec::<String>::new());
    }

    #[test]
    fn anything_unverified_fails() {
        let (i, mut fake) = sealed();
        // No install record at all.
        assert!(
            failing(&findings(Err("missing"), &[], &fake))[0].contains("no isolated page install")
        );
        // gh that can't say who it is.
        fake.gh = Err("offline".into());
        assert!(failing(&findings(Ok(&i), &[], &fake))
            .iter()
            .any(|p| p.contains("can't be verified")));
        // A missing tool, or a port nobody serves.
        let (i, mut fake) = sealed();
        fake.owners.clear();
        fake.listeners.clear();
        let f = failing(&findings(Ok(&i), &[], &fake));
        assert!(
            f.iter().any(|p| p.contains("missing or unreadable")),
            "{f:?}"
        );
        assert!(f.iter().any(|p| p.contains("nothing listens")), "{f:?}");
    }

    #[test]
    fn each_way_in_is_reported() {
        // Today's devbox: the page is the agents' user, gh is the person, files and tools in
        // the agents' home, passwordless sudo and lxd.
        let i = Install {
            user: "beau".into(),
            uid: 1000,
            home: "/home/agent".into(),
            config_dir: "/home/agent/.config/podio".into(),
            ports: vec![8782],
            tools: [(
                "podio".to_string(),
                PathBuf::from("/home/agent/.local/lib/podio/podio-abc"),
            )]
            .into(),
            merging_logins: vec![],
        };
        let fake = Fake {
            uid: 1000,
            groups: vec!["sudo".into(), "lxd".into()],
            owners: [(
                PathBuf::from("/home/agent/.local/lib/podio/podio-abc"),
                1000,
            )]
            .into(),
            listeners: [(8782, 1000)].into(),
            gh: Ok("person".into()),
            sudo: true,
        };
        let f = findings(Ok(&i), &["Person".into()], &fake);
        for (name, problems) in &f {
            assert!(!problems.is_empty(), "{name} passed");
        }
        let all = failing(&f);
        for needle in [
            "this user is the page's user",
            "passkeys.json can be changed",
            "signed in as person",
            "no urzua",
            "owned by uid 1000",
            "passwordless sudo",
            "group lxd",
        ] {
            assert!(all.iter().any(|p| p.contains(needle)), "{needle}: {all:?}");
        }
    }

    #[test]
    fn a_listening_socket_is_read_from_proc_net_tcp() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:224E 00000000:0000 0A 00000000:00000000 00:00000000 00000000   998        0 1 1\n   1: 0100007F:224F 00000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 2 1\n";
        assert_eq!(listener_in(table, 8782), Some(998));
        assert_eq!(listener_in(table, 8783), None);
    }
}
