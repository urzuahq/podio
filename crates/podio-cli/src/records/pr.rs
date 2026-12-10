use std::io::Read;
use std::sync::LazyLock;

use podio_state::{Collection, State};
use regex::Regex;
use serde_json::{json, Value};

use super::common::{die, domain_of, find, is_set, log_change, now, obj, out, py_str, text, Res};
use super::derive::{observe_report, uncovered_prs};
use super::policy::merged_by;
use crate::scope::Ctx;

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
        "domain": domain.map_or(Value::Null, Value::from),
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

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    match verb {
        Verb::List { uncovered } => {
            let docs = if uncovered {
                let st = super::read(ctx)?.read()?;
                uncovered_prs(&st).into_iter().cloned().collect()
            } else {
                super::read(ctx)?.list(Collection::Prs)?
            };
            out(&Value::Array(docs));
            Ok(())
        }
        Verb::Add {
            url,
            domain,
            klass,
            no_person,
            garita,
        } => {
            let report = garita.as_deref().map(garita_report).transpose()?;
            let result = super::write(ctx, |st, actor| {
                let Some(m) = PR_URL.captures(&url) else {
                    return die(format!("not a GitHub PR URL: {url}"));
                };
                let (repo, number) = (m[1].to_string(), m[2].parse::<i64>().unwrap_or(0));
                let flagged = klass.is_some() || no_person;
                let (mut klass, mut no_person, mut verdict) = (klass, no_person, None);
                if let Some(doc) = &report {
                    let ok = doc.is_object()
                        && (doc.get("risk").is_some() || text(doc, "status") == Some("not-run"));
                    if !ok {
                        return die("--garita: the report has no risk key; use the output of `garita risk` or a run report");
                    }
                    let risk = doc
                        .get("risk")
                        .filter(|r| is_set(Some(r)))
                        .cloned()
                        .unwrap_or(json!({}));
                    let field = |k: &str| risk.get(k).cloned().unwrap_or(Value::Null);
                    klass = Some(
                        text(&risk, "class")
                            .filter(|c| !c.is_empty())
                            .unwrap_or("unknown")
                            .to_string(),
                    );
                    no_person = risk.get("needs_person") == Some(&Value::Bool(false));
                    let source = text(&risk, "source").filter(|s| !s.is_empty()).map_or_else(
                        || {
                            if text(doc, "status") == Some("not-run") {
                                "not-run"
                            } else {
                                "none"
                            }
                            .to_string()
                        },
                        str::to_string,
                    );
                    verdict = Some(json!({
                        "source": source,
                        "enforced": field("enforced"),
                        "approvals": field("approvals"),
                        "author_counts": field("author_counts"),
                        "required": risk.get("required").and_then(Value::as_array).into_iter().flatten()
                            .map(|c| c.get("check").cloned().unwrap_or(Value::Null)).collect::<Vec<_>>(),
                    }));
                }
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
                    klass = Some(kept);
                    no_person = kept_no_person;
                    verdict =
                        verdict.or_else(|| e.get("garita").filter(|g| is_set(Some(g))).cloned());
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
                        if let (None, Some(e)) = (&klass, &existing) {
                            klass = Some(py_str(e.get("class")));
                            no_person = !e.get("needs_person").is_none_or(|v| is_set(Some(v)));
                            verdict = verdict
                                .or_else(|| e.get("garita").filter(|g| is_set(Some(g))).cloned());
                        }
                    } else {
                        domain = Some(dom.to_string());
                    }
                }
                let Some(klass) = klass.filter(|k| !k.is_empty()) else {
                    return die("pr add needs --garita (the report from `garita risk`), or --class with the name garita gave it (or 'unknown')");
                };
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
                    st.list_mut(Collection::Prs)
                        .push(json!({"url": url, "repo": repo, "number": number, "added": now()}));
                    st.list(Collection::Prs).len() - 1
                };
                {
                    let pr = obj(&mut st.list_mut(Collection::Prs)[at]);
                    pr.insert(
                        "domain".into(),
                        domain.clone().map_or(Value::Null, Value::from),
                    );
                    pr.insert("needs_person".into(), json!(!no_person));
                    pr.insert("class".into(), json!(klass));
                    match verdict {
                        Some(v) => {
                            pr.insert("garita".into(), v);
                        }
                        None => {
                            pr.shift_remove("garita");
                        }
                    }
                    if let Some(h) = &handed {
                        pr.insert("handed_by".into(), json!(h));
                    }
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
                let mut pr = st.list(Collection::Prs)[at].clone();
                let by = merged_by(st, &pr);
                obj(&mut pr).insert("merged_by".into(), json!(by));
                Ok(pr)
            })?;
            out(&result);
            Ok(())
        }
        Verb::UserClass { url, klass } => {
            let result = super::write(ctx, |st, _| {
                let i = find(st, Collection::Prs, "url", &url, "PR")?;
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
