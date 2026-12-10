use std::ffi::OsString;
use std::path::Path;

pub(crate) type Globals = Vec<(&'static str, String)>;

/// Hands a command this binary doesn't know to the engine named by `PODIO_FALLBACK`, so
/// commands move to this engine one at a time. Returns only when there is nothing to hand off.
pub(crate) fn maybe_exec(known: &clap::Command) -> Option<std::io::Error> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (globals, rest) = split_globals(&args)?;
    if !is_unknown(known, rest)? {
        return None;
    }
    let engine = std::env::var_os("PODIO_FALLBACK").filter(|e| !e.is_empty())?;
    if is_self(Path::new(&engine)) {
        return Some(std::io::Error::other("PODIO_FALLBACK names this binary"));
    }
    let mut cmd = std::process::Command::new(engine);
    cmd.args(rest);
    // The running engine reads scope and actor from its environment, not from options before the command.
    for (var, value) in globals {
        cmd.env(var, value);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Some(cmd.exec())
    }
    #[cfg(not(unix))]
    {
        match cmd.status() {
            Ok(s) => std::process::exit(s.code().unwrap_or(1)),
            Err(e) => Some(e),
        }
    }
}

fn is_unknown(known: &clap::Command, rest: &[OsString]) -> Option<bool> {
    let first = rest.first()?.to_str()?;
    Some(
        unported_form(rest)
            || !(first.starts_with('-')
                || known.find_subcommand(first).is_some()
                || first == "help"),
    )
}

/// Whether this invocation goes to the fallback engine.
pub(crate) fn handed_off(known: &clap::Command) -> bool {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let Some((_, rest)) = split_globals(&args) else {
        return false;
    };
    is_unknown(known, rest) == Some(true)
        && std::env::var_os("PODIO_FALLBACK")
            .filter(|e| !e.is_empty())
            .is_some_and(|e| !is_self(Path::new(&e)))
}

/// Forms this engine doesn't carry out yet, as `(command, subcommand, flag)`; an empty part
/// matches anything.
const UNPORTED: &[(&str, &str, &str)] = &[
    ("todo", "add", "--accept"),
    ("todo", "add", "--apply"),
    ("todo", "set", "--accept"),
    ("todo", "set", "--apply"),
    ("thread", "retire-stewards", ""),
];

/// `config` with no arguments or `key=value` fields is the running engine's; this engine's
/// forms are `--defaults`, `get` and `set`.
fn legacy_config(words: &[&str]) -> bool {
    words.first() == Some(&"config")
        && !words.get(1).is_some_and(|w| {
            matches!(
                *w,
                "get" | "set" | "--defaults" | "--repo" | "-h" | "--help"
            ) || w.starts_with("--repo=")
        })
}

fn unported_form(args: &[OsString]) -> bool {
    let words: Vec<&str> = args.iter().filter_map(|a| a.to_str()).collect();
    legacy_config(&words)
        || UNPORTED.iter().any(|(c, v, flag)| {
            words.first() == Some(c)
                && (v.is_empty() || words.get(1) == Some(v))
                && (flag.is_empty()
                    || words.iter().any(|w| {
                        w == flag || w.strip_prefix(flag).is_some_and(|r| r.starts_with('='))
                    }))
        })
}

/// Leading `--scope`/`-s` and `--as` options, as the variables they stand for, and the arguments
/// after them. None when an option is missing its value or isn't UTF-8.
pub(crate) fn split_globals(args: &[OsString]) -> Option<(Globals, &[OsString])> {
    let mut globals = Vec::new();
    let mut i = 0;
    while let Some(a) = args.get(i).and_then(|a| a.to_str()) {
        let (var, value, used) = match a {
            "--scope" | "-s" => ("PODIO_SCOPE", args.get(i + 1)?.to_str()?.to_string(), 2),
            "--as" => ("PODIO_ACTOR", args.get(i + 1)?.to_str()?.to_string(), 2),
            _ => {
                if let Some(v) = a.strip_prefix("--scope=") {
                    ("PODIO_SCOPE", v.to_string(), 1)
                } else if let Some(v) = a.strip_prefix("--as=") {
                    ("PODIO_ACTOR", v.to_string(), 1)
                } else if let Some(v) = a.strip_prefix("-s").filter(|v| !v.is_empty()) {
                    ("PODIO_SCOPE", v.trim_start_matches('=').to_string(), 1)
                } else {
                    break;
                }
            }
        };
        globals.push((var, value));
        i += used;
    }
    Some((globals, &args[i..]))
}

fn is_self(engine: &Path) -> bool {
    let resolved = if engine.components().count() > 1 {
        Some(engine.to_path_buf())
    } else {
        std::env::var_os("PATH").and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join(engine))
                .find(|c| c.is_file())
        })
    };
    match (
        resolved.and_then(|r| r.canonicalize().ok()),
        std::env::current_exe().and_then(|e| e.canonicalize()),
    ) {
        (Some(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn leading_globals_become_variables() {
        let args = os(&[
            "--scope",
            "x",
            "--as=domain/a",
            "-sy",
            "thread",
            "set",
            "--as",
            "z",
        ]);
        let (g, rest) = split_globals(&args).unwrap();
        assert_eq!(
            g,
            vec![
                ("PODIO_SCOPE", "x".to_string()),
                ("PODIO_ACTOR", "domain/a".to_string()),
                ("PODIO_SCOPE", "y".to_string())
            ]
        );
        assert_eq!(rest, &os(&["thread", "set", "--as", "z"])[..]);
    }

    #[test]
    fn unported_card_forms_are_handed_off() {
        assert!(unported_form(&os(&[
            "todo", "add", "t", "--apply", "r", "b", "p"
        ])));
        assert!(unported_form(&os(&["todo", "add", "t", "--accept=x"])));
        assert!(!unported_form(&os(&["todo", "add", "t"])));
        assert!(!unported_form(&os(&["todo", "list"])));
        assert!(unported_form(&os(&[
            "thread",
            "retire-stewards",
            "--dry-run"
        ])));
        assert!(!unported_form(&os(&["thread", "list"])));
        assert!(!unported_form(&os(&["prove", "--", "cargo", "test"])));
    }

    #[test]
    fn config_forms_split_between_the_engines() {
        for old in [
            &["config"][..],
            &["config", "title=x"],
            &["config", "a=1", "b=2"],
        ] {
            assert!(
                unported_form(&os(old)),
                "{old:?} stays with the running engine"
            );
        }
        for new in [
            &["config", "--defaults"][..],
            &["config", "get", "audit.level"],
            &["config", "set", "audit.sample", "5"],
            &["config", "--repo", "o/r", "get", "audit.level"],
            &["config", "--repo=o/r", "get", "audit.level"],
        ] {
            assert!(!unported_form(&os(new)), "{new:?} is this engine's");
        }
    }

    #[test]
    fn brief_is_never_handed_off() {
        use clap::CommandFactory;
        let known = crate::Cli::command();
        assert_eq!(is_unknown(&known, &os(&["brief", "todo:1"])), Some(false));
        assert_eq!(is_unknown(&known, &os(&["brief", "--policy"])), Some(false));
    }

    #[test]
    fn the_thread_runtime_commands_are_never_handed_off() {
        use clap::CommandFactory;
        let known = crate::Cli::command();
        for args in [
            &["prompt", "domain", "--vars", "v.json"][..],
            &["prompt-hook"],
            &["guard-hook"],
            &["guard", "report", "--since", "2026-12-01"],
        ] {
            assert_eq!(is_unknown(&known, &os(args)), Some(false), "{args:?}");
        }
    }

    #[test]
    fn a_global_missing_its_value_hands_nothing_off() {
        assert!(split_globals(&os(&["--scope"])).is_none());
    }
}
