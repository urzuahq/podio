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

/// System tools run by absolute path, so this user's PATH can't answer for them. gh is still
/// found on PATH: a self-run check can't fully trust its own user's tools (spec/page.md).
const ID: &str = "/usr/bin/id";
/// Where sudo may be; with none of them present, there is no sudo to run.
const SUDOS: [&str; 4] = [
    "/usr/bin/sudo",
    "/bin/sudo",
    "/usr/local/bin/sudo",
    "/run/wrappers/bin/sudo",
];
/// What `gh_login` names an App installation token, which `gh api user` refuses.
const APP: &str = "(a GitHub App installation)";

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
    /// Files holding the page's credentials beyond its config folder, such as its gh hosts.yml.
    #[serde(default)]
    pub credentials: Vec<PathBuf>,
    /// The GitHub repos (`owner/repo`) the isolated page may clone and act in; no other.
    #[serde(default)]
    pub repos: Vec<String>,
    /// The uid of the tailnet proxy (tailscaled) in front of the page: the isolated page takes a
    /// connection only from a socket this uid owns.
    #[serde(default)]
    pub proxy_uid: Option<u32>,
    /// Where the isolated page publishes its public keys for verifiers (spec/page.md, Signed page
    /// actions): its own, readable by all.
    #[serde(default)]
    pub public_dir: Option<PathBuf>,
}

/// What a check needs to know about this machine, as this user sees it.
pub(crate) trait Probe {
    fn uid(&self) -> u32;
    fn groups(&self) -> Result<Vec<String>, String>;
    fn can_write(&self, p: &Path) -> bool;
    /// Whether this user can read `p`, or for a directory list or enter it.
    fn can_read(&self, p: &Path) -> bool;
    /// `p` with every symlink resolved, or `p` when it can't be.
    fn real(&self, p: &Path) -> PathBuf;
    /// The owner's uid, or None when the path doesn't exist or can't be read.
    fn owner(&self, p: &Path) -> Option<u32>;
    /// The uids owning every socket listening on `port`.
    fn listeners(&self, port: u16) -> Vec<u32>;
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

/// The findings, as (check, problems): an empty list passes the check. `record` is where the
/// install record was read from.
pub(crate) fn findings(
    record: &Path,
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
            // The record says where everything is, so it must itself be out of this user's hands.
            let record_real = probe.real(record);
            if probe.owner(&record_real) != Some(0) {
                page.push(format!("{} is not root-owned", record.display()));
            }
            if let Some(w) = writable_on_the_way(record, probe)
                .or_else(|| writable_on_the_way(&record_real, probe))
            {
                page.push(format!(
                    "{} can be changed through {}",
                    record.display(),
                    w.display()
                ));
            }
            merging.extend(i.merging_logins.iter().cloned());
            if probe.uid() == i.uid {
                page.push(format!("this user is the page's user, {}", i.user));
            }
            if i.ports.is_empty() {
                page.push("the install records no page ports".into());
            }
            for port in &i.ports {
                let uids = probe.listeners(*port);
                if uids.is_empty() {
                    page.push(format!("nothing listens on page port {port}"));
                }
                for u in uids.into_iter().filter(|u| *u != i.uid) {
                    page.push(format!(
                        "port {port} is also served by uid {u}, not only the page's user {} (uid {})",
                        i.user, i.uid
                    ));
                }
            }
            let mut paths = vec![i.home.clone(), i.config_dir.clone()];
            paths.extend(PAGE_FILES.iter().map(|f| i.config_dir.join(f)));
            paths.extend(i.credentials.iter().cloned());
            for p in paths {
                if let Some(w) = writable_on_the_way(&p, probe) {
                    cred.push(format!(
                        "{} can be changed through {}",
                        p.display(),
                        w.display()
                    ));
                }
                if probe.can_read(&p) {
                    cred.push(format!("{} can be read by this user", p.display()));
                }
            }
            for name in REQUIRED_TOOLS {
                if !i.tools.contains_key(name) {
                    tools.push(format!("the install records no {name}"));
                }
            }
            for (name, link) in &i.tools {
                let real = probe.real(link);
                let mut on_path = vec![link.clone()];
                if real != *link {
                    on_path.push(real.clone());
                }
                for p in &on_path {
                    if let Some(w) = writable_on_the_way(p, probe) {
                        tools.push(format!(
                            "{name} ({}) can be replaced through {}",
                            p.display(),
                            w.display()
                        ));
                    }
                }
                match probe.owner(&real) {
                    Some(0) => {}
                    Some(u) => tools.push(format!(
                        "{name} ({}) is owned by uid {u}, not root",
                        real.display()
                    )),
                    None => tools.push(format!(
                        "{name} ({}) is missing or unreadable",
                        real.display()
                    )),
                }
            }
        }
    }
    if merging.is_empty() {
        cred.push(
            "no merging GitHub login is recorded, so this user's identity can't be compared".into(),
        );
    }
    let page_merges_as_user = install.is_ok_and(|i| !i.merging_logins.is_empty());
    match probe.gh_login() {
        Ok(l) if l == APP && !page_merges_as_user => cred.push(
            "this user's gh is a GitHub App installation, and the install records no user login the page merges as, so it may be the page's own".into(),
        ),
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
    match probe.groups() {
        Ok(gs) => {
            for g in gs {
                if ROOT_GROUPS.contains(&g.as_str()) {
                    root.push(format!("this user is in group {g}, which can become root"));
                }
            }
        }
        Err(e) => root.push(format!("this user's groups can't be read: {e}")),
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

/// Reads the install record from its one fixed, root-owned place. No environment variable can
/// point it elsewhere: an agent sets its own environment.
pub(crate) fn read_install() -> Result<Install, String> {
    let text = std::fs::read_to_string(INSTALL_FILE).map_err(|e| format!("{INSTALL_FILE}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("{INSTALL_FILE}: {e}"))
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

    fn groups(&self) -> Result<Vec<String>, String> {
        let r = self
            .sys
            .run(&Call::new(&[ID, "-Gn"]))
            .map_err(|e| format!("{ID} didn't run: {e:?}"))?;
        if !r.ok() {
            return Err(format!("{ID} -Gn failed: {}", r.stderr.trim()));
        }
        Ok(r.stdout.split_whitespace().map(str::to_string).collect())
    }

    fn can_read(&self, p: &Path) -> bool {
        access(p, libc::R_OK) || (p.is_dir() && access(p, libc::X_OK))
    }

    fn real(&self, p: &Path) -> PathBuf {
        p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
    }

    fn can_write(&self, p: &Path) -> bool {
        access(p, libc::W_OK)
    }

    fn owner(&self, p: &Path) -> Option<u32> {
        std::fs::metadata(p)
            .ok()
            .map(|m| std::os::unix::fs::MetadataExt::uid(&m))
    }

    fn listeners(&self, port: u16) -> Vec<u32> {
        ["/proc/net/tcp", "/proc/net/tcp6"]
            .iter()
            .filter_map(|f| std::fs::read_to_string(f).ok())
            .flat_map(|t| listeners_in(&t, port))
            .collect()
    }

    fn gh_login(&self) -> Result<String, String> {
        let r = self
            .sys
            .run(&Call::new(&["gh", "api", "user", "--jq", ".login"]))
            .map_err(|e| format!("gh didn't run: {e:?}"))?;
        let login = r.stdout.trim().to_string();
        if r.ok() && !login.is_empty() {
            Ok(login)
        } else if r.stderr.contains("Resource not accessible by integration") {
            // A GitHub App installation token: an app, never a person's login.
            Ok(APP.to_string())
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
        let found: Vec<&str> = SUDOS
            .iter()
            .copied()
            .filter(|p| Path::new(p).exists())
            .collect();
        found.iter().any(|sudo| {
            ok(&[sudo, "-n", "true"]).is_some()
                || ok(&[sudo, "-n", "-l"]).is_some_and(|r| r.stdout.contains("NOPASSWD"))
        })
    }
}

/// Whether `access(2)` grants `mode` on `p` to this user.
fn access(p: &Path, mode: libc::c_int) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path that outlives the call.
    unsafe { libc::access(c.as_ptr(), mode) == 0 }
}

/// The uids owning sockets in state LISTEN on `port`, from a /proc/net/tcp table.
fn listeners_in(table: &str, port: u16) -> Vec<u32> {
    table
        .lines()
        .skip(1)
        .filter_map(|ln| {
            let f: Vec<&str> = ln.split_whitespace().collect();
            let p = u16::from_str_radix(f.get(1)?.rsplit(':').next()?, 16).ok()?;
            (p == port && f.get(3) == Some(&"0A")).then(|| f.get(7)?.parse().ok())?
        })
        .collect()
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
        Path::new(INSTALL_FILE),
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
        groups: Option<Vec<String>>,
        readable: Vec<PathBuf>,
        links: BTreeMap<PathBuf, PathBuf>,
        owners: BTreeMap<PathBuf, u32>,
        listeners: BTreeMap<u16, Vec<u32>>,
        gh: Result<String, String>,
        sudo: bool,
    }

    impl Probe for Fake {
        fn uid(&self) -> u32 {
            self.uid
        }
        fn groups(&self) -> Result<Vec<String>, String> {
            self.groups.clone().ok_or_else(|| "id failed".to_string())
        }
        fn can_read(&self, p: &Path) -> bool {
            p.starts_with("/home/agent") || self.readable.iter().any(|r| p.starts_with(r))
        }
        fn real(&self, p: &Path) -> PathBuf {
            self.links
                .get(p)
                .cloned()
                .unwrap_or_else(|| p.to_path_buf())
        }
        fn can_write(&self, p: &Path) -> bool {
            p.starts_with("/home/agent")
        }
        fn owner(&self, p: &Path) -> Option<u32> {
            self.owners.get(p).copied()
        }
        fn listeners(&self, port: u16) -> Vec<u32> {
            self.listeners.get(&port).cloned().unwrap_or_default()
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
            credentials: vec!["/var/lib/podio-page/.config/gh/hosts.yml".into()],
            repos: vec![],
            proxy_uid: Some(0),
            public_dir: None,
        };
        let mut owners: BTreeMap<PathBuf, u32> =
            install.tools.values().map(|p| (p.clone(), 0)).collect();
        owners.insert(PathBuf::from(INSTALL_FILE), 0);
        let fake = Fake {
            uid: 1000,
            groups: Some(vec!["agent".into()]),
            readable: vec![],
            links: BTreeMap::new(),
            owners,
            listeners: [(8782, vec![998])].into(),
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
        assert_eq!(
            failing(&findings(Path::new(INSTALL_FILE), Ok(&i), &[], &fake)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn anything_unverified_fails() {
        let (i, mut fake) = sealed();
        // No install record at all.
        assert!(failing(&findings(
            Path::new(INSTALL_FILE),
            Err("missing"),
            &[],
            &fake
        ))[0]
            .contains("no isolated page install"));
        // gh that can't say who it is.
        fake.gh = Err("offline".into());
        assert!(
            failing(&findings(Path::new(INSTALL_FILE), Ok(&i), &[], &fake))
                .iter()
                .any(|p| p.contains("can't be verified"))
        );
        // A missing tool, or a port nobody serves.
        let (i, mut fake) = sealed();
        fake.owners.clear();
        fake.listeners.clear();
        let f = failing(&findings(Path::new(INSTALL_FILE), Ok(&i), &[], &fake));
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
            credentials: vec![],
            repos: vec![],
            proxy_uid: Some(0),
            public_dir: None,
        };
        let fake = Fake {
            uid: 1000,
            groups: Some(vec!["sudo".into(), "lxd".into()]),
            readable: vec![],
            links: BTreeMap::new(),
            owners: [(
                PathBuf::from("/home/agent/.local/lib/podio/podio-abc"),
                1000,
            )]
            .into(),
            listeners: [(8782, vec![1000])].into(),
            gh: Ok("person".into()),
            sudo: true,
        };
        let f = findings(Path::new(INSTALL_FILE), Ok(&i), &["Person".into()], &fake);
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
    fn a_readable_credential_a_loose_record_a_linked_tool_or_unknown_groups_fail() {
        let check = |tweak: &dyn Fn(&mut Fake), needle: &str| {
            let (i, mut fake) = sealed();
            tweak(&mut fake);
            let f = failing(&findings(Path::new(INSTALL_FILE), Ok(&i), &[], &fake));
            assert!(f.iter().any(|p| p.contains(needle)), "{needle}: {f:?}");
        };
        check(
            &|f| f.readable.push("/var/lib/podio-page".into()),
            "/var/lib/podio-page can be read",
        );
        check(
            &|f| f.readable.push("/var/lib/podio-page/.config/gh".into()),
            "hosts.yml can be read",
        );
        check(
            &|f| {
                f.owners.remove(Path::new(INSTALL_FILE));
            },
            "is not root-owned",
        );
        check(
            &|f| {
                f.links.insert(
                    "/usr/local/bin/urzua".into(),
                    "/home/agent/bin/urzua".into(),
                );
            },
            "/home/agent/bin/urzua) can be replaced",
        );
        check(&|f| f.groups = None, "groups can't be read");
        check(
            &|f| {
                f.listeners.clear();
            },
            "nothing listens on page port 8782",
        );
        check(
            &|f| f.listeners.get_mut(&8782).unwrap().push(1000),
            "port 8782 is also served by uid 1000",
        );
        let (i, mut fake) = sealed();
        fake.gh = Ok(APP.into());
        let f = failing(&findings(Path::new(INSTALL_FILE), Ok(&i), &[], &fake));
        assert!(f.is_empty(), "{f:?}");

        // An app token passes only while the page merges as a person's login,
        // so it can't be the page's own credential.
        let (mut i, mut fake) = sealed();
        fake.gh = Ok(APP.into());
        i.merging_logins.clear();
        let f = failing(&findings(Path::new(INSTALL_FILE), Ok(&i), &[], &fake));
        assert!(
            f.iter().any(|p| p.contains("GitHub App installation")),
            "{f:?}"
        );
    }

    #[test]
    fn a_listening_socket_is_read_from_proc_net_tcp() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:224E 00000000:0000 0A 00000000:00000000 00:00000000 00000000   998        0 1 1\n   1: 0100007F:224F 00000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 2 1\n   2: 00000000:224E 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 3 1\n";
        assert_eq!(listeners_in(table, 8782), vec![998, 1000]);
        assert!(listeners_in(table, 8783).is_empty());
    }
}
