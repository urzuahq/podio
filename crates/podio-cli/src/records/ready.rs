use std::sync::LazyLock;

use podio_state::Collection;
use regex::Regex;
use serde_json::{json, Map, Value};

use super::common::{claim, die, domain_of, guard_owner, now, obj, out, py_str, text, Res};
use super::derive::todo_open;
use super::github::{declares_gates, gh, merge_repo, parse_merge, Probe};
use crate::scope::Ctx;

const RED: [&str; 5] = [
    "FAILURE",
    "ERROR",
    "TIMED_OUT",
    "CANCELLED",
    "ACTION_REQUIRED",
];
const PENDING: [&str; 5] = ["PENDING", "QUEUED", "IN_PROGRESS", "EXPECTED", ""];

static SHA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{7,40}$").expect("pattern compiles"));
static PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([A-Za-z0-9](?:[A-Za-z0-9-]{0,38}))/([A-Za-z0-9._-]{1,100})/pull/([1-9][0-9]{0,9})$")
        .expect("pattern compiles")
});
static REPO_OF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([^/]+/[^/]+)/pull/(\d+)").expect("pattern compiles")
});

#[derive(clap::Args)]
pub struct Args {
    /// <pr url>@<head sha>
    #[arg(value_name = "URL@SHA")]
    target: String,
    #[arg(long)]
    why: Option<String>,
    /// central only: the owning domain.
    #[arg(long)]
    domain: Option<String>,
    /// An Approve card: the page approves the PR as the user and never merges it.
    #[arg(long)]
    approve_only: bool,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    text(v, k).unwrap_or("")
}

fn check_state(c: &Value) -> String {
    ["conclusion", "state", "status"]
        .iter()
        .find_map(|k| text(c, k).filter(|x| !x.is_empty()))
        .unwrap_or("")
        .to_uppercase()
}

fn check_name(c: &Value) -> String {
    ["name", "context"]
        .iter()
        .find_map(|k| text(c, k).filter(|x| !x.is_empty()))
        .unwrap_or("?")
        .to_string()
}

/// One check per workflow and job: a newer run supersedes older ones.
fn latest_checks(rollup: Option<&Value>) -> Vec<&Value> {
    let mut latest: Vec<((String, String), String, &Value)> = vec![];
    for c in rollup.and_then(Value::as_array).into_iter().flatten() {
        let name = [text(c, "name"), text(c, "context")]
            .into_iter()
            .flatten()
            .find(|x| !x.is_empty())
            .unwrap_or("");
        let key = (s(c, "workflowName").to_string(), name.to_string());
        let mut when = [text(c, "startedAt"), text(c, "createdAt")]
            .into_iter()
            .flatten()
            .find(|x| !x.is_empty())
            .unwrap_or("")
            .to_string();
        if matches!(
            s(c, "status").to_uppercase().as_str(),
            "QUEUED" | "PENDING" | "WAITING" | "REQUESTED"
        ) || when.starts_with("0001")
        {
            when = "9999".into();
        }
        match latest.iter_mut().find(|(k, _, _)| *k == key) {
            Some(e) if when >= e.1 => {
                e.1 = when;
                e.2 = c;
            }
            Some(_) => {}
            None => latest.push((key, when, c)),
        }
    }
    latest.into_iter().map(|(_, _, c)| c).collect()
}

fn gh_login() -> Option<String> {
    let (ok, me, _) = gh(&["api", "user", "--jq", ".login"]);
    ok.then(|| me.trim().to_lowercase())
}

fn author(v: &Value) -> String {
    v.get("author")
        .and_then(|a| a.get("login"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase()
}

/// Whether `me` has an APPROVED review at `head`; unreadable reviews count as approved.
fn approved_by(pr: &Value, head: &str, me: &str) -> bool {
    let mine: Vec<&Value> = pr
        .get("latestReviews")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|r| author(r) == me && s(r, "state") == "APPROVED")
        .collect();
    if mine.iter().any(|r| {
        r.get("commit")
            .and_then(|c| c.get("oid"))
            .and_then(Value::as_str)
            == Some(head)
    }) {
        return true;
    }
    let url = s(pr, "url");
    if mine.is_empty() || !PR_URL.is_match(url) {
        return false;
    }
    let Some(m) = REPO_OF.captures(url) else {
        return false;
    };
    let number: u64 = m[2].parse().unwrap_or(0);
    let path = format!("repos/{}/pulls/{number}/reviews?per_page=100", &m[1]);
    let (ok, so, _) = gh(&[
        "api",
        "--paginate",
        &path,
        "--jq",
        ".[] | select(.state == \"APPROVED\") | [.user.login, .commit_id] | @tsv",
    ]);
    !ok || so.lines().any(|line| {
        let parts: Vec<&str> = line.split('\t').collect();
        parts[0].to_lowercase() == me && parts.last() == Some(&head)
    })
}

fn needs_user_approval(pr: &Value, head: &str, me: Option<&str>) -> bool {
    let Some(me) = me.filter(|m| !m.is_empty()) else {
        return false;
    };
    if s(pr, "reviewDecision") == "APPROVED" || author(pr) == me {
        return false;
    }
    !approved_by(pr, head, me)
}

fn short(x: &str) -> String {
    x.chars().take(7).collect()
}

pub fn run(a: Args, ctx: &Ctx) -> Res {
    let actor = super::actor(ctx)?;
    let (url, sha) = a.target.rsplit_once('@').unwrap_or(("", &a.target));
    if url.is_empty() || !SHA.is_match(sha) {
        return die("ready needs <pr url>@<head sha>");
    }
    let probe = Probe::fetch(merge_repo(&format!("{url}@{}", "0".repeat(40))));
    parse_merge(&format!("{url}@{}", "0".repeat(40)), &probe)?;
    let (ok, so, se) = gh(&[
        "pr",
        "view",
        url,
        "--json",
        "url,state,headRefOid,title,isDraft,mergeable,statusCheckRollup,number,reviewDecision,author,latestReviews",
    ]);
    let pr = if ok {
        serde_json::from_str::<Value>(&so)
            .ok()
            .filter(|v| super::common::is_set(Some(v)))
    } else {
        None
    };
    let Some(pr) = pr else {
        let why = if se.is_empty() {
            "no JSON from gh"
        } else {
            &se
        };
        return die(format!("gh pr view failed: {why}"));
    };
    let head = s(&pr, "headRefOid").to_string();
    if s(&pr, "state") != "OPEN" {
        return die(format!(
            "the PR is {}, not open",
            py_str(pr.get("state")).to_lowercase()
        ));
    }
    if !head.starts_with(sha) {
        return die(format!(
            "head moved: the PR is at {}, not {}",
            short(&head),
            short(sha)
        ));
    }
    if super::common::is_set(pr.get("isDraft")) {
        return die("the PR is a draft");
    }
    if s(&pr, "mergeable") == "CONFLICTING" {
        return die("the PR has conflicts");
    }
    let checks = latest_checks(pr.get("statusCheckRollup"));
    let red: Vec<String> = checks
        .iter()
        .filter(|c| RED.contains(&check_state(c).as_str()))
        .map(|c| check_name(c))
        .collect();
    let needs_approval = !red.is_empty() && needs_user_approval(&pr, &head, gh_login().as_deref());
    if !red.is_empty() && !needs_approval {
        return die("checks are red");
    }
    let pending: Vec<String> = checks
        .iter()
        .filter(|c| PENDING.contains(&check_state(c).as_str()))
        .map(|c| check_name(c))
        .collect();
    let repo_full = REPO_OF
        .captures(url)
        .map(|m| m[1].to_string())
        .unwrap_or_default();
    match declares_gates(&repo_full) {
        Err(e) => return die(format!("gates: {e}")),
        // Gates are layer 4 (MILE-3); a card that ignored them would arm a button they hold back.
        Ok(true) => {
            return die(format!(
                "gates: {repo_full} declares gates, which this engine doesn't run yet; use the running engine for this PR"
            ))
        }
        Ok(false) => {}
    }
    let dom = domain_of(&actor).map(str::to_string).or(a.domain.clone());
    let repo_name = url.split('/').nth(4).unwrap_or("");
    let title = format!(
        "{} {repo_name}#{}: {}",
        if a.approve_only { "Approve" } else { "Merge" },
        py_str(pr.get("number")),
        py_str(pr.get("title"))
    );
    let (id, merge) = super::write(ctx, |st, actor| {
        let mut merge = parse_merge(&format!("{url}@{head}"), &probe)?;
        let m = obj(&mut merge);
        if needs_approval {
            m.insert("needs_approval".into(), json!(true));
            m.insert("red".into(), json!(red));
        }
        if !pending.is_empty() {
            m.insert("when_green".into(), json!(true));
            m.insert(
                "pending".into(),
                json!(pending.iter().take(20).collect::<Vec<_>>()),
            );
        }
        if a.approve_only {
            m.insert("approve_only".into(), json!(true));
        }
        let found = st.list(Collection::Todos).iter().position(|x| {
            todo_open(x)
                && x.get("merge")
                    .and_then(|m| m.get("url"))
                    .and_then(Value::as_str)
                    == Some(url)
        });
        let i = match found {
            Some(i) => {
                guard_owner(actor, &st.list(Collection::Todos)[i], "todo")?;
                let t = &mut st.list_mut(Collection::Todos)[i];
                let old = t.get("merge").cloned().unwrap_or(Value::Null);
                let mut changes = vec![];
                for k in ["awaiting", "queued", "auto"] {
                    let same = old
                        .get(k)
                        .and_then(|x| x.get("head"))
                        .and_then(Value::as_str)
                        == Some(head.as_str());
                    if same && !a.approve_only {
                        obj(&mut merge).insert(k.into(), old[k].clone());
                    }
                }
                let o = obj(t);
                if old.get("head").and_then(Value::as_str) != Some(head.as_str()) {
                    changes.push(format!(
                        "re-pinned from {} to {}",
                        short(&py_str(old.get("head"))),
                        short(&head)
                    ));
                    o.shift_remove("merge_check");
                }
                if super::common::is_set(old.get("approve_only")) != a.approve_only {
                    changes.push(format!(
                        "switched to {}",
                        if a.approve_only {
                            "approve only"
                        } else {
                            "merge"
                        }
                    ));
                    o.insert("title".into(), json!(title));
                }
                let edited = now();
                o.insert("merge".into(), merge.clone());
                o.insert("edited".into(), json!(edited));
                if !changes.is_empty() {
                    let note = json!({"when": edited, "via": "ready", "text": changes.join("; ")});
                    match o.get_mut("notes").and_then(Value::as_array_mut) {
                        Some(n) => n.push(note),
                        None => {
                            o.insert("notes".into(), json!([note]));
                        }
                    }
                }
                if let Some(w) = a.why.as_deref().filter(|w| !w.is_empty()) {
                    o.insert("why".into(), json!(w));
                }
                i
            }
            None => {
                let mut t = Map::new();
                t.insert("id".into(), st.next_id().into());
                t.insert("title".into(), json!(title));
                t.insert("since".into(), json!(now()));
                t.insert("merge".into(), merge.clone());
                t.insert("size".into(), json!("1 tap"));
                if let Some(w) = a.why.as_deref().filter(|w| !w.is_empty()) {
                    t.insert("why".into(), json!(w));
                }
                if let Some(d) = dom.as_deref().filter(|d| !d.is_empty()) {
                    t.insert("domain".into(), json!(d));
                }
                let mut t = Value::Object(t);
                claim(actor, &mut t, "todo")?;
                st.list_mut(Collection::Todos).push(t);
                st.list(Collection::Todos).len() - 1
            }
        };
        let t = &mut st.list_mut(Collection::Todos)[i];
        obj(t).shift_remove("gates");
        Ok((t.get("id").cloned().unwrap_or(Value::Null), merge))
    })?;
    let mut res = Map::new();
    res.insert("todo".into(), id);
    res.insert("merge".into(), merge);
    let notes: Vec<String> = [
        needs_approval.then(|| {
            format!(
                "the card waits on the user's approval; red until approved: {}",
                red.join(", ")
            )
        }),
        (!pending.is_empty()).then(|| {
            format!(
                "checks running: {}; the user's tap merges it when green",
                pending.join(", ")
            )
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !notes.is_empty() {
        res.insert("note".into(), json!(notes.join("; ")));
    }
    out(&Value::Object(res));
    Ok(())
}
