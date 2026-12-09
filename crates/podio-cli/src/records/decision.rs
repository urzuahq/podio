use podio_state::Collection;
use serde_json::{json, Value};

use super::common::{
    claim, die, domain_of, find, guard_owner, is_set, links, log_change, now, obj, out, text, Res,
};
use super::derive::settled;
use super::github::refuse_merge_preapproval;
use crate::scope::Ctx;

#[derive(clap::Subcommand)]
pub enum Verb {
    /// Put a question to the person.
    Add {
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
    },
    /// Change an open decision.
    Set {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        what: Option<String>,
        #[arg(long)]
        why: Option<String>,
        #[arg(long)]
        recommend: Option<String>,
        #[arg(long)]
        reply: Vec<String>,
        #[arg(long)]
        domain: Option<String>,
        #[arg(long)]
        urgent: bool,
        #[arg(long)]
        link: Vec<String>,
        #[arg(long)]
        thread_only: bool,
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

fn preapproval(scope: &str, d: &Value) -> Res {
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
    refuse_merge_preapproval(scope, &texts)
}

fn opt(v: Option<String>) -> Value {
    v.map_or(Value::Null, Value::from)
}

pub fn run(verb: Verb, ctx: &Ctx) -> Res {
    if let Verb::List { all } = verb {
        let docs = super::read(ctx)?.list(Collection::Decisions)?;
        let docs: Vec<Value> = docs.into_iter().filter(|d| all || !settled(d)).collect();
        out(&Value::Array(docs));
        return Ok(());
    }
    let scope = ctx.scope().or_else(die)?.to_string();
    let result = super::write(ctx, |st, actor| match verb {
        Verb::Add {
            title,
            what,
            why,
            recommend,
            reply,
            domain,
            urgent,
            link,
            thread_only,
        } => {
            let id = st.next_id();
            let mut d = json!({"id": id, "title": opt(title), "what": opt(what), "why": opt(why),
                "recommendation": opt(recommend), "replies": reply, "domain": opt(domain),
                "urgent": urgent, "since": now(), "page": !thread_only, "links": links(&link)?});
            claim(actor, &mut d, "decision")?;
            preapproval(&scope, &d)?;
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
        Verb::Set {
            id,
            title,
            what,
            why,
            recommend,
            reply,
            domain,
            urgent,
            link,
            thread_only,
        } => {
            let i = find(st, Collection::Decisions, "id", &id, "decision")?;
            let d = &st.list(Collection::Decisions)[i];
            guard_owner(actor, d, "decision")?;
            if settled(d) {
                return die(format!("decision {id} is already settled"));
            }
            let mut d = d.clone();
            let domain = if domain_of(actor).is_some() {
                None
            } else {
                domain
            };
            for (f, v) in [
                ("title", title),
                ("what", what),
                ("why", why),
                ("recommendation", recommend),
                ("domain", domain),
            ] {
                if let Some(v) = v {
                    obj(&mut d).insert(f.into(), json!(v));
                }
            }
            if !reply.is_empty() {
                obj(&mut d).insert("replies".into(), json!(reply));
            }
            if !link.is_empty() {
                obj(&mut d).insert("links".into(), links(&link)?);
            }
            if urgent {
                obj(&mut d).insert("urgent".into(), json!(true));
            }
            if thread_only {
                obj(&mut d).insert("page".into(), json!(false));
            }
            preapproval(&scope, &d)?;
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
            guard_owner(actor, &st.list(Collection::Decisions)[i], "decision")?;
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
