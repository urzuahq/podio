//! Domain skills (RFC-9): versioned charters in the kit's `skills/<name>/`, pinned per scope, and
//! the hashes that tie a scope's pin and a launched thread to the exact files they were taken at.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use podio_state::{Collection, State};
use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::records::common::{die, is_set, log_change, now, obj, out, py_str, text, Res};
use crate::scope::Ctx;

/// The skill's files, in the order the files hash reads them.
pub(crate) const FILES: [&str; 3] = ["charter.md", "skill.json", "vars.schema.json"];
/// The most bytes a skill launch's vars file, or its scope's `common.md`, may hold: the decision
/// stores both whole, so the card shows exactly what the person approves.
pub(crate) const LAUNCH_FILE_MAX: usize = 32 * 1024;
use crate::web::auth::STEP_UP_AUTH as STEP_UP;

/// A kit skill as read from one folder: the kit's, or a scope's snapshot of a pin.
#[derive(Debug, Clone)]
pub(crate) struct Skill {
    pub name: String,
    pub version: u64,
    pub doc: Map<String, Value>,
    /// `(file, bytes)` for each of [`FILES`] that exists, in that order.
    pub files: Vec<(&'static str, Vec<u8>)>,
    /// Where the files were read: a folder, or `framework:<name>` for one built into podio.
    pub origin: String,
}

const FRAMEWORK_PREFIX: &str = "framework:";

/// `(file, bytes)` of one framework skill.
type Files = &'static [(&'static str, &'static [u8])];

/// The framework skills: this repo's `kit/skills/<name>/`, built into the binary.
pub(crate) const FRAMEWORK: &[(&str, Files)] =
    include!(concat!(env!("OUT_DIR"), "/framework_skills.rs"));

/// A skill name: lowercase letters, digits and dashes.
pub(crate) fn valid_name(name: &str) -> bool {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,40}$").expect("a valid pattern"))
        .is_match(name)
}

fn kit() -> Result<PathBuf, String> {
    crate::paths::kit().ok_or_else(|| "no kit: set PODIO_KIT or HOME".to_string())
}

/// `<kit>/skills/<name>`, the operator's override of a framework skill of that name.
fn kit_dir(name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err(format!(
            "skill {}: lowercase letters, digits and dashes",
            crate::records::common::repr(name)
        ));
    }
    Ok(kit()?.join("skills").join(name))
}

/// The skill `name`: the kit's folder when it holds a `skill.json`, else the framework's.
pub(crate) fn from_kit(name: &str) -> Result<Skill, String> {
    let dir = match kit_dir(name) {
        Ok(d) => d,
        Err(e) => return framework(name).unwrap_or(Err(e)),
    };
    if dir.join("skill.json").is_file() {
        return load(&dir, name);
    }
    framework(name).unwrap_or_else(|| load(&dir, name))
}

/// The framework skill `name` built into this binary, if there is one.
pub(crate) fn framework(name: &str) -> Option<Result<Skill, String>> {
    let (_, files) = FRAMEWORK.iter().find(|(n, _)| *n == name)?;
    let files = FILES
        .iter()
        .filter_map(|f| {
            files
                .iter()
                .find(|(g, _)| g == f)
                .map(|(_, b)| (*f, b.to_vec()))
        })
        .collect();
    Some(parse(files, format!("{FRAMEWORK_PREFIX}{name}"), name))
}

/// Reads a skill from where [`Skill::origin`] says it was read.
pub(crate) fn from_origin(origin: &str, name: &str) -> Result<Skill, String> {
    match origin.strip_prefix(FRAMEWORK_PREFIX) {
        Some(n) if n == name => framework(name)
            .unwrap_or_else(|| Err(format!("this podio has no framework skill {name}"))),
        Some(_) => Err(format!("{origin} is not the {name} skill")),
        None => load(Path::new(origin), name),
    }
}

/// Reads and checks a skill folder: `charter.md` and `skill.json` are required.
pub(crate) fn load(dir: &Path, name: &str) -> Result<Skill, String> {
    if !dir.join("skill.json").is_file() {
        return Err(format!(
            "no skill {name}: {} is missing",
            dir.join("skill.json").display()
        ));
    }
    let mut files = Vec::new();
    for f in FILES {
        let p = dir.join(f);
        match std::fs::read(&p) {
            Ok(b) => files.push((f, b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && f == "vars.schema.json" => {}
            Err(e) => return Err(format!("can't read {}: {e}", p.display())),
        }
    }
    parse(files, dir.display().to_string(), name)
}

fn parse(files: Vec<(&'static str, Vec<u8>)>, origin: String, name: &str) -> Result<Skill, String> {
    let dir = &origin;
    let raw = files
        .iter()
        .find(|(f, _)| *f == "skill.json")
        .map(|(_, b)| b.as_slice())
        .unwrap_or_default();
    let doc = match serde_json::from_slice::<Value>(raw) {
        Ok(Value::Object(m)) => m,
        Ok(_) => return Err(format!("{dir}: skill.json is a JSON object")),
        Err(e) => return Err(format!("{dir}/skill.json: {e}")),
    };
    let bad = |what: &str| format!("{dir}/skill.json: {what}");
    if doc.get("name").and_then(Value::as_str) != Some(name) {
        return Err(bad(&format!("name must be {name:?}")));
    }
    let version = doc
        .get("version")
        .and_then(Value::as_u64)
        .filter(|v| *v >= 1)
        .ok_or_else(|| bad("version must be a whole number of at least 1"))?;
    if !doc.get("summary").is_some_and(Value::is_string) {
        return Err(bad("summary must be a string"));
    }
    let commands_ok = doc
        .get("commands")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().all(Value::is_string));
    if !commands_ok {
        return Err(bad("commands must be a list of podio command paths"));
    }
    if !doc.get("config").is_none_or(Value::is_object) {
        return Err(bad("config must be an object of key to assumed default"));
    }
    if let Some((_, schema)) = files.iter().find(|(f, _)| *f == "vars.schema.json") {
        serde_json::from_slice::<Value>(schema)
            .map_err(|e| format!("{dir}/vars.schema.json: {e}"))?;
    }
    Ok(Skill {
        name: name.to_string(),
        version,
        doc,
        files,
        origin,
    })
}

/// sha256 over each part as `<label> NUL <byte length> NUL <bytes>`, in the order given.
fn digest(parts: &[(&str, &[u8])]) -> String {
    let mut h = Sha256::new();
    for (label, bytes) in parts {
        h.update(label.as_bytes());
        h.update([0]);
        h.update(bytes.len().to_string().as_bytes());
        h.update([0]);
        h.update(bytes);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

impl Skill {
    /// `framework` for a skill built into podio, `kit` for one read from a folder.
    pub(crate) fn source(&self) -> &'static str {
        if self.origin.starts_with(FRAMEWORK_PREFIX) {
            "framework"
        } else {
            "kit"
        }
    }

    pub(crate) fn file(&self, name: &str) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|(f, _)| *f == name)
            .map(|(_, b)| b.as_slice())
    }

    pub(crate) fn charter(&self) -> String {
        String::from_utf8_lossy(self.file("charter.md").unwrap_or_default()).into_owned()
    }

    pub(crate) fn summary(&self) -> &str {
        self.doc
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    pub(crate) fn commands(&self) -> Vec<String> {
        self.doc
            .get("commands")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    }

    /// The pin's hash: `charter.md`, `skill.json`, then `vars.schema.json` when present.
    pub(crate) fn files_hash(&self) -> String {
        let parts: Vec<(&str, &[u8])> =
            self.files.iter().map(|(f, b)| (*f, b.as_slice())).collect();
        digest(&parts)
    }

    /// A launched thread's `skill_hash`: the skill's files, then the scope's vars and the scope's
    /// `common.md` when there is one.
    pub(crate) fn launch_hash(&self, vars: &[u8], common: Option<&[u8]>) -> String {
        let mut parts: Vec<(&str, &[u8])> =
            self.files.iter().map(|(f, b)| (*f, b.as_slice())).collect();
        parts.push(("vars", vars));
        if let Some(c) = common {
            parts.push(("common.md", c));
        }
        digest(&parts)
    }

    /// The vars `vars.schema.json` lists under `required`.
    pub(crate) fn required_vars(&self) -> Vec<String> {
        self.file("vars.schema.json")
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
            .and_then(|s| s.get("required").cloned())
            .and_then(|r| r.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    }

    /// Whether moving from `old` to this needs the person: anything but `summary` (and the
    /// `version` that every change bumps) in `skill.json`, the charter or the vars schema.
    pub(crate) fn needs_person_over(&self, old: &Skill) -> bool {
        let strip = |s: &Skill| {
            let mut d = s.doc.clone();
            d.remove("summary");
            d.remove("version");
            d
        };
        self.file("charter.md") != old.file("charter.md")
            || self.file("vars.schema.json") != old.file("vars.schema.json")
            || strip(self) != strip(old)
    }
}

/// The scope's pin of `name`: `(version, hash)`.
pub(crate) fn pin_of(meta: &Map<String, Value>, name: &str) -> Option<(u64, String)> {
    let p = meta.get("skills")?.get(name)?.get("pin")?;
    Some((
        p.get("version")?.as_u64()?,
        p.get("hash")?.as_str()?.to_string(),
    ))
}

pub(crate) fn pin_value(s: &Skill) -> Value {
    json!({"version": s.version, "hash": s.files_hash()})
}

/// `<state root>/<scope>/skills/<name>/<files hash>`: the files a pin or a proposed pin names.
pub(crate) fn snapshot_dir(ctx: &Ctx, name: &str, hash: &str) -> Result<PathBuf, String> {
    let store = ctx.store_path()?;
    let scope_dir = store.parent().ok_or("the store has no folder")?;
    Ok(scope_dir.join("skills").join(name).join(hash))
}

/// Makes `dir` if it is missing, refusing one that is a link.
fn real_dir(dir: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
            Err(format!("{} is not a plain folder", dir.display()))
        }
        Ok(_) => Ok(()),
        Err(_) => std::fs::create_dir(dir).map_err(|e| format!("{}: {e}", dir.display())),
    }
}

/// Writes through a fresh temp file opened without following links, then renames it over `path`.
fn write_nofollow(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(bytes)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Copies the skill's files into its snapshot folder, unless they are there already. No link
/// along the way is followed, a file the skill lacks is removed, and the result is re-read.
pub(crate) fn snapshot(ctx: &Ctx, s: &Skill) -> Result<PathBuf, String> {
    let hash = s.files_hash();
    let dir = snapshot_dir(ctx, &s.name, &hash)?;
    if load(&dir, &s.name).is_ok_and(|old| old.files_hash() == hash) {
        return Ok(dir);
    }
    let skills = dir
        .parent()
        .and_then(Path::parent)
        .ok_or("no skills folder")?;
    for d in [skills, dir.parent().ok_or("no skill folder")?, &dir] {
        real_dir(d)?;
    }
    for f in FILES {
        let p = dir.join(f);
        match s.file(f) {
            Some(b) => write_nofollow(&p, b)?,
            None => match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{}: {e}", p.display()))
                }
                _ => {}
            },
        }
    }
    match load(&dir, &s.name) {
        Ok(got) if got.files_hash() == hash => Ok(dir),
        _ => Err(format!(
            "{} does not hold the files it was written with",
            dir.display()
        )),
    }
}

/// The pinned snapshot of `name`, refused unless its files still hash to the pin.
pub(crate) fn pinned_snapshot(scope_dir: &Path, name: &str, hash: &str) -> Result<Skill, String> {
    let dir = scope_dir.join("skills").join(name).join(hash);
    let s = load(&dir, name).map_err(|e| {
        format!("the pinned snapshot is unreadable ({e}); restore it from the skill's history")
    })?;
    if s.files_hash() != hash {
        return Err(format!(
            "the pinned snapshot in {} no longer hashes to the pin; restore it from the skill's history",
            dir.display()
        ));
    }
    Ok(s)
}

/// The most bytes a snapshot file may hold for a render to read it.
const SNAPSHOT_FILE_MAX: u64 = 256 * 1024;

/// The scope's snapshot of `name` at `version` that `fits`, so a thread keeps rendering the files
/// it launched with after the kit or the binary moves on. Each snapshot must be a plain folder of
/// plain files that hash to its name.
pub(crate) fn launched_snapshot(
    scope_dir: &Path,
    name: &str,
    version: u64,
    fits: impl Fn(&Skill) -> bool,
) -> Option<Skill> {
    let plain = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink());
    let root = scope_dir.join("skills").join(name);
    if ![scope_dir.join("skills"), root.clone()]
        .iter()
        .all(|p| plain(p))
    {
        return None;
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    let small_file_or_none = |p: &Path| match std::fs::symlink_metadata(p) {
        Ok(m) => m.is_file() && m.len() <= SNAPSHOT_FILE_MAX,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    };
    dirs.into_iter().find_map(|d| {
        let hash = d.file_name()?.to_str()?.to_string();
        let all_plain = std::fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir())
            && FILES.iter().all(|f| small_file_or_none(&d.join(f)));
        let s = all_plain.then(|| pinned_snapshot(scope_dir, name, &hash).ok())??;
        (s.version == version && fits(&s)).then_some(s)
    })
}

/// The entries of `commands` that name no command in the clap tree: each is the words of a
/// podio command path, such as `pr add`.
pub(crate) fn missing_commands(root: &clap::Command, commands: &[String]) -> Vec<String> {
    commands
        .iter()
        .filter(|c| {
            let mut cur = root;
            let words: Vec<&str> = c.split_whitespace().collect();
            words.is_empty()
                || !words.iter().all(|w| match cur.find_subcommand(w) {
                    Some(sub) => {
                        cur = sub;
                        true
                    }
                    None => false,
                })
        })
        .cloned()
        .collect()
}

/// The skill names: the framework's, and each folder under `<kit>/skills` with a `skill.json`.
/// A kit without a `skills` folder has none; one that can't be read is an error.
pub(crate) fn kit_names() -> Result<Vec<String>, String> {
    let dir = kit()?.join("skills");
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => Some(rd),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    };
    let mut names = Vec::new();
    for e in rd.into_iter().flatten() {
        let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
        if !e.path().join("skill.json").is_file() {
            continue;
        }
        if let Some(n) = e.file_name().to_str().filter(|n| valid_name(n)) {
            names.push(n.to_string());
        }
    }
    names.extend(FRAMEWORK.iter().map(|(n, _)| (*n).to_string()));
    names.sort();
    names.dedup();
    Ok(names)
}

/// The most cells the line diff's table may hold; past it the changed middle shows whole.
const DIFF_CELLS: usize = 1_000_000;

/// A line diff, `-` for a removed line, `+` for an added one and a space for one kept. Lines the
/// two share at the start and end are kept as they are; a changed middle too large to align
/// within [`DIFF_CELLS`] shows as all of its old lines removed and all its new ones added.
pub(crate) fn line_diff(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let mut out: String = a[..head].iter().map(|l| format!(" {l}\n")).collect();
    let (ma, mb) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    if (ma.len() + 1).saturating_mul(mb.len() + 1) > DIFF_CELLS {
        out.push_str(&format!(
            "@@ {} old and {} new lines differ, too many to align: all shown @@\n",
            ma.len(),
            mb.len()
        ));
        out.extend(ma.iter().map(|l| format!("-{l}\n")));
        out.extend(mb.iter().map(|l| format!("+{l}\n")));
    } else {
        out.push_str(&aligned(ma, mb));
    }
    out.extend(a[a.len() - tail..].iter().map(|l| format!(" {l}\n")));
    out
}

fn aligned(a: &[&str], b: &[&str]) -> String {
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, String::new());
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            out.push_str(&format!(" {}\n", a[i]));
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            out.push_str(&format!("+{}\n", b[j]));
            j += 1;
        } else {
            out.push_str(&format!("-{}\n", a[i]));
            i += 1;
        }
    }
    out
}

/// Each of [`FILES`] that differs between `old` (none for a scope with no pin) and `new`, with
/// its line diff.
fn diffs(old: Option<&Skill>, new: &Skill) -> Map<String, Value> {
    let mut m = Map::new();
    for f in FILES {
        let a = old.and_then(|o| o.file(f));
        let b = new.file(f);
        if a != b {
            let s = |x: Option<&[u8]>| String::from_utf8_lossy(x.unwrap_or_default()).into_owned();
            m.insert(f.into(), json!(line_diff(&s(a), &s(b))));
        }
    }
    m
}

/// The policy key a skill decision carries: `skills.<name>.pin` or `skills.<name>.launch`.
pub(crate) fn decision_key(name: &str, what: &str) -> String {
    format!("skills.{name}.{what}")
}

/// Applies one answered skill decision in the page's write: a pin decision moves the pin; a
/// launch decision only records that it was answered, and `podio launch --approved` acts on it.
/// A pin moves only on a passkey step-up answer, from the pin the decision was opened against,
/// and only to a higher version. `Err` says why an apply answer changed nothing.
pub(crate) fn apply_answered(
    st: &mut State,
    key: &str,
    d: &Value,
    scope_dir: &Path,
) -> Result<(), String> {
    let Some(name) = key
        .strip_prefix("skills.")
        .and_then(|k| k.strip_suffix(".pin"))
    else {
        return Ok(());
    };
    let on = d.get("policy").and_then(|p| p.get("on"));
    let answer = py_str(d.get("answer"));
    let Some(chosen) = on.and_then(|o| o.get(&answer)) else {
        return Ok(());
    };
    if answer != "apply" {
        return Ok(());
    }
    if text(d, "via") != Some("page")
        || text(d, "auth") != Some(STEP_UP)
        || !is_set(d.get("stepup_passkey"))
    {
        return Err(format!(
            "the {name} pin moves only on a passkey step-up answer on the page"
        ));
    }
    let opened_against = on
        .and_then(Value::as_object)
        .and_then(|o| o.iter().find(|(k, _)| k.as_str() != "apply"))
        .map_or(Value::Null, |(_, v)| v.clone());
    let current = pin_json(&st.meta, name);
    let newer = chosen
        .get("version")
        .and_then(Value::as_u64)
        .is_some_and(|v| pin_of(&st.meta, name).is_none_or(|(p, _)| v > p));
    if current != opened_against {
        return Err(format!(
            "the {name} pin moved after this decision was opened"
        ));
    }
    if !newer {
        return Err(format!("the {name} pin is already at or past that version"));
    }
    let snapshot = text(chosen, "hash")
        .ok_or("the decision names no snapshot to pin")
        .and_then(|h| pinned_snapshot(scope_dir, name, h).map_err(|_| ""));
    if snapshot.is_err() {
        return Err(format!(
            "the proposed {name} snapshot is missing or no longer hashes to it; run podio skill update {name} again"
        ));
    }
    let chosen = chosen.clone();
    crate::settings::put(&mut st.meta, key, chosen.clone());
    log_change(
        st,
        &format!(
            "{name} skill pinned at v{} (via page).",
            py_str(chosen.get("version"))
        ),
    );
    Ok(())
}

fn answerers_set(meta: &Map<String, Value>) -> bool {
    is_set(meta.get("answerers"))
}

/// An open decision under `key` whose `reply` would apply `value`.
fn open_decision_with(st: &State, key: &str, reply: &str, value: &Value) -> Option<Value> {
    st.list(Collection::Decisions)
        .iter()
        .find(|d| {
            let policy = d.get("policy");
            !crate::records::derive::settled(d)
                && policy.and_then(|p| p.get("key")).and_then(Value::as_str) == Some(key)
                && policy.and_then(|p| p.get("on")).and_then(|o| o.get(reply)) == Some(value)
        })
        .and_then(|d| d.get("id").cloned())
}

/// What a skill launch asks for, recorded on its decision so `--approved` checks the same launch.
#[derive(Debug, Clone)]
pub(crate) struct LaunchAsk {
    pub skill: Skill,
    pub skill_hash: String,
    pub vars: String,
    /// The [`Skill::origin`] the launch was asked from, which the page rechecks.
    pub kit: String,
    /// The vars file and the scope's `common.md` as read at ask time, see [`launch_texts`].
    pub vars_text: String,
    pub common_text: Option<String>,
    pub project: String,
    pub roster: Option<String>,
    /// The rest of the `t3 thread start` arguments: title, provider, model, options, worktree.
    pub start: Value,
}

impl LaunchAsk {
    fn record(&self) -> Value {
        json!({
            "skill": self.skill.name,
            "version": self.skill.version,
            "hash": self.skill.files_hash(),
            "skill_hash": self.skill_hash,
            "vars": self.vars,
            "kit": self.kit,
            "vars_text": self.vars_text,
            "common_text": self.common_text,
            "project": self.project,
            "roster": self.roster,
            "start": self.start,
        })
    }
}

/// Refuses when the scope pins `name` at files other than `hash`.
fn pin_allows(meta: &Map<String, Value>, name: &str, hash: &str) -> Res {
    match pin_of(meta, name) {
        Some((v, h)) if h != hash => die(format!(
            "this scope pins the {name} skill at v{v}, not the files this launch was approved with: open a new launch"
        )),
        _ => Ok(()),
    }
}

/// Opens (or finds) the decision a skill launch waits on. Refused with no `answerers`, since then
/// nobody can answer it.
pub(crate) fn ask_launch(st: &mut State, ask: &LaunchAsk) -> Res<Value> {
    let name = &ask.skill.name;
    if !answerers_set(&st.meta) {
        return die(format!(
            "launching a domain with the {name} skill waits for the person on the status page, and nobody may answer there: set answerers first (podio config answerers=<login>)"
        ));
    }
    let key = decision_key(name, "launch");
    let approve = ask.record();
    if let Some(id) = open_decision_with(st, &key, "approve", &approve) {
        return Ok(id);
    }
    let id = st.next_id();
    let roster = ask
        .roster
        .as_deref()
        .map_or(String::new(), |r| format!(" as {r}"));
    st.list_mut(Collection::Decisions).push(json!({
        "id": id,
        "title": format!("Launch a {name} domain{roster}"),
        "what": format!(
            "Start a domain thread with the {name} skill v{} ({}) and the vars {}{roster}. The skill: {}",
            ask.skill.version, ask.skill.files_hash().get(..12).unwrap_or(""), ask.vars, ask.skill.summary()
        ),
        "why": "A domain launched with a skill runs that skill's charter, so only you start one.",
        "recommendation": "Approve it if you asked for this domain",
        "replies": ["approve", "refuse"],
        "urgent": false,
        "since": now(),
        "page": true,
        "links": [],
        "policy": {"key": key, "on": {"approve": approve, "refuse": null}},
    }));
    log_change(
        st,
        &format!("Asked you to approve launching a {name} domain{roster}."),
    );
    Ok(json!(id))
}

/// Checks that decision `id` approved exactly this launch, on the page, and was not used yet;
/// with `consume`, marks it used and records the pin when the scope has none.
pub(crate) fn take_launch(st: &mut State, id: &str, ask: &LaunchAsk, consume: bool) -> Res {
    let name = &ask.skill.name;
    let Some(i) = st
        .list(Collection::Decisions)
        .iter()
        .position(|d| py_str(d.get("id")) == id)
    else {
        return die(format!("no decision {id}"));
    };
    let d = st.list(Collection::Decisions)[i].clone();
    let key = decision_key(name, "launch");
    if d.get("policy")
        .and_then(|p| p.get("key"))
        .and_then(Value::as_str)
        != Some(key.as_str())
    {
        return die(format!("decision {id} is not a {name} launch"));
    }
    let asked = d
        .get("policy")
        .and_then(|p| p.get("on"))
        .and_then(|o| o.get("approve"))
        .cloned()
        .unwrap_or(Value::Null);
    if asked != ask.record() {
        return die(format!(
            "decision {id} approved a different launch (skill, version, hash, vars, project, roster, title, model, options or worktree); open a new one without --approved"
        ));
    }
    let answered = text(&d, "answer") == Some("approve")
        && text(&d, "via") == Some("page")
        && is_set(d.get("applied_at"))
        && !is_set(d.get("superseded"))
        && text(&d, "auth") == Some(STEP_UP)
        && is_set(d.get("stepup_passkey"));
    if !answered {
        return die(format!(
            "decision {id} is not approved on the page yet; the person answers it there with a passkey step-up"
        ));
    }
    if is_set(d.get("launched_at")) {
        return die(format!(
            "decision {id} already launched a thread; a relaunch needs a new approval"
        ));
    }
    pin_allows(&st.meta, name, &ask.skill.files_hash())?;
    if !consume {
        return Ok(());
    }
    obj(&mut st.list_mut(Collection::Decisions)[i]).insert("launched_at".into(), json!(now()));
    if pin_of(&st.meta, name).is_none() {
        crate::settings::put(
            &mut st.meta,
            &decision_key(name, "pin"),
            pin_value(&ask.skill),
        );
        log_change(
            st,
            &format!(
                "{name} skill pinned at v{} by its first launch.",
                ask.skill.version
            ),
        );
    }
    Ok(())
}

/// Records the thread a used launch decision started, which the hook checks a skill mark against.
pub(crate) fn record_thread(st: &mut State, id: &str, thread: &str) -> Res {
    let Some(d) = st
        .list_mut(Collection::Decisions)
        .iter_mut()
        .find(|d| py_str(d.get("id")) == id)
    else {
        return die(format!("no decision {id}"));
    };
    obj(d).insert("launched_thread".into(), json!(thread));
    Ok(())
}

/// Records the skill a roster row runs, as a `thread.update`, only while the row still points at
/// `thread`.
pub(crate) fn set_row(st: &mut State, name: &str, thread: &str, skill: (&str, u64, &str)) -> Res {
    let (skill, version, hash) = skill;
    let Some(t) = st
        .list_mut(Collection::Threads)
        .iter_mut()
        .find(|t| text(t, "name") == Some(name))
    else {
        return die(format!("no thread {name}"));
    };
    if text(t, "thread_id") != Some(thread) {
        return die(format!(
            "{name} no longer points at thread {thread}; its skill was not recorded"
        ));
    }
    let o = obj(t);
    o.insert("skill".into(), json!(skill));
    o.insert("skill_version".into(), json!(version));
    o.insert("skill_hash".into(), json!(hash));
    Ok(())
}

/// `release@3`, then ` stale` when the row's version lags the scope's pin.
pub(crate) fn row_label(meta: &Map<String, Value>, t: &Value) -> Option<String> {
    let skill = text(t, "skill").filter(|s| !s.is_empty())?;
    let v = t.get("skill_version").and_then(Value::as_u64);
    let mut label = format!("{skill}@{}", v.map_or("?".into(), |v| v.to_string()));
    if pin_of(meta, skill).is_some_and(|(p, _)| v.is_none_or(|v| v < p)) {
        label.push_str(" stale");
    }
    Some(label)
}

#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// The kit's skills, each with its version and this scope's pin.
    List,
    /// One kit skill: its skill.json, its hash and this scope's pin.
    Show { name: String },
    /// Diff the kit's skill against the scope's pinned snapshot; --accept moves the pin.
    Update {
        name: String,
        /// Move the pin: at once for a change to summary alone, else through the person on the page.
        #[arg(long)]
        accept: bool,
    },
    /// Point a launched domain at the pinned version: rewrite its mark and its row (central only).
    Reload { domain: String },
    /// Bind a used launch approval to the thread it started, when the launch could not (central only).
    Bind { decision: String, thread: String },
}

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    crate::records::finish(ctx, |ctx| match cmd {
        Cmd::List => list(ctx),
        Cmd::Show { name } => show(&name, ctx),
        Cmd::Update { name, accept } => update(&name, accept, ctx),
        Cmd::Reload { domain } => reload(&domain, ctx),
        Cmd::Bind { decision, thread } => bind(&decision, &thread, ctx),
    })
}

fn meta_if_any(ctx: &Ctx) -> Map<String, Value> {
    crate::settings::scope_meta(ctx).unwrap_or_default()
}

fn pin_json(meta: &Map<String, Value>, name: &str) -> Value {
    pin_of(meta, name).map_or(Value::Null, |(v, h)| json!({"version": v, "hash": h}))
}

fn list(ctx: &Ctx) -> Res {
    let meta = meta_if_any(ctx);
    let rows: Vec<Value> = kit_names()
        .or_else(die)?
        .iter()
        .map(|n| match from_kit(n) {
            Ok(s) => json!({"name": n, "version": s.version, "hash": s.files_hash(), "source": s.source(), "summary": s.summary(), "pin": pin_json(&meta, n)}),
            Err(e) => json!({"name": n, "error": e}),
        })
        .collect();
    out(&Value::Array(rows));
    Ok(())
}

fn show(name: &str, ctx: &Ctx) -> Res {
    let s = from_kit(name).or_else(die)?;
    let meta = meta_if_any(ctx);
    out(
        &json!({"name": name, "version": s.version, "hash": s.files_hash(), "source": s.source(), "skill": s.doc,
                "files": s.files.iter().map(|(f, _)| *f).collect::<Vec<_>>(), "pin": pin_json(&meta, name)}),
    );
    Ok(())
}

fn central(ctx: &Ctx, what: &str) -> Res {
    match crate::records::actor(ctx)? {
        podio_state::Actor::Central => Ok(()),
        a => die(format!("{a} may not {what}: it is central's")),
    }
}

fn update(name: &str, accept: bool, ctx: &Ctx) -> Res {
    central(ctx, "move a skill pin")?;
    ctx.scope().or_else(die)?;
    let new = from_kit(name).or_else(die)?;
    let meta = crate::settings::scope_meta(ctx).or_else(die)?;
    let pin = pin_of(&meta, name);
    let scope_dir = scope_dir(ctx).or_else(die)?;
    let old = match &pin {
        Some((_, h)) => Some(pinned_snapshot(&scope_dir, name, h).or_else(die)?),
        None => None,
    };
    let kit = json!({"version": new.version, "hash": new.files_hash()});
    let mut res = Map::new();
    res.insert("skill".into(), json!(name));
    res.insert("pin".into(), pin_json(&meta, name));
    res.insert("kit".into(), kit);
    if pin.as_ref().is_some_and(|(_, h)| *h == new.files_hash()) {
        res.insert("current".into(), json!(true));
        out(&Value::Object(res));
        return Ok(());
    }
    if let Some((v, _)) = &pin {
        if new.version <= *v {
            return die(format!(
                "the {name} skill changed without a version bump (still v{}, pinned v{v}): bump version in skill.json",
                new.version
            ));
        }
    }
    let person = old.as_ref().is_none_or(|o| new.needs_person_over(o));
    res.insert("diff".into(), Value::Object(diffs(old.as_ref(), &new)));
    res.insert("needs_person".into(), json!(person));
    if !accept {
        res.insert(
            "next".into(),
            json!(format!("podio skill update {name} --accept takes it")),
        );
        out(&Value::Object(res));
        return Ok(());
    }
    snapshot(ctx, &new).or_else(die)?;
    let applied = pin_value(&new);
    let read_pin = pin_json(&meta, name);
    let r = crate::records::write(ctx, |st, _| {
        if pin_json(&st.meta, name) != read_pin {
            return die(format!(
                "the {name} pin moved while this ran; run podio skill update {name} again"
            ));
        }
        if !person {
            crate::settings::put(&mut st.meta, &decision_key(name, "pin"), applied.clone());
            log_change(
                st,
                &format!("{name} skill pinned at v{} (summary only).", new.version),
            );
            return Ok(json!({"pinned": applied}));
        }
        if !answerers_set(&st.meta) {
            return die(format!(
                "{name} v{} changes the charter, the vars schema or what skill.json grants, which the person confirms on the status page, and nobody may answer there: the pin stays where it is; set answerers first (podio config answerers=<login>)",
                new.version
            ));
        }
        let key = decision_key(name, "pin");
        if let Some(id) = open_decision_with(st, &key, "apply", &applied) {
            return Ok(json!({"awaiting_page": {"decision": id}}));
        }
        let keep = match &pin {
            Some((v, _)) => format!("keep v{v}"),
            None => "keep none".to_string(),
        };
        let old_value = pin_json(&st.meta, name);
        let id = st.next_id();
        let from = pin
            .as_ref()
            .map_or("no pin".to_string(), |(v, _)| format!("v{v}"));
        let mut on = Map::new();
        on.insert("apply".into(), applied.clone());
        on.insert(keep.clone(), old_value);
        st.list_mut(Collection::Decisions).push(json!({
            "id": id,
            "title": format!("Take the {name} skill v{}", new.version),
            "what": format!("Move this scope's {name} pin from {from} to v{}. The page shows the diff between the two snapshots.", new.version),
            "why": "A charter that changes changes what a running domain may do, so a pin moves only once you confirm it on this page.",
            "recommendation": "Apply it if you read the diff and want it",
            "replies": ["apply", keep],
            "urgent": false,
            "since": now(),
            "page": true,
            "links": [],
            "policy": {"key": key, "on": on},
        }));
        log_change(
            st,
            &format!("Asked you to confirm the {name} skill v{}.", new.version),
        );
        Ok(json!({"awaiting_page": {"decision": id}}))
    })?;
    if let Value::Object(o) = r {
        res.extend(o);
    }
    if res.contains_key("awaiting_page") {
        res.insert("next".into(), json!("The pin moves when the person taps apply on the status page; run `podio build` and give them the link."));
    }
    out(&Value::Object(res));
    Ok(())
}

/// The ids a marks file may be stored under for a thread id; none for an id `podio launch`
/// would not mark.
fn mark_files(id: &str) -> Vec<PathBuf> {
    if !crate::machine::launch::markable(id) || id.contains("..") {
        return Vec::new();
    }
    let Ok(dir) = crate::paths::state_root().map(|r| r.join("marks")) else {
        return Vec::new();
    };
    let bare = id.strip_prefix("mcp:").unwrap_or(id);
    let mut ids = vec![id.to_string(), bare.to_string(), format!("mcp:{bare}")];
    ids.dedup();
    ids.iter()
        .map(|i| dir.join(format!("{}.json", i.replace(':', "_"))))
        .collect()
}

fn read_mark(thread: &str) -> Option<(PathBuf, Value)> {
    mark_files(thread).into_iter().find_map(|f| {
        let m: Value = serde_json::from_str(&std::fs::read_to_string(&f).ok()?).ok()?;
        m.is_object().then_some((f, m))
    })
}

/// This thread's marks file, as `podio launch` or `podio skill reload` last wrote it.
/// None when its vars lie outside `<config root>/launch/` (its own scope's folder when it names
/// one), since a marks file written there by hand must not point the thread at other vars.
pub(crate) fn thread_marks(thread: &str) -> Option<Value> {
    let (_, m) = read_mark(thread)?;
    let vars = text(&m, "vars")?;
    vars_in_launch_folder(Path::new(vars), text(&m, "scope")).then_some(m)
}

/// Whether `vars` is a file whose real path lies under the scope's launch folder, or under
/// `<config root>/launch/` for no scope.
pub(crate) fn vars_in_launch_folder(vars: &Path, scope: Option<&str>) -> bool {
    let folder = match scope {
        Some(s) => launch_folder(s),
        None => crate::paths::config_root()
            .ok_or_else(String::new)
            .and_then(|c| c.join("launch").canonicalize().map_err(|e| e.to_string())),
    };
    let real = vars.canonicalize();
    match (folder, real) {
        (Ok(f), Ok(r)) => r.starts_with(f) && r.is_file(),
        _ => false,
    }
}

fn bare(id: &str) -> &str {
    id.strip_prefix("mcp:").unwrap_or(id)
}

/// The version and hash a skill mark may render with. The thread's marks file must name the same
/// vars and skill, and the launch decision it records must have started this very thread, so a
/// mark that arrives in a message from elsewhere attaches nothing.
pub(crate) fn verified(
    thread: &str,
    vars: &str,
    name: &str,
) -> Result<(u64, String, PathBuf), String> {
    let refused = |why: &str| {
        Err(format!(
            "can't verify this thread's {name} skill launch: {why}"
        ))
    };
    if thread.is_empty() {
        return refused("no T3CODE_THREAD_ID");
    }
    let Some((_, m)) = read_mark(thread) else {
        return refused("no launch mark for this thread on this machine");
    };
    if text(&m, "vars") != Some(vars) || text(&m, "skill") != Some(name) {
        return refused("its launch mark names other vars or another skill");
    }
    let (Some(version), Some(hash), Some(scope), Some(decision)) = (
        m.get("skill_version").and_then(Value::as_u64),
        text(&m, "skill_hash"),
        text(&m, "scope"),
        m.get("decision"),
    ) else {
        return refused("its launch mark has no version, hash, scope or decision");
    };
    let scope_dir = crate::paths::state_root()?.join(scope);
    let path = scope_dir.join(crate::paths::state_file()?);
    let st = podio_state::Store::open_read_only(&path, scope)
        .and_then(|s| s.read())
        .map_err(|e| format!("can't verify this thread's {name} skill launch: {e}"))?;
    let id = py_str(Some(decision));
    let Some(d) = st
        .list(Collection::Decisions)
        .iter()
        .find(|d| py_str(d.get("id")) == id)
    else {
        return refused(&format!("decision {id} is gone"));
    };
    let launch = d
        .get("policy")
        .and_then(|p| p.get("on"))
        .and_then(|o| o.get("approve"));
    let ok = d
        .get("policy")
        .and_then(|p| p.get("key"))
        .and_then(Value::as_str)
        == Some(decision_key(name, "launch").as_str())
        && text(d, "launched_thread").is_some_and(|t| bare(t) == bare(thread))
        && launch.and_then(|l| l.get("vars")).and_then(Value::as_str) == Some(vars);
    if !ok {
        return refused(&format!(
            "decision {id} did not launch this thread with these vars"
        ));
    }
    let approved = launch
        .and_then(|l| l.get("version"))
        .and_then(Value::as_u64)
        == Some(version)
        && launch.and_then(|l| text(l, "skill_hash")) == Some(hash);
    let reloaded = st.list(Collection::Threads).iter().any(|t| {
        text(t, "thread_id").is_some_and(|i| bare(i) == bare(thread))
            && text(t, "skill") == Some(name)
            && t.get("skill_version").and_then(Value::as_u64) == Some(version)
            && text(t, "skill_hash") == Some(hash)
    });
    if !approved && !reloaded {
        return refused(&format!(
            "its launch mark's v{version} is neither what decision {id} approved nor what reload recorded for this thread"
        ));
    }
    Ok((version, hash.to_string(), scope_dir))
}

/// `<state root>/<scope>`, where the scope's store and its skill snapshots live.
pub(crate) fn scope_dir(ctx: &Ctx) -> Result<PathBuf, String> {
    let store = ctx.store_path()?;
    store
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "the store has no folder".to_string())
}

/// `<config root>/launch/<scope>`, the only folder a skill launch reads its vars and
/// `common.md` from, as its real path.
fn launch_folder(scope: &str) -> Result<PathBuf, String> {
    let folder = crate::paths::config_root()
        .ok_or("no config root")?
        .join("launch")
        .join(scope);
    folder
        .canonicalize()
        .map_err(|e| format!("{}: {e}", folder.display()))
}

/// Reads one launch file through a single handle: opened without following a link, a regular
/// file with no other hard link, whose real path lies under `folder`, at most
/// [`LAUNCH_FILE_MAX`] bytes of UTF-8.
fn launch_file(path: &Path, folder: &Path, what: &str) -> Result<String, String> {
    use std::io::Read as _;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let shown = path.display();
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("{shown}: {e} (a skill launch's {what} can't be a link)"))?;
    let meta = f.metadata().map_err(|e| format!("{shown}: {e}"))?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(format!(
            "{shown}: a skill launch's {what} must be a plain file with no other link"
        ));
    }
    let real = path.canonicalize().map_err(|e| format!("{shown}: {e}"))?;
    let same = std::fs::symlink_metadata(&real)
        .is_ok_and(|m| m.dev() == meta.dev() && m.ino() == meta.ino());
    if !real.starts_with(folder) || !same {
        return Err(format!(
            "a skill launch reads its {what} only from under {}, not {shown}",
            folder.display()
        ));
    }
    let name = real
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if let Some(w) = SECRET_WORDS.iter().find(|w| name.contains(*w)) {
        return Err(format!(
            "{} looks like a secret store ({w}), which a launch card would show: use another file",
            real.display()
        ));
    }
    let mut b = Vec::new();
    f.take(LAUNCH_FILE_MAX as u64 + 1)
        .read_to_end(&mut b)
        .map_err(|e| format!("{shown}: {e}"))?;
    if b.len() > LAUNCH_FILE_MAX {
        return Err(format!(
            "{shown} is over {LAUNCH_FILE_MAX} bytes, the most a skill launch's {what} may hold"
        ));
    }
    String::from_utf8(b).map_err(|_| format!("{shown} is not UTF-8"))
}

/// Words in a file name that mark a secret store, which a launch must never put on the page.
const SECRET_WORDS: [&str; 9] = [
    "passkey",
    "secret",
    "token",
    "credential",
    "password",
    "session",
    "private",
    "auth",
    ".env",
];

/// A skill launch's vars file, a JSON object, and the scope's `common.md` beside it, each read
/// as [`launch_file`] reads it from `<config root>/launch/<scope>/`.
pub(crate) fn launch_texts(vars: &Path, scope: &str) -> Result<(String, Option<String>), String> {
    let folder = launch_folder(scope)?;
    let v = launch_file(vars, &folder, "vars file")?;
    if !serde_json::from_str::<Value>(&v).is_ok_and(|j| j.is_object()) {
        return Err(format!("{} is not a JSON object", vars.display()));
    }
    let common = vars.parent().map(|p| p.join("common.md"));
    let c = match common.filter(|c| std::fs::symlink_metadata(c).is_ok()) {
        Some(c) => Some(launch_file(&c, &folder, "common.md")?),
        None => None,
    };
    Ok((v, c))
}

/// Refuses a launch decision whose kit files, vars or `common.md` no longer match what it stores,
/// so the person never approves files other than those the card shows.
pub(crate) fn launch_still_matches(d: &Value, scope: &str) -> Result<(), String> {
    let Some(a) = d
        .get("policy")
        .and_then(|p| p.get("on"))
        .and_then(|o| o.get("approve"))
    else {
        return Err("the decision names no launch".into());
    };
    let name = text(a, "skill").unwrap_or("");
    let vars = text(a, "vars").unwrap_or("");
    let kit = text(a, "kit").ok_or("the decision names no kit folder")?;
    let skill = from_origin(kit, name)?;
    let (v, c) = launch_texts(Path::new(vars), scope)?;
    let same = Some(skill.files_hash().as_str()) == text(a, "hash")
        && Some(
            skill
                .launch_hash(v.as_bytes(), c.as_deref().map(str::as_bytes))
                .as_str(),
        ) == text(a, "skill_hash")
        && Some(v.as_str()) == text(a, "vars_text")
        && c.as_deref() == text(a, "common_text");
    if same {
        Ok(())
    } else {
        Err(format!("the {name} skill, its vars or the scope's common.md changed since this launch was asked: central opens a new one"))
    }
}

/// What a skill decision's card shows, read from its `policy` and, for a pin, the snapshots it
/// names; never from its editable text: the launch it approves, or the diff between two pins.
pub(crate) fn card_facts(d: &Value, scope_dir: Option<&Path>) -> Option<Value> {
    let key = d.get("policy")?.get("key")?.as_str()?;
    let rest = key.strip_prefix("skills.")?;
    let on = d.get("policy")?.get("on")?;
    if let Some(name) = rest.strip_suffix(".launch") {
        let a = on.get("approve")?;
        let vars = text(a, "vars").unwrap_or("");
        let scope = scope_dir
            .and_then(Path::file_name)
            .map(|s| s.to_string_lossy().into_owned());
        let unchanged = scope.is_some_and(|s| launch_still_matches(d, &s).is_ok());
        return Some(json!({
            "kind": "launch", "skill": name, "version": a.get("version"), "hash": a.get("hash"),
            "skill_hash": a.get("skill_hash"), "project": a.get("project"), "roster": a.get("roster"),
            "start": a.get("start"), "vars": vars, "vars_text": a.get("vars_text"),
            "common_text": a.get("common_text"), "unchanged": unchanged,
        }));
    }
    let name = rest.strip_suffix(".pin")?;
    let new = on.get("apply")?;
    let old = on
        .as_object()?
        .iter()
        .find(|(k, _)| k.as_str() != "apply")
        .map_or(Value::Null, |(_, v)| v.clone());
    let snap = |p: &Value| -> Result<Option<Skill>, String> {
        match (text(p, "hash"), scope_dir) {
            (None, _) => Ok(None),
            (Some(h), Some(dir)) => pinned_snapshot(dir, name, h).map(Some),
            (Some(_), None) => Err("no scope folder".into()),
        }
    };
    let diff = match (snap(&old), snap(new)) {
        (Ok(o), Ok(Some(n))) => Value::Object(diffs(o.as_ref(), &n)),
        (Err(e), _) | (_, Err(e)) => json!({"error": e}),
        (Ok(_), Ok(None)) => json!({"error": "the decision names no new pin"}),
    };
    Some(json!({
        "kind": "pin", "skill": name, "from": old.get("version"), "to": new.get("version"),
        "diff": diff,
    }))
}

/// Records the thread a launch started when `podio launch` reported `skill_unbound`: only for a
/// used launch decision that is not bound yet, and only a thread whose marks file names it.
fn bind(id: &str, thread: &str, ctx: &Ctx) -> Res {
    central(ctx, "bind a skill launch")?;
    let Some((_, m)) = read_mark(thread) else {
        return die(format!(
            "no launch mark for thread {thread} on this machine"
        ));
    };
    if m.get("decision").map(|d| py_str(Some(d))).as_deref() != Some(id)
        || text(&m, "scope") != Some(ctx.scope().or_else(die)?)
    {
        return die(format!(
            "thread {thread}'s launch mark names another decision or scope"
        ));
    }
    crate::records::write(ctx, |st, _| {
        let Some(d) = st
            .list(Collection::Decisions)
            .iter()
            .find(|d| py_str(d.get("id")) == id)
        else {
            return die(format!("no decision {id}"));
        };
        let key = py_str(d.get("policy").and_then(|p| p.get("key")));
        if !(key.starts_with("skills.") && key.ends_with(".launch")) {
            return die(format!("decision {id} is not a skill launch"));
        }
        let skill = d
            .get("policy")
            .and_then(|p| p.get("on"))
            .and_then(|o| o.get("approve"))
            .and_then(|a| text(a, "skill"));
        if skill != text(&m, "skill") {
            return die(format!("thread {thread}'s launch mark names another skill"));
        }
        if !is_set(d.get("launched_at")) {
            return die(format!("decision {id} has not launched a thread"));
        }
        if is_set(d.get("launched_thread")) {
            return die(format!("decision {id} is already bound to a thread"));
        }
        record_thread(st, id, thread)?;
        log_change(
            st,
            &format!("Bound decision {id}'s skill launch to thread {thread}."),
        );
        Ok(())
    })?;
    out(&json!({"decision": id, "thread": thread}));
    Ok(())
}

fn reload(domain: &str, ctx: &Ctx) -> Res {
    central(ctx, "reload a skill")?;
    let store = ctx.open_read_only().or_else(die)?;
    let st = store.read()?;
    drop(store);
    let Some(row) = st
        .list(Collection::Threads)
        .iter()
        .find(|t| text(t, "name") == Some(domain))
        .cloned()
    else {
        return die(format!("no thread {domain}"));
    };
    let Some(id) = text(&row, "thread_id").map(str::to_string) else {
        return die(format!(
            "{domain} has no thread_id: podio thread set {domain} thread_id=<thread>"
        ));
    };
    let Some((file, mut mark)) = read_mark(&id) else {
        return die(format!(
            "no launch mark for {domain}'s thread {id} on this machine"
        ));
    };
    let Some(name) = text(&row, "skill")
        .or_else(|| text(&mark, "skill"))
        .map(str::to_string)
    else {
        return die(format!("{domain} runs no skill"));
    };
    let skill = from_kit(&name).or_else(die)?;
    match pin_of(&st.meta, &name) {
        Some((_, h)) if h == skill.files_hash() => {}
        Some((v, _)) => {
            return die(format!(
                "the {name} skill (v{}) is not the scope's pin (v{v}): run podio skill update {name} first",
                skill.version
            ))
        }
        None => return die(format!("the scope has no {name} pin: run podio skill update {name}")),
    }
    let vars = text(&mark, "vars").unwrap_or("").to_string();
    let (v, c) = launch_texts(Path::new(&vars), ctx.scope().or_else(die)?).or_else(die)?;
    let given: Map<String, Value> = serde_json::from_str(&v).unwrap_or_default();
    let missing: Vec<String> = skill
        .required_vars()
        .into_iter()
        .filter(|k| !given.contains_key(k))
        .collect();
    if !missing.is_empty() {
        return die(format!(
            "{vars} lacks the vars the {name} skill requires: {}",
            missing.join(", ")
        ));
    }
    let hash = skill.launch_hash(v.as_bytes(), c.as_deref().map(str::as_bytes));
    let before = (
        row.get("skill").cloned(),
        row.get("skill_version").cloned(),
        row.get("skill_hash").cloned(),
    );
    crate::records::write(ctx, |st, _| {
        set_row(st, domain, &id, (&name, skill.version, &hash))?;
        log_change(
            st,
            &format!("{domain} reloaded to the {name} skill v{}.", skill.version),
        );
        Ok(())
    })?;
    let m = obj(&mut mark);
    m.insert("skill".into(), json!(name));
    m.insert("skill_version".into(), json!(skill.version));
    m.insert("skill_hash".into(), json!(hash));
    m.insert("reloaded".into(), json!(now()));
    if let Err(e) = crate::machine::status::atomic_write(&file, &mark) {
        // The row moved first; put it back so it never claims a version the mark doesn't carry,
        // unless another write has changed it since.
        let _ = crate::records::write(ctx, |st, _| {
            if let Some(t) = st.list_mut(Collection::Threads).iter_mut().find(|t| {
                text(t, "name") == Some(domain)
                    && text(t, "thread_id") == Some(id.as_str())
                    && t.get("skill_version").and_then(Value::as_u64) == Some(skill.version)
                    && text(t, "skill_hash") == Some(hash.as_str())
            }) {
                let o = obj(t);
                for (k, v) in [
                    ("skill", &before.0),
                    ("skill_version", &before.1),
                    ("skill_hash", &before.2),
                ] {
                    match v {
                        Some(v) => o.insert(k.into(), v.clone()),
                        None => o.shift_remove(k),
                    };
                }
            }
            Ok(())
        });
        return die(format!(
            "can't rewrite the launch mark: {e}; the row is as it was"
        ));
    }
    out(
        &json!({"thread": domain, "skill": name, "skill_version": skill.version, "skill_hash": hash,
                "next": "It takes effect at the domain's next render (compaction, resume or clear), never mid-turn."}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/skills")
    }

    fn recorded() -> Map<String, Value> {
        let t = std::fs::read_to_string(fixtures().join("hashes.json")).expect("hashes.json");
        serde_json::from_str(&t).expect("hashes.json is an object")
    }

    /// Each skill's files hash must be the one recorded for its version: a change to any file
    /// without a version bump fails here.
    fn version_problems(root: &Path, recorded: &Map<String, Value>) -> Vec<String> {
        let mut problems = Vec::new();
        let mut names: Vec<String> = std::fs::read_dir(root)
            .expect("a skills folder")
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        for n in names {
            let s = match load(&root.join(&n), &n) {
                Ok(s) => s,
                Err(e) => {
                    problems.push(e);
                    continue;
                }
            };
            let want = recorded
                .get(&n)
                .and_then(|v| v.get(s.version.to_string()))
                .and_then(Value::as_str);
            match want {
                None => problems.push(format!(
                    "{n} v{}: no recorded hash; record {}",
                    s.version,
                    s.files_hash()
                )),
                Some(h) if h != s.files_hash() => problems.push(format!(
                    "{n} v{}: files changed without a version bump (recorded {h}, now {})",
                    s.version,
                    s.files_hash()
                )),
                Some(_) => {}
            }
        }
        problems
    }

    #[test]
    fn every_fixture_skill_matches_the_hash_recorded_for_its_version() {
        assert_eq!(
            version_problems(&fixtures(), &recorded()),
            Vec::<String>::new()
        );
    }

    fn framework_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kit/skills")
    }

    #[test]
    fn every_framework_skill_matches_the_hash_recorded_for_its_version() {
        let t = std::fs::read_to_string(framework_root().join("hashes.json")).expect("hashes.json");
        let recorded: Map<String, Value> = serde_json::from_str(&t).expect("an object");
        assert_eq!(
            version_problems(&framework_root(), &recorded),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_built_in_framework_skills_are_the_repo_folders() {
        assert!(FRAMEWORK.iter().any(|(n, _)| *n == "release"));
        for (n, _) in FRAMEWORK {
            let built = framework(n).expect("listed").expect("loads");
            let repo = load(&framework_root().join(n), n).expect("loads");
            assert_eq!(built.files_hash(), repo.files_hash(), "{n}: rebuild podio");
            assert_eq!(built.source(), "framework");
            assert_eq!(built.origin, format!("framework:{n}"));
            assert_eq!(
                from_origin(&built.origin, n).expect("loads").files_hash(),
                built.files_hash()
            );
        }
        assert!(from_origin("framework:release", "other").is_err());
    }

    #[test]
    fn every_framework_skill_names_only_podio_commands() {
        use clap::CommandFactory;
        let root = crate::Cli::command();
        for (n, _) in FRAMEWORK {
            let s = framework(n).expect("listed").expect("loads");
            assert_eq!(
                missing_commands(&root, &s.commands()),
                Vec::<String>::new(),
                "{n}"
            );
        }
    }

    #[test]
    fn a_changed_file_without_a_version_bump_is_caught() {
        let tmp = std::env::temp_dir().join(format!("podio-skill-bump-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let dir = tmp.join("sample");
        std::fs::create_dir_all(&dir).expect("mkdir");
        for f in FILES {
            std::fs::copy(fixtures().join("sample").join(f), dir.join(f)).expect("copy");
        }
        assert!(version_problems(&tmp, &recorded()).is_empty());
        std::fs::write(dir.join("charter.md"), "A different charter.\n").expect("write");
        let p = version_problems(&tmp, &recorded());
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains("without a version bump"), "{p:?}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fixture_commands_exist_in_the_clap_tree_and_a_bogus_one_is_named() {
        use clap::CommandFactory;
        let root = crate::Cli::command();
        let s = load(&fixtures().join("sample"), "sample").expect("loads");
        assert!(!s.commands().is_empty());
        assert_eq!(missing_commands(&root, &s.commands()), Vec::<String>::new());
        let bad = vec!["pr add".to_string(), "merge now".to_string(), String::new()];
        assert_eq!(
            missing_commands(&root, &bad),
            vec!["merge now".to_string(), String::new()]
        );
    }

    #[test]
    fn the_hash_frames_each_part_so_moving_bytes_between_parts_changes_it() {
        assert_ne!(
            digest(&[("a", b"xy"), ("b", b"")]),
            digest(&[("a", b"x"), ("b", b"y")])
        );
        let s = load(&fixtures().join("sample"), "sample").expect("loads");
        assert_ne!(s.launch_hash(b"{}", None), s.launch_hash(b"{}", Some(b"")));
        assert_ne!(s.launch_hash(b"{}", None), s.files_hash());
    }

    #[test]
    fn only_a_summary_change_is_centrals_alone() {
        let s = load(&fixtures().join("sample"), "sample").expect("loads");
        let mut t = s.clone();
        t.doc.insert("summary".into(), json!("other words"));
        t.doc.insert("version".into(), json!(9));
        assert!(!t.needs_person_over(&s));
        t.doc.insert("commands".into(), json!(["send"]));
        assert!(t.needs_person_over(&s));
        let mut c = s.clone();
        c.files[0].1 = b"changed".to_vec();
        assert!(c.needs_person_over(&s));
    }

    /// A scope folder holding a snapshot of the sample skill, and that snapshot's hash.
    fn sample_snapshot(tag: &str) -> (PathBuf, String) {
        let s = load(&fixtures().join("sample"), "sample").expect("loads");
        let dir = std::env::temp_dir().join(format!("podio-skill-{tag}-{}", std::process::id()));
        let snap = dir.join("skills/sample").join(s.files_hash());
        std::fs::create_dir_all(&snap).expect("mkdir");
        for (f, b) in &s.files {
            std::fs::write(snap.join(f), b).expect("write");
        }
        (dir, s.files_hash())
    }

    #[test]
    fn a_pin_moves_only_from_the_pin_its_decision_was_opened_against() {
        let (dir, hash) = sample_snapshot("from");
        let apply = |st: &mut State, k: &str, d: &Value| apply_answered(st, k, d, &dir);
        let mut st = State::default();
        let pin = |v: u64| json!({"version": v, "hash": hash});
        let d = |answer: &str, to: Value, from: Value| json!({"answer": answer, "via": "page", "auth": STEP_UP, "stepup_passkey": "c", "policy": {"on": {"apply": to, "keep": from}}});
        let key = "skills.sample.pin";
        apply(&mut st, key, &d("apply", pin(3), Value::Null)).expect("applies");
        assert_eq!(pin_of(&st.meta, "sample").map(|p| p.0), Some(3));
        let e = apply(&mut st, key, &d("apply", pin(2), Value::Null)).expect_err("moved");
        assert!(e.contains("moved after"), "{e}");
        let e = apply(&mut st, key, &d("apply", pin(4), pin(1))).expect_err("moved");
        assert!(e.contains("moved after"), "{e}");
        let e = apply(&mut st, key, &d("apply", pin(2), pin(3))).expect_err("older");
        assert!(e.contains("already at or past"), "{e}");
        apply(&mut st, key, &d("keep", pin(5), pin(3))).expect("keep is no change");
        apply(&mut st, "skills.sample.launch", &d("apply", pin(9), pin(3)))
            .expect("a launch moves no pin");
        assert_eq!(pin_of(&st.meta, "sample").map(|p| p.0), Some(3));
        let gone = json!({"version": 4, "hash": "a".repeat(64)});
        let e = apply(&mut st, key, &d("apply", gone, pin(3))).expect_err("no snapshot");
        assert!(e.contains("missing or no longer hashes"), "{e}");
        apply(&mut st, key, &d("apply", pin(4), pin(3))).expect("applies");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(pin_of(&st.meta, "sample").map(|p| p.0), Some(4));
    }

    #[test]
    fn a_pin_moves_only_on_a_passkey_step_up_answer() {
        let (dir, hash) = sample_snapshot("stepup");
        let apply = |st: &mut State, k: &str, d: &Value| apply_answered(st, k, d, &dir);
        let mut st = State::default();
        let pin = json!({"version": 2, "hash": hash});
        let mut d = json!({"answer": "apply", "via": "page", "auth": "passkey",
            "policy": {"on": {"apply": pin, "keep none": null}}});
        let e = apply(&mut st, "skills.sample.pin", &d).expect_err("no step-up");
        assert!(e.contains("passkey step-up"), "{e}");
        assert!(pin_of(&st.meta, "sample").is_none());
        d["auth"] = json!(STEP_UP);
        d["stepup_passkey"] = json!("c");
        apply(&mut st, "skills.sample.pin", &d).expect("applies");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(pin_of(&st.meta, "sample").map(|p| p.0), Some(2));
    }

    #[test]
    fn a_launch_file_is_a_plain_file_under_the_folder_read_within_the_limit() {
        let root = std::env::temp_dir().join(format!("podio-launch-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("launch/t");
        std::fs::create_dir_all(&folder).expect("mkdir");
        let folder = folder.canonicalize().expect("real");
        std::fs::write(folder.join("v.json"), "{}").expect("write");
        std::os::unix::fs::symlink(&folder, root.join("via")).expect("link");
        assert_eq!(
            launch_file(&root.join("via/v.json"), &folder, "vars file").as_deref(),
            Ok("{}"),
            "a linked parent whose real path is under the folder"
        );
        let fifo = folder.join("f.json");
        let c = std::ffi::CString::new(fifo.display().to_string()).expect("path");
        // SAFETY: `c` is a valid NUL-terminated path that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let e = launch_file(&fifo, &folder, "vars file").expect_err("a fifo");
        assert!(e.contains("plain file"), "{e}");
        std::fs::write(folder.join("big.json"), "x".repeat(LAUNCH_FILE_MAX + 1)).expect("write");
        let e = launch_file(&folder.join("big.json"), &folder, "vars file").expect_err("big");
        assert!(e.contains("over 32768 bytes"), "{e}");
        std::fs::write(root.join("out.json"), "{}").expect("write");
        let e = launch_file(&root.join("out.json"), &folder, "vars file").expect_err("outside");
        let _ = std::fs::remove_dir_all(&root);
        assert!(e.contains("only from under"), "{e}");
    }

    #[test]
    fn a_large_diff_keeps_the_shared_ends_and_shows_the_middle_whole() {
        let old: String = (0..3000).map(|i| format!("a{i}\n")).collect();
        let new: String = (0..3000).map(|i| format!("b{i}\n")).collect();
        let d = line_diff(&format!("top\n{old}end\n"), &format!("top\n{new}end\n"));
        assert!(
            d.starts_with(" top\n@@ 3000 old and 3000 new lines differ"),
            "{}",
            &d[..80]
        );
        assert!(d.ends_with("+b2999\n end\n"));
        assert_eq!(line_diff("x\ny\nz\n", "x\nq\nz\n"), " x\n+q\n-y\n z\n");
    }

    fn approved(ask: &LaunchAsk) -> State {
        let mut st = State::default();
        st.list_mut(Collection::Decisions).push(json!({
            "id": 7, "answer": "approve", "via": "page", "applied_at": "t",
            "auth": STEP_UP, "stepup_passkey": "c",
            "policy": {"key": "skills.sample.launch", "on": {"approve": ask.record(), "refuse": null}},
        }));
        st
    }

    fn sample_ask() -> LaunchAsk {
        let skill = load(&fixtures().join("sample"), "sample").expect("loads");
        LaunchAsk {
            skill_hash: skill.launch_hash(b"{}", None),
            skill,
            vars: "/v.json".into(),
            kit: "/k".into(),
            vars_text: "{}".into(),
            common_text: None,
            project: "/p".into(),
            roster: None,
            start: json!({}),
        }
    }

    #[test]
    fn the_consuming_write_rechecks_the_pin_against_the_approved_files() {
        let ask = sample_ask();
        let mut st = approved(&ask);
        st.meta.insert(
            "skills".into(),
            json!({"sample": {"pin": {"version": 2, "hash": "b".repeat(64)}}}),
        );
        let e = take_launch(&mut st, "7", &ask, true).expect_err("a moved pin refuses");
        assert!(e.to_string().contains("open a new launch"), "{e}");
        assert!(!is_set(
            st.list(Collection::Decisions)[0].get("launched_at")
        ));
        st.meta.remove("skills");
        take_launch(&mut st, "7", &ask, true).expect("no pin: the launch pins");
        assert_eq!(pin_of(&st.meta, "sample").map(|p| p.0), Some(1));
    }

    #[test]
    fn a_row_moved_to_another_thread_does_not_take_the_skill() {
        let mut st = State::default();
        st.list_mut(Collection::Threads)
            .push(json!({"name": "rel", "thread_id": "mcp:b"}));
        let e = set_row(&mut st, "rel", "mcp:a", ("sample", 1, "h")).expect_err("moved");
        assert!(e.to_string().contains("no longer points"), "{e}");
        set_row(&mut st, "rel", "mcp:b", ("sample", 1, "h")).expect("same thread");
        assert_eq!(st.list(Collection::Threads)[0]["skill_version"], 1);
    }

    #[test]
    fn a_thread_id_that_launch_would_not_mark_names_no_marks_file() {
        assert!(mark_files("../../etc/x").is_empty());
        assert!(mark_files("a/b").is_empty());
        assert!(mark_files("mcp:a..b").is_empty());
        assert!(!mark_files("mcp:abc-1").is_empty());
    }

    #[test]
    fn the_line_diff_marks_kept_removed_and_added_lines() {
        assert_eq!(line_diff("a\nb\nc\n", "a\nc\nd\n"), " a\n-b\n c\n+d\n");
    }

    #[test]
    fn a_row_lagging_the_pin_reads_stale() {
        let meta = json!({"skills": {"release": {"pin": {"version": 3, "hash": "h"}}}});
        let meta = meta.as_object().expect("object");
        let row = |v: u64| json!({"name": "rel", "skill": "release", "skill_version": v});
        assert_eq!(row_label(meta, &row(3)).as_deref(), Some("release@3"));
        assert_eq!(row_label(meta, &row(2)).as_deref(), Some("release@2 stale"));
        assert_eq!(row_label(meta, &json!({"name": "x"})), None);
    }
}
