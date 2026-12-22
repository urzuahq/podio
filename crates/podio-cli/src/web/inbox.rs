//! The inbox: For you's cards as the kit's session list, server-rendered in the sections, order and
//! markup the kit's `uk-session-list` would give them, each row's full card in its peek panel.

use std::fmt::Write as _;

use serde_json::Value;

use super::merge::ready_step;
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
            || (at_head("awaiting") && is_set(m["awaiting"].get("failed")));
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

/// The answers a number key picks in the peek, each naming the card button it presses:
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
                o.push((format!("Approve {short}"), "approve", String::new()));
            }
            "accept" if has("accept") => o.push(("Accept".into(), "accept", String::new())),
            "apply" if has("apply") => o.push(("Apply".into(), "apply", String::new())),
            _ => {}
        }
    }
    if s(card, "kind") == "merge" {
        if is_set(card["merge"].get("approve_only")) && has("approve-todo") {
            o.push(("Approve (no merge)".into(), "approve-todo", String::new()));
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

fn row_html(r: &Row<'_>, now: i64) -> String {
    let card = r.card;
    let title = match s(card, "title") {
        "" => s(card, "subject"),
        t => t,
    };
    let q = question(card);
    let body = card_html(card, now);
    let mut meta: Vec<String> = Vec::new();
    let domain = s(card, "domain");
    if !domain.is_empty() {
        meta.push(esc(domain));
    }
    if let Some((_, id)) = s(card, "subject")
        .split_once(':')
        .filter(|(k, _)| matches!(*k, "todo" | "decision"))
    {
        meta.push(format!("#{}", esc(id)));
    }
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
        opts = format!("<div class=\"uk-peek__options\">{opts}</div>");
    }
    let body = if super::queue::reviewable(card) {
        format!(
            "<p class=\"uk-peek__more\"><a href=\"#review-{}\">Open it in PRs</a></p>",
            esc(s(card, "id"))
        )
    } else {
        body
    };
    let waiting = if s(card, "since").is_empty() {
        String::new()
    } else {
        format!("waiting {}", status::rel(s(card, "since"), true))
    };
    let since_ms = r.since.map(|t| (t * 1000).to_string()).unwrap_or_default();
    format!(
        "<div class=\"uk-session\" data-id=\"{id}\" data-state=\"{st}\" data-count=\"{count}\" data-since=\"{since_ms}\"{pinned}{needs} data-kind=\"{kind}\" data-queue=\"{queue}\" role=\"option\" aria-selected=\"false\" tabindex=\"-1\"><span class=\"uk-glyph uk-session__glyph\" data-state=\"{st}\" aria-hidden=\"true\"></span><span class=\"uk-session__title\">{title}</span><span class=\"uk-session__summary\"{qattr}>{q}</span><span class=\"uk-session__meta\">{meta}</span><span class=\"uk-session__state\">{label}</span><div class=\"uk-peek\" data-send-on-pick hidden><p class=\"uk-peek__question\">{title}</p><div class=\"uk-peek__meta\">{waiting}</div>{opts}{body}</div></div>",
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
        title = esc(title),
        qattr = if s(card, "kind") == "decision" {
            " data-question"
        } else {
            ""
        },
        q = esc(q),
        meta = meta.join(" · "),
        label = status::state_label(r.state.label, r.state.tone, r.state.id),
    )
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
    h.push_str("<uk-session-list id=\"inbox\" class=\"uk-session-list\" role=\"listbox\" aria-label=\"For you\">");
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
            h.push_str(&row_html(r, now));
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
    h.push_str("</uk-session-list><uk-shortcut-sheet></uk-shortcut-sheet>");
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
            ("card button", "class=\"uk-btn act", ".uk-peek .uk-btn"),
            ("peek fold", "", ".uk-peek summary"),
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
            "b.dataset.risky && phone.matches && !held",
            "document.querySelectorAll(\"button.act[data-risky]\")",
            "document.createElement(\"uk-hold-button\")",
            "document.addEventListener(\"uk-hold\"",
            "b.dataset.state === \"armed\"",
            "act(b, false, true)",
        ] {
            assert!(js.contains(needle), "{needle}");
        }
        assert!(
            !js.contains("delete b.dataset.confirm"),
            "the first tap stays"
        );
        let at = js.find("async function act(").unwrap();
        let gate = js.find("b.dataset.risky && phone.matches").unwrap();
        let post = at + js[at..].find("await post(path, body)").unwrap();
        assert!(at < gate && gate < post, "the hold gates before a post");
    }

    #[test]
    fn the_page_orders_the_list_through_the_kit_and_takes_a_held_key_as_one_press() {
        let js = super::super::render::JS;
        assert!(js.contains("list.compare = "));
        assert!(!js.contains("list.regroup = "), "the kit isn't patched");
        let held = js.find("if (e.repeat) return;").unwrap();
        let press = held + js[held..].find("b.click();").unwrap();
        assert!(press - held < 700, "checked in the number-key handler");
    }
}
