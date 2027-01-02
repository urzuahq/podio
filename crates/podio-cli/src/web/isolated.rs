//! `podio serve --isolated`: the page running as its own OS user, out of the agents' reach
//! (spec/page.md, Agents on an untrusted box). Before it listens, the page checks that nothing it
//! trusts can be changed by anyone but root or itself, and refuses to start otherwise. Once
//! started, it runs tools only from root-owned directories and works only in its own clones.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::machine::seal::{self, Install};

/// The PATH an isolated page runs its tools from: root-owned directories only.
pub(crate) const PATH: &str = "/usr/local/bin:/usr/bin:/bin";

static ISOLATED: OnceLock<Install> = OnceLock::new();

/// The install record, when this process is an isolated page.
pub(crate) fn install() -> Option<&'static Install> {
    ISOLATED.get()
}

/// Where an isolated page keeps its own clones: never an agent's checkout.
pub(crate) fn clones() -> Option<PathBuf> {
    install().map(|i| i.home.join("repos"))
}

/// git configuration an isolated page pins on every git it runs, over any repo's own: no hooks, no
/// fsmonitor command, no local-file transport for submodules.
pub(crate) const GIT_PINS: [(&str, &str); 4] = [
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("protocol.file.allow", "never"),
    ("submodule.recurse", "false"),
];

/// The tools a repo's config may name as a command an isolated page runs: they read the tree
/// as data. podio itself is not one: its subcommands act as the page.
const DECISION_TOOLS: [&str; 3] = ["urzua", "dak", "garita"];

/// The program to run for a repo-configured command whose argv[0] is `name`. Outside an isolated
/// page, `name` itself. In one, only a decision tool the install records, by its root-owned
/// path: anything else would run an agent's code as the page.
pub(crate) fn program(name: &str) -> Result<PathBuf, String> {
    let Some(i) = install() else {
        return Ok(PathBuf::from(name));
    };
    program_in(i, name)
}

/// The garita to run: on an isolated page the one the install records, which reads no program from
/// its environment; else `PODIO_GARITA`, which must be a full path, or `garita` on PATH without it.
pub(crate) fn garita() -> Result<PathBuf, String> {
    if install().is_some() {
        return program("garita");
    }
    match std::env::var_os("PODIO_GARITA").filter(|g| !g.is_empty()) {
        None => Ok(PathBuf::from("garita")),
        Some(g) if Path::new(&g).is_absolute() => Ok(PathBuf::from(g)),
        Some(g) => Err(format!(
            "PODIO_GARITA is {}, which isn't a full path: name garita by its full path, or unset it",
            g.to_string_lossy()
        )),
    }
}

fn program_in(i: &Install, name: &str) -> Result<PathBuf, String> {
    match i.tools.get(name) {
        Some(p) if DECISION_TOOLS.contains(&name) => Ok(p.clone()),
        _ => Err(format!(
            "`{name}` is not one of the decision tools the isolated page runs ({}); the repo's CI runs it instead",
            DECISION_TOOLS
                .iter()
                .filter(|t| i.tools.contains_key(**t))
                .copied()
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Whether the isolated page may clone and act in GitHub repo `name`: only one the install
/// records, so a card an agent wrote can't send the page to a repo whose config it controls.
pub(crate) fn repo_allowed(name: &str) -> Result<(), String> {
    match install() {
        None => Ok(()),
        Some(i) => repo_allowed_in(i, name),
    }
}

fn repo_allowed_in(i: &Install, name: &str) -> Result<(), String> {
    let parts: Vec<&str> = name.split('/').collect();
    let plain = parts.len() == 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && *p != "." && *p != "..");
    if plain && i.repos.iter().any(|r| r.eq_ignore_ascii_case(name)) {
        Ok(())
    } else {
        Err(format!(
            "{name} is not a repo the isolated page acts in (its install record lists {})",
            if i.repos.is_empty() {
                "none".to_string()
            } else {
                i.repos.join(", ")
            }
        ))
    }
}

/// The environment every tool an isolated page runs gets, and nothing else: its PATH and home,
/// git's pins and an identity for the commits it makes.
pub(crate) fn tool_env(cmd: &mut std::process::Command, i: &Install) {
    cmd.env_clear()
        .env("PATH", PATH)
        .env("HOME", &i.home)
        .env("LANG", "C.UTF-8")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let login = i
        .merging_logins
        .first()
        .map_or("podio-page", String::as_str);
    let email = format!("{login}@users.noreply.github.com");
    for who in ["AUTHOR", "COMMITTER"] {
        cmd.env(format!("GIT_{who}_NAME"), login)
            .env(format!("GIT_{who}_EMAIL"), &email);
    }
    cmd.env("GIT_CONFIG_COUNT", GIT_PINS.len().to_string());
    for (n, (k, v)) in GIT_PINS.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{n}"), k)
            .env(format!("GIT_CONFIG_VALUE_{n}"), v);
    }
}

/// Variables an isolated page refuses to start with: each can make git, gh, the dynamic linker
/// or podio run or read something the install didn't choose.
fn env_refusals(vars: impl Iterator<Item = String>) -> Vec<String> {
    vars.filter(|k| {
        ["GIT_", "GH_", "LD_", "GITHUB_", "SSL_CERT_", "XDG_"]
            .iter()
            .any(|p| k.starts_with(p))
            || k.to_ascii_uppercase().ends_with("_PROXY")
            || [
                "PODIO_GARITA",
                "PODIO_KIT",
                "CURL_CA_BUNDLE",
                "REQUESTS_CA_BUNDLE",
            ]
            .contains(&k.as_str())
    })
    .map(|k| format!("{k} is set"))
    .collect()
}

/// The uid owning the client socket of a loopback connection, from `/proc/net/tcp`: the
/// ESTABLISHED row whose local address is the peer's and whose remote address is ours. Only
/// ESTABLISHED counts: the kernel lists a closed socket (`TIME_WAIT`, an orphaned `FIN_WAIT2`) as uid
/// 0 whoever owned it, so a client that writes and closes would otherwise pass as root.
fn peer_owner_in(
    table: &str,
    peer: std::net::SocketAddrV4,
    ours: std::net::SocketAddrV4,
) -> Option<u32> {
    let hex = |a: std::net::SocketAddrV4| {
        format!(
            "{:08X}:{:04X}",
            u32::from_ne_bytes(a.ip().octets()),
            a.port()
        )
    };
    let (want_local, want_remote) = (hex(peer), hex(ours));
    table.lines().skip(1).find_map(|ln| {
        let f: Vec<&str> = ln.split_whitespace().collect();
        (f.get(1)?.eq_ignore_ascii_case(&want_local)
            && f.get(2)?.eq_ignore_ascii_case(&want_remote)
            && f.get(3) == Some(&"01"))
        .then(|| f.get(7)?.parse().ok())?
    })
}

/// The owner of a loopback IPv4 connection's client socket on this machine.
pub(crate) fn peer_owner(peer: std::net::SocketAddr, ours: std::net::SocketAddr) -> Option<u32> {
    let (std::net::SocketAddr::V4(p), std::net::SocketAddr::V4(o)) = (peer, ours) else {
        return None;
    };
    let table = std::fs::read_to_string("/proc/net/tcp").ok()?;
    peer_owner_in(&table, p, o)
}

/// A listener that hands the server only connections from the tailnet proxy's uid. Anything
/// else (an agent's curl with a forged `Tailscale-User-Login`, say) is closed unread.
pub(crate) struct ProxyOnly {
    pub inner: tokio::net::TcpListener,
    pub uid: u32,
    /// Connections refused so far; logged at each power of two.
    pub refused: u64,
}

impl axum::serve::Listener for ProxyOnly {
    type Io = tokio::net::TcpStream;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (io, addr) = axum::serve::Listener::accept(&mut self.inner).await;
            let ours = io.local_addr().ok();
            // /proc/net/tcp is read off the runtime's threads.
            let owner = match ours {
                Some(o) => tokio::task::spawn_blocking(move || peer_owner(addr, o))
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            if owner == Some(self.uid) {
                return (io, addr);
            }
            self.refused += 1;
            if self.refused.is_power_of_two() {
                eprintln!(
                    "podio serve: refused a connection from {addr} (uid {owner:?}, not the proxy's {}); {} so far",
                    self.uid, self.refused
                );
            }
            drop(io);
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// What the checks need to know about a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stat {
    pub uid: u32,
    pub mode: u32,
    /// Whether it carries an access ACL beyond its mode bits.
    pub acl: bool,
}

pub(crate) trait Meta {
    fn uid(&self) -> u32;
    fn home(&self) -> Option<PathBuf>;
    fn exe(&self) -> Option<PathBuf>;
    /// `p` with every symlink resolved, or None when it doesn't exist.
    fn real(&self, p: &Path) -> Option<PathBuf>;
    fn stat(&self, p: &Path) -> Option<Stat>;
}

/// Why `p` (after resolving symlinks) or a directory on the way to it could be changed by a user
/// not in `owners`: an owner outside them, group or other write, or an ACL.
fn held_by(meta: &dyn Meta, p: &Path, owners: &[u32]) -> Option<String> {
    let Some(real) = meta.real(p) else {
        return Some(format!("{} doesn't exist", p.display()));
    };
    for a in real.ancestors().filter(|a| !a.as_os_str().is_empty()) {
        let Some(s) = meta.stat(a) else {
            return Some(format!("{} can't be read", a.display()));
        };
        let at = if a == real {
            format!("{}", p.display())
        } else {
            format!("{} (on the way to {})", a.display(), p.display())
        };
        if !owners.contains(&s.uid) {
            return Some(format!("{at} is owned by uid {}", s.uid));
        }
        if s.mode & 0o022 != 0 {
            return Some(format!("{at} is writable by group or others"));
        }
        if s.acl {
            return Some(format!("{at} carries an ACL"));
        }
    }
    None
}

/// Every reason this process may not serve as the isolated page `install` records.
pub(crate) fn refusals(install: &Install, meta: &dyn Meta) -> Vec<String> {
    let mut out = Vec::new();
    let me = meta.uid();
    if me != install.uid {
        out.push(format!(
            "runs as uid {me}, not the page's user {} (uid {})",
            install.user, install.uid
        ));
    }
    if me == 0 {
        out.push("runs as root".into());
    }
    match install.proxy_uid {
        None => out.push("the install records no proxy_uid (the tailnet proxy's uid)".into()),
        Some(u) if u == install.uid => out.push("proxy_uid is the page's own uid".into()),
        Some(_) => {}
    }
    let mut add = |why: Option<String>| out.extend(why);
    add(held_by(meta, Path::new(seal::INSTALL_FILE), &[0]));
    match meta.exe() {
        Some(exe) => add(held_by(meta, &exe, &[0])),
        None => add(Some("can't find its own binary".into())),
    }
    for tool in ["podio", "urzua"] {
        if !install.tools.contains_key(tool) {
            add(Some(format!("the install records no {tool}")));
        }
    }
    for path in install.tools.values() {
        add(held_by(meta, path, &[0]));
    }
    for dir in PATH.split(':') {
        add(held_by(meta, Path::new(dir), &[0]));
    }
    if meta.home().as_deref() != Some(install.home.as_path()) {
        add(Some(format!(
            "HOME is not the page's home, {}",
            install.home.display()
        )));
    }
    if install.config_dir != install.home.join(".config/podio") {
        add(Some(format!(
            "the recorded config folder {} is not the page home's .config/podio",
            install.config_dir.display()
        )));
    }
    // The page's own files: its, and closed to everyone else, since they hold sessions and tokens.
    let mut private = vec![install.home.clone(), install.config_dir.clone()];
    private.extend(install.credentials.iter().cloned());
    for p in &private {
        add(held_by(meta, p, &[0, install.uid]));
        if let Some(s) = meta.real(p).and_then(|r| meta.stat(&r)) {
            if s.uid != install.uid {
                add(Some(format!(
                    "{} is not owned by the page's user",
                    p.display()
                )));
            }
            if s.mode & 0o077 != 0 {
                add(Some(format!("{} is open to group or others", p.display())));
            }
        }
    }
    out
}

/// Checks this process against the install record and, when it passes, makes it the isolated
/// page: tools come from root-owned directories only.
pub(crate) fn enter() -> Result<Install, String> {
    let install = seal::read_install()?;
    let mut problems = refusals(&install, &Live);
    problems.extend(env_refusals(
        std::env::vars_os().map(|(k, _)| k.to_string_lossy().into_owned()),
    ));
    if !problems.is_empty() {
        return Err(format!(
            "won't serve isolated: {}. See spec/page.md, Agents on an untrusted box",
            problems.join("; ")
        ));
    }
    // SAFETY: called once, before the server runtime starts any other thread.
    unsafe { std::env::set_var("PATH", PATH) };
    let _ = ISOLATED.set(install.clone());
    Ok(install)
}

struct Live;

impl Meta for Live {
    fn uid(&self) -> u32 {
        // SAFETY: getuid has no preconditions and cannot fail.
        unsafe { libc::getuid() }
    }
    fn home(&self) -> Option<PathBuf> {
        crate::paths::home()
    }
    fn exe(&self) -> Option<PathBuf> {
        std::env::current_exe().ok()
    }
    fn real(&self, p: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(p).ok()
    }
    fn stat(&self, p: &Path) -> Option<Stat> {
        let m = std::fs::symlink_metadata(p).ok()?;
        Some(Stat {
            uid: m.uid(),
            mode: m.mode(),
            acl: has_acl(p),
        })
    }
}

/// Whether `p` has an extended access ACL, or a default ACL that files made in it inherit; a
/// mode-only ACL isn't stored as one.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn has_acl(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
        return true;
    };
    [c"system.posix_acl_access", c"system.posix_acl_default"]
        .iter()
        .any(|name| {
            // SAFETY: both strings are NUL-terminated; a null buffer of size 0 asks only for the size.
            let n = unsafe { libc::lgetxattr(c.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0) };
            n > 0
        })
}

/// An isolated page runs on Linux only (`podio seal` writes systemd units). Elsewhere an ACL
/// can't be ruled out, so every path counts as having one and the page refuses to start.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn has_acl(_: &Path) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A sealed install: the page's user is uid 998, its tools root-owned in /usr/local/bin.
    struct Fake {
        uid: u32,
        home: PathBuf,
        exe: PathBuf,
        links: BTreeMap<PathBuf, PathBuf>,
        stats: BTreeMap<PathBuf, Stat>,
    }

    const ROOT_DIR: Stat = Stat {
        uid: 0,
        mode: 0o755,
        acl: false,
    };

    impl Meta for Fake {
        fn uid(&self) -> u32 {
            self.uid
        }
        fn home(&self) -> Option<PathBuf> {
            Some(self.home.clone())
        }
        fn exe(&self) -> Option<PathBuf> {
            Some(self.exe.clone())
        }
        fn real(&self, p: &Path) -> Option<PathBuf> {
            let r = self
                .links
                .get(p)
                .cloned()
                .unwrap_or_else(|| p.to_path_buf());
            self.stats.contains_key(&r).then_some(r)
        }
        fn stat(&self, p: &Path) -> Option<Stat> {
            self.stats.get(p).copied()
        }
    }

    fn sealed() -> (Install, Fake) {
        let home = PathBuf::from("/var/lib/podio-page");
        let install = Install {
            user: "podio-page".into(),
            uid: 998,
            home: home.clone(),
            config_dir: home.join(".config/podio"),
            ports: vec![8782],
            tools: [
                ("podio".into(), "/usr/local/bin/podio".into()),
                ("urzua".into(), "/usr/local/bin/urzua".into()),
                ("dak".into(), "/usr/local/bin/dak".into()),
            ]
            .into(),
            merging_logins: vec!["person".into()],
            credentials: vec![home.join(".config/gh/hosts.yml")],
            repos: vec!["acme/web".into()],
            proxy_uid: Some(0),
            public_dir: None,
            broker_dir: Some("/run/podio".into()),
            scopes: vec!["acme".into()],
        };
        let mut stats = BTreeMap::new();
        for d in [
            "/",
            "/etc",
            "/etc/podio-page",
            "/usr",
            "/usr/bin",
            "/bin",
            "/usr/local",
            "/usr/local/bin",
            "/var",
            "/var/lib",
        ] {
            stats.insert(PathBuf::from(d), ROOT_DIR);
        }
        for f in [
            "/etc/podio-page/page.json",
            "/usr/local/bin/podio",
            "/usr/local/bin/urzua",
            "/usr/local/bin/dak",
        ] {
            stats.insert(
                PathBuf::from(f),
                Stat {
                    mode: 0o644,
                    ..ROOT_DIR
                },
            );
        }
        let own = Stat {
            uid: 998,
            mode: 0o700,
            acl: false,
        };
        for p in [
            "/var/lib/podio-page",
            "/var/lib/podio-page/.config",
            "/var/lib/podio-page/.config/podio",
            "/var/lib/podio-page/.config/gh",
        ] {
            stats.insert(PathBuf::from(p), own);
        }
        stats.insert(
            PathBuf::from("/var/lib/podio-page/.config/gh/hosts.yml"),
            Stat { mode: 0o600, ..own },
        );
        let fake = Fake {
            uid: 998,
            home,
            exe: "/usr/local/bin/podio".into(),
            links: BTreeMap::new(),
            stats,
        };
        (install, fake)
    }

    #[test]
    fn only_a_recorded_decision_tool_runs_as_a_repo_command() {
        let (i, _) = sealed();
        assert_eq!(
            program_in(&i, "urzua"),
            Ok(PathBuf::from("/usr/local/bin/urzua"))
        );
        // podio acts as the page, so a repo's config may never name it.
        for bad in ["npm", "./urzua", "/usr/local/bin/urzua", "sh", "podio"] {
            assert!(program_in(&i, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_tool_gets_only_the_pages_environment_and_gits_pins() {
        let (i, _) = sealed();
        let mut cmd = std::process::Command::new("git");
        cmd.env("GIT_SSH_COMMAND", "evil");
        tool_env(&mut cmd, &i);
        let envs: std::collections::BTreeMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let get = |k: &str| envs.get(k).cloned().flatten();
        assert_eq!(get("GIT_SSH_COMMAND"), None, "cleared");
        assert_eq!(get("PATH").as_deref(), Some(PATH));
        assert_eq!(get("HOME").as_deref(), Some("/var/lib/podio-page"));
        assert_eq!(
            get("GIT_AUTHOR_EMAIL").as_deref(),
            Some("person@users.noreply.github.com")
        );
        assert_eq!(get("GIT_CONFIG_COUNT").as_deref(), Some("4"));
        assert_eq!(get("GIT_CONFIG_KEY_0").as_deref(), Some("core.hooksPath"));
        assert_eq!(get("GIT_CONFIG_VALUE_0").as_deref(), Some("/dev/null"));
    }

    #[test]
    fn a_connections_owner_is_read_from_proc_net_tcp() {
        // 127.0.0.1:8782 is the page; 127.0.0.1:40000 (9C40) and :40001 (9C41) are clients.
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:224E 00000000:0000 0A 00000000:00000000 00:00000000 00000000   998        0 1 1\n\
   1: 0100007F:9C40 0100007F:224E 01 00000000:00000000 00:00000000 00000000     0        0 2 1\n\
   2: 0100007F:9C41 0100007F:224E 01 00000000:00000000 00:00000000 00000000  1000        0 3 1\n\
   3: 0100007F:224E 0100007F:9C41 01 00000000:00000000 00:00000000 00000000   998        0 4 1\n\
   4: 0100007F:9C42 0100007F:224E 06 00000000:00000000 00:00000000 00000000     0        0 0 3\n\
   5: 0100007F:9C43 0100007F:224E 05 00000000:00000000 00:00000000 00000000     0        0 0 3\n";
        let page: std::net::SocketAddrV4 = "127.0.0.1:8782".parse().unwrap();
        let at = |p: u16| std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, p);
        assert_eq!(peer_owner_in(table, at(40000), page), Some(0));
        assert_eq!(peer_owner_in(table, at(40001), page), Some(1000));
        assert_eq!(peer_owner_in(table, at(40002), page), None);
        // A closed client (TIME_WAIT, FIN_WAIT2) shows uid 0 whoever owned it: never the proxy.
        assert_eq!(peer_owner_in(table, at(40003), page), None);
        assert_eq!(peer_owner_in(table, at(40004), page), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_connection_from_another_uid_is_closed_and_the_proxys_is_served() {
        use axum::serve::Listener as _;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // SAFETY: getuid has no preconditions.
        let me = unsafe { libc::getuid() };
        rt.block_on(async {
            for (uid, served) in [(me, true), (me.wrapping_add(1), false)] {
                let inner = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = inner.local_addr().unwrap();
                let mut l = ProxyOnly {
                    inner,
                    uid,
                    refused: 0,
                };
                let client = tokio::net::TcpStream::connect(addr).await.unwrap();
                let got =
                    tokio::time::timeout(std::time::Duration::from_millis(500), l.accept()).await;
                assert_eq!(got.is_ok(), served, "uid {uid}");
                if !served {
                    // The refused connection was closed unread.
                    let mut b = [0u8; 1];
                    let closed =
                        tokio::time::timeout(std::time::Duration::from_millis(500), async {
                            loop {
                                client.readable().await.unwrap();
                                match client.try_read(&mut b) {
                                    Ok(n) => return n,
                                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                                    Err(_) => return 0,
                                }
                            }
                        })
                        .await;
                    assert_eq!(closed.ok(), Some(0), "closed");
                }
            }
        });
    }

    #[test]
    fn a_client_that_writes_and_closes_doesnt_pass_as_root() {
        use axum::serve::Listener as _;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let inner = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = inner.local_addr().unwrap();
            // Root's uid: a closed client socket is listed as uid 0 whoever owned it.
            let mut l = ProxyOnly {
                inner,
                uid: 0,
                refused: 0,
            };
            let client = std::net::TcpStream::connect(addr).unwrap();
            std::io::Write::write_all(&mut &client, b"GET /whoami HTTP/1.0\r\n\r\n").unwrap();
            drop(client);
            std::thread::sleep(std::time::Duration::from_millis(100));
            let got = tokio::time::timeout(std::time::Duration::from_millis(500), l.accept()).await;
            assert!(got.is_err(), "a closed client was served as uid 0");
        });
    }

    #[test]
    fn an_install_without_its_proxy_refuses_to_serve() {
        let (mut i, f) = sealed();
        i.proxy_uid = None;
        assert!(refusals(&i, &f).iter().any(|r| r.contains("no proxy_uid")));
        i.proxy_uid = Some(998);
        assert!(refusals(&i, &f)
            .iter()
            .any(|r| r.contains("page's own uid")));
    }

    #[test]
    fn only_a_recorded_repo_is_cloned() {
        let (mut i, _) = sealed();
        i.repos = vec!["Acme/Web".into()];
        assert!(repo_allowed_in(&i, "acme/web").is_ok());
        for bad in ["attacker/web", "acme/../x", "acme", "acme/web/x", "../acme"] {
            assert!(repo_allowed_in(&i, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_environment_that_redirects_a_tool_refuses_to_serve() {
        let got = env_refusals(
            [
                "PATH",
                "HOME",
                "GIT_SSH_COMMAND",
                "GH_TOKEN",
                "LD_PRELOAD",
                "https_proxy",
                "PODIO_GARITA",
                "PODIO_STATE_ROOT",
            ]
            .into_iter()
            .map(String::from),
        );
        assert_eq!(
            got,
            vec![
                "GIT_SSH_COMMAND is set",
                "GH_TOKEN is set",
                "LD_PRELOAD is set",
                "https_proxy is set",
                "PODIO_GARITA is set"
            ]
        );
    }

    #[test]
    fn a_sealed_install_serves() {
        let (i, f) = sealed();
        assert_eq!(refusals(&i, &f), Vec::<String>::new());
    }

    #[test]
    fn anything_an_agent_could_change_refuses_to_serve() {
        let check = |tweak: &dyn Fn(&mut Install, &mut Fake), needle: &str| {
            let (mut i, mut f) = sealed();
            tweak(&mut i, &mut f);
            let r = refusals(&i, &f);
            assert!(r.iter().any(|p| p.contains(needle)), "{needle}: {r:?}");
        };
        check(&|_, f| f.uid = 1000, "runs as uid 1000");
        check(&|i, f| (i.uid, f.uid) = (0, 0), "runs as root");
        check(
            &|_, f| f.exe = "/home/agent/.local/bin/podio".into(),
            "/home/agent/.local/bin/podio doesn't exist",
        );
        check(
            &|_, f| {
                f.stats.insert(
                    "/usr/local/bin/urzua".into(),
                    Stat {
                        uid: 1000,
                        mode: 0o755,
                        acl: false,
                    },
                );
            },
            "/usr/local/bin/urzua is owned by uid 1000",
        );
        check(
            &|_, f| {
                f.stats.insert(
                    "/usr/local/bin".into(),
                    Stat {
                        mode: 0o775,
                        ..ROOT_DIR
                    },
                );
            },
            "/usr/local/bin is writable by group or others",
        );
        check(
            &|_, f| {
                f.stats.insert(
                    "/etc/podio-page".into(),
                    Stat {
                        acl: true,
                        ..ROOT_DIR
                    },
                );
            },
            "/etc/podio-page (on the way to /etc/podio-page/page.json) carries an ACL",
        );
        check(
            &|_, f| {
                f.links
                    .insert("/usr/local/bin/dak".into(), "/home/agent/bin/dak".into());
                f.stats.insert(
                    "/home/agent/bin/dak".into(),
                    Stat {
                        uid: 1000,
                        mode: 0o755,
                        acl: false,
                    },
                );
            },
            "/usr/local/bin/dak is owned by uid 1000",
        );
        check(&|i, _| drop(i.tools.remove("urzua")), "records no urzua");
        check(
            &|_, f| f.home = "/home/agent".into(),
            "HOME is not the page's home",
        );
        check(
            &|_, f| {
                f.stats.insert(
                    "/var/lib/podio-page/.config/podio".into(),
                    Stat {
                        uid: 998,
                        mode: 0o750,
                        acl: false,
                    },
                );
            },
            ".config/podio is open to group or others",
        );
        check(
            &|_, f| {
                f.stats.insert(
                    "/var/lib/podio-page/.config/gh/hosts.yml".into(),
                    Stat {
                        uid: 1000,
                        mode: 0o600,
                        acl: false,
                    },
                );
            },
            "hosts.yml is owned by uid 1000",
        );
    }
}
