//! A launched thread's profile, merged from its layers, and the first rule a tool call breaks.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value};

use super::session::MarkDoc;
use super::Who;
use crate::paths;

pub(super) const WRITE_TOOLS: [(&str, &str); 4] = [
    ("Edit", "file_path"),
    ("Write", "file_path"),
    ("MultiEdit", "file_path"),
    ("NotebookEdit", "notebook_path"),
];
const SHELL_TOOLS: [(&str, &str); 2] = [("Bash", "command"), ("mcp__cell__exec", "code")];
const WORKTREES: &str = "{worktrees}";

/// The values a `write_roots` entry's placeholders stand for, in the order they are replaced.
pub(super) type Places = Vec<(&'static str, Option<String>)>;

#[derive(Debug)]
pub(super) struct Profile {
    pub doc: Map<String, Value>,
    pub places: Places,
    pub who: Who,
}

impl Profile {
    /// Whether a call that breaks `rule` is refused: the whole profile enforces, or its `enforce`
    /// list names the rule.
    pub(super) fn enforces(&self, rule: &str) -> bool {
        self.doc.get("mode").and_then(Value::as_str) == Some("enforce")
            || self
                .doc
                .get("enforce")
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(|r| r == rule))
    }
}

/// One layer over another: objects merge one level deep (a null removes a key), a list holding
/// `"..."` splices the lower list in there, anything else replaces.
fn merge(base: &mut Map<String, Value>, layer: Option<&Value>) {
    let Some(Value::Object(layer)) = layer else {
        return;
    };
    for (k, v) in layer {
        match (v, base.get_mut(k)) {
            (Value::Object(over), Some(Value::Object(under))) => {
                for (x, y) in over {
                    under.insert(x.clone(), y.clone());
                }
                under.retain(|_, y| !y.is_null());
            }
            (Value::Array(items), lower) if items.iter().any(|i| i == "...") => {
                let lower = match lower {
                    Some(Value::Array(l)) => l.clone(),
                    _ => Vec::new(),
                };
                let mut out = Vec::new();
                let mut spliced = false;
                for i in items {
                    if i == "..." && !spliced {
                        out.extend(lower.iter().cloned());
                        spliced = true;
                    } else {
                        out.push(i.clone());
                    }
                }
                base.insert(k.clone(), Value::Array(out));
            }
            _ => {
                base.insert(k.clone(), v.clone());
            }
        }
    }
}

/// A JSON file's object; `{}` when the file is absent.
pub(super) fn read_object(path: &Path) -> Result<Map<String, Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(Value::Object(m)) => Ok(m),
            Ok(_) => Ok(Map::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn dirname(p: &str) -> &str {
    p.rfind('/')
        .map_or("", |i| if i == 0 { "/" } else { &p[..i] })
}

fn py_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Bool(true)) => true,
    }
}

/// The default tool profiles: the kit's `profiles.json` when it has one, else podio's own, which
/// only record (`mode: audit`).
pub(super) fn kit_profiles(kit: Option<&Path>) -> Result<Map<String, Value>, String> {
    match kit
        .map(|k| k.join("profiles.json"))
        .filter(|p| p.symlink_metadata().is_ok())
    {
        Some(p) => read_object(&p),
        None => serde_json::from_str(include_str!("../../../../kit/profiles.json"))
            .map_err(|e| format!("built-in profiles.json: {e}")),
    }
}

/// The thread's profile, most general layer first: kit `*`, kit tier, scope `*`, scope tier,
/// scope thread, then `PROFILE` in the vars file.
pub(super) fn resolve(mark: &MarkDoc) -> Result<Profile, String> {
    let text = std::fs::read_to_string(&mark.vars).map_err(|e| format!("{}: {e}", mark.vars))?;
    let Value::Object(vars) =
        serde_json::from_str::<Value>(&text).map_err(|e| format!("{}: {e}", mark.vars))?
    else {
        return Err(format!("{}: the vars are a JSON object", mark.vars));
    };
    let launch = dirname(&mark.vars).to_string();
    let file = basename(&mark.vars);
    let thread = file
        .rfind('.')
        .filter(|&i| i > 0)
        .map_or(file, |i| &file[..i])
        .to_string();
    let root = paths::state_root()?;
    let launch_name = basename(&launch);
    let scope = if !launch_name.is_empty() && root.join(launch_name).is_dir() {
        Some(launch_name.to_string())
    } else {
        vars.get("SCOPE")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let kit = paths::kit();
    let kit_profiles = kit_profiles(kit.as_deref())?;
    let local = read_object(&Path::new(&launch).join("profiles.json"))?;
    let tier = mark.tier.as_str();
    let mut doc = Map::new();
    for layer in [
        kit_profiles.get("*"),
        kit_profiles.get(tier),
        local.get("*"),
        local.get(tier),
        local.get(&thread),
        vars.get("PROFILE"),
    ] {
        merge(&mut doc, layer);
    }
    let project = mark.cwd.clone();
    let project_name = project
        .as_deref()
        .map(|p| basename(p.trim_end_matches('/')).to_string());
    let home = paths::home().map(|h| h.display().to_string());
    let places: Places = vec![
        ("{project}", project),
        ("{project_name}", project_name),
        ("{scope}", scope.clone()),
        ("{home}", home),
        ("{tmp}", Some(std::env::temp_dir().display().to_string())),
        (
            "{data}",
            scope.as_ref().map(|s| root.join(s).display().to_string()),
        ),
        ("{launch}", Some(launch)),
        ("{kit}", kit.map(|k| k.display().to_string())),
    ];
    let named = if tier == "domain" && py_truthy(vars.get("DOMAIN")) {
        crate::records::common::py_str(vars.get("DOMAIN"))
    } else {
        thread.clone()
    };
    let mut name: String = named
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    name = name.trim_matches('-').to_string();
    if name.is_empty() {
        name = "thread".into();
    }
    let actor = if tier == "central" {
        "central".to_string()
    } else {
        format!("{tier}/{name}")
    };
    Ok(Profile {
        doc,
        places,
        who: Who {
            tier: tier.to_string(),
            thread,
            scope,
            actor,
        },
    })
}

/// Python's `os.path.realpath`: absolute, symlinks resolved as far as the path exists, `..`
/// applied after the link before it is resolved.
pub(super) fn realpath(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    let mut todo: Vec<PathBuf> = abs
        .components()
        .rev()
        .map(|c| PathBuf::from(c.as_os_str()))
        .collect();
    let mut out = PathBuf::from("/");
    let mut hops = 0;
    while let Some(part) = todo.pop() {
        match part.components().next() {
            Some(Component::RootDir | Component::Prefix(_)) => out = part,
            Some(Component::CurDir) | None => {}
            Some(Component::ParentDir) => {
                out.pop();
            }
            Some(Component::Normal(name)) => {
                let next = out.join(name);
                match std::fs::read_link(&next) {
                    Ok(target) if hops < 40 => {
                        hops += 1;
                        todo.extend(
                            target
                                .components()
                                .rev()
                                .map(|c| PathBuf::from(c.as_os_str())),
                        );
                    }
                    _ => out = next,
                }
            }
        }
    }
    out
}

fn expanduser(p: &str) -> String {
    match (p.strip_prefix('~'), paths::home()) {
        (Some(rest), Some(h)) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", h.display())
        }
        _ => p.to_string(),
    }
}

/// Python's `fnmatch.fnmatchcase`: `*` and `?` cross `/`, `[...]` is a set, `[!...]` its complement.
pub(super) fn fnmatch(name: &str, pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut re = String::from("(?s)^");
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            '[' => {
                let mut j = i;
                if chars.get(j) == Some(&'!') {
                    j += 1;
                }
                if chars.get(j) == Some(&']') {
                    j += 1;
                }
                while j < chars.len() && chars[j] != ']' {
                    j += 1;
                }
                if j >= chars.len() {
                    re.push_str("\\[");
                } else {
                    let mut set: String = chars[i..j].iter().collect();
                    i = j + 1;
                    set = set.replace('\\', "\\\\");
                    if let Some(rest) = set.strip_prefix('!') {
                        set = format!("^{rest}");
                    } else if set.starts_with('^') {
                        set = format!("\\{set}");
                    }
                    set = set.replace('[', "\\[");
                    re.push('[');
                    re.push_str(&set);
                    re.push(']');
                }
            }
            c => re.push_str(&regex::escape(&c.to_string())),
        }
    }
    re.push('$');
    Regex::new(&re).is_ok_and(|r| r.is_match(name))
}

fn under(path: &str, root: &str) -> bool {
    if root.contains(['*', '?', '[']) {
        return fnmatch(path, root);
    }
    let real = realpath(Path::new(root)).display().to_string();
    let root = real.trim_end_matches('/');
    let root = if root.is_empty() { "/" } else { root };
    root == "/" || path == root || path.strip_prefix(root).is_some_and(|r| r.starts_with('/'))
}

fn expand(root: &str, places: &Places) -> Option<String> {
    let mut out = root.to_string();
    for (k, v) in places {
        if out.contains(k) {
            out = out.replace(k, v.as_deref()?);
        }
    }
    Some(expanduser(&out))
}

fn git_worktrees(project: &str) -> Vec<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(["-C", project, "worktree", "list", "--porcelain"]);
    crate::proof::tool_env(&mut cmd);
    let (_, out, _) = crate::records::github::run_bounded(cmd, Duration::from_secs(3));
    out.lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .map(str::to_string)
        .collect()
}

fn write_ok(path: &str, roots: &[&str], places: &Places) -> bool {
    if roots
        .iter()
        .filter(|r| **r != WORKTREES)
        .filter_map(|r| expand(r, places))
        .any(|x| under(path, &x))
    {
        return true;
    }
    let project = places
        .iter()
        .find(|(k, _)| *k == "{project}")
        .and_then(|(_, v)| v.as_deref());
    match project {
        Some(p) if roots.contains(&WORKTREES) => git_worktrees(p).iter().any(|w| under(path, w)),
        _ => false,
    }
}

fn hosts_file() -> Option<PathBuf> {
    paths::config_root().map(|c| c.join("hosts.json"))
}

fn production_hosts() -> String {
    let hosts: Value = hosts_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let mut names: Vec<String> = hosts
        .as_array()
        .into_iter()
        .flatten()
        .filter(|h| py_truthy(h.get("production")))
        .flat_map(|h| [h.get("name"), h.get("ssh")])
        .flatten()
        .filter_map(Value::as_str)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect();
    names.sort();
    names.dedup();
    if names.is_empty() {
        return "(?!)".into();
    }
    names
        .iter()
        .map(|n| regex::escape(n))
        .collect::<Vec<_>>()
        .join("|")
}

/// The absolute, resolved path a write tool would write, if this call is one.
pub(super) fn write_target(data: &Value) -> Option<PathBuf> {
    let tool = data.get("tool_name").and_then(Value::as_str)?;
    let field = WRITE_TOOLS.iter().find(|(t, _)| *t == tool)?.1;
    let p = data
        .get("tool_input")
        .and_then(|i| i.get(field))
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())?;
    let cwd = data
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .map_or_else(
            || std::env::current_dir().unwrap_or_default(),
            PathBuf::from,
        );
    Some(realpath(&cwd.join(expanduser(p))))
}

/// A rule this call breaks, and what it refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hit {
    pub rule: String,
    pub what: String,
}

impl Hit {
    pub(super) fn is_write(&self) -> bool {
        self.rule == "write_roots"
    }

    /// Something code mode is for.
    pub(super) fn is_shell(&self) -> bool {
        self.rule.starts_with("deny_shell.")
    }
}

/// The first rule of `prof` this call breaks.
pub(super) fn check(data: &Value, prof: &Profile) -> Option<Hit> {
    let tool = data.get("tool_name").and_then(Value::as_str).unwrap_or("");
    let doc = &prof.doc;
    let strings = |k: &str| -> Vec<&str> {
        doc.get(k)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    };
    if strings("deny_tools").iter().any(|t| fnmatch(tool, t)) {
        return Some(Hit {
            rule: "deny_tools".into(),
            what: tool.into(),
        });
    }
    if let Some(path) = write_target(data) {
        let path = path.display().to_string();
        if !write_ok(&path, &strings("write_roots"), &prof.places) {
            return Some(Hit {
                rule: "write_roots".into(),
                what: path,
            });
        }
    }
    let field = SHELL_TOOLS
        .iter()
        .find(|(t, _)| *t == tool)
        .map(|(_, f)| *f)?;
    let cmd = data
        .get("tool_input")
        .and_then(|i| i.get(field))
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())?;
    let mut hosts: Option<String> = None;
    let rules = |k: &'static str| {
        let of = doc.get(k).and_then(Value::as_object).into_iter().flatten();
        of.map(move |(rule, rx)| (k, rule, rx))
    };
    let shell = (tool == "Bash").then(|| rules("deny_shell"));
    for (list, rule, rx) in rules("deny_bash").chain(shell.into_iter().flatten()) {
        let Some(rx) = rx.as_str() else { continue };
        let rx = if rx.contains("{production_hosts}") {
            rx.replace(
                "{production_hosts}",
                hosts.get_or_insert_with(production_hosts),
            )
        } else {
            rx.to_string()
        };
        let Ok(re) = fancy_regex::Regex::new(&rx) else {
            continue;
        };
        if re.is_match(cmd).unwrap_or(false) {
            return Some(Hit {
                rule: format!("{list}.{rule}"),
                what: cmd.into(),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn layers_merge_one_level_and_splice_lists() {
        let mut base = Map::new();
        merge(
            &mut base,
            Some(&json!({"write_roots": ["/a"], "deny_bash": {"x": "1", "y": "2"}})),
        );
        merge(
            &mut base,
            Some(
                &json!({"write_roots": ["...", "/b"], "deny_bash": {"x": null}, "mode": "enforce"}),
            ),
        );
        assert_eq!(
            Value::Object(base),
            json!({"write_roots": ["/a", "/b"], "deny_bash": {"y": "2"}, "mode": "enforce"})
        );
    }

    #[test]
    fn fnmatch_crosses_slashes_like_python() {
        assert!(fnmatch(
            "/h/.claude-x/projects/p/memory/m.md",
            "/h/.claude*/projects/*/memory/*"
        ));
        assert!(fnmatch("mcp__t3__x", "mcp__*"));
        assert!(fnmatch("b", "[!a]"));
        assert!(!fnmatch("a", "[!a]"));
        assert!(fnmatch("[x", "[x"));
        assert!(!fnmatch("Edit", "edit"));
    }

    #[test]
    fn a_one_off_script_is_told_from_a_projects_own() {
        let doc = kit_profiles(None).unwrap();
        let rx = doc["*"]["deny_shell"]["one-off-script"].as_str().unwrap();
        let re = fancy_regex::Regex::new(rx).unwrap();
        for hit in [
            "python3 - <<'E'\nprint(1)\nE",
            "cd x && python3 <<E",
            "curl -s u | python3 -c 'import json'",
            "python3 -I - a b < f",
            "ssh box \"python3 -c 'x'\"",
            "/usr/bin/python3.12 -Ic \"x\"",
            "node -e 'x'",
            "node --input-type=module -e \"x\"",
            "cat > /tmp/a.py; python3 /tmp/a.py",
        ] {
            assert!(re.is_match(hit).unwrap(), "{hit}");
        }
        for ok in [
            "python3 scripts/validate.py",
            "python3 -m pytest tests",
            "python3 -m json.tool /tmp/a.json",
            "node --check page.js",
            "node -c page.js",
            "node server.mjs -p 80",
            "pip install python-dateutil",
            "cargo test -p podio-cli",
        ] {
            assert!(!re.is_match(ok).unwrap(), "{ok}");
        }
    }

    #[test]
    fn realpath_applies_dot_dot_and_keeps_missing_tails() {
        assert_eq!(
            realpath(Path::new("/nonexistent/a/../b/./c")),
            PathBuf::from("/nonexistent/b/c")
        );
    }

    #[test]
    fn under_matches_whole_segments() {
        assert!(under("/srv/app/x", "/srv/app"));
        assert!(under("/srv/app", "/srv/app/"));
        assert!(!under("/srv/apple", "/srv/app"));
        assert!(under("/anything", "/"));
    }

    #[test]
    fn the_kit_patterns_compile_and_match() {
        let force = r"\bgit\s(?:[^;&|\n]*\s)?push\b(?=[^;&|\n]*(?:\s--force\b|\s--force-with-lease\b|\s-[a-z]*f[a-z]*\b|\s\+))(?=[^;&|\n]*(?:[\s:+]|refs/heads/)(?:main|master)(?![\w/.-]))";
        let re = fancy_regex::Regex::new(force).expect("compiles");
        assert!(re.is_match("git push --force origin main").expect("runs"));
        assert!(!re.is_match("git push origin main").expect("runs"));
        let ssh = r#"(?:^|[\s;&|(`'\"])(?:ssh|scp|sftp|rsync|mosh)(?=\s)[^;&|\n]*?[\s@](?:(?!))(?![\w.-])"#;
        assert!(
            fancy_regex::Regex::new(ssh).is_ok(),
            "an empty host list still compiles"
        );
    }
}
