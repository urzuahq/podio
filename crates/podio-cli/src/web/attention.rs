//! Attention outside the inbox: the tab title and badge count, the command palette over the
//! inbox's cards, and the feed of notifications podio's notify framework has recorded. All of it
//! is read-only.

use std::fmt::Write as _;

use serde_json::Value;

use super::inbox;
use super::render::{esc, s};
use super::status::{self, CHEVRON};

/// The tab title: the scope, with the count that needs the person in front when it isn't zero.
pub(super) fn title(scope: &str, needs: usize) -> String {
    if needs == 0 {
        format!("{} · podio", esc(scope))
    } else {
        format!("({needs}) {} · podio", esc(scope))
    }
}

/// The badge in the header; hidden at zero so the script can show it later.
pub(super) fn badge(needs: usize) -> String {
    let hidden = if needs == 0 { " hidden" } else { "" };
    format!(
        "<span id=\"attn-badge\" class=\"uk-chip\" data-tone=\"needs\" aria-label=\"{needs} need you\"{hidden}>{needs}</span>"
    )
}

/// A PR's number, from its subject (`pr:<owner>/<repo>#<n>`) or its URL.
fn pr_number(card: &Value) -> Option<&str> {
    let n = s(card, "subject")
        .strip_prefix("pr:")
        .and_then(|r| r.rsplit_once('#'))
        .map(|(_, n)| n)
        .or_else(|| s(card, "url").rsplit_once("/pull/").map(|(_, n)| n))?;
    let n = n.split(['/', '?', '#']).next().unwrap_or_default();
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(n)
}

/// The kit's command palette (`uk-command-palette`, opened by Ctrl/⌘ + K) with one item per
/// inbox card. The kit filters by `s:` state, `a:` agent, `m:` machine and `#` PR.
pub(super) fn palette(cards: &[&Value]) -> String {
    if cards.is_empty() {
        return String::new();
    }
    let mut items = String::new();
    for card in cards {
        let (state, label) = inbox::state_of_card(card);
        let title = match s(card, "title") {
            "" => s(card, "subject"),
            t => t,
        };
        let mut attrs = String::new();
        let domain = s(card, "domain");
        if !domain.is_empty() {
            let _ = write!(attrs, " data-agent=\"{}\"", esc(domain));
        }
        let machine = s(card, "machine");
        if !machine.is_empty() {
            let _ = write!(attrs, " data-machine=\"{}\"", esc(machine));
        }
        let pr = pr_number(card);
        if let Some(n) = pr {
            let _ = write!(attrs, " data-pr=\"{n}\"");
        }
        let mut meta = vec![label.to_string()];
        if !domain.is_empty() {
            meta.push(domain.to_string());
        }
        if let Some(n) = pr {
            meta.push(format!("#{n}"));
        }
        let _ = write!(
            items,
            "<div class=\"uk-palette__item\" data-id=\"{}\" data-state=\"{state}\"{attrs}><span class=\"uk-palette__title\">{}</span><span class=\"uk-palette__meta\">{}</span></div>",
            esc(s(card, "id")),
            esc(title),
            esc(&meta.join(" · "))
        );
    }
    format!(
        "<uk-command-palette global><dialog class=\"uk-palette\" aria-label=\"Command palette\"><input class=\"uk-palette__input\" type=\"text\" placeholder=\"Find a card · s:needs a:agent m:machine #12\" aria-label=\"Find a card\"><div class=\"uk-palette__list\">{items}</div><p class=\"uk-palette__empty\" hidden>No card matches.</p></dialog></uk-command-palette>"
    )
}

/// The notifications the store records, as the kit's feed. No status document yet shows nothing;
/// the entries carry no skill or address.
pub(super) fn feed(status: &Value) -> String {
    if !status.is_object() {
        return String::new();
    }
    let list = status
        .get("notified")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut notes = String::new();
    for n in list {
        let _ = write!(
            notes,
            "<div class=\"uk-note\" role=\"listitem\" data-id=\"{}\" data-urgency=\"{}\"><span class=\"uk-glyph\" data-state=\"needs-answer\" aria-hidden=\"true\"></span><div class=\"uk-note__body\"><p class=\"uk-note__title\">{}</p><p class=\"uk-note__text\">{}</p></div><div class=\"uk-note__side\"><span class=\"uk-note__time\">{}</span><span class=\"uk-note__hint\"></span></div></div>",
            esc(s(n, "key")),
            esc(s(n, "urgency")),
            esc(s(n, "title")),
            esc(s(n, "message")),
            status::rel(s(n, "at"), false)
        );
    }
    if notes.is_empty() {
        notes = "<p class=\"muted\">Nothing has been sent.</p>".into();
    }
    format!(
        "<section id=\"notified\"><details class=\"uk-disclosure fold\" data-key=\"sec:notified\"><summary>{CHEVRON}<h2>Notifications <span class=\"count\">{}</span></h2></summary><uk-notification-feed><div class=\"uk-feed\" role=\"list\">{notes}</div></uk-notification-feed></details></section>",
        list.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::render;
    use serde_json::json;

    fn doc(cards: &Value) -> Value {
        json!({"at": "2026-12-10T12:00:00+00:00", "github": {"status": "ok"},
            "cards": cards, "merged": [], "domain_items": []})
    }

    fn todo(id: &str, extra: &Value) -> Value {
        let mut c = json!({"id": id, "subject": format!("todo:{id}"), "kind": "todo", "title": id,
            "since": "2026-12-09T00:00:00+00:00", "actions": ["done", "skip", "note"]});
        for (k, v) in extra.as_object().unwrap() {
            c[k] = v.clone();
        }
        c
    }

    #[test]
    fn the_page_title_and_badge_use_the_count_headers_number() {
        let cards = json!([
            todo("a", &json!({})),
            todo("b", &json!({"urgent": true})),
            todo(
                "w",
                &json!({"kind": "merge", "merge": {"head": "h", "queued": {"head": "h"}}})
            ),
            todo("s", &json!({"kind": "stale", "actions": []})),
        ]);
        let h = render::page_in("scope", &doc(&cards), &Value::Null, None, "v1");
        assert!(h.contains("<title>(2) scope · podio</title>"), "{h}");
        assert!(h.contains("aria-label=\"2 need you\">2</span>"), "{h}");
        assert!(h.contains("<b>2</b>need you</button>"), "{h}");
        assert_eq!(h.matches(" data-needs ").count(), 2, "{h}");
        let none = render::page_in("scope", &doc(&json!([])), &Value::Null, None, "v1");
        assert!(none.contains("<title>scope · podio</title>"), "{none}");
        assert!(none.contains(" hidden>0</span>"), "{none}");
    }

    #[test]
    fn the_page_carries_the_palette_and_the_feed() {
        let cards = json!([todo("a", &json!({"domain": "api"}))]);
        let status = json!({"notified": [
            {"key": "t:1", "urgency": "normal", "title": "For you", "message": "Pick a name"}]});
        let h = render::page_in("scope", &doc(&cards), &status, None, "v1");
        assert!(h.contains("<uk-command-palette global>"), "{h}");
        assert!(h.contains("data-agent=\"api\""), "{h}");
        assert!(h.contains("<uk-notification-feed>"), "{h}");
        assert!(h.contains("Pick a name"), "{h}");
        let bare = render::page_in("scope", &doc(&cards), &Value::Null, None, "v1");
        assert!(!bare.contains("uk-notification-feed"), "{bare}");
    }

    #[test]
    fn the_title_and_badge_carry_the_count() {
        assert_eq!(title("s<", 3), "(3) s&lt; · podio");
        assert_eq!(title("s", 0), "s · podio");
        assert!(badge(3).contains("data-tone=\"needs\" aria-label=\"3 need you\">3</span>"));
        assert!(badge(0).contains(" hidden>0<"));
    }

    #[test]
    fn a_palette_item_carries_what_the_kit_filters_on() {
        let pr = json!({"id": "todo:1@x", "subject": "todo:1", "kind": "merge", "title": "Ship <it>",
            "domain": "api", "machine": "box", "url": "https://github.com/o/r/pull/42", "actions": []});
        let gate = json!({"id": "pr:o/r#8", "subject": "pr:o/r#8", "kind": "gate", "title": "Gate",
            "actions": ["approve"]});
        let h = palette(&[&pr, &gate]);
        assert!(h.contains("<uk-command-palette global>"), "{h}");
        assert!(h.contains(
            "data-id=\"todo:1@x\" data-state=\"needs-approval\" data-agent=\"api\" data-machine=\"box\" data-pr=\"42\">"
        ), "{h}");
        assert!(
            h.contains("data-id=\"pr:o/r#8\" data-state=\"needs-approval\" data-pr=\"8\">"),
            "{h}"
        );
        assert!(h.contains("Ship &lt;it&gt;"), "{h}");
        assert!(h.contains("Needs approval · api · #42"), "{h}");
        assert_eq!(palette(&[]), "");
    }

    #[test]
    fn the_feed_lists_the_recorded_notifications_and_nothing_about_where_they_went() {
        let st = json!({"notified": [
            {"key": "d:1", "urgency": "urgent", "title": "Urgent: Needs you", "message": "Ship <it>?", "at": "2026-12-10T11:00:00+00:00",
             "skill": "ntfy", "link": "https://ntfy.example/topic"},
        ]});
        let h = feed(&st);
        assert!(h.contains("<uk-notification-feed>"), "{h}");
        assert!(h.contains("data-id=\"d:1\" data-urgency=\"urgent\""), "{h}");
        assert!(h.contains("Urgent: Needs you"), "{h}");
        assert!(h.contains("Ship &lt;it&gt;?"), "{h}");
        assert!(
            h.contains("<time datetime=\"2026-12-10T11:00:00+00:00\""),
            "{h}"
        );
        assert!(h.contains("<span class=\"count\">1</span>"), "{h}");
        assert!(!h.contains("ntfy"), "{h}");
        assert!(feed(&json!({"notified": []})).contains("Nothing has been sent."));
        assert!(feed(&json!({"scope": "s"})).contains("Nothing has been sent."));
        assert_eq!(feed(&Value::Null), "");
    }
}
