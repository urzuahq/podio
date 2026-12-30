//! The registry of every configuration key (RFC-5 section 6): its type, default, where it can be
//! set and what it does, and the resolution order: repo config, then scope config (store meta),
//! then the default. `podio config` shows and sets them.

use std::process::ExitCode;
use std::sync::LazyLock;

use podio_state::{Actor, Error};
use regex::Regex;
use serde_json::{json, Map, Value};

use crate::records::common::out;
use crate::records::github::repo_config_text;
use crate::scope::Ctx;

const LEVELS: &[&str] = &["trust", "sample", "adaptive", "by-class", "full"];
/// `page.person` categories, in the order a todo's text is matched against them.
pub(crate) const PERSON: &[&str] = &["rulesets", "workflows", "secrets", "accept"];
const CLASS_LEVELS: &[&str] = &["trust", "sample", "adaptive", "full"];
const WAKE: &[&str] = &["never", "urgent", "default"];
const PULL: &[&str] = &["ask", "hourly", "hourly-until-idle"];
/// Reviewer kinds a class may require (RFC-4 section 4, RFC-6 section 4).
pub(crate) const REVIEWERS: &[&str] = &["any", "named", "panel"];
/// The top of the reviewer rating scale.
pub(crate) const RATING_MAX: f64 = 5.0;
const COUNT: Kind = Kind::Integer {
    min: 1,
    max: u64::MAX,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Duration {
        never: bool,
    },
    /// `always`, or a duration.
    Window,
    Integer {
        min: u64,
        max: u64,
    },
    Bool,
    Enum(&'static [&'static str]),
    List(&'static [&'static str]),
    TimeOfDay,
    Map(&'static [&'static str]),
    Text,
    Freshness,
    /// A comma-separated list that may be empty.
    Names,
    /// `name=value` pairs that may be empty, each checked by the pairing's rule.
    Pairs(Pairing),
    Amount,
    /// A number of hours from one second (about 0.0003) up to 720, as a decimal string or a number.
    Hours,
    /// A number from 0 to [`RATING_MAX`].
    Rating,
    /// An EVM address: 0x and 40 hex digits.
    Address,
    /// `<from>=<to>[,<to>...]` pairs of domain names or `*`, stored as `{from: [to, ...]}`.
    Allow,
    /// A skill pin, `{version, hash}`; only `podio skill update` and the page move it.
    Pin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pairing {
    Logins,
    Owners,
}

static GH_LOGIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9-]{1,39}$").expect("pattern compiles"));
static OWNER_REPO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:\*|[\w.-]+/[\w.-]+)$").expect("pattern compiles"));
static DOMAIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]*$").expect("pattern compiles"));

impl Pairing {
    fn fits(self, name: &str, value: &str) -> bool {
        match self {
            Pairing::Logins => !name.is_empty() && GH_LOGIN.is_match(value),
            Pairing::Owners => OWNER_REPO.is_match(name) && DOMAIN.is_match(value),
        }
    }
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Duration { .. } | Kind::Window => "duration",
            Kind::Integer { .. } => "integer",
            Kind::Bool => "bool",
            Kind::Enum(_) | Kind::Freshness => "enum",
            Kind::List(_) | Kind::Names => "list",
            Kind::TimeOfDay => "time-of-day",
            Kind::Map(_) | Kind::Pairs(_) | Kind::Allow => "map",
            Kind::Text => "text",
            Kind::Amount => "amount",
            Kind::Hours => "hours",
            Kind::Rating => "rating",
            Kind::Address => "address",
            Kind::Pin => "pin",
        }
    }

    fn expects(self) -> String {
        match self {
            Kind::Duration { never: false } => {
                "a whole number of seconds, or a number with s, m, h or d".into()
            }
            Kind::Duration { never: true } => {
                "a whole number of seconds, a number with s, m, h or d, or never".into()
            }
            Kind::Window => "always, a whole number of seconds, or a number with s, m, h or d".into(),
            Kind::Integer { min, max } if max == u64::MAX => {
                format!("a whole number of at least {min}")
            }
            Kind::Integer { min, max } => format!("a whole number from {min} to {max}"),
            Kind::Bool => "true or false".into(),
            Kind::Enum(words) => format!("one of {}", words.join(", ")),
            Kind::List(words) => format!("a comma-separated list of {}", words.join(", ")),
            Kind::TimeOfDay => "a time of day, HH:MM (24 hours)".into(),
            Kind::Map(words) => format!(
                "comma-separated name=value pairs, each value one of {}",
                words.join(", ")
            ),
            Kind::Text => "a non-empty string".into(),
            Kind::Freshness => "always, on-pull or max-age:<minutes>".into(),
            Kind::Names => "a comma-separated list, or empty".into(),
            Kind::Pairs(Pairing::Logins) => {
                "comma-separated <tailscale login>=<github login>".into()
            }
            Kind::Pairs(Pairing::Owners) => {
                "comma-separated <owner/repo>=<domain>, or *=<domain> for every repo; empty to clear"
                    .into()
            }
            Kind::Amount => "a decimal amount such as 5 or 2.50".into(),
            Kind::Hours => "a number of hours from one second up to 720, such as 24 or 0.1".into(),
            Kind::Rating => format!("a number from 0 to {RATING_MAX}, such as 3 or 4.5"),
            Kind::Address => "an address, 0x and 40 hex digits".into(),
            Kind::Allow => {
                "comma-separated <from>=<to>[,<to>...], * for any domain; empty to clear".into()
            }
            Kind::Pin => "{version, hash}, set only by podio skill update".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Where {
    Repo,
    Scope,
    #[expect(
        dead_code,
        reason = "no key is read from both layers until the audit reads scope config"
    )]
    Both,
}

impl Where {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Where::Repo => "repo",
            Where::Scope => "scope",
            Where::Both => "both",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Key {
    pub name: &'static str,
    pub kind: Kind,
    /// JSON text; `null` for a key that is off until set.
    pub default: &'static str,
    pub wher: Where,
    pub about: &'static str,
    /// Older names, read when the current one is absent.
    pub aliases: &'static [&'static str],
}

const fn key(
    name: &'static str,
    kind: Kind,
    default: &'static str,
    wher: Where,
    about: &'static str,
) -> Key {
    Key {
        name,
        kind,
        default,
        wher,
        about,
        aliases: &[],
    }
}

/// A `<name>` segment stands for any one name.
pub(crate) static KEYS: &[Key] = &[
    key(
        "page.merged_window",
        Kind::Duration { never: false },
        "\"24h\"",
        Where::Scope,
        "how far back the merged list reaches",
    ),
    key(
        "page.stale_after",
        Kind::Duration { never: false },
        "\"24h\"",
        Where::Scope,
        "when a quiet domain item becomes a card",
    ),
    key(
        "page.merged_reset",
        Kind::TimeOfDay,
        "null",
        Where::Scope,
        "daily reset time for the merged list; replaces the window when set",
    ),
    key(
        "page.person",
        Kind::List(PERSON),
        "[\"rulesets\",\"workflows\",\"secrets\",\"accept\"]",
        Where::Scope,
        "the categories that label a todo or decision card (every open todo and decision is a card)",
    ),
    key(
        "page.gate_check",
        Kind::Text,
        "\"records\"",
        Where::Scope,
        "the check run on a PR head whose output or artifact is the gate's report",
    ),
    key(
        "page.gate_artifact",
        Kind::Text,
        "\"garita-report\"",
        Where::Scope,
        "the workflow-run artifact that holds the gate's JSON report",
    ),
    key(
        "page.session_ttl",
        Kind::Duration { never: false },
        "\"12h\"",
        Where::Scope,
        "how long a passkey sign-in on the page lasts; the server caps it at 24h",
    ),
    key(
        "page.stepup_ttl",
        Kind::Window,
        "\"always\"",
        Where::Scope,
        "how long one passkey sign-in or step-up covers the session's later approvals, accepts and merges; always asks each time, the server caps it at 24h and the session's end",
    ),
    key(
        "page.github_every",
        Kind::Duration { never: false },
        "\"60s\"",
        Where::Scope,
        "how often the page server re-reads GitHub for its cards",
    ),
    key(
        "page.github_write_gap",
        Kind::Duration { never: false },
        "\"1s\"",
        Where::Scope,
        "the least time between two GitHub writes the page server makes; they go one at a time (other podio commands aren't paced)",
    ),
    key(
        "messages.expire_after",
        Kind::Duration { never: true },
        "\"24h\"",
        Where::Scope,
        "when an unanswered message expires",
    ),
    Key {
        aliases: &["messages.direct"],
        ..key(
            "messages.direct.mode",
            Kind::Enum(&["off", "shadow", "on", "stop"]),
            "\"off\"",
            Where::Scope,
            "direct messages between domains: off is central-only but asks, shadow logs what on would do, stop refuses every domain-to-domain send",
        )
    },
    key(
        "messages.direct.to_pr_owners",
        Kind::Bool,
        "true",
        Where::Scope,
        "when on, every domain may send the direct kinds to a PR-owner domain",
    ),
    key(
        "messages.direct.allow",
        Kind::Allow,
        "null",
        Where::Scope,
        "further pairs that may send the direct kinds when on, as <from>=<to>[,<to>...], * for any domain",
    ),
    key(
        "messages.direct.stale",
        Kind::Enum(&["pull", "inbox"]),
        "\"pull\"",
        Where::Scope,
        "pull lists a stale owed direct message; inbox also copies it once to central's inbox",
    ),
    key(
        "messages.direct.stale_after",
        Kind::Duration { never: false },
        "\"4h\"",
        Where::Scope,
        "how long a direct message may stay owed before it is stale; shorter than messages.expire_after",
    ),
    key(
        "messages.direct.per_pair_day",
        COUNT,
        "20",
        Where::Scope,
        "direct sends from one domain to another in 24 hours",
    ),
    key(
        "messages.direct.per_sender_day",
        COUNT,
        "100",
        Where::Scope,
        "direct sends from one domain to all domains in 24 hours",
    ),
    key(
        "messages.direct.wake_per_receiver_day",
        COUNT,
        "15",
        Where::Scope,
        "direct sends that wake one domain in 24 hours",
    ),
    key(
        "messages.direct.max_depth",
        COUNT,
        "8",
        Where::Scope,
        "the deepest reply on a direct chain",
    ),
    key(
        "messages.direct.max_rounds",
        COUNT,
        "null",
        Where::Scope,
        "woken rounds on a chain without central before it is held; unset is 3, or 6 with a PR-owner domain",
    ),
    Key {
        aliases: &["audit.strategy"],
        ..key(
            "audit.level",
            Kind::Enum(LEVELS),
            "\"by-class\"",
            Where::Repo,
            "the audit level",
        )
    },
    key(
        "audit.classes",
        Kind::Map(CLASS_LEVELS),
        "{\"routine\":\"trust\",\"standard\":\"sample\",\"guarded\":\"full\"}",
        Where::Repo,
        "the level for each PR class under by-class",
    ),
    key(
        "audit.sample",
        Kind::Integer { min: 1, max: 1000 },
        "10",
        Where::Repo,
        "1 in N task receipts audited under sample",
    ),
    key(
        "audit.outside",
        Kind::Enum(&["adaptive", "full"]),
        "\"adaptive\"",
        Where::Scope,
        "the least level for an executor outside the scope",
    ),
    key(
        "audit.setup",
        Kind::Text,
        "null",
        Where::Repo,
        "shell command run in the fresh audit worktree before the check",
    ),
    key(
        "audit.adaptive_after",
        COUNT,
        "5",
        Where::Repo,
        "clean audits before adaptive drops to sampling",
    ),
    key(
        "audit.trusted_sample",
        COUNT,
        "10",
        Where::Repo,
        "1 in N once an agent is trusted",
    ),
    key(
        "audit.timeout",
        COUNT,
        "3600",
        Where::Repo,
        "seconds the setup, and then the command, may each run",
    ),
    key(
        "audit.git_timeout",
        COUNT,
        "60",
        Where::Repo,
        "seconds for git's plain reads during an audit",
    ),
    key(
        "audit.fetch_timeout",
        COUNT,
        "600",
        Where::Repo,
        "seconds for a fetch or the worktree checkout",
    ),
    key(
        "audit.unshallow_timeout",
        COUNT,
        "1200",
        Where::Repo,
        "seconds for unshallowing a shallow clone",
    ),
    key(
        "audit.output_tail",
        COUNT,
        "3000",
        Where::Repo,
        "characters of output kept with a mismatch or a failed setup",
    ),
    key(
        "writes.refuse_before",
        Kind::Bool,
        "false",
        Where::Scope,
        "refuse a write before it happens (opt-in)",
    ),
    key(
        "domains.<name>.prs",
        Kind::Text,
        "\"self\"",
        Where::Scope,
        "who manages a domain's PRs: self, or another domain",
    ),
    key(
        "gates.<name>.timeout",
        Kind::Duration { never: false },
        "\"30m\"",
        Where::Repo,
        "how long a triggered gate waits for its result before it reads unavailable",
    ),
    key(
        "gates.<name>.unavailable",
        Kind::Enum(&["proceed", "block"]),
        "\"proceed\"",
        Where::Repo,
        "whether an unavailable gate blocks the PR",
    ),
    key(
        "gates.<name>.wait",
        Kind::Bool,
        "true",
        Where::Repo,
        "whether the PR waits on the gate at all",
    ),
    key(
        "gates.<name>.skippable",
        Kind::Bool,
        "false",
        Where::Repo,
        "whether the person may skip the gate from the Merge card",
    ),
    key(
        "report.freshness",
        Kind::Freshness,
        "\"always\"",
        Where::Scope,
        "when a brief may be skipped: always, on-pull or max-age:<minutes>",
    ),
    key(
        "report.github",
        Kind::Bool,
        "false",
        Where::Scope,
        "whether a brief reads live PR state from GitHub by default",
    ),
    key("title", Kind::Text, "null", Where::Scope, "the page title"),
    key(
        "timezone",
        Kind::Text,
        "null",
        Where::Scope,
        "the timezone the page shows times in",
    ),
    key(
        "answerers",
        Kind::Names,
        "null",
        Where::Scope,
        "Tailscale logins that may answer on the page",
    ),
    key(
        "github_logins",
        Kind::Pairs(Pairing::Logins),
        "null",
        Where::Scope,
        "each answerer's GitHub login, as <tailscale login>=<github login>",
    ),
    key(
        "pr_owners",
        Kind::Pairs(Pairing::Owners),
        "null",
        Where::Scope,
        "a domain that owns PR work, as <owner/repo>=<domain> or *=<domain>",
    ),
    key(
        "central_wake",
        Kind::Enum(WAKE),
        "\"default\"",
        Where::Scope,
        "which messages wake central",
    ),
    key(
        "central_pull",
        Kind::Enum(PULL),
        "\"ask\"",
        Where::Scope,
        "when central pulls its messages on its own",
    ),
    key(
        "page_wake",
        Kind::Enum(&["always", "follow"]),
        "\"follow\"",
        Where::Scope,
        "always: a page action wakes the thread that owns it; follow: central follows central_wake",
    ),
    key(
        "deploy",
        Kind::Enum(POLICY_DEPLOY),
        "\"ask\"",
        Where::Scope,
        "deploy policy; loosening it waits for the person on the page",
    ),
    key(
        "routing.default",
        Kind::Text,
        "\"subagent\"",
        Where::Scope,
        "the strategy a task dispatched without --strategy uses",
    ),
    key(
        "strategies.<name>.kind",
        Kind::Enum(&["subagent", "outsourced", "command"]),
        "null",
        Where::Scope,
        "how a strategy runs a task; subagent and outsourced are built in under their own names",
    ),
    key(
        "strategies.<name>.provider",
        Kind::Enum(&["taskmarket", "command"]),
        "\"taskmarket\"",
        Where::Scope,
        "the adapter an outsourced strategy posts tasks through",
    ),
    key(
        "strategies.<name>.command",
        Kind::Names,
        "null",
        Where::Scope,
        "the adapter program and its arguments, for provider command or kind command",
    ),
    Key {
        name: "strategies.<name>.trust.rule",
        kind: Kind::Enum(&["receipts", "review"]),
        default: "null",
        wher: Where::Scope,
        about: "the trust rule a kind command strategy settles by",
        aliases: &["strategies.<name>.trust"],
    },
    key(
        "strategies.<name>.trust.floor.min_completed_jobs",
        Kind::Integer {
            min: 0,
            max: u32::MAX as u64,
        },
        "5",
        Where::Scope,
        "the fewest completed jobs a reviewer needs for review-rule work to count",
    ),
    key(
        "strategies.<name>.trust.floor.min_rating",
        Kind::Rating,
        "3",
        Where::Scope,
        "the lowest rating, out of 5, a reviewer needs for review-rule work to count",
    ),
    key(
        "strategies.<name>.trust.worker_floor.min_completed_jobs",
        Kind::Integer {
            min: 1,
            max: u32::MAX as u64,
        },
        "null",
        Where::Scope,
        "the fewest completed jobs, as Task Market counts them, a worker needs to take a task; unset sets none",
    ),
    key(
        "strategies.<name>.trust.worker_floor.min_rating",
        Kind::Rating,
        "null",
        Where::Scope,
        "the lowest rating, out of 5, a worker needs to take a task; unset sets none",
    ),
    key(
        "strategies.<name>.trust.classes.<class>.reviewer",
        Kind::Enum(REVIEWERS),
        "\"any\"",
        Where::Scope,
        "who may review a task of this class: any reviewer above the floor, a named one, or a panel",
    ),
    key(
        "strategies.<name>.trust.classes.<class>.reviewers",
        Kind::Names,
        "null",
        Where::Scope,
        "the reviewers a named or panel class allows, as the provider names them; a Task Market panel takes 2 to 10 distinct wallets",
    ),
    key(
        "strategies.<name>.trust.classes.<class>.quorum",
        Kind::Integer { min: 1, max: 100 },
        "null",
        Where::Scope,
        "how many of a panel class's reviewers must agree; unset is all of them; Task Market takes a majority up to all",
    ),
    key(
        "strategies.<name>.trust.classes.<class>.floor.min_completed_jobs",
        Kind::Integer {
            min: 0,
            max: u32::MAX as u64,
        },
        "null",
        Where::Scope,
        "this class's completed-jobs floor; unset uses the strategy's",
    ),
    key(
        "strategies.<name>.trust.classes.<class>.floor.min_rating",
        Kind::Rating,
        "null",
        Where::Scope,
        "this class's rating floor, out of 5; unset uses the strategy's",
    ),
    key(
        "strategies.<name>.trust.classes.<class>.worker_floor.min_completed_jobs",
        Kind::Integer {
            min: 1,
            max: u32::MAX as u64,
        },
        "null",
        Where::Scope,
        "this class's worker completed-jobs floor; unset uses the strategy's",
    ),
    key(
        "strategies.<name>.trust.classes.<class>.worker_floor.min_rating",
        Kind::Rating,
        "null",
        Where::Scope,
        "this class's worker rating floor, out of 5; unset uses the strategy's",
    ),
    key(
        "strategies.<name>.network",
        Kind::Text,
        "null",
        Where::Scope,
        "the Task Market network a dispatch posts to unless --network names one; it needs a block under networks, or the flat keys; unset, dispatch refuses",
    ),
    key(
        "strategies.<name>.cli",
        Kind::Names,
        "[\"taskmarket\"]",
        Where::Scope,
        "the Task Market CLI and any leading arguments, e.g. node,/path/to/dist/index.js",
    ),
    key(
        "strategies.<name>.networks.<network>.cli",
        Kind::Names,
        "null",
        Where::Scope,
        "the Task Market CLI on this network; unset uses the strategy's",
    ),
    key(
        "strategies.<name>.networks.<network>.project",
        Kind::Integer { min: 1, max: u64::MAX },
        "null",
        Where::Scope,
        "the Task Market project on this network the taskmarket provider posts through, as a workflow whose work step a review step gates",
    ),
    key(
        "strategies.<name>.networks.<network>.evaluator",
        Kind::Address,
        "null",
        Where::Scope,
        "the wallet named as evaluator on each task posted on this network; its verdict reviews and pays the task",
    ),
    key(
        "strategies.<name>.networks.<network>.appeal_window",
        Kind::Hours,
        "null",
        Where::Scope,
        "hours after the evaluator's verdict before it can be finalized and paid, for each task posted on this network; needs evaluator; unset is the market's default, 24h",
    ),
    key(
        "strategies.<name>.networks.<network>.review_reward",
        Kind::Amount,
        "null",
        Where::Scope,
        "what the review step of a project workflow on this network pays its reviewer, from the project budget",
    ),
    key(
        "strategies.<name>.networks.<network>.spend.runner_cap",
        Kind::Amount,
        "null",
        Where::Scope,
        "the largest reward one task dispatched on this network may carry; unset refuses none",
    ),
    key(
        "strategies.<name>.networks.<network>.spend.budget",
        Kind::Amount,
        "null",
        Where::Scope,
        "the most this strategy's tasks on this network may cost together: a dispatch counts those in flight, a confirm the payouts; unset refuses none on a test network and every dispatch where money is real",
    ),
    key(
        "strategies.<name>.duration",
        Kind::Duration { never: false },
        "\"72h\"",
        Where::Scope,
        "how long a posted task stays open when the task names no deadline",
    ),
    key(
        "strategies.<name>.timeout",
        Kind::Integer { min: 1, max: 3600 },
        "300",
        Where::Scope,
        "seconds one adapter call may run",
    ),
    key(
        "strategies.<name>.spend.runner_cap",
        Kind::Amount,
        "null",
        Where::Scope,
        "the largest reward one dispatched task may carry; unset refuses none; deprecated for a taskmarket strategy, read as its network's block",
    ),
    key(
        "strategies.<name>.evaluator",
        Kind::Address,
        "null",
        Where::Scope,
        "deprecated: read as networks.<network>.evaluator for the strategy's network",
    ),
    key(
        "strategies.<name>.project",
        Kind::Integer { min: 1, max: u64::MAX },
        "null",
        Where::Scope,
        "deprecated: read as networks.<network>.project for the strategy's network",
    ),
    key(
        "strategies.<name>.review_reward",
        Kind::Amount,
        "null",
        Where::Scope,
        "deprecated: read as networks.<network>.review_reward for the strategy's network",
    ),
    key(
        "strategies.<name>.review_loop.max_rounds",
        Kind::Integer { min: 0, max: 10 },
        "0",
        Where::Scope,
        "the most review rounds a project run's review loop takes, each fix a revision of the work task; 0 runs one review with no loop; at most 3 unless review_loop.on_exhausted is new_task",
    ),
    key(
        "strategies.<name>.review_loop.on_exhausted",
        Kind::Enum(&["refund", "new_task"]),
        "\"refund\"",
        Where::Scope,
        "what a review loop does when a work task's 2 revisions run out without an accept: refund it, or chain a fresh work task for the next rounds",
    ),
    key(
        "strategies.<name>.review_loop.reject_fee_bps",
        Kind::Integer { min: 0, max: 5000 },
        "2000",
        Where::Scope,
        "the share of the reward, in basis points, a delivery the loop rejects pays its worker",
    ),
    key(
        "strategies.<name>.entries",
        Kind::Integer { min: 2, max: 10 },
        "null",
        Where::Scope,
        "the competing entries a ranked project run asks for: a bounty a ranking review ranks, whose rank-1 entrant is hired to build its entry through the review loop; unset runs no ranking; needs review_loop.max_rounds of 1 or more",
    ),
    key(
        "strategies.<name>.entries_hours",
        Kind::Integer { min: 1, max: 720 },
        "1",
        Where::Scope,
        "whole hours a ranked run's entries step stays open; the ranking review opens when it closes",
    ),
    key(
        "strategies.<name>.spend.budget",
        Kind::Amount,
        "null",
        Where::Scope,
        "the most this strategy's tasks may cost together: a dispatch counts those in flight, a confirm the payouts; unset refuses every dispatch with a reward, except on a test network; deprecated for a taskmarket strategy, read as its network's block",
    ),
    key(
        "strategies.<name>.payout",
        Kind::Enum(&["confirm", "auto"]),
        "\"confirm\"",
        Where::Scope,
        "confirm: the market pays only when podio task confirm does; auto: the market pays on its own and confirm verifies",
    ),
    key(
        "hosts.connect_timeout",
        Kind::Duration { never: false },
        "\"6s\"",
        Where::Scope,
        "how long ssh waits to connect to a host",
    ),
    key(
        "hosts.probe_timeout",
        Kind::Duration { never: false },
        "\"25s\"",
        Where::Scope,
        "how long one host's health probe may run",
    ),
    key(
        "hosts.disk_warn_percent",
        Kind::Integer { min: 1, max: 100 },
        "10",
        Where::Scope,
        "a disk with less than this percent free is a warning",
    ),
    key(
        "kit.pull_timeout",
        Kind::Duration { never: false },
        "\"60s\"",
        Where::Scope,
        "how long one host's fast-forward of the kit may run",
    ),
    key(
        "install.timeout",
        Kind::Duration { never: false },
        "\"120s\"",
        Where::Scope,
        "how long one step of a host's binary install (a copy or a remote script) may run",
    ),
    key(
        "status.first_port",
        Kind::Integer {
            min: 1024,
            max: 65535,
        },
        "8780",
        Where::Scope,
        "the first local port a status page may take",
    ),
    key(
        "status.ports",
        Kind::Integer { min: 1, max: 10000 },
        "200",
        Where::Scope,
        "how many ports from status.first_port a status page may take",
    ),
    key(
        "page.changes_shown",
        COUNT,
        "12",
        Where::Scope,
        "how many recent changes the status page lists",
    ),
    key(
        "page.decided_shown",
        COUNT,
        "5",
        Where::Scope,
        "how many recent answers the status page lists",
    ),
    key(
        "pull.stale_after",
        Kind::Duration { never: false },
        "\"24h\"",
        Where::Scope,
        "when an open decision or unanswered message counts as stale in a pull",
    ),
    key(
        "pull.stall_after",
        Kind::Duration { never: false },
        "\"2h\"",
        Where::Scope,
        "idle, waiting or blocked this long counts as stalled",
    ),
    key(
        "pull.overdue_after",
        Kind::Duration { never: false },
        "\"2h\"",
        Where::Scope,
        "when an hourly pull that hasn't arrived is a problem on the page",
    ),
    key(
        "build.github_reserve_percent",
        Kind::Integer { min: 0, max: 100 },
        "5",
        Where::Scope,
        "a build skips GitHub reads below this percent of the rate limit left",
    ),
    key(
        "build.github_parallel",
        Kind::Integer { min: 1, max: 64 },
        "8",
        Where::Scope,
        "how many GitHub queries (50 PRs each) a build runs at once",
    ),
    key(
        "skills.<name>.pin",
        Kind::Pin,
        "null",
        Where::Scope,
        "the version and files hash of the kit skill this scope runs; moved only by podio skill update",
    ),
    key(
        "skills.release.nudge_after",
        Kind::Text,
        "\"24h\"",
        Where::Scope,
        "how long a PR the release skill covers sits idle before it nudges the author",
    ),
    key(
        "notify.skill",
        Kind::Text,
        "null",
        Where::Scope,
        "the skill folder that sends a notification; unset, podio says nothing about how",
    ),
    Key {
        aliases: &["notify"],
        ..key(
            "notify.level",
            Kind::Enum(WAKE),
            "\"default\"",
            Where::Scope,
            "which new items for the person get a notification: never, urgent ones only, or all",
        )
    },
    key(
        "notify.tool",
        Kind::Text,
        "null",
        Where::Scope,
        "the program that sends a notification, run by the page with no agent; it runs only once the person turns it on there",
    ),
    key(
        "notify.gather",
        Kind::Duration { never: false },
        "\"2m\"",
        Where::Scope,
        "how long the page lets new items gather before its tool sends them; without a tool it does nothing",
    ),
    key(
        "publish.skill",
        Kind::Text,
        "null",
        Where::Scope,
        "the skill folder that publishes anything not covered by a per-type skill",
    ),
    key(
        "publish.types.<type>.skill",
        Kind::Text,
        "null",
        Where::Scope,
        "the skill folder that publishes this type; page and file are built in, setting a new type adds it",
    ),
    key(
        "publish.expires",
        Kind::Duration { never: false },
        "\"7d\"",
        Where::Scope,
        "how long a published path stays up unless --expires says otherwise",
    ),
    key(
        "publish.visibility",
        Kind::Enum(&["private", "public"]),
        "\"private\"",
        Where::Scope,
        "who can see a published path: private is the tailnet only, public is the internet",
    ),
    key(
        "publish.public_expires",
        Kind::Duration { never: false },
        "\"24h\"",
        Where::Scope,
        "how long a public published path stays up unless --expires says otherwise; shorter than publish.expires",
    ),
];

/// Why `config set` refuses a key it never writes, or None.
pub(crate) fn not_settable(key: &Key) -> Option<String> {
    (key.kind == Kind::Pin).then(|| {
        format!(
            "{} moves only through podio skill update <name>, and a change to the charter needs the person on the page",
            key.name
        )
    })
}

/// Policy values from strictest to loosest.
pub(crate) const POLICY_DEPLOY: &[&str] = &["ask", "auto"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Repo,
    Scope,
    Default,
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Source::Repo => "repo",
            Source::Scope => "scope",
            Source::Default => "default",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Resolved {
    pub key: &'static Key,
    pub value: Value,
    pub source: Source,
    /// A layer set the key to something that fails validation; nothing below it answers.
    pub invalid: bool,
    pub problems: Vec<String>,
}

fn matches(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<&str>, Vec<&str>) = (pattern.split('.').collect(), name.split('.').collect());
    p.len() == n.len()
        && p.iter()
            .zip(&n)
            .all(|(p, n)| p == n || (p.starts_with('<') && !n.is_empty()))
}

/// The key `name` stands for, by its current name, an alias, or a name filling a `<name>` segment.
pub(crate) fn find(name: &str) -> Option<&'static Key> {
    KEYS.iter()
        .find(|k| matches(k.name, name) || k.aliases.iter().any(|a| matches(a, name)))
}

/// The names `name` puts in `pattern`'s `<...>` segments, in order.
fn filling<'a>(pattern: &str, name: &'a str) -> Vec<&'a str> {
    pattern
        .split('.')
        .zip(name.split('.'))
        .filter(|(p, _)| p.starts_with('<'))
        .map(|(_, n)| n)
        .collect()
}

/// `pattern` with its `<...>` segments filled by `names`, in order.
fn filled(pattern: &str, names: &[&str]) -> String {
    let mut names = names.iter();
    pattern
        .split('.')
        .map(|p| {
            if p.starts_with('<') {
                names.next().copied().unwrap_or(p)
            } else {
                p
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// Each older name of `key` as stored for the concrete path `canon`.
fn alias_paths(key: &Key, canon: &str) -> Vec<String> {
    let names = filling(key.name, canon);
    key.aliases.iter().map(|a| filled(a, &names)).collect()
}

fn default_of(key: &Key) -> Value {
    serde_json::from_str(key.default).expect("a registered default is JSON")
}

/// The default of a registered key.
pub(crate) fn default_value(name: &str) -> Value {
    default_of(find(name).expect("a registered key"))
}

/// A span of time a duration key resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Span {
    Never,
    Secs(u64),
}

/// A duration: whole seconds as a number, or `<n>s|m|h|d`; `never` only where `never` is allowed.
pub(crate) fn duration(v: &Value, never: bool) -> Option<Span> {
    if never && v.as_str() == Some("never") {
        return Some(Span::Never);
    }
    number(v).filter(|&n| n >= 1).map(Span::Secs)
}

/// A count, or a duration in seconds.
pub(crate) fn number(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => {
            let (digits, unit) = s.split_at(s.len().checked_sub(1)?);
            let scale = match unit {
                "s" => 1,
                "m" => 60,
                "h" => 3600,
                "d" => 86400,
                _ => return None,
            };
            if digits.is_empty()
                || digits.starts_with('0')
                || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            digits
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_mul(scale))
        }
        _ => None,
    }
}

fn validate(key: &Key, v: &Value) -> Result<(), String> {
    let ok = match key.kind {
        Kind::Duration { never } => duration(v, never).is_some(),
        Kind::Window => v.as_str() == Some("always") || duration(v, false).is_some(),
        Kind::Integer { min, max } => v.as_u64().is_some_and(|n| (min..=max).contains(&n)),
        Kind::Bool => v.is_boolean(),
        Kind::Enum(words) => v.as_str().is_some_and(|s| words.contains(&s)),
        Kind::List(words) => v.as_array().is_some_and(|a| {
            !a.is_empty()
                && a.iter()
                    .all(|x| x.as_str().is_some_and(|s| words.contains(&s)))
        }),
        Kind::TimeOfDay => v.as_str().is_some_and(time_of_day),
        Kind::Map(words) => v.as_object().is_some_and(|m| {
            !m.is_empty()
                && m.iter()
                    .all(|(k, x)| is_word(k) && x.as_str().is_some_and(|s| words.contains(&s)))
        }),
        Kind::Text => v.as_str().is_some_and(is_word),
        Kind::Amount => v.as_str().is_some_and(is_amount),
        Kind::Hours => is_hours(v),
        Kind::Rating => v.as_f64().is_some_and(|r| (0.0..=RATING_MAX).contains(&r)),
        Kind::Address => v.as_str().is_some_and(is_address),
        Kind::Freshness => v.as_str().is_some_and(|s| {
            s == "always"
                || s == "on-pull"
                || s.strip_prefix("max-age:").is_some_and(|n| {
                    n.bytes().next().is_some_and(|b| (b'1'..=b'9').contains(&b))
                        && n.bytes().all(|b| b.is_ascii_digit())
                })
        }),
        Kind::Names => v
            .as_array()
            .is_some_and(|a| a.iter().all(|x| x.as_str().is_some_and(is_word))),
        Kind::Allow => v.as_object().is_some_and(|m| {
            let name = |s: &str| s == "*" || DOMAIN.is_match(s);
            m.iter().all(|(k, tos)| {
                name(k)
                    && tos.as_array().is_some_and(|a| {
                        !a.is_empty() && a.iter().all(|t| t.as_str().is_some_and(name))
                    })
            })
        }),
        Kind::Pin => {
            v.get("version")
                .and_then(Value::as_u64)
                .is_some_and(|n| n >= 1)
                && v.get("hash")
                    .and_then(Value::as_str)
                    .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        }
        Kind::Pairs(rule) => v.as_object().is_some_and(|m| {
            m.iter()
                .all(|(k, x)| x.as_str().is_some_and(|s| rule.fits(k, s)))
        }),
    };
    if ok {
        Ok(())
    } else {
        Err(format!("{}: expected {}", key.name, key.kind.expects()))
    }
}

pub(crate) fn is_amount(s: &str) -> bool {
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    s.len() <= 40
        && match s.split_once('.') {
            Some((whole, frac)) => digits(whole) && digits(frac),
            None => digits(s),
        }
}

pub(crate) fn is_hours(v: &Value) -> bool {
    let n = match v {
        Value::String(s) if is_amount(s) => s.parse::<f64>().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    };
    // Task Market keeps the window in seconds (under one is zero) and refuses over 720 hours.
    n.is_some_and(|h| h.is_finite() && h * 3600.0 >= 1.0 && h <= 720.0)
}

pub(crate) fn is_address(s: &str) -> bool {
    s.strip_prefix("0x")
        .is_some_and(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn is_word(s: &str) -> bool {
    !s.trim().is_empty()
}

fn time_of_day(s: &str) -> bool {
    let Some((h, m)) = s.split_once(':') else {
        return false;
    };
    let part = |p: &str, max: u32| {
        p.len() == 2
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u32>().is_ok_and(|n| n < max)
    };
    part(h, 24) && part(m, 60)
}

/// What the person typed, as the stored value; refuses what the key's type doesn't allow.
pub(crate) fn parse_input(key: &Key, text: &str) -> Result<Value, String> {
    let wrong = || format!("{}: expected {}", key.name, key.kind.expects());
    let items = || {
        text.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
    };
    let v = match key.kind {
        Kind::Duration { .. } | Kind::Window
            if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) =>
        {
            json!(text.parse::<u64>().map_err(|_| wrong())?)
        }
        Kind::Integer { .. } => json!(text.parse::<u64>().map_err(|_| wrong())?),
        Kind::Rating if !is_amount(text) => return Err(wrong()),
        Kind::Rating => match text.parse::<u64>() {
            Ok(n) => json!(n),
            Err(_) => json!(text.parse::<f64>().map_err(|_| wrong())?),
        },
        Kind::Bool => match text {
            "true" => json!(true),
            "false" => json!(false),
            _ => return Err(wrong()),
        },
        Kind::List(_) | Kind::Names => json!(items()),
        Kind::Allow => {
            let mut m = Map::new();
            let mut from: Option<String> = None;
            for item in items() {
                let to = match item.split_once('=') {
                    Some((f, t)) => {
                        from = Some(f.trim().to_string());
                        t.trim()
                    }
                    None => item,
                };
                let f = from.clone().ok_or_else(wrong)?;
                let list = m.entry(f).or_insert_with(|| json!([]));
                if let Some(a) = list.as_array_mut() {
                    a.push(json!(to));
                }
            }
            Value::Object(m)
        }
        Kind::Map(_) | Kind::Pairs(_) => {
            let mut m = Map::new();
            for pair in items() {
                let (k, v) = pair.rsplit_once('=').ok_or_else(wrong)?;
                m.insert(k.trim().into(), json!(v.trim()));
            }
            Value::Object(m)
        }
        _ => json!(text),
    };
    validate(key, &v)?;
    Ok(v)
}

fn at<'a>(root: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let mut cur = root.get(parts.next()?)?;
    for p in parts {
        cur = cur.get(p)?;
    }
    Some(cur)
}

/// The value under `name` in a repo config document, by its current name or an alias.
pub(crate) fn repo_raw<'a>(doc: &'a Value, name: &str) -> Option<&'a Value> {
    let key = find(name)?;
    let root = doc.as_object()?;
    let canon = concrete(key, name);
    std::iter::once(canon.clone())
        .chain(alias_paths(key, &canon))
        .find_map(|n| at(root, &n))
}

/// The stored path for `name`: itself when it fills a `<name>` segment, else the key's current name.
pub(crate) fn concrete(key: &Key, name: &str) -> String {
    if matches(key.name, name) {
        return name.to_string();
    }
    match key.aliases.iter().find(|a| matches(a, name)) {
        Some(a) => filled(key.name, &filling(a, name)),
        None => key.name.to_string(),
    }
}

/// The effective value: repo config, then scope meta, then the default.
///
/// `settings::resolve("page.merged_window", repo.as_ref(), &state.meta)?.value`
pub(crate) fn resolve(
    name: &str,
    repo: Option<&Value>,
    meta: &Map<String, Value>,
) -> Result<Resolved, String> {
    let key = find(name)
        .ok_or_else(|| format!("unknown key {name}; `podio config --defaults` lists the keys"))?;
    let canon = concrete(key, name);
    let names: Vec<String> = std::iter::once(canon.clone())
        .chain(alias_paths(key, &canon))
        .collect();
    let layers = [
        (
            repo.and_then(Value::as_object),
            Source::Repo,
            key.wher != Where::Scope,
        ),
        (Some(meta), Source::Scope, key.wher != Where::Repo),
    ];
    for (root, source, allowed) in layers {
        let Some(root) = root.filter(|_| allowed) else {
            continue;
        };
        // An older name holding an object is the parent of the current name, not an old value.
        let set: Vec<(&String, &Value)> = names
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                at(root, n)
                    .filter(|v| !v.is_null() && (i == 0 || !v.is_object()))
                    .map(|v| (n, v))
            })
            .collect();
        let Some((_, first)) = set.first() else {
            continue;
        };
        let mut problems: Vec<String> = set
            .iter()
            .filter_map(|(n, v)| {
                validate(key, v)
                    .err()
                    .map(|e| format!("{} config: {n}: {e}", source.label()))
            })
            .collect();
        if set.iter().any(|(_, v)| v != first) {
            problems.push(format!(
                "{} config: {} disagree; set one",
                source.label(),
                names.join(" and ")
            ));
        }
        let invalid = !problems.is_empty();
        let value = match (invalid, key.name.starts_with("audit.")) {
            (false, _) => (*first).clone(),
            // An invalid audit config makes the audit run every receipt.
            (true, true) if key.name == "audit.level" => json!("full"),
            (true, _) => Value::Null,
        };
        return Ok(Resolved {
            key,
            value,
            source,
            invalid,
            problems,
        });
    }
    Ok(Resolved {
        key,
        value: default_of(key),
        source: Source::Default,
        invalid: false,
        problems: Vec::new(),
    })
}

/// Stores `value` at a dotted `path` in scope meta.
pub(crate) fn put(meta: &mut Map<String, Value>, path: &str, value: Value) {
    let parts: Vec<&str> = path.split('.').collect();
    let Some((last, parents)) = parts.split_last() else {
        return;
    };
    let mut cur = meta;
    let mut walked = String::new();
    for p in parents {
        if !walked.is_empty() {
            walked.push('.');
        }
        walked.push_str(p);
        let e = cur.entry(*p).or_insert_with(|| json!({}));
        if !e.is_object() {
            let old = std::mem::replace(e, json!({}));
            if let Some(rest) = renamed_under(&walked) {
                put(e.as_object_mut().expect("just made an object"), &rest, old);
            }
        }
        cur = e.as_object_mut().expect("just made an object");
    }
    cur.insert((*last).into(), value);
}

/// Where a value stored at `path`, an older name of a key now nested under it, moves to: the
/// rest of that key's path, so `strategies.x.trust: review` becomes `strategies.x.trust.rule`.
fn renamed_under(path: &str) -> Option<String> {
    KEYS.iter().find_map(|k| {
        let alias = k.aliases.iter().find(|a| matches(a, path))?;
        let canon = filled(k.name, &filling(alias, path));
        canon.strip_prefix(&format!("{path}.")).map(str::to_string)
    })
}

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct Args {
    /// key=value fields to set, as `set` does; with none and no other form, prints the scope's settings and policy.
    #[arg(value_name = "KEY=VALUE")]
    fields: Vec<String>,
    /// Print every key with its default, effective value and source, as JSON.
    #[arg(long)]
    defaults: bool,
    /// Read this repo's config (OWNER/REPO, from its default branch) as the first layer.
    #[arg(long, global = true, value_name = "OWNER/REPO")]
    repo: Option<String>,
    #[command(subcommand)]
    cmd: Option<Sub>,
}

#[derive(clap::Subcommand)]
enum Sub {
    /// Print one key's effective value and where it came from.
    Get { key: String },
    /// Set a scope-level key in the scope's store (central only).
    Set { key: String, value: String },
    /// Remove a retired key an older engine left in the scope's store (central only).
    Unset { key: String },
    /// Remove strategies and every key under them from the scope's store, in one write (central only).
    RemoveStrategy {
        #[arg(required = true)]
        names: Vec<String>,
    },
}

pub(crate) fn scope_meta(ctx: &Ctx) -> Result<Map<String, Value>, String> {
    if ctx.scope().is_err() || !ctx.store_path().is_ok_and(|p| p.exists()) {
        return Ok(Map::new());
    }
    let store = ctx.open_read_only()?;
    Ok(store.read().map_err(|e| e.to_string())?.meta)
}

fn repo_doc(repo: Option<&str>) -> Result<Option<Value>, String> {
    let Some(repo) = repo else {
        return Ok(None);
    };
    match repo_config_text(repo)? {
        None => Ok(None),
        Some(t) => yaml_serde::from_str(&t)
            .map(Some)
            .map_err(|e| format!("{repo}'s config doesn't parse: {e}")),
    }
}

fn entry(r: &Resolved) -> Value {
    let mut o = Map::new();
    o.insert("key".into(), json!(r.key.name));
    o.insert("type".into(), json!(r.key.kind.label()));
    o.insert("default".into(), default_of(r.key));
    o.insert("where".into(), json!(r.key.wher.label()));
    o.insert("value".into(), r.value.clone());
    o.insert("source".into(), json!(r.source.label()));
    o.insert("about".into(), json!(r.key.about));
    if !r.key.aliases.is_empty() {
        o.insert("aliases".into(), json!(r.key.aliases));
    }
    if r.invalid {
        o.insert("invalid".into(), json!(true));
    }
    if !r.problems.is_empty() {
        o.insert("problems".into(), json!(r.problems));
    }
    Value::Object(o)
}

/// Keys an older engine stored at the top of the meta that `config unset` still removes.
const RETIRED_STORED: [&str; 1] = ["release"];

const PER_NETWORK: &[&str] = &[
    "project",
    "evaluator",
    "review_reward",
    "spend.runner_cap",
    "spend.budget",
];

/// A taskmarket strategy's flat per-network keys that are set, each with the block key it is
/// read as: `{key, use}`.
pub(crate) fn deprecated(meta: &Map<String, Value>) -> Vec<Value> {
    let Some(strategies) = meta.get("strategies").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (name, s) in strategies {
        let kind = s["kind"].as_str().unwrap_or(if name == "outsourced" {
            "outsourced"
        } else {
            ""
        });
        if kind != "outsourced" || s["provider"] == "command" {
            continue;
        }
        let network = s["network"].as_str().unwrap_or("<network>");
        for field in PER_NETWORK {
            let flat = format!("strategies.{name}.{field}");
            if at(meta, &flat).is_some_and(|v| !v.is_null()) {
                found.push(json!({
                    "key": flat,
                    "use": format!("strategies.{name}.networks.{network}.{field}"),
                }));
            }
        }
    }
    found
}

fn show(a: &Args, ctx: &Ctx) -> Result<(), String> {
    let meta = scope_meta(ctx)?;
    let repo = repo_doc(a.repo.as_deref())?;
    let old = deprecated(&meta);
    if let Some(Sub::Get { key }) = &a.cmd {
        let mut e = entry(&resolve(key, repo.as_ref(), &meta)?);
        if let Some(d) = old.iter().find(|d| d["key"] == key.as_str()) {
            e["deprecated"] = json!(format!("set {} instead", d["use"].as_str().unwrap_or("")));
        }
        out(&e);
    } else {
        let keys = KEYS
            .iter()
            .map(|k| resolve(k.name, repo.as_ref(), &meta).map(|r| entry(&r)))
            .collect::<Result<Vec<_>, _>>()?;
        let mut res = json!({ "keys": keys });
        if !old.is_empty() {
            res["deprecated"] = json!(old);
        }
        out(&res);
    }
    Ok(())
}

fn set(name: &str, text: &str, ctx: &Ctx) -> Result<(), Error> {
    let bad = |m: String| Error::Invalid {
        field: String::new(),
        message: m,
    };
    let key = find(name).ok_or_else(|| {
        bad(format!(
            "unknown key {name}; `podio config --defaults` lists the keys"
        ))
    })?;
    if key.wher == Where::Repo {
        return Err(bad(format!(
            "{} is repo config: set it in .podio/config.yml",
            key.name
        )));
    }
    match ctx.actor() {
        Ok(Actor::Central) => {}
        Ok(a) => return Err(bad(format!("{a} may not set config: it is central's"))),
        Err(e) => return Err(bad(e)),
    }
    if let Some(why) = not_settable(key) {
        return Err(bad(why));
    }
    let path = concrete(key, name);
    let value = parse_input(key, text).map_err(bad)?;
    crate::guard::unsettable(&path, &value).map_err(bad)?;
    let (now, proposed) = crate::records::write(ctx, |st, _| {
        let mut proposed = Vec::new();
        crate::records::config::assign(st, &path, value, &mut proposed)?;
        stale_inside_expiry(&st.meta).map_err(bad)?;
        let r = resolve(&path, None, &st.meta).map_err(bad)?;
        Ok((r.value, proposed))
    })?;
    let mut res = json!({"key": path, "value": now, "source": "scope"});
    if let Some(p) = proposed.into_iter().next() {
        res["awaiting_page"] = p;
    }
    out(&res);
    Ok(())
}

fn unset(name: &str, ctx: &Ctx) -> Result<(), Error> {
    let bad = |m: String| Error::Invalid {
        field: String::new(),
        message: m,
    };
    if !RETIRED_STORED.contains(&name) {
        return Err(bad(format!(
            "unset removes only retired keys ({}); {name} is not one",
            RETIRED_STORED.join(", ")
        )));
    }
    match ctx.actor() {
        Ok(Actor::Central) => {}
        Ok(a) => return Err(bad(format!("{a} may not set config: it is central's"))),
        Err(e) => return Err(bad(e)),
    }
    let removed = crate::records::write(ctx, |st, _| {
        let via = st
            .meta
            .get_mut("policy_via")
            .and_then(Value::as_object_mut)
            .and_then(|v| v.remove(name));
        let had = st.meta.remove(name).is_some() || via.is_some();
        if had {
            crate::records::common::log_change(st, &format!("{name} removed from the store."));
        }
        Ok(had)
    })?;
    out(&json!({"key": name, "removed": removed}));
    Ok(())
}

fn remove_strategy(names: &[String], ctx: &Ctx) -> Result<(), Error> {
    let bad = |m: String| Error::Invalid {
        field: String::new(),
        message: m,
    };
    match ctx.actor() {
        Ok(Actor::Central) => {}
        Ok(a) => return Err(bad(format!("{a} may not set config: it is central's"))),
        Err(e) => return Err(bad(e)),
    }
    let mut names: Vec<String> = names.to_vec();
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(n.clone()));
    crate::records::write(ctx, |st, _| {
        let routed = st
            .meta
            .get("routing")
            .and_then(|r| r.get("default"))
            .and_then(Value::as_str);
        if let Some(r) = routed.filter(|r| names.iter().any(|n| n == r)) {
            return Err(bad(format!(
                "strategy {r} is routing.default; set routing.default to another strategy first"
            )));
        }
        let stored = st.meta.get("strategies").and_then(Value::as_object);
        let missing: Vec<&str> = names
            .iter()
            .filter(|n| !stored.is_some_and(|s| s.contains_key(n.as_str())))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            return Err(bad(format!(
                "no strategy {} is set in this scope; nothing was removed",
                missing.join(", ")
            )));
        }
        if let Some(s) = st.meta.get_mut("strategies").and_then(Value::as_object_mut) {
            for n in &names {
                s.remove(n);
            }
            if s.is_empty() {
                st.meta.remove("strategies");
            }
        }
        crate::records::common::log_change(
            st,
            &format!("strategies {} removed from the store.", names.join(", ")),
        );
        Ok(())
    })?;
    out(&json!({"removed": names}));
    Ok(())
}

/// The stale list is built from unexpired messages, so a direct message must go stale first.
/// Checked once direct messaging is used or the window is set, so `off` keeps today's setter.
fn stale_inside_expiry(meta: &Map<String, Value>) -> Result<(), String> {
    let in_use = podio_state::direct::mode(meta) != podio_state::direct::Mode::Off
        || resolve("messages.direct.stale_after", None, meta)
            .is_ok_and(|r| r.source != Source::Default);
    if !in_use {
        return Ok(());
    }
    let secs = |name: &str| {
        let r = resolve(name, None, meta).ok()?;
        match duration(&r.value, true)? {
            Span::Never => None,
            Span::Secs(n) => Some(n),
        }
    };
    let stale = secs("messages.direct.stale_after");
    match (stale, secs("messages.expire_after")) {
        (Some(s), Some(e)) if s >= e => Err(format!(
            "messages.direct.stale_after ({s}s) must be shorter than messages.expire_after ({e}s)"
        )),
        _ => Ok(()),
    }
}

impl Args {
    pub(crate) fn get(key: String, repo: Option<String>) -> Args {
        Args {
            fields: Vec::new(),
            defaults: false,
            repo,
            cmd: Some(Sub::Get { key }),
        }
    }
}

pub(crate) fn run(a: Args, ctx: &Ctx) -> ExitCode {
    if !a.fields.is_empty() || (a.cmd.is_none() && !a.defaults && a.repo.is_none()) {
        return crate::records::config::run(&a.fields, ctx);
    }
    let result = match &a.cmd {
        Some(Sub::Set { key, value }) => set(key, value, ctx).map_err(|e| match e {
            Error::Invalid { message, .. } if !message.is_empty() => message,
            e => e.to_string(),
        }),
        Some(Sub::Unset { key }) => unset(key, ctx).map_err(|e| match e {
            Error::Invalid { message, .. } if !message.is_empty() => message,
            e => e.to_string(),
        }),
        Some(Sub::RemoveStrategy { names }) => remove_strategy(names, ctx).map_err(|e| match e {
            Error::Invalid { message, .. } if !message.is_empty() => message,
            e => e.to_string(),
        }),
        Some(Sub::Get { .. }) | None => show(&a, ctx),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("podio: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_meta() -> Map<String, Value> {
        Map::new()
    }

    #[test]
    fn every_key_has_a_default_that_fits_its_type() {
        for k in KEYS {
            let d: Value = serde_json::from_str(k.default)
                .unwrap_or_else(|e| panic!("{} default isn't JSON: {e}", k.name));
            assert!(
                d.is_null() || validate(k, &d).is_ok(),
                "{} default {d} doesn't fit its type",
                k.name
            );
            assert!(!k.about.is_empty(), "{} has no description", k.name);
        }
    }

    #[test]
    fn names_are_unique_and_cover_the_rfc_table() {
        let mut names: Vec<&str> = KEYS.iter().map(|k| k.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), KEYS.len(), "a key is listed twice");
        for want in [
            "page.merged_window",
            "page.stale_after",
            "messages.expire_after",
            "audit.level",
            "audit.classes",
            "audit.sample",
            "audit.outside",
            "audit.adaptive_after",
            "audit.trusted_sample",
            "audit.timeout",
            "audit.git_timeout",
            "audit.fetch_timeout",
            "audit.unshallow_timeout",
            "audit.output_tail",
            "writes.refuse_before",
            "page.person",
            "page.merged_reset",
            "page.gate_check",
            "page.gate_artifact",
            "page.session_ttl",
            "page.stepup_ttl",
            "page.github_every",
            "domains.<name>.prs",
            "gates.<name>.timeout",
            "gates.<name>.unavailable",
            "report.freshness",
            "report.github",
        ] {
            assert!(names.contains(&want), "{want} is not registered");
        }
    }

    #[test]
    fn resolution_is_repo_then_scope_then_default() {
        let repo = json!({"audit": {"sample": 25}});
        let meta = json!({"page": {"merged_window": "48h"}, "audit": {"sample": 99}});
        let meta = meta.as_object().expect("an object");
        let r = resolve("audit.sample", Some(&repo), meta).expect("known key");
        assert_eq!((r.value, r.source), (json!(25), Source::Repo));
        let r = resolve("page.merged_window", Some(&repo), meta).expect("known key");
        assert_eq!((r.value, r.source), (json!("48h"), Source::Scope));
        let r = resolve("page.stale_after", Some(&repo), meta).expect("known key");
        assert_eq!((r.value, r.source), (json!("24h"), Source::Default));
    }

    #[test]
    fn a_layer_the_key_isnt_settable_in_is_ignored() {
        let repo = json!({"page": {"merged_window": "1h"}});
        let meta = json!({"audit": {"sample": 99}});
        let meta = meta.as_object().expect("an object");
        let r = resolve("page.merged_window", Some(&repo), &no_meta()).expect("known key");
        assert_eq!(
            r.source,
            Source::Default,
            "a scope key isn't read from repo"
        );
        let r = resolve("audit.sample", None, meta).expect("known key");
        assert_eq!(
            r.source,
            Source::Default,
            "a repo key isn't read from scope"
        );
    }

    #[test]
    fn the_old_name_is_read_as_an_alias() {
        let old = json!({"audit": {"strategy": "full"}});
        let r = resolve("audit.level", Some(&old), &no_meta()).expect("known key");
        assert_eq!((r.value, r.source), (json!("full"), Source::Repo));
        let r = resolve("audit.strategy", Some(&old), &no_meta()).expect("alias");
        assert_eq!(r.key.name, "audit.level");
        let both = json!({"audit": {"strategy": "full", "level": "trust"}});
        assert_eq!(repo_raw(&both, "audit.level"), Some(&json!("trust")));
    }

    #[test]
    fn a_stored_value_of_the_wrong_type_is_invalid_and_does_not_fall_through() {
        let meta = json!({"writes": {"refuse_before": "yes"}});
        let meta = meta.as_object().expect("an object");
        let r = resolve("writes.refuse_before", None, meta).expect("known key");
        assert_eq!(
            (r.value, r.source, r.invalid),
            (Value::Null, Source::Scope, true)
        );
        assert!(
            r.problems.iter().any(|p| p.contains("true or false")),
            "no problem named"
        );
    }

    #[test]
    fn an_invalid_audit_level_reads_as_the_audit_runs_it() {
        let repo = json!({"audit": {"level": "weekly"}});
        let r = resolve("audit.level", Some(&repo), &no_meta()).expect("known key");
        assert_eq!((r.value, r.invalid), (json!("full"), true));
        let both = json!({"audit": {"strategy": "full", "level": "trust"}});
        let r = resolve("audit.level", Some(&both), &no_meta()).expect("known key");
        assert!(r.invalid && r.problems.len() == 1, "{:?}", r.problems);
        let bad = json!({"audit": {"strategy": "x", "level": "y"}});
        let r = resolve("audit.level", Some(&bad), &no_meta()).expect("known key");
        assert_eq!(r.problems.len(), 3, "{:?}", r.problems);
        let r = resolve(
            "audit.timeout",
            Some(&json!({"audit": {"timeout": "30m"}})),
            &no_meta(),
        )
        .expect("known key");
        assert!(r.invalid, "timeouts are whole seconds");
    }

    #[test]
    fn typed_input_is_validated() {
        let k = |n| find(n).expect("registered");
        assert_eq!(parse_input(k("audit.sample"), "20"), Ok(json!(20)));
        assert!(
            parse_input(k("audit.sample"), "0").is_err(),
            "below the minimum"
        );
        assert!(parse_input(k("audit.sample"), "x").is_err(), "not a number");
        assert_eq!(parse_input(k("page.stale_after"), "90m"), Ok(json!("90m")));
        assert_eq!(parse_input(k("audit.timeout"), "90"), Ok(json!(90)));
        assert_eq!(
            parse_input(k("messages.expire_after"), "3600"),
            Ok(json!(3600))
        );
        assert_eq!(
            parse_input(k("messages.expire_after"), "never"),
            Ok(json!("never"))
        );
        assert!(
            parse_input(k("page.stale_after"), "never").is_err(),
            "never only where allowed"
        );
        assert!(parse_input(k("page.stale_after"), "0m").is_err(), "zero");
        assert!(
            parse_input(k("page.stale_after"), "01h").is_err(),
            "a leading zero"
        );
        assert!(parse_input(k("page.stale_after"), "+5m").is_err(), "a sign");
        assert!(
            parse_input(k("audit.timeout"), "30m").is_err(),
            "whole seconds only"
        );
        assert!(
            parse_input(k("page.stale_after"), "soon").is_err(),
            "not a duration"
        );
        assert_eq!(parse_input(k("report.github"), "true"), Ok(json!(true)));
        assert!(parse_input(k("report.github"), "1").is_err(), "not a bool");
        assert!(
            parse_input(k("audit.level"), "weekly").is_err(),
            "not a level"
        );
        assert_eq!(
            parse_input(k("page.merged_reset"), "06:30"),
            Ok(json!("06:30"))
        );
        assert!(
            parse_input(k("page.merged_reset"), "6:30").is_err(),
            "needs two digits"
        );
        assert!(
            parse_input(k("page.merged_reset"), "24:00").is_err(),
            "no such hour"
        );
        assert_eq!(
            parse_input(k("page.person"), "rulesets, accept"),
            Ok(json!(["rulesets", "accept"]))
        );
        assert!(
            parse_input(k("page.person"), "rulesets, a").is_err(),
            "not a category"
        );
        assert!(
            parse_input(k("page.person"), " , ").is_err(),
            "an empty list"
        );
        assert_eq!(
            parse_input(k("audit.classes"), "routine=trust,guarded=full"),
            Ok(json!({"routine": "trust", "guarded": "full"}))
        );
        assert!(
            parse_input(k("audit.classes"), "routine=by-class").is_err(),
            "no nesting"
        );
        assert!(
            parse_input(k("report.freshness"), "max-age:0").is_err(),
            "zero minutes"
        );
        assert_eq!(
            parse_input(k("report.freshness"), "max-age:15"),
            Ok(json!("max-age:15"))
        );
    }

    #[test]
    fn a_domain_segment_matches_any_name() {
        assert_eq!(
            find("domains.api.prs").map(|k| k.name),
            Some("domains.<name>.prs")
        );
        assert!(find("domains..prs").is_none(), "an empty name");
        assert!(find("domains.api.merge").is_none(), "no such key");
    }

    #[test]
    fn setting_nests_under_the_key_path() {
        let mut meta = no_meta();
        meta.insert("report".into(), json!({"github": true}));
        put(&mut meta, "report.freshness", json!("on-pull"));
        put(&mut meta, "domains.api.prs", json!("web"));
        assert_eq!(
            Value::Object(meta),
            json!({"report": {"github": true, "freshness": "on-pull"}, "domains": {"api": {"prs": "web"}}})
        );
    }

    #[test]
    fn a_trust_word_is_the_rule_and_moves_when_a_floor_is_set_under_it() {
        let key = find("strategies.pool.trust").expect("the older name");
        assert_eq!(key.name, "strategies.<name>.trust.rule");
        assert_eq!(
            concrete(key, "strategies.pool.trust"),
            "strategies.pool.trust.rule"
        );
        let mut meta = no_meta();
        put(&mut meta, "strategies.pool.trust", json!("review"));
        let rule = |m: &Map<String, Value>| {
            resolve("strategies.pool.trust.rule", None, m)
                .expect("a key")
                .value
        };
        assert_eq!(rule(&meta), json!("review"));
        put(
            &mut meta,
            "strategies.pool.trust.floor.min_rating",
            json!(4.5),
        );
        assert_eq!(
            Value::Object(meta.clone()),
            json!({"strategies": {"pool": {"trust": {"rule": "review", "floor": {"min_rating": 4.5}}}}})
        );
        assert_eq!(rule(&meta), json!("review"));
        let floor = resolve("strategies.pool.trust.floor.min_rating", None, &meta).expect("a key");
        assert_eq!((floor.value, floor.invalid), (json!(4.5), false));
        let jobs = resolve(
            "strategies.pool.trust.classes.guarded.floor.min_completed_jobs",
            None,
            &meta,
        )
        .expect("a key");
        assert_eq!((jobs.value, jobs.source), (Value::Null, Source::Default));
    }

    #[test]
    fn ratings_are_numbers_up_to_five() {
        let key = find("strategies.x.trust.floor.min_rating").expect("a key");
        assert_eq!(parse_input(key, "3"), Ok(json!(3)));
        assert_eq!(parse_input(key, "4.5"), Ok(json!(4.5)));
        for bad in ["5.5", "-1", "nan", "inf", "1e0", "", "three"] {
            assert!(parse_input(key, bad).is_err(), "{bad}");
        }
        assert_eq!(
            default_value("strategies.x.trust.floor.min_completed_jobs"),
            json!(5)
        );
        assert_eq!(
            default_value("strategies.x.trust.floor.min_rating"),
            json!(3)
        );
    }

    #[test]
    fn the_spec_lists_exactly_the_registry() {
        let spec = include_str!("../../../spec/config.md");
        let rows: Vec<Vec<&str>> = spec
            .lines()
            .filter(|l| l.starts_with("| `"))
            .map(|l| {
                l.trim_matches('|')
                    .split('|')
                    .map(|c| c.trim().trim_matches('`'))
                    .collect()
            })
            .collect();
        let want: Vec<Vec<String>> = KEYS
            .iter()
            .map(|k| {
                let default = match default_of(k) {
                    Value::Null => "unset".to_string(),
                    Value::String(s) => s,
                    v => v.to_string(),
                };
                vec![
                    k.name.to_string(),
                    k.kind.label().to_string(),
                    default,
                    k.wher.label().to_string(),
                    k.about.to_string(),
                ]
            })
            .collect();
        let got: Vec<Vec<String>> = rows
            .iter()
            .map(|r| r.iter().map(ToString::to_string).collect())
            .collect();
        assert_eq!(got, want, "spec/config.md and the registry differ");
    }
}
