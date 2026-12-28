//! GitHub's rate limits as podio meets them: a refusal is told apart from any other failure, the
//! token it hit is left alone until GitHub says it may be used again (kept in a file every podio
//! process on the machine reads), and writes go out one at a time with a gap between them.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use serde_json::{json, Map, Value};

use super::clock;

const BACKOFF_FIRST: i64 = 60;
const BACKOFF_MAX: i64 = 3600;
const MARK: &str = "GitHub rate limit";

fn ci(p: &str) -> Regex {
    RegexBuilder::new(p)
        .case_insensitive(true)
        .multi_line(true)
        .build()
        .expect("pattern compiles")
}

static PRIMARY: LazyLock<Regex> = LazyLock::new(|| ci(r"API rate limit (?:already )?exceeded"));
/// A spent budget is a refusal only at these statuses: any answer may use up the last request.
static REFUSED: LazyLock<Regex> = LazyLock::new(|| ci(r"^HTTP/[0-9.]+ (?:403|429)\b"));
static SPENT: LazyLock<Regex> = LazyLock::new(|| ci(r"^x-ratelimit-remaining:\s*0\s*$"));
static SECONDARY: LazyLock<Regex> = LazyLock::new(|| {
    ci(r"secondary rate limit|abuse detection mechanism|was submitted too quickly")
});
static TOO_MANY: LazyLock<Regex> =
    LazyLock::new(|| ci(r"\bHTTP 429\b|^HTTP/[0-9.]+ 429\b|429 Too Many Requests"));
static RETRY_AFTER: LazyLock<Regex> = LazyLock::new(|| ci(r"^retry-after:\s*([0-9]+)\s*$"));
static RESET: LazyLock<Regex> = LazyLock::new(|| ci(r"^x-ratelimit-reset:\s*([0-9]+)\s*$"));
static SKIPPED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"GitHub rate limit \((primary|secondary)\): not asked until ([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}[+-][0-9]{2}:[0-9]{2})")
        .expect("pattern compiles")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The token's hourly budget is spent: no call on it succeeds until it resets.
    Primary,
    /// GitHub throttles bursts, mostly of writes, for a while.
    Secondary,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Primary => "primary",
            Kind::Secondary => "secondary",
        }
    }
}

/// A rate-limit refusal: which limit, the earliest time to ask again (0 while unknown), and
/// GitHub's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Limited {
    pub kind: Kind,
    pub retry_at: i64,
    pub reason: String,
}

impl Limited {
    /// What a call skipped while the limit holds answers; `classify` reads it back.
    pub(crate) fn message(&self) -> String {
        format!(
            "{MARK} ({}): not asked until {}: {}",
            self.kind.name(),
            clock::iso(self.retry_at),
            self.reason
        )
    }
}

fn last_line(text: &str) -> String {
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    lines()
        .rfind(|l| l.to_lowercase().contains("rate limit"))
        .or_else(|| lines().next_back())
        .unwrap_or("rate limited")
        .chars()
        .take(200)
        .collect()
}

/// The rate limit `text` (a gh call's output, headers included with `gh api -i`, or an error
/// built from one) reports, if any. `retry_at` comes from `retry-after` or `x-ratelimit-reset`,
/// else is 0 for the caller to fill in.
pub(crate) fn classify(text: &str, now: i64) -> Option<Limited> {
    if let Some(m) = SKIPPED.captures(text) {
        let kind = if &m[1] == "primary" {
            Kind::Primary
        } else {
            Kind::Secondary
        };
        let reason = text[m.get(0).map_or(0, |x| x.end())..]
            .trim_start_matches(':')
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        return Some(Limited {
            kind,
            retry_at: clock::parse(&m[2]).unwrap_or(0),
            reason: if reason.is_empty() {
                "rate limited".into()
            } else {
                reason
            },
        });
    }
    let kind = if SECONDARY.is_match(text) {
        Kind::Secondary
    } else if PRIMARY.is_match(text) || (REFUSED.is_match(text) && SPENT.is_match(text)) {
        Kind::Primary
    } else if TOO_MANY.is_match(text) {
        Kind::Secondary
    } else {
        return None;
    };
    let header = |re: &Regex| re.captures(text).and_then(|c| c[1].parse::<i64>().ok());
    let retry_at = header(&RETRY_AFTER)
        .map(|s| now + s.max(1))
        // The reset header is the primary budget's; a secondary limit without retry-after backs off.
        .or_else(|| {
            (kind == Kind::Primary)
                .then(|| header(&RESET))
                .flatten()
                .filter(|t| *t > now)
        })
        .unwrap_or(0);
    Some(Limited {
        kind,
        retry_at,
        reason: last_line(text),
    })
}

/// Whether `text` carries the message podio writes for a rate limit it recorded, so a check name
/// or PR title that merely mentions one never counts.
pub(crate) fn names_recorded_limit(text: &str) -> bool {
    SKIPPED.is_match(text)
}

/// The rate limit a failed action's outcome carries: the message `gh_bounded` added for a limit
/// it recorded, and only while the shared file still holds that limit, so text from a PR title or
/// a check name never reads as one.
pub(crate) fn in_value(v: &Value, now: i64) -> Option<Limited> {
    in_value_with(v, now, &load())
}

fn in_value_with(v: &Value, now: i64, recorded: &Map<String, Value>) -> Option<Limited> {
    fn strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.push(s),
            Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
            Value::Object(o) => o.values().for_each(|x| strings(x, out)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    strings(v, &mut all);
    all.iter()
        .filter(|s| SKIPPED.is_match(s))
        .filter_map(|s| classify(s, now))
        .find(|l| {
            recorded
                .values()
                .any(|e| e["retry_at"].as_i64() == Some(l.retry_at) && e["kind"] == l.kind.name())
        })
}

/// Seconds to wait before the `attempt`th retry (from 0) when GitHub doesn't say: 60s doubling,
/// capped at an hour.
pub(crate) fn backoff(attempt: u32) -> i64 {
    BACKOFF_FIRST
        .saturating_mul(1_i64 << attempt.min(16))
        .min(BACKOFF_MAX)
}

/// Whether `args` asks GitHub to change something.
pub(crate) fn is_write(args: &[&str]) -> bool {
    match args {
        ["api", "graphql", rest @ ..] => rest.iter().any(|a| a.contains("mutation")),
        ["api", rest @ ..] => {
            let method = rest.iter().enumerate().find_map(|(i, a)| {
                a.strip_prefix("--method=")
                    .or_else(|| a.strip_prefix("-X").filter(|m| !m.is_empty()))
                    .or_else(|| {
                        matches!(*a, "-X" | "--method")
                            .then(|| rest.get(i + 1).copied())
                            .flatten()
                    })
            });
            match method {
                Some(m) => !m.eq_ignore_ascii_case("GET"),
                // gh api sends a POST when it is given fields or a body and no method.
                None => rest.iter().any(|a| {
                    ["-f", "-F", "--field", "--raw-field", "--input"]
                        .iter()
                        .any(|f| a == f || a.starts_with(&format!("{f}=")))
                }),
            }
        }
        ["pr", verb, ..] => matches!(
            *verb,
            "merge" | "review" | "comment" | "edit" | "close" | "reopen" | "create" | "ready"
        ),
        ["run", verb, ..] => matches!(*verb, "rerun" | "cancel"),
        ["issue", verb, ..] => matches!(*verb, "comment" | "create" | "edit" | "close"),
        _ => false,
    }
}

fn file() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".cache/podio/gh-limit.json"))
}

fn load() -> Map<String, Value> {
    file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn save(m: &Map<String, Value>) {
    let Some(f) = file() else { return };
    let Some(dir) = f.parent() else { return };
    let tmp = dir.join(format!(".gh-limit.{}.tmp", std::process::id()));
    let _ = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&tmp, Value::Object(m.clone()).to_string()))
        .and_then(|()| std::fs::rename(&tmp, &f));
}

static FILE_LOCK: Mutex<()> = Mutex::new(());

/// An exclusive `flock` on a lockfile beside the limit file, held until dropped, so every podio
/// process's load-modify-save of it is one at a time. None when it can't be opened.
fn file_lock() -> Option<std::fs::File> {
    lock_beside(&file()?)
}

/// An exclusive `flock` on `<path>.lock`, held until the returned file drops; None when it can't
/// be opened.
pub(crate) fn lock_beside(path: &std::path::Path) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))
        .ok()?;
    // SAFETY: the descriptor is open for the call; the lock is released when `lock` closes.
    (unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } == 0).then_some(lock)
}

/// Records that `token` (`user` or `app`) hit `l`, with a `retry_at` filled from `reset_at`
/// (when the primary budget resets, if known) or the backoff; returns it as kept.
pub(crate) fn record(token: &str, mut l: Limited, reset_at: Option<i64>) -> Limited {
    let _g = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _flock = file_lock();
    let now = clock::now_secs();
    let mut all = load();
    let prev = all.get(token);
    let recent = prev
        .and_then(|p| p["retry_at"].as_i64())
        .is_some_and(|t| now - t < BACKOFF_MAX);
    let attempt = if recent {
        prev.and_then(|p| p["attempt"].as_u64())
            .map_or(0, |a| u32::try_from(a + 1).unwrap_or(u32::MAX))
    } else {
        0
    };
    if l.retry_at <= now {
        l.retry_at = reset_at
            .filter(|t| *t > now && l.kind == Kind::Primary)
            .unwrap_or_else(|| now + backoff(attempt));
    }
    all.insert(
        token.to_string(),
        json!({"kind": l.kind.name(), "retry_at": l.retry_at, "at": now,
               "reason": l.reason, "attempt": attempt}),
    );
    save(&all);
    l
}

/// The limit `token` is under now, if it bars this call: a primary limit bars every call, a
/// secondary one only writes.
pub(crate) fn blocked(token: &str, write: bool) -> Option<Limited> {
    let now = clock::now_secs();
    let e = load().get(token).cloned()?;
    let retry_at = e["retry_at"].as_i64().filter(|t| *t > now)?;
    let kind = if e["kind"] == "primary" {
        Kind::Primary
    } else {
        Kind::Secondary
    };
    (kind == Kind::Primary || write).then(|| Limited {
        kind,
        retry_at,
        reason: e["reason"].as_str().unwrap_or("rate limited").to_string(),
    })
}

/// The reset time of the resources `gh api rate_limit` (which costs nothing) shows spent.
pub(crate) fn spent_reset(stdout: &str) -> Option<i64> {
    let d = serde_json::from_str::<Value>(stdout).ok()?;
    d.get("resources")?
        .as_object()?
        .values()
        .filter(|r| r["remaining"].as_i64() == Some(0))
        .filter_map(|r| r["reset"].as_i64())
        .max()
}

static PACED: AtomicBool = AtomicBool::new(false);
static GAP_MS: AtomicU64 = AtomicU64::new(0);
static LAST_WRITE: Mutex<Option<Instant>> = Mutex::new(None);

/// Paces this process's writes: one at a time, at least `secs` apart. Only the page server calls
/// it; other podio commands write unpaced.
pub(crate) fn set_write_gap(secs: u64) {
    GAP_MS.store(secs.saturating_mul(1000), Ordering::Relaxed);
    PACED.store(true, Ordering::Relaxed);
}

/// Runs `f`, a write. Once paced, it runs after every other write of this process finished and
/// the gap since the last one passed; GitHub asks for writes made serially, so a slow write holds
/// the next one.
pub(crate) fn one_write<T>(f: impl FnOnce() -> T) -> T {
    if !PACED.load(Ordering::Relaxed) {
        return f();
    }
    let mut last = LAST_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    let gap = Duration::from_millis(GAP_MS.load(Ordering::Relaxed));
    if let Some(wait) = last.and_then(|at| gap.checked_sub(at.elapsed())) {
        std::thread::sleep(wait);
    }
    let out = f();
    *last = Some(Instant::now());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn a_secondary_limit_never_waits_for_the_primary_reset() {
        let text = format!(
            "HTTP/2.0 403 Forbidden\nx-ratelimit-reset: {}\n\nYou have exceeded a secondary rate limit",
            NOW + 3000
        );
        let l = classify(&text, NOW).unwrap();
        assert_eq!(l.kind, Kind::Secondary);
        assert_eq!(l.retry_at, 0, "left to the backoff");
        let primary = format!(
            "HTTP/2.0 403 Forbidden\nx-ratelimit-remaining: 0\nx-ratelimit-reset: {}\n\nAPI rate limit exceeded",
            NOW + 3000
        );
        assert_eq!(classify(&primary, NOW).unwrap().retry_at, NOW + 3000);
    }

    #[test]
    fn only_podios_own_limit_message_names_a_recorded_limit() {
        let l = Limited {
            kind: Kind::Secondary,
            retry_at: NOW + 60,
            reason: "secondary rate limit".into(),
        };
        assert!(names_recorded_limit(&l.message()));
        assert!(!names_recorded_limit("Failing: Handle HTTP 429 (failure)"));
        assert!(!names_recorded_limit(
            "API rate limit exceeded tests (failure)"
        ));
    }

    #[test]
    fn an_outcome_reads_as_limited_only_for_a_limit_podio_recorded() {
        let l = Limited {
            kind: Kind::Primary,
            retry_at: NOW + 600,
            reason: "API rate limit exceeded".into(),
        };
        let mut recorded = Map::new();
        recorded.insert(
            "user".into(),
            json!({"kind": "primary", "retry_at": NOW + 600}),
        );
        let ours = json!({"error": format!("gh pr merge failed\n{}", l.message())});
        assert_eq!(
            in_value_with(&ours, NOW, &recorded).map(|l| l.retry_at),
            Some(NOW + 600)
        );
        assert!(in_value_with(&ours, NOW, &Map::new()).is_none());
        let title = json!({"error": "422: checks failing", "red": ["API rate limit exceeded"],
            "title": "Handle HTTP 429 and secondary rate limit"});
        assert!(in_value_with(&title, NOW, &recorded).is_none());
    }

    #[test]
    fn the_primary_limit_is_told_from_graphql_and_rest_words() {
        let l = classify(
            "GraphQL: API rate limit already exceeded for user ID 1.",
            NOW,
        )
        .unwrap();
        assert_eq!(l.kind, Kind::Primary);
        assert_eq!(l.retry_at, 0);
        let rest = "HTTP/2.0 403 Forbidden\nX-Ratelimit-Remaining: 0\nX-Ratelimit-Reset: 1800000600\n\ngh: API rate limit exceeded for user ID 1. (HTTP 403)";
        let l = classify(rest, NOW).unwrap();
        assert_eq!((l.kind, l.retry_at), (Kind::Primary, NOW + 600));
        assert!(classify("gh: Not Found (HTTP 404)", NOW).is_none());
        assert!(classify("HTTP 403: Resource not accessible by integration", NOW).is_none());
        assert!(classify("Failing: ci (failure)", NOW).is_none());
    }

    #[test]
    fn the_secondary_limit_takes_retry_after() {
        let t = "HTTP/2.0 403 Forbidden\nRetry-After: 90\n\ngh: You have exceeded a secondary rate limit. (HTTP 403)";
        let l = classify(t, NOW).unwrap();
        assert_eq!((l.kind, l.retry_at), (Kind::Secondary, NOW + 90));
        let l = classify("gh: Too many requests (HTTP 429)", NOW).unwrap();
        assert_eq!(l.kind, Kind::Secondary);
    }

    #[test]
    fn a_spent_budget_is_the_primary_limit_at_either_status() {
        for status in ["403 Forbidden", "429 Too Many Requests"] {
            let t = format!(
                "HTTP/2.0 {status}\nX-Ratelimit-Remaining: 0\nX-Ratelimit-Reset: {}\n\ngh: (HTTP {})",
                NOW + 600,
                &status[..3]
            );
            let l = classify(&t, NOW).unwrap();
            assert_eq!((l.kind, l.retry_at), (Kind::Primary, NOW + 600), "{t}");
        }
        let l = classify("gh: API rate limit exceeded for user ID 1. (HTTP 429)", NOW).unwrap();
        assert_eq!(l.kind, Kind::Primary);
        let burst = "HTTP/2.0 429 Too Many Requests\nX-Ratelimit-Remaining: 0\nRetry-After: 30\n\ngh: You have exceeded a secondary rate limit. (HTTP 429)";
        let l = classify(burst, NOW).unwrap();
        assert_eq!((l.kind, l.retry_at), (Kind::Secondary, NOW + 30));
    }

    #[test]
    fn an_answer_on_the_last_request_is_no_limit() {
        for status in [
            "404 Not Found",
            "422 Unprocessable Entity",
            "502 Bad Gateway",
        ] {
            let t = format!("HTTP/2.0 {status}\nX-Ratelimit-Remaining: 0\nX-Ratelimit-Reset: {}\n\ngh: (HTTP {})", NOW + 600, &status[..3]);
            assert_eq!(classify(&t, NOW), None, "{t}");
        }
    }

    #[test]
    fn a_write_github_calls_too_quick_is_the_secondary_limit() {
        for t in [
            "GraphQL: was submitted too quickly (addComment)",
            "gh: Validation Failed (HTTP 422)\nwas submitted too quickly",
        ] {
            assert_eq!(
                classify(t, NOW).map(|l| l.kind),
                Some(Kind::Secondary),
                "{t}"
            );
        }
    }

    #[test]
    fn a_skipped_call_reads_back_as_the_same_limit() {
        let l = Limited {
            kind: Kind::Primary,
            retry_at: NOW + 60,
            reason: "API rate limit exceeded".into(),
        };
        let wrapped = format!("not mergeable: GitHub: {}", l.message());
        assert_eq!(classify(&wrapped, NOW), Some(l));
    }

    #[test]
    fn backoff_doubles_from_a_minute_to_an_hour() {
        assert_eq!(backoff(0), 60);
        assert_eq!(backoff(1), 120);
        assert_eq!(backoff(6), 3600);
        assert_eq!(backoff(40), 3600);
    }

    #[test]
    fn writes_are_told_from_reads() {
        assert!(is_write(&["pr", "merge", "u", "--squash"]));
        assert!(is_write(&[
            "api",
            "-X",
            "POST",
            "repos/o/r/pulls/1/reviews"
        ]));
        assert!(is_write(&["run", "rerun", "1"]));
        assert!(!is_write(&["pr", "view", "u"]));
        assert!(!is_write(&["api", "graphql", "-f", "query=query { a }"]));
        assert!(is_write(&["api", "graphql", "-f", "query=mutation { a }"]));
        assert!(!is_write(&["api", "rate_limit"]));
        assert!(is_write(&[
            "api",
            "repos/o/r/issues/1/comments",
            "-f",
            "body=x"
        ]));
        assert!(is_write(&[
            "api",
            "repos/o/r/pulls/1/merge",
            "--input",
            "-"
        ]));
        assert!(is_write(&["api", "-XPUT", "repos/o/r/pulls/1/merge"]));
        assert!(is_write(&[
            "api",
            "--method=DELETE",
            "repos/o/r/git/refs/x"
        ]));
        assert!(!is_write(&[
            "api",
            "-X",
            "GET",
            "search/issues",
            "-f",
            "q=x"
        ]));
        assert!(!is_write(&[
            "api",
            "--method=get",
            "search/issues",
            "-F",
            "q=x"
        ]));
    }

    #[test]
    fn spent_reset_is_the_latest_reset_of_a_spent_resource() {
        let s = r#"{"resources": {"core": {"remaining": 10, "reset": 5},
                    "graphql": {"remaining": 0, "reset": 1800000900}}}"#;
        assert_eq!(spent_reset(s), Some(1_800_000_900));
        assert_eq!(spent_reset("{}"), None);
    }

    #[test]
    fn paced_writes_go_one_at_a_time_with_the_gap_between() {
        GAP_MS.store(150, Ordering::Relaxed);
        PACED.store(true, Ordering::Relaxed);
        let stamps = std::sync::Arc::new(Mutex::new(Vec::new()));
        let hs: Vec<_> = (0..3)
            .map(|_| {
                let s = std::sync::Arc::clone(&stamps);
                std::thread::spawn(move || {
                    one_write(|| {
                        s.lock().unwrap().push(Instant::now());
                    });
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let mut v = stamps.lock().unwrap().clone();
        v.sort();
        for w in v.windows(2) {
            assert!(
                w[1] - w[0] >= Duration::from_millis(140),
                "{:?}",
                w[1] - w[0]
            );
        }
        PACED.store(false, Ordering::Relaxed);
        GAP_MS.store(0, Ordering::Relaxed);
    }
}
