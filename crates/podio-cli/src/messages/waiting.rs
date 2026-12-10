use std::collections::{BTreeMap, BTreeSet};

use podio_state::{Collection, State};
use serde_json::{json, Value};

use super::out::{display, out, truthy};
use super::{read_only, Result};
use crate::records::clock;
use crate::records::page::{self, Github};
use crate::scope::Ctx;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// One line from the store alone, for a host to show: the count, what is urgent and the store version.
    #[arg(long)]
    line: bool,
    /// With --line: `{count, urgent, version, at}` as JSON.
    #[arg(long, requires = "line")]
    json: bool,
}

pub(super) fn settled(d: &Value) -> bool {
    truthy(d.get("answered_at")) || truthy(d.get("closed_at"))
}

pub(super) fn todo_open(t: &Value) -> bool {
    !(truthy(t.get("done_at")) || truthy(t.get("skipped_at")))
}

/// A Merge card the merge queue ejected at its pinned head is the owning domain's, not the user's.
fn with_domain(t: &Value) -> bool {
    let Some(m) = t.get("merge").filter(|m| m.is_object()) else {
        return false;
    };
    truthy(m.get("queue_ejected"))
        && m.get("queue_ejected").and_then(|q| q.get("head")) == m.get("head")
}

pub(super) fn for_user(t: &Value) -> bool {
    todo_open(t) && !with_domain(t)
}

fn pr_open(p: &Value) -> bool {
    !matches!(
        p.get("state").and_then(Value::as_str),
        Some("merged" | "closed")
    )
}

fn has_card(st: &State, url: Option<&Value>) -> bool {
    st.list(Collection::Todos).iter().any(|t| {
        for_user(t)
            && t.get("merge")
                .and_then(|m| m.get("url"))
                .is_some_and(|u| Some(u) == url)
    })
}

fn live_domain(st: &State, name: Option<&Value>) -> bool {
    st.list(Collection::Threads).iter().any(|t| {
        t.get("name") == name
            && t.get("tier").and_then(Value::as_str) == Some("domain")
            && t.get("state").and_then(Value::as_str) != Some("done")
    })
}

fn uncovered_lines(st: &State) -> Vec<String> {
    let mut by: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for p in st.list(Collection::Prs) {
        if pr_open(p) && !has_card(st, p.get("url")) {
            let key = if live_domain(st, p.get("domain")) {
                display(p.get("domain"))
            } else {
                "unowned".into()
            };
            by.entry(key).or_default().push(p);
        }
    }
    by.into_iter()
        .map(|(d, ps)| {
            let prs: Vec<String> = ps
                .iter()
                .map(|p| format!("{}#{}", display(p.get("repo")), display(p.get("number"))))
                .collect();
            format!("{d}: {}", prs.join(", "))
        })
        .collect()
}

fn open_decisions(st: &State) -> Vec<&Value> {
    let mut ds: Vec<&Value> = st
        .list(Collection::Decisions)
        .iter()
        .filter(|d| !settled(d))
        .collect();
    ds.sort_by_key(|d| {
        (
            !truthy(d.get("urgent")),
            d.get("since").and_then(Value::as_str).unwrap_or(""),
        )
    });
    ds
}

/// How the open todos and decisions divide between the page's "For you" cards and the domains' lists.
struct Split {
    cards: usize,
    listed: Vec<(String, usize)>,
}

impl Split {
    fn listed_total(&self) -> usize {
        self.listed.iter().map(|(_, n)| n).sum()
    }

    fn domains(&self) -> String {
        self.listed
            .iter()
            .map(|(d, n)| format!("{d} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The store-only page: it can't see a gate verdict, so a PR's Merge card is counted with its domain.
fn split(store: &podio_state::Store, st: &State) -> Result<Split> {
    let doc = page::build(store, clock::now_secs(), Github::Off).map_err(|e| e.to_string())?;
    let on_page: BTreeSet<&str> = doc
        .get("cards")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("subject").and_then(Value::as_str))
        .collect();
    let items = open_decisions(st)
        .into_iter()
        .map(|d| ("decision", d))
        .chain(
            st.list(Collection::Todos)
                .iter()
                .filter(|t| for_user(t))
                .map(|t| ("todo", t)),
        );
    let mut cards = 0;
    let mut by: BTreeMap<String, usize> = BTreeMap::new();
    for (kind, item) in items {
        let subject = match item
            .get("merge")
            .and_then(|m| m.get("url"))
            .and_then(Value::as_str)
        {
            Some(url) if kind == "todo" => page::pr_subject(url),
            _ => format!("{kind}:{}", display(item.get("id"))),
        };
        if on_page.contains(subject.as_str()) {
            cards += 1;
            continue;
        }
        let domain = ["domain", "owner"]
            .iter()
            .filter_map(|k| item.get(k).and_then(Value::as_str))
            .find(|d| !d.is_empty())
            .unwrap_or("no domain");
        *by.entry(domain.to_string()).or_default() += 1;
    }
    let mut listed: Vec<(String, usize)> = by.into_iter().collect();
    listed.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(Split { cards, listed })
}

fn where_text(split: &Split) -> String {
    let listed = split.listed_total();
    if listed == 0 {
        return "all under \"For you\"".into();
    }
    format!(
        "{} under \"For you\", {listed} listed under their domains: {}",
        split.cards,
        split.domains()
    )
}

fn waiting_text(st: &State, split: &Split, url: Option<&str>) -> String {
    let decisions = open_decisions(st);
    let todos: Vec<&Value> = st
        .list(Collection::Todos)
        .iter()
        .filter(|t| for_user(t))
        .collect();
    let page = url.map_or("the status page".to_string(), |u| {
        format!("[status page]({u})")
    });
    if decisions.is_empty() && todos.is_empty() {
        return format!("**Nothing is waiting on you.** ({page})");
    }
    let one = todos
        .iter()
        .filter(|t| truthy(t.get("merge")) || truthy(t.get("accept")) || truthy(t.get("apply")))
        .count();
    let parts: Vec<String> = [
        (one, "one click"),
        (decisions.len(), "decision"),
        (todos.len() - one, "task"),
    ]
    .into_iter()
    .filter(|(c, _)| *c > 0)
    .map(|(c, w)| {
        format!(
            "{c} {w}{}",
            if c != 1 && w != "one click" { "s" } else { "" }
        )
    })
    .collect();
    let total = decisions.len() + todos.len();
    let mut lines = vec![format!(
        "**{total} thing{} need{} you:** {} ({page}: {})",
        if total == 1 { "" } else { "s" },
        if total == 1 { "s" } else { "" },
        parts.join(", "),
        where_text(split)
    )];
    for d in decisions {
        let replies: Vec<String> = d
            .get("replies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|r| format!("`{}`", display(Some(r))))
            .collect();
        let replies = replies.join(" / ");
        let place = if d.get("page") == Some(&Value::Bool(false)) {
            "answer in its thread".to_string()
        } else if !replies.is_empty() {
            format!("reply {replies}, or in your own words")
        } else {
            "reply in your own words".into()
        };
        let links: Vec<String> = d
            .get("links")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|l| format!("[{}]({})", display(l.get("label")), display(l.get("url"))))
            .collect();
        let mut line = format!(
            "- **{}**{} {} · {place}",
            display(d.get("id")),
            if truthy(d.get("urgent")) {
                " (urgent)"
            } else {
                ""
            },
            display(d.get("title"))
        );
        if !links.is_empty() {
            line.push_str(&format!(" · {}", links.join(", ")));
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn status_url(ctx: &Ctx) -> Option<String> {
    let dir = ctx.store_path().ok()?.parent()?.to_path_buf();
    let text = std::fs::read_to_string(dir.join(".podio.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v.get("url")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
}

pub(super) fn run(ctx: &Ctx, a: Args) -> Result<()> {
    let store = read_only(ctx)?;
    let st = store.read().map_err(|e| e.to_string())?;
    if a.line {
        return line(&store, &st, a.json);
    }
    let gaps = uncovered_lines(&st);
    let tail = if gaps.is_empty() {
        String::new()
    } else {
        let items: Vec<String> = gaps.iter().map(|g| format!("- {g}")).collect();
        format!("\n\n**Open PRs with no Merge card:**\n{}", items.join("\n"))
    };
    let split = split(&store, &st)?;
    println!(
        "{}{tail}",
        waiting_text(&st, &split, status_url(ctx).as_deref())
    );
    Ok(())
}

fn line(store: &podio_state::Store, st: &State, as_json: bool) -> Result<()> {
    let todos: Vec<&Value> = st
        .list(Collection::Todos)
        .iter()
        .filter(|t| for_user(t))
        .collect();
    let decisions = open_decisions(st);
    let count = decisions.len() + todos.len();
    let split = split(store, st)?;
    let urgent: Vec<&Value> = decisions
        .iter()
        .copied()
        .chain(todos)
        .filter(|i| truthy(i.get("urgent")))
        .collect();
    let version = store.version().map_err(|e| e.to_string())?;
    if as_json {
        let shown: Vec<Value> = urgent
            .iter()
            .take(3)
            .map(|i| {
                json!({"id": i.get("id").cloned().unwrap_or(Value::Null),
                       "title": i.get("title").cloned().unwrap_or(Value::Null)})
            })
            .collect();
        out(&json!({
            "count": count,
            "on_page": split.cards,
            "with_domains": split.listed_total(),
            "urgent": shown,
            "version": version,
            "at": podio_state::now(),
        }));
        return Ok(());
    }
    let mut text = if count == 0 {
        "nothing needs you".to_string()
    } else {
        let mut t = format!("{count} need{} you", if count == 1 { "s" } else { "" });
        if split.listed_total() > 0 {
            t.push_str(&format!(
                ", {} on For you and {} under their domains",
                split.cards,
                split.listed_total()
            ));
        }
        t
    };
    if !urgent.is_empty() {
        let titles: Vec<String> = urgent
            .iter()
            .take(3)
            .map(|i| display(i.get("title")))
            .collect();
        text.push_str(&format!(
            " ({} urgent: {})",
            urgent.len(),
            titles.join(", ")
        ));
    }
    println!("{text} · v{version}");
    Ok(())
}
