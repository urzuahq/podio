//! The Merge card, the Merge-all bar and the bypass lines, rendered on the server from the card's
//! merge, its last GitHub check and its gates. Every value is escaped.

use std::fmt::Write as _;

use serde_json::Value;

use super::merge::{ready_step, when_green};
use super::render::{esc, s};
use super::status::rel;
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

fn line(class: &str, text: &str) -> String {
    format!("<div class=\"{class}\">{}</div>", esc(text))
}

/// `owner/repo#n` style: the repo name and number, as the button labels say it.
fn pr_name(url: &str) -> String {
    let parts: Vec<&str> = url.split('/').collect();
    match (parts.get(4), parts.get(6)) {
        (Some(r), Some(n)) => format!("{r}#{n}"),
        _ => url.to_string(),
    }
}

pub(super) fn bypass_text(b: &Value) -> String {
    let reasons = list(&b["reasons"]).join("; ");
    if b["level"] == "warn" {
        format!(
            "{} can bypass {}'s rules: guard is advisory here ({reasons})",
            s(b, "login"),
            s(b, "repo")
        )
    } else {
        format!(
            "Merges here run as {}, who can bypass {}'s rules (accepted)",
            s(b, "login"),
            s(b, "repo")
        )
    }
}

pub(super) fn bypass_line(b: &Value) -> String {
    let class = if b["level"] == "warn" {
        "merge-error"
    } else {
        "muted"
    };
    format!(
        "<div class=\"{class}\" title=\"{}\">{}</div>",
        esc(&list(&b["reasons"]).join("; ")),
        esc(&bypass_text(b))
    )
}

/// The bypass lines under the header, one per repo.
pub(super) fn bypass_head(doc: &Value) -> String {
    let lines: Vec<String> = doc["bypass"]
        .as_array()
        .into_iter()
        .flatten()
        .map(bypass_line)
        .collect();
    if lines.is_empty() {
        String::new()
    } else {
        format!("<div class=\"bypass-head\">{}</div>", lines.concat())
    }
}

fn via_label(v: &str) -> &str {
    match v {
        "queue" => "via merge queue",
        "auto-merge" => "via auto-merge",
        "watch" => "watched by podio",
        other => other,
    }
}

/// An action button the page script sends; `blocked` keeps it disabled after sign-in.
fn button(
    card: &Value,
    action: &str,
    label: &str,
    extra: &[(&str, &str)],
    blocked: bool,
) -> String {
    let class = if extra.iter().any(|(k, _)| *k == "override") {
        " merge-anyway"
    } else if action == "gate" {
        ""
    } else {
        " go"
    };
    let mut b = format!(
        "<button type=\"button\" class=\"act merge-btn{class}\" data-action=\"{}\" data-subject=\"{}\" data-card=\"{}\" data-todo=\"{}\" data-head=\"{}\"",
        esc(action),
        esc(s(card, "subject")),
        esc(s(card, "id")),
        esc(&py_str(card.get("todo"))),
        esc(s(&card["merge"], "head")),
    );
    for (k, v) in extra {
        let _ = write!(b, " data-{k}=\"{}\"", esc(v));
    }
    if blocked {
        b.push_str(" data-blocked=\"1\"");
    }
    let _ = write!(b, " disabled>{}</button>", esc(label));
    b
}

/// Size, class, files and the lazily loaded diff at the pinned head.
fn pr_detail(card: &Value) -> String {
    let c = &card["merge_check"];
    let d = &c["detail"];
    let head = s(&card["merge"], "head");
    let mut facts = Vec::new();
    let class = s(card, "class");
    if !class.is_empty() {
        facts.push(format!("Class: {class}"));
    }
    if d.is_object() {
        let n = d["changed_files"].as_i64().unwrap_or(0);
        facts.push(format!(
            "+{} −{} · {n} file{}",
            d["additions"].as_i64().unwrap_or(0),
            d["deletions"].as_i64().unwrap_or(0),
            if n == 1 { "" } else { "s" }
        ));
    }
    let mut h = String::from("<div class=\"pr-detail\">");
    if !facts.is_empty() {
        h.push_str(&line("muted", &facts.join(" · ")));
    }
    let files = d["files"].as_array().filter(|f| !f.is_empty());
    if let Some(files) = files {
        h.push_str("<details class=\"files\"><summary>Files</summary><ul>");
        for f in files {
            let _ = write!(
                h,
                "<li><code>{}</code> +{} −{}</li>",
                esc(s(f, "path")),
                f["additions"].as_i64().unwrap_or(0),
                f["deletions"].as_i64().unwrap_or(0)
            );
        }
        h.push_str("</ul>");
        let more =
            d["changed_files"].as_i64().unwrap_or(0) - i64::try_from(files.len()).unwrap_or(0);
        if more > 0 {
            h.push_str(&line("muted", &format!("and {more} more on GitHub")));
        }
        h.push_str("</details>");
    }
    let _ = write!(
        h,
        "<details class=\"diff\" data-todo=\"{}\" data-head=\"{}\"><summary>Diff at {}</summary><div class=\"diffbox\"></div></details></div>",
        esc(&py_str(card.get("todo"))),
        esc(head),
        esc(short(head))
    );
    h
}

/// Each gate at the head, with Request for a card-mode gate waiting for its click and Skip for a
/// skippable one not yet passed.
fn gate_list(card: &Value) -> String {
    let Some(gates) = card["gates"].as_object().filter(|g| !g.is_empty()) else {
        return String::new();
    };
    let head = s(&card["merge"], "head");
    let mut h = format!(
        "<div class=\"record\"><div class=\"record-label\">Gates at {}</div><ul class=\"gates\">",
        esc(short(head))
    );
    for (n, g) in gates {
        let state = s(g, "state");
        let why = s(g, "why");
        let mut text = format!("{n}: {state}");
        if !why.is_empty() {
            let _ = write!(text, " ({why})");
        }
        if g["wait"] != true {
            text.push_str(" · advisory");
        }
        let _ = write!(h, "<li>{}", esc(&text));
        if g["mode"] == "card" && state == "waiting for click" {
            let _ = write!(
                h,
                "<div class=\"actions\">{}</div>",
                button(
                    card,
                    "gate",
                    &format!("Request {n}"),
                    &[
                        ("gate", n),
                        ("op", "request"),
                        ("arm", &format!("Tap again: post {n}'s trigger as you")),
                    ],
                    false
                )
            );
        }
        if g["skippable"] == true && !["clean", "addressed", "skipped"].contains(&state) {
            let _ = write!(
                h,
                "<div class=\"actions\">{}</div>",
                button(
                    card,
                    "gate",
                    &format!("Skip {n}"),
                    &[
                        ("gate", n),
                        ("op", "skip"),
                        (
                            "arm",
                            &format!("Tap again to skip {n} for this head (logged)")
                        ),
                    ],
                    false
                )
            );
        }
        h.push_str("</li>");
    }
    h.push_str("</ul></div>");
    h
}

fn blocking(card: &Value) -> Vec<String> {
    card["gates"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, g)| g["blocks"] == true)
        .map(|(n, _)| n.clone())
        .collect()
}

fn status_text(c: &Value, ready: bool) -> String {
    if !c.is_object() {
        return "Checks not read yet.".into();
    }
    if ready {
        return "Required checks, review and mergeable: all green.".into();
    }
    let mut parts = Vec::new();
    let blocked = list(&c["blocked"]);
    if !blocked.is_empty() {
        parts.push(format!("Can't merge: {}", blocked.join(", ")));
    }
    let waiting = list(&c["waiting"]);
    if !waiting.is_empty() {
        parts.push(format!("Waiting: {}", waiting.join(", ")));
    }
    let failing = list(&c["failing"]);
    if !failing.is_empty() {
        parts.push(format!("Failing: {}", failing.join(", ")));
    }
    parts.join(" · ")
}

/// What a merge-when-green card still waits on: GitHub's last read once there is one, else what
/// `ready` saw running.
fn running(m: &Value, c: &Value) -> String {
    if !c.get("ok").is_some_and(Value::is_boolean) {
        return format!(
            "Checks running: {}. Merges when green.",
            list(&m["pending"]).join(", ")
        );
    }
    let mut t = format!("Checks running: {}.", list(&c["waiting"]).join(", "));
    let failing = list(&c["failing"]);
    if !failing.is_empty() {
        let _ = write!(t, " Failing: {}.", failing.join(", "));
    }
    t.push_str(" Merges when green.");
    t
}

/// The Merge card's body and buttons: what GitHub says, the gates, and the one action that fits
/// (merge, merge anyway, approve and merge when green, or approve only).
pub(super) fn card(card: &Value) -> String {
    let m = &card["merge"];
    let c = &card["merge_check"];
    let url = s(m, "url");
    let head = s(m, "head");
    let name = pr_name(url);
    let what = format!("{name} at {}", short(head));
    let checked = c.is_object();
    let blocked = !list(&c["blocked"]).is_empty();
    let gated = blocking(card);
    let ok = c["ok"] == true;
    let ready = checked && ok && gated.is_empty();
    let at_head = |k: &str| m[k].is_object() && m[k]["head"] == m["head"];
    let mut h = String::new();
    let err = if at_head("queue_ejected") {
        format!(
            "Left the merge queue at {}: {}",
            s(&m["queue_ejected"], "at"),
            s(&m["queue_ejected"], "why")
        )
    } else if at_head("auto_off") {
        format!(
            "Auto-merge off at {}: {}",
            s(&m["auto_off"], "at"),
            s(&m["auto_off"], "why")
        )
    } else {
        String::new()
    };
    let via = if at_head("queued") {
        "queue".to_string()
    } else if at_head("auto") {
        "auto-merge".into()
    } else if at_head("awaiting") {
        "watch".into()
    } else {
        s(&c["via"], "via").to_string()
    };
    let via_line = if via.is_empty() {
        String::new()
    } else {
        line("muted", via_label(&via))
    };
    if at_head("queued") {
        let q = &m["queued"];
        h.push_str(&line(
            "merge-status ok",
            &format!(
                "In the merge queue since {} (by {}); the card settles when GitHub merges it.",
                s(q, "at"),
                s(q, "by")
            ),
        ));
        h.push_str(&via_line);
        return h;
    }
    if at_head("auto") {
        let q = &m["auto"];
        h.push_str(&line(
            "merge-status ok",
            &format!(
                "Auto-merge on: GitHub merges when requirements pass (since {}, by {}); the card settles when it merges.",
                s(q, "at"),
                s(q, "by")
            ),
        ));
        h.push_str(&via_line);
        return h;
    }
    h.push_str(&pr_detail(card));
    if let Some(b) = c.get("bypass").filter(|b| b.is_object()) {
        h.push_str(&bypass_line(b));
    }
    h.push_str(&gate_list(card));
    let status = line(
        &format!("merge-status{}", if ok { " ok" } else { "" }),
        &status_text(c, ready),
    );
    let waits = |verb: &str| {
        if gated.is_empty() {
            String::new()
        } else {
            line(
                "merge-status",
                &format!("{verb} waits on: {}", gated.join(", ")),
            )
        }
    };
    let err_line = line("merge-error", &err);
    if is_set(m.get("approve_only")) {
        let label = format!("Approve {name}");
        let b = button(
            card,
            "approve-todo",
            &label,
            &[(
                "arm",
                &format!("Tap again to approve {what} as you (no merge)"),
            )],
            !(checked && !blocked && gated.is_empty()),
        );
        h.push_str(&if blocked {
            status
        } else {
            line("merge-status", "Approve only: this card never merges.")
        });
        h.push_str(&waits("Approval"));
        let _ = write!(h, "<div class=\"actions\">{b}</div>{err_line}");
        return h;
    }
    let needs_approval = is_set(m.get("needs_approval")) || c["needs_approval"] == true;
    let green = when_green(m, Some(c));
    if needs_approval || green {
        let aw = if at_head("awaiting") {
            Some(&m["awaiting"])
        } else {
            None
        };
        let failed = aw.is_some_and(|a| is_set(a.get("failed")));
        let label = format!(
            "{}{name}",
            if needs_approval {
                "Approve and merge "
            } else {
                "Merge when green "
            }
        );
        let note = match aw {
            Some(a) if failed => line(
                "merge-error",
                &format!("Approved by {}, not merged: {}", s(a, "by"), s(a, "failed")),
            ),
            Some(a) => {
                let mut t = format!(
                    "Approved by {} {}; merges when its checks are green.",
                    esc(s(a, "by")),
                    rel(s(a, "approved_at"), false)
                );
                let fb = s(a, "fallback");
                if !fb.is_empty() {
                    let _ = write!(t, " ({})", esc(fb));
                }
                let last = s(a, "last_error");
                if !last.is_empty() {
                    let _ = write!(
                        t,
                        " Last try: {}",
                        esc(last.lines().next().unwrap_or_default())
                    );
                }
                format!("<div class=\"merge-status ok\">{t}</div>")
            }
            None => {
                let mut parts = Vec::new();
                if needs_approval {
                    let red = {
                        let u = list(&c["until_approval"]);
                        if u.is_empty() {
                            list(&m["red"])
                        } else {
                            u
                        }
                    };
                    let mut t = "Needs your approval.".to_string();
                    if !red.is_empty() {
                        let _ = write!(t, " Red until approved: {}.", red.join(", "));
                    }
                    parts.push(t);
                }
                if green {
                    parts.push(running(m, c));
                }
                line("merge-status", &parts.join(" "))
            }
        };
        h.push_str(&note);
        h.push_str(&via_line);
        if blocked {
            h.push_str(&status);
        }
        h.push_str(&waits("Approval"));
        if aw.is_none() || failed {
            let arm = format!(
                "Tap again: {}{what} when green",
                if needs_approval {
                    "approve as you, then merge "
                } else {
                    "merge "
                }
            );
            let b = button(
                card,
                "approve-merge",
                &label,
                &[("arm", &arm)],
                !(checked && !blocked && gated.is_empty()),
            );
            let _ = write!(h, "<div class=\"actions\">{b}</div>");
        }
        h.push_str(&err_line);
        return h;
    }
    let label = format!("Merge {what}");
    let main = button(
        card,
        "merge",
        &label,
        &[("arm", &format!("Tap again to merge {what}"))],
        !ready,
    );
    let mut unmet: Vec<(String, String)> = list(&c["waiting"])
        .into_iter()
        .map(|x| ("Waiting".into(), x))
        .collect();
    unmet.extend(
        list(&c["failing"])
            .into_iter()
            .map(|x| ("Failing".into(), x)),
    );
    let anyway = if checked
        && card["override_ok"] != false
        && !ready
        && !blocked
        && gated.is_empty()
        && !unmet.is_empty()
    {
        let names: Vec<&str> = unmet.iter().map(|u| u.1.as_str()).collect();
        let confirm: Vec<String> = unmet
            .iter()
            .map(|(k, x)| format!("{} {x}", k.to_lowercase()))
            .collect();
        button(
            card,
            "merge",
            "Merge anyway (override)",
            &[
                ("override", "1"),
                ("arm", &format!("Tap again: merge with {} unmet", names.join(", "))),
                (
                    "confirm",
                    &format!(
                        "Merge {what} although {}?\n\nGitHub allows this only if your account may bypass the branch rules. The override is logged.",
                        confirm.join(", ")
                    ),
                ),
            ],
            false,
        )
    } else {
        String::new()
    };
    h.push_str(&status);
    h.push_str(&via_line);
    h.push_str(&waits("Merge"));
    let _ = write!(h, "<div class=\"actions\">{main}{anyway}</div>{err_line}");
    h
}

/// The Merge-all bar: shown once two or more Merge cards are ready, with what it will do to each.
pub(super) fn merge_all(doc: &Value) -> String {
    let bar = &doc["merge_all"];
    let Some(items) = bar["items"].as_array().filter(|i| i.len() >= 2) else {
        return String::new();
    };
    let cards: Vec<&Value> = doc["cards"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| ready_step(c).is_some())
        .collect();
    let mut h = String::from("<div class=\"batch\"><ul class=\"batch-list\" hidden>");
    for c in &cards {
        let url = s(&c["merge"], "url");
        let d = &c["merge_check"]["detail"];
        let title = s(c, "title");
        let title = title
            .split_once(": ")
            .filter(|(a, _)| a.starts_with("Merge "))
            .map_or(title, |(_, b)| b);
        let mut parts = vec![format!("{} {title}", pr_name(url))];
        let class = s(c, "class");
        if !class.is_empty() {
            parts.push(class.to_string());
        }
        if d.is_object() {
            parts.push(format!(
                "+{} −{}, {} files",
                d["additions"].as_i64().unwrap_or(0),
                d["deletions"].as_i64().unwrap_or(0),
                d["changed_files"].as_i64().unwrap_or(0)
            ));
        }
        parts.push(
            if ready_step(c) == Some("approve") {
                "approve, then merges when green"
            } else {
                "checks green"
            }
            .into(),
        );
        if let Some(g) = c["gates"].as_object().filter(|g| !g.is_empty()) {
            let gs: Vec<String> = g
                .iter()
                .map(|(n, x)| format!("{n} {}", s(x, "state")))
                .collect();
            parts.push(format!("gates: {}", gs.join(", ")));
        }
        let _ = write!(h, "<li>{}</li>", esc(&parts.join(" · ")));
    }
    let n = items.len();
    let _ = write!(
        h,
        "</ul><div class=\"actions\"><button type=\"button\" class=\"act merge-btn go\" data-action=\"merge-batch\" data-card=\"{}\" data-items=\"{}\" data-arm=\"Tap again to do these {n}\" disabled>Merge all ready ({n})</button><button type=\"button\" class=\"batch-cancel\" hidden>Cancel</button></div><p class=\"result\" role=\"status\"></p></div>",
        esc(s(bar, "card")),
        esc(&Value::Array(items.clone()).to_string())
    );
    h
}

#[cfg(test)]
mod tests {
    use crate::records::{clock, tz::Zone};
    use crate::web::status::with_clock;
    use serde_json::json;

    #[test]
    fn the_awaiting_note_shows_a_relative_approval_time_with_the_instant_in_its_title() {
        let card = json!({
            "merge": {
                "url": "https://github.com/o/r/pull/7", "head": "abc1234", "when_green": true,
                "awaiting": {"head": "abc1234", "by": "ann", "approved_at": "2026-12-11T09:32:44+00:00"}
            },
            "merge_check": {"ok": false, "waiting": ["ci (pending)"], "failing": [], "blocked": []}
        });
        let now = clock::parse("2026-12-11T12:32:44+00:00").unwrap();
        let html = with_clock(Zone::named(Some("Asia/Tokyo")), now, || super::card(&card));
        assert!(html.contains("Approved by ann <time"), "{html}");
        assert!(html.contains(">3 h ago</time>; merges when"), "{html}");
        assert!(html.contains("title=\"Fri 11 Dec, 18:32\""), "{html}");
        assert!(!html.contains("2026-12-11T09:32:44+00:00</"), "{html}");
    }

    #[test]
    fn the_awaiting_note_escapes_hostile_names_errors_and_times() {
        let evil = "<script>\"'";
        let card = json!({
            "merge": {
                "url": "https://github.com/o/r/pull/7", "head": "abc1234", "when_green": true,
                "awaiting": {"head": "abc1234", "by": evil, "last_error": evil,
                             "approved_at": "2026-12-11T09:32:44+00:00"}
            },
            "merge_check": {"ok": false, "waiting": ["ci (pending)"], "failing": [], "blocked": []}
        });
        let now = clock::parse("2026-12-11T12:32:44+00:00").unwrap();
        let html = with_clock(Zone::named(Some("Asia/Tokyo")), now, || super::card(&card));
        assert!(!html.contains("<script>"), "{html}");
        assert!(
            html.contains("Approved by &lt;script&gt;&quot;&#39;"),
            "{html}"
        );
        assert!(
            html.contains("Last try: &lt;script&gt;&quot;&#39;"),
            "{html}"
        );

        let mut bad = card.clone();
        bad["merge"]["awaiting"]["approved_at"] = json!(evil);
        let html = with_clock(Zone::named(Some("Asia/Tokyo")), now, || super::card(&bad));
        assert!(!html.contains("<script>"), "{html}");
        assert!(!html.contains("title=\"<"), "{html}");
    }
}
