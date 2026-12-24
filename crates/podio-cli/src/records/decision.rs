use podio_state::Collection;
use serde_json::{json, Value};

use super::common::{
    claim, die, domain_of, find, guard_owner, is_set, links, log_change, now, obj, out, py_str,
    text, Res,
};
use super::derive::settled;
use super::github::{self, refuse_merge_preapproval, Probe};
use crate::scope::Ctx;

#[derive(clap::Args, Clone)]
pub(crate) struct Fields {
    #[arg(long)]
    title: Option<String>,
    #[arg(long)]
    what: Option<String>,
    #[arg(long)]
    why: Option<String>,
    #[arg(long)]
    recommend: Option<String>,
    /// One option per flag; repeat it.
    #[arg(long)]
    reply: Vec<String>,
    #[arg(long)]
    domain: Option<String>,
    #[arg(long)]
    urgent: bool,
    /// label=url
    #[arg(long)]
    link: Vec<String>,
    /// Cannot be answered from the status page.
    #[arg(long)]
    thread_only: bool,
}

#[derive(clap::Subcommand)]
pub(crate) enum Verb {
    /// Put a question to the person.
    Add {
        #[command(flatten)]
        f: Fields,
    },
    /// Change an open decision.
    Set {
        id: String,
        #[command(flatten)]
        f: Fields,
    },
    /// Record the person's answer, given in chat.
    Answer { id: String, answer: Option<String> },
    /// Close an open decision without an answer.
    Close { id: String, answer: Option<String> },
    /// Remove a decision.
    Rm { id: String },
    /// The person's queue; open decisions unless --all.
    List {
        #[arg(long)]
        all: bool,
    },
}

fn strings<'a>(d: &'a Value, keys: &[&str]) -> Vec<&'a str> {
    keys.iter().filter_map(|k| text(d, k)).collect()
}

fn overlay(d: &mut Value, f: Fields, by_domain: bool) -> Res {
    let domain = if by_domain { None } else { f.domain };
    for (k, v) in [
        ("title", f.title),
        ("what", f.what),
        ("why", f.why),
        ("recommendation", f.recommend),
        ("domain", domain),
    ] {
        if let Some(v) = v {
            obj(d).insert(k.into(), json!(v));
        }
    }
    if !f.reply.is_empty() {
        let replies = super::common::split_replies(f.reply.iter().map(String::as_str));
        obj(d).insert("replies".into(), json!(replies));
    }
    if !f.link.is_empty() {
        obj(d).insert("links".into(), links(&f.link)?);
    }
    if f.urgent {
        obj(d).insert("urgent".into(), json!(true));
    }
    if f.thread_only {
        obj(d).insert("page".into(), json!(false));
    }
    Ok(())
}

/// Refuses a title or an offered reply that isn't one plain line.
fn plain_words(f: &Fields) -> Res {
    let replies = f.reply.iter().map(|r| ("reply", r));
    for (field, s) in f.title.iter().map(|t| ("title", t)).chain(replies) {
        crate::outside::plain(field, s).or_else(die)?;
    }
    Ok(())
}

fn preapproval_texts(d: &Value) -> Vec<&str> {
    let mut texts = strings(d, &["title", "what", "why", "recommendation"]);
    for r in d
        .get("replies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        texts.extend(r.as_str());
    }
    for l in d
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        texts.extend(text(l, "url"));
    }
    texts
}

fn preapproval(scope: &str, d: &Value, probe: &Probe) -> Res {
    refuse_merge_preapproval(scope, &preapproval_texts(d), probe)
}

/// Reads GitHub before the transaction opens, for the decision the command is about to write.
fn probe(verb: &Verb, ctx: &Ctx, scope: &str) -> Probe {
    let draft = match verb {
        Verb::Add { f } => links(&f.link).ok().map(|l| {
            json!({"title": opt(f.title.clone()), "what": opt(f.what.clone()), "why": opt(f.why.clone()),
                "recommendation": opt(f.recommend.clone()), "replies": f.reply, "links": l})
        }),
        Verb::Set { id, f } => {
            let stored = super::read(ctx)
                .ok()
                .and_then(|s| s.list(Collection::Decisions).ok())
                .and_then(|l| l.into_iter().find(|d| py_str(d.get("id")) == *id));
            stored.and_then(|mut d| {
                let by_domain = super::actor(ctx).ok().is_some_and(|a| domain_of(&a).is_some());
                overlay(&mut d, f.clone(), by_domain).ok().map(|()| d)
            })
        }
        _ => None,
    };
    draft.map_or_else(Probe::default, |d| {
        github::preapproval_probe(scope, &preapproval_texts(&d))
    })
}

fn opt(v: Option<String>) -> Value {
    v.map_or(Value::Null, Value::from)
}

pub(super) fn run(verb: Verb, ctx: &Ctx) -> Res {
    if let Verb::List { all } = verb {
        let docs = super::read(ctx)?.list(Collection::Decisions)?;
        let docs: Vec<Value> = docs.into_iter().filter(|d| all || !settled(d)).collect();
        out(&Value::Array(docs));
        return Ok(());
    }
    if let Verb::Add { f } | Verb::Set { f, .. } = &verb {
        plain_words(f)?;
    }
    let scope = ctx.scope().or_else(die)?.to_string();
    let probe = probe(&verb, ctx, &scope);
    let result = super::write(ctx, |st, actor| match verb {
        Verb::Add { f } => {
            let id = st.next_id();
            let mut d = json!({"id": id, "title": opt(f.title), "what": opt(f.what), "why": opt(f.why),
                "recommendation": opt(f.recommend), "replies": super::common::split_replies(f.reply.iter().map(String::as_str)), "domain": opt(f.domain),
                "urgent": f.urgent, "since": now(), "page": !f.thread_only, "links": links(&f.link)?});
            claim(actor, &mut d, "decision")?;
            preapproval(&scope, &d, &probe)?;
            for (f, flag) in [
                ("title", "title"),
                ("what", "what"),
                ("why", "why"),
                ("recommendation", "recommend"),
            ] {
                if !is_set(d.get(f)) {
                    return die(format!("decision needs --{flag}"));
                }
            }
            if reply_empty(&d) && d.get("page") == Some(&json!(true)) {
                return die("decision needs at least one --reply (repeat the flag, one per option), the exact words the user answers with; or --thread-only");
            }
            st.list_mut(Collection::Decisions).push(d);
            Ok(json!({"id": id}))
        }
        Verb::Set { id, f } => {
            let i = find(st, Collection::Decisions, "id", &id, "decision")?;
            let d = &st.list(Collection::Decisions)[i];
            guard_owner(actor, d, "decision")?;
            if settled(d) {
                return die(format!("decision {id} is already settled"));
            }
            if is_set(d.get("policy")) {
                return die(format!(
                    "decision {id} is one only the page answers; its text can't change: close it and open a new one"
                ));
            }
            let mut d = d.clone();
            overlay(&mut d, f, domain_of(actor).is_some())?;
            if reply_empty(&d) && d.get("page") == Some(&json!(true)) {
                return die("decision needs at least one non-empty --reply; or --thread-only");
            }
            preapproval(&scope, &d, &probe)?;
            obj(&mut d).insert("edited".into(), json!(now()));
            st.list_mut(Collection::Decisions)[i] = d.clone();
            Ok(d)
        }
        Verb::Answer { id, answer } => {
            let i = find(st, Collection::Decisions, "id", &id, "decision")?;
            if domain_of(actor).is_some() {
                return die(
                    "only central records the user's chat answers; page answers record themselves",
                );
            }
            let Some(answer) = answer.filter(|a| !a.is_empty()) else {
                return die("decision answer needs the user's words: podio decision answer <id> \"<answer>\"");
            };
            let d = &st.list(Collection::Decisions)[i];
            if settled(d) {
                return die(format!("decision {id} is already settled"));
            }
            if is_set(d.get("policy")) {
                return die("a policy relaxation is confirmed only on the status page; give the user the link");
            }
            let title = text(d, "title").unwrap_or("None").to_string();
            let d = obj(&mut st.list_mut(Collection::Decisions)[i]);
            let at = now();
            d.insert("answered_at".into(), json!(at));
            d.insert("answer".into(), json!(answer));
            d.insert("via".into(), json!("chat"));
            let did = d.get("id").cloned().unwrap_or(Value::Null);
            log_change(st, &format!("You decided: {title} — {answer}."));
            Ok(json!({"id": did, "answer": answer, "answered_at": at, "via": "chat"}))
        }
        Verb::Close { id, answer } => {
            let i = find(st, Collection::Decisions, "id", &id, "decision")?;
            let d = &st.list(Collection::Decisions)[i];
            guard_owner(actor, d, "decision")?;
            if settled(d) {
                return die(format!("decision {id} is already settled"));
            }
            let reason = answer
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| "overtaken".into());
            let title = text(d, "title").unwrap_or("None").to_string();
            let d = obj(&mut st.list_mut(Collection::Decisions)[i]);
            d.insert("closed_at".into(), json!(now()));
            d.insert("closed".into(), json!(reason));
            let did = d.get("id").cloned().unwrap_or(Value::Null);
            log_change(
                st,
                &format!("Closed without your answer: {title} ({reason})."),
            );
            Ok(json!({"id": did, "closed": reason}))
        }
        Verb::Rm { id } => {
            let i = find(st, Collection::Decisions, "id", &id, "decision")?;
            let d = &st.list(Collection::Decisions)[i];
            guard_owner(actor, d, "decision")?;
            let key = py_str(d.get("policy").and_then(|p| p.get("key")));
            if key.starts_with("skills.")
                && key.ends_with(".launch")
                && is_set(d.get("launched_at"))
            {
                return die(format!(
                    "decision {id} launched a skill domain, whose every re-render checks it: it stays"
                ));
            }
            st.list_mut(Collection::Decisions).remove(i);
            Ok(json!({"removed": id}))
        }
        Verb::List { .. } => unreachable!(),
    })?;
    out(&result);
    Ok(())
}

fn reply_empty(d: &Value) -> bool {
    d.get("replies")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
}
