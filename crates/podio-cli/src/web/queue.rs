//! The review queue: every PR card that waits on the person, from every domain, as the kit's
//! review cards. Each leads with its verdict, risk and evidence, then the PR panel, which holds
//! the card itself, so its buttons are the card's own: same routes, card and head binding.

use std::fmt::Write as _;

use serde_json::{json, Value};

use super::render::{card_html, esc, s};
use super::status;
use crate::records::clock;
use crate::records::common::{is_set, py_str};

fn short(h: &str) -> &str {
    h.get(..7).unwrap_or(h)
}

fn list(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|x| py_str(Some(x)))
        .collect()
}

pub(super) fn reviewable(card: &Value) -> bool {
    matches!(s(card, "kind"), "merge" | "gate")
}

/// The PR's pinned head: a Merge card's `merge.head`, a gate card's `head`.
fn head_of(card: &Value) -> &str {
    match s(&card["merge"], "head") {
        "" => s(card, "head"),
        h => h,
    }
}

/// Puts the latest `pr.review` for each queued card's PR on the card as `review`.
pub(super) fn add_reviews(store: &podio_state::Store, doc: &mut Value) {
    let Some(cards) = doc.get_mut("cards").and_then(Value::as_array_mut) else {
        return;
    };
    for c in cards.iter_mut().filter(|c| reviewable(c)) {
        let url = s(c, "url").to_string();
        if url.is_empty() {
            continue;
        }
        if let Ok(Some(ev)) = store.last_event("pr.review", &url) {
            let p = &ev.payload;
            c["review"] = json!({"reviewer": p.get("reviewer").cloned().unwrap_or_else(|| json!(ev.actor)),
                "verdict": p["verdict"], "findings": p["findings"], "head": p["head"],
                "at": p.get("at").cloned().unwrap_or_else(|| json!(ev.ts))});
        }
    }
}

/// The kit's PR state for a card's PR, and the word its badge shows.
fn pr_state(card: &Value) -> (&'static str, &'static str) {
    if s(card, "kind") == "gate" {
        return ("pending", "needs you");
    }
    let m = &card["merge"];
    let c = &card["merge_check"];
    let at_head =
        |k: &str| m[k].is_object() && !s(m, "head").is_empty() && s(&m[k], "head") == s(m, "head");
    if (at_head("rate_limited") && is_set(m["rate_limited"].get("failed")))
        || (at_head("awaiting") && is_set(m["awaiting"].get("failed")))
    {
        return ("failing", "failed");
    }
    if at_head("queued") || at_head("auto") {
        return ("pending", "landing");
    }
    if at_head("awaiting") {
        return ("pending", "approved");
    }
    if at_head("rate_limited") {
        return ("pending", "queued");
    }
    if !c.is_object() {
        return ("pending", "not read");
    }
    if !list(&c["blocked"]).is_empty() {
        return ("closed", "blocked");
    }
    if !list(&c["checks_red"]).is_empty() || !list(&c["failing"]).is_empty() {
        return ("failing", "failing");
    }
    if is_set(m.get("needs_approval")) || c["needs_approval"] == true {
        return ("changes", "needs approval");
    }
    if c["ok"] == true {
        return ("ready", "ready");
    }
    ("pending", "waiting")
}

fn pr_badge(card: &Value) -> String {
    let url = s(card, "url");
    let parts: Vec<&str> = url.split('/').collect();
    let num = match (parts.get(3), parts.get(4), parts.get(6)) {
        (Some(o), Some(r), Some(n)) => format!("{o}/{r}#{n}"),
        _ => url.to_string(),
    };
    let (st, word) = pr_state(card);
    let inner = format!(
        "<span class=\"uk-pr__num\">{}</span><span class=\"uk-pr__state\">{word}</span>",
        esc(&num)
    );
    if url.starts_with("https://") {
        format!(
            "<a class=\"uk-pr\" data-pr=\"{st}\" href=\"{}\" rel=\"noopener noreferrer\" target=\"_blank\">{inner}</a>",
            esc(url)
        )
    } else {
        format!("<span class=\"uk-pr\" data-pr=\"{st}\">{inner}</span>")
    }
}

/// The risk level and its words: a class no one but the person may merge (guarded, given
/// approvals, unknown) or a gate that asks for them is high; any other class is low.
fn risk(card: &Value) -> (&'static str, String) {
    if s(card, "kind") == "gate" {
        let class = match s(&card["gate"], "class") {
            "" => "gate",
            c => c,
        };
        return ("high", format!("{class} · needs you"));
    }
    let class = match s(card, "class") {
        "" => "unknown",
        c => c,
    };
    if card["override_ok"] == false || class == "unknown" {
        ("high", format!("{class} · needs you"))
    } else {
        ("low", class.to_string())
    }
}

fn risk_label(card: &Value) -> String {
    let (level, label) = risk(card);
    let tone = if level == "high" { "error" } else { "done" };
    format!(
        "<span class=\"uk-state\" data-state=\"risk-{level}\" data-tone=\"{tone}\" data-risk=\"{level}\"><span class=\"uk-risk\" data-level=\"{level}\" aria-hidden=\"true\"><i></i><i></i><i></i></span><span class=\"uk-state__label\">{}</span></span>",
        esc(&label)
    )
}

/// What the card would do now, in the Merge card's own terms.
fn verdict(card: &Value) -> String {
    if s(card, "kind") == "gate" {
        return format!("Needs your approval at {}", short(head_of(card)));
    }
    let m = &card["merge"];
    let c = &card["merge_check"];
    let at_head =
        |k: &str| m[k].is_object() && !s(m, "head").is_empty() && s(&m[k], "head") == s(m, "head");
    if at_head("rate_limited") {
        return match s(&m["rate_limited"], "failed") {
            "" => "Queued behind a GitHub limit".into(),
            why => format!("Not done: {why}"),
        };
    }
    if at_head("queued") || at_head("auto") {
        return "Landing: GitHub merges it".into();
    }
    if at_head("awaiting") {
        return match s(&m["awaiting"], "failed") {
            "" => {
                // Checks turn green by themselves; anything else it waits on is named, since the
                // person may have to act.
                let waits: Vec<String> = list(&card["waits_on"])
                    .into_iter()
                    .chain(list(&c["waiting"]))
                    .filter(|w| !w.ends_with("(pending)") && !w.ends_with("(not reported yet)"))
                    .collect();
                if waits.is_empty() {
                    "Approved; merges when its checks are green".into()
                } else {
                    format!(
                        "Approved, but not merging yet: waits on {}",
                        waits.join(", ")
                    )
                }
            }
            why => format!("Not merged: {why}"),
        };
    }
    if !c.is_object() {
        return "Checks not read yet".into();
    }
    let blocked = list(&c["blocked"]);
    if !blocked.is_empty() {
        return format!("Can't merge: {}", blocked.join(", "));
    }
    let red = list(&c["checks_red"]);
    if !red.is_empty() {
        return format!("Checks red: {}", red.join(", "));
    }
    let waits = list(&card["waits_on"]);
    if !waits.is_empty() {
        return format!("Waits on: {}", waits.join(", "));
    }
    if let Some(r) = super::merge_html::reset(card) {
        return r;
    }
    if is_set(m.get("approve_only")) {
        return "Approve only: never merges".into();
    }
    if is_set(m.get("needs_approval")) || c["needs_approval"] == true {
        return "Needs your approval, then merges when green".into();
    }
    if !list(&c["checks_running"]).is_empty() {
        return "Checks running".into();
    }
    if super::merge::ready_step(card).is_some() {
        return "Ready to merge".into();
    }
    let mut left = list(&c["failing"]);
    left.extend(list(&c["waiting"]));
    if left.is_empty() {
        "Not ready".into()
    } else {
        format!("Not ready: {}", left.join(", "))
    }
}

/// One evidence line: the kit's glyph state and the words.
fn ev(state: &str, text: &str) -> String {
    format!(
        "<li data-state=\"{state}\"><span class=\"uk-glyph\" data-state=\"{state}\" aria-hidden=\"true\"></span><span>{}</span></li>",
        esc(text)
    )
}

fn review_line(card: &Value) -> String {
    let r = &card["review"];
    if !r.is_object() {
        return ev("idle", "No agent review recorded");
    }
    let by = s(r, "reviewer");
    let at = s(r, "head");
    if at.is_empty() || at != head_of(card) {
        return ev(
            "unverified",
            &format!("Reviewed by {by} at {}, not this head", short(at)),
        );
    }
    if s(r, "verdict") == "clean" {
        ev("ready", &format!("Reviewed clean by {by} at {}", short(at)))
    } else {
        let found = match r.get("findings") {
            Some(Value::String(f)) if !f.trim().is_empty() => f.clone(),
            Some(Value::Array(fs)) if !fs.is_empty() => fs
                .iter()
                .map(|f| py_str(Some(f)))
                .collect::<Vec<_>>()
                .join("; "),
            _ => format!("not clean ({})", py_str(r.get("verdict"))),
        };
        ev("failed", &format!("Review by {by} found: {found}"))
    }
}

fn evidence(card: &Value) -> String {
    let mut h = String::from("<ul class=\"uk-evidence\">");
    h.push_str(&review_line(card));
    if s(card, "kind") == "gate" {
        let reason = s(card, "reason");
        if !reason.is_empty() {
            h.push_str(&ev("needs-approval", reason));
        }
        for r in card["requires"].as_array().into_iter().flatten() {
            let what = [s(r, "path"), s(r, "pattern"), s(r, "rule")]
                .into_iter()
                .find(|t| !t.is_empty())
                .unwrap_or_default();
            if !what.is_empty() {
                h.push_str(&ev("unverified", &format!("Matched {what}")));
            }
        }
        h.push_str("</ul>");
        return h;
    }
    let c = &card["merge_check"];
    if c.is_object() {
        let red = list(&c["checks_red"]);
        let running = list(&c["checks_running"]);
        let until = list(&c["until_approval"]);
        if !red.is_empty() {
            h.push_str(&ev("failed", &format!("Checks red: {}", red.join(", "))));
        }
        if !running.is_empty() {
            h.push_str(&ev(
                "working",
                &format!("Checks running: {}", running.join(", ")),
            ));
        }
        if !until.is_empty() {
            h.push_str(&ev(
                "unverified",
                &format!("Red until you approve: {}", until.join(", ")),
            ));
        }
        if red.is_empty() && running.is_empty() && c["ok"] == true {
            h.push_str(&ev("ready", "Required checks, review and mergeable: green"));
        }
    } else {
        h.push_str(&ev("idle", "GitHub not read yet"));
    }
    for (n, g) in card["gates"].as_object().into_iter().flatten() {
        let state = s(g, "state");
        let glyph = match state {
            "clean" | "addressed" | "skipped" => "ready",
            _ if g["blocks"] == true => "failed",
            _ => "working",
        };
        h.push_str(&ev(glyph, &format!("Gate {n}: {state}")));
    }
    h.push_str("</ul>");
    h
}

fn diffstat(card: &Value) -> String {
    let d = &card["merge_check"]["detail"];
    if !d.is_object() {
        return String::new();
    }
    let n = d["changed_files"].as_i64().unwrap_or(0);
    format!(
        "<span class=\"uk-diffstat\"><span class=\"uk-diffstat__add\">+{}</span><span class=\"uk-diffstat__del\">−{}</span></span><span class=\"muted\">{n} file{}</span>",
        d["additions"].as_i64().unwrap_or(0),
        d["deletions"].as_i64().unwrap_or(0),
        if n == 1 { "" } else { "s" }
    )
}

/// The PR's checks as the kit's check rows: red and running required checks block the merge.
fn checks(card: &Value) -> String {
    let c = &card["merge_check"];
    let mut rows: Vec<(&str, String, &str, bool)> = Vec::new();
    for n in list(&c["checks_red"]) {
        rows.push(("failed", n, "red", true));
    }
    for n in list(&c["checks_running"]) {
        rows.push(("working", n, "running", true));
    }
    for n in list(&c["until_approval"]) {
        rows.push(("unverified", n, "red until you approve", false));
    }
    if rows.is_empty() && c["ok"] == true {
        rows.push(("ready", "Required checks".into(), "green", false));
    }
    if rows.is_empty() {
        return String::new();
    }
    let mut h = String::from("<ul class=\"uk-checks\">");
    for (st, name, detail, blocking) in rows {
        let _ = write!(
            h,
            "<li class=\"uk-check\" data-state=\"{st}\"{}><span class=\"uk-glyph\" data-state=\"{st}\" aria-hidden=\"true\"></span><span class=\"uk-check__name\">{}</span><span class=\"uk-check__detail\">{detail}</span></li>",
            if blocking { " data-blocking" } else { "" },
            esc(&name)
        );
    }
    h.push_str("</ul>");
    h
}

/// The kit's PR panel: the PR's state, head and checks, then the card with its own buttons.
fn panel(card: &Value, now: i64) -> String {
    let (st, _) = pr_state(card);
    let url = s(card, "url");
    let repo = url.split('/').skip(3).take(2).collect::<Vec<_>>().join("/");
    let blocked = list(&card["merge_check"]["blocked"]);
    let blocked = if blocked.is_empty() {
        "<p class=\"uk-prpanel__blocked\" hidden></p>".to_string()
    } else {
        format!(
            "<p class=\"uk-prpanel__blocked\">Can't merge: {}</p>",
            esc(&blocked.join(", "))
        )
    };
    format!(
        "<section class=\"uk-prpanel uk-prpanel--wide\" data-pr=\"{st}\"><div class=\"uk-prpanel__head\"><h4 class=\"uk-prpanel__title\">{badge}</h4><p class=\"uk-prpanel__branch\">{repo} @ {head}</p>{blocked}</div><div role=\"tabpanel\">{checks}{card}</div></section>",
        badge = pr_badge(card),
        repo = esc(&repo),
        head = esc(short(head_of(card))),
        checks = checks(card),
        card = card_html(card, now),
    )
}

fn item(card: &Value, now: i64) -> String {
    let title = match s(card, "title") {
        "" => s(card, "subject"),
        t => t,
    };
    let domain = match s(card, "domain") {
        "" => "no domain",
        d => d,
    };
    let age = if s(card, "since").is_empty() {
        String::new()
    } else {
        format!(
            "<span class=\"uk-review__age\">waiting {}</span>",
            status::rel(s(card, "since"), true)
        )
    };
    format!(
        "<div class=\"uk-review\" role=\"listitem\" id=\"review-{id}\" data-review=\"{id}\" data-domain=\"{dom}\"><div class=\"uk-review__head\">{badge}{tag}{risk}{stat}{age}</div><p class=\"uk-review__verdict\">{verdict}</p><p class=\"uk-review__summary\">{title}</p><details class=\"uk-disclosure review-more\" data-key=\"review:{id}\"><summary>{chevron}Evidence and actions</summary>{evidence}{panel}</details></div>",
        id = esc(s(card, "id")),
        dom = esc(domain),
        badge = pr_badge(card),
        tag = status::tag(domain),
        risk = risk_label(card),
        stat = diffstat(card),
        verdict = esc(&verdict(card)),
        title = esc(title),
        chevron = status::CHEVRON,
        evidence = evidence(card),
        panel = panel(card, now),
    )
}

/// Every Merge and gate card, whatever its domain, newest first as in the inbox; nothing when none waits.
pub(super) fn queue(cards: &[&Value], now: i64) -> String {
    let mut q: Vec<&Value> = cards.iter().copied().filter(|c| reviewable(c)).collect();
    if q.is_empty() {
        return String::new();
    }
    q.sort_by_key(|c| std::cmp::Reverse(clock::parse(s(c, "since")).unwrap_or(i64::MIN)));
    let ready = q
        .iter()
        .filter(|c| super::merge::ready_step(c).is_some())
        .count();
    let domains = {
        let mut d: Vec<&str> = q.iter().map(|c| s(c, "domain")).collect();
        d.sort_unstable();
        d.dedup();
        d.len()
    };
    let mut h = format!(
        "<section class=\"review-queue\"><h2>Review queue <span class=\"count\">{n}</span></h2><div class=\"uk-review-queue\" role=\"list\" aria-label=\"Review queue\"><div class=\"uk-review-queue__head\"><strong>{n} to review</strong><span>{ready} ready to merge · {domains} domain{s}</span></div>",
        n = q.len(),
        s = if domains == 1 { "" } else { "s" },
    );
    for c in q {
        h.push_str(&item(c, now));
    }
    h.push_str("</div></section>");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merge(id: &str, domain: &str, since: &str, check: &Value) -> Value {
        json!({"id": format!("todo:{id}@v:{}", "a".repeat(40)), "subject": format!("todo:{id}"),
            "kind": "merge", "todo": id, "title": format!("Merge o/r#{id}"), "domain": domain,
            "since": since, "url": format!("https://github.com/o/r/pull/{id}"), "class": "standard",
            "override_ok": true, "head": "a".repeat(40),
            "merge": {"url": format!("https://github.com/o/r/pull/{id}"), "head": "a".repeat(40)},
            "merge_check": check, "actions": ["merge", "done", "skip", "note"]})
    }

    fn green() -> Value {
        json!({"ok": true, "detail": {"additions": 3, "deletions": 1, "changed_files": 1, "files": []}})
    }

    #[test]
    fn every_domains_pr_cards_are_one_queue_with_verdict_risk_and_evidence_before_the_diff() {
        let a = merge("7", "api", "2026-12-02T00:00:00+00:00", &green());
        let mut b = merge("8", "web", "2026-12-01T00:00:00+00:00", &green());
        b["review"] = json!({"reviewer": "central", "verdict": "clean", "head": "a".repeat(40)});
        let gate = json!({"id": "pr:o/r#9@b", "subject": "pr:o/r#9", "kind": "gate",
            "domain": "ops", "since": "2026-12-03T00:00:00+00:00", "url": "https://github.com/o/r/pull/9",
            "head": "b".repeat(40), "reason": "touches deploy", "gate": {"class": "infra"},
            "requires": [{"path": "deploy/x"}], "actions": ["review", "approve"]});
        let todo = json!({"id": "t", "subject": "todo:t", "kind": "todo", "title": "Not a PR"});
        let h = queue(&[&a, &b, &gate, &todo], 0);
        assert_eq!(h.matches("<div class=\"uk-review\" ").count(), 3, "{h}");
        assert!(!h.contains("Not a PR"), "{h}");
        assert!(
            h.contains("<strong>3 to review</strong><span>2 ready to merge · 3 domains</span>"),
            "{h}"
        );
        let at = |n: &str| h.find(n).unwrap_or_else(|| panic!("{n}: {h}"));
        assert!(
            at("data-domain=\"ops\"") < at("data-domain=\"api\"")
                && at("data-domain=\"api\"") < at("data-domain=\"web\""),
            "newest first"
        );
        for (dom, verdict, risk) in [
            ("web", "Ready to merge", "low"),
            ("api", "Ready to merge", "low"),
            ("ops", "Needs your approval at bbbbbbb", "high"),
        ] {
            let start = at(&format!("data-domain=\"{dom}\""));
            let one = &h[start..];
            let v = one
                .find(&format!("uk-review__verdict\">{verdict}<"))
                .unwrap();
            let r = one.find(&format!("data-risk=\"{risk}\"")).unwrap();
            let e = one.find("<ul class=\"uk-evidence\">").unwrap();
            let panel = one.find("uk-prpanel").unwrap();
            assert!(r < v && v < e && e < panel, "{dom}: {one}");
            if dom != "ops" {
                assert!(
                    e < one.find("Diff at aaaaaaa").unwrap(),
                    "evidence before the diff"
                );
            }
        }
        assert!(h.contains("Reviewed clean by central at aaaaaaa"), "{h}");
        assert!(h.contains("No agent review recorded"), "{h}");
        assert!(h.contains("Matched deploy/x"), "{h}");
    }

    #[test]
    fn badges_and_panel_say_how_each_pr_stands() {
        let ready = merge("7", "api", "", &green());
        assert!(
            pr_badge(&ready).contains("<span class=\"uk-pr__num\">o/r#7</span>"),
            "the owner too, since the queue spans repos"
        );
        let red = merge(
            "8",
            "api",
            "",
            &json!({"ok": false, "checks_red": ["ci"], "failing": ["ci (failure)"]}),
        );
        let running = merge(
            "9",
            "api",
            "",
            &json!({"ok": false, "checks_running": ["build"], "waiting": ["build"]}),
        );
        let blocked = merge(
            "10",
            "api",
            "",
            &json!({"ok": false, "blocked": ["closed"]}),
        );
        let mut landing = merge("11", "api", "", &green());
        landing["merge"]["queued"] = json!({"head": "a".repeat(40), "at": "t", "by": "me"});
        let unread = merge("12", "api", "", &Value::Null);
        let mut approved = merge("13", "api", "", &green());
        approved["merge"]["awaiting"] = json!({"head": "a".repeat(40), "at": "t", "by": "me"});
        let mut unbound = merge("14", "api", "", &green());
        unbound["merge"]["head"] = Value::Null;
        unbound["merge"]["queued"] = json!({"at": "t", "by": "me"});
        for (c, st, word) in [
            (&ready, "ready", "ready"),
            (&red, "failing", "failing"),
            (&running, "pending", "waiting"),
            (&blocked, "closed", "blocked"),
            (&landing, "pending", "landing"),
            (&unread, "pending", "not read"),
            (&approved, "pending", "approved"),
            (&unbound, "ready", "ready"),
        ] {
            let h = item(c, 0);
            let badge = format!("class=\"uk-pr\" data-pr=\"{st}\"");
            assert!(h.contains(&badge), "{st}: {h}");
            assert!(
                h.contains(&format!("<span class=\"uk-pr__state\">{word}</span>")),
                "{h}"
            );
            assert!(
                h.contains(&format!(
                    "<section class=\"uk-prpanel uk-prpanel--wide\" data-pr=\"{st}\">"
                )),
                "{h}"
            );
        }
        let h = item(&red, 0);
        assert!(h.contains("<li class=\"uk-check\" data-state=\"failed\" data-blocking><span class=\"uk-glyph\" data-state=\"failed\" aria-hidden=\"true\"></span><span class=\"uk-check__name\">ci</span>"), "{h}");
        assert!(h.contains("uk-review__verdict\">Checks red: ci<"), "{h}");
        assert!(
            item(&blocked, 0).contains("<p class=\"uk-prpanel__blocked\">Can't merge: closed</p>")
        );
        assert!(item(&running, 0).contains("uk-review__verdict\">Checks running<"));

        let mut reset = merge("9", "api", "2026-12-02T00:00:00+00:00", &green());
        reset["merge"]["reset"] = json!({"by": "me", "head": "b".repeat(40)});
        let h = queue(&[&reset], 0);
        let said = "Your approval was reset by a new version. Tap again.";
        assert!(h.matches(said).count() >= 2, "verdict and card: {h}");
        reset["merge"]["awaiting"] = json!({"head": "a".repeat(40), "by": "me"});
        assert!(!queue(&[&reset], 0).contains(said), "tapped again");
    }

    #[test]
    fn a_review_at_another_head_or_with_findings_is_not_a_clean_one() {
        let mut c = merge("7", "api", "", &green());
        c["review"] = json!({"reviewer": "web", "verdict": "clean", "head": "c".repeat(40)});
        assert!(item(&c, 0).contains("Reviewed by web at ccccccc, not this head"));
        let mut headless = merge("9", "api", "", &green());
        headless["merge"]["head"] = Value::Null;
        headless["review"] = json!({"reviewer": "web", "verdict": "clean"});
        assert!(
            !item(&headless, 0).contains("Reviewed clean"),
            "an unbound review is never clean"
        );
        c["review"] = json!({"reviewer": "web", "verdict": "findings", "findings": "no tests", "head": "a".repeat(40)});
        assert!(item(&c, 0).contains("data-state=\"failed\"><span class=\"uk-glyph\" data-state=\"failed\" aria-hidden=\"true\"></span><span>Review by web found: no tests</span>"));
        c["review"] = json!({"reviewer": "web", "verdict": "findings", "findings": null, "head": "a".repeat(40)});
        assert!(item(&c, 0).contains("Review by web found: not clean (findings)<"));
        c["review"]["findings"] = json!(["no tests", "racy"]);
        assert!(item(&c, 0).contains("Review by web found: no tests; racy<"));
        c["override_ok"] = json!(false);
        c["class"] = json!("guarded");
        assert!(item(&c, 0).contains("data-risk=\"high\""));
    }

    #[test]
    fn the_queue_acts_only_through_the_cards_own_buttons_at_its_pinned_head() {
        let c = merge("7", "api", "", &green());
        let red = merge(
            "8",
            "api",
            "",
            &json!({"ok": false, "checks_red": ["ci"], "failing": ["ci (failure)"]}),
        );
        for c in [&c, &red] {
            let h = item(c, 0);
            let own = card_html(c, 0);
            assert!(h.contains(&own), "the card itself, unchanged: {h}");
            let outside = h.replace(&own, "");
            assert!(
                !outside.contains("<button"),
                "no button of the queue's own: {outside}"
            );
            for b in own.split("<button").skip(1) {
                if b.contains("merge-btn") {
                    assert!(
                        b.contains(&format!("data-head=\"{}\"", "a".repeat(40))),
                        "{b}"
                    );
                    assert!(
                        b.contains(&format!("data-card=\"{}\"", esc(s(c, "id")))),
                        "{b}"
                    );
                }
            }
        }
        let h = item(&red, 0);
        assert!(
            !h.contains("Merge r#8 at"),
            "never a plain merge on red: {h}"
        );
        assert!(
            h.contains("data-override-red="),
            "only Override red checks: {h}"
        );
    }
}
