use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

mod report;

pub(crate) use report::Action;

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
    log_handoff(&globals, rest);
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

/// Clap's `fallback` command: `report` sums up this machine's fallback log.
#[derive(clap::Subcommand)]
pub(crate) enum Cmd {
    /// How often this machine handed a command to `PODIO_FALLBACK`, and how many whole days since the last time.
    Fallback {
        #[command(subcommand)]
        action: Action,
    },
}

pub(crate) fn run(cmd: Cmd) -> std::process::ExitCode {
    match cmd {
        Cmd::Fallback { action } => report::run(&action),
    }
}

/// Longest a logged word may be, so a line stays far below `PIPE_BUF` and one `write` never interleaves.
const WORD_MAX: usize = 64;

fn word(s: &str) -> String {
    s.chars().take(WORD_MAX).collect()
}

/// A command word as logged: an unknown command's words can be free text, so anything that isn't
/// shaped like a subcommand name is logged as `?`.
fn command_word(s: &str) -> String {
    let named = !s.is_empty()
        && s.len() <= WORD_MAX
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if named {
        s.to_string()
    } else {
        "?".to_string()
    }
}

/// Appends one line to the fallback log. Records the command and its subcommand, never the other
/// arguments, which can carry message text. Any failure is ignored: a hand-off never waits on it.
fn log_handoff(globals: &Globals, rest: &[OsString]) {
    let Some(path) = crate::paths::fallback_log() else {
        return;
    };
    let last = |var: &str| {
        globals
            .iter()
            .rev()
            .find(|(v, _)| *v == var)
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var(var).ok().filter(|v| !v.is_empty()))
            .map(|v| word(&v))
    };
    let words: Vec<&str> = rest.iter().filter_map(|a| a.to_str()).collect();
    let sub = words
        .get(1)
        .filter(|w| !w.starts_with('-'))
        .map(|w| command_word(w));
    let line = serde_json::json!({
        "ts": crate::records::clock::iso(crate::records::clock::now_secs()),
        "scope": last("PODIO_SCOPE"),
        "actor": last("PODIO_ACTOR"),
        "command": words.first().map(|w| command_word(w)),
        "sub": sub,
        "unported": unported_form(rest),
        "pid": std::process::id(),
    });
    let _ = append(&path, &format!("{line}\n"));
}

fn append(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(dir)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(line.as_bytes())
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

/// Subcommands this engine doesn't carry out yet, as `(command, subcommand)`.
const UNPORTED: &[(&str, &str)] = &[("page", "passkeys")];

fn unported_form(args: &[OsString]) -> bool {
    let words: Vec<&str> = args.iter().filter_map(|a| a.to_str()).collect();
    UNPORTED
        .iter()
        .any(|(c, v)| words.first() == Some(c) && words.get(1) == Some(v))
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
    fn only_unported_subcommands_are_handed_off() {
        assert!(!unported_form(&os(&[
            "todo", "add", "t", "--apply", "r", "b", "p"
        ])));
        assert!(!unported_form(&os(&["todo", "set", "1", "--accept=x"])));
        assert!(!unported_form(&os(&["todo", "list"])));
        assert!(!unported_form(&os(&[
            "thread",
            "retire-stewards",
            "--dry-run"
        ])));
        assert!(!unported_form(&os(&["thread", "list"])));
        assert!(!unported_form(&os(&["prove", "--", "cargo", "test"])));
    }

    #[test]
    fn config_ready_policy_and_gh_usage_are_never_handed_off() {
        use clap::CommandFactory;
        let known = crate::Cli::command();
        for argv in [
            &["config"][..],
            &["config", "title=x"],
            &["config", "--defaults"],
            &["config", "get", "audit.level"],
            &["ready", "https://github.com/o/r/pull/1@0123456"],
            &["policy", "--confirm"],
            &["gh-usage"],
        ] {
            assert_eq!(is_unknown(&known, &os(argv)), Some(false), "{argv:?}");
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
    fn the_machine_and_page_commands_run_here() {
        use clap::CommandFactory;
        let known = crate::Cli::command();
        for cmd in [
            "hosts", "kit", "doctor", "security", "status", "launch", "build", "pull",
        ] {
            assert_eq!(is_unknown(&known, &os(&[cmd])), Some(false), "{cmd}");
        }
    }

    #[test]
    fn a_global_missing_its_value_hands_nothing_off() {
        assert!(split_globals(&os(&["--scope"])).is_none());
    }
}
