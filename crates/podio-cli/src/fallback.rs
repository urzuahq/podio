use std::ffi::OsString;

/// Hands a command this binary doesn't know to the engine named by `PODIO_FALLBACK`, so
/// commands move to this engine one at a time. Returns only when there is nothing to hand off.
pub fn maybe_exec(known: &clap::Command) -> Option<std::io::Error> {
    let args: Vec<OsString> = std::env::args_os().collect();
    let first = args.get(1)?.to_str()?;
    if first.starts_with('-') || known.find_subcommand(first).is_some() || first == "help" {
        return None;
    }
    let engine = std::env::var_os("PODIO_FALLBACK").filter(|e| !e.is_empty())?;
    let mut cmd = std::process::Command::new(engine);
    cmd.args(&args[1..]);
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
