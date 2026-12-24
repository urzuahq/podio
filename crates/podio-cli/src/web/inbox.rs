//! The inbox: For you's cards as the kit's session list, server-rendered in the sections, order and
//! markup the kit's `uk-session-list` would give them, and each card in full in the detail beside it.

use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::merge::ready_step;
use super::merge_html::over_changes;
use super::render::{card_html, esc, informational, s};
use super::status;
use crate::records::clock;
use crate::records::common::is_set;

/// The kit's sections, in its order.
const SECTIONS: [(&str, &str); 6] = [
    ("pinned", "Pinned"),
    ("needs", "Needs you"),
    ("review", "Ready for review"),
    ("working", "Working"),
    ("completed", "Completed"),
    ("more", "More"),
];

/// A row's kit state: its id, the word shown, the tone, the section and the kit's precedence.
struct State {
    id: &'static str,
    label: &'static str,
    tone: &'static str,
    section: &'static str,
    precedence: u8,
}

const fn state(
    id: &'static str,
    label: &'static str,
    tone: &'static str,
    section: &'static str,
    precedence: u8,
) -> State {
    State {
        id,
        label,
        tone,
        section,
        precedence,
    }
}

fn state_of(card: &Value) -> State {
    let m = &card["merge"];
    let at_head = |k: &str| m[k].is_object() && m[k]["head"] == m["head"];
    let kind = s(card, "kind");
    if informational(card) {
        return state("idle", "FYI", "idle", "more", 13);
    }
    if kind == "merge" {
        let failed = (at_head("rate_limited") && is_set(m["rate_limited"].get("failed")))
            || (at_head("awaiting") && is_set(m["awaiting"].get("failed")))
            || super::fell::let_go(m);
        if failed {
            return state("failed", "Failed", "error", "needs", 1);
        }
        if at_head("queued") || at_head("auto") {
            return state("landing", "Landing", "merged", "working", 9);
        }
        if at_head("rate_limited") {
            return state("sleeping", "Queued", "muted", "working", 8);
        }
        if at_head("awaiting") {
            return state("landing", "Approved", "merged", "working", 9);
        }
        let label = if super::merge_html::reset(card).is_some() {
            "Tap again"
        } else {
            "Needs approval"
        };
        return state("needs-approval", label, "needs", "needs", 2);
    }
    let acts: Vec<&str> = card
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if acts
        .iter()
        .any(|a| matches!(*a, "approve" | "accept" | "apply" | "review"))
    {
        return state("needs-approval", "Needs approval", "needs", "needs", 2);
    }
    if kind == "decision" {
        return state("needs-answer", "Needs answer", "needs", "needs", 3);
    }
    state("needs-answer", "To do", "needs", "needs", 3)
}

/// Which of the page's queues a card is in, besides Needs you, which has them all: `pr` (a merge or
/// a gate), `decision` (a question, or something to approve, accept or apply), `todo`, or `fyi`.
pub(super) fn queue_of(card: &Value) -> &'static str {
    if super::queue::reviewable(card) {
        return "pr";
    }
    if informational(card) {
        return "fyi";
    }
    let approval = card["actions"].as_array().is_some_and(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .any(|a| matches!(a, "approve" | "accept" | "apply" | "review"))
    });
    if approval || s(card, "kind") == "decision" {
        "decision"
    } else {
        "todo"
    }
}

/// The page's tabs with how many cards need the person in each; page.js shows one at a time.
pub(super) fn views(cards: &[&Value]) -> String {
    let needs = |q: &str| {
        cards
            .iter()
            .filter(|c| state_of(c).section == "needs" && queue_of(c) == q)
            .count()
    };
    let mut h = String::from("<nav id=\"views\" class=\"views\" aria-label=\"Page\">");
    for (id, label, n) in [
        ("needs", "Needs you", Some(needs_count(cards))),
        ("decisions", "Decisions", Some(needs("decision"))),
        ("prs", "PRs", Some(needs("pr"))),
        ("todo", "To-do", Some(needs("todo"))),
        ("more", "More", None),
    ] {
        let n = n.map_or("⋯".to_string(), |n| n.to_string());
        let _ = write!(
            h,
            "<a href=\"#{id}\" data-view-link=\"{id}\"><b data-view-count=\"{id}\">{n}</b><span>{label}</span></a>"
        );
    }
    h.push_str("</nav>");
    h
}

/// How many cards need the person: the count header's "need you", and the tab title's and badge's.
pub(super) fn needs_count(cards: &[&Value]) -> usize {
    cards
        .iter()
        .filter(|c| state_of(c).section == "needs")
        .count()
}

/// A card's kit state id and the word its row shows.
pub(super) fn state_of_card(card: &Value) -> (&'static str, &'static str) {
    let st = state_of(card);
    (st.id, st.label)
}

/// Whether a page button needs a hold to send on a phone, on top of its two taps and any passkey.
pub(super) fn risky(action: &str, policy_answer: bool) -> bool {
    match action {
        "accept" | "apply" | "approve" | "approve-merge" | "approve-todo" | "merge" => true,
        "answer" => policy_answer,
        _ => false,
    }
}

/// The literal question a row shows: what the card asks, else why it is here.
fn question(card: &Value) -> &str {
    ["what", "reason", "why"]
        .into_iter()
        .map(|k| s(card, k))
        .find(|t| !t.is_empty())
        .unwrap_or_default()
}

/// The answers a number key picks in the detail, each naming the card button it presses:
/// `(label, action, reply)`. Only a button the card renders is offered, never an override.
fn options(card: &Value, html: &str) -> Vec<(String, &'static str, String)> {
    let has = |action: &str| html.contains(&format!("data-action=\"{action}\""));
    let mut o = Vec::new();
    let acts = card
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    for a in acts {
        match a {
            "answer" if card.get("page") != Some(&Value::Bool(false)) && has("answer") => {
                for r in crate::records::common::offered_replies(card) {
                    o.push((r.clone(), "answer", r));
                }
            }
            "approve" if s(card, "kind") != "merge" && has("approve") => {
                let short: String = s(card, "head").chars().take(7).collect();
                let over = if over_changes(card) {
                    "over changes requested "
                } else {
                    ""
                };
                o.push((format!("Approve {over}{short}"), "approve", String::new()));
            }
            "accept" if has("accept") => o.push(("Accept".into(), "accept", String::new())),
            "apply" if has("apply") => o.push(("Apply".into(), "apply", String::new())),
            _ => {}
        }
    }
    if s(card, "kind") == "merge" {
        if is_set(card["merge"].get("approve_only")) && has("approve-todo") {
            let label = if over_changes(card) {
                "Approve over changes requested (no merge)"
            } else {
                "Approve (no merge)"
            };
            o.push((label.into(), "approve-todo", String::new()));
        }
        match ready_step(card) {
            Some("merge") if has("merge") => o.push(("Merge".into(), "merge", String::new())),
            Some("approve") if has("approve-merge") => {
                o.push(("Approve and merge".into(), "approve-merge", String::new()));
            }
            _ => {}
        }
    }
    o
}

struct Row<'a> {
    card: &'a Value,
    state: State,
    since: Option<i64>,
    pinned: bool,
}

/// A card's title without what the row shows elsewhere, and the names taken out of it: the PR a
/// merge names, its own domain, the record it leads with and the decision it ends on.
pub(super) fn plain_title(card: &Value) -> (String, Vec<String>) {
    static PR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:Approve and merge|Approve|Merge)\s+(?:[\w.-]+/)?([\w.-]+#\d+)(?:\s+on GitHub)?\s*[:,-]?\s+(.+)$")
            .expect("pattern compiles")
    });
    static RECORD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([A-Z]{2,6}-\d+)(?:\s*\([A-Z][a-z]+\))?(?:\s+accepted)?:\s+(.+)$")
            .expect("pattern compiles")
    });
    static DECISION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(.+?)\s*\((decision \d+)(?:,[^)]*)?\)$").expect("pattern compiles")
    });
    let full = match s(card, "title") {
        "" => s(card, "subject"),
        t => t,
    };
    let mut t = full.trim().to_string();
    let mut names = Vec::new();
    if let Some(m) = PR.captures(&t) {
        names.push(m[1].to_string());
        t = m[2].to_string();
    }
    let domain = s(card, "domain");
    if !domain.is_empty() {
        if let Some(rest) = t.strip_prefix(domain).filter(|r| r.starts_with([':', ' '])) {
            t = rest.trim_start_matches([':', ' ']).to_string();
        }
    }
    if let Some(m) = RECORD.captures(&t) {
        // "MILE-6: Done, ..." says what is done, so the record stays in it.
        if !m[2].starts_with("Done") {
            names.push(m[1].to_string());
            t = m[2].to_string();
        }
    }
    if let Some(m) = DECISION.captures(&t) {
        names.push(m[2].to_string());
        t = m[1].to_string();
    }
    let t = t.strip_prefix("chore: ").unwrap_or(&t);
    let mut c = t.chars();
    let t = c
        .next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default();
    (t, names)
}

/// The first sentence of `t`.
fn first_sentence(t: &str) -> &str {
    let t = t.trim();
    let end = t
        .char_indices()
        .find(|(i, c)| {
            matches!(c, '.' | '!' | '?') && t[i + 1..].starts_with(char::is_whitespace)
                || *c == '\n'
        })
        .map_or(t.len(), |(i, c)| i + c.len_utf8());
    t[..end].trim_end()
}

/// The longest reply a row's button shows; a longer one is read in the detail first.
const ROW_REPLY: usize = 24;

/// The one thing a row's own button does, as `(label, action, reply)`: the card's next step, or the
/// reply its author recommends. None when the person has to read or choose first.
fn row_action(
    card: &Value,
    html: &str,
    opts: &[(String, &'static str, String)],
) -> Option<(String, &'static str, String)> {
    if s(card, "kind") == "decision" {
        let answers: Vec<&(String, &'static str, String)> =
            opts.iter().filter(|o| o.1 == "answer").collect();
        let norm = |t: &str| t.trim().trim_end_matches('.').to_lowercase();
        let rec = norm(s(card, "recommendation"));
        let mut named = answers.iter().filter(|o| {
            let r = norm(&o.2);
            !rec.is_empty() && (rec == r || rec.starts_with(&format!("{r}:")))
        });
        let one = named.next().filter(|_| named.next().is_none());
        return one
            .filter(|o| o.2.chars().count() <= ROW_REPLY)
            .map(|o| (*o).clone());
    }
    if let Some((_, action, reply)) = opts.first() {
        let label = match *action {
            "merge" => "Merge",
            "approve-merge" => "Approve and merge",
            "approve" | "approve-todo" if over_changes(card) => "Approve over changes requested",
            "approve" | "approve-todo" => "Approve",
            "accept" => "Accept",
            "apply" => "Apply",
            // A reply is only ever a decision's recommended one, above.
            _ => return None,
        };
        return Some((label.into(), action, reply.clone()));
    }
    (s(card, "kind") == "todo" && html.contains("data-action=\"done\""))
        .then(|| ("Done".into(), "done", String::new()))
}

/// The colour of a button, by what it does: green approves, merges, accepts or applies; blue answers
/// or marks done. A button that overrides something or turns it down keeps its own.
pub(super) fn tone(action: &str) -> &'static str {
    match action {
        "merge" | "approve-merge" | "approve" | "approve-todo" | "accept" | "apply" => {
            " uk-btn--go"
        }
        "answer" | "done" => " uk-btn--primary",
        _ => "",
    }
}

/// A row, from its card and the detail drawn for it, whose buttons say what the row may offer.
fn row_html(r: &Row<'_>, body: &str) -> String {
    let card = r.card;
    let (title, names) = plain_title(card);
    let opts = options(card, body);
    let mut meta: Vec<String> = names.iter().map(|n| esc(n)).collect();
    let domain = s(card, "domain");
    if !domain.is_empty() && !names.iter().any(|n| n.starts_with(&format!("{domain}#"))) {
        meta.push(esc(domain));
    }
    if let Some((_, id)) = s(card, "subject")
        .split_once(':')
        .filter(|(k, _)| matches!(*k, "todo" | "decision"))
    {
        meta.push(format!("#{}", esc(id)));
    }
    let act = row_action(card, body, &opts).map_or(String::new(), |(label, action, reply)| {
        format!(
            "<button type=\"button\" class=\"uk-btn{} uk-btn--sm row-act\" data-pick=\"{action}\" data-reply=\"{}\"{}><span class=\"uk-btn__label\">{}</span></button>",
            tone(action),
            esc(&reply),
            if risky(action, s(card, "category") == "policy") {
                " data-risky=\"1\""
            } else {
                ""
            },
            esc(&label)
        )
    });
    let since_ms = r.since.map(|t| (t * 1000).to_string()).unwrap_or_default();
    format!(
        "<div class=\"uk-session\" data-id=\"{id}\" data-state=\"{st}\" data-count=\"{count}\" data-since=\"{since_ms}\"{pinned}{needs} data-kind=\"{kind}\" data-queue=\"{queue}\" data-domain=\"{dom}\" data-mins=\"{mins}\" data-click=\"{click}\" role=\"option\" aria-selected=\"false\" tabindex=\"-1\"><span class=\"uk-glyph uk-session__glyph\" data-state=\"{st}\" aria-hidden=\"true\"></span><span class=\"uk-session__title\">{title}</span><span class=\"uk-session__summary\"{qattr}>{q}</span><span class=\"uk-session__meta\"><span class=\"uk-session__state\">{label}</span>{meta}</span>{act}</div>",
        id = esc(s(card, "id")),
        st = r.state.id,
        queue = queue_of(card),
        count = r.state.section,
        pinned = if r.pinned { " data-pinned" } else { "" },
        needs = if r.state.section == "needs" {
            " data-needs"
        } else {
            ""
        },
        kind = esc(s(card, "kind")),
        dom = esc(domain),
        mins = super::render::minutes(card),
        click = u8::from(super::render::one_click(card)),
        title = esc(&title),
        qattr = if s(card, "kind") == "decision" {
            " data-question"
        } else {
            ""
        },
        q = esc(first_sentence(question(card))),
        meta = meta
            .iter()
            .map(|m| format!("<span>{m}</span>"))
            .collect::<String>(),
        label = status::state_label(r.state.label, r.state.tone, r.state.id),
    )
}

/// One card in full, for the detail beside the list; the script shows the selected row's.
fn detail_html(card: &Value, now: i64) -> String {
    let body = if super::queue::reviewable(card) {
        super::queue::item(card, now)
    } else {
        card_html(card, now)
    };
    let mut opts = String::new();
    for (i, (label, action, reply)) in options(card, &body).iter().enumerate() {
        let num = if i < 9 {
            (i + 1).to_string()
        } else {
            String::new()
        };
        let _ = write!(
            opts,
            "<button type=\"button\" class=\"uk-option\" aria-pressed=\"false\" data-pick=\"{action}\" data-reply=\"{}\"><span class=\"uk-option__num\">{num}</span><span class=\"uk-option__body\"><span class=\"uk-option__label\">{}</span></span></button>",
            esc(reply),
            esc(label)
        );
    }
    if !opts.is_empty() {
        opts = format!("<div class=\"detail-options\">{opts}</div>");
    }
    let id = esc(s(card, "id"));
    format!("<div class=\"detail-item\" id=\"item-{id}\" data-for=\"{id}\">{opts}{body}</div>")
}

/// The kit's count header, as `uk-count-header` draws it from the list's counts.
fn counts_html(rows: &[Row<'_>]) -> String {
    let n = |sec: &str| rows.iter().filter(|r| r.state.section == sec).count();
    let mut parts: Vec<String> = Vec::new();
    for (key, one, many, tone) in [
        ("needs", "needs you", "need you", " data-tone=\"needs\""),
        ("review", "to review", "to review", ""),
        ("working", "working", "working", ""),
        ("completed", "done", "done", ""),
    ] {
        let c = n(key);
        if c == 0 {
            continue;
        }
        parts.push(format!(
            "<button class=\"uk-count\" type=\"button\" data-filter=\"{key}\" data-one=\"{one}\" data-many=\"{many}\" aria-pressed=\"false\"{tone}><b>{c}</b>{}</button><span class=\"uk-counts__sep\" aria-hidden=\"true\">·</span>",
            if c == 1 { one } else { many }
        ));
    }
    if parts.is_empty() {
        parts.push("Nothing here".into());
    }
    format!(
        "<uk-count-header class=\"uk-counts\" for=\"inbox\" aria-label=\"Filter the inbox\">{}</uk-count-header>",
        parts.concat()
    )
}

/// The count header, the session list in the kit's fixed sections (needs you first, the oldest
/// wait first, the kit's precedence only breaking ties), the undo bar the list owns and the kit's
/// keyboard map. Age alone orders a section so a fresh failure never jumps a request kept waiting.
pub(super) fn inbox(cards: &[&Value], now: i64) -> String {
    let mut rows: Vec<Row<'_>> = cards
        .iter()
        .map(|c| Row {
            card: c,
            state: state_of(c),
            since: clock::parse(s(c, "since")),
            pinned: c.get("urgent") == Some(&Value::Bool(true)) && !informational(c),
        })
        .collect();
    rows.sort_by_key(|r| (r.since.unwrap_or(i64::MAX), r.state.precedence));
    let mut h = counts_html(&rows);
    h.push_str("<div class=\"inbox\"><div class=\"inbox__list\">");
    h.push_str("<uk-session-list id=\"inbox\" class=\"uk-session-list\" role=\"listbox\" aria-label=\"For you\">");
    let mut details = String::new();
    for (id, label) in SECTIONS {
        let here: Vec<&Row<'_>> = rows
            .iter()
            .filter(|r| {
                if r.pinned {
                    id == "pinned"
                } else {
                    r.state.section == id
                }
            })
            .collect();
        if here.is_empty() {
            continue;
        }
        let _ = write!(
            h,
            "<section class=\"uk-section\" data-section=\"{id}\" role=\"group\" aria-labelledby=\"inbox-{id}\"><h3 class=\"uk-section__header\" id=\"inbox-{id}\"><span>{label}</span><span class=\"uk-section__count\">{}</span></h3><div class=\"uk-section__rows\">",
            here.len()
        );
        for r in &here {
            let detail = detail_html(r.card, now);
            h.push_str(&row_html(r, &detail));
            details.push_str(&detail);
        }
        h.push_str("</div>");
        if id == "more" {
            let _ = write!(
                h,
                "<button class=\"uk-btn uk-btn--quiet uk-section__more\" type=\"button\" aria-expanded=\"false\" data-action=\"toggle-more\">… {} more</button>",
                here.len()
            );
        }
        h.push_str("</section>");
    }
    h.push_str("</uk-session-list></div><section id=\"detail\" class=\"detail\" aria-label=\"Details\"><div class=\"detail__bar\"><button type=\"button\" class=\"uk-btn detail__back\">Back</button><span class=\"detail__pos muted\" role=\"status\"></span><button type=\"button\" class=\"uk-btn detail__prev\">Previous</button><button type=\"button\" class=\"uk-btn detail__next\">Next</button></div>");
    h.push_str(&details);
    h.push_str("</section></div><uk-shortcut-sheet></uk-shortcut-sheet>");
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(id: &str, kind: &str, since: &str, extra: &Value) -> Value {
        let mut c = json!({"id": id, "subject": format!("todo:{id}"), "kind": kind,
            "title": id, "since": since, "actions": ["done", "skip", "note"]});
        for (k, v) in extra.as_object().unwrap() {
            c[k] = v.clone();
        }
        c
    }

    #[test]
    fn each_card_is_in_one_queue_and_the_queues_add_up_to_needs_you() {
        let on = "2026-12-01T00:00:00+00:00";
        let cards = [
            card(
                "m",
                "merge",
                on,
                &json!({"merge": {"head": "h"}, "actions": []}),
            ),
            card("g", "gate", on, &json!({"actions": ["review", "approve"]})),
            card(
                "q",
                "decision",
                on,
                &json!({"actions": ["answer"], "replies": ["yes"]}),
            ),
            card("a", "todo", on, &json!({"actions": ["accept", "done"]})),
            card("t", "todo", on, &json!({})),
            card("s", "stale", on, &json!({})),
        ];
        let queues: Vec<&str> = cards.iter().map(queue_of).collect();
        assert_eq!(queues, ["pr", "pr", "decision", "decision", "todo", "fyi"]);
        let refs: Vec<&Value> = cards.iter().collect();
        let h = views(&refs);
        for (id, n) in [("needs", 5), ("prs", 2), ("decisions", 2), ("todo", 1)] {
            assert!(
                h.contains(&format!(
                    "href=\"#{id}\" data-view-link=\"{id}\"><b data-view-count=\"{id}\">{n}</b>"
                )),
                "{id}: {h}"
            );
        }
        assert!(inbox(&refs, 0).contains("data-queue=\"decision\""));
    }

    #[test]
    fn a_rows_button_is_coloured_by_what_it_does() {
        let row = |card: Value, body: &str| {
            let r = Row {
                card: &card,
                state: state_of(&card),
                since: None,
                pinned: false,
            };
            row_html(&r, body)
        };
        let decision = json!({"kind": "decision", "subject": "decision:1", "id": "c", "title": "Q?",
            "recommendation": "Yes", "replies": ["Yes", "No"], "actions": ["answer"]});
        let answers = ["Yes", "No"].map(|a| {
            format!("<button type=\"button\" class=\"uk-btn act\" data-action=\"answer\" data-reply=\"{a}\" disabled>{a}</button>")
        });
        let h = row(decision, &answers.concat());
        assert!(
            h.contains("uk-btn uk-btn--primary uk-btn--sm row-act"),
            "{h}"
        );
        let todo = json!({"kind": "todo", "subject": "todo:1", "id": "c", "title": "T", "actions": ["done"]});
        let h = row(todo, "<button data-action=\"done\">Done</button>");
        assert!(
            h.contains("uk-btn uk-btn--primary uk-btn--sm row-act"),
            "{h}"
        );
        for green in [
            "merge",
            "approve-merge",
            "approve",
            "approve-todo",
            "accept",
            "apply",
        ] {
            assert_eq!(tone(green), " uk-btn--go", "{green}");
        }
        for plain in ["gate", "skip", "note", "allow"] {
            assert_eq!(tone(plain), "", "{plain}");
        }
    }

    #[test]
    fn needs_you_comes_first_and_the_oldest_wait_leads_it() {
        let stale = card(
            "s",
            "stale",
            "2026-11-01T00:00:00+00:00",
            &json!({"actions": []}),
        );
        let newer = card("n", "todo", "2026-12-09T00:00:00+00:00", &json!({}));
        let older = card(
            "o",
            "decision",
            "2026-12-01T00:00:00+00:00",
            &json!({"actions": ["answer"], "replies": ["yes", "no"]}),
        );
        let urgent = card(
            "u",
            "todo",
            "2026-12-10T00:00:00+00:00",
            &json!({"urgent": true}),
        );
        let h = inbox(&[&stale, &newer, &older, &urgent], 0);
        let at = |n: &str| h.find(n).unwrap_or_else(|| panic!("{n}: {h}"));
        assert!(at("data-section=\"pinned\"") < at("data-section=\"needs\""));
        assert!(at("data-section=\"needs\"") < at("data-section=\"more\""));
        assert!(at("data-id=\"u\"") < at("data-id=\"o\""), "{h}");
        assert!(
            at("data-id=\"o\"") < at("data-id=\"n\""),
            "oldest first: {h}"
        );
        assert!(at("data-id=\"n\"") < at("data-id=\"s\""), "{h}");
        assert!(
            h.contains("data-filter=\"needs\" data-one=\"needs you\" data-many=\"need you\" aria-pressed=\"false\" data-tone=\"needs\"><b>3</b>need you</button>"),
            "the stale card isn't counted: {h}"
        );
    }

    #[test]
    fn a_decision_offers_its_replies_as_numbered_options_and_a_thread_one_none() {
        let d = card(
            "d",
            "decision",
            "2026-12-01T00:00:00+00:00",
            &json!({"actions": ["answer"], "replies": ["ship it", "hold"]}),
        );
        let h = inbox(&[&d], 0);
        assert!(h.contains("<button type=\"button\" class=\"uk-option\" aria-pressed=\"false\" data-pick=\"answer\" data-reply=\"ship it\"><span class=\"uk-option__num\">1</span><span class=\"uk-option__body\"><span class=\"uk-option__label\">ship it</span>"), "{h}");
        assert!(h.contains("data-reply=\"hold\"><span class=\"uk-option__num\">2</span>"));
        let mut t = d;
        t["page"] = json!(false);
        assert!(!inbox(&[&t], 0).contains("uk-option"));
    }

    fn phone_touch_selectors() -> Vec<String> {
        let css = super::super::render::CSS;
        let mut out = Vec::new();
        for block in css.split("@media (max-width: 480px) {").skip(1) {
            let inner = block.split("\n}").next().unwrap_or_default();
            for rule in inner.split('}') {
                let Some((sel, body)) = rule.split_once('{') else {
                    continue;
                };
                if body.contains("min-height: var(--uk-size-touch)") {
                    out.extend(sel.split(',').map(|x| x.trim().to_string()));
                }
            }
        }
        out
    }

    #[test]
    fn the_phone_rules_give_every_interactive_inbox_element_the_touch_size() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        let accept = card(
            "a",
            "todo",
            "2026-12-01T00:00:00+00:00",
            &json!({"actions": ["accept", "done"], "head": head,
                "accept": {"repo": "/w/r", "branch": "b", "record": "docs/r.md", "id": "R"},
                "accept_check": {"ok": true, "head": head, "repo": "o/r"}}),
        );
        let h = inbox(&[&accept], 0);
        let sels = phone_touch_selectors();
        for (what, in_html, rule) in [
            ("row", "class=\"uk-session\"", ".uk-session"),
            ("row menu", "", ".uk-session__more"),
            ("count filter", "class=\"uk-count\"", ".uk-count"),
            ("more fold", "", ".uk-section__more"),
            ("card button", "class=\"uk-btn act", ".detail .uk-btn"),
            ("detail fold", "", ".detail summary"),
            ("held button", "", "uk-hold-button .uk-btn"),
        ] {
            assert!(
                sels.iter().any(|s| s == rule),
                "{what}: {rule} not in {sels:?}"
            );
            assert!(h.contains(in_html), "{what}: {in_html} not in {h}");
        }
        let d = card(
            "d",
            "decision",
            "2026-12-01T00:00:00+00:00",
            &json!({"actions": ["answer"], "replies": ["yes"]}),
        );
        assert!(inbox(&[&d], 0).contains("class=\"uk-option\""));
        assert!(sels.iter().any(|s| s == ".uk-option"), "{sels:?}");
    }

    #[test]
    fn risky_buttons_are_marked_and_plain_ones_are_not() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        let buttons = |c: &Value, action: &str| -> Vec<String> {
            card_html(c, 0)
                .split("<button")
                .filter(|b| b.contains(&format!("data-action=\"{action}\"")))
                .map(str::to_string)
                .collect()
        };
        let marked = |c: &Value, action: &str| {
            let b = buttons(c, action);
            !b.is_empty() && b.iter().all(|x| x.contains("data-risky=\"1\""))
        };
        let plain = |c: &Value, action: &str| {
            let b = buttons(c, action);
            !b.is_empty() && b.iter().all(|x| !x.contains("data-risky"))
        };
        let gate = card(
            "g",
            "gate",
            "2026-12-01T00:00:00+00:00",
            &json!({"actions": ["approve"], "head": head}),
        );
        assert!(marked(&gate, "approve"));
        let accept = card(
            "a",
            "todo",
            "2026-12-01T00:00:00+00:00",
            &json!({"actions": ["accept", "done"], "head": head,
                "accept": {"repo": "/w/r", "branch": "b", "record": "docs/r.md", "id": "R"},
                "accept_check": {"ok": true, "head": head, "repo": "o/r"}}),
        );
        assert!(marked(&accept, "accept"));
        assert!(plain(&accept, "done"));
        let decision = card(
            "d",
            "decision",
            "2026-12-01T00:00:00+00:00",
            &json!({"actions": ["answer"], "replies": ["yes"]}),
        );
        assert!(plain(&decision, "answer"), "a plain reply is not risky");
        let mut policy = decision;
        policy["category"] = json!("policy");
        assert!(marked(&policy, "answer"), "a policy answer is risky");
        assert!(risky("apply", false) && !risky("done", false) && !risky("gate", false));
    }

    #[test]
    fn a_phone_holds_a_risky_button_after_its_two_taps_and_never_instead_of_them() {
        let js = super::super::render::JS;
        for needle in [
            "if (heldOnPhone(b)) return notice(",
            "root.querySelectorAll(\"button.act[data-risky]\")",
            "document.createElement(\"uk-hold-button\")",
            "document.addEventListener(\"uk-hold\"",
            "const p = hand.held(b), was = p || hand.read(b);",
        ] {
            assert!(js.contains(needle), "{needle}");
        }
        let kit = super::super::kit::JS;
        let hold = &kit[kit.find("var HoldButton = class").unwrap()..];
        let refuse = hold.find("if (this.confirming && !this.armed) {").unwrap();
        assert!(
            refuse < hold.find("new CustomEvent(\"uk-hold\"").unwrap(),
            "the kit reports no hold of a button that isn't armed"
        );
        assert!(
            !js.contains("delete b.dataset.confirm"),
            "the first tap stays"
        );
        let gate = js.find("if (heldOnPhone(b)) return notice(").unwrap();
        let at = gate + js[gate..].find("act(p);").unwrap();
        let post = at + js[at..].find("await post(path, body)").unwrap();
        assert!(gate < at && at < post, "the hold gates before a post");
    }

    #[test]
    fn the_page_orders_the_list_through_the_kit_and_takes_a_held_key_as_one_press() {
        let js = super::super::render::JS;
        assert!(js.contains("list.compare = "));
        assert!(!js.contains("list.regroup = "), "the kit isn't patched");
        let held = js
            .find("if (isAction(el) && e.repeat) { heardAt = now(); return stop(e); }")
            .unwrap();
        let press = held
            + js[held..]
                .find("begin(\"key\", el, { key, code: e.code });")
                .unwrap();
        assert!(press - held < 250, "a repeat begins no press");
    }

    #[test]
    fn a_rows_title_drops_what_the_row_says_elsewhere() {
        let t = |title: &str, domain: &str| {
            plain_title(&json!({"title": title, "subject": "todo:1", "domain": domain}))
        };
        for (title, domain, plain, names) in [
            (
                "Merge platform#65: Un-gate non-release workflows (decision 4602)",
                "platform",
                "Un-gate non-release workflows",
                vec!["platform#65", "decision 4602"],
            ),
            (
                "Merge urzua#903: ADR-116 (Proposed): repositories track work as records",
                "urzua",
                "Repositories track work as records",
                vec!["urzua#903", "ADR-116"],
            ),
            (
                "Merge kit#78: MILE-6: Done, with evidence",
                "kit",
                "MILE-6: Done, with evidence",
                vec!["kit#78"],
            ),
            (
                "Merge garita#208: chore: prepare release 0.6.4",
                "pr-steward",
                "Prepare release 0.6.4",
                vec!["garita#208"],
            ),
            (
                "kit MILE-13: have someone set it up",
                "kit",
                "Have someone set it up",
                vec!["MILE-13"],
            ),
            (
                "Confirm: ship on green",
                "kit",
                "Confirm: ship on green",
                vec![],
            ),
            ("kitchen: tidy", "kit", "Kitchen: tidy", vec![]),
        ] {
            assert_eq!(
                t(title, domain),
                (
                    plain.to_string(),
                    names.iter().map(ToString::to_string).collect()
                ),
                "{title}"
            );
        }
        assert_eq!(
            first_sentence("Ships v1.2 today. Then rests."),
            "Ships v1.2 today."
        );
        assert_eq!(first_sentence("Fin\u{e9}. Encore"), "Fin\u{e9}.");
    }

    #[test]
    fn a_rows_button_is_the_recommended_reply_or_the_next_step_and_never_a_guess() {
        let on = "2026-12-01T00:00:00+00:00";
        let ask = |rec: &str, replies: &[&str]| {
            inbox(
                &[&card(
                    "d",
                    "decision",
                    on,
                    &json!({"actions": ["answer"], "replies": replies, "recommendation": rec}),
                )],
                0,
            )
        };
        let button = |h: &str| {
            let i = h.find("row-act\"")?;
            let b = &h[i..];
            Some(b[..b.find("</button>")?].to_string())
        };
        let b = button(&ask("Yes", &["Yes", "No"])).unwrap();
        assert!(b.contains("data-pick=\"answer\" data-reply=\"Yes\""), "{b}");
        for (rec, replies) in [
            ("", vec!["Yes", "No"]),
            ("Either works", vec!["Yes", "No"]),
            (
                "a reply that is far too long to fit on a row",
                vec!["a reply that is far too long to fit on a row", "No"],
            ),
        ] {
            assert_eq!(button(&ask(rec, &replies)), None, "{rec}");
        }
        let todo = inbox(&[&card("t", "todo", on, &json!({}))], 0);
        assert!(button(&todo).unwrap().contains("data-pick=\"done\""));
        let asks = card(
            "t",
            "todo",
            on,
            &json!({"actions": ["answer"], "replies": ["Yes", "No"]}),
        );
        assert_eq!(
            button(&inbox(&[&asks], 0)),
            None,
            "no reply is picked for them"
        );
        let unready = card(
            "m",
            "merge",
            on,
            &json!({"merge": {"head": "h"}, "actions": []}),
        );
        assert_eq!(button(&inbox(&[&unready], 0)), None, "nothing to press yet");
    }

    #[test]
    fn every_row_opens_its_own_detail_on_the_page() {
        let js = super::super::render::JS;
        for old in ["openPeek", "closePeek", "peekRow", "Open it in PRs"] {
            assert!(!js.contains(old), "{old}");
        }
        // Kept over a refresh: the selection, the tab, the detail's scroll and typed text.
        for key in ["podio.selected", "podio.view", "podio.pane", "podio.drafts"] {
            assert!(js.contains(key), "{key}");
        }
        assert!(
            js.contains("x.value !== x.defaultValue"),
            "a setting shown with its stored value never holds a refresh"
        );
    }
}
