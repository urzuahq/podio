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
const GETFACL: &str = "/usr/bin/getfacl";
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
    /// Where each scope's broker listens, as `<dir>/<scope>/page.sock`; the isolated page reaches
    /// its stores only there (spec/page.md, The broker).
    #[serde(default)]
    pub broker_dir: Option<PathBuf>,
    /// The scopes the isolated page serves, each through its broker.
    #[serde(default)]
    pub scopes: Vec<String>,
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
    /// The users the ACLs of `p` and everything under it name, in access or default entries.
    fn acl_users(&self, p: &Path) -> Result<Vec<String>, String>;
    /// Whether `p` is a Unix socket something accepts connections on.
    fn listening(&self, p: &Path) -> bool;
}

/// The users a `getfacl` listing names, in access or default entries.
fn acl_users_in(listing: &str) -> Vec<String> {
    let mut out: Vec<String> = listing
        .lines()
        .filter_map(|l| {
            let l = l.strip_prefix("default:").unwrap_or(l);
            let name = l.strip_prefix("user:")?.split(':').next()?;
            (!name.is_empty()).then(|| name.to_string())
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The page work queued in a store for a later step (a merge held behind a limit, an awaiting
/// approve-and-merge, a merge GitHub holds), on tasks neither done nor set aside: with
/// `unsigned_only`, only what carries no person's signed request (spec/page.md, The cutover).
pub(crate) fn queued_work(
    scope: &str,
    st: &podio_state::State,
    unsigned_only: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    for t in st.list(podio_state::Collection::Todos) {
        if !t["done_at"].is_null() || !t["skipped_at"].is_null() {
            continue;
        }
        for k in ["rate_limited", "awaiting", "queued", "auto"] {
            let e = &t["merge"][k];
            if e.is_object() && (!unsigned_only || e.get("envelope").is_none_or(Value::is_null)) {
                out.push(format!("{scope} task {} ({k})", t["id"]));
            }
        }
    }
    out
}

/// The page's always-allow rules of a scope.
pub(crate) fn rules_of(scope: &str, rules: &serde_json::Map<String, Value>) -> Vec<String> {
    rules
        .keys()
        .map(|k| format!("{scope} always-allow rule {k}"))
        .collect()
}

/// Whether the page reaches the scope stores only through its brokers: each recorded scope has a
/// live broker socket this user made, the page's user holds no ACL on its store, every store
/// reads, and no queued work waits without a signed request. `stores` maps each scope to its
/// store folder; `unreadable` names each store that didn't read, and why.
pub(crate) fn broker_findings(
    i: &Install,
    stores: &BTreeMap<String, PathBuf>,
    unreadable: &[String],
    unsigned: &[String],
    probe: &dyn Probe,
) -> Vec<String> {
    let mut out = Vec::new();
    let Some(dir) = &i.broker_dir else {
        return vec!["the install records no broker_dir: run podio seal again".into()];
    };
    if i.scopes.is_empty() {
        out.push("the install records no scopes".into());
    }
    for sc in &i.scopes {
        let sock = dir.join(sc).join("page.sock");
        if probe.owner(&sock) != Some(probe.uid()) || !probe.listening(&sock) {
            out.push(format!(
                "no broker of this user's listens for {sc} at {}",
                sock.display()
            ));
        }
        match stores.get(sc) {
            None => out.push(format!("no store for {sc}")),
            Some(d) => match probe.acl_users(d) {
                Ok(users) if users.contains(&i.user) => out.push(format!(
                    "{} still lets the page's user {} in: run podio seal again",
                    d.display(),
                    i.user
                )),
                Ok(_) => {}
                Err(e) => out.push(format!("{}'s ACL can't be read: {e}", d.display())),
            },
        }
    }
    out.extend(unreadable.iter().cloned());
    for u in unsigned {
        out.push(format!(
            "{u} carries no signed request: finish it on the page, or ask for it again"
        ));
    }
    out
}

const NOT_SEALED: &str = "the page isn't isolated from the agents on this machine (optional): they share its user, its GitHub login and its tools; spec/page.md, Agents on an untrusted box, says how to isolate it";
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

    fn listening(&self, p: &Path) -> bool {
        use std::os::unix::fs::FileTypeExt;
        std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_socket())
            && std::os::unix::net::UnixStream::connect(p).is_ok()
    }

    fn acl_users(&self, p: &Path) -> Result<Vec<String>, String> {
        let path = p.to_string_lossy();
        let r = self
            .sys
            .run(&Call::new(&[GETFACL, "-Rcp", &path]))
            .map_err(|e| format!("{GETFACL} didn't run: {e:?}"))?;
        if !r.ok() {
            return Err(format!("getfacl failed: {}", r.stderr.trim()));
        }
        Ok(acl_users_in(&r.stdout))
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

/// Whether nobody has sealed this box: the record's root-owned folder was never made. A folder
/// without its record is a sealed box that lost it, which the checks still fail.
fn never_sealed(record: &Path) -> bool {
    record
        .parent()
        .is_some_and(|d| matches!(d.try_exists(), Ok(false)))
}

/// Adds the seal checks to doctor's report, or one note on a box nobody sealed, since the
/// isolated page is optional. `dirs` and `file` find the scope stores, for their
/// `github_logins`.
pub(super) fn checks(
    sys: &dyn Sys,
    dirs: &[PathBuf],
    file: &str,
    add: &mut dyn FnMut(&str, bool, &str),
) -> Option<&'static str> {
    if never_sealed(Path::new(INSTALL_FILE)) {
        return Some(NOT_SEALED);
    }
    let mut github_logins = Vec::new();
    let mut stores = BTreeMap::new();
    let mut unsigned = Vec::new();
    let mut unreadable = Vec::new();
    for d in dirs {
        let Some(scope) = d.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // A folder with no store in it (scratch, a scope not yet written) is no scope.
        if !d.join(file).is_file() {
            continue;
        }
        stores.insert(scope.to_string(), d.clone());
        let st =
            match podio_state::Store::open_read_only(d.join(file), scope).and_then(|s| s.read()) {
                Ok(st) => st,
                Err(e) => {
                    unreadable.push(format!("the {scope} store can't be read: {e}"));
                    continue;
                }
            };
        unsigned.extend(queued_work(scope, &st, true));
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
    if let Ok(i) = &install {
        let problems = broker_findings(i, &stores, &unreadable, &unsigned, &probe);
        let fix = format!("{}. See spec/page.md, The broker", problems.join("; "));
        add(
            "page reaches the stores only through its brokers (critical)",
            problems.is_empty(),
            if problems.is_empty() { "" } else { &fix },
        );
    }
    None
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
        acls: BTreeMap<PathBuf, Vec<String>>,
        sockets: Vec<PathBuf>,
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
        fn acl_users(&self, p: &Path) -> Result<Vec<String>, String> {
            Ok(self.acls.get(p).cloned().unwrap_or_default())
        }
        fn listening(&self, p: &Path) -> bool {
            self.sockets.iter().any(|s| s == p)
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
            broker_dir: Some("/run/podio".into()),
            scopes: vec!["acme".into()],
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
            acls: BTreeMap::new(),
            sockets: vec![],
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
    fn only_a_box_nobody_sealed_skips_the_checks() {
        let dir = std::env::temp_dir().join(format!("podio-never-sealed-{}", std::process::id()));
        let record = dir.join("page.json");
        assert!(never_sealed(&record));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!never_sealed(&record), "a lost record still fails");
        std::fs::remove_dir_all(&dir).unwrap();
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
            broker_dir: Some("/run/podio".into()),
            scopes: vec!["acme".into()],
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
            acls: BTreeMap::new(),
            sockets: vec![],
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

    fn brokered() -> (Install, Fake, BTreeMap<String, PathBuf>) {
        let (i, mut fake) = sealed();
        fake.owners
            .insert(PathBuf::from("/run/podio/acme/page.sock"), fake.uid);
        fake.sockets
            .push(PathBuf::from("/run/podio/acme/page.sock"));
        let stores: BTreeMap<String, PathBuf> =
            [("acme".to_string(), PathBuf::from("/home/agent/state/acme"))].into();
        fake.acls.insert(
            PathBuf::from("/home/agent/state/acme"),
            vec!["agent".to_string()],
        );
        (i, fake, stores)
    }

    #[test]
    fn a_page_behind_its_brokers_passes() {
        let (i, fake, stores) = brokered();
        assert_eq!(
            broker_findings(&i, &stores, &[], &[], &fake),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_missing_broker_a_store_open_to_the_page_or_unsigned_work_fails() {
        let (i, mut fake, stores) = brokered();
        fake.owners.remove(Path::new("/run/podio/acme/page.sock"));
        fake.acls.insert(
            PathBuf::from("/home/agent/state/acme"),
            vec!["agent".into(), "podio-page".into()],
        );
        let f = broker_findings(
            &i,
            &stores,
            &["the acme store can't be read: locked".into()],
            &["acme task 7 (queued)".into()],
            &fake,
        );
        assert!(f.iter().any(|p| p.contains("can't be read")), "{f:?}");
        assert!(f.iter().any(|p| p.contains("no broker")), "{f:?}");
        assert!(
            f.iter().any(|p| p.contains("still lets the page's user")),
            "{f:?}"
        );
        assert!(
            f.iter()
                .any(|p| p.contains("task 7 (queued) carries no signed request")),
            "{f:?}"
        );
        // A socket another user made is no broker of this user's.
        let (i, mut fake, stores) = brokered();
        fake.owners
            .insert(PathBuf::from("/run/podio/acme/page.sock"), 998);
        assert!(!broker_findings(&i, &stores, &[], &[], &fake).is_empty());
        // A socket left behind by a broker that stopped is no broker either.
        let (i, mut fake, stores) = brokered();
        fake.sockets.clear();
        let f = broker_findings(&i, &stores, &[], &[], &fake);
        assert!(f.iter().any(|p| p.contains("no broker")), "{f:?}");
        // An install from before the broker records none.
        let (mut i, fake, stores) = brokered();
        i.broker_dir = None;
        let f = broker_findings(&i, &stores, &[], &[], &fake);
        assert!(f[0].contains("run podio seal again"), "{f:?}");
    }

    #[test]
    fn an_acl_listing_names_its_users_in_access_and_default_entries() {
        let listing = "user::rwx\nuser:podio-page:rwx\ngroup::r-x\nmask::rwx\nother::---\ndefault:user::rwx\ndefault:user:agent:rwx\n";
        assert_eq!(acl_users_in(listing), vec!["agent", "podio-page"]);
        assert!(acl_users_in("user::rwx\ngroup::r-x\n").is_empty());
    }

    #[test]
    fn open_queued_work_and_saved_rules_are_listed() {
        let mut st = podio_state::State::default();
        let env = serde_json::json!({"nonce": "n"});
        st.list_mut(podio_state::Collection::Todos).extend([
            serde_json::json!({"id": 1, "merge": {"queued": {"by": "me"}}}),
            serde_json::json!({"id": 2, "merge": {"rate_limited": {"by": "me", "envelope": env}}}),
            serde_json::json!({"id": 3, "done_at": "x", "merge": {"awaiting": {"by": "me"}}}),
            serde_json::json!({"id": 4, "merge": {"awaiting": {"by": "me"}, "auto": {"by": "me"}}}),
            serde_json::json!({"id": 5, "skipped_at": "x", "merge": {"awaiting": {"by": "me"}}}),
        ]);
        // To seal, everything queued must be gone, signed or not.
        assert_eq!(
            queued_work("acme", &st, false),
            vec![
                "acme task 1 (queued)",
                "acme task 2 (rate_limited)",
                "acme task 4 (awaiting)",
                "acme task 4 (auto)"
            ]
        );
        // Once sealed, only what carries no signed request is a problem.
        assert_eq!(
            queued_work("acme", &st, true),
            vec![
                "acme task 1 (queued)",
                "acme task 4 (awaiting)",
                "acme task 4 (auto)"
            ]
        );
        let rules: serde_json::Map<String, Value> = serde_json::from_value(serde_json::json!({
            "approve.standard": {"by": "me"},
        }))
        .unwrap();
        assert_eq!(
            rules_of("acme", &rules),
            vec!["acme always-allow rule approve.standard"]
        );
    }
}
