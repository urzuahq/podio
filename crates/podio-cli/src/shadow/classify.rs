//! Which invocations `podio shadow` may also run on the candidate engine: only forms that read the
//! store and nothing else. Anything not listed here, or not matching a listed form exactly, is
//! treated as a write and never shadowed.

use std::ffi::OsString;

/// One read-only form: its positional words (`*` is any one value), the flags it needs and the
/// flags that make it something else.
struct Form {
    key: &'static str,
    words: &'static [&'static str],
    optional: usize,
    require_any: &'static [&'static str],
    forbid: &'static [&'static str],
}

const fn form(key: &'static str, words: &'static [&'static str]) -> Form {
    Form {
        key,
        words,
        optional: 0,
        require_any: &[],
        forbid: &[],
    }
}

/// Every shadowed form. Excluded on purpose: `brief` without `--policy` (records the brief),
/// bare `config` and `policy` (both rewrite meta), `inbox` without `--peek`/`--status` (marks read),
/// `page cards` without `--no-github` and anything with `--repo`/`--github`/`--pr` (GitHub calls
/// are counted to a file), `hosts` and `doctor` (reach other machines), and everything that adds,
/// sets, sends, merges, pushes, launches, builds or relays.
const FORMS: &[Form] = &[
    form("thread list", &["thread", "list"]),
    form("pr list", &["pr", "list"]),
    form("decision list", &["decision", "list"]),
    form("todo list", &["todo", "list"]),
    form("risk list", &["risk", "list"]),
    form("deploy list", &["deploy", "list"]),
    Form {
        require_any: &["--no-github"],
        ..form("page cards", &["page", "cards"])
    },
    Form {
        require_any: &["--policy"],
        ..form("brief --policy", &["brief"])
    },
    form("log", &["log"]),
    form("digest", &["digest"]),
    form("gh-usage", &["gh-usage"]),
    form("waiting", &["waiting"]),
    form("owed", &["owed"]),
    form("undelivered", &["undelivered"]),
    form("messages list", &["messages", "list"]),
    Form {
        optional: 1,
        require_any: &["--peek", "--status"],
        ..form("inbox --peek", &["inbox", "*"])
    },
    Form {
        forbid: &["--pr"],
        ..form("learn", &["learn", "*"])
    },
    Form {
        optional: 1,
        ..form("spend report", &["spend", "report", "*"])
    },
    Form {
        forbid: &["--pr"],
        ..form("proof", &["proof", "*"])
    },
    form("receipt show", &["receipt", "show", "*"]),
    Form {
        optional: 1,
        ..form("audit-history", &["audit-history", "*"])
    },
    form("guard report", &["guard", "report"]),
    form("prompt", &["prompt", "*"]),
    form("placeholders", &["placeholders", "*"]),
    form("security show", &["security", "show"]),
    Form {
        forbid: &["--repo"],
        ..form("config get", &["config", "get", "*"])
    },
    Form {
        require_any: &["--defaults"],
        forbid: &["--repo"],
        ..form("config --defaults", &["config"])
    },
    form("task check", &["task", "check", "*"]),
    form("task redact", &["task", "redact", "*"]),
    form("task show", &["task", "show", "*"]),
    form("verify", &["verify", "*"]),
];

/// Options that take a value as the next argument, so it isn't read as a positional word.
const VALUED: &[&str] = &[
    "--scope",
    "-s",
    "--as",
    "--since",
    "--kind",
    "--actor",
    "--domain",
    "--limit",
    "--width",
    "--days",
    "--topic",
    "--pr",
    "--hours",
    "--at",
    "--what",
    "--session",
    "--port",
    "--why",
    "--vars",
    "--checkout",
    "--repo",
];

/// Stdin, help and version never shadow: the first because the primary consumes it, the others
/// because their text differs between engines by design.
fn disqualifies(arg: &str) -> bool {
    matches!(arg, "-" | "-h" | "--help" | "-V" | "--version")
        || (arg.starts_with("--") && arg.ends_with("=-"))
}

fn flag_name(arg: &str) -> &str {
    arg.split_once('=').map_or(arg, |(name, _)| name)
}

/// The form's key when this invocation is a read-only form, else None.
pub(crate) fn read_only(args: &[OsString]) -> Option<&'static str> {
    let args: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    if args.iter().any(|a| disqualifies(a)) {
        return None;
    }
    let mut words = Vec::new();
    let mut flags = Vec::new();
    let mut i = 0;
    while let Some(&a) = args.get(i) {
        if a == "--" {
            words.extend(&args[i + 1..]);
            break;
        }
        if a.starts_with('-') && a.len() > 1 {
            let name = flag_name(a);
            flags.push(name);
            if name == a && VALUED.contains(&a) {
                i += 1;
            }
        } else {
            words.push(a);
        }
        i += 1;
    }
    FORMS
        .iter()
        .find_map(|f| f.matches(&words, &flags).then_some(f.key))
}

impl Form {
    fn matches(&self, words: &[&str], flags: &[&str]) -> bool {
        let fits_len = (self.words.len() - self.optional..=self.words.len()).contains(&words.len());
        fits_len
            && self
                .words
                .iter()
                .zip(words)
                .all(|(want, got)| *want == "*" || want == got)
            && (self.require_any.is_empty() || self.require_any.iter().any(|r| flags.contains(r)))
            && !self.forbid.iter().any(|f| flags.contains(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(line: &str) -> Option<&'static str> {
        let args: Vec<OsString> = line.split_whitespace().map(OsString::from).collect();
        read_only(&args)
    }

    #[test]
    fn listed_reads_are_shadowed() {
        for (line, key) in [
            ("thread list", "thread list"),
            ("--scope urzuahq thread list", "thread list"),
            ("-s urzuahq --as domain/x todo list --all", "todo list"),
            ("page cards --no-github", "page cards"),
            (
                "page cards --no-github --at 2026-01-01T00:00:00Z",
                "page cards",
            ),
            ("brief --policy", "brief --policy"),
            ("inbox --peek", "inbox --peek"),
            ("inbox 12 --peek", "inbox --peek"),
            ("inbox --status", "inbox --peek"),
            ("learn web", "learn"),
            ("learn web --topic ci --json", "learn"),
            ("spend report", "spend report"),
            ("spend report web", "spend report"),
            ("log --kind merge. --limit 5", "log"),
            ("waiting --line --json", "waiting"),
            ("config get report.github", "config get"),
            ("config --defaults", "config --defaults"),
            ("prompt domain --vars vars.json", "prompt"),
            ("verify r.json --pr o/r@abc --checkout .", "verify"),
        ] {
            assert_eq!(classify(line), Some(key), "{line}");
        }
    }

    /// Hand-picked writes, including each read form's near neighbours.
    #[test]
    fn writes_and_lookalikes_are_never_shadowed() {
        for line in [
            "",
            "thread add web",
            "thread set web state=blocked",
            "thread list extra",
            "thread retire-stewards",
            "pr add https://github.com/o/r/pull/1",
            "decision answer 3 yes",
            "todo done 4",
            "page cards",
            "page passkeys",
            "brief",
            "brief todo:3",
            "brief --force",
            "brief config --freshness 1h",
            "inbox",
            "inbox --all",
            "inbox 12",
            "learn web some lesson",
            "learn web --pr https://github.com/o/r/pull/1",
            "spend add web 3",
            "spend measure --measured",
            "spend report web 3 extra",
            "proof r_1 --pr o/r@abc",
            "receipt-add -",
            "settle -",
            "prompt domain --vars -",
            "prompt domain --vars=-",
            "task check -",
            "task status t1",
            "task dispatch t.json",
            "task collect t1",
            "config",
            "config report.github=true",
            "config set report.github true",
            "config get report.github --repo o/r",
            "config get report.github --repo=o/r",
            "config --defaults --repo o/r",
            "policy",
            "policy --confirm",
            "security set k v",
            "status write urzuahq -",
            "hosts",
            "doctor",
            "kit push",
            "build",
            "pull",
            "send web hello",
            "replied 3",
            "delivered 3",
            "resend 3",
            "note hi",
            "headline hi",
            "ready https://github.com/o/r/pull/1",
            "gate run https://github.com/o/r/pull/1@abc",
            "gate status https://github.com/o/r/pull/1@abc",
            "relay install host",
            "relay-send thread list",
            "spool-serve",
            "guard-hook",
            "prompt-hook",
            "launch domain web",
            "prove -- true",
            "audit r_1",
            "thread list --help",
            "--version",
            "help thread",
        ] {
            assert_eq!(classify(line), None, "{line:?} was classified read-only");
        }
    }

    fn walk(cmd: &clap::Command, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
        for s in cmd.get_subcommands().filter(|s| s.get_name() != "help") {
            path.push(s.get_name().to_string());
            out.push(path.clone());
            walk(s, path, out);
            path.pop();
        }
    }

    /// Every subcommand the CLI has, with up to three placeholder positionals and with each of
    /// its own flags, classifies only as a listed form; the forms a write can reach are none.
    #[test]
    fn no_cli_command_outside_the_list_is_shadowed() {
        use clap::CommandFactory;
        let mut paths = vec![];
        walk(&crate::Cli::command(), &mut vec![], &mut paths);
        assert!(paths.len() > 60, "the walk found the CLI's commands");
        let reads: Vec<&str> = FORMS.iter().map(|f| f.words[0]).collect();
        let root = crate::Cli::command();
        for path in paths {
            let mut cmd = &root;
            for p in &path {
                cmd = cmd.find_subcommand(p).expect("walked");
            }
            let flags: Vec<String> = cmd
                .get_arguments()
                .filter_map(|a| a.get_long().map(|l| format!("--{l}")))
                .collect();
            for extra in 0..=3 {
                let mut base = path.clone();
                base.extend((0..extra).map(|n| format!("x{n}")));
                let mut variants = vec![base.clone()];
                for f in &flags {
                    let mut v = base.clone();
                    v.push(f.clone());
                    variants.push(v);
                }
                for v in variants {
                    let args: Vec<OsString> = v.iter().map(OsString::from).collect();
                    let Some(key) = read_only(&args) else {
                        continue;
                    };
                    let form = FORMS.iter().find(|f| f.key == key).expect("a listed key");
                    assert_eq!(form.words[0], path[0], "{v:?} matched {key}");
                    if let Some(sub) = form.words.get(1).filter(|w| **w != "*") {
                        assert_eq!(
                            path.get(1).map(String::as_str),
                            Some(*sub),
                            "{v:?} matched {key}"
                        );
                    }
                    assert!(
                        !WRITE_SUBCOMMANDS.contains(&path.get(1).map_or("", String::as_str)),
                        "{v:?} is a write but matched {key}"
                    );
                    assert!(reads.contains(&path[0].as_str()), "{v:?}");
                }
            }
        }
    }

    const WRITE_SUBCOMMANDS: &[&str] = &[
        "add",
        "set",
        "rm",
        "retire-stewards",
        "user-class",
        "observe-off",
        "answer",
        "close",
        "done",
        "skip",
        "note",
        "request",
        "dispatch",
        "status",
        "collect",
        "confirm",
        "cancel",
        "install",
    ];
}
