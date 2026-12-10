//! What `podio doctor` checks of RFC-7's page user: that the agent user can't read or replace the
//! page's files, and the preconditions (no passwordless sudo, no root-equivalent group,
//! `ptrace_scope` at least 1), which it reports as warnings.

use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::exec::{Call, Sys};
use crate::web::install::ROOT_EQUIVALENT;
use crate::web::isolation::{
    self, Account, CREDENTIALS_DIR, ETC_DIR, LIB_DIR, PAGE_USER, PRIVATE_DIR, RUN_DIR, STATE_DIR,
    UNIT,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Meta {
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
}

/// What doctor reads of the machine; tests stand in for it.
pub(crate) trait Probe {
    fn stat(&self, path: &Path) -> Option<Meta>;
    /// Whether this process (the agent user) can read `path`.
    fn readable(&self, path: &Path) -> bool;
    fn read(&self, path: &Path) -> Option<String>;
    fn entries(&self, dir: &Path) -> Vec<PathBuf>;
    fn exists(&self, path: &Path) -> bool;
    fn page_user(&self) -> Option<Account>;
    fn agent(&self) -> Option<Account>;
    fn groups(&self, user: &str) -> Vec<String>;
    fn passwordless_sudo(&self) -> bool;
}

/// One doctor check: its name, whether it passed and how to fix it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Check {
    pub name: String,
    pub ok: bool,
    pub fix: String,
}

#[derive(Debug, Default)]
pub(crate) struct Assessment {
    pub checks: Vec<Check>,
    pub warnings: Vec<String>,
    /// None on a machine without a status page.
    pub isolated: Option<bool>,
}

impl Assessment {
    fn check(&mut self, name: impl Into<String>, ok: bool, fix: impl Into<String>) {
        self.checks.push(Check {
            name: name.into(),
            ok,
            fix: fix.into(),
        });
    }
}

fn none_of(mode: u32, bits: u32) -> bool {
    mode & bits == 0
}

fn private_to(m: Option<Meta>, uid: u32) -> bool {
    m.is_some_and(|m| m.uid == uid && none_of(m.mode, 0o077))
}

fn root_only_writes(m: Option<Meta>) -> bool {
    m.is_some_and(|m| m.uid == 0 && none_of(m.mode, 0o022))
}

fn exec_start(unit: &str) -> Option<PathBuf> {
    unit.lines()
        .find_map(|l| l.strip_prefix("ExecStart="))
        .and_then(|l| l.split_whitespace().next())
        .map(PathBuf::from)
}

fn page_files(p: &dyn Probe, a: &mut Assessment, page: &Account, agent: &Account) {
    let install = "podio page install --print, then run it with sudo sh";
    a.check(
        "page user is not the agent user",
        page.uid != agent.uid,
        format!("run the agents as a user other than {PAGE_USER}"),
    );
    a.check(
        format!("agent user is not in the {PAGE_USER} group"),
        !p.groups(&agent.name).iter().any(|g| g == PAGE_USER),
        format!("sudo gpasswd -d {} {PAGE_USER}", agent.name),
    );
    let state = Path::new(STATE_DIR);
    a.check(
        format!("{STATE_DIR} lists nothing to the agent user"),
        p.stat(state)
            .is_some_and(|m| m.uid == page.uid && none_of(m.mode, 0o066)),
        install,
    );
    let private = Path::new(PRIVATE_DIR);
    a.check(
        format!("{PRIVATE_DIR} can't be read by the agent user"),
        private_to(p.stat(private), page.uid) && !p.readable(private),
        install,
    );
    let creds = Path::new(CREDENTIALS_DIR);
    a.check(
        format!("{CREDENTIALS_DIR} can't be read by the agent user"),
        private_to(p.stat(creds), 0) && !p.readable(creds),
        install,
    );
    let unit = Path::new(UNIT);
    let bin = p.read(unit).as_deref().and_then(exec_start);
    a.check(
        "page unit and binary are root's and only root writes them",
        root_only_writes(p.stat(unit))
            && root_only_writes(p.stat(Path::new(LIB_DIR)))
            && bin.is_some_and(|b| b.starts_with(LIB_DIR) && root_only_writes(p.stat(&b))),
        install,
    );
    for env in p.entries(Path::new(ETC_DIR)) {
        let Some(scope) = env
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".env"))
        else {
            continue;
        };
        let dir = Path::new(RUN_DIR).join(scope);
        a.check(
            format!("broker socket directory for {scope} is the agent's, group {PAGE_USER}"),
            p.stat(&dir)
                .is_some_and(|m| m.uid == agent.uid && m.gid == page.gid && none_of(m.mode, 0o007)),
            install,
        );
        let sock = isolation::socket_path(scope);
        if !p.exists(&sock) {
            a.warnings.push(format!(
                "no broker socket at {}: start podio page broker {scope}",
                sock.display()
            ));
        }
    }
}

fn preconditions(p: &dyn Probe, a: &mut Assessment, agent: &Account) {
    if p.passwordless_sudo() {
        a.warnings.push(format!(
            "{} has passwordless sudo, so an agent can become the page user; remove it (RFC-7 §1)",
            agent.name
        ));
    }
    for g in p.groups(&agent.name) {
        if ROOT_EQUIVALENT.contains(&g.as_str()) {
            a.warnings.push(format!(
                "{} is in {g}, which is root-equivalent; remove it (RFC-7 §1)",
                agent.name
            ));
        }
    }
    let ptrace = p
        .read(Path::new("/proc/sys/kernel/yama/ptrace_scope"))
        .and_then(|t| t.trim().parse::<u32>().ok());
    match ptrace {
        Some(n) if n >= 1 => {}
        Some(n) => a.warnings.push(format!(
            "kernel.yama.ptrace_scope is {n}; set it to at least 1 (RFC-7 §1)"
        )),
        None => a.warnings.push(
            "kernel.yama.ptrace_scope can't be read (no Yama?); it must be at least 1 (RFC-7 §1)"
                .into(),
        ),
    }
}

/// The page user's checks when it exists, and the preconditions on any machine with a page.
pub(crate) fn assess(p: &dyn Probe, has_pages: bool) -> Assessment {
    let mut a = Assessment::default();
    let page = p.page_user();
    if page.is_none() && !has_pages {
        return a;
    }
    let Some(agent) = p.agent() else {
        a.warnings
            .push("can't find this user's account, so page isolation is unknown".into());
        a.isolated = Some(false);
        return a;
    };
    match &page {
        Some(page) => page_files(p, &mut a, page, &agent),
        None => a.warnings.push(format!(
            "status pages run as {}, the agents' user: no {PAGE_USER} user yet (RFC-7; podio page install --print)",
            agent.name
        )),
    }
    preconditions(p, &mut a, &agent);
    a.isolated = Some(page.is_some() && a.warnings.is_empty() && a.checks.iter().all(|c| c.ok));
    a
}

/// The machine itself, through `sys` for the commands.
pub(crate) struct Real<'a>(pub &'a dyn Sys);

impl Probe for Real<'_> {
    fn stat(&self, path: &Path) -> Option<Meta> {
        std::fs::metadata(path).ok().map(|m| Meta {
            uid: m.uid(),
            gid: m.gid(),
            mode: m.mode() & 0o7777,
        })
    }

    fn readable(&self, path: &Path) -> bool {
        let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
        unsafe { libc::access(c.as_ptr(), libc::R_OK) == 0 }
    }

    fn read(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn entries(&self, dir: &Path) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        out.sort();
        out
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn page_user(&self) -> Option<Account> {
        isolation::account(PAGE_USER)
    }

    fn agent(&self) -> Option<Account> {
        isolation::this_account()
    }

    fn groups(&self, user: &str) -> Vec<String> {
        self.0
            .run(&Call::new(&["id", "-nG", user]).timeout(Duration::from_secs(5)))
            .ok()
            .filter(super::exec::Ran::ok)
            .map(|r| r.stdout.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    }

    fn passwordless_sudo(&self) -> bool {
        super::which("sudo", &[]).is_some()
            && self
                .0
                .run(&Call::new(&["sudo", "-n", "true"]).timeout(Duration::from_secs(5)))
                .is_ok_and(|r| r.ok())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct Stub {
        stats: HashMap<PathBuf, Meta>,
        readable: Vec<PathBuf>,
        files: HashMap<PathBuf, String>,
        dirs: HashMap<PathBuf, Vec<PathBuf>>,
        page: Option<Account>,
        groups: Vec<String>,
        sudo: bool,
    }

    fn acct(name: &str, uid: u32, gid: u32) -> Account {
        Account {
            name: name.into(),
            uid,
            gid,
            home: PathBuf::from(format!("/home/{name}")),
        }
    }

    impl Probe for Stub {
        fn stat(&self, path: &Path) -> Option<Meta> {
            self.stats.get(path).copied()
        }
        fn readable(&self, path: &Path) -> bool {
            self.readable.iter().any(|p| p == path)
        }
        fn read(&self, path: &Path) -> Option<String> {
            self.files.get(path).cloned()
        }
        fn entries(&self, dir: &Path) -> Vec<PathBuf> {
            self.dirs.get(dir).cloned().unwrap_or_default()
        }
        fn exists(&self, path: &Path) -> bool {
            self.stats.contains_key(path)
        }
        fn page_user(&self) -> Option<Account> {
            self.page.clone()
        }
        fn agent(&self) -> Option<Account> {
            Some(acct("beau", 1000, 1000))
        }
        fn groups(&self, _user: &str) -> Vec<String> {
            self.groups.clone()
        }
        fn passwordless_sudo(&self) -> bool {
            self.sudo
        }
    }

    fn meta(uid: u32, gid: u32, mode: u32) -> Meta {
        Meta { uid, gid, mode }
    }

    /// A machine set up as `podio page install` leaves it, with Yama at 1.
    fn installed() -> Stub {
        let bin = PathBuf::from("/usr/local/lib/podio/podio-abababababab");
        let mut s = Stub {
            page: Some(acct(PAGE_USER, 990, 990)),
            groups: vec!["beau".into()],
            ..Stub::default()
        };
        for (p, m) in [
            (STATE_DIR, meta(990, 990, 0o711)),
            (PRIVATE_DIR, meta(990, 990, 0o700)),
            (CREDENTIALS_DIR, meta(0, 0, 0o700)),
            (UNIT, meta(0, 0, 0o644)),
            (LIB_DIR, meta(0, 0, 0o755)),
            ("/usr/local/lib/podio/podio-abababababab", meta(0, 0, 0o755)),
            ("/run/podio/urzuahq", meta(1000, 990, 0o2750)),
            ("/run/podio/urzuahq/page.sock", meta(1000, 990, 0o660)),
        ] {
            s.stats.insert(PathBuf::from(p), m);
        }
        s.files.insert(
            PathBuf::from(UNIT),
            format!("[Service]\nExecStart={} serve %i --port 1\n", bin.display()),
        );
        s.files.insert(
            PathBuf::from("/proc/sys/kernel/yama/ptrace_scope"),
            "1\n".into(),
        );
        s.dirs.insert(
            PathBuf::from(ETC_DIR),
            vec![
                PathBuf::from("/etc/podio-page/urzuahq.env"),
                PathBuf::from("/etc/podio-page/credentials"),
            ],
        );
        s
    }

    fn failed(a: &Assessment) -> Vec<String> {
        a.checks
            .iter()
            .filter(|c| !c.ok)
            .map(|c| c.name.clone())
            .collect()
    }

    #[test]
    fn a_machine_without_a_page_gets_no_page_checks() {
        let a = assess(&Stub::default(), false);
        assert!(a.checks.is_empty() && a.warnings.is_empty());
        assert_eq!(a.isolated, None);
    }

    #[test]
    fn an_installed_page_user_with_the_preconditions_is_isolated() {
        let a = assess(&installed(), true);
        assert_eq!(failed(&a), Vec::<String>::new());
        assert_eq!(a.warnings, Vec::<String>::new());
        assert_eq!(a.isolated, Some(true));
        assert!(a.checks.len() >= 7, "{:?}", a.checks);
    }

    #[test]
    fn private_files_the_agent_can_read_fail() {
        let mut s = installed();
        s.stats
            .insert(PathBuf::from(PRIVATE_DIR), meta(990, 990, 0o750));
        let a = assess(&s, true);
        assert_eq!(
            failed(&a),
            vec![format!("{PRIVATE_DIR} can't be read by the agent user")]
        );
        assert_eq!(a.isolated, Some(false));

        let mut s = installed();
        s.readable.push(PathBuf::from(CREDENTIALS_DIR));
        assert_eq!(
            failed(&assess(&s, true)),
            vec![format!("{CREDENTIALS_DIR} can't be read by the agent user")]
        );

        let mut s = installed();
        s.stats
            .insert(PathBuf::from(STATE_DIR), meta(990, 990, 0o755));
        assert_eq!(
            failed(&assess(&s, true)),
            vec![format!("{STATE_DIR} lists nothing to the agent user")]
        );
    }

    #[test]
    fn a_page_binary_the_agent_could_swap_fails() {
        let mut s = installed();
        s.stats.insert(
            PathBuf::from("/usr/local/lib/podio/podio-abababababab"),
            meta(1000, 1000, 0o755),
        );
        assert_eq!(
            failed(&assess(&s, true)),
            vec!["page unit and binary are root's and only root writes them".to_string()]
        );
        let mut s = installed();
        s.files.insert(
            PathBuf::from(UNIT),
            "ExecStart=/home/beau/.local/bin/podio serve %i\n".into(),
        );
        assert_eq!(failed(&assess(&s, true)).len(), 1);
    }

    #[test]
    fn the_agent_in_the_page_group_or_as_the_page_user_fails() {
        let mut s = installed();
        s.groups.push(PAGE_USER.into());
        assert_eq!(
            failed(&assess(&s, true)),
            vec![format!("agent user is not in the {PAGE_USER} group")]
        );
        let mut s = installed();
        s.page = Some(acct(PAGE_USER, 1000, 990));
        assert!(failed(&assess(&s, true)).contains(&"page user is not the agent user".to_string()));
    }

    #[test]
    fn a_socket_directory_others_can_enter_fails_and_a_missing_broker_warns() {
        let mut s = installed();
        s.stats
            .insert(PathBuf::from("/run/podio/urzuahq"), meta(1000, 990, 0o2755));
        s.stats.remove(Path::new("/run/podio/urzuahq/page.sock"));
        let a = assess(&s, true);
        assert_eq!(
            failed(&a),
            vec![format!(
                "broker socket directory for urzuahq is the agent's, group {PAGE_USER}"
            )]
        );
        assert!(a
            .warnings
            .iter()
            .any(|w| w.contains("podio page broker urzuahq")));
    }

    #[test]
    fn the_preconditions_are_warnings_not_failures() {
        let mut s = installed();
        s.sudo = true;
        s.groups = vec!["beau".into(), "docker".into(), "lxd".into()];
        s.files.insert(
            PathBuf::from("/proc/sys/kernel/yama/ptrace_scope"),
            "0\n".into(),
        );
        let a = assess(&s, true);
        assert_eq!(failed(&a), Vec::<String>::new());
        assert_eq!(a.warnings.len(), 4, "{:?}", a.warnings);
        assert!(a.warnings[0].contains("passwordless sudo"));
        assert!(a.warnings.iter().any(|w| w.contains("docker")));
        assert!(a.warnings.iter().any(|w| w.contains("lxd")));
        assert!(a.warnings.iter().any(|w| w.contains("ptrace_scope is 0")));
        assert_eq!(a.isolated, Some(false));
    }

    #[test]
    fn todays_page_as_the_agent_user_is_reported_not_isolated() {
        let mut s = Stub::default();
        s.files.insert(
            PathBuf::from("/proc/sys/kernel/yama/ptrace_scope"),
            "1\n".into(),
        );
        let a = assess(&s, true);
        assert!(a.checks.is_empty());
        assert_eq!(a.warnings.len(), 1);
        assert!(a.warnings[0].contains("no podio-page user"));
        assert_eq!(a.isolated, Some(false));
    }
}
