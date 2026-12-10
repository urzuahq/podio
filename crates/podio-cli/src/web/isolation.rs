//! RFC-7's page user: where its files live, and how `podio serve` finds its passkeys and its GitHub
//! token. Without `PODIO_PAGE_DIR` the page keeps today's `~/.config/podio` and the agents' `gh`.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

pub(crate) const PAGE_USER: &str = "podio-page";
pub(crate) const STATE_DIR: &str = "/var/lib/podio-page";
pub(crate) const PRIVATE_DIR: &str = "/var/lib/podio-page/private";
pub(crate) const PUBLIC_DIR: &str = "/var/lib/podio-page/public";
pub(crate) const ETC_DIR: &str = "/etc/podio-page";
pub(crate) const CREDENTIALS_DIR: &str = "/etc/podio-page/credentials";
pub(crate) const TOKEN: &str = "gh-token";
pub(crate) const LIB_DIR: &str = "/usr/local/lib/podio";
pub(crate) const RUN_DIR: &str = "/run/podio";
pub(crate) const UNIT: &str = "/etc/systemd/system/podio-page@.service";

/// A user account from the passwd database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

fn account_from(pw: &libc::passwd) -> Option<Account> {
    // SAFETY: getpwnam_r/getpwuid_r filled pw_name with a NUL-terminated string inside the buffer.
    let name = unsafe { CStr::from_ptr(pw.pw_name) };
    // SAFETY: as above, for pw_dir.
    let home = unsafe { CStr::from_ptr(pw.pw_dir) };
    Some(Account {
        name: name.to_str().ok()?.to_string(),
        uid: pw.pw_uid,
        gid: pw.pw_gid,
        home: PathBuf::from(OsStr::from_bytes(home.to_bytes())),
    })
}

fn lookup(
    call: impl Fn(*mut libc::passwd, *mut libc::c_char, usize, *mut *mut libc::passwd) -> i32,
) -> Option<Account> {
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: passwd is plain data; an all-zero value is valid and is overwritten on success.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let rc = call(&mut pw, buf.as_mut_ptr(), buf.len(), &mut found);
    if rc != 0 || found.is_null() {
        return None;
    }
    account_from(&pw)
}

/// The account called `name`, if this machine has one.
pub(crate) fn account(name: &str) -> Option<Account> {
    let c = CString::new(name).ok()?;
    lookup(|pw, buf, len, found| {
        // SAFETY: every pointer is valid for the call and `len` is the buffer's length.
        unsafe { libc::getpwnam_r(c.as_ptr(), pw, buf, len, found) }
    })
}

/// The account that owns this process.
pub(crate) fn this_account() -> Option<Account> {
    let uid = euid();
    lookup(|pw, buf, len, found| {
        // SAFETY: every pointer is valid for the call and `len` is the buffer's length.
        unsafe { libc::getpwuid_r(uid, pw, buf, len, found) }
    })
}

pub(crate) fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and touches no memory.
    unsafe { libc::geteuid() }
}

fn var(env: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Option<OsString> {
    env(name).filter(|v| !v.is_empty())
}

/// The page user's uid: `PODIO_PAGE_UID`, else the `podio-page` account's. The broker accepts
/// only this uid on its socket.
pub(crate) fn page_uid() -> Option<u32> {
    match std::env::var("PODIO_PAGE_UID")
        .ok()
        .filter(|v| !v.is_empty())
    {
        Some(v) => v.parse().ok(),
        None => account(PAGE_USER).map(|a| a.uid),
    }
}

/// The broker's socket for `scope`: `PODIO_PAGE_SOCKET`, else `/run/podio/<scope>/page.sock`.
pub(crate) fn socket_path(scope: &str) -> PathBuf {
    std::env::var_os("PODIO_PAGE_SOCKET")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || Path::new(RUN_DIR).join(scope).join("page.sock"),
            PathBuf::from,
        )
}

/// A directory only `uid` can enter: owned by it, nothing for group or others.
pub(crate) fn check_private(dir: &Path, uid: u32) -> Result<(), String> {
    let m = std::fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !m.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    if m.uid() != uid {
        return Err(format!(
            "{} is owned by uid {}, not this process's uid {uid}",
            dir.display(),
            m.uid()
        ));
    }
    if m.mode() & 0o077 != 0 {
        return Err(format!(
            "{} is mode {:o}; the page's passkeys need 0700",
            dir.display(),
            m.mode() & 0o7777
        ));
    }
    Ok(())
}

/// Where passkeys, sessions and the enrollment code live: `PODIO_PAGE_DIR` (the page user's
/// private directory, which must be 0700 and this process's), else `~/.config/podio`. The page
/// user itself must be configured: it never falls back to a home directory.
pub(crate) fn passkey_dir(
    env: &dyn Fn(&str) -> Option<OsString>,
    euid: u32,
    page_uid: Option<u32>,
) -> Result<PathBuf, String> {
    if let Some(dir) = var(env, "PODIO_PAGE_DIR") {
        let dir = PathBuf::from(dir);
        if !dir.is_absolute() {
            return Err(format!(
                "PODIO_PAGE_DIR {}: an absolute path",
                dir.display()
            ));
        }
        check_private(&dir, euid)?;
        return Ok(dir);
    }
    if page_uid == Some(euid) {
        return Err(format!(
            "running as {PAGE_USER} without PODIO_PAGE_DIR; start the page from podio-page@<scope>.service"
        ));
    }
    let home = var(env, "HOME").ok_or("no HOME")?;
    Ok(PathBuf::from(home).join(".config/podio"))
}

/// The page's own GitHub token, from the systemd credential `gh-token` (`LoadCredential=`), or
/// None when the unit passes none, and `gh` keeps its own login as today.
pub(crate) fn gh_token(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Option<String>, String> {
    let Some(dir) = var(env, "CREDENTIALS_DIRECTORY") else {
        return Ok(None);
    };
    let path = PathBuf::from(dir).join(TOKEN);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("can't read the credential {}: {e}", path.display())),
    };
    let token = text.trim();
    if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("the credential {} is not a token", path.display()));
    }
    Ok(Some(token.to_string()))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("podio-isolation-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn env_of(pairs: &[(&str, &Path)]) -> impl Fn(&str) -> Option<OsString> {
        let m: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.as_os_str().to_owned()))
            .collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn passkeys_stay_in_the_home_config_when_nothing_is_configured() {
        let env = env_of(&[("HOME", Path::new("/home/a"))]);
        assert_eq!(
            passkey_dir(&env, 1000, None).unwrap(),
            PathBuf::from("/home/a/.config/podio")
        );
        assert_eq!(
            passkey_dir(&env, 1000, Some(990)).unwrap(),
            PathBuf::from("/home/a/.config/podio")
        );
    }

    #[test]
    fn the_configured_page_dir_wins_over_home() {
        let d = temp("configured");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let env = env_of(&[("HOME", Path::new("/home/a")), ("PODIO_PAGE_DIR", &d)]);
        assert_eq!(passkey_dir(&env, euid(), None).unwrap(), d);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_configured_page_dir_others_can_enter_is_refused_not_skipped() {
        let d = temp("open");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o750)).unwrap();
        let env = env_of(&[("HOME", Path::new("/home/a")), ("PODIO_PAGE_DIR", &d)]);
        let e = passkey_dir(&env, euid(), None).unwrap_err();
        assert!(e.contains("0700"), "{e}");
        let e = passkey_dir(&env, euid().wrapping_add(1), None).unwrap_err();
        assert!(e.contains("owned by"), "{e}");
        let missing = env_of(&[("PODIO_PAGE_DIR", &d.join("nope"))]);
        assert!(passkey_dir(&missing, euid(), None).is_err());
        let relative = env_of(&[("PODIO_PAGE_DIR", Path::new("rel"))]);
        assert!(passkey_dir(&relative, euid(), None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_page_user_never_falls_back_to_a_home_directory() {
        let env = env_of(&[("HOME", Path::new("/var/lib/podio-page"))]);
        let e = passkey_dir(&env, 990, Some(990)).unwrap_err();
        assert!(e.contains("PODIO_PAGE_DIR"), "{e}");
    }

    #[test]
    fn the_token_comes_from_the_systemd_credential_directory_only() {
        assert_eq!(gh_token(&env_of(&[])).unwrap(), None);
        let d = temp("creds");
        let env = env_of(&[("CREDENTIALS_DIRECTORY", &d)]);
        assert_eq!(gh_token(&env).unwrap(), None, "no gh-token credential");
        std::fs::write(d.join(TOKEN), "github_pat_abc123\n").unwrap();
        assert_eq!(
            gh_token(&env).unwrap().as_deref(),
            Some("github_pat_abc123")
        );
        std::fs::write(d.join(TOKEN), "two words\n").unwrap();
        assert!(gh_token(&env).is_err());
        std::fs::write(d.join(TOKEN), "\n").unwrap();
        assert!(gh_token(&env).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_broker_socket_is_per_scope_under_run_podio() {
        if std::env::var_os("PODIO_PAGE_SOCKET").is_none() {
            assert_eq!(
                socket_path("urzuahq"),
                PathBuf::from("/run/podio/urzuahq/page.sock")
            );
        }
    }

    #[test]
    fn accounts_are_read_from_the_passwd_database() {
        let me = this_account().expect("this process has an account");
        assert_eq!(me.uid, euid());
        assert_eq!(account(&me.name).map(|a| a.uid), Some(me.uid));
        assert_eq!(account("no such user, surely"), None);
    }
}
