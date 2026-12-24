use serde_json::{json, Value};

use super::common::{die, domain_of, log_change, out, text, Res};
use crate::scope::Ctx;

#[derive(clap::Args)]
pub(crate) struct Learn {
    domain: String,
    /// The lesson to add; without it, the domain's lessons are printed.
    text: Option<String>,
    #[arg(long, default_value = "other", value_parser = ["ci", "flaky", "review", "fix", "repo", "other"])]
    topic: String,
    #[arg(long)]
    pr: Option<String>,
    #[arg(long)]
    json: bool,
}

/// Add a line to "what changed".
pub(super) fn note(text: &str, ctx: &Ctx) -> Res {
    super::write(ctx, |st, _| {
        log_change(st, text);
        Ok(())
    })?;
    out(&json!({"noted": text}));
    Ok(())
}

/// Set the page headline; empty for automatic.
pub(super) fn headline(text: Option<String>, ctx: &Ctx) -> Res {
    let headline = text.filter(|t| !t.is_empty());
    super::write(ctx, |st, _| {
        st.meta.insert(
            "headline".into(),
            headline.clone().map_or(Value::Null, Value::from),
        );
        Ok(())
    })?;
    out(&json!({"headline": headline}));
    Ok(())
}

fn valid_domain(d: &str) -> bool {
    let mut chars = d.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A domain's durable know-how: append a lesson, or print them all in full.
pub(super) fn learn(a: Learn, ctx: &Ctx) -> Res {
    if !valid_domain(&a.domain) {
        return die("domain: lowercase letters, digits and dashes");
    }
    let Some(lesson) = a.text else {
        let lessons: Vec<Value> = super::read(ctx)?
            .events(Some("domain.lesson"), 0)?
            .into_iter()
            .filter(|e| e.key.as_deref() == Some(a.domain.as_str()))
            .map(|e| {
                let mut x = json!({"id": e.id, "at": e.ts, "by": e.actor});
                if let (Some(o), Some(p)) = (x.as_object_mut(), e.payload.as_object()) {
                    o.extend(p.clone());
                }
                x
            })
            .collect();
        if a.json {
            out(&Value::Array(lessons));
            return Ok(());
        }
        if lessons.is_empty() {
            println!("No lessons for {} yet.", a.domain);
        }
        for x in &lessons {
            let pr = text(x, "pr")
                .filter(|p| !p.is_empty())
                .map_or(String::new(), |p| format!(" ({})", crate::outside::line(p)));
            let at: String = text(x, "at").unwrap_or("").chars().take(10).collect();
            println!(
                "#{} {at} [{}]{pr} {}",
                x["id"],
                crate::outside::line(text(x, "topic").unwrap_or("")),
                crate::outside::line(text(x, "text").unwrap_or(""))
            );
        }
        return Ok(());
    };
    let actor = super::actor(ctx)?;
    if let Some(dom) = domain_of(&actor) {
        if dom != a.domain {
            return die(format!("{actor} may add lessons only for {dom}"));
        }
    }
    let lesson = lesson.trim().to_string();
    if lesson.is_empty() {
        return die("lesson: empty");
    }
    if lesson.chars().count() > 1000 {
        return die("lesson: keep it under 1000 characters; one fact per lesson");
    }
    let mut payload = json!({"topic": a.topic, "text": lesson});
    if let Some(pr) = a.pr.filter(|p| !p.is_empty()) {
        payload["pr"] = json!(pr);
    }
    let store = ctx.open().or_else(die)?;
    store.append_event(&actor, "domain.lesson", Some(&a.domain), &payload)?;
    let mut shown = json!({"learned": a.domain});
    if let (Some(o), Some(p)) = (shown.as_object_mut(), payload.as_object()) {
        o.extend(p.clone());
    }
    out(&shown);
    Ok(())
}
