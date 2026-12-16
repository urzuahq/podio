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

/// The program to run for a repo-configured command whose argv[0] is `name`. Outside an isolated
/// page, `name` itself. In one, only a decision tool the install records, by its root-owned
/// path: those read the tree as data, while anything else would run an agent's code as the page.
pub(crate) fn program(name: &str) -> Result<PathBuf, String> {
    let Some(i) = install() else {
        return Ok(PathBuf::from(name));
    };
    program_in(i, name)
}

fn program_in(i: &Install, name: &str) -> Result<PathBuf, String> {
    match i.tools.get(name) {
        Some(p) if !name.contains('/') => Ok(p.clone()),
        _ => Err(format!(
            "`{name}` is not one of the decision tools the isolated page runs ({}); the repo's CI runs it instead",
            i.tools.keys().cloned().collect::<Vec<_>>().join(", ")
        )),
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
pub(crate) fn enter() -> Result<(), String> {
    let install = seal::read_install()?;
    let problems = refusals(&install, &Live);
    if !problems.is_empty() {
        return Err(format!(
            "won't serve isolated: {}. See spec/page.md, Agents on an untrusted box",
            problems.join("; ")
        ));
    }
    // SAFETY: called once, before the server runtime starts any other thread.
    unsafe { std::env::set_var("PATH", PATH) };
    for v in GIT_ENV {
        // SAFETY: as above, no other thread exists yet.
        unsafe { std::env::remove_var(v) };
    }
    let _ = ISOLATED.set(install);
    Ok(())
}

/// Variables that would point git somewhere other than the page's own clone and config.
const GIT_ENV: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_GLOBAL",
    "GIT_EXEC_PATH",
];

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

/// Whether `p` has an extended access ACL; a mode-only ACL isn't stored as one.
fn has_acl(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
        return true;
    };
    // SAFETY: both strings are NUL-terminated; a null buffer of size 0 asks only for the size.
    let n = unsafe {
        libc::lgetxattr(
            c.as_ptr(),
            c"system.posix_acl_access".as_ptr(),
            std::ptr::null_mut(),
            0,
        )
    };
    n > 0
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
        for bad in ["npm", "./urzua", "/usr/local/bin/urzua", "sh"] {
            assert!(program_in(&i, bad).is_err(), "{bad}");
        }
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
