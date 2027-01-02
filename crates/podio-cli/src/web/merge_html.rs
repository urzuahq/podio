//! The Merge card, the Merge-all bar and the bypass lines, rendered on the server from the card's
//! merge, its last GitHub check and its gates. Every value is escaped.

use std::fmt::Write as _;

use serde_json::Value;

use super::merge::{ready_step, when_green};
use super::merge_gh::{APPROVAL, CHANGES};
use super::render::{esc, s};
use super::status::CHEVRON;
use crate::records::common::{is_set, py_str, text};

fn short(h: &str) -> &str {
    h.get(..7).unwrap_or(h)
}

/// What a card says when a new version undid the person's approval, until they act on it again.
pub(super) fn reset(card: &Value) -> Option<String> {
    let m = &card["merge"];
    let acted = ["awaiting", "queued", "auto", "rate_limited"]
        .iter()
        .any(|k| m[*k].is_object() && m[*k]["head"] == m["head"]);
    (m["reset"].is_object() && m["reset"]["head"] != m["head"] && !acted)
        .then(|| "Your approval was reset by a new version. Tap again.".to_string())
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

/// "overridden by <login> past <what>" for a PR merged past something unmet.
pub(super) fn overridden(item: &Value) -> Option<String> {
    let o = item.get("overridden").filter(|o| o.is_object())?;
    Some(format!(
        "overridden by {} past {}",
        s(o, "by"),
        list(o.get("past").unwrap_or(&o["red"])).join(", ")
    ))
}

/// An action button the page script sends; `blocked` keeps it disabled after sign-in.
fn button(
    card: &Value,
    action: &str,
    label: &str,
    extra: &[(&str, &str)],
    blocked: bool,
) -> String {
    let class = if extra.iter().any(|(k, _)| *k == "override-red") {
        " uk-btn--danger override-red"
    } else if extra.iter().any(|(k, _)| *k == "override") {
        " uk-btn--danger"
    } else if action == "gate" {
        ""
    } else {
        " uk-btn--go"
    };
    let mut b = format!(
        "<button type=\"button\" class=\"uk-btn act merge-btn{class}\" data-action=\"{}\" data-subject=\"{}\" data-card=\"{}\" data-todo=\"{}\" data-head=\"{}\"",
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
    if super::inbox::risky(action, false) {
        b.push_str(" data-risky=\"1\"");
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
    if !class.is_empty() && !is_set(c.get("verdict_note")) {
        facts.push(format!("Class: {class}"));
    }
    let aw = &card["merge"]["awaiting"];
    let stacked = text(c, "stacked")
        .or_else(|| (aw["head"] == head).then(|| text(aw, "stacked")).flatten())
        .unwrap_or_default();
    if !stacked.is_empty() {
        facts.push(format!("stacked on {stacked}"));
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
        let _ = write!(
            h,
            "<details class=\"uk-disclosure files\"><summary>{CHEVRON}Files</summary><ul>"
        );
        for f in files {
            let _ = write!(
                h,
                "<li><code class=\"uk-code-inline\">{}</code> +{} −{}</li>",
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
        "<details class=\"uk-disclosure diff\" data-todo=\"{}\" data-head=\"{}\"><summary>{CHEVRON}Diff at {}</summary><div class=\"diffbox\"></div></details></div>",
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
                        ("confirm", &format!("Tap again: post {n}'s trigger as you")),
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
                            "confirm",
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

fn held_stacked(a: &Value) -> String {
    format!(
        "Held by {} at {}: stacked on {}; merges after its base PR merges and GitHub retargets it.",
        s(a, "by"),
        s(a, "approved_at"),
        s(a, "stacked")
    )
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

/// What fails, with a request for changes said by who asked for it.
fn failing_words(c: &Value) -> Vec<String> {
    let by = list(&c["changes_by"]);
    list(&c["failing"])
        .into_iter()
        .map(|f| {
            if f == CHANGES && !by.is_empty() {
                format!("changes requested by {}", by.join(", "))
            } else {
                f
            }
        })
        .collect()
}

/// Whether `html` already says each of `blocked`, as a kept approval's last error does for a rate
/// limit GitHub's check met too: a card says it once.
fn says_all(html: &str, blocked: &Value) -> bool {
    let all = list(blocked);
    !all.is_empty() && all.iter().all(|b| html.contains(&esc(b)))
}

/// Whether a kept approval was given under another title than the card's now.
pub(super) fn retitled(card: &Value) -> bool {
    let m = &card["merge"];
    ["awaiting", "queued", "auto", "rate_limited"]
        .iter()
        .any(|k| {
            let kept = &m[*k];
            kept["head"] == m["head"]
                && !is_set(kept.get("failed"))
                && kept["title"].is_string()
                && kept["title"] != card["title"]
        })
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
    let failing = failing_words(c);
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
    let failing = failing_words(c);
    if !failing.is_empty() {
        let _ = write!(t, " Failing: {}.", failing.join(", "));
    }
    t.push_str(" Merges when green.");
    t
}

/// Whether GitHub shows changes requested on a card's PR, which its approving buttons must say.
pub(super) fn over_changes(card: &Value) -> bool {
    is_set(card.get("changes_requested")) || is_set(card["merge_check"].get("changes_requested"))
}

/// What an override's button says it does: the approval it posts first and whether that goes over
/// changes requested, then all it merges past.
fn override_words(c: &Value) -> (bool, String) {
    let unmet = list(&c["unmet"]);
    let approves = unmet.iter().any(|u| u == APPROVAL);
    let over = approves && is_set(c.get("changes_requested"));
    let mut names = list(&c["past"]);
    if over {
        names.retain(|n| n != "changes requested");
    }
    let names = format!("merge past {}", names.join(", "));
    if approves {
        let over = if over { " over changes requested" } else { "" };
        (true, format!("approve{over}, and {names}"))
    } else {
        (false, names)
    }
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
    let mut gated = blocking(card);
    if !is_set(m.get("approve_only")) {
        gated.extend(list(&card["waits_on"]));
    }
    let ok = c["ok"] == true;
    let ready = checked && ok && gated.is_empty();
    let at_head = |k: &str| m[k].is_object() && m[k]["head"] == m["head"];
    let mut h = String::new();
    if retitled(card) {
        let was = ["awaiting", "queued", "auto", "rate_limited"]
            .iter()
            .find(|k| at_head(k))
            .map_or("", |k| s(&m[*k], "title"));
        h.push_str(&line(
            "merge-status",
            &format!(
                "{}, title changed since. It was: {was}",
                if at_head("rate_limited") {
                    "Queued"
                } else {
                    "Approved"
                }
            ),
        ));
    }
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
    } else if at_head("rate_limited") && is_set(m["rate_limited"].get("failed")) {
        format!(
            "Queued {} not done: {}",
            s(&m["rate_limited"], "action"),
            s(&m["rate_limited"], "failed")
        )
    } else {
        String::new()
    };
    if at_head("rate_limited") && !is_set(m["rate_limited"].get("failed")) {
        let l = &m["rate_limited"];
        let at = s(l, "retry_at");
        h.push_str(&line(
            "merge-status",
            &format!(
                "Queued: GitHub limit, retrying at {} ({} by {}, try {}).",
                at.get(11..16).unwrap_or(at),
                s(l, "action"),
                s(l, "by"),
                l["attempts"].as_u64().unwrap_or(1)
            ),
        ));
        return h;
    }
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
        if !gated.is_empty() {
            h.push_str(&line("merge-error", &format!("Held: {}", gated.join("; "))));
        }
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
        if !gated.is_empty() {
            h.push_str(&line("merge-error", &format!("Held: {}", gated.join("; "))));
        }
        return h;
    }
    h.push_str(&pr_detail(card));
    if let Some(note) = text(c, "verdict_note").or_else(|| text(card, "verdict_note")) {
        h.push_str(&line("merge-error", note));
    }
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
    let over = over_changes(card);
    let held = list(&c["changes_held"]);
    let asked = if over {
        let mut t = format!(
            "Changes requested on GitHub by {}.",
            list(&c["changes_by"]).join(", ")
        );
        let owed = list(&c["unmet"]).iter().any(|u| u == APPROVAL);
        let by = list(&c["changes_by"]);
        let must = if held.is_empty() && card["override_ok"] == false && !owed {
            &by
        } else {
            &held
        };
        if !must.is_empty() {
            let _ = write!(
                t,
                " Before it merges, {} must approve or the review be dismissed.",
                must.join(", ")
            );
        }
        line("merge-error", &t)
    } else {
        String::new()
    };
    // Only an approval over changes requested names them; the server posts none that doesn't.
    let named = c["changes_requested"].to_string();
    if is_set(m.get("approve_only")) {
        let verb = if over {
            "approve over changes requested:"
        } else {
            "approve"
        };
        let confirm = format!("Tap again to {verb} {what} as you (no merge)");
        let mut extra = vec![("confirm", confirm.as_str())];
        let label = if over {
            extra.push(("override-unmet", &named));
            format!("Approve over changes requested: {name}")
        } else {
            format!("Approve {name}")
        };
        let b = button(
            card,
            "approve-todo",
            &label,
            &extra,
            !(checked && !blocked && gated.is_empty()),
        );
        h.push_str(&if blocked && says_all(&err_line, &c["blocked"]) {
            String::new()
        } else if blocked {
            status
        } else {
            line("merge-status", "Approve only: this card never merges.")
        });
        h.push_str(&asked);
        h.push_str(&waits("Approval"));
        let allow = always_allow(card);
        let _ = write!(h, "<div class=\"actions\">{b}{allow}</div>{err_line}");
        return h;
    }
    let red = list(&c["checks_red"]);
    let red_line = (!red.is_empty()).then(|| {
        line(
            "merge-error checks-red",
            &format!("checks red: {}", red.join(", ")),
        )
    });
    let past_red = if checked
        && card["override_ok"] != false
        && !red.is_empty()
        && !blocked
        && gated.is_empty()
        && list(&c["checks_running"]).is_empty()
    {
        let (approves, words) = override_words(c);
        let tap = format!("Tap again to {words}");
        let label = if approves {
            words.replacen("approve", "Approve", 1)
        } else {
            format!("Override red checks: {words}")
        };
        let unmet = serde_json::to_string(&list(&c["unmet"])).unwrap_or_default();
        let b = button(
            card,
            "merge",
            &label,
            &[
                ("override-unmet", &unmet),
                (
                    "override-red",
                    &serde_json::to_string(&red).unwrap_or_default(),
                ),
                ("confirm", &tap),
            ],
            false,
        );
        format!("<div class=\"actions\">{b}</div>")
    } else {
        String::new()
    };
    let needs_approval = is_set(m.get("needs_approval")) || c["needs_approval"] == true;
    let pending_checks = list(&c["checks_running"]);
    let running_only = checked
        && !blocked
        && gated.is_empty()
        && red.is_empty()
        && !pending_checks.is_empty()
        && pending_checks.iter().all(|r| !r.ends_with(" (unread)"));
    let green = when_green(m, Some(c)) || running_only;
    if needs_approval || green {
        let aw = if at_head("awaiting") {
            Some(&m["awaiting"])
        } else {
            None
        };
        let failed = aw.is_some_and(|a| is_set(a.get("failed")));
        let label = format!(
            "{}{name}",
            if needs_approval && over && !held.is_empty() {
                "Approve over changes requested: "
            } else if needs_approval && over {
                "Approve over changes requested, and merge "
            } else if over {
                "Merge over changes requested when green "
            } else if needs_approval {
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
            Some(a) if is_set(a.get("stacked")) => line("merge-status ok", &held_stacked(a)),
            Some(a) => {
                let mut t = format!(
                    "Approved by {} at {}; merges when its checks are green.",
                    s(a, "by"),
                    s(a, "approved_at")
                );
                let fb = s(a, "fallback");
                if !fb.is_empty() {
                    let _ = write!(t, " ({fb})");
                }
                let last = s(a, "last_error");
                if !last.is_empty() {
                    let _ = write!(t, " Last try: {}", last.lines().next().unwrap_or_default());
                }
                line("merge-status ok", &t)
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
        h.push_str(&asked);
        h.push_str(&via_line);
        if blocked && !says_all(&format!("{note}{err_line}"), &c["blocked"]) {
            h.push_str(&status);
        }
        h.push_str(&waits("Approval"));
        if let Some(r) = red_line.filter(|_| aw.is_none() || failed) {
            h.push_str(&r);
            h.push_str(&past_red);
        } else if aw.is_none() || failed {
            let arm = format!(
                "Tap again: {}{what} when green",
                if needs_approval && over {
                    "approve as you over changes requested, then merge "
                } else if over {
                    "merge over changes requested "
                } else if needs_approval {
                    "approve as you, then merge "
                } else {
                    "merge "
                }
            );
            // GitHub's own rules hold this merge, so the button promises the approval alone.
            let arm = if over && !held.is_empty() {
                format!("Tap again: approve {what} as you over changes requested")
            } else {
                arm
            };
            let mut extra = vec![("confirm", arm.as_str())];
            if over {
                extra.push(("override-unmet", &named));
            }
            let b = button(
                card,
                "approve-merge",
                &label,
                &extra,
                !(checked && !blocked && gated.is_empty() && (needs_approval || held.is_empty())),
            );
            let _ = write!(h, "<div class=\"actions\">{b}</div>");
        }
        h.push_str(&err_line);
        return h;
    }
    let label = format!("Merge {what}");
    let running = !list(&c["checks_running"]).is_empty();
    let main = button(
        card,
        "merge",
        &label,
        &[("confirm", &format!("Tap again to merge {what}"))],
        !ready,
    );
    let mut unmet: Vec<(String, String)> = list(&c["waiting"])
        .into_iter()
        .map(|x| ("Waiting".into(), x))
        .collect();
    unmet.extend(failing_words(c).into_iter().map(|x| ("Failing".into(), x)));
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
                (
                    "override-unmet",
                    &serde_json::to_string(&list(&c["unmet"])).unwrap_or_default(),
                ),
                ("confirm", &format!("Tap again: merge with {} unmet", names.join(", "))),
                (
                    "prompt",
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
    let note = if !at_head("awaiting") {
        String::new()
    } else if is_set(m["awaiting"].get("failed")) {
        line(
            "merge-error",
            &format!("Not merged: {}", s(&m["awaiting"], "failed")),
        )
    } else if is_set(m["awaiting"].get("stacked")) {
        line("merge-status ok", &held_stacked(&m["awaiting"]))
    } else {
        String::new()
    };
    if !(blocked && says_all(&format!("{note}{err_line}"), &c["blocked"])) {
        h.push_str(&status);
    }
    h.push_str(&note);
    if let Some(r) = reset(card) {
        h.push_str(&line("merge-error", &r));
    }
    let optional = list(&m["red_optional"]);
    if !optional.is_empty() {
        h.push_str(&line(
            "muted",
            &format!("Red, but not required: {}", optional.join(", ")),
        ));
    }
    h.push_str(&asked);
    h.push_str(&via_line);
    h.push_str(&waits("Merge"));
    if let Some(r) = red_line {
        h.push_str(&r);
        h.push_str(&past_red);
    } else if running {
        h.push_str(&line("merge-status checks-running", "checks running"));
    } else {
        let _ = write!(h, "<div class=\"actions\">{main}{anyway}</div>");
    }
    h.push_str(&err_line);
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
    for c in doc["cards"].as_array().into_iter().flatten() {
        let waits = list(&c["waits_on"]);
        if c["kind"] == "merge" && !waits.is_empty() {
            let skip = format!(
                "{} skipped: {}",
                pr_name(s(&c["merge"], "url")),
                waits.join("; ")
            );
            let _ = write!(h, "<li class=\"muted\">{}</li>", esc(&skip));
        }
    }
    let n = items.len();
    let _ = write!(
        h,
        "</ul><div class=\"actions\"><button type=\"button\" class=\"uk-btn uk-btn--go act merge-btn\" data-action=\"merge-batch\" data-card=\"{}\" data-items=\"{}\" data-arm=\"Tap again to do these {n}\" disabled>Merge all ready ({n})</button><button type=\"button\" class=\"uk-btn batch-cancel\" hidden>Cancel</button></div><p class=\"result\" role=\"status\"></p></div>",
        esc(s(bar, "card")),
        esc(&Value::Array(items.clone()).to_string())
    );
    h
}

/// "Always allow" for an Approve card whose class may have a rule: the first tap shows the exact
/// rule it saves, the second saves it with a fresh passkey step-up.
fn always_allow(card: &Value) -> String {
    let a = &card["allow"];
    let (Some(key), Some(rule)) = (text(a, "key"), text(a, "rule")) else {
        return String::new();
    };
    format!(
        "<button type=\"button\" class=\"uk-btn uk-btn--quiet act merge-btn allow-btn\" data-action=\"allow\" data-subject=\"{}\" data-key=\"{}\" data-rule=\"{}\" data-arm=\"Tap again to save this rule\" disabled>Always allow</button><p class=\"merge-status allow-rule\" hidden>Saves the rule: <code>{}</code></p>",
        esc(s(card, "subject")),
        esc(key),
        esc(rule),
        esc(rule)
    )
}

/// Each Approve-all bar: the Approve cards that share one policy, the policy itself, and the
/// kit's hold-to-confirm button, which posts the exact list the bar shows.
pub(super) fn approve_all(doc: &Value) -> String {
    let mut h = String::new();
    for bar in doc["approve_all"].as_array().into_iter().flatten() {
        let Some(items) = bar["items"].as_array().filter(|i| i.len() >= 2) else {
            continue;
        };
        let policy = s(bar, "policy");
        let n = items.len();
        let _ = write!(
            h,
            "<uk-batch-approval class=\"uk-batch approve-batch\" pattern=\"{p}\" fixed><p class=\"uk-batch__summary\">Approve these <span data-count>{n}</span> under one policy</p><p class=\"uk-batch__pattern\">Policy: <code>{p}</code></p><ul class=\"uk-batch__items\">",
            p = esc(policy)
        );
        for it in items {
            let todo = py_str(it.get(0));
            let head = it[1].as_str().unwrap_or_default();
            let c = doc["cards"]
                .as_array()
                .and_then(|cs| cs.iter().find(|c| py_str(c.get("todo")) == todo));
            let (name, title, cost) = c.map_or_else(
                || (String::new(), String::new(), String::new()),
                |c| {
                    (
                        pr_name(s(&c["merge"], "url")),
                        s(c, "title").to_string(),
                        super::approvals::cost_line(c),
                    )
                },
            );
            let _ = write!(
                h,
                "<li class=\"uk-batch__item\" data-id=\"{}\"><span>{} {} at {}</span>{cost}</li>",
                esc(&todo),
                esc(&name),
                esc(&title),
                esc(short(head))
            );
        }
        let _ = write!(
            h,
            "</ul><div class=\"uk-batch__actions\"><uk-hold-button duration=\"1500\"><button type=\"button\" class=\"uk-btn uk-btn--go act merge-btn\" data-action=\"approve-batch\" data-card=\"{}\" data-policy=\"{}\" data-items=\"{}\" data-arm=\"Tap again to approve these {n}\" disabled>Hold to approve all {n}</button></uk-hold-button></div><p class=\"result\" role=\"status\"></p></uk-batch-approval>",
            esc(s(bar, "card")),
            esc(policy),
            esc(&Value::Array(items.clone()).to_string())
        );
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card() -> Value {
        json!({"id": "c1", "subject": "s1", "merge": {"head": "abcdef1234"}})
    }

    #[test]
    fn a_card_says_a_rate_limit_once_and_who_asked_for_changes() {
        let limit = "GitHub rate limit (graphql): not asked until 10:00";
        let head = "a".repeat(40);
        for (awaiting, needs) in [
            (json!({"head": head, "last_error": limit}), true),
            (json!({"head": head, "last_error": limit}), false),
            (
                json!({"head": head, "failed": format!("merge refused: {limit}")}),
                true,
            ),
            (
                json!({"head": head, "failed": format!("merge refused: {limit}")}),
                false,
            ),
        ] {
            let c = json!({"kind": "merge", "id": "todo:1", "todo": 1, "title": "T",
                "merge": {"url": "https://github.com/o/r/pull/7", "head": head,
                          "needs_approval": needs, "awaiting": awaiting},
                "merge_check": {"ok": false, "blocked": [limit]}});
            let h = super::card(&c);
            assert_eq!(h.matches(limit).count(), 1, "{h}");
        }
        let c = json!({"failing": ["review (changes requested)"], "changes_by": ["ann"]});
        assert_eq!(status_text(&c, false), "Failing: changes requested by ann");
    }

    #[test]
    fn merge_button_carries_go() {
        let h = button(&card(), "merge", "Merge", &[], false);
        assert!(
            h.contains("class=\"uk-btn act merge-btn uk-btn--go\""),
            "{h}"
        );
        assert!(!h.contains("merge-anyway"), "{h}");
    }

    #[test]
    fn override_merge_button_carries_merge_anyway_not_go() {
        let h = button(
            &card(),
            "merge",
            "Merge anyway",
            &[("override", "1")],
            false,
        );
        assert!(
            h.contains("class=\"uk-btn act merge-btn uk-btn--danger\""),
            "{h}"
        );
        assert!(!h.contains(" go"), "{h}");
    }

    #[test]
    fn merge_buttons_are_risky_and_gate_buttons_are_not() {
        for (action, extra) in [
            ("merge", vec![]),
            ("merge", vec![("override-red", "[]")]),
            ("merge", vec![("override", "1")]),
            ("approve-merge", vec![]),
            ("approve-todo", vec![]),
        ] {
            let h = button(&card(), action, "x", &extra, false);
            assert!(h.contains("data-risky=\"1\""), "{action}: {h}");
        }
        let g = button(&card(), "gate", "Request", &[("gate", "ci")], false);
        assert!(!g.contains("data-risky"), "{g}");
    }

    #[test]
    fn gate_button_carries_neither_class() {
        let h = button(&card(), "gate", "Request", &[("gate", "ci")], false);
        assert!(h.contains("class=\"uk-btn act merge-btn\""), "{h}");
        assert!(!h.contains(" go"), "{h}");
        assert!(!h.contains("merge-anyway"), "{h}");
    }
}
