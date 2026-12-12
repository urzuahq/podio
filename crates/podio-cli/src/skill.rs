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
const DIFF_MAX: usize = 6000;

/// A kit skill as read from one folder: the kit's, or a scope's snapshot of a pin.
#[derive(Debug, Clone)]
pub(crate) struct Skill {
    pub name: String,
    pub version: u64,
    pub doc: Map<String, Value>,
    /// `(file, bytes)` for each of [`FILES`] that exists, in that order.
    pub files: Vec<(&'static str, Vec<u8>)>,
}

/// A skill name: lowercase letters, digits and dashes.
pub(crate) fn valid_name(name: &str) -> bool {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,40}$").expect("a valid pattern"))
        .is_match(name)
}

fn kit() -> Result<PathBuf, String> {
    crate::paths::kit().ok_or_else(|| "no kit: set PODIO_KIT or HOME".to_string())
}

/// `<kit>/skills/<name>`.
pub(crate) fn kit_dir(name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err(format!(
            "skill {}: lowercase letters, digits and dashes",
            crate::records::common::repr(name)
        ));
    }
    Ok(kit()?.join("skills").join(name))
}

pub(crate) fn from_kit(name: &str) -> Result<Skill, String> {
    load(&kit_dir(name)?, name)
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
    let raw = files
        .iter()
        .find(|(f, _)| *f == "skill.json")
        .map(|(_, b)| b.as_slice())
        .unwrap_or_default();
    let doc = match serde_json::from_slice::<Value>(raw) {
        Ok(Value::Object(m)) => m,
        Ok(_) => return Err(format!("{}: skill.json is a JSON object", dir.display())),
        Err(e) => return Err(format!("{}/skill.json: {e}", dir.display())),
    };
    let bad = |what: &str| format!("{}/skill.json: {what}", dir.display());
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
            .map_err(|e| format!("{}/vars.schema.json: {e}", dir.display()))?;
    }
    Ok(Skill {
        name: name.to_string(),
        version,
        doc,
        files,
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

/// Copies the skill's files into its snapshot folder, unless they are there already.
pub(crate) fn snapshot(ctx: &Ctx, s: &Skill) -> Result<PathBuf, String> {
    let dir = snapshot_dir(ctx, &s.name, &s.files_hash())?;
    if load(&dir, &s.name).is_ok_and(|old| old.files_hash() == s.files_hash()) {
        return Ok(dir);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (f, b) in &s.files {
        let p = dir.join(f);
        std::fs::write(&p, b).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(dir)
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

/// The kit's skill names: each folder under `<kit>/skills` with a `skill.json`.
pub(crate) fn kit_names() -> Vec<String> {
    let Ok(k) = kit() else {
        return Vec::new();
    };
    let mut names: Vec<String> = std::fs::read_dir(k.join("skills"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("skill.json").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .collect();
    names.sort();
    names
}

/// A line diff, `-` for a removed line, `+` for an added one and a space for one kept.
pub(crate) fn line_diff(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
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
/// A pin never moves to a version at or below the one it holds.
pub(crate) fn apply_answered(st: &mut State, key: &str, chosen: &Value) {
    let Some(name) = key
        .strip_prefix("skills.")
        .and_then(|k| k.strip_suffix(".pin"))
    else {
        return;
    };
    let newer = chosen
        .get("version")
        .and_then(Value::as_u64)
        .is_some_and(|v| pin_of(&st.meta, name).is_none_or(|(p, _)| v > p));
    // An older pin decision answered after a newer one must not move the pin back.
    if newer {
        crate::settings::put(&mut st.meta, key, chosen.clone());
        log_change(
            st,
            &format!(
                "{name} skill pinned at v{} (via page).",
                py_str(chosen.get("version"))
            ),
        );
    }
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
    pub project: String,
    pub roster: Option<String>,
}

impl LaunchAsk {
    fn record(&self) -> Value {
        json!({
            "skill": self.skill.name,
            "version": self.skill.version,
            "hash": self.skill.files_hash(),
            "skill_hash": self.skill_hash,
            "vars": self.vars,
            "project": self.project,
            "roster": self.roster,
        })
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
        "why": "A domain launched with a skill runs the kit's charter for it, so only you start one.",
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
            "decision {id} approved a different launch (skill, version, hash, vars, project or roster); open a new one without --approved"
        ));
    }
    let answered = text(&d, "answer") == Some("approve")
        && text(&d, "via") == Some("page")
        && is_set(d.get("applied_at"))
        && !is_set(d.get("superseded"))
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

/// Records the skill a roster row runs, as a `thread.update`.
pub(crate) fn set_row(st: &mut State, name: &str, skill: &str, version: u64, hash: &str) -> Res {
    let Some(t) = st
        .list_mut(Collection::Threads)
        .iter_mut()
        .find(|t| text(t, "name") == Some(name))
    else {
        return die(format!("no thread {name}"));
    };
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
}

pub(crate) fn run(cmd: Cmd, ctx: &Ctx) -> ExitCode {
    crate::records::finish(ctx, |ctx| match cmd {
        Cmd::List => {
            list(ctx);
            Ok(())
        }
        Cmd::Show { name } => show(&name, ctx),
        Cmd::Update { name, accept } => update(&name, accept, ctx),
        Cmd::Reload { domain } => reload(&domain, ctx),
    })
}

fn meta_if_any(ctx: &Ctx) -> Map<String, Value> {
    crate::settings::scope_meta(ctx).unwrap_or_default()
}

fn pin_json(meta: &Map<String, Value>, name: &str) -> Value {
    pin_of(meta, name).map_or(Value::Null, |(v, h)| json!({"version": v, "hash": h}))
}

fn list(ctx: &Ctx) {
    let meta = meta_if_any(ctx);
    let rows: Vec<Value> = kit_names()
        .iter()
        .map(|n| match from_kit(n) {
            Ok(s) => json!({"name": n, "version": s.version, "hash": s.files_hash(), "summary": s.summary(), "pin": pin_json(&meta, n)}),
            Err(e) => json!({"name": n, "error": e}),
        })
        .collect();
    out(&Value::Array(rows));
}

fn show(name: &str, ctx: &Ctx) -> Res {
    let s = from_kit(name).or_else(die)?;
    let meta = meta_if_any(ctx);
    out(
        &json!({"name": name, "version": s.version, "hash": s.files_hash(), "skill": s.doc,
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
    let old = match &pin {
        Some((_, h)) => Some(
            load(&snapshot_dir(ctx, name, h).or_else(die)?, name).or_else(|e| {
                die(format!(
                    "the pinned snapshot is unreadable ({e}); restore it from the kit's history"
                ))
            })?,
        ),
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
                "the kit's {name} skill changed without a version bump (still v{}, pinned v{v}): bump version in skill.json",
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
    let shown_diff = {
        let all: String = diffs(old.as_ref(), &new)
            .iter()
            .map(|(f, d)| format!("{f}:\n{}", d.as_str().unwrap_or("")))
            .collect();
        all.chars().take(DIFF_MAX).collect::<String>()
    };
    let r = crate::records::write(ctx, |st, _| {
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
            "what": format!("Move this scope's {name} pin from {from} to v{}. What changed:\n{shown_diff}", new.version),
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

/// The ids a marks file may be stored under for a thread id.
fn mark_files(id: &str) -> Vec<PathBuf> {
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

/// The skill a marks file names for `vars`, as `(name, version, hash)`: how a reload reaches the
/// next render.
pub(crate) fn marked(thread: &str, vars: &str) -> Option<(String, u64, String)> {
    mark_files(thread).into_iter().find_map(|f| {
        let m: Value = serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()?;
        if text(&m, "vars") != Some(vars) {
            return None;
        }
        Some((
            text(&m, "skill")?.to_string(),
            m.get("skill_version")?.as_u64()?,
            text(&m, "skill_hash")?.to_string(),
        ))
    })
}

/// The scope's `common.md` beside a vars file, the one the prompt appends.
pub(crate) fn scope_common(vars: &Path) -> Option<Vec<u8>> {
    std::fs::read(vars.parent()?.join("common.md")).ok()
}

fn reload(domain: &str, ctx: &Ctx) -> Res {
    central(ctx, "reload a skill")?;
    let store = ctx.open_read_only().or_else(die)?;
    let st = store.read()?;
    let Some(row) = st
        .list(Collection::Threads)
        .iter()
        .find(|t| text(t, "name") == Some(domain))
        .cloned()
    else {
        return die(format!("no thread {domain}"));
    };
    let Some(name) = text(&row, "skill").map(str::to_string) else {
        return die(format!("{domain} runs no skill"));
    };
    let skill = from_kit(&name).or_else(die)?;
    match pin_of(&st.meta, &name) {
        Some((_, h)) if h == skill.files_hash() => {}
        Some((v, _)) => {
            return die(format!(
                "the kit's {name} skill (v{}) is not the scope's pin (v{v}): run podio skill update {name} first",
                skill.version
            ))
        }
        None => return die(format!("the scope has no {name} pin: run podio skill update {name}")),
    }
    let Some(id) = text(&row, "thread_id").map(str::to_string) else {
        return die(format!(
            "{domain} has no thread_id: podio thread set {domain} --id <thread>"
        ));
    };
    let Some(file) = mark_files(&id).into_iter().find(|f| f.is_file()) else {
        return die(format!(
            "no launch mark for {domain}'s thread {id} on this machine"
        ));
    };
    let mut mark: Value = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .map_or_else(|| die(format!("{}: not a launch mark", file.display())), Ok)?;
    let vars = text(&mark, "vars").unwrap_or("").to_string();
    let bytes = std::fs::read(&vars).or_else(|e| die(format!("can't read {vars}: {e}")))?;
    let hash = skill.launch_hash(&bytes, scope_common(Path::new(&vars)).as_deref());
    let m = obj(&mut mark);
    m.insert("skill".into(), json!(name));
    m.insert("skill_version".into(), json!(skill.version));
    m.insert("skill_hash".into(), json!(hash));
    m.insert("reloaded".into(), json!(now()));
    crate::machine::status::atomic_write(&file, &mark).or_else(die)?;
    drop(store);
    crate::records::write(ctx, |st, _| {
        set_row(st, domain, &name, skill.version, &hash)?;
        log_change(
            st,
            &format!("{domain} reloaded to the {name} skill v{}.", skill.version),
        );
        Ok(())
    })?;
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

    #[test]
    fn a_late_answer_for_an_older_pin_does_not_move_it_back() {
        let mut st = State::default();
        let pin = |v: u64| json!({"version": v, "hash": "a".repeat(64)});
        apply_answered(&mut st, "skills.release.pin", &pin(3));
        apply_answered(&mut st, "skills.release.pin", &pin(2));
        assert_eq!(pin_of(&st.meta, "release").map(|p| p.0), Some(3));
        apply_answered(&mut st, "skills.release.pin", &Value::Null);
        apply_answered(&mut st, "skills.release.launch", &pin(9));
        assert_eq!(pin_of(&st.meta, "release").map(|p| p.0), Some(3));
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
