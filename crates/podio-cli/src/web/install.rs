//! `podio page install|migrate|rollback --print`: the root steps that move a scope's page to its
//! own Unix user (RFC-7 §3 and §6). podio never runs them; the person reads the script and runs it
//! with `sudo sh`. `PODIO_ROOT` in the scripts prefixes every path they write, for rehearsals.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::isolation::{
    CREDENTIALS_DIR, ETC_DIR, LIB_DIR, PAGE_USER, PRIVATE_DIR, PUBLIC_DIR, RUN_DIR, STATE_DIR,
    TOKEN, UNIT,
};
use crate::machine::status::{page_state, scope_dir};
use crate::scope::Ctx;

/// Groups whose members can become root without a password.
pub(crate) const ROOT_EQUIVALENT: &[&str] = &["docker", "lxd", "incus-admin", "libvirt", "disk"];

#[derive(clap::Args, Debug)]
pub(crate) struct InstallArgs {
    /// Print the script; podio never runs it. Read it, then run it with `sudo sh`.
    #[arg(long)]
    print: bool,
    /// The scopes to set up; else `--scope`, else every scope with a status page here.
    scopes: Vec<String>,
    /// The page's origin, for a single scope; else the URL its status page has today.
    #[arg(long, value_name = "URL")]
    origin: Option<String>,
    /// The podio binary to install for the page; else this one.
    #[arg(long, value_name = "PATH")]
    binary: Option<PathBuf>,
}

#[derive(clap::Args, Debug)]
pub(crate) struct SwitchArgs {
    /// Print the script; podio never runs it. Read it, then run it with `sudo sh`.
    #[arg(long)]
    print: bool,
    /// The scopes to switch; else `--scope`, else every scope with a status page here.
    scopes: Vec<String>,
}

/// One scope's page as the page user serves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScopePage {
    pub scope: String,
    pub port: u16,
    pub origin: String,
}

/// Who the agents are on this machine: the account that owns the stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Agent {
    pub name: String,
    pub home: PathBuf,
}

#[derive(Debug, Clone)]
pub(crate) struct Install {
    pub agent: Agent,
    pub pages: Vec<ScopePage>,
    pub source: PathBuf,
    pub sha256: String,
    pub version: String,
}

impl Install {
    /// `/usr/local/lib/podio/podio-<first 12 hex of the binary's SHA-256>`.
    pub(crate) fn bin(&self) -> String {
        format!("{LIB_DIR}/podio-{}", &self.sha256[..12])
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Switch {
    pub agent: Agent,
    pub scopes: Vec<String>,
}

/// A word for `sh`, in single quotes.
pub(crate) fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn valid_user(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
        && name.len() <= 32
}

/// The template unit every scope's page runs from.
pub(crate) fn unit_file(bin: &str) -> String {
    format!(
        "\
[Unit]
Description=podio status page (%i)
Documentation=https://github.com/urzuahq/podio/blob/main/spec/page.md
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User={PAGE_USER}
Group={PAGE_USER}
ExecStart={bin} serve %i --port ${{PODIO_PAGE_PORT}} --origin ${{PODIO_PAGE_ORIGIN}}
EnvironmentFile={ETC_DIR}/%i.env
Environment=PATH=/usr/local/bin:/usr/bin:/bin
Environment=HOME={PRIVATE_DIR}
Environment=GH_CONFIG_DIR={PRIVATE_DIR}/gh
Environment=PODIO_PAGE_DIR={PRIVATE_DIR}
Environment=PODIO_PAGE_PUBLIC={PUBLIC_DIR}
Environment=PODIO_PAGE_SOCKET={RUN_DIR}/%i/page.sock
LoadCredential={TOKEN}:{CREDENTIALS_DIR}/{TOKEN}
StateDirectory=podio-page
StateDirectoryMode=0711
UMask=0077
Restart=on-failure
RestartSec=5

NoNewPrivileges=yes
CapabilityBoundingSet=
AmbientCapabilities=
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateIPC=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
ProtectProc=invisible
# No ProcSubset=pid or PrivateUsers=: the tailscaled peer check reads owners from /proc/net/tcp.
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RemoveIPC=yes
KeyringMode=private
DevicePolicy=closed
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
SystemCallErrorNumber=EPERM

[Install]
WantedBy=multi-user.target
"
    )
}

pub(crate) fn tmpfiles(agent: &str, scopes: &[String]) -> String {
    let mut s = format!(
        "\
d {STATE_DIR} 0711 {PAGE_USER} {PAGE_USER} -
d {PRIVATE_DIR} 0700 {PAGE_USER} {PAGE_USER} -
d {PUBLIC_DIR} 0755 {PAGE_USER} {PAGE_USER} -
d {RUN_DIR} 0755 root root -
"
    );
    for scope in scopes {
        let _ = writeln!(s, "d {RUN_DIR}/{scope} 2750 {agent} {PAGE_USER} -");
    }
    s
}

const PRELUDE: &str = r#"set -eu
R=${PODIO_ROOT:-}
die() { echo "podio page: $*" >&2; exit 1; }
warn() { echo "podio page: warning: $*" >&2; }
[ "$(id -u)" = 0 ] || die "run this as root: sudo sh $0"
[ -z "$R" ] || warn "PODIO_ROOT is $R: a rehearsal, every path is under it"
"#;

fn header(out: &mut String, what: &str, version: &str, agent: &Agent) {
    let _ = write!(
        out,
        "#!/bin/sh\n# {what}\n# Written by podio {version} for the agent user {name}. Read it, then run it with: sudo sh <file>\n{PRELUDE}AGENT={agent_q}\nAGENT_HOME={home_q}\n",
        name = agent.name,
        agent_q = sh_quote(&agent.name),
        home_q = sh_quote(&agent.home.display().to_string()),
    );
}

fn preconditions(out: &mut String) {
    let groups = ROOT_EQUIVALENT.join("|");
    let _ = write!(
        out,
        r#"
# RFC-7 §1: isolation means nothing if the agent user can become root. Warnings only; podio doctor
# reports them too.
if sudo -n -l -U "$AGENT" 2>/dev/null | grep -q NOPASSWD; then
  warn "$AGENT has passwordless sudo: remove it, or the page user protects nothing"
fi
for g in $(id -nG "$AGENT"); do
  case $g in {groups}) warn "$AGENT is in the root-equivalent group $g: remove it" ;; esac
done
ptrace=$(cat /proc/sys/kernel/yama/ptrace_scope 2>/dev/null || echo 0)
[ "$ptrace" -ge 1 ] || warn "kernel.yama.ptrace_scope is $ptrace; set it to at least 1"
"#
    );
}

pub(crate) fn install_script(p: &Install) -> String {
    let mut s = String::new();
    header(
        &mut s,
        "podio page install: the one-time root setup that lets status pages run as their own user (RFC-7).",
        &p.version,
        &p.agent,
    );
    let scopes: Vec<String> = p.pages.iter().map(|x| x.scope.clone()).collect();
    let bin = p.bin();
    let _ = write!(
        s,
        r#"SRC={src}
SHA256={sha}
BIN={bin}
[ "$AGENT" != {PAGE_USER} ] || die "the agent user can't be the page user"
"#,
        src = sh_quote(&p.source.display().to_string()),
        sha = p.sha256,
    );
    preconditions(&mut s);
    let _ = write!(
        s,
        r#"
# 1. The page user: one per machine, from sysusers.d. Not DynamicUser=, which changes the uid on
#    every start and hides the state under /var/lib/private, so the broker couldn't pin the uid.
install -d -o root -g root -m 0755 "$R/etc/sysusers.d"
cat > "$R/etc/sysusers.d/{PAGE_USER}.conf" <<'EOF'
u {PAGE_USER} - "podio status page" {STATE_DIR}
EOF
chmod 0644 "$R/etc/sysusers.d/{PAGE_USER}.conf"
systemd-sysusers "$R/etc/sysusers.d/{PAGE_USER}.conf"
page_uid=$(id -u {PAGE_USER}) || die "systemd-sysusers made no {PAGE_USER} user"
[ "$page_uid" != "$(id -u "$AGENT")" ] || die "{PAGE_USER} has the agent user's uid"

# 2. The binary, root-owned, so an agent can't swap what the page runs. The copy must match the
#    hash podio printed this script with.
install -d -o root -g root -m 0755 "$R{LIB_DIR}"
install -o root -g root -m 0755 "$SRC" "$R$BIN.new"
if ! echo "$SHA256  $R$BIN.new" | sha256sum -c --quiet - >/dev/null 2>&1; then
  rm -f "$R$BIN.new"
  die "$SRC changed since this script was printed; print it again"
fi
mv -f "$R$BIN.new" "$R$BIN"

# 3. Directories. The state directory is 0711 so agents can reach public/ (the page's public keys)
#    but not list it; passkeys, sessions and the signing key live in private/ (0700). Each scope's
#    broker socket directory is the agent's, group {PAGE_USER}, setgid so the socket gets the group.
install -d -o root -g root -m 0755 "$R/etc/tmpfiles.d"
cat > "$R/etc/tmpfiles.d/{PAGE_USER}.conf" <<EOF
"#
    );
    s.push_str(&tmpfiles("$AGENT", &scopes));
    let _ = write!(
        s,
        r#"EOF
chmod 0644 "$R/etc/tmpfiles.d/{PAGE_USER}.conf"
systemd-tmpfiles --create "$R/etc/tmpfiles.d/{PAGE_USER}.conf"

# 4. Each scope's port and origin.
install -d -o root -g root -m 0755 "$R{ETC_DIR}"
"#
    );
    for page in &p.pages {
        let _ = write!(
            s,
            "cat > \"$R{ETC_DIR}/{scope}.env\" <<'EOF'\nPODIO_PAGE_PORT={port}\nPODIO_PAGE_ORIGIN={origin}\nEOF\nchmod 0644 \"$R{ETC_DIR}/{scope}.env\"\n",
            scope = page.scope,
            port = page.port,
            origin = page.origin,
        );
    }
    let _ = write!(
        s,
        r#"
# 5. The page's GitHub token, readable by root only; systemd hands it to the page as the credential
#    {TOKEN} (LoadCredential=). Make a fine-grained token on the person's account:
#      Repository access: only the repos the scope's page shows PRs for (every repo with
#        page.merge: true among them).
#      Pull requests: Read and write (approve posts the review).
#      Contents: Read-only (approve reads page.merge from the repo config; no write, accept's
#        push is the broker's).
#      Checks: Read-only (the gate check). Actions: Read-only (the gate artifact).
#      Metadata: Read-only (required). Nothing else.
install -d -o root -g root -m 0700 "$R{CREDENTIALS_DIR}"
token_file="$R{CREDENTIALS_DIR}/{TOKEN}"
if [ ! -s "$token_file" ]; then
  if [ -t 0 ]; then
    printf 'The page'"'"'s GitHub token (input hidden): ' >&2
    trap 'stty echo' EXIT
    stty -echo
    IFS= read -r tok
    stty echo
    trap - EXIT
    echo >&2
    [ -n "$tok" ] || die "no token given"
    (umask 077 && printf '%s\n' "$tok" > "$token_file")
    unset tok
  else
    warn "no token stored yet; store it with: sudo install -o root -g root -m 0600 /dev/stdin {CREDENTIALS_DIR}/{TOKEN}"
  fi
fi
if [ -e "$token_file" ]; then
  chown root:root "$token_file"
  chmod 0600 "$token_file"
fi

# 6. The template unit. Nothing starts yet: podio page migrate --print switches each scope.
install -d -m 0755 "$R/etc/systemd/system"
cat > "$R{UNIT}" <<'EOF'
"#
    );
    s.push_str(&unit_file(&bin));
    let _ = write!(
        s,
        r#"EOF
chmod 0644 "$R{UNIT}"
systemctl daemon-reload
echo "podio page install: done. Next: podio page migrate --print"
"#
    );
    s
}

fn scope_list(scopes: &[String]) -> String {
    sh_quote(&scopes.join(" "))
}

pub(crate) fn migrate_script(p: &Switch, version: &str) -> String {
    let mut s = String::new();
    header(
        &mut s,
        "podio page migrate: move status pages from the agent user's units to podio-page@<scope> (RFC-7 §6 step 5).",
        version,
        &p.agent,
    );
    let _ = write!(
        s,
        r#"SCOPES={scopes}
BIN=$(sed -n 's/^ExecStart=\([^ ]*\) .*/\1/p' "$R{UNIT}")
[ -n "$BIN" ] || die "no {UNIT}: run podio page install --print first"
[ -x "$R$BIN" ] || die "$BIN is missing: run podio page install --print again"
id -u {PAGE_USER} >/dev/null 2>&1 || die "no {PAGE_USER} user: run podio page install --print first"
[ -s "$R{CREDENTIALS_DIR}/{TOKEN}" ] || die "no GitHub token in {CREDENTIALS_DIR}/{TOKEN}"
for s in $SCOPES; do
  [ -f "$R{ETC_DIR}/$s.env" ] || die "no {ETC_DIR}/$s.env: run podio page install --print $s"
  [ -S "$R{RUN_DIR}/$s/page.sock" ] || die "no broker for $s: as $AGENT, start podio page broker $s first"
done
"#,
        scopes = scope_list(&p.scopes),
    );
    preconditions(&mut s);
    let _ = write!(
        s,
        r#"
# 1. Stop today's pages. Their unit files and $AGENT_HOME/.config/podio stay, for rollback.
for s in $SCOPES; do
  systemctl --user -M "$AGENT@" disable --now "orchestration-status-$s.service" \
    || warn "orchestration-status-$s wasn't running"
done

# 2. The cutover date: page records after it must carry a valid envelope (RFC-7 §6).
[ -s "$R{PUBLIC_DIR}/cutover" ] || date -u +%Y-%m-%dT%H:%M:%SZ > "$R{PUBLIC_DIR}/cutover"
chmod 0644 "$R{PUBLIC_DIR}/cutover"

# 3. Start the page user's units, each on the port its old page just gave up.
systemctl daemon-reload
for s in $SCOPES; do
  port=$(sed -n 's/^PODIO_PAGE_PORT=//p' "$R{ETC_DIR}/$s.env")
  if command -v ss >/dev/null && [ -n "$(ss -Hltn "sport = :$port")" ]; then
    die "port $port is still in use: stop orchestration-status-$s as $AGENT, then run this again"
  fi
  systemctl enable --now "podio-page@$s.service"
done

# 4. Passkeys are not copied: the page's files and its rpId are new, so the person enrolls again
#    with this one-time code (15 minutes, 5 tries). The old ones stay for a rollback.
runuser -u {PAGE_USER} -- env -i PATH=/usr/bin:/bin PODIO_PAGE_DIR="$R{PRIVATE_DIR}" "$R$BIN" page passkeys --enroll-code \
  || warn "no enrollment code: the page already has a passkey"
echo "podio page migrate: done. Rollback: podio page rollback --print"
"#
    );
    s
}

pub(crate) fn rollback_script(p: &Switch, version: &str) -> String {
    let mut s = String::new();
    header(
        &mut s,
        "podio page rollback: back to the agent user's status page units (RFC-7 §6, Rollback).",
        version,
        &p.agent,
    );
    let _ = write!(
        s,
        r#"SCOPES={scopes}
missing=""

# 1. Stop the page user's units.
for s in $SCOPES; do
  systemctl disable --now "podio-page@$s.service" || warn "podio-page@$s wasn't running"
done

# 2. Start today's units again from the files migrate kept.
for s in $SCOPES; do
  if [ -f "$R$AGENT_HOME/.config/systemd/user/orchestration-status-$s.service" ]; then
    systemctl --user -M "$AGENT@" enable --now "orchestration-status-$s.service"
  else
    missing="$missing $s"
  fi
done

# 3. Kept for a later switch: the {PAGE_USER} user, {STATE_DIR}, {ETC_DIR} and the binary in
#    {LIB_DIR}. $AGENT_HOME/.config/podio was never touched, so the old passkeys sign in again.
#    Approve uses the agents' gh login again: if the person's token was moved off the agent user,
#    sign the agent user back in with gh auth login.
if [ -n "$missing" ]; then
  die "no unit file for:$missing. As $AGENT, run podio status init <scope> for each"
fi
echo "podio page rollback: done"
"#,
        scopes = scope_list(&p.scopes),
    );
    s
}

fn agent() -> Result<Agent, String> {
    let me = super::isolation::this_account().ok_or("can't find this user's account")?;
    if !valid_user(&me.name) {
        return Err(format!(
            "user name {:?} is not one podio can script",
            me.name
        ));
    }
    if me.name == PAGE_USER {
        return Err(format!("run this as the agent user, not {PAGE_USER}"));
    }
    let home = me.home;
    if home.to_str().is_none_or(|h| h.contains(['\n', '\''])) {
        return Err(format!(
            "home {} is not one podio can script",
            home.display()
        ));
    }
    Ok(Agent {
        name: me.name,
        home,
    })
}

/// The scopes asked for, or every scope with a status page under the state root.
fn scopes(ctx: &Ctx, asked: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = asked.to_vec();
    if out.is_empty() {
        out.extend(ctx.scope.clone().filter(|s| !s.is_empty()));
    }
    if out.is_empty() {
        let root = crate::paths::state_root()?;
        out = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| page_state(&e.path()).get("port").is_some())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        out.sort();
    }
    out.dedup();
    if out.is_empty() {
        return Err("no scope has a status page here; name the scopes".into());
    }
    for s in &out {
        scope_dir(s)?;
    }
    Ok(out)
}

fn page_of(scope: &str, origin: Option<&str>) -> Result<ScopePage, String> {
    let st = page_state(&scope_dir(scope)?);
    let port = st
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or_else(|| format!("{scope} has no status page port; run podio status init {scope}"))?;
    let url = match origin {
        Some(o) => o.to_string(),
        None => st
            .get("url")
            .and_then(Value::as_str)
            .map(|u| u.trim_end_matches('/').to_string())
            .ok_or_else(|| format!("{scope} has no status page URL; pass --origin"))?,
    };
    let site = super::parse_origin(&url)?;
    Ok(ScopePage {
        scope: scope.to_string(),
        port,
        origin: site.origin_text(),
    })
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn need_print(print: bool) -> Result<(), String> {
    if print {
        Ok(())
    } else {
        Err("these steps need root, and podio never runs them: pass --print and run the output with sudo sh".into())
    }
}

pub(crate) fn install(ctx: &Ctx, a: &InstallArgs) -> Result<(), String> {
    need_print(a.print)?;
    let scopes = scopes(ctx, &a.scopes)?;
    if a.origin.is_some() && scopes.len() != 1 {
        return Err("--origin names one scope's origin; name exactly one scope".into());
    }
    let pages = scopes
        .iter()
        .map(|s| page_of(s, a.origin.as_deref()))
        .collect::<Result<Vec<_>, _>>()?;
    let source = match &a.binary {
        Some(b) => b.clone(),
        None => std::env::current_exe().map_err(|e| format!("can't find this binary: {e}"))?,
    };
    let source = source
        .canonicalize()
        .map_err(|e| format!("{}: {e}", source.display()))?;
    if source.to_str().is_none_or(|s| s.contains('\n')) {
        return Err(format!(
            "{} is not a path podio can script",
            source.display()
        ));
    }
    let plan = Install {
        agent: agent()?,
        pages,
        sha256: sha256_file(&source)?,
        source,
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    print!("{}", install_script(&plan));
    Ok(())
}

pub(crate) fn switch(ctx: &Ctx, a: &SwitchArgs, rollback: bool) -> Result<(), String> {
    need_print(a.print)?;
    let plan = Switch {
        agent: agent()?,
        scopes: scopes(ctx, &a.scopes)?,
    };
    let version = env!("CARGO_PKG_VERSION");
    if rollback {
        print!("{}", rollback_script(&plan, version));
    } else {
        print!("{}", migrate_script(&plan, version));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> Agent {
        Agent {
            name: "beau".into(),
            home: PathBuf::from("/home/beau"),
        }
    }

    fn plan() -> Install {
        Install {
            agent: agent(),
            pages: vec![
                ScopePage {
                    scope: "urzuahq".into(),
                    port: 8601,
                    origin: "https://devbox.example.ts.net:8601".into(),
                },
                ScopePage {
                    scope: "taskmarket".into(),
                    port: 8602,
                    origin: "https://devbox.example.ts.net:8602".into(),
                },
            ],
            source: PathBuf::from("/home/beau/.local/lib/podio/podio-1234567"),
            sha256: "ab".repeat(32),
            version: "0.1.0".into(),
        }
    }

    fn keys(unit: &str) -> Vec<(&str, &str)> {
        unit.lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with('['))
            .filter_map(|l| l.split_once('='))
            .collect()
    }

    #[test]
    fn the_unit_runs_the_root_owned_binary_as_the_page_user_with_hardening() {
        let unit = unit_file("/usr/local/lib/podio/podio-abababababab");
        let k = keys(&unit);
        for want in [
            ("User", "podio-page"),
            ("Group", "podio-page"),
            ("NoNewPrivileges", "yes"),
            ("ProtectSystem", "strict"),
            ("ProtectHome", "yes"),
            ("PrivateTmp", "yes"),
            ("PrivateDevices", "yes"),
            ("RestrictAddressFamilies", "AF_UNIX AF_INET AF_INET6"),
            ("CapabilityBoundingSet", ""),
            ("AmbientCapabilities", ""),
            ("RestrictSUIDSGID", "yes"),
            ("MemoryDenyWriteExecute", "yes"),
            ("SystemCallErrorNumber", "EPERM"),
            ("UMask", "0077"),
            ("StateDirectory", "podio-page"),
            ("StateDirectoryMode", "0711"),
            (
                "LoadCredential",
                "gh-token:/etc/podio-page/credentials/gh-token",
            ),
            ("PODIO_PAGE_DIR", "/var/lib/podio-page/private"),
            ("PODIO_PAGE_SOCKET", "/run/podio/%i/page.sock"),
            ("EnvironmentFile", "/etc/podio-page/%i.env"),
            ("WantedBy", "multi-user.target"),
        ] {
            let found = k.iter().any(|(a, b)| {
                (*a == want.0 && *b == want.1)
                    || (*a == "Environment" && b.split_once('=') == Some(want))
            });
            assert!(found, "{want:?} missing from the unit:\n{unit}");
        }
        assert!(unit.contains(
            "ExecStart=/usr/local/lib/podio/podio-abababababab serve %i --port ${PODIO_PAGE_PORT} --origin ${PODIO_PAGE_ORIGIN}\n"
        ));
        assert!(!unit.contains("DynamicUser"), "RFC-7 picks a fixed user");
        assert!(
            !k.iter()
                .any(|(a, _)| *a == "ProcSubset" || *a == "PrivateUsers"),
            "both would hide tailscaled's uid from the page"
        );
    }

    #[test]
    fn install_checks_the_binary_hash_before_putting_it_in_place() {
        let s = install_script(&plan());
        let copy = s.find("install -o root -g root -m 0755 \"$SRC\"").unwrap();
        let check = s.find("sha256sum -c").unwrap();
        let place = s.find("mv -f \"$R$BIN.new\" \"$R$BIN\"").unwrap();
        assert!(copy < check && check < place, "copy, check, then place");
        assert!(s.contains(&format!("SHA256={}\n", "ab".repeat(32))));
        assert!(s.contains("BIN=/usr/local/lib/podio/podio-abababababab\n"));
        assert!(s.contains("SRC='/home/beau/.local/lib/podio/podio-1234567'\n"));
        assert!(s.starts_with("#!/bin/sh\n"));
        assert!(s.contains("[ \"$(id -u)\" = 0 ] || die"));
    }

    #[test]
    fn install_makes_a_sysusers_user_and_private_directories() {
        let s = install_script(&plan());
        assert!(s.contains("u podio-page - \"podio status page\" /var/lib/podio-page\n"));
        assert!(s.contains("systemd-sysusers \"$R/etc/sysusers.d/podio-page.conf\""));
        for line in [
            "d /var/lib/podio-page 0711 podio-page podio-page -",
            "d /var/lib/podio-page/private 0700 podio-page podio-page -",
            "d /var/lib/podio-page/public 0755 podio-page podio-page -",
            "d /run/podio 0755 root root -",
            "d /run/podio/urzuahq 2750 $AGENT podio-page -",
            "d /run/podio/taskmarket 2750 $AGENT podio-page -",
        ] {
            assert!(s.contains(&format!("{line}\n")), "{line} missing");
        }
        assert!(s.contains("install -d -o root -g root -m 0700 \"$R/etc/podio-page/credentials\""));
        assert!(s.contains("chmod 0600 \"$token_file\""));
    }

    #[test]
    fn install_names_the_token_permissions_and_never_holds_the_token() {
        let s = install_script(&plan());
        for perm in [
            "Pull requests: Read and write",
            "Contents: Read-only",
            "Checks: Read-only",
            "Actions: Read-only",
            "Metadata: Read-only",
        ] {
            assert!(s.contains(perm), "{perm} missing");
        }
        assert!(s.contains("stty -echo"), "the token is read without echo");
        assert!(!s.contains("ghp_") && !s.contains("github_pat_"));
    }

    #[test]
    fn install_writes_each_scopes_port_and_origin_and_starts_nothing() {
        let s = install_script(&plan());
        assert!(s.contains(
            "PODIO_PAGE_PORT=8601\nPODIO_PAGE_ORIGIN=https://devbox.example.ts.net:8601\n"
        ));
        assert!(s.contains("cat > \"$R/etc/podio-page/taskmarket.env\""));
        assert!(!s.contains("enable --now"), "install only sets up");
        assert!(s.contains(&unit_file("/usr/local/lib/podio/podio-abababababab")));
    }

    #[test]
    fn migrate_needs_the_broker_and_enrolls_again_instead_of_copying_passkeys() {
        let p = Switch {
            agent: agent(),
            scopes: vec!["urzuahq".into()],
        };
        let s = migrate_script(&p, "0.1.0");
        assert!(s.contains("SCOPES='urzuahq'\n"));
        assert!(s.contains("[ -S \"$R/run/podio/$s/page.sock\" ] || die"));
        let stop = s
            .find(
                "systemctl --user -M \"$AGENT@\" disable --now \"orchestration-status-$s.service\"",
            )
            .unwrap();
        let start = s
            .find("systemctl enable --now \"podio-page@$s.service\"")
            .unwrap();
        assert!(stop < start, "the old page frees the port first");
        let busy = s.find("ss -Hltn").unwrap();
        assert!(
            stop < busy && busy < start,
            "a port still in use stops the switch"
        );
        assert!(s.contains("page passkeys --enroll-code"));
        assert!(!s.contains("passkeys.json"), "passkeys are not copied");
        assert!(!s.contains("rm "), "migrate deletes nothing");
    }

    #[test]
    fn rollback_reenables_the_kept_user_units_and_deletes_nothing() {
        let p = Switch {
            agent: agent(),
            scopes: vec!["urzuahq".into(), "taskmarket".into()],
        };
        let s = rollback_script(&p, "0.1.0");
        assert!(s.contains("SCOPES='urzuahq taskmarket'\n"));
        assert!(s.contains("AGENT_HOME='/home/beau'\n"));
        let stop = s
            .find("systemctl disable --now \"podio-page@$s.service\"")
            .unwrap();
        let start = s
            .find(
                "systemctl --user -M \"$AGENT@\" enable --now \"orchestration-status-$s.service\"",
            )
            .unwrap();
        assert!(stop < start);
        assert!(s.contains("podio status init"));
        assert!(!s.contains("rm ") && !s.contains("userdel"));
    }

    #[test]
    fn words_are_quoted_for_sh() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert!(valid_user("beau") && valid_user("_svc-1"));
        assert!(
            !valid_user("Beau") && !valid_user("a b") && !valid_user("") && !valid_user("$(x)")
        );
    }
}
