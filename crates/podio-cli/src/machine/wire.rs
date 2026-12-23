//! `podio wire`: puts the one copy of podio's setup, its hooks, the exec tool and the permission to
//! use it, in every Claude account of this user.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::{cell, home, out, Exit, Result};

/// The hooks every account runs: event, matcher, podio command.
const HOOKS: &[(&str, &str, &str)] = &[
    ("PreToolUse", "*", "guard-hook"),
    (
        "SessionStart",
        "startup|resume|clear|compact",
        "prompt-hook",
    ),
];

/// The tools an account may call without asking.
const ALLOW: &[&str] = &["mcp__cell__exec", "mcp__cell__wait", "mcp__cell__retry"];

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Print what would change and write nothing.
    #[arg(long)]
    dry_run: bool,
}

/// Each started account's `settings.json`, there or not: `~/.claude`, and each `~/.claude-*`.
pub(super) fn settings_files() -> Result<Vec<PathBuf>> {
    let home = home()?;
    let mut files: Vec<PathBuf> = cell::accounts()?
        .iter()
        .filter_map(|f| f.parent())
        .map(|d| {
            let main = home.canonicalize().is_ok_and(|h| h == d);
            let dir = if main { home.join(".claude") } else { d.into() };
            let file = dir.canonicalize().unwrap_or(dir).join("settings.json");
            // A linked file is written where it lives, not replaced by a file.
            file.canonicalize().unwrap_or(file)
        })
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// Whether a hook runs podio's `verb`, from whatever path; a quoted one may hold spaces.
fn runs(hook: &Value, verb: &str) -> bool {
    let command = hook["command"].as_str().unwrap_or_default().trim();
    let Some(program) = command.strip_suffix(verb) else {
        return false;
    };
    let quotes = ['\'', '"'];
    program.ends_with(char::is_whitespace)
        && program.trim().trim_matches(quotes).rsplit('/').next() == Some("podio")
}

/// Makes `doc` hold podio's hooks once each, and its permissions, leaving everything else alone.
fn apply(doc: &mut Map<String, Value>, podio: &str) -> Result<()> {
    let hooks = doc
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("hooks is not an object")?;
    for (event, matcher, verb) in HOOKS {
        let own = json!({
            "matcher": matcher,
            "hooks": [{"type": "command", "command": format!("{podio} {verb}")}],
        });
        let groups = hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("hooks.{event} is not a list"))?;
        let mut place = None;
        let mut kept = Vec::new();
        for mut group in std::mem::take(groups) {
            if let Some(list) = group["hooks"].as_array_mut() {
                let before = list.len();
                list.retain(|h| !runs(h, verb));
                if list.len() < before {
                    place.get_or_insert(kept.len());
                    if list.is_empty() {
                        continue;
                    }
                }
            }
            kept.push(group);
        }
        kept.insert(place.unwrap_or(kept.len()), own);
        *groups = kept;
    }
    let allow = doc
        .entry("permissions")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("permissions is not an object")?
        .entry("allow")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("permissions.allow is not a list")?;
    for tool in ALLOW {
        if !allow.iter().any(|a| a == tool) {
            allow.push(json!(tool));
        }
    }
    Ok(())
}

fn podio() -> Result<String> {
    Ok(quoted(
        home()?.join(".local/bin/podio").display().to_string(),
    ))
}

fn quoted(path: String) -> String {
    // Claude runs a hook's command through a shell.
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    if path.chars().all(plain) {
        path
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// What keeps an account from podio's setup, for doctor; `None` when it matches.
pub(super) fn drift(file: &Path) -> Option<String> {
    let podio = match podio() {
        Ok(p) => p,
        Err(e) => return Some(e),
    };
    let doc = std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Map<String, Value>>(&t).ok());
    let Some(doc) = doc else {
        return Some(format!("can't read {}: podio wire", file.display()));
    };
    if doc.get("disableAllHooks") == Some(&json!(true)) {
        return Some(format!(
            "{} sets disableAllHooks, so no hook runs: remove it",
            file.display()
        ));
    }
    let mut wired = doc.clone();
    match apply(&mut wired, &podio) {
        Ok(()) if wired == doc => None,
        Ok(()) => Some("podio wire".into()),
        Err(e) => Some(format!("{}: {e}", file.display())),
    }
}

/// Creates an account's settings file, empty and private, where there is none.
fn create(file: &Path) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(file)?.write_all(b"{}")
}

pub(super) fn run(a: &Args) -> std::result::Result<(), Exit> {
    let cell = cell::register(a.dry_run)?;
    let podio = podio()?;
    let mut done = Vec::new();
    for file in settings_files()? {
        let changed = if file.exists() {
            cell::edit(&file, a.dry_run, |doc| apply(doc, &podio))?
        } else {
            if !a.dry_run {
                create(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                cell::edit(&file, false, |doc| apply(doc, &podio))?;
            }
            true
        };
        done.push(json!({"file": file.display().to_string(), "changed": changed}));
    }
    out(&json!({
        "settings": done,
        "exec_tool": cell["accounts"],
        "not_there_yet": cell["not_there_yet"],
        "dry_run": a.dry_run,
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applied(doc: Value) -> Value {
        let Value::Object(mut doc) = doc else {
            unreachable!()
        };
        apply(&mut doc, "/h/.local/bin/podio").unwrap();
        let once = doc.clone();
        apply(&mut doc, "/h/.local/bin/podio").unwrap();
        assert_eq!(doc, once, "a second run changes nothing");
        Value::Object(doc)
    }

    #[test]
    fn an_empty_account_gets_the_hooks_and_the_permissions() {
        let d = applied(json!({}));
        assert_eq!(
            d["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            "/h/.local/bin/podio guard-hook"
        );
        assert_eq!(
            d["hooks"]["SessionStart"][0]["matcher"],
            "startup|resume|clear|compact"
        );
        assert_eq!(d["permissions"]["allow"], json!(ALLOW));
    }

    #[test]
    fn an_older_copy_is_replaced_in_place_and_other_hooks_stay() {
        let other = json!({"type": "command", "command": "/x/other guard-hook"});
        let d = applied(json!({
            "hooks": {"PreToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "'/old/podio' guard-hook"}, other]},
                {"matcher": "*", "hooks": [{"type": "command", "command": "podio guard-hook"}]},
                {"matcher": "Read", "hooks": [other]},
            ]},
            "permissions": {"defaultMode": "auto", "allow": ["mcp__cell__wait", "Bash(ls)"]},
        }));
        let groups = d["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(groups.len(), 3, "{d}");
        assert_eq!(groups[0]["matcher"], "*");
        assert_eq!(groups[1], json!({"matcher": "Bash", "hooks": [other]}));
        assert_eq!(groups[2]["matcher"], "Read");
        assert_eq!(d["permissions"]["defaultMode"], "auto");
        assert_eq!(
            d["permissions"]["allow"],
            json!([
                "mcp__cell__wait",
                "Bash(ls)",
                "mcp__cell__exec",
                "mcp__cell__retry"
            ])
        );
    }

    #[test]
    fn a_path_that_needs_quotes_is_still_recognised() {
        for home in ["/home/a b", "/home/it's"] {
            let podio = quoted(format!("{home}/.local/bin/podio"));
            let mut doc = Map::new();
            apply(&mut doc, &podio).unwrap();
            let once = doc.clone();
            apply(&mut doc, &podio).unwrap();
            assert_eq!(doc, once);
        }
    }

    #[test]
    fn settings_of_another_shape_are_refused() {
        for doc in [
            json!({"hooks": []}),
            json!({"hooks": {"PreToolUse": {}}}),
            json!({"permissions": {"allow": "x"}}),
        ] {
            let mut doc = doc.as_object().unwrap().clone();
            assert!(apply(&mut doc, "podio").is_err());
        }
    }
}
