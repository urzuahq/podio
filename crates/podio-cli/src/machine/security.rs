//! Security settings in `~/.config/podio/security.json`: machine-wide, or per scope. A setting
//! that loosens protection while a passkey exists is refused here; only the page, with the
//! person's passkey, can loosen it.

use std::io::Write;
use std::path::{Path, PathBuf};

use podio_state::Actor;
use serde_json::{json, Map, Value};

use super::{out, Exit, Result};
use crate::scope::Ctx;

#[derive(clap::Args)]
pub(crate) struct Args {
    #[arg(value_enum)]
    verb: Verb,
    key: Option<String>,
    value: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Verb {
    Show,
    Set,
}

const ALL_ACTIONS: &[&str] = &[
    "answer",
    "todo",
    "merge",
    "approve",
    "approve-merge",
    "merge-batch",
    "approve-batch",
    "accept",
    "apply",
    "gate",
];

/// Each setting with its default, and the words it takes (None: parsed by its own rule).
const SETTINGS: &[(&str, &str, Option<&[&str]>)] = &[
    ("page_auth", "\"off\"", Some(&["passkey", "off"])),
    ("page_auth_actions", "", None),
    (
        "override_person_classes",
        "\"refuse\"",
        Some(&["refuse", "allow"]),
    ),
    ("bypass_warning", "\"info\"", Some(&["info", "warn", "off"])),
    (
        "decision_merge_asks",
        "\"refuse\"",
        Some(&["refuse", "warn", "allow"]),
    ),
    ("gates_off", "[]", None),
    ("github_reads", "\"user\"", Some(&["user", "app"])),
    ("github_read_token_cmd", "\"\"", None),
    ("notify_tool", "\"\"", None),
    (super::agent_git::SETTING, "\"\"", None),
];

/// Settings that name a command the page's server runs: every change on the page takes a fresh
/// passkey step-up, clearing one included.
pub(crate) const COMMANDS: &[&str] = &["github_read_token_cmd", "notify_tool"];

/// Where reads come from, and what `podio doctor` compares git's config with, not what is
/// protected: changing one never needs a passkey.
const NOT_SECURITY: &[&str] = &["github_reads", super::agent_git::SETTING];

fn strictness(key: &str) -> &'static [&'static str] {
    match key {
        "page_auth" => &["off", "passkey"],
        "override_person_classes" => &["allow", "refuse"],
        "bypass_warning" => &["off", "info", "warn"],
        "decision_merge_asks" => &["allow", "warn", "refuse"],
        _ => &[],
    }
}

fn default_of(key: &str) -> Value {
    if key == "page_auth_actions" {
        return json!(ALL_ACTIONS);
    }
    SETTINGS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map_or(Value::Null, |(_, d, _)| {
            serde_json::from_str(d).expect("a setting's default is JSON")
        })
}

fn security_file() -> Result<PathBuf> {
    Ok(super::config_dir()?.join("security.json"))
}

fn read_json(path: &Path, default: Value) -> Result<Value> {
    match std::fs::read_to_string(path) {
        Ok(t) => serde_json::from_str(&t)
            .map_err(|e| format!("{} is not valid JSON: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(default),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// `{machine, scopes}` from the settings file.
fn security_doc() -> Result<(Map<String, Value>, Map<String, Value>)> {
    let doc = read_json(&security_file()?, json!({}))?;
    let part = |k: &str| {
        doc.get(k)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    Ok((part("machine"), part("scopes")))
}

fn setting_in(
    machine: &Map<String, Value>,
    scopes: &Map<String, Value>,
    key: &str,
    scope: Option<&str>,
) -> Value {
    scope
        .and_then(|s| scopes.get(s))
        .and_then(|s| s.get(key))
        .or_else(|| machine.get(key))
        .cloned()
        .unwrap_or_else(|| default_of(key))
}

/// One setting's effective value for a scope; the default when the file is unreadable.
pub(crate) fn setting(key: &str, scope: Option<&str>) -> Value {
    let (machine, scopes) = security_doc().unwrap_or_default();
    setting_in(&machine, &scopes, key, scope)
}

fn settings_of(
    machine: &Map<String, Value>,
    scopes: &Map<String, Value>,
    scope: Option<&str>,
) -> Value {
    Value::Object(
        SETTINGS
            .iter()
            .map(|(k, _, _)| ((*k).to_string(), setting_in(machine, scopes, k, scope)))
            .collect(),
    )
}

fn passkeys() -> Result<usize> {
    let doc = read_json(
        &super::config_dir()?.join("passkeys.json"),
        json!({"credentials": []}),
    )?;
    Ok(doc
        .get("credentials")
        .and_then(Value::as_array)
        .map_or(0, Vec::len))
}

fn items(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

fn gate_name(s: &str) -> bool {
    (1..=60).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn parse_value(key: &str, value: &str) -> Result<Value> {
    let value = if key == "bypass_warning" && value == "on" {
        "warn"
    } else {
        value
    };
    let Some((_, _, words)) = SETTINGS.iter().find(|(k, _, _)| *k == key) else {
        let names: Vec<&str> = SETTINGS.iter().map(|(k, _, _)| *k).collect();
        return Err(format!(
            "unknown setting {}; one of {}",
            crate::records::common::repr(key),
            names.join(", ")
        ));
    };
    match key {
        "page_auth_actions" => {
            let mut got = items(value);
            if got == ["all"] {
                got = ALL_ACTIONS.iter().map(|s| (*s).to_string()).collect();
            }
            let bad: Vec<&String> = got
                .iter()
                .filter(|x| !ALL_ACTIONS.contains(&x.as_str()))
                .collect();
            if !bad.is_empty() {
                let bad: Vec<String> = bad
                    .iter()
                    .map(|b| crate::records::common::repr(b))
                    .collect();
                return Err(format!(
                    "page_auth_actions: unknown route(s) [{}]; choose from {} or all",
                    bad.join(", "),
                    ALL_ACTIONS.join(", ")
                ));
            }
            Ok(json!(ALL_ACTIONS
                .iter()
                .filter(|a| got.iter().any(|g| g == *a))
                .collect::<Vec<_>>()))
        }
        "gates_off" => {
            let mut got = items(value);
            if got == ["none"] || got == ["-"] {
                got.clear();
            }
            if !got.iter().all(|x| gate_name(x)) {
                return Err("gates_off: a comma-separated list of gate names, or none".into());
            }
            got.sort();
            got.dedup();
            Ok(json!(got))
        }
        super::agent_git::SETTING => {
            let v = if matches!(value, "-" | "none") {
                ""
            } else {
                value.trim()
            };
            if v.chars().count() > 1000 || (!v.is_empty() && super::agent_git::parse(v).is_none()) {
                return Err(format!(
                    "{key}: </absolute/path/to/the/agents' gitconfig> <the credential helper it should name>, or none"
                ));
            }
            Ok(json!(v))
        }
        k if COMMANDS.contains(&k) => {
            let v = if matches!(value, "-" | "none") {
                ""
            } else {
                value.trim()
            };
            if v.chars().count() > 1000 || (!v.is_empty() && v.split_whitespace().next().is_none())
            {
                return Err(format!(
                    "{key}: a command line of at most 1000 characters, or none"
                ));
            }
            if key == "notify_tool" && !v.is_empty() && approved(v).is_none() {
                return Err(
                    "notify_tool: <sha256> </absolute/path/to/the/program>, or none".into(),
                );
            }
            Ok(json!(v))
        }
        _ => {
            let words = words.unwrap_or(&[]);
            if words.contains(&value) {
                Ok(json!(value))
            } else {
                Err(format!("{key}: one of {}", words.join(", ")))
            }
        }
    }
}

/// The hash and program an approved `notify_tool` names.
pub(crate) fn approved(v: &str) -> Option<(&str, &Path)> {
    let (hash, path) = v.split_once(' ')?;
    let hex = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    (hex && path.starts_with('/')).then_some((hash, Path::new(path)))
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Whether going from `old` to `new` keeps or raises protection.
fn tightens(key: &str, old: &Value, new: &Value) -> bool {
    match key {
        k if COMMANDS.contains(&k) => new.as_str().is_none_or(str::is_empty) || new == old,
        k if NOT_SECURITY.contains(&k) => true,
        "page_auth_actions" => {
            let n = strings(new);
            strings(old).iter().all(|o| n.contains(o))
        }
        "gates_off" => {
            let o = strings(old);
            strings(new).iter().all(|n| o.contains(n))
        }
        _ => {
            let order = strictness(key);
            let at = |v: &Value| v.as_str().and_then(|s| order.iter().position(|w| *w == s));
            match (at(old), at(new)) {
                (Some(o), Some(n)) => n >= o,
                _ => false,
            }
        }
    }
}

/// Holds the passkeys lock for as long as it lives, so a setting and a passkey can't race.
struct Lock(std::fs::File);

impl Lock {
    fn take() -> Result<Lock> {
        let dir = super::config_dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = dir.join(".passkeys.lock");
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let f = opts
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            // SAFETY: flock on a descriptor this function owns; no memory is touched.
            if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(format!("can't lock {}", path.display()));
            }
        }
        Ok(Lock(f))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            // SAFETY: unlocks the descriptor this lock owns.
            unsafe {
                libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

fn write_private(path: &Path, doc: &Value) -> Result<()> {
    let dir = path.parent().ok_or("a settings file has a folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("security.json"),
        std::process::id()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let written = opts.open(&tmp).and_then(|mut f| {
        f.write_all(crate::messages::pretty(doc).as_bytes())?;
        f.sync_all()
    });
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

/// Stores one setting for the machine (scope None) or one scope; `(old, new)`.
fn set_setting(
    key: &str,
    value: &str,
    scope: Option<&str>,
    has_session: bool,
    shown: Option<&Shown<'_>>,
) -> std::result::Result<(Value, Value), NotSet> {
    let new = parse_value(key, value)?;
    let _lock = Lock::take()?;
    let (mut machine, mut scopes) = security_doc()?;
    if let Some(p) = shown {
        let now = setting_in(&machine, &scopes, key, Some(p.scope));
        if p.value != Some(&now) {
            return Err(NotSet::Changed(now));
        }
        if scope.is_none() && scopes.get(p.scope).is_some_and(|s| s.get(key).is_some()) {
            let beneath = setting_in(&machine, &scopes, key, None);
            if p.machine != Some(&beneath) {
                return Err(NotSet::ChangedBeneath(beneath));
            }
        }
    }
    let old = setting_in(&machine, &scopes, key, scope);
    if !tightens(key, &old, &new) && passkeys()? > 0 && !has_session {
        return Err(NotSet::Refused(format!(
            "{key} {} -> {} loosens security while a passkey exists: change it from the page with your passkey",
            py(&old),
            py(&new)
        )));
    }
    match scope {
        Some(s) => {
            let entry = scopes.entry(s).or_insert_with(|| json!({}));
            if !entry.is_object() {
                *entry = json!({});
            }
            entry
                .as_object_mut()
                .expect("just made an object")
                .insert(key.into(), new.clone());
        }
        None => {
            machine.insert(key.into(), new.clone());
        }
    }
    write_private(
        &security_file()?,
        &json!({"machine": machine, "scopes": scopes}),
    )?;
    Ok((old, new))
}

/// A value as Python's `str()` prints it in a message.
fn py(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => format!(
            "[{}]",
            a.iter()
                .map(|x| x
                    .as_str()
                    .map_or_else(|| x.to_string(), crate::records::common::repr))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => other.to_string(),
    }
}

fn scopes_with_state() -> Vec<String> {
    if let Some(reach) = crate::web::broker::scopes() {
        return reach;
    }
    let Ok(root) = crate::paths::state_root() else {
        return Vec::new();
    };
    let mut names: Vec<String> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join(store_file()).exists())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn store_file() -> String {
    std::env::var("PODIO_STATE_FILE")
        .ok()
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| "state.db".into())
}

/// Logs a change in the scope it applies to, or in every scope here for a machine-wide one.
fn log_change(ctx: &Ctx, key: &str, old: &Value, new: &Value, scope: Option<&str>) {
    let who = match ctx.actor.as_deref().filter(|a| !a.is_empty()) {
        Some(_) => ctx.actor().unwrap_or(Actor::Central),
        None => Actor::Kit("cli".into()),
    };
    let change = Change {
        key,
        old,
        new,
        scope,
        via: "cli",
        auth: "none",
        passkey: None,
    };
    log_as(ctx, &who, &change);
}

/// One setting's change, as `security.changed` logs it.
pub(crate) struct Change<'a> {
    pub key: &'a str,
    pub old: &'a Value,
    pub new: &'a Value,
    pub scope: Option<&'a str>,
    pub via: &'a str,
    pub auth: &'a str,
    /// The passkey of the step-up that allowed the change, when one did.
    pub passkey: Option<&'a str>,
}

/// Logs `change` as `who` in the scope it applies to, or in every scope here for a machine-wide one.
pub(crate) fn log_as(ctx: &Ctx, who: &Actor, change: &Change<'_>) {
    let Change {
        key,
        old,
        new,
        scope,
        via,
        auth,
        passkey,
    } = *change;
    let targets = scope.map_or_else(scopes_with_state, |s| vec![s.to_string()]);
    let mut payload = json!({"key": key, "from": old, "to": new, "scope": scope.unwrap_or("machine"), "via": via, "auth": auth});
    if let Some(p) = passkey {
        payload["stepup_passkey"] = json!(p);
    }
    for s in targets {
        let c = Ctx {
            scope: Some(s.clone()),
            actor: ctx.actor.clone(),
        };
        let logged = c.open().and_then(|st| {
            st.append_event(who, "security.changed", Some(key), &payload)
                .map_err(|e| e.to_string())
        });
        if let Err(e) = logged {
            eprintln!("warning: could not log the change in {s}: {e}");
        }
    }
}

/// The page's value for `key` in the CLI's text form: a list for the list settings, else text.
fn page_text(key: &str, v: &Value) -> Result<String> {
    let listed = matches!(key, "page_auth_actions" | "gates_off");
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Null if COMMANDS.contains(&key) => Ok(String::new()),
        Value::Array(a) if listed => a
            .iter()
            .map(|x| x.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .map(|xs| xs.join(","))
            .ok_or_else(|| {
                if key == "gates_off" {
                    "gates_off: a comma-separated list of gate names, or none".to_string()
                } else {
                    format!(
                        "page_auth_actions: a list of routes; choose from {} or all",
                        ALL_ACTIONS.join(", ")
                    )
                }
            }),
        other => parse_value(key, &other.to_string()).map(|_| other.to_string()),
    }
}

/// The value a page showed for a setting, for the scope it serves.
pub(crate) struct Shown<'a> {
    pub scope: &'a str,
    /// None when the page didn't say.
    pub value: Option<&'a Value>,
    /// The machine's value beside it, which the scope's own hides.
    pub machine: Option<&'a Value>,
}

/// Why a setting wasn't stored.
pub(crate) enum NotSet {
    /// It isn't what the page showed any more; its value now.
    Changed(Value),
    /// The same for the machine's value, which the scope's own hides.
    ChangedBeneath(Value),
    Refused(String),
}

impl From<String> for NotSet {
    fn from(e: String) -> Self {
        NotSet::Refused(e)
    }
}

/// Stores one setting from the page, where `may_loosen` (a passkey step-up) lets it loosen, while
/// it still is what the page showed.
pub(crate) fn set_from_page(
    key: &str,
    value: &Value,
    scope: Option<&str>,
    may_loosen: bool,
    shown: &Shown<'_>,
) -> std::result::Result<(Value, Value), NotSet> {
    if !SETTINGS.iter().any(|(k, _, _)| *k == key) {
        return Err(parse_value(key, "").err().unwrap_or_default().into());
    }
    set_setting(key, &page_text(key, value)?, scope, may_loosen, Some(shown))
}

/// The value `set_from_page` stores for `value`; None for one it refuses.
pub(crate) fn page_value(key: &str, value: &Value) -> Option<Value> {
    let known = SETTINGS.iter().any(|(k, _, _)| *k == key);
    let text = page_text(key, value).ok().filter(|_| known)?;
    parse_value(key, &text).ok()
}

/// Whether storing this page value would loosen protection while a passkey exists; false for a
/// value `set_from_page` would refuse anyway.
pub(crate) fn page_loosens(key: &str, value: &Value, scope: Option<&str>) -> bool {
    if !SETTINGS.iter().any(|(k, _, _)| *k == key) {
        return false;
    }
    let Ok(new) = page_text(key, value).and_then(|v| parse_value(key, &v)) else {
        return false;
    };
    let Ok((machine, scopes)) = security_doc() else {
        return false;
    };
    let old = setting_in(&machine, &scopes, key, scope);
    !tightens(key, &old, &new) && passkeys().unwrap_or(0) > 0
}

/// Every setting's effective value for a scope, as the page shows them.
pub(crate) fn effective(scope: Option<&str>) -> Value {
    let (machine, scopes) = security_doc().unwrap_or_default();
    settings_of(&machine, &scopes, scope)
}

/// The machine's value of each setting `scope` has its own value for, which hides it.
pub(crate) fn hidden(scope: &str) -> Value {
    let (machine, scopes) = security_doc().unwrap_or_default();
    let own = |k: &str| scopes.get(scope).is_some_and(|s| s.get(k).is_some());
    let value = |k: &str| (k.to_string(), setting_in(&machine, &scopes, k, None));
    let keys = SETTINGS.iter().map(|(k, _, _)| *k).filter(|k| own(k));
    Value::Object(keys.map(value).collect())
}

/// `page_auth` for a scope as the page enforces it: the value set for the scope or the machine;
/// when neither sets one, `passkey` once a passkey exists, since enrolling the first one turns it on.
pub(crate) fn page_auth(scope: Option<&str>) -> String {
    let (machine, scopes) = security_doc().unwrap_or_default();
    let set = scope
        .and_then(|s| scopes.get(s))
        .and_then(|s| s.get("page_auth"))
        .or_else(|| machine.get("page_auth"))
        .and_then(Value::as_str);
    match set {
        Some(v) => v.to_string(),
        None if passkeys().unwrap_or(0) > 0 => "passkey".into(),
        None => "off".into(),
    }
}

/// Sets the machine's `page_auth` to `to` unless it already is; the old value when it changed.
pub(crate) fn turn_page_auth(to: &str) -> Result<Option<Value>> {
    let _lock = Lock::take()?;
    let (mut machine, scopes) = security_doc()?;
    let old = setting_in(&machine, &scopes, "page_auth", None);
    let changes = if to == "off" {
        machine.get("page_auth").and_then(Value::as_str) == Some("passkey")
    } else {
        old != json!(to)
    };
    if !changes {
        return Ok(None);
    }
    machine.insert("page_auth".into(), json!(to));
    write_private(
        &security_file()?,
        &json!({"machine": machine, "scopes": scopes}),
    )?;
    Ok(Some(old))
}

/// The page-set standing approvals: `approvals.allow.<kind>.<class>`, kept per scope.
pub(crate) const ALLOW_PREFIX: &str = "approvals.allow.";
const ALLOW_FIELD: &str = "approvals.allow";

/// The scope's `approvals.allow` rules, as `allow_rules`, but a settings file that doesn't read is
/// an error rather than no rules: for a check that must not pass on a file it couldn't read.
pub(crate) fn allow_rules_strict(scope: &str) -> Result<Map<String, Value>> {
    let (_, scopes) = security_doc()?;
    Ok(scopes
        .get(scope)
        .and_then(|s| s.get(ALLOW_FIELD))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default())
}

/// The scope's `approvals.allow` rules, keyed `<kind>.<class>`; an entry that isn't a record is skipped.
pub(crate) fn allow_rules(scope: &str) -> Map<String, Value> {
    let (_, scopes) = security_doc().unwrap_or_default();
    scopes
        .get(scope)
        .and_then(|s| s.get(ALLOW_FIELD))
        .and_then(Value::as_object)
        .map(|rules| {
            rules
                .iter()
                .filter(|(_, r)| r.is_object())
                .map(|(k, r)| (k.clone(), r.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Stores (`Some`) or removes (`None`) one allow rule of a scope; the rule it replaced.
pub(crate) fn put_allow(scope: &str, rule: &str, record: Option<Value>) -> Result<Value> {
    let _lock = Lock::take()?;
    let (machine, mut scopes) = security_doc()?;
    let entry = scopes.entry(scope).or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    let s = entry.as_object_mut().expect("just made an object");
    let rules = s.entry(ALLOW_FIELD).or_insert_with(|| json!({}));
    if !rules.is_object() {
        *rules = json!({});
    }
    let rules = rules.as_object_mut().expect("just made an object");
    let old = match record {
        Some(r) => rules.insert(rule.to_string(), r),
        None => rules.shift_remove(rule),
    }
    .unwrap_or(Value::Null);
    write_private(
        &security_file()?,
        &json!({"machine": machine, "scopes": scopes}),
    )?;
    Ok(old)
}

/// `--scope` given on the command line. `PODIO_SCOPE` alone never moves a machine-wide setting
/// into one scope: the running engine read this flag only.
fn explicit_scope(ctx: &Ctx) -> Option<&str> {
    let given = std::env::args().skip(1).any(|a| {
        a == "--scope"
            || a == "-s"
            || a.starts_with("--scope=")
            || (a.starts_with("-s") && a.len() > 2)
    });
    ctx.scope.as_deref().filter(|s| given && !s.is_empty())
}

pub(super) fn run(ctx: &Ctx, a: &Args) -> std::result::Result<(), Exit> {
    if ctx.actor.as_deref().is_some_and(|s| s.starts_with("task/")) {
        return Err(format!(
            "{} may run only `podio prove` and `podio proof`; the domain records everything else",
            ctx.actor.as_deref().unwrap_or_default()
        )
        .into());
    }
    let scope = explicit_scope(ctx);
    if a.verb == Verb::Show {
        let (machine, scopes) = security_doc()?;
        out(&json!({
            "effective": settings_of(&machine, &scopes, scope),
            "machine": machine,
            "scope": scope.and_then(|s| scopes.get(s)).cloned(),
            "passkeys": passkeys()?,
        }));
        return Ok(());
    }
    let (Some(key), Some(value)) = (a.key.as_deref(), a.value.as_deref()) else {
        return Err("podio security set <key> <value> [--scope S]".into());
    };
    if key.starts_with(ALLOW_PREFIX) {
        return Err(format!(
            "{key} is set only from the page, with your passkey; revoke it there too"
        )
        .into());
    }
    let (old, new) = set_setting(key, value, scope, false, None).map_err(|e| match e {
        NotSet::Refused(e) => e,
        NotSet::Changed(now) | NotSet::ChangedBeneath(now) => format!("{key} is {} now", py(&now)),
    })?;
    if old != new {
        log_change(ctx, key, &old, &new, scope);
    }
    out(&json!({"key": key, "from": old, "to": new, "scope": scope.unwrap_or("machine")}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_parse_as_the_running_engine_parses_them() {
        assert_eq!(parse_value("bypass_warning", "on").unwrap(), json!("warn"));
        assert_eq!(
            parse_value("page_auth_actions", "merge, answer").unwrap(),
            json!(["answer", "merge"])
        );
        assert_eq!(
            parse_value("page_auth_actions", "all").unwrap(),
            json!(ALL_ACTIONS)
        );
        assert!(parse_value("page_auth_actions", "nope").is_err());
        assert_eq!(
            parse_value("gates_off", "b,a,a").unwrap(),
            json!(["a", "b"])
        );
        assert_eq!(parse_value("gates_off", "none").unwrap(), json!([]));
        assert!(parse_value("gates_off", "a b").is_err());
        assert_eq!(
            parse_value("github_read_token_cmd", "-").unwrap(),
            json!("")
        );
        let send = format!("{} /opt/notify/send", "a".repeat(64));
        assert_eq!(parse_value("notify_tool", &send).unwrap(), json!(send));
        assert_eq!(parse_value("notify_tool", "none").unwrap(), json!(""));
        assert!(parse_value("notify_tool", "/opt/send").is_err(), "no hash");
        assert!(parse_value("notify_tool", "abc /opt/send").is_err());
        assert!(parse_value("notify_tool", &format!("{} send", "a".repeat(64))).is_err());
        assert!(parse_value("page_auth", "on").is_err());
        assert!(parse_value("nope", "x")
            .unwrap_err()
            .starts_with("unknown setting 'nope'"));
    }

    #[test]
    fn loosening_is_told_apart_from_tightening() {
        assert!(tightens("page_auth", &json!("off"), &json!("passkey")));
        assert!(!tightens("page_auth", &json!("passkey"), &json!("off")));
        assert!(tightens(
            "page_auth_actions",
            &json!(["merge"]),
            &json!(["answer", "merge"])
        ));
        assert!(!tightens(
            "page_auth_actions",
            &json!(["answer", "merge"]),
            &json!(["merge"])
        ));
        assert!(tightens("gates_off", &json!(["a", "b"]), &json!(["a"])));
        assert!(!tightens("gates_off", &json!([]), &json!(["a"])));
        assert!(tightens("github_reads", &json!("user"), &json!("app")));
        assert!(!tightens(
            "github_read_token_cmd",
            &json!(""),
            &json!("pass gh")
        ));
        assert!(!tightens("notify_tool", &json!(""), &json!("x /send")));
        assert!(tightens("notify_tool", &json!("x /send"), &json!("")));
    }

    #[test]
    fn a_scope_overrides_the_machine_which_overrides_the_default() {
        let machine = json!({"page_auth": "passkey"});
        let scopes = json!({"a": {"page_auth": "off"}});
        let (m, s) = (machine.as_object().unwrap(), scopes.as_object().unwrap());
        assert_eq!(setting_in(m, s, "page_auth", Some("a")), json!("off"));
        assert_eq!(setting_in(m, s, "page_auth", Some("b")), json!("passkey"));
        assert_eq!(setting_in(m, s, "bypass_warning", None), json!("info"));
    }
}
