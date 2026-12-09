use std::ffi::OsString;
use std::path::Path;

pub type Globals = Vec<(&'static str, String)>;

/// Hands a command this binary doesn't know to the engine named by `PODIO_FALLBACK`, so
/// commands move to this engine one at a time. Returns only when there is nothing to hand off.
pub fn maybe_exec(known: &clap::Command) -> Option<std::io::Error> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (globals, rest) = split_globals(&args)?;
    let first = rest.first()?.to_str()?;
    if first.starts_with('-') || known.find_subcommand(first).is_some() || first == "help" {
        return None;
    }
    let engine = std::env::var_os("PODIO_FALLBACK").filter(|e| !e.is_empty())?;
    Some(exec_engine(engine, globals, rest))
}

/// Runs a command this binary has begun but not finished in the engine named by `PODIO_FALLBACK`,
/// translating leading global options as `maybe_exec` does. Returns only on failure.
pub(crate) fn hand_off_args(args: &[OsString]) -> std::io::Error {
    let Some((globals, rest)) = split_globals(args) else {
        return std::io::Error::other("a global option is missing its value");
    };
    match std::env::var_os("PODIO_FALLBACK").filter(|e| !e.is_empty()) {
        Some(engine) => exec_engine(engine, globals, rest),
        None => std::io::Error::other(
            "this command isn't built here yet; set PODIO_FALLBACK to the engine that has it",
        ),
    }
}

fn exec_engine(engine: OsString, globals: Globals, rest: &[OsString]) -> std::io::Error {
    if is_self(Path::new(&engine)) {
        return std::io::Error::other("PODIO_FALLBACK names this binary");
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
        cmd.exec()
    }
    #[cfg(not(unix))]
    {
        match cmd.status() {
            Ok(s) => std::process::exit(s.code().unwrap_or(1)),
            Err(e) => e,
        }
    }
}

/// Leading `--scope`/`-s` and `--as` options, as the variables they stand for, and the arguments
/// after them. None when an option is missing its value or isn't UTF-8.
pub fn split_globals(args: &[OsString]) -> Option<(Globals, &[OsString])> {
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
    fn a_global_missing_its_value_hands_nothing_off() {
        assert!(split_globals(&os(&["--scope"])).is_none());
    }
}
