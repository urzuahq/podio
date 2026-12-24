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

/// One `helper` line of a config, in file order, and the URLs it is for.
struct Entry {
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
fn helpers<'a>(entries: &'a [Entry], url: &Url) -> Vec<&'a str> {
    let under = |path: &str| {
        path.is_empty()
            || url
                .path
                .strip_prefix(path)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let mut out: Vec<&str> = Vec::new();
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
            out.push(&e.helper);
        }
    }
    out
}

/// `git config --null --get-regexp`'s answer: each key, a line break and its value.
fn entries(out: &str) -> Vec<Entry> {
    out.split('\0')
        .filter(|e| !e.is_empty())
        .filter_map(|e| {
            let (key, helper) = e.split_once('\n').unwrap_or((e, "(no value)"));
            let section = key.strip_prefix("credential.")?.strip_suffix("helper")?;
            let url = match section.strip_suffix('.') {
                Some(s) => Some(covers(s)?),
                None => None,
            };
            Some(Entry {
                url,
                helper: helper.to_string(),
            })
        })
        .collect()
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

/// What is wrong with the helpers `out` lists, if anything.
fn wrong(out: &str, expected: &str) -> Option<String> {
    let entries = entries(out);
    let mut urls = vec![Url {
        user: None,
        path: String::new(),
    }];
    for u in entries.iter().filter_map(|e| e.url.as_ref()) {
        if !urls.contains(u) {
            urls.push(u.clone());
        }
    }
    urls.iter().find_map(|u| {
        let found = helpers(&entries, u);
        let other = found.iter().find(|h| **h != expected);
        match other {
            Some(h) => Some(format!("asks {}", named(h))),
            None if found.is_empty() => Some("asks no credential helper".into()),
            None => None,
        }
    })
}

fn same(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
}

/// The check's name and, when it fails, the fix; None when nothing is set up to check, or this
/// shell's git doesn't use the agents' config. The helper itself is never run.
pub(super) fn check(sys: &dyn Sys, setting: &str) -> Option<(String, Option<String>)> {
    let (file, expected) = parse(setting)?;
    let used = std::env::var_os("GIT_CONFIG_GLOBAL").map(PathBuf::from)?;
    if !same(&used, file) {
        return None;
    }
    let shown = file.display();
    let name = format!("git in {shown} pushes to github.com with the agents' own login");
    let path = file.to_string_lossy();
    let ran = sys.run(&Call::new(&[
        "git",
        "config",
        "--file",
        &path,
        "--includes",
        "--null",
        "--get-regexp",
        r"^credential\.(.*\.)?helper$",
    ]));
    // git answers 1 when no key matches.
    let problem = match ran {
        Ok(r) if r.ok() || r.code == Some(1) && file.is_file() => wrong(&r.stdout, expected),
        _ => return Some((name, Some(format!("git can't read {shown}")))),
    };
    let fix = problem.map(|p| {
        format!(
            "for github.com {shown} {p}, not only {}: leave one [credential \"https://github.com\"] section there, with an empty `helper =` line and then the agents' helper (`podio security show`, {SETTING}), and never run `gh auth setup-git` while GIT_CONFIG_GLOBAL names this file",
            named(expected)
        )
    });
    Some((name, fix))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = "/opt/agents/git-credential-app";
    const GH: &str = "!/usr/bin/gh auth git-credential";

    /// git's answer for these sections and helpers.
    fn out(lines: &[(&str, &str)]) -> String {
        lines
            .iter()
            .map(|(url, h)| match *url {
                "" => format!("credential.helper\n{h}\0"),
                url => format!("credential.{url}.helper\n{h}\0"),
            })
            .collect()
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
            assert_eq!(wrong(&out(&lines), OURS), None, "{lines:?}");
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
            let why = wrong(&out(&lines), OURS).unwrap_or_default();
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
