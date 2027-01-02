use std::io::Read;
use std::sync::LazyLock;

use podio_state::{Collection, State};
use regex::Regex;
use serde_json::{json, Value};

use podio_state::Actor;

use super::clock;
use super::common::{die, domain_of, find, is_set, log_change, now, obj, out, py_str, text, Res};
use super::derive::{observe_report, pr_open, todo_open, uncovered_prs};
use super::github::gh as gh_cli;
use super::policy::{
    agent_mergeable_classes, agent_rules_path, carved_out, files_class, merged_by, not_independent,
};
use super::verdict::{self, Answer, Claim};
use crate::scope::Ctx;
use crate::web::merge_gh::{self as gh, hold_handoff, Withdrawn};

static PR_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https://github\.com/([^/]+/[^/]+)/pull/(\d+)").expect("pattern compiles")
});

#[derive(clap::Subcommand)]
pub(crate) enum Verb {
    /// Track a PR: its owning domain and risk class.
    Add {
        url: String,
        #[arg(long)]
        domain: Option<String>,
        /// The repo's own class name, from garita.
        #[arg(long = "class")]
        klass: Option<String>,
        /// garita says this class needs no person to merge.
        #[arg(long)]
        no_person: bool,
        /// Read class and needs-person from a garita report; - for stdin.
        #[arg(long, value_name = "FILE")]
        garita: Option<String>,
        /// Asks for the protected carve-out: the PR's paths are then read from GitHub and stored. Without
        /// them, or when GitHub can't be read, a guarded PR stays the person's.
        #[arg(long = "file", value_name = "PATH")]
        files: Vec<String>,
    },
    /// Record an independent agent review of a PR at one head, as the acting agent.
    Review {
        url: String,
        /// The head commit reviewed, 40 hex characters.
        #[arg(long)]
        head: String,
        /// The review found nothing to fix.
        #[arg(long, conflicts_with = "findings")]
        clean: bool,
        /// What the review found; the head isn't clean.
        #[arg(long)]
        findings: Option<String>,
    },
    /// Merge a protected workflow or agent-rules PR at its head, once a clean independent review
    /// of that head is recorded and every required check is green there.
    AgentMerge {
        url: String,
        #[arg(long)]
        head: String,
    },
    /// Record the class the person gave a PR, while the repo is observed.
    UserClass {
        url: String,
        #[arg(long = "class")]
        klass: Option<String>,
    },
    /// Stop observing a repo: its class verdicts are enforced.
    ObserveOff { url: String },
    /// Stop tracking a PR.
    Rm { url: String },
    /// Hold a PR: it may not merge until another PR merges or a time passes.
    Hold {
        /// The held PR: its URL, or its number when one tracked PR has it.
        pr: String,
        /// The PR, in the same repo, that must merge first.
        #[arg(long, value_name = "PR#", conflicts_with = "until")]
        until_pr: Option<String>,
        /// The time the hold lapses.
        #[arg(long, value_name = "TIME")]
        until: Option<String>,
        #[arg(long)]
        reason: Option<String>,
        /// Remove the hold.
        #[arg(long, conflicts_with_all = ["until_pr", "until", "reason"])]
        clear: bool,
        /// The message that prompted this, recorded on the event.
        #[arg(long, value_name = "ID")]
        message: Option<String>,
    },
    /// Merge a PR only after each listed PR, in the same repo, has merged or closed.
    After {
        pr: String,
        #[arg(value_name = "PR#")]
        prs: Vec<String>,
        /// Remove the order.
        #[arg(long, conflicts_with = "prs")]
        clear: bool,
        #[arg(long, value_name = "ID")]
        message: Option<String>,
    },
    /// Tracked pull requests.
    List {
        /// Open PRs with no Merge or Approve card.
        #[arg(long)]
        uncovered: bool,
    },
}

/// The row `pr add --class unknown` writes, for a PR that has a Merge card and no record: no class
/// is known, so a person is needed. An existing row is left as it is.
pub(super) fn record_unclassified(st: &mut State, url: &str, domain: Option<&str>) -> bool {
    let Some(m) = PR_URL.captures(url) else {
        return false;
    };
    if st
        .list(Collection::Prs)
        .iter()
        .any(|p| text(p, "url") == Some(url))
    {
        return false;
    }
    st.list_mut(Collection::Prs).push(json!({
        "url": url,
        "repo": &m[1],
        "number": m[2].parse::<i64>().unwrap_or(0),
        "added": now(),
        "domain": domain.filter(|d| *d != "central").map_or(Value::Null, Value::from),
        "needs_person": true,
        "class": "unknown",
    }));
    true
}

fn garita_report(source: &str) -> Res<Value> {
    let read = if source == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map(|_| s)
    } else {
        std::fs::read_to_string(source)
    };
    let doc = read
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()));
    match doc {
        Ok(d) => Ok(d),
        Err(e) => die(format!("--garita: cannot read a JSON report: {e}")),
    }
}

/// The tracked PR `arg` names: its URL, or a number only one tracked PR has.
fn pr_index(st: &State, arg: &str) -> Res<usize> {
    if PR_URL.is_match(arg) {
        return find(st, Collection::Prs, "url", arg, "PR");
    }
    let n = number(arg)?;
    let hits: Vec<usize> = st
        .list(Collection::Prs)
        .iter()
        .enumerate()
        .filter(|(_, p)| p.get("number").and_then(Value::as_i64) == Some(n))
        .map(|(i, _)| i)
        .collect();
    match hits[..] {
        [i] => Ok(i),
        [] => die(format!("no tracked PR #{n}")),
        _ => die(format!("several tracked PRs are #{n}; name it by its URL")),
    }
}

fn number(arg: &str) -> Res<i64> {
    match arg.trim_start_matches('#').parse::<i64>() {
        Ok(n) if n > 0 => Ok(n),
        _ => die(format!("not a PR number or URL: {arg}")),
    }
}

/// The number of the PR `arg` names in `repo`, which a hold or order may only name.
fn number_in(repo: &str, arg: &str) -> Res<i64> {
    let Some(m) = PR_URL.captures(arg) else {
        return number(arg);
    };
    if &m[1] != repo {
        return die(format!(
            "{arg} is in {}; a hold or order names a PR in {repo}",
            &m[1]
        ));
    }
    number(&m[2])
}

/// Whether GitHub holds the merge of `url` for an open Merge card: queued, or auto-merge on.
fn handed_to_github(st: &State, url: &str) -> bool {
    st.list(Collection::Todos).iter().any(|t| {
        let m = &t["merge"];
        todo_open(t)
            && text(m, "url") == Some(url)
            && ["queued", "auto"]
                .iter()
                .any(|k| m[*k].is_object() && m[*k]["head"] == m["head"])
    })
}

/// Sets or clears `field` on the PR `arg` names with `value`, and logs `pr.<field>` naming the
/// actor and the prompting message. Setting it on a PR GitHub would merge by itself first turns
/// that off, and records the hold only once GitHub answered.
fn set_wait(
    ctx: &Ctx,
    arg: &str,
    field: &str,
    message: Option<&str>,
    value: impl Fn(&str, i64, &Actor) -> Res<Option<Value>>,
) -> Res<Value> {
    let actor = super::actor(ctx)?;
    let mut store = ctx.open().or_else(die)?;
    let apply = |st: &mut State| -> Res<(usize, Option<bool>, String)> {
        let i = pr_index(st, arg)?;
        let p = &st.list(Collection::Prs)[i];
        let repo = py_str(p.get("repo"));
        let url = py_str(p.get("url"));
        let own = p.get("number").and_then(Value::as_i64).unwrap_or(0);
        let v = value(&repo, own, &actor)?;
        let setting = v.is_some() && pr_open(p);
        let pr = obj(&mut st.list_mut(Collection::Prs)[i]);
        match v {
            Some(v) => pr.insert(field.into(), v),
            None => pr.shift_remove(field),
        };
        if !pr.contains_key("hold") && !pr.contains_key("after") {
            pr.shift_remove("handoff");
        }
        Ok((i, setting.then(|| handed_to_github(st, &url)), url))
    };
    // The store checks the change, then it is dropped: GitHub is asked outside any write.
    let mut probed = None;
    let checked = store.edit_then(&actor, apply, |d, _| -> Res<()> {
        probed = Some(d);
        die("checked")
    });
    let Some((_, hint, url)) = probed else {
        return checked.map(|()| Value::Null);
    };
    let handoff = hint.and_then(|hint| hold_handoff(&url, hint)).map(|w| {
        let mut h = match w {
            Withdrawn::Off => json!({"state": "off"}),
            Withdrawn::Merged(sha) => json!({"state": "too_late", "merged": sha}),
            Withdrawn::Unknown(why) => json!({"state": "unknown", "why": why}),
        };
        h["at"] = json!(now());
        h
    });
    let pr = store.edit(&actor, |st| {
        let (i, _, _) = apply(st)?;
        if let Some(h) = &handoff {
            obj(&mut st.list_mut(Collection::Prs)[i]).insert("handoff".into(), h.clone());
        }
        Ok(st.list(Collection::Prs)[i].clone())
    })?;
    let message = message.map(|m| m.parse::<i64>().map_or_else(|_| json!(m), Value::from));
    let event = json!({"url": pr["url"], field: pr.get(field), "by": actor.to_string(),
                       "message": message, "handoff": pr.get("handoff")});
    let url = py_str(pr.get("url"));
    store.append_event(&actor, &format!("pr.{field}"), Some(&url), &event)?;
    if pr["handoff"]["state"] == "too_late" {
        out(&pr);
        return die(format!(
            "too late: GitHub already merged {url} as {}; the merge stands",
            py_str(pr["handoff"].get("merged"))
        ));
    }
    Ok(pr)
}

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    match verb {
        Verb::Hold {
            pr,
            until_pr,
            until,
            reason,
            clear,
            message,
        } => {
            if !clear && until_pr.is_none() && until.is_none() {
                return die("pr hold needs --until-pr <pr#>, --until <time> or --clear");
            }
            let until = match until.as_deref() {
                Some(t) => match clock::parse(t) {
                    Some(s) => Some(clock::iso(s)),
                    None => return die(format!("--until: not a time: {t}")),
                },
                None => None,
            };
            let doc = set_wait(ctx, &pr, "hold", message.as_deref(), |repo, own, actor| {
                if clear {
                    return Ok(None);
                }
                let mut h = json!({"by": actor.to_string(), "at": now()});
                if let Some(p) = &until_pr {
                    let n = number_in(repo, p)?;
                    if n == own {
                        return die("a PR can't wait on itself");
                    }
                    h["until_pr"] = json!(n);
                }
                if let Some(t) = &until {
                    h["until"] = json!(t);
                }
                if let Some(r) = reason.as_deref().filter(|r| !r.is_empty()) {
                    h["reason"] = json!(r);
                }
                Ok(Some(h))
            })?;
            out(&doc);
            Ok(())
        }
        Verb::After {
            pr,
            prs,
            clear,
            message,
        } => {
            if !clear && prs.is_empty() {
                return die("pr after needs the PRs to merge first, or --clear");
            }
            let doc = set_wait(ctx, &pr, "after", message.as_deref(), |repo, own, _| {
                if clear {
                    return Ok(None);
                }
                let mut ns = Vec::new();
                for p in &prs {
                    let n = number_in(repo, p)?;
                    if n == own {
                        return die("a PR can't wait on itself");
                    }
                    if !ns.contains(&n) {
                        ns.push(n);
                    }
                }
                Ok(Some(json!(ns)))
            })?;
            out(&doc);
            Ok(())
        }
        Verb::List { uncovered } => {
            let store = super::read(ctx)?;
            let mut docs = if uncovered {
                uncovered_prs(&store.read()?).into_iter().cloned().collect()
            } else {
                store.list(Collection::Prs)?
            };
            add_reviews(&store, &mut docs)?;
            out(&Value::Array(docs));
            Ok(())
        }
        Verb::Add {
            url,
            domain,
            klass,
            no_person,
            garita,
            files,
        } => {
            let report = garita.as_deref().map(garita_report).transpose()?;
            if !PR_URL.is_match(&url) {
                return die(format!("not a GitHub PR URL: {url}"));
            }
            // The caller's list only asks for the carve-out; what's stored is GitHub's, so merged_by never rests on a claim.
            let (files, unverified) = if files.is_empty() {
                (files, None)
            } else {
                match gh::pr_files_now(&url) {
                    Ok(f) => (f, None),
                    Err(e) => (Vec::new(), Some(e)),
                }
            };
            let flagged = klass.is_some() || no_person;
            let (mut klass, mut no_person, mut verdict) = (klass, no_person, None);
            let mut claim = flagged.then(|| Claim {
                class: klass.clone(),
                needs_person: !no_person,
            });
            if let Some(doc) = &report {
                let not_run = text(doc, "status") == Some("not-run");
                if !(doc.is_object() && (doc.get("risk").is_some() || not_run)) {
                    return die("--garita: the report has no risk key; use the output of `garita risk` or a run report");
                }
                let risk = doc
                    .get("risk")
                    .filter(|r| is_set(Some(r)))
                    .cloned()
                    .unwrap_or(json!({}));
                let class = text(&risk, "class").filter(|c| !c.is_empty());
                klass = Some(class.unwrap_or("unknown").to_string());
                no_person = risk.get("needs_person") == Some(&Value::Bool(false));
                claim = class.map(|c| Claim {
                    class: Some(c.to_string()),
                    needs_person: !no_person,
                });
                let source = text(&risk, "source")
                    .filter(|s| !s.is_empty())
                    .unwrap_or(if not_run { "not-run" } else { "none" });
                verdict = Some(verdict::field(&risk, source, text(doc, "commit")));
            }
            let who = super::actor(ctx)?;
            let by_domain = domain_of(&who).is_some();
            let head = if by_domain { None } else { head_now(&url).ok() };
            if !by_domain {
                // What central records by hand, or from a report that names no commit, is for the head now.
                let v = verdict.get_or_insert_with(|| json!({"source": "recorded"}));
                if let (None, Some(h)) = (v.get("head"), &head) {
                    v["head"] = json!(h);
                }
            }
            super::write(ctx, |st, actor| {
                let Some(m) = PR_URL.captures(&url) else {
                    return die(format!("not a GitHub PR URL: {url}"));
                };
                let (repo, number) = (m[1].to_string(), m[2].parse::<i64>().unwrap_or(0));
                let dom = domain_of(actor);
                let existing = st
                    .list(Collection::Prs)
                    .iter()
                    .find(|p| text(p, "url") == Some(&url))
                    .cloned();
                let mut domain = domain;
                let mut handed = None;
                let ownerless = existing
                    .as_ref()
                    .filter(|e| dom.is_some() && e.get("domain").is_none_or(Value::is_null));
                if let Some(e) = ownerless {
                    let kept = py_str(e.get("class"));
                    let kept_no_person = !e.get("needs_person").is_none_or(|v| is_set(Some(v)));
                    let who = dom.unwrap_or_default();
                    if report.is_none() && flagged {
                        return die(format!(
                            "domain/{who} may take over a PR nobody owns, but central records its class and whether it needs a person: leave out --class and --no-person"
                        ));
                    }
                    if report.is_some()
                        && (klass.as_deref() != Some(kept.as_str()) || no_person != kept_no_person)
                    {
                        return die(format!(
                            "domain/{who} may take over a PR nobody owns, but this --garita report would change its class or whether it needs a person; central records those"
                        ));
                    }
                }
                if let Some(dom) = dom {
                    if domain.as_deref().is_some_and(|d| d != dom) {
                        let owners = st.meta.get("pr_owners").filter(|o| is_set(Some(o)));
                        let named = |k: &str| {
                            owners
                                .and_then(|o| o.get(k))
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                        };
                        let target = named(&repo).or_else(|| named("*"));
                        let foreign = existing.as_ref().is_some_and(|e| {
                            e.get("domain")
                                .is_some_and(|d| !d.is_null() && d.as_str() != Some(dom))
                        });
                        if domain.as_deref() != target || foreign {
                            return die(format!(
                                "domain/{dom} records only its own PRs{}",
                                target.map_or(String::new(), |t| format!(
                                    "; it may hand one of its own to {t}, which owns PR work for {repo}"
                                ))
                            ));
                        }
                        handed = Some(dom.to_string());
                    } else {
                        domain = Some(dom.to_string());
                    }
                }
                let klass = klass.filter(|k| !k.is_empty());
                if !by_domain && klass.is_none() {
                    return die("pr add needs --garita (the report from `garita risk`), or --class with the name garita gave it (or 'unknown')");
                }
                if let Some(d) = domain.as_deref().filter(|d| !d.is_empty()) {
                    find(st, Collection::Threads, "name", d, "thread")?;
                }
                let at = if let Some(i) = st
                    .list(Collection::Prs)
                    .iter()
                    .position(|p| text(p, "url") == Some(&url))
                {
                    i
                } else {
                    st.list_mut(Collection::Prs).push(
                        json!({"url": url, "repo": repo, "number": number, "added": now(),
                            "needs_person": true, "class": "unknown"}),
                    );
                    st.list(Collection::Prs).len() - 1
                };
                {
                    let pr = obj(&mut st.list_mut(Collection::Prs)[at]);
                    pr.insert(
                        "domain".into(),
                        domain.clone().map_or(Value::Null, Value::from),
                    );
                    if !by_domain {
                        pr.insert("needs_person".into(), json!(!no_person));
                        pr.insert("class".into(), json!(klass));
                        pr.insert("garita".into(), json!(verdict));
                        set_files(pr, &files);
                    }
                    if let Some(h) = &handed {
                        pr.insert("handed_by".into(), json!(h));
                    }
                }
                let was = existing.as_ref().and_then(|e| text(e, "domain"));
                if let (Some(was), Some(now)) = (was, domain.as_deref()) {
                    hand_cards(st, &url, was, now);
                }
                if let Some(h) = &handed {
                    log_change(
                        st,
                        &format!(
                            "{h} handed {repo}#{number} to {}, which owns PR work for it.",
                            domain.as_deref().unwrap_or("None")
                        ),
                    );
                }
                Ok(())
            })?;
            // A domain's word never lowers a verdict: garita is asked at the head, and its answer recorded.
            let asked = by_domain.then(|| verdict::ask(&url));
            let (writer, head) = match &asked {
                Some(a) => (verdict::writer(), a.head.clone()),
                None => (who, head),
            };
            let unknown = asked.as_ref().and_then(|a| match &a.answer {
                Answer::Unknown(why) => Some(why.clone()),
                _ => None,
            });
            let judge = |st: &mut State| -> Res<Value> {
                let held = super::page::guarded(st);
                let at = find(st, Collection::Prs, "url", &url, "PR")?;
                if let Some(a) = &asked {
                    let pr = obj(&mut st.list_mut(Collection::Prs)[at]);
                    verdict::apply(&held, pr, a, claim.as_ref());
                    set_files(pr, &files);
                }
                let mut pr = st.list(Collection::Prs)[at].clone();
                let by = merged_by(st, &pr, head.as_deref().filter(|_| unknown.is_none()));
                let carved = by == "domain"
                    && carved_out(st, &pr)
                    && ["class", "user_class"]
                        .iter()
                        .filter_map(|k| text(&pr, k))
                        .any(|c| held.iter().any(|g| g == c));
                obj(&mut pr).insert("merged_by".into(), json!(by));
                if carved {
                    obj(&mut pr).insert(
                        "agent_merge_needs".into(),
                        json!({"needs_review": true, "needs_checks": true,
                            "via": "podio pr agent-merge <url> --head <sha>"}),
                    );
                }
                Ok(pr)
            };
            let mut store = ctx.open().or_else(die)?;
            let mut result = if asked.is_some() {
                store.edit(&writer, judge)?
            } else {
                judge(&mut store.read()?)?
            };
            if let Some(why) = &unknown {
                obj(&mut result).insert("unjudged".into(), json!(why));
            }
            if let Some(why) = unverified {
                obj(&mut result).insert("files_unverified".into(), json!(why));
            }
            out(&result);
            Ok(())
        }
        Verb::Review {
            url,
            head,
            clean,
            findings,
        } => review(ctx, &url, &head, clean, findings),
        Verb::AgentMerge { url, head } => agent_merge(ctx, &url, &head),
        Verb::UserClass { url, klass } => {
            let result = super::write(ctx, |st, actor| {
                let i = find(st, Collection::Prs, "url", &url, "PR")?;
                if domain_of(actor).is_some() {
                    return die(format!(
                        "{actor} can't record the class the person gave a PR; central does"
                    ));
                }
                let Some(klass) = klass.filter(|k| !k.is_empty()) else {
                    return die("user-class needs --class, one of the repo's own class names");
                };
                let pr = &mut st.list_mut(Collection::Prs)[i];
                obj(pr).insert("user_class".into(), json!(klass));
                let matched = pr.get("class") == Some(&json!(klass));
                let repo = py_str(pr.get("repo"));
                let mut report = json!({"url": url, "matched": matched});
                for (k, v) in observe_report(st, &repo).as_object().into_iter().flatten() {
                    obj(&mut report).insert(k.clone(), v.clone());
                }
                Ok(report)
            })?;
            out(&result);
            Ok(())
        }
        Verb::Rm { url } => {
            super::write(ctx, |st, _| {
                let i = find(st, Collection::Prs, "url", &url, "PR")?;
                st.list_mut(Collection::Prs).remove(i);
                Ok(())
            })?;
            out(&json!({"removed": url}));
            Ok(())
        }
        Verb::ObserveOff { url } => {
            let list = super::write(ctx, |st, _| {
                let seen = st
                    .list(Collection::ObserveOff)
                    .iter()
                    .any(|r| r.as_str() == Some(&url));
                if !seen {
                    st.list_mut(Collection::ObserveOff).push(json!(url));
                    log_change(st, &format!("Observe mode switched off for {url}."));
                }
                Ok(st.list(Collection::ObserveOff).to_vec())
            })?;
            out(&json!({"observe_off": list}));
            Ok(())
        }
    }
}

/// Gives the open cards `was` has for the PR at `url` to its next owner, as they are.
fn hand_cards(st: &mut State, url: &str, was: &str, now: &str) {
    for t in st.list_mut(Collection::Todos) {
        if was != now
            && todo_open(t)
            && text(&t["merge"], "url") == Some(url)
            && text(t, "owner") == Some(was)
        {
            t["domain"] = json!(now);
            t["owner"] = json!(now);
        }
    }
}

fn full_sha(head: &str) -> Res<()> {
    if head.len() == 40 && head.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        die(format!(
            "--head {head}: the full 40-character lowercase commit sha"
        ))
    }
}

fn set_files(pr: &mut serde_json::Map<String, Value>, files: &[String]) {
    if files.is_empty() {
        pr.shift_remove("files");
    } else {
        pr.insert("files".into(), json!(files));
    }
}

/// The PR's head on GitHub now.
fn head_now(url: &str) -> Result<String, String> {
    let (ok, so, se) = gh_cli(&["pr", "view", url, "--json", "headRefOid"]);
    ok.then(|| serde_json::from_str::<Value>(&so).ok())
        .flatten()
        .and_then(|v| text(&v, "headRefOid").map(str::to_string))
        .ok_or(if se.is_empty() {
            "no JSON from gh".into()
        } else {
            se
        })
}

/// `event`'s review of `pr` for a listing, and whether it is of `head`, the PR's head now: null when
/// unknown. One whose reviewer owns or has owned the PR has no verdict, and says why.
fn shown_review(event: &podio_state::Event, pr: &Value, head: Option<&str>) -> Value {
    let p = &event.payload;
    let current = head.map(|h| text(p, "head") == Some(h));
    if let Some(why) = not_independent(&event.actor, pr) {
        return json!({"head": p["head"], "verdict": null, "reviewer": event.actor, "at": p["at"],
            "current": current, "not_independent": why});
    }
    json!({"head": p["head"], "verdict": p["verdict"], "reviewer": event.actor, "at": p["at"],
        "current": current})
}

/// The latest recorded review of `url`, as [`shown_review`]; none when it has none.
pub(super) fn latest_review(store: &podio_state::Store, url: &str) -> Res<Option<Value>> {
    let Some(event) = store.last_event("pr.review", url)? else {
        return Ok(None);
    };
    let prs = store.list(Collection::Prs)?;
    let pr = prs.iter().find(|p| text(p, "url") == Some(url));
    let head = head_now(url).ok();
    Ok(Some(shown_review(
        &event,
        pr.unwrap_or(&Value::Null),
        head.as_deref(),
    )))
}

/// Puts the latest recorded review on each row that has one. The open ones' heads are read from
/// GitHub in one query.
fn add_reviews(store: &podio_state::Store, rows: &mut [Value]) -> Res<()> {
    let mut latest = std::collections::HashMap::new();
    for event in store.events(Some("pr.review"), 0)? {
        if let Some(url) = event.key.clone() {
            latest.insert(url, event);
        }
    }
    let url_of = |p: &Value| text(p, "url").unwrap_or_default().to_string();
    let open: Vec<String> = rows
        .iter()
        .filter(|p| pr_open(p))
        .map(url_of)
        .filter(|u| latest.contains_key(u))
        .collect();
    let live = if open.is_empty() {
        Vec::new()
    } else {
        super::brief::live(&open).unwrap_or_default()
    };
    for row in rows {
        let url = url_of(row);
        if let Some(event) = latest.get(&url) {
            let at = open.iter().position(|u| *u == url);
            let head = at.and_then(|i| live.get(i)).and_then(|l| text(l, "head"));
            let review = shown_review(event, row, head);
            obj(row).insert("review".into(), review);
        }
    }
    Ok(())
}

/// Logs `pr.review` keyed by the PR's URL, the acting agent its reviewer.
fn review(ctx: &Ctx, url: &str, head: &str, clean: bool, findings: Option<String>) -> Res {
    full_sha(head)?;
    if clean == findings.is_some() {
        return die("pr review needs --clean or --findings <text>");
    }
    let actor = super::actor(ctx)?;
    let store = ctx.open().or_else(die)?;
    let st = store.read()?;
    let i = find(&st, Collection::Prs, "url", url, "PR")?;
    let pr = &st.list(Collection::Prs)[i];
    let reviewer = actor.to_string();
    if let Some(why) = not_independent(&reviewer, pr) {
        return die(format!("not an independent review: {why}"));
    }
    drop(st);
    match head_now(url) {
        Ok(now) if now == head => {}
        Ok(now) => {
            return die(format!(
                "head moved: {url} is at {now}, not {head}; nothing was recorded"
            ))
        }
        Err(e) => {
            return die(format!(
                "can't read the head of {url} from GitHub ({e}); nothing was recorded, run it again"
            ))
        }
    }
    let event = json!({"url": url, "head": head, "reviewer": reviewer,
        "verdict": if clean { "clean" } else { "findings" }, "findings": findings, "at": now()});
    store.append_event(&actor, "pr.review", Some(url), &event)?;
    out(&event);
    Ok(())
}

/// Merges a carve-out PR at `head` for its owner, then records `agent_merge` on it and logs
/// `pr.agent_merge`. Refuses before any GitHub write unless the latest `pr.review` is clean, at
/// `head`, by an independent agent, and nothing holds the PR. It marks the PR `merging` before
/// asking GitHub, so a run cut short after GitHub merged finishes the record when run again.
fn agent_merge(ctx: &Ctx, url: &str, head: &str) -> Res {
    full_sha(head)?;
    let actor = super::actor(ctx)?;
    let mut store = ctx.open().or_else(die)?;
    let st = store.read()?;
    let i = find(&st, Collection::Prs, "url", url, "PR")?;
    let pr = st.list(Collection::Prs)[i].clone();
    let owner = text(&pr, "domain").filter(|d| !d.is_empty());
    let owns = match &actor {
        Actor::Central => true,
        Actor::Domain(d) => owner == Some(d.as_str()),
        _ => false,
    };
    if !owns {
        return die(format!(
            "{actor} doesn't own {url}; its owner or central merges it"
        ));
    }
    let prior = pr
        .get("agent_merge")
        .filter(|m| text(m, "head") == Some(head))
        .cloned();
    if let Some(done) = prior
        .as_ref()
        .filter(|m| text(m, "state") == Some("merged"))
    {
        drop(st);
        return finish_record(&mut store, &actor, url, done.clone());
    }
    // Only a merge GitHub already made at the head skips the store's checks; anything else is checked afresh.
    let resume = prior.filter(|_| gh::merged_at(url, head));
    let resuming = resume.is_some();
    let (reviewer, review_id) = if let Some(m) = &resume {
        (
            text(m, "reviewer").unwrap_or_default().to_string(),
            m.get("review_event").cloned().unwrap_or(Value::Null),
        )
    } else {
        if !pr_open(&pr) {
            return die(format!("{url} isn't open"));
        }
        if !agent_mergeable_classes(&st, &pr) {
            return die(format!(
                "{url} is the person's to merge: its class, or the scope's merge policy, leaves no agent merge"
            ));
        }
        let review = store.last_event("pr.review", url)?;
        let Some(review) = review else {
            return die(
                "needs_review: no independent review of this PR is recorded (podio pr review)",
            );
        };
        if let Some(why) = not_independent(review.actor.as_str(), &pr) {
            return die(format!(
                "needs_review: the latest review isn't independent: {why}"
            ));
        }
        if text(&review.payload, "head") != Some(head) {
            return die(format!(
                "needs_review: the latest review is of {}, not {head}",
                py_str(review.payload.get("head"))
            ));
        }
        if text(&review.payload, "verdict") != Some("clean") {
            return die("needs_review: the latest review at this head has findings");
        }
        let waits = super::derive::waits_on(&st, url, clock::now_secs());
        if !waits.is_empty() {
            return die(format!("held: {}", waits.join("; ")));
        }
        (review.actor.to_string(), json!(review.id))
    };
    drop(st);
    if !resuming && reviewer == actor.to_string() {
        return die("needs_review: the reviewer can't also merge it; another agent reviews, or the owner merges");
    }
    let step = match gh::agent_merge_ready(url, head, agent_rules_path, resuming) {
        Ok(s) => s,
        Err(e) => {
            if e.starts_with("changes paths outside the carve-out") {
                // A push took it out of the carve-out: the person's again, not stuck between queues.
                store.edit(&verdict::writer(), |st| {
                    let i = find(st, Collection::Prs, "url", url, "PR")?;
                    obj(&mut st.list_mut(Collection::Prs)[i]).shift_remove("files");
                    Ok(())
                })?;
            }
            return die(format!("needs_checks: {e}"));
        }
    };
    let merged = match step {
        gh::AgentStep::Done(m) => m,
        gh::AgentStep::Ready { flag, title, files } => {
            judged_at(ctx, &store, url, head)?;
            let mark = json!({"head": head, "reviewer": reviewer, "review_event": review_id,
                "by": actor.to_string(), "at": now(), "state": "merging"});
            set_agent_merge(&mut store, &actor, url, Some(mark))?;
            match gh::agent_merge_now(url, head, flag, title, files) {
                Ok(m) => m,
                Err((why, unknown)) => {
                    // Kept while GitHub's answer is unknown, so a rerun can finish a merge that landed.
                    if !unknown {
                        set_agent_merge(&mut store, &actor, url, None)?;
                    }
                    return die(format!("needs_checks: {why}"));
                }
            }
        }
    };
    let record = json!({"head": head, "reviewer": reviewer, "review_event": review_id,
        "by": actor.to_string(), "at": now(), "state": "merged", "sha": merged.sha,
        "title": merged.title, "files_class": files_class(&merged.files), "files": merged.files});
    finish_record(&mut store, &actor, url, record)
}

/// Refuses unless the verdict for `head` leaves the PR to agents, and garita, asked now, says the
/// same: the policy may be stricter since the page asked. Where the row has the page's own verdict,
/// this one only refuses and isn't recorded, as it is the garita the caller's shell names. In a
/// repo without a garita config it is the one central recorded for that head.
fn judged_at(ctx: &Ctx, store: &podio_state::Store, url: &str, head: &str) -> Res {
    let row = |st: &State| {
        find(st, Collection::Prs, "url", url, "PR").map(|i| st.list(Collection::Prs)[i].clone())
    };
    let pages = |st: &State| row(st).is_ok_and(|p| verdict::by_page(&p, head));
    let asked = if pages(&store.read()?) {
        verdict::ask(url)
    } else {
        verdict::refresh(ctx, &verdict::writer(), url, |st, _| pages(st))?
    };
    let st = store.read()?;
    if let Answer::Unknown(why) = &asked.answer {
        return die(format!(
            "{url} is the person's to merge: no verdict from garita at {head}: {why}"
        ));
    }
    if asked.head.as_deref() != Some(head) || !verdict::counts(&row(&st)?, head) {
        return die(format!(
            "{url} is the person's to merge: no verdict is recorded for {head}"
        ));
    }
    if let Answer::Said(risk) = asked.answer {
        let class = text(&risk, "class").unwrap_or("unknown");
        let free = risk["needs_person"] == json!(false)
            && class != "unknown"
            && !super::page::guarded(&st).iter().any(|g| g == class);
        let mut said = row(&st)?;
        said["class"] = json!(class);
        if !free && !agent_mergeable_classes(&st, &said) {
            return die(format!(
                "{url} is the person's to merge: garita now gives {head} the class {class}, which leaves no agent merge"
            ));
        }
    }
    if !agent_mergeable_classes(&st, &row(&st)?) {
        return die(format!(
            "{url} is the person's to merge: garita's verdict at {head} leaves no agent merge"
        ));
    }
    Ok(())
}

/// Sets or removes the PR's `agent_merge`.
fn set_agent_merge(
    store: &mut podio_state::Store,
    actor: &Actor,
    url: &str,
    value: Option<Value>,
) -> Res<()> {
    store.edit(actor, |st| {
        let i = find(st, Collection::Prs, "url", url, "PR")?;
        let pr = obj(&mut st.list_mut(Collection::Prs)[i]);
        match value {
            Some(v) => {
                pr.insert("agent_merge".into(), v);
            }
            None => {
                pr.shift_remove("agent_merge");
            }
        }
        Ok(())
    })?;
    Ok(())
}

/// Writes the merged `agent_merge` record, then logs `pr.agent_merge` unless an event for this
/// head is already logged, so a rerun completes whichever write a failure skipped.
fn finish_record(store: &mut podio_state::Store, actor: &Actor, url: &str, record: Value) -> Res {
    set_agent_merge(store, actor, url, Some(record.clone()))?;
    let mut event = record;
    obj(&mut event).insert("url".into(), json!(url));
    let logged = store
        .last_event("pr.agent_merge", url)?
        .is_some_and(|e| e.payload.get("head") == event.get("head"));
    if !logged {
        store.append_event(actor, "pr.agent_merge", Some(url), &event)?;
    }
    out(&event);
    Ok(())
}
