//! Whether git, run by agents, still pushes to github.com with their own login. Agents share a git
//! config (`GIT_CONFIG_GLOBAL`) whose credential helper answers for the identity they act as, and a
//! tool that sets up git for the person can put its own helper there unnoticed.

use std::path::{Path, PathBuf};

use super::exec::{Call, Sys};
use crate::outside::quote;

/// The setting that names the agents' git config and the helper it should have.
pub(super) const SETTING: &str = "agent_git";

/// `SETTING`'s value: the config file, then the helper as git's config names it.
pub(super) fn parse(v: &str) -> Option<(&Path, &str)> {
    let (file, helper) = v.trim().split_once(char::is_whitespace)?;
    let helper = helper.trim();
    (file.starts_with('/') && !helper.is_empty()).then_some((Path::new(file), helper))
}

/// One `helper` line, in the order git reads its configs, and the URLs it is for.
struct Entry {
    /// Where git read it: `file:<path>`, or `command line:` for one from the environment.
    origin: String,
    /// None for every URL.
    url: Option<Url>,
    helper: String,
}

/// What a `credential.<url>` section says beyond its host.
#[derive(Clone, PartialEq, Eq)]
struct Url {
    user: Option<String>,
    path: String,
}

/// The section `s` as far as it covers `https://github.com`; None when it doesn't. A section may
/// leave the scheme or the host out, and `*` stands for one part of a host.
fn covers(s: &str) -> Option<Url> {
    let rest = match s.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
        Some(_) => return None,
        None => s,
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (user, host) = match host.rsplit_once('@') {
        Some((u, h)) => (Some(u.split(':').next().unwrap_or(u).to_string()), h),
        None => (None, host),
    };
    let host = host.strip_suffix(":443").unwrap_or(host);
    let parts: Vec<&str> = host.split('.').collect();
    let is = |p: &str, want: &str| p == "*" || p.eq_ignore_ascii_case(want);
    let github = matches!(parts[..], [a, b] if is(a, "github") && is(b, "com"));
    (host.is_empty() || github).then(|| Url {
        user,
        path: path.trim_end_matches('/').to_string(),
    })
}

/// The helpers git asks for a URL under github.com: every line that covers it, in order, where an
/// empty one starts the list again.
fn helpers<'a>(entries: &'a [Entry], url: &Url) -> Vec<&'a Entry> {
    let under = |path: &str| {
        path.is_empty()
            || url
                .path
                .strip_prefix(path)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let mut out: Vec<&Entry> = Vec::new();
    for e in entries {
        let ours = e
            .url
            .as_ref()
            .is_none_or(|u| (u.user.is_none() || u.user == url.user) && under(&u.path));
        if !ours {
            continue;
        }
        if e.helper.is_empty() {
            out.clear();
        } else {
            out.push(e);
        }
    }
    out
}

/// `git config --show-origin --null --get-regexp`'s answer: each origin, then its key, a line break
/// and its value.
fn entries(out: &str) -> Vec<Entry> {
    let mut fields = out.split('\0');
    let mut all = Vec::new();
    while let (Some(origin), Some(line)) = (fields.next(), fields.next()) {
        let (key, helper) = line.split_once('\n').unwrap_or((line, "(no value)"));
        let section = key.strip_prefix("credential.");
        let Some(section) = section.and_then(|k| k.strip_suffix("helper")) else {
            continue;
        };
        let url = match section.strip_suffix('.').map(covers) {
            None => None,
            Some(Some(url)) => Some(url),
            Some(None) => continue,
        };
        all.push(Entry {
            origin: origin.to_string(),
            url,
            helper: helper.to_string(),
        });
    }
    all
}

/// A helper as a report names it: its program alone, since a command line can hold a secret.
fn named(helper: &str) -> String {
    let mut words = helper.split_whitespace();
    let program = words.next().unwrap_or_default();
    let gh = Path::new(program.trim_start_matches('!'))
        .file_name()
        .is_some_and(|f| f == "gh");
    let rest: Vec<&str> = words.collect();
    let plain = |c: char| c.is_ascii_alphanumeric() || "!/._~-".contains(c);
    if !program.chars().all(plain) {
        "a shell command".into()
    } else if rest.is_empty() || gh && rest == ["auth", "git-credential"] {
        quote(helper)
    } else {
        format!("{} with arguments", quote(program))
    }
}

/// What is wrong with the helpers `out` lists for the agents' config `file`, and what to do; None
/// when git asks `expected` alone.
fn wrong(out: &str, file: &Path, expected: &str) -> Option<String> {
    let entries = entries(out);
    let ours = format!("file:{}", file.display());
    let mut urls = vec![Url {
        user: None,
        path: String::new(),
    }];
    for u in entries.iter().filter_map(|e| e.url.as_ref()) {
        if !urls.contains(u) {
            urls.push(u.clone());
        }
    }
    let shown = file.display();
    let section = format!(
        "leave one [credential \"https://github.com\"] section in {shown}, with an empty `helper =` line and then the agents' helper (`podio security show`, {SETTING})"
    );
    urls.iter().find_map(|u| {
        let found = helpers(&entries, u);
        let Some(other) = found.iter().find(|e| e.helper != expected) else {
            return found.is_empty().then(|| {
                format!("for github.com git asks no credential helper: {section}")
            });
        };
        let asks = format!(
            "for github.com git asks {}, not only {}",
            named(&other.helper),
            named(expected)
        );
        let place = |e: &Entry| entries.iter().position(|x| std::ptr::eq(x, e));
        let first = entries.iter().find(|e| e.origin == ours).and_then(place);
        Some(match other.origin.strip_prefix("file:") {
            Some(_) if other.origin == ours => format!(
                "{asks}; it is in {shown}: {section}, and never run `gh auth setup-git` while GIT_CONFIG_GLOBAL names this file"
            ),
            // git reads it before the agents' lines, so an empty one there drops it.
            Some(from) if first.is_none_or(|f| place(other) < Some(f)) => {
                format!("{asks}; it is in {from}: {section}, which shuts it out")
            }
            Some(from) => format!("{asks}; it is in {from}, which git reads after: remove it there"),
            None => format!(
                "{asks}; it comes from this shell's GIT_CONFIG_COUNT or GIT_CONFIG_PARAMETERS: unset them"
            ),
        })
    })
}

fn same(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
}

/// Whether this shell's git reads the agents' config `file`.
fn in_use(file: &Path) -> bool {
    std::env::var_os("GIT_CONFIG_GLOBAL").is_some_and(|used| same(Path::new(&used), file))
}

/// What to say when the setting is there and this shell's git doesn't use the agents' config, so
/// `check` has nothing to look at.
pub(super) fn unchecked(setting: &str) -> Option<String> {
    let (file, _) = parse(setting).filter(|(file, _)| !in_use(file))?;
    let shown = file.display();
    Some(format!(
        "the agents' git login wasn't checked, since GIT_CONFIG_GLOBAL isn't {shown} in this shell: GIT_CONFIG_GLOBAL={shown} podio doctor"
    ))
}

/// The check's name and, when it fails, the fix; None when nothing is set up to check, or this
/// shell's git doesn't use the agents' config. The helper itself is never run.
pub(super) fn check(sys: &dyn Sys, setting: &str) -> Option<(String, Option<String>)> {
    let (file, expected) = parse(setting)?;
    if !in_use(file) {
        return None;
    }
    let used = std::env::var_os("GIT_CONFIG_GLOBAL").map(PathBuf::from)?;
    let shown = file.display();
    let name = format!("git in {shown} pushes to github.com with the agents' own login");
    // What git itself would read, but for a repo's own config: the one this runs in isn't the one
    // agents push from. `GIT_CONFIG` changes what `git config` reads, and no other command.
    let ran = sys.run(&Call::new(&[
        "env",
        "-u",
        "GIT_CONFIG",
        "git",
        "--git-dir=/dev/null",
        "config",
        "--show-origin",
        "--null",
        "--get-regexp",
        r"^credential\.(.*\.)?helper$",
    ]));
    // git passes over a global config that isn't there, and answers 1 when no key matches.
    let readable = std::fs::File::open(&used).is_ok() && used.is_file();
    let fix = match ran {
        Ok(r) if readable && (r.ok() || r.code == Some(1)) => wrong(&r.stdout, &used, expected),
        Ok(r) if readable => Some(format!(
            "git can't read its config: {}",
            quote(r.stderr.trim())
        )),
        _ => Some(format!("git can't read {shown}")),
    };
    Some((name, fix))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = "/opt/agents/git-credential-app";
    const GH: &str = "!/usr/bin/gh auth git-credential";

    const FILE: &str = "/a/gitconfig";

    /// git's answer for these sections and helpers, read from `origin`.
    fn from(origin: &str, lines: &[(&str, &str)]) -> String {
        lines
            .iter()
            .map(|(url, h)| match *url {
                "" => format!("{origin}\0credential.helper\n{h}\0"),
                url => format!("{origin}\0credential.{url}.helper\n{h}\0"),
            })
            .collect()
    }

    fn wrong_in_file(lines: &[(&str, &str)]) -> Option<String> {
        wrong(&from("file:/a/gitconfig", lines), Path::new(FILE), OURS)
    }

    #[test]
    fn the_fix_fits_where_the_other_helper_comes_from() {
        let hub = "https://github.com";
        let (sys, other) = ("file:/etc/gitconfig", "file:/a/more");
        let ours = from("file:/a/gitconfig", &[(hub, OURS)]);
        let reset = from("file:/a/gitconfig", &[(hub, ""), (hub, OURS)]);
        let store = |origin| from(origin, &[("", "store")]);
        let of = |out: String| wrong(&out, Path::new(FILE), OURS);
        assert_eq!(
            of([store(sys).as_str(), &reset].concat()),
            None,
            "the empty line shuts it out"
        );
        for (out, says) in [
            (
                [store(sys).as_str(), &ours].concat(),
                vec!["/etc/gitconfig", "shuts it out"],
            ),
            (
                [ours.as_str(), &store(other)].concat(),
                vec!["/a/more", "remove it there"],
            ),
            (
                [reset.as_str(), &store("command line:")].concat(),
                vec!["GIT_CONFIG_COUNT"],
            ),
            (
                [reset.as_str(), &store("file:/a/gitconfig")].concat(),
                vec!["it is in /a/gitconfig", "setup-git"],
            ),
            (store(sys), vec!["/etc/gitconfig", "shuts it out"]),
        ] {
            let why = of(out).unwrap();
            assert!(says.iter().all(|w| why.contains(w)), "{says:?}: {why}");
        }
    }

    #[test]
    fn only_the_expected_helper_may_answer_for_github() {
        let hub = "https://github.com";
        for lines in [
            vec![(hub, OURS)],
            vec![(hub, ""), (hub, OURS)],
            vec![("", "store"), (hub, ""), (hub, OURS)],
            vec![(hub, OURS), ("https://gist.github.com", GH)],
            vec![("https://*.github.com", GH), (hub, OURS)],
            vec![("https://example.com", "store"), ("", OURS)],
            vec![("github.com", OURS)],
        ] {
            assert_eq!(wrong_in_file(&lines), None, "{lines:?}");
        }
        for (lines, says) in [
            (vec![(hub, ""), (hub, GH)], "gh auth git-credential"),
            (vec![(hub, OURS), (hub, GH)], "gh auth git-credential"),
            (vec![(hub, GH), (hub, OURS)], "gh auth git-credential"),
            (vec![("", "store"), (hub, OURS)], "store"),
            (vec![(hub, OURS), ("", GH)], "gh auth git-credential"),
            (vec![(hub, OURS), ("https://*.com", "store")], "store"),
            (
                vec![(hub, OURS), ("https://github.com/acme", "store")],
                "store",
            ),
            (vec![(hub, OURS), ("https://", "store")], "store"),
            (
                vec![(hub, OURS), ("https://me@github.com", "store")],
                "store",
            ),
            (vec![(hub, OURS), (hub, "")], "no credential helper"),
            (
                vec![("https://gist.github.com", OURS)],
                "no credential helper",
            ),
            (vec![], "no credential helper"),
        ] {
            let why = wrong_in_file(&lines).unwrap_or_default();
            assert!(why.contains(says), "{lines:?}: {why}");
        }
    }

    #[test]
    fn a_report_never_shows_what_a_helper_is_given() {
        for h in [
            "!f() { echo password=hunter2; }; f",
            "/opt/helper --token hunter2",
            "!token=hunter2 helper",
        ] {
            assert!(!named(h).contains("hunter2"), "{}", named(h));
        }
        assert_eq!(named(GH), format!("\"{GH}\""));
    }

    #[test]
    fn the_setting_is_a_file_and_a_helper() {
        assert_eq!(
            parse("/a/gitconfig /b/helper x"),
            Some((Path::new("/a/gitconfig"), "/b/helper x"))
        );
        for v in ["", "/a/gitconfig", "gitconfig /b/helper", "/a/gitconfig  "] {
            assert_eq!(parse(v), None, "{v:?}");
        }
    }
}
