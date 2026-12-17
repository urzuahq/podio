//! `podio seal`: prints the root script that moves the status page out of the agents' reach
//! (spec/page.md, Agents on an untrusted box). podio runs nothing itself: the person reads the
//! script and runs it with sudo. It makes the page's own system user, copies podio, urzua and dak
//! into root-owned /usr/local/bin, moves the passkey and security files to the page, gives the
//! page's user nothing of the agents' (it reaches the scope stores only through a broker per
//! scope, running as the agents' user), writes the install record, and swaps the agents' user
//! units serving the page for system units running `serve --isolated --broker`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::{Exit, Result};

#[derive(clap::Args, Debug)]
pub(crate) struct Args {
    /// A GitHub login the page merges as (the person's); repeat for more. doctor uses it to tell
    /// the page's credential from an agent's.
    #[arg(
        long = "merging-login",
        value_name = "LOGIN",
        required_unless_present = "drained"
    )]
    merging_logins: Vec<String>,
    /// A GitHub repo (`owner/repo`) the page may clone and act in; repeat for each. The isolated
    /// page refuses any other, so a card an agent wrote can't send it elsewhere.
    #[arg(
        long = "repo",
        value_name = "OWNER/REPO",
        required_unless_present = "drained"
    )]
    repos: Vec<String>,
    /// The page's system user.
    #[arg(long, default_value = "podio-page")]
    page_user: String,
    /// The page's home: its config, gh login and clones.
    #[arg(long, default_value = "/var/lib/podio-page")]
    page_home: PathBuf,
    /// Only check that nothing is queued for these scopes' pages, and exit 1 naming what is: the
    /// sealing script runs this as the agents' user once the old pages are stopped.
    #[arg(long, value_name = "SCOPE", num_args = 1.., hide = true)]
    drained: Vec<String>,
}

/// One status page the agents' user serves today, from a user unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Page {
    /// The user unit it runs from today.
    pub unit: String,
    /// `serve`'s arguments, unchanged.
    pub args: Vec<String>,
    /// Every scope it serves: its own and its tabs'.
    pub scopes: Vec<String>,
    pub port: u16,
}

/// Everything the script needs, gathered as the agents' user.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    pub agent_user: String,
    pub agent_home: PathBuf,
    pub page_user: String,
    pub page_home: PathBuf,
    pub state_root: PathBuf,
    pub state_env: Vec<(String, String)>,
    /// Each decision tool, the file the script copies it from, and that file's sha256 as read now.
    pub tools: Vec<(String, PathBuf, String)>,
    pub pages: Vec<Page>,
    pub merging_logins: Vec<String>,
    pub repos: Vec<String>,
}

/// Whether a word can go into a unit's `ExecStart` or a script as it is.
fn plain(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:=@,+-".contains(c))
}

fn plain_path(p: &Path) -> Result<String> {
    let s = p.to_string_lossy().into_owned();
    if p.is_absolute() && plain(&s) {
        Ok(s)
    } else {
        Err(format!("{s}: the script takes only plain absolute paths"))
    }
}

/// The page a user unit's `ExecStart` serves, if it runs `podio serve`.
pub(crate) fn page_of(unit: &str, exec_start: &str) -> Result<Option<Page>> {
    let Some(argv) = shlex::split(exec_start) else {
        return Err(format!("{unit}: ExecStart doesn't parse"));
    };
    let is_podio = argv
        .first()
        .and_then(|p| Path::new(p).file_name())
        .is_some_and(|n| n == "podio");
    let Some(at) = argv.iter().position(|a| a == "serve") else {
        return Ok(None);
    };
    if !is_podio {
        return Ok(None);
    }
    let before = &argv[1..at];
    let args = &argv[at + 1..];
    if let Some(bad) = before.iter().chain(args).find(|a| !plain(a)) {
        return Err(format!(
            "{unit}: argument {bad:?} isn't plain enough to carry over"
        ));
    }
    let mut scopes = Vec::new();
    let mut port = None;
    let mut i = 0;
    let flag_scope = before
        .iter()
        .position(|a| a == "--scope" || a == "-s")
        .and_then(|j| before.get(j + 1));
    while i < args.len() {
        match args[i].as_str() {
            "--port" | "--tab" | "--origin" => {
                let v = args
                    .get(i + 1)
                    .ok_or_else(|| format!("{unit}: {} takes a value", args[i]))?;
                match args[i].as_str() {
                    "--port" => {
                        port = Some(
                            v.parse::<u16>()
                                .map_err(|_| format!("{unit}: --port {v}"))?,
                        );
                    }
                    "--tab" => scopes.push(v.clone()),
                    _ => {}
                }
                i += 2;
            }
            a if a.starts_with("--") => {
                return Err(format!(
                    "{unit}: serve flag {a} isn't one podio seal carries over"
                ))
            }
            a => {
                scopes.insert(0, a.to_string());
                i += 1;
            }
        }
    }
    let mut full = Vec::new();
    if scopes.len() == args.iter().filter(|a| *a == "--tab").count() {
        // No positional scope: `--scope` before `serve` names it.
        let s = flag_scope.ok_or_else(|| format!("{unit}: serve names no scope"))?;
        scopes.insert(0, s.clone());
        full.push(s.clone());
    }
    let port = match port {
        Some(p) if p != 0 => p,
        _ => return Err(format!("{unit}: serve has no fixed --port")),
    };
    full.extend(args.iter().cloned());
    Ok(Some(Page {
        unit: unit.to_string(),
        args: full,
        scopes,
        port,
    }))
}

/// Where the isolated page publishes its public keys (spec/page.md, Signed page actions).
const PUBLIC_DIR: &str = "/var/lib/podio-page-public";
/// Where each scope's broker listens, as `<dir>/<scope>/page.sock` (spec/page.md, The broker).
const BROKER_DIR: &str = "/run/podio";

/// Every scope a page serves, once each, sorted.
fn all_scopes(plan: &Plan) -> Vec<&String> {
    let mut scopes: Vec<&String> = plan.pages.iter().flat_map(|p| &p.scopes).collect();
    scopes.sort();
    scopes.dedup();
    scopes
}

/// The install record the script writes, with `__PAGE_UID__` for the uid useradd gives and
/// `__PROXY_UID__` for the running tailscaled's.
fn record(plan: &Plan) -> String {
    let home = &plan.page_home;
    let tools: serde_json::Map<String, serde_json::Value> = plan
        .tools
        .iter()
        .map(|(n, _, _)| (n.clone(), json!(format!("/usr/local/bin/{n}"))))
        .collect();
    let doc = json!({
        "user": plan.page_user,
        "uid": "__PAGE_UID__",
        "proxy_uid": "__PROXY_UID__",
        "home": home,
        "config_dir": home.join(".config/podio"),
        "ports": plan.pages.iter().map(|p| p.port).collect::<Vec<_>>(),
        "tools": tools,
        "merging_logins": plan.merging_logins,
        "credentials": [home.join(".config/gh/hosts.yml")],
        "repos": plan.repos,
        "public_dir": PUBLIC_DIR,
        "broker_dir": BROKER_DIR,
        "scopes": all_scopes(plan),
    });
    serde_json::to_string_pretty(&doc)
        .unwrap_or_default()
        .replace("\"__PAGE_UID__\"", "__PAGE_UID__")
        .replace("\"__PROXY_UID__\"", "__PROXY_UID__")
}

/// A system unit for one page, as the page's user, sandboxed to its home and public folder. It
/// reaches its scopes' stores only through their brokers.
fn unit(plan: &Plan, page: &Page) -> String {
    let brokers: Vec<String> = page
        .scopes
        .iter()
        .map(|s| format!("podio-broker-{s}.service"))
        .collect();
    format!(
        "[Unit]\nDescription=podio status page ({scope}), isolated\nAfter=network-online.target {brokers}\nWants={brokers}\n\n\
[Service]\nUser={user}\nGroup={user}\nEnvironment=HOME={home}\nEnvironment=PATH=/usr/local/bin:/usr/bin:/bin\n\
ExecStart=/usr/local/bin/podio serve {args} --isolated --broker {BROKER_DIR}\nRestart=on-failure\nRestartSec=5\n\
WorkingDirectory={home}\nNoNewPrivileges=yes\nPrivateTmp=yes\nProtectSystem=strict\nProtectHome=read-only\n\
ReadWritePaths={home} {public}\n\n\
[Install]\nWantedBy=multi-user.target\n",
        scope = page.scopes[0],
        user = plan.page_user,
        home = plan.page_home.display(),
        args = page.args.join(" "),
        brokers = brokers.join(" "),
        public = PUBLIC_DIR,
    )
}

/// A system unit for one scope's broker, as the agents' user: it opens the store as the agents
/// do, and answers only the page's user on its socket.
fn broker_unit(plan: &Plan, scope: &str) -> String {
    let mut env = String::new();
    for (k, v) in &plan.state_env {
        let _ = writeln!(env, "Environment={k}={v}");
    }
    format!(
        "[Unit]\nDescription=podio page broker ({scope})\n\n\
[Service]\nUser={agent}\nGroup={agent}\nEnvironment=HOME={agent_home}\nEnvironment=PATH=/usr/local/bin:/usr/bin:/bin\n\
Environment=PODIO_SCOPE={scope}\n{env}\
ExecStart=/usr/local/bin/podio page broker --socket {BROKER_DIR}/{scope}/page.sock\nRestart=on-failure\nRestartSec=5\n\
NoNewPrivileges=yes\n\n\
[Install]\nWantedBy=multi-user.target\n",
        agent = plan.agent_user,
        agent_home = plan.agent_home.display(),
    )
}

const UPDATE: &str = r#"#!/bin/bash
# podio-page-update TOOL FILE: puts a release binary of podio, urzua or dak where the isolated page
# runs it, root-owned, and restarts the page. Only root runs it. It copies FILE first and shows
# the copy's sha256: what you confirm is what is installed.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "podio-page-update: run it with sudo" >&2; exit 1; }
[ $# = 2 ] || { echo "usage: podio-page-update podio|urzua|dak FILE" >&2; exit 2; }
case "$1" in podio|urzua|dak) ;; *) echo "podio-page-update: podio, urzua or dak" >&2; exit 2 ;; esac
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
install -o root -g root -m 755 "$2" "$t/$1"
[ "$(head -c 4 "$t/$1" | od -An -c | tr -d ' ')" = '177ELF' ] || { echo "$2 is not a release binary" >&2; exit 1; }
sum=$(sha256sum "$t/$1" | cut -d' ' -f1)
read -r -p "install $2 (sha256 $sum) as /usr/local/bin/$1? [y/N] " yes
[ "$yes" = y ] || { echo "nothing changed"; exit 1; }
install -o root -g root -m 755 "$t/$1" "/usr/local/bin/$1.new"
mv -f "/usr/local/bin/$1.new" "/usr/local/bin/$1"
# The brokers run podio too: they restart first, so the page comes back to the new ones.
for u in /etc/systemd/system/podio-broker-*.service /etc/systemd/system/podio-page-*.service; do
  [ -e "$u" ] && systemctl restart "$(basename "$u")"
done
echo "installed $1 ($sum) and restarted the brokers and the page"
"#;

/// The root script, from what was gathered.
pub(crate) fn script(plan: &Plan) -> Result<String> {
    for w in [&plan.agent_user, &plan.page_user]
        .into_iter()
        .chain(&plan.merging_logins)
    {
        if !plain(w) {
            return Err(format!("{w:?} isn't a plain name"));
        }
    }
    if plan.pages.is_empty() {
        return Err("no user unit serves a page (podio serve) to move".into());
    }
    if plan.repos.is_empty() {
        return Err("name each repo the page acts in with --repo".into());
    }
    for r in &plan.repos {
        let parts: Vec<&str> = r.split('/').collect();
        if parts.len() != 2 || parts.iter().any(|p| !plain(p) || *p == "." || *p == "..") {
            return Err(format!("--repo {r:?}: owner/repo"));
        }
    }
    if !plan.tools.iter().any(|(n, _, _)| n == "podio")
        || !plan.tools.iter().any(|(n, _, _)| n == "urzua")
    {
        return Err("podio and urzua must both be found to seal the page".into());
    }
    let home = plain_path(&plan.page_home)?;
    let agent_home = plain_path(&plan.agent_home)?;
    let state = plain_path(&plan.state_root)?;
    let user = &plan.page_user;
    let agent = &plan.agent_user;
    let mut s = String::new();
    ln(&mut s, "#!/bin/bash");
    ln(&mut s, "# Written by `podio seal`. Read it, then run it with sudo. It moves the status page out of");
    ln(
        &mut s,
        &format!(
            "# the reach of the agents' user, {agent} (spec/page.md, Agents on an untrusted box)."
        ),
    );
    ln(&mut s, "set -euo pipefail");
    ln(
        &mut s,
        "[ \"$(id -u)\" = 0 ] || { echo \"run this with sudo\" >&2; exit 1; }",
    );
    ln(&mut s, "command -v setfacl >/dev/null || { echo \"setfacl is missing: install the acl package\" >&2; exit 1; }");
    ln(
        &mut s,
        "# The page takes connections only from tailscaled: its uid, from the system unit's main",
    );
    ln(
        &mut s,
        "# process and its root-owned binary, not from any process that calls itself tailscaled.",
    );
    ln(
        &mut s,
        "pid=$(systemctl show -p MainPID --value tailscaled.service 2>/dev/null || true)",
    );
    ln(&mut s, "[ -n \"$pid\" ] && [ \"$pid\" != 0 ] || { echo \"tailscaled.service isn't running: the page takes connections only from it\" >&2; exit 1; }");
    ln(&mut s, "exe=$(readlink -f /proc/$pid/exe)");
    ln(&mut s, "[ \"$(stat -c %u \"$exe\")\" = 0 ] && [ $(( 0$(stat -c %a \"$exe\") & 022 )) = 0 ] || { echo \"tailscaled's binary $exe isn't root's alone\" >&2; exit 1; }");
    ln(&mut s, "proxy=$(awk '/^Uid:/{print $2}' /proc/$pid/status)");
    ln(
        &mut s,
        &format!("[ \"$proxy\" != \"$(id -u {agent})\" ] || {{ echo \"tailscaled runs as {agent}, the agents' user: the page can't take its connections\" >&2; exit 1; }}"),
    );
    ln(&mut s, "");
    ln(
        &mut s,
        "# 0. The pages as they run now stop, and nothing may be queued or saved since podio seal",
    );
    ln(
        &mut s,
        "#    looked: the sealed page signs with a key of its own, so none of it would carry over.",
    );
    let old_units: Vec<String> = plan
        .pages
        .iter()
        .map(|p| format!("{}.service", p.unit))
        .collect();
    let scopes_now: Vec<String> = all_scopes(plan).into_iter().cloned().collect();
    let mut agent_env = format!("HOME={agent_home} USER={agent} PATH=/usr/local/bin:/usr/bin:/bin");
    for (k, v) in &plan.state_env {
        let _ = write!(agent_env, " {k}={v}");
    }
    ln(
        &mut s,
        &format!(
            "systemctl --user --machine={agent}@ stop {} || true",
            old_units.join(" ")
        ),
    );
    ln(
        &mut s,
        &format!(
            "if ! runuser -u {agent} -- env -i {agent_env} {} seal --drained {}; then systemctl --user --machine={agent}@ start {} || true; echo \"nothing changed; the pages run as before\" >&2; exit 1; fi",
            plain_path(&plan.tools.iter().find(|(n, _, _)| n == "podio").map(|(_, p, _)| p.clone()).unwrap_or_default())?,
            scopes_now.join(" "),
            old_units.join(" ")
        ),
    );
    ln(
        &mut s,
        &format!(
            "trap 'echo \"sealing stopped part way; starting the pages as they ran\" >&2; systemctl --user --machine={agent}@ start {} || true' ERR INT",
            old_units.join(" ")
        ),
    );
    ln(&mut s, "");
    ln(
        &mut s,
        "# 1. The page's own system user, with a home only it can read.",
    );
    ln(&mut s, &format!("id -u {user} >/dev/null 2>&1 || useradd --system --user-group --home-dir {home} --create-home --shell /usr/sbin/nologin {user}"));
    ln(
        &mut s,
        &format!("[ \"$(getent passwd {user} | cut -d: -f6)\" = {home} ] || {{ echo \"{user} exists with another home; its home must be {home}\" >&2; exit 1; }}"),
    );
    ln(&mut s, &format!("install -d -o {user} -g {user} -m 700 {home} {home}/.config {home}/.config/podio {home}/.config/gh {home}/repos"));
    ln(
        &mut s,
        &format!("install -d -o {user} -g {user} -m 755 {PUBLIC_DIR}"),
    );
    ln(&mut s, "");
    ln(
        &mut s,
        "# 2. The decision tools, copied (not linked) into root-owned /usr/local/bin, each checked",
    );
    ln(
        &mut s,
        "#    against the sha256 podio seal read, so a file swapped since then isn't installed.",
    );
    ln(&mut s, "install -d -o root -g root -m 755 /usr/local/sbin");
    ln(
        &mut s,
        "for d in / /usr /usr/local /usr/local/bin /usr/local/sbin; do",
    );
    ln(&mut s, "  [ \"$(stat -c %u \"$d\")\" = 0 ] && [ $(( 0$(stat -c %a \"$d\") & 022 )) = 0 ] && [ -z \"$(getfacl -cs \"$d\" 2>/dev/null)\" ] || { echo \"$d must be root's, writable only by root and carry no ACL (chown root:root, chmod 755, setfacl -b)\" >&2; exit 1; }");
    ln(&mut s, "done");
    ln(&mut s, "t=$(mktemp -d); trap 'rm -rf \"$t\"' EXIT");
    for (name, from, sha) in &plan.tools {
        let from = plain_path(from)?;
        if !plain(name) || !plain(sha) {
            return Err(format!("tool {name:?} isn't plain"));
        }
        ln(
            &mut s,
            &format!("install -o root -g root -m 755 {from} \"$t/{name}\""),
        );
        ln(&mut s, &format!("echo \"{sha}  $t/{name}\" | sha256sum -c --quiet || {{ echo \"{from} changed since podio seal read it\" >&2; exit 1; }}"));
        ln(
            &mut s,
            &format!("install -o root -g root -m 755 \"$t/{name}\" /usr/local/bin/{name}"),
        );
    }
    ln(&mut s, "install -d -o root -g root -m 755 /usr/local/sbin");
    ln(&mut s, "cat > /usr/local/sbin/podio-page-update <<'UPDATE'");
    s.push_str(UPDATE);
    ln(&mut s, "UPDATE");
    ln(&mut s, "chown root:root /usr/local/sbin/podio-page-update && chmod 755 /usr/local/sbin/podio-page-update");
    ln(&mut s, "");
    ln(
        &mut s,
        "# 3. The passkeys and security settings move to the page; sessions start over.",
    );
    for f in ["passkeys.json", "security.json"] {
        let from = format!("{agent_home}/.config/podio/{f}");
        let to = format!("{home}/.config/podio/{f}");
        // A second run never replaces the page's file with one an agent planted since.
        ln(&mut s, &format!("if [ -e {to} ]; then rm -f {from}; elif [ -f {from} ]; then install -o {user} -g {user} -m 600 {from} {to} && rm -f {from}; fi"));
    }
    ln(
        &mut s,
        &format!("rm -f {agent_home}/.config/podio/page-sessions.json"),
    );
    ln(&mut s, "");
    ln(
        &mut s,
        "# 4. The page's user reaches nothing of the agents': each scope's store only through its",
    );
    ln(
        &mut s,
        "#    broker, running as the agents' user, on a socket only the page's user may connect to.",
    );
    ln(
        &mut s,
        "#    Any store access an earlier seal gave the page's user is taken back.",
    );
    let mut on_the_way: Vec<String> = Vec::new();
    for a in plan.state_root.ancestors() {
        if a == Path::new("/") || !a.starts_with(&plan.agent_home) {
            continue;
        }
        on_the_way.push(plain_path(a)?);
    }
    on_the_way.reverse();
    if !on_the_way.is_empty() {
        ln(
            &mut s,
            &format!(
                "setfacl -x u:{user} {} 2>/dev/null || true",
                on_the_way.join(" ")
            ),
        );
    }
    let scopes = all_scopes(plan);
    let mut tmpfiles = format!("d {BROKER_DIR} 0755 root root -\n");
    for sc in &scopes {
        if !plain(sc) || sc.contains('/') {
            return Err(format!("{sc:?} isn't a plain scope name"));
        }
        let dir = format!("{state}/{sc}");
        ln(
            &mut s,
            &format!("[ -d {dir} ] || {{ echo \"{dir} is missing\" >&2; exit 1; }}"),
        );
        ln(
            &mut s,
            &format!("setfacl -R -x u:{user} {dir} 2>/dev/null || true; setfacl -R -d -x u:{user} {dir} 2>/dev/null || true"),
        );
        // Anything the page made there under an earlier seal becomes the agents' again, so the
        // broker can write it.
        ln(&mut s, &format!("chown -R {agent}: {dir}"));
        // The agents' user makes the socket; the setgid folder gives it the page's group.
        let _ = writeln!(tmpfiles, "d {BROKER_DIR}/{sc} 2750 {agent} {user} -");
    }
    ln(&mut s, "cat > /etc/tmpfiles.d/podio-page.conf <<'TMPFILES'");
    s.push_str(&tmpfiles);
    ln(&mut s, "TMPFILES");
    ln(
        &mut s,
        "systemd-tmpfiles --create /etc/tmpfiles.d/podio-page.conf",
    );
    for sc in &scopes {
        ln(
            &mut s,
            &format!("cat > /etc/systemd/system/podio-broker-{sc}.service <<'UNIT'"),
        );
        ln(&mut s, broker_unit(plan, sc).trim_end());
        ln(&mut s, "UNIT");
    }
    ln(&mut s, "");
    ln(
        &mut s,
        "# 5. The install record podio doctor and serve --isolated check against.",
    );
    ln(&mut s, "install -d -o root -g root -m 755 /etc/podio-page");
    ln(
        &mut s,
        &format!("sed -e \"s/__PAGE_UID__/$(id -u {user})/\" -e \"s/__PROXY_UID__/$proxy/\" > /etc/podio-page/page.json <<'RECORD'"),
    );
    ln(&mut s, &record(plan));
    ln(&mut s, "RECORD");
    ln(
        &mut s,
        "chown root:root /etc/podio-page/page.json && chmod 644 /etc/podio-page/page.json",
    );
    ln(&mut s, "");
    ln(
        &mut s,
        "# 6. The pages move from the agents' user units to system units as the page's user.",
    );
    for p in &plan.pages {
        let sc = &p.scopes[0];
        ln(
            &mut s,
            &format!("cat > /etc/systemd/system/podio-page-{sc}.service <<'UNIT'"),
        );
        let u = unit(plan, p);
        ln(&mut s, u.trim_end());
        ln(&mut s, "UNIT");
        ln(
            &mut s,
            &format!(
                "systemctl --user --machine={agent}@ disable --now {}.service || true",
                p.unit
            ),
        );
    }
    ln(&mut s, "systemctl daemon-reload");
    for sc in all_scopes(plan) {
        ln(
            &mut s,
            &format!("systemctl enable --now podio-broker-{sc}.service"),
        );
    }
    for p in &plan.pages {
        ln(
            &mut s,
            &format!("systemctl enable podio-page-{}.service", p.scopes[0]),
        );
    }
    ln(&mut s, "trap - ERR INT");
    ln(&mut s, "");
    ln(&mut s, "cat <<'NEXT'");
    ln(
        &mut s,
        "Done. The pages are enabled but not started: they refuse to serve until the page has its",
    );
    ln(&mut s, "GitHub login. Next, as the person:");
    ln(
        &mut s,
        &format!("  sudo -u {user} env HOME={home} gh auth login -h github.com -s repo,workflow"),
    );
    ln(
        &mut s,
        &format!("  sudo -u {user} env HOME={home} gh auth setup-git"),
    );
    let units: Vec<String> = plan
        .pages
        .iter()
        .map(|p| format!("podio-page-{}.service", p.scopes[0]))
        .collect();
    ln(
        &mut s,
        &format!("  sudo systemctl start {}", units.join(" ")),
    );
    ln(
        &mut s,
        "  sign in on the page again with your passkey (sessions started over)",
    );
    ln(
        &mut s,
        &format!("  podio doctor, as {agent}: the seal checks must pass"),
    );
    ln(
        &mut s,
        "To update a tool later: sudo podio-page-update podio|urzua|dak FILE",
    );
    ln(&mut s, "NEXT");
    Ok(s)
}

fn ln(s: &mut String, l: &str) {
    s.push_str(l);
    s.push('\n');
}

/// Finds `name` on this user's PATH, resolved through symlinks.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .and_then(|p| std::fs::canonicalize(p).ok())
}

fn gather(a: &Args) -> Result<Plan> {
    let agent_home = super::home()?;
    let agent_user = std::env::var("USER")
        .ok()
        .filter(|u| !u.is_empty())
        .ok_or("no USER")?;
    let mut tools = Vec::new();
    let me = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| format!("can't find this podio: {e}"))?;
    tools.push(("podio".to_string(), me.clone(), release_sum(&me)?));
    for t in ["urzua", "dak", "garita"] {
        if let Some(p) = on_path(t) {
            let sum = release_sum(&p)?;
            tools.push((t.to_string(), p, sum));
        }
    }
    let units = agent_home.join(".config/systemd/user");
    let mut pages = Vec::new();
    let mut names: Vec<PathBuf> = std::fs::read_dir(&units)
        .map_err(|e| format!("{}: {e}", units.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "service"))
        .collect();
    names.sort();
    for path in names {
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let unit = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        for l in text.lines() {
            if let Some(cmd) = l.strip_prefix("ExecStart=") {
                if let Some(p) = page_of(&unit, cmd)? {
                    pages.push(p);
                }
            }
        }
    }
    {
        let mut scopes: Vec<&String> = pages.iter().flat_map(|p| &p.scopes).collect();
        scopes.sort();
        scopes.dedup();
        drained(&scopes)?;
    }
    let mut state_env = vec![(
        "PODIO_STATE_ROOT".to_string(),
        crate::paths::state_root()?.to_string_lossy().into_owned(),
    )];
    state_env.push(("PODIO_STATE_FILE".into(), crate::paths::state_file()?));
    if let Ok(v) = std::env::var("PODIO_LEGACY_REPO_CONFIG") {
        if !v.is_empty() {
            state_env.push(("PODIO_LEGACY_REPO_CONFIG".into(), v));
        }
    }
    for (k, v) in &state_env {
        if !plain(v) {
            return Err(format!("{k}={v:?} isn't plain enough for a unit"));
        }
    }
    Ok(Plan {
        agent_user,
        agent_home,
        page_user: a.page_user.clone(),
        page_home: a.page_home.clone(),
        state_root: crate::paths::state_root()?,
        state_env,
        tools,
        pages,
        merging_logins: a.merging_logins.clone(),
        repos: a.repos.clone(),
    })
}

/// Refuses to seal while any page work is queued for a later step, or any always-allow rule is
/// saved. The isolated page signs with a key of its own, so nothing the page as it runs now
/// queued or saved carries over, signed or not (spec/page.md, The cutover). Each is finished on
/// the page first, or revoked and saved again once sealed.
fn drained(scopes: &[&String]) -> Result<()> {
    let root = crate::paths::state_root()?;
    let file = crate::paths::state_file()?;
    let mut waiting = Vec::new();
    for sc in scopes {
        let path = root.join(sc).join(&file);
        if path.exists() {
            let st = podio_state::Store::open_read_only(&path, sc)
                .and_then(|s| s.read())
                .map_err(|e| format!("{}: {e}", path.display()))?;
            waiting.extend(super::seal::queued_work(sc, &st, false));
        }
        let rules = super::security::allow_rules_strict(sc)?;
        waiting.extend(super::seal::rules_of(sc, &rules));
    }
    if waiting.is_empty() {
        return Ok(());
    }
    Err(format!(
        "not sealing while the page has work queued or rules saved: {}. The sealed page signs \
         with a key of its own, so none of it carries over: finish each queued merge on the page \
         first, and revoke each rule (save it again once sealed); see spec/page.md, The cutover",
        waiting.join(", ")
    ))
}

/// The sha256 of a release binary (an ELF file); a script, such as an npm shim, is refused,
/// since root would install code that runs from the agents' home.
fn release_sum(p: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if !bytes.starts_with(b"\x7fELF") {
        return Err(format!(
            "{} is not a release binary (an ELF file); install the tool's release build first",
            p.display()
        ));
    }
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub(super) fn run(a: &Args) -> std::result::Result<(), Exit> {
    if !a.drained.is_empty() {
        let scopes: Vec<&String> = a.drained.iter().collect();
        return Ok(drained(&scopes)?);
    }
    let plan = gather(a)?;
    print!("{}", script(&plan)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan {
        Plan {
            agent_user: "agent".into(),
            agent_home: "/home/agent".into(),
            page_user: "podio-page".into(),
            page_home: "/var/lib/podio-page".into(),
            state_root: "/home/agent/.local/share/orchestration".into(),
            state_env: vec![
                (
                    "PODIO_STATE_ROOT".into(),
                    "/home/agent/.local/share/orchestration".into(),
                ),
                ("PODIO_STATE_FILE".into(), "orch.db".into()),
            ],
            tools: vec![
                (
                    "podio".into(),
                    "/home/agent/.local/lib/podio/podio-abc".into(),
                    "aa11".into(),
                ),
                (
                    "urzua".into(),
                    "/home/agent/.local/bin/urzua".into(),
                    "bb22".into(),
                ),
            ],
            repos: vec!["acme/web".into()],
            pages: vec![
                page_of(
                    "orchestration-status-acme",
                    "/home/agent/.local/bin/podio serve acme --port 8782 --origin https://box:18782 --tab other",
                )
                .unwrap()
                .unwrap(),
            ],
            merging_logins: vec!["person".into()],
        }
    }

    #[test]
    fn a_serving_unit_is_read_and_anything_else_is_skipped() {
        let p = plan().pages[0].clone();
        assert_eq!(p.scopes, vec!["acme", "other"]);
        assert_eq!(p.port, 8782);
        assert_eq!(
            page_of("x", "/home/agent/.local/bin/podio --scope s relay devbox2").unwrap(),
            None
        );
        let flagged = page_of(
            "y",
            "/usr/bin/podio --scope s serve --port 1 --origin https://h",
        )
        .unwrap()
        .unwrap();
        assert_eq!(flagged.scopes, vec!["s"]);
        assert_eq!(flagged.args[0], "s");
        assert!(page_of("z", "/usr/bin/podio serve s --port 0 --origin https://h").is_err());
        assert!(page_of(
            "w",
            "/usr/bin/podio serve s --port 1 --origin 'https://h;rm'"
        )
        .is_err());
    }

    #[test]
    fn the_script_seals_the_page_and_parses() {
        let s = script(&plan()).unwrap();
        for want in [
            "useradd --system --user-group --home-dir /var/lib/podio-page",
            "install -o root -g root -m 755 /home/agent/.local/bin/urzua \"$t/urzua\"",
            "echo \"bb22  $t/urzua\" | sha256sum -c --quiet",
            "install -o root -g root -m 755 \"$t/urzua\" /usr/local/bin/urzua",
            "if [ -e /var/lib/podio-page/.config/podio/passkeys.json ]; then rm -f /home/agent/.config/podio/passkeys.json; elif",
            "\"repos\": [\n    \"acme/web\"\n  ]",
            "WorkingDirectory=/var/lib/podio-page",
            "[ \"$(getent passwd podio-page | cut -d: -f6)\" = /var/lib/podio-page ]",
            "ProtectHome=read-only",
            "sudo -u podio-page env HOME=/var/lib/podio-page gh auth login",
            "sudo systemctl start podio-page-acme.service",
            "install -o podio-page -g podio-page -m 600 /home/agent/.config/podio/passkeys.json",
            "setfacl -x u:podio-page /home/agent /home/agent/.local /home/agent/.local/share /home/agent/.local/share/orchestration 2>/dev/null || true",
            "setfacl -R -x u:podio-page /home/agent/.local/share/orchestration/other 2>/dev/null || true",
            "d /run/podio 0755 root root -\nd /run/podio/acme 2750 agent podio-page -\nd /run/podio/other 2750 agent podio-page -\n",
            "systemd-tmpfiles --create /etc/tmpfiles.d/podio-page.conf",
            "systemctl --user --machine=agent@ stop orchestration-status-acme.service || true",
            "trap 'echo \"sealing stopped part way; starting the pages as they ran\" >&2; systemctl --user --machine=agent@ start orchestration-status-acme.service || true' ERR INT",
            "trap - ERR INT\n",
            "chown -R agent: /home/agent/.local/share/orchestration/other",
            " seal --drained acme other; then systemctl --user --machine=agent@ start orchestration-status-acme.service || true;",
            "runuser -u agent -- env -i HOME=/home/agent USER=agent PATH=/usr/local/bin:/usr/bin:/bin",
            "for u in /etc/systemd/system/podio-broker-*.service /etc/systemd/system/podio-page-*.service; do",
            "cat > /etc/systemd/system/podio-broker-other.service <<'UNIT'",
            "User=agent\nGroup=agent\nEnvironment=HOME=/home/agent",
            "Environment=PODIO_SCOPE=other",
            "ExecStart=/usr/local/bin/podio page broker --socket /run/podio/other/page.sock",
            "systemctl enable --now podio-broker-acme.service",
            "After=network-online.target podio-broker-acme.service podio-broker-other.service",
            "\"broker_dir\": \"/run/podio\"",
            "\"scopes\": [\n    \"acme\",\n    \"other\"\n  ]",
            "\"uid\": __PAGE_UID__",
            "\"proxy_uid\": __PROXY_UID__",
            "pid=$(systemctl show -p MainPID --value tailscaled.service",
            "proxy=$(awk '/^Uid:/{print $2}' /proc/$pid/status)",
            "[ \"$proxy\" != \"$(id -u agent)\" ]",
            "\"merging_logins\": [\n    \"person\"\n  ]",
            "User=podio-page",
            "ExecStart=/usr/local/bin/podio serve acme --port 8782 --origin https://box:18782 --tab other --isolated --broker /run/podio",
            "install -d -o podio-page -g podio-page -m 755 /var/lib/podio-page-public",
            "\"public_dir\": \"/var/lib/podio-page-public\"",
            "ReadWritePaths=/var/lib/podio-page /var/lib/podio-page-public\n",
            "systemctl --user --machine=agent@ disable --now orchestration-status-acme.service",
            "systemctl enable podio-page-acme.service",
        ] {
            assert!(s.contains(want), "{want}\n---\n{s}");
        }
        // The old pages stop, and the drain is checked again, before anything changes.
        let stop = s.find("stop orchestration-status-acme.service").unwrap();
        let check = s.find("seal --drained").unwrap();
        assert!(stop < check && check < s.find("useradd").unwrap(), "{s}");
        // The page's user is given nothing of the agents' any more, and its unit names no store.
        assert!(!s.contains("setfacl -m u:podio-page"), "{s}");
        assert!(!s.contains("-m u:podio-page:rwX"), "{s}");
        let page_unit = s
            .split("podio-page-acme.service <<'UNIT'")
            .nth(1)
            .and_then(|r| r.split("UNIT").next())
            .unwrap();
        assert!(!page_unit.contains("orchestration"), "{page_unit}");
        let check = std::process::Command::new("bash")
            .args(["-n", "-c", &s])
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    #[test]
    fn nothing_unplain_or_missing_goes_into_the_script() {
        let mut p = plan();
        p.merging_logins = vec!["a b".into()];
        assert!(script(&p).is_err());
        let mut p = plan();
        p.tools.retain(|(n, _, _)| n != "urzua");
        assert!(script(&p).is_err());
        let mut p = plan();
        p.pages.clear();
        assert!(script(&p).is_err());
        for bad in ["acme", "acme/../x", "a b/c"] {
            let mut p = plan();
            p.repos = vec![bad.into()];
            assert!(script(&p).is_err(), "{bad}");
        }
        let dir = std::env::temp_dir().join(format!("podio-seal-shim-{}", std::process::id()));
        std::fs::write(&dir, "#!/usr/bin/env node\n").unwrap();
        assert!(release_sum(&dir)
            .unwrap_err()
            .contains("not a release binary"));
        let _ = std::fs::remove_file(&dir);
    }
}
