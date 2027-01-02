//! A scope's status page folder: `status.json`, the page's `index.html` link into the kit, the
//! service that serves it, and its tailnet URL in `.orch.json`.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::exec::{Call, Fail, Sys};
use super::{out, Exit, Result};
use crate::scope::Ctx;

const STATES: &[&str] = &["blocked", "done", "idle", "moving", "waiting"];
const KNOWN: &[&str] = &[
    "scope",
    "headline",
    "updated",
    "timezone",
    "needs_you",
    "risks",
    "withdrawn",
    "changes",
    "domains",
    "deploys",
    "spend",
    "observe",
    "roster",
    "waiting_on",
    "decided",
    "machines",
    "problems",
    "policy",
    "todos",
    "undelivered",
    "delivery_pending",
    "bypass",
];

#[derive(clap::Args)]
pub(crate) struct Args {
    #[arg(value_enum)]
    action: Action,
    /// The scope; for `check`, the file to check.
    arg: Option<String>,
    /// For `write`: the status file, or `-` for stdin.
    file: Option<String>,
    #[arg(long)]
    port: Option<u16>,
    /// For `init`: the page's public origin, passed to `podio serve`; repeat for more. With it, init
    /// leaves exposing the port to you and doesn't run devbox-serve. Without it, init keeps the
    /// origins it recorded, else uses the URL devbox-serve prints.
    #[arg(long, value_name = "URL")]
    origin: Vec<String>,
    #[arg(long)]
    purge: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Action {
    Init,
    Write,
    Check,
    Url,
    Off,
}

impl Action {
    fn word(self) -> &'static str {
        match self {
            Action::Init => "init",
            Action::Write => "write",
            Action::Check => "check",
            Action::Url => "url",
            Action::Off => "off",
        }
    }
}

pub(crate) fn scope_dir(scope: &str) -> Result<PathBuf> {
    let ok = !scope.is_empty()
        && scope.len() <= 41
        && scope.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && scope
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok {
        return Err("scope must be lowercase letters, digits and dashes".into());
    }
    Ok(crate::paths::state_root()?.join(scope))
}

/// The page's `.orch.json`: `{scope, port, url, dir}`, or empty.
pub(crate) fn page_state(dir: &Path) -> Map<String, Value> {
    std::fs::read_to_string(dir.join(".orch.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn read_input(path: Option<&str>) -> Result<String> {
    match path {
        None | Some("-") => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| format!("stdin: {e}"))?;
            Ok(s)
        }
        Some(p) => std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}")),
    }
}

fn load_doc(path: Option<&str>) -> Result<Value> {
    serde_json::from_str(&read_input(path)?).map_err(|e| format!("not JSON: {e}"))
}

fn items(doc: &Value, key: &str) -> Vec<Value> {
    doc.get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// What makes a status document invalid, as the page reads it.
pub(crate) fn validate(doc: &Value) -> Vec<String> {
    let Some(top) = doc.as_object() else {
        return vec!["top level must be an object".into()];
    };
    let mut errs = Vec::new();
    let mut need = |ok: bool, msg: String| {
        if !ok {
            errs.push(msg);
        }
    };
    for k in ["scope", "headline", "updated"] {
        need(
            top.get(k)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty()),
            format!("{k}: required string"),
        );
    }
    let updated = match top.get("updated") {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    need(
        crate::records::clock::parse(&updated).is_some(),
        "updated: must be ISO 8601".into(),
    );
    let is_bool = |v: Option<&Value>| v.is_none_or(Value::is_boolean);
    for (i, d) in items(doc, "needs_you").iter().enumerate() {
        need(
            d.get("title").is_some_and(Value::is_string),
            format!("needs_you[{i}].title: required"),
        );
        need(
            d.get("replies").is_none_or(Value::is_array),
            format!("needs_you[{i}].replies: list of strings"),
        );
        need(
            is_bool(d.get("urgent")),
            format!("needs_you[{i}].urgent: boolean"),
        );
        need(
            is_bool(d.get("page")),
            format!("needs_you[{i}].page: boolean"),
        );
    }
    for (i, d) in items(doc, "domains").iter().enumerate() {
        need(
            d.get("name").is_some_and(Value::is_string),
            format!("domains[{i}].name: required"),
        );
        need(
            d.get("state")
                .and_then(Value::as_str)
                .is_some_and(|s| STATES.contains(&s)),
            format!(
                "domains[{i}].state: one of [{}]",
                STATES
                    .iter()
                    .map(|s| format!("'{s}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
        for (j, p) in items(d, "prs").iter().enumerate() {
            need(
                p.get("class").is_none_or(|c| c.is_string() || c.is_null()),
                format!("domains[{i}].prs[{j}].class: a string"),
            );
            need(
                p.get("url").is_some_and(Value::is_string),
                format!("domains[{i}].prs[{j}].url: required"),
            );
        }
    }
    for (i, s) in items(doc, "spend").iter().enumerate() {
        need(
            s.get("used").is_some_and(Value::is_number)
                && s.get("budget").is_some_and(Value::is_number),
            format!("spend[{i}]: used and budget are numbers"),
        );
    }
    errs.extend(
        top.keys()
            .filter(|k| !KNOWN.contains(&k.as_str()))
            .map(|k| format!("{k}: unknown key")),
    );
    errs
}

/// Replaces `path` with `doc` (indent 2, newline) through a temporary file.
pub(crate) fn atomic_write(path: &Path, doc: &Value) -> Result<()> {
    // Each writer its own temporary file, so two concurrent writers never publish each other's.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let text = format!("{}\n", crate::messages::indented(doc, 2));
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn now_local() -> String {
    crate::records::clock::iso_local(crate::records::clock::now_secs())
}

fn unit_name(scope: &str) -> String {
    format!("orchestration-status-{scope}")
}

/// What is wrong with the garita of the status page's service for `scope`: the one it names isn't a
/// program, or it names none and finds none where the page looks. None without such a service.
pub(super) fn garita_trouble(sys: &dyn Sys, scope: &str) -> Option<String> {
    let unit = unit_name(scope);
    let ask = |args: &[&str]| {
        let argv = [&["systemctl", "--user"], args].concat();
        sys.run(&Call::new(&argv).timeout(std::time::Duration::from_secs(5)))
            .ok()
            .filter(super::exec::Ran::ok)
            .map(|r| r.stdout)
    };
    let shown = ask(&["show", &unit, "-p", "Environment", "-p", "LoadState"])?;
    let env = shown.lines().find_map(|l| l.strip_prefix("Environment="))?;
    let words = shlex::split(env).unwrap_or_default();
    let of = |k: &str| {
        let set = words.iter().rev().find_map(|w| w.strip_prefix(k));
        set.filter(|v| !v.is_empty())
    };
    let Some(named) = of("PODIO_GARITA=") else {
        if shown.lines().any(|l| l == "LoadState=not-found") {
            return None;
        }
        let home = of("HOME=").map_or_else(crate::paths::home, |h| Some(h.into()));
        // A unit that sets no PATH has its manager's.
        let inherited = ask(&["show-environment"]).unwrap_or_default();
        let inherited = inherited.lines().find_map(|l| l.strip_prefix("PATH="));
        let path = of("PATH=").or(inherited).map(Into::into);
        let path = crate::proof::tool_path_for(path, home.as_deref());
        let found = std::env::split_paths(&path).any(|d| runs(&d.join("garita")));
        return (!found).then(|| {
            format!(
                "{unit}.service names no garita and finds none, so its page gets no verdicts: put \
                 garita on its PATH, or its full path in PODIO_GARITA, and restart the service"
            )
        });
    };
    (!runs(Path::new(named))).then(|| {
        format!(
            "PODIO_GARITA in {unit}.service is {named}, which isn't the full path of a program: \
             correct it and restart the service"
        )
    })
}

fn runs(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.is_absolute()
        && p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn used_ports() -> Vec<u64> {
    let Ok(root) = crate::paths::state_root() else {
        return Vec::new();
    };
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| page_state(&e.path()).get("port").and_then(Value::as_u64))
        .collect()
}

fn free_port(ctx: &Ctx) -> Result<u16> {
    let taken = used_ports();
    let first = super::count(ctx, "status.first_port");
    let span = super::count(ctx, "status.ports");
    (first..first.saturating_add(span))
        .filter(|p| !taken.contains(p))
        .filter_map(|p| u16::try_from(p).ok())
        .find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .ok_or_else(|| "no free port".to_string())
}

fn devbox_serve() -> Option<PathBuf> {
    super::which("devbox-serve", &[".local/bin/devbox-serve"])
}

fn run_ok(sys: &dyn Sys, argv: &[&str]) -> Result<()> {
    match sys.run(&Call::new(argv)) {
        Ok(r) if r.ok() => Ok(()),
        Ok(r) => Err(format!("{} failed: {}", argv.join(" "), r.stderr.trim())),
        Err(Fail::Timeout) => Err(format!("{} timed out", argv.join(" "))),
        Err(Fail::Spawn(e)) => Err(e),
    }
}

/// Variables the page server needs to find the same state, kit and garita this command used.
const PASSED_ON: &[&str] = &[
    "PODIO_STATE_ROOT",
    "PODIO_STATE_FILE",
    "PODIO_KIT",
    "PODIO_FALLBACK",
    "PODIO_GARITA",
];

fn passed_on() -> Vec<(&'static str, String)> {
    PASSED_ON
        .iter()
        .filter_map(|k| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| (*k, v))
        })
        .collect()
}

/// A word for a systemd unit line: quoted, with `%` doubled so systemd doesn't expand it.
fn systemd_word(s: &str) -> String {
    let s = s.replace('%', "%%");
    if !s.is_empty()
        && !s
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ';' | '$'))
    {
        return s;
    }
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "$$")
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn serve_argv(scope: &str, port: u16, origins: &[String]) -> Result<Vec<String>> {
    let exe = std::env::current_exe().map_err(|e| format!("can't find this binary: {e}"))?;
    let mut argv = vec![
        exe.display().to_string(),
        "serve".into(),
        scope.into(),
        "--port".into(),
        port.to_string(),
    ];
    for o in origins {
        argv.push("--origin".into());
        argv.push(o.clone());
    }
    Ok(argv)
}

fn install_service(sys: &dyn Sys, scope: &str, port: u16, origins: &[String]) -> Result<()> {
    let argv = serve_argv(scope, port, origins)?;
    let home = super::home()?;
    let name = unit_name(scope);
    match std::env::consts::OS {
        "linux" => {
            let unit = home.join(format!(".config/systemd/user/{name}.service"));
            let env: String = passed_on()
                .iter()
                .map(|(k, v)| format!("Environment={}\n", systemd_word(&format!("{k}={v}"))))
                .collect();
            let exec: Vec<String> = argv.iter().map(|a| systemd_word(a)).collect();
            write_file(
                &unit,
                &format!(
                    "[Unit]\nDescription=Orchestration status page ({scope})\n\n[Service]\n{env}ExecStart={}\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n",
                    exec.join(" ")
                ),
            )?;
            run_ok(sys, &["systemctl", "--user", "daemon-reload"])?;
            run_ok(sys, &["systemctl", "--user", "enable", "--now", &name])?;
            run_ok(sys, &["systemctl", "--user", "restart", &name])
        }
        "macos" => {
            let label = format!("local.{name}");
            let plist = home.join(format!("Library/LaunchAgents/{label}.plist"));
            let args: String = argv
                .iter()
                .map(|a| format!("<string>{}</string>", xml(a)))
                .collect();
            let env: String = passed_on()
                .iter()
                .map(|(k, v)| format!("<key>{}</key><string>{}</string>", xml(k), xml(v)))
                .collect();
            write_file(
                &plist,
                &format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key><array>{args}</array><key>EnvironmentVariables</key><dict>{env}</dict><key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>\n"
                ),
            )?;
            let dom = format!("gui/{}", uid());
            let _ = sys.run(&Call::new(&[
                "launchctl",
                "bootout",
                &format!("{dom}/{label}"),
            ]));
            run_ok(
                sys,
                &["launchctl", "bootstrap", &dom, &plist.display().to_string()],
            )
        }
        _ => Err("unsupported OS for the status service".into()),
    }
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and touches no memory.
    unsafe { libc::getuid() }
}

fn write_file(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn remove_service(sys: &dyn Sys, scope: &str) -> Result<()> {
    let home = super::home()?;
    let name = unit_name(scope);
    match std::env::consts::OS {
        "linux" => {
            let _ = sys.run(&Call::new(&[
                "systemctl",
                "--user",
                "disable",
                "--now",
                &name,
            ]));
            let _ = std::fs::remove_file(home.join(format!(".config/systemd/user/{name}.service")));
            let _ = sys.run(&Call::new(&["systemctl", "--user", "daemon-reload"]));
        }
        "macos" => {
            let label = format!("local.{name}");
            let _ = sys.run(&Call::new(&[
                "launchctl",
                "bootout",
                &format!("gui/{}/{label}", uid()),
            ]));
            let _ = std::fs::remove_file(home.join(format!("Library/LaunchAgents/{label}.plist")));
        }
        _ => {}
    }
    Ok(())
}

/// The page's URL: devbox-serve's tailnet URL, or this machine only without it.
fn expose(sys: &dyn Sys, port: u16) -> Result<(String, Option<String>)> {
    let Some(ds) = devbox_serve() else {
        return Ok((
            format!("http://127.0.0.1:{port}"),
            Some("devbox-serve not found; reachable on this machine only".into()),
        ));
    };
    let r = sys
        .run(&Call::new(&[ds.display().to_string(), port.to_string()]))
        .map_err(|e| match e {
            Fail::Timeout => "devbox-serve failed: timed out".to_string(),
            Fail::Spawn(e) => format!("devbox-serve failed: {e}"),
        })?;
    let both = format!("{}{}", r.stdout, r.stderr);
    let url = both
        .split_whitespace()
        .rev()
        .find_map(|w| w.find("https://").map(|i| &w[i..]))
        .map(str::to_string);
    match url {
        Some(u) if r.ok() => Ok((u, None)),
        _ => Err(format!(
            "devbox-serve failed: {}",
            if r.stderr.is_empty() {
                &r.stdout
            } else {
                &r.stderr
            }
            .trim()
        )),
    }
}

pub(super) fn run(sys: &dyn Sys, ctx: &Ctx, a: &Args) -> std::result::Result<(), Exit> {
    if a.action == Action::Check {
        let errs = validate(&load_doc(a.arg.as_deref())?);
        out(&json!({"ok": errs.is_empty(), "errors": errs}));
        return if errs.is_empty() {
            Ok(())
        } else {
            Err(Exit {
                code: 1,
                message: None,
            })
        };
    }
    let Some(scope) = a.arg.as_deref().filter(|s| !s.is_empty()) else {
        return Err(format!("status {} needs a scope", a.action.word()).into());
    };
    let d = scope_dir(scope)?;
    let st = page_state(&d);
    match a.action {
        Action::Init => init(sys, ctx, scope, &d, &st, a.port, &a.origin),
        Action::Write => {
            if !d.exists() {
                return Err(format!(
                    "no status page for {}; run `podio status init {scope}`",
                    crate::records::common::repr(scope)
                )
                .into());
            }
            let mut doc = load_doc(a.file.as_deref())?;
            if let Some(o) = doc.as_object_mut() {
                o.entry("updated").or_insert_with(|| json!(now_local()));
            }
            let errs = validate(&doc);
            if !errs.is_empty() {
                return Err(format!(
                    "invalid status: {}",
                    crate::records::common::dumps(&json!(errs))
                )
                .into());
            }
            let path = d.join("status.json");
            atomic_write(&path, &doc)?;
            let needs = doc
                .get("needs_you")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            out(
                &json!({"written": path.display().to_string(), "url": st.get("url"), "needs_you": needs}),
            );
            Ok(())
        }
        Action::Url => match st
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| !u.is_empty())
        {
            Some(u) => {
                println!("{u}");
                Ok(())
            }
            None => {
                Err(format!("no status page for {}", crate::records::common::repr(scope)).into())
            }
        },
        Action::Off => {
            remove_service(sys, scope)?;
            if let (Some(port), Some(ds)) = (st.get("port").and_then(Value::as_u64), devbox_serve())
            {
                let _ = sys.run(&Call::new(&[
                    ds.display().to_string(),
                    "off".into(),
                    port.to_string(),
                ]));
            }
            if a.purge {
                let _ = std::fs::remove_dir_all(&d);
            }
            out(&json!({"off": scope, "purged": a.purge}));
            Ok(())
        }
        Action::Check => unreachable!("handled above"),
    }
}

/// The page addresses `status init` recorded on this machine, by scope.
pub(crate) fn recorded_origins() -> std::collections::BTreeMap<String, Vec<String>> {
    let dirs =
        crate::paths::state_root().and_then(|r| std::fs::read_dir(r).map_err(|e| e.to_string()));
    dirs.into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path().join(".orch.json")).ok()?;
            let v: Value = serde_json::from_str(&text).ok()?;
            // A page set up before origins were recorded has only its URL.
            let origins: Vec<String> = match v.get("origins").and_then(Value::as_array) {
                Some(o) => o.iter().filter_map(Value::as_str).map(Into::into).collect(),
                None => vec![v.get("url")?.as_str()?.trim_end_matches('/').to_string()],
            };
            Some((e.file_name().into_string().ok()?, origins))
        })
        .collect()
}

/// The origins the unit serves, the page's URL and a note: explicit `--origin`s, else the ones
/// recorded, else the https URL devbox-serve prints. Never empty, since the server won't start
/// without one.
fn resolve_origins(
    sys: &dyn Sys,
    st: &Map<String, Value>,
    port: u16,
    explicit: &[String],
) -> Result<(Vec<String>, String, Option<String>)> {
    let recorded: Vec<String> = st
        .get("origins")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let origins = if explicit.is_empty() {
        recorded
    } else {
        explicit.to_vec()
    };
    for o in &origins {
        crate::web::parse_origin(o)?;
    }
    if let Some(first) = origins.first() {
        let url = first.clone();
        return Ok((origins, url, None));
    }
    let (url, note) = expose(sys, port).map_err(|e| {
        format!("{e}; pass --origin https://<host>[:<port>] to name the page's URL")
    })?;
    match crate::web::parse_origin(&url).ok().filter(|s| s.origin.scheme() == "https") {
        Some(site) => {
            let origin = site.origin.origin().ascii_serialization();
            Ok((vec![origin.clone()], origin, note))
        }
        None => Err(format!(
            "no https origin for the page ({url}{}): pass --origin https://<host>[:<port>], the URL its port is exposed at; the page server won't start without one",
            if note.is_some() { ", devbox-serve not found" } else { "" }
        )),
    }
}

fn init(
    sys: &dyn Sys,
    ctx: &Ctx,
    scope: &str,
    d: &Path,
    st: &Map<String, Value>,
    port: Option<u16>,
    origin: &[String],
) -> std::result::Result<(), Exit> {
    let port = match port {
        Some(p) => p,
        None => match st
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p > 0)
        {
            Some(p) => p,
            None => free_port(ctx)?,
        },
    };
    let (origins, url, note) = resolve_origins(sys, st, port, origin)?;
    std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    // An older engine linked its page template here; podio serve draws the page itself.
    let link = d.join("index.html");
    if link.is_symlink() {
        std::fs::remove_file(&link).map_err(|e| format!("{}: {e}", link.display()))?;
    }
    let status = d.join("status.json");
    if !status.exists() {
        atomic_write(
            &status,
            &json!({"scope": scope, "headline": "Setting up.", "updated": now_local()}),
        )?;
    }
    install_service(sys, scope, port, &origins)?;
    let st = json!({"scope": scope, "port": port, "url": url, "origins": origins, "dir": d.display().to_string()});
    std::fs::write(d.join(".orch.json"), crate::records::common::dumps(&st))
        .map_err(|e| format!("{}: {e}", d.display()))?;
    let mut shown = st;
    if let Some(n) = note {
        shown["note"] = json!(n);
    }
    out(&shown);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valid_status_has_no_errors() {
        let doc = json!({"scope": "s", "headline": "h", "updated": "2026-12-10T10:00:00+00:00",
            "needs_you": [{"title": "t", "replies": ["y"], "urgent": true}],
            "domains": [{"name": "api", "state": "moving", "prs": [{"url": "u", "class": null}]}],
            "spend": [{"used": 1, "budget": 2.5}]});
        assert_eq!(validate(&doc), Vec::<String>::new());
    }

    #[test]
    fn errors_are_named_as_the_running_engine_names_them() {
        let doc = json!({"headline": "", "updated": "soon", "needs_you": [{"urgent": "yes"}],
            "domains": [{"state": "busy", "prs": [{"class": 1}]}], "spend": [{"used": "1"}], "extra": 1});
        assert_eq!(
            validate(&doc),
            vec![
                "scope: required string",
                "headline: required string",
                "updated: must be ISO 8601",
                "needs_you[0].title: required",
                "needs_you[0].urgent: boolean",
                "domains[0].name: required",
                "domains[0].state: one of ['blocked', 'done', 'idle', 'moving', 'waiting']",
                "domains[0].prs[0].class: a string",
                "domains[0].prs[0].url: required",
                "spend[0]: used and budget are numbers",
                "extra: unknown key",
            ]
        );
        assert_eq!(validate(&json!([])), vec!["top level must be an object"]);
    }

    #[test]
    fn unit_words_are_quoted_for_systemd() {
        assert_eq!(systemd_word("/usr/bin/podio"), "/usr/bin/podio");
        assert_eq!(systemd_word("/a b/podio"), "\"/a b/podio\"");
        assert_eq!(systemd_word("K=50%"), "K=50%%");
    }
}
