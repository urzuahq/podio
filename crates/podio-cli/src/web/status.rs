//! The page's context sections, drawn from the derived status document: policy, risks, what
//! was not delivered, what is owed, what changed, threads in flight, deploys, spend, the roster
//! and the page's own problems. Times show in the scope's timezone.

use std::cell::Cell;
use std::fmt::Write as _;

use serde_json::{json, Value};

use super::render::esc;
use crate::records::clock;
use crate::records::common::py_str;
use crate::records::tz::Zone;

pub(super) const STALE_MIN: i64 = 45;

thread_local! {
    static CLOCK: Cell<Option<(Zone, i64)>> = const { Cell::new(None) };
}

struct Restore(Option<(Zone, i64)>);

impl Drop for Restore {
    fn drop(&mut self) {
        CLOCK.with(|c| c.set(self.0));
    }
}

/// Runs `f` with times drawn in `zone` and ages measured against `now`.
pub(super) fn with_clock<R>(zone: Zone, now: i64, f: impl FnOnce() -> R) -> R {
    let _restore = Restore(CLOCK.with(|c| c.replace(Some((zone, now)))));
    f()
}

fn clock_now() -> (Zone, i64) {
    CLOCK
        .with(Cell::get)
        .unwrap_or_else(|| (Zone::Machine, clock::now_secs()))
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

/// A JSON number as the old page printed it: `50.0` is `50`.
fn number(v: &Value, k: &str) -> String {
    match v.get(k).and_then(Value::as_f64) {
        Some(n) if n.fract() == 0.0 => format!("{n:.0}"),
        Some(n) => n.to_string(),
        None => text(v, k),
    }
}

fn text(v: &Value, k: &str) -> String {
    match v.get(k) {
        None | Some(Value::Null) => String::new(),
        x => py_str(x),
    }
}

/// `just now`, `5 min ago`, `3 h ago`, `4 days ago`.
pub(super) fn ago(secs: i64) -> String {
    let m = (secs as f64 / 60.0).round() as i64;
    if m < 1 {
        return "just now".into();
    }
    if m < 60 {
        return format!("{m} min ago");
    }
    let hr = (m as f64 / 60.0).round() as i64;
    if hr < 48 {
        return format!("{hr} h ago");
    }
    format!("{} days ago", (hr as f64 / 24.0).round() as i64)
}

/// A time as "3 h ago" (or "3 h" with `waiting`, as in "waiting 3 h"), the instant in the
/// scope's zone as its tooltip; the page's script keeps the age current.
pub(super) fn rel(iso: &str, waiting: bool) -> String {
    let Some(t) = clock::parse(iso) else {
        return esc(iso);
    };
    let (zone, now) = clock_now();
    let age = ago(now - t);
    let shown = if waiting {
        age.strip_suffix(" ago").unwrap_or(&age)
    } else {
        &age
    };
    format!(
        "<time datetime=\"{}\" data-rel=\"{}\" title=\"{}\">{}</time>",
        esc(iso),
        if waiting { "waiting" } else { "ago" },
        esc(&zone.short(t)),
        esc(shown)
    )
}

/// An instant as `Wed 9 Dec, 14:05` in the scope's zone.
fn at(iso: &str) -> String {
    match clock::parse(iso) {
        Some(t) => format!(
            "<time datetime=\"{}\">{}</time>",
            esc(iso),
            esc(&clock_now().0.short(t))
        ),
        None => esc(iso),
    }
}

/// "Updated 3 min ago · Wed 9 Dec, 14:05", flagged stale past `STALE_MIN` minutes.
pub(super) fn updated(iso: &str) -> String {
    let Some(t) = clock::parse(iso) else {
        return String::new();
    };
    let (zone, now) = clock_now();
    let stale = if now - t > STALE_MIN * 60 {
        " stale"
    } else {
        ""
    };
    format!(
        "<span class=\"updated{stale}\" data-stale-min=\"{STALE_MIN}\">Updated {} · {}</span>",
        rel(iso, false),
        esc(&zone.short(t))
    )
}

fn slug(t: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in t.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            if dash {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    if dash {
        out.push('-');
    }
    out
}

/// The kit's disclosure chevron, the first child of a `details.uk-disclosure` summary.
pub(super) const CHEVRON: &str = "<span class=\"uk-icon uk-disclosure__chevron\" data-icon=\"chevron-right\" aria-hidden=\"true\"></span>";

/// The kit's neutral `StateLabel` for freeform words: no glyph, no tone.
pub(super) fn tag(label: &str) -> String {
    format!(
        "<span class=\"uk-state\" data-tone=\"tag\"><span class=\"uk-state__label\">{}</span></span>",
        esc(label)
    )
}

/// The kit's `StateLabel`, server-rendered: glyph, tone and the word itself.
pub(super) fn state_label(label: &str, tone: &str, glyph: &str) -> String {
    format!(
        "<span class=\"uk-state\" data-tone=\"{tone}\"><span class=\"uk-glyph\" data-state=\"{glyph}\" aria-hidden=\"true\"></span><span class=\"uk-state__label\">{}</span></span>",
        esc(label)
    )
}

/// The kit's risk `StateLabel`, server-rendered: the bars and the word, no glyph.
fn risk_label(level: &str, label: &str) -> String {
    let tone = match level {
        "high" => "error",
        "medium" => "needs",
        _ => "done",
    };
    format!(
        "<span class=\"uk-state\" data-state=\"risk-{level}\" data-tone=\"{tone}\"><span class=\"uk-risk\" data-level=\"{level}\" aria-hidden=\"true\"><i></i><i></i><i></i></span><span class=\"uk-state__label\">{}</span></span>",
        esc(label)
    )
}

fn pill(label: &str, kind: &str) -> String {
    if label.is_empty() {
        return String::new();
    }
    let kind = slug(if kind.is_empty() { label } else { kind });
    let (tone, glyph) = match kind.as_str() {
        "bad" | "blocked" | "high" | "failed" | "rolled-back" => ("error", "failed"),
        "warn" | "medium" | "waiting" => ("needs", "unverified"),
        "good" | "moving" | "verified" => ("done", "ready"),
        "active" | "deploying" | "in-review" | "running" => ("working", "working"),
        _ => return tag(label),
    };
    state_label(label, tone, glyph)
}

fn link(url: &str, label: &str) -> String {
    if url.starts_with("https://") || url.starts_with("http://") {
        format!(
            "<a href=\"{}\" rel=\"noopener noreferrer\" target=\"_blank\">{}</a>",
            esc(url),
            esc(label)
        )
    } else {
        esc(label)
    }
}

fn items(status: &Value, key: &str) -> Vec<Value> {
    match status.get(key) {
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    }
}

fn section(id: &str, title: &str, count: Option<usize>, body: &str) -> String {
    let n = count.map_or(String::new(), |n| {
        format!(" <span class=\"count\">{n}</span>")
    });
    format!("<section class=\"ctx\" id=\"{id}\"><details class=\"uk-disclosure fold\" data-key=\"sec:{id}\"><summary>{CHEVRON}<h2>{title}{n}</h2></summary>{body}</details></section>")
}

fn folded(id: &str, title: &str, count: Option<usize>, body: &str) -> String {
    let n = count.map_or(String::new(), |n| {
        format!(" <span class=\"count\">{n}</span>")
    });
    format!(
        "<section class=\"ctx\" id=\"{id}\"><details class=\"uk-disclosure fold\"><summary>{CHEVRON}<h2>{title}{n}</h2></summary>{body}</details></section>"
    )
}

fn boxed(rows: &[String]) -> String {
    format!("<div class=\"box\">{}</div>", rows.concat())
}

fn head(title: &str, right: &str) -> String {
    format!("<div class=\"item-head\"><span class=\"item-title\">{title}</span>{right}</div>")
}

fn sub(t: &str) -> String {
    if t.is_empty() {
        String::new()
    } else {
        format!("<div class=\"sub\">{t}</div>")
    }
}

/// Merge, deploy, guard and page-wake settings, on one line.
pub(super) fn policy(status: &Value) -> String {
    let Some(p) = status.get("policy").filter(|p| p.is_object()) else {
        return String::new();
    };
    let guard: Vec<String> = p
        .get("guard")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|g| py_str(Some(g)))
        .collect();
    let guard = if guard.is_empty() {
        "none".to_string()
    } else {
        guard.join(", ")
    };
    let wake = if s(p, "page_wake") == "always" {
        "always"
    } else {
        "per central_wake"
    };
    let parts = [
        ("Merge", text(p, "merge")),
        ("Deploy", text(p, "deploy")),
        ("Guarded", guard),
        ("Page clicks wake", wake.to_string()),
        ("Notify", text(p, "notify")),
    ];
    let line: Vec<String> = parts
        .iter()
        .map(|(k, v)| format!("{k}: <strong>{}</strong>", esc(v)))
        .collect();
    format!("<div class=\"sub policy\">{}</div>", line.join(" · "))
}

fn risk_pill(level: &str) -> String {
    match slug(level).as_str() {
        l @ ("high" | "medium" | "low") => risk_label(l, level),
        _ => pill(level, ""),
    }
}

fn risks(status: &Value) -> String {
    let rs = items(status, "risks");
    if rs.is_empty() {
        return String::new();
    }
    let rows: Vec<String> = rs
        .iter()
        .map(|r| {
            let due = s(r, "due");
            let due = if due.is_empty() {
                String::new()
            } else {
                format!("Due {}", at(due))
            };
            format!(
                "<div class=\"item\">{}{}{}</div>",
                head(&esc(&text(r, "title")), &risk_pill(&text(r, "level"))),
                sub(&esc(&text(r, "detail"))),
                sub(&due)
            )
        })
        .collect();
    section(
        "risks",
        "Risks and deadlines",
        Some(rs.len()),
        &boxed(&rows),
    )
}

fn owed(status: &Value, key: &str, id: &str, title: &str, with_ref: bool) -> String {
    let ws = items(status, key);
    if ws.is_empty() {
        return String::new();
    }
    let rows: Vec<String> = ws
        .iter()
        .map(|w| {
            let mut line = vec![esc(&text(w, "summary"))];
            if with_ref {
                line.push(esc(&text(w, "ref")));
            }
            line.retain(|x| !x.is_empty());
            format!(
                "<div class=\"item\">{}{}</div>",
                head(
                    &esc(&text(w, "to")),
                    &format!("<span class=\"sub\">{}</span>", rel(s(w, "since"), false))
                ),
                sub(&line.join(" · "))
            )
        })
        .collect();
    section(id, title, Some(ws.len()), &boxed(&rows))
}

/// Every PR whose card a domain took back, never cut short, and open unlike its neighbours.
fn withdrawn(status: &Value) -> String {
    let ws = items(status, "withdrawn");
    if ws.is_empty() {
        return String::new();
    }
    let rows: Vec<String> = ws
        .iter()
        .map(|w| {
            let what = format!("{} · {}", text(w, "domain"), text(w, "title"));
            format!(
                "<div class=\"item\">{}{}</div>",
                head(
                    &esc(&text(w, "url")),
                    &format!("<span class=\"sub\">{}</span>", rel(s(w, "at"), false))
                ),
                sub(&esc(&what))
            )
        })
        .collect();
    section(
        "withdrawn",
        "Merge cards taken back",
        Some(ws.len()),
        &boxed(&rows),
    )
    .replacen("<details ", "<details open ", 1)
}

fn changes(status: &Value) -> String {
    let cs = items(status, "changes");
    if cs.is_empty() {
        return String::new();
    }
    let li: String = cs
        .iter()
        .map(|c| format!("<li>{}</li>", esc(&py_str(Some(c)))))
        .collect();
    section(
        "changes",
        "Since last update",
        None,
        &format!("<div class=\"box\"><ul class=\"changes\">{li}</ul></div>"),
    )
}

fn in_flight(status: &Value) -> String {
    let ds = items(status, "domains");
    if ds.is_empty() {
        return String::new();
    }
    let rows: Vec<String> = ds
        .iter()
        .map(|d| {
            let name = text(d, "name");
            let thread = s(d, "thread");
            let title = if thread.is_empty() {
                esc(&name)
            } else {
                link(thread, &name)
            };
            let stalled = text(d, "stalled");
            let skill = text(d, "skill");
            let flags = format!(
                "<span>{}{}{}{}</span>",
                if skill.is_empty() {
                    String::new()
                } else {
                    let stale = skill.ends_with(" stale");
                    format!("{} ", pill(&skill, if stale { "bad" } else { "" }))
                },
                if stalled.is_empty() {
                    String::new()
                } else {
                    pill("stalled", "bad")
                },
                if stalled.is_empty() { "" } else { " " },
                pill(&text(d, "state"), "")
            );
            let moved = s(d, "moved");
            let next = if moved.is_empty() {
                String::new()
            } else {
                let n = text(d, "next");
                let n = if n.is_empty() {
                    "No next set".to_string()
                } else {
                    format!("Next: {n}")
                };
                sub(&format!("{} · moved {}", esc(&n), rel(moved, false)))
            };
            let mut h = head(&title, &flags);
            h.push_str(&next);
            if !stalled.is_empty() {
                let _ = write!(
                    h,
                    "<div class=\"sub stalled\">Stalled: {}</div>",
                    esc(&stalled)
                );
            }
            let outcome = text(d, "outcome");
            if !outcome.is_empty() {
                h.push_str(&sub(&format!("Outcome: {}", esc(&outcome))));
            }
            let note = text(d, "note");
            if !note.is_empty() {
                let _ = write!(h, "<div class=\"row\">{}</div>", esc(&note));
            }
            if let Some(n) = d
                .get("uncovered")
                .and_then(Value::as_i64)
                .filter(|n| *n > 0)
            {
                let _ = write!(
                    h,
                    "<div class=\"sub stalled\">{n} open PR{} with no Merge card</div>",
                    if n == 1 { "" } else { "s" }
                );
            }
            if let Some(prs) = d
                .get("prs")
                .and_then(Value::as_array)
                .filter(|p| !p.is_empty())
            {
                h.push_str("<ul class=\"prs\">");
                for p in prs {
                    let class = text(p, "class");
                    let kind = if p.get("needs_person") == Some(&Value::Bool(false)) {
                        "good"
                    } else {
                        "warn"
                    };
                    let _ = write!(
                        h,
                        "<li>{}<span>{}</span>{}{}{}</li>",
                        link(s(p, "url"), &format!("#{}", text(p, "number"))),
                        esc(&text(p, "title")),
                        pill(&class, kind),
                        pill(&text(p, "state"), ""),
                        if p.get("uncovered") == Some(&Value::Bool(true)) {
                            pill("no Merge card", "warn")
                        } else {
                            String::new()
                        }
                    );
                }
                h.push_str("</ul>");
            }
            format!("<div class=\"item\">{h}</div>")
        })
        .collect();
    section("in-flight", "In flight", Some(ds.len()), &boxed(&rows))
}

fn deploys(status: &Value) -> String {
    let Some(dep) = status.get("deploys").filter(|d| d.is_object()) else {
        return String::new();
    };
    let queue = items(dep, "queue");
    if queue.is_empty() && !dep.get("last").is_some_and(Value::is_object) {
        return String::new();
    }
    let mut rows: Vec<String> = queue
        .iter()
        .map(|x| {
            let by = text(x, "hand");
            let line: Vec<String> = [
                text(x, "domain"),
                text(x, "commits"),
                if by.is_empty() {
                    by
                } else {
                    format!("shipped by {by}")
                },
            ]
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| esc(p))
            .collect();
            format!(
                "<div class=\"item\">{}{}</div>",
                head(&esc(&text(x, "title")), &pill(&text(x, "state"), "")),
                sub(&line.join(" · "))
            )
        })
        .collect();
    if queue.is_empty() {
        rows.push("<div class=\"empty\">Deploy queue is empty.</div>".into());
    }
    if let Some(last) = dep.get("last").filter(|l| l.is_object()) {
        let label = if text(last, "title").is_empty() {
            text(last, "tag")
        } else {
            text(last, "title")
        };
        let verified = last.get("verified") == Some(&Value::Bool(true));
        let when = s(last, "when");
        let line: Vec<String> = [
            esc(&text(last, "tag")),
            if when.is_empty() {
                String::new()
            } else {
                at(when)
            },
        ]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect();
        let rollback = text(last, "rollback");
        rows.push(format!(
            "<div class=\"item\">{}{}{}</div>",
            head(
                &format!("Last: {}", esc(&label)),
                &if verified {
                    pill("verified", "verified")
                } else {
                    pill("unverified", "warn")
                }
            ),
            sub(&line.join(" · ")),
            if rollback.is_empty() {
                String::new()
            } else {
                sub(&format!("Rollback: {}", esc(&rollback)))
            }
        ));
    }
    section(
        "deploys",
        "Deploys",
        (!queue.is_empty()).then_some(queue.len()),
        &boxed(&rows),
    )
}

fn spend(status: &Value) -> String {
    let sp = items(status, "spend");
    let obs = items(status, "observe");
    if sp.is_empty() && obs.is_empty() {
        return String::new();
    }
    let mut rows: Vec<String> = sp
        .iter()
        .map(|x| {
            let used = x.get("used").and_then(Value::as_f64).unwrap_or(0.0);
            let budget = x.get("budget").and_then(Value::as_f64).unwrap_or(0.0);
            let pct = if budget > 0.0 {
                (100.0 * used / budget).round().clamp(0.0, 100.0) as i64
            } else {
                0
            };
            let tone = if pct >= 100 {
                " bad"
            } else if pct >= 80 {
                " warn"
            } else {
                ""
            };
            let width = (pct + 5) / 10 * 10;
            let period = text(x, "period");
            let period = if period.is_empty() {
                String::new()
            } else {
                format!(" / {period}")
            };
            format!(
                "<div class=\"item\">{}<div class=\"bar{tone}\"><span class=\"w{width}\" title=\"{pct}%\"></span></div></div>",
                head(
                    &esc(&text(x, "domain")),
                    &format!(
                        "<span class=\"sub\">${} of ${}{}</span>",
                        esc(&number(x, "used")),
                        esc(&number(x, "budget")),
                        esc(&period)
                    )
                )
            )
        })
        .collect();
    rows.extend(obs.iter().map(|o| {
        let mode = text(o, "mode");
        let mode = if mode.is_empty() {
            String::new()
        } else {
            format!(" · {mode}")
        };
        format!(
            "<div class=\"item\">{}</div>",
            head(
                &esc(&text(o, "repo")),
                &format!(
                    "<span class=\"sub\">class matched {} of {}{}</span>",
                    esc(&text(o, "matched")),
                    esc(&text(o, "total")),
                    esc(&mode)
                )
            )
        )
    }));
    folded("spend", "Spend and observe mode", None, &boxed(&rows))
}

fn roster(status: &Value) -> String {
    let rs = items(status, "roster");
    if rs.is_empty() {
        return String::new();
    }
    let mut t = String::from(
        "<table><tr><th>Thread</th><th>Tier</th><th class=\"hide-sm\">Machine</th></tr>",
    );
    for r in &rs {
        let name = text(r, "name");
        let who = if s(r, "link").is_empty() {
            esc(&name)
        } else {
            link(s(r, "link"), &name)
        };
        let stalled = if r.get("stalled") == Some(&Value::Bool(true)) {
            format!(" {}", pill("stalled", "bad"))
        } else {
            String::new()
        };
        let _ = write!(
            t,
            "<tr><td title=\"{}\">{who}{stalled}</td><td>{}</td><td class=\"hide-sm\">{}</td></tr>",
            esc(&text(r, "stalled_reason")),
            esc(&text(r, "tier")),
            esc(&text(r, "machine"))
        );
    }
    t.push_str("</table>");
    folded("roster", "Roster", Some(rs.len()), &boxed(&[t]))
}

fn problems(status: &Value) -> String {
    let ps = items(status, "problems");
    if ps.is_empty() {
        return String::new();
    }
    let rows: Vec<String> = ps
        .iter()
        .map(|p| format!("<div class=\"item sub\">{}</div>", esc(&py_str(Some(p)))))
        .collect();
    section("problems", "Page problems", Some(ps.len()), &boxed(&rows))
}

/// The status document as `/status.json` serves it: only the keys the page renders, so no
/// todo, decision or `*_by`/`*_auth` field reaches a reader that /cards.json wouldn't show.
pub(super) fn public(status: &Value) -> Value {
    const KEYS: [&str; 18] = [
        "scope",
        "headline",
        "updated",
        "timezone",
        "policy",
        "notified",
        "undelivered",
        "delivery_pending",
        "risks",
        "waiting_on",
        "withdrawn",
        "changes",
        "domains",
        "deploys",
        "spend",
        "observe",
        "roster",
        "problems",
    ];
    let Some(o) = status.as_object() else {
        return Value::Null;
    };
    let mut out: serde_json::Map<String, Value> = KEYS
        .iter()
        .filter_map(|k| o.get(*k).map(|v| ((*k).to_string(), v.clone())))
        .collect();
    if let Some(rs) = out.get_mut("risks").and_then(Value::as_array_mut) {
        for r in rs.iter_mut() {
            *r = json!({"title": r.get("title"), "level": r.get("level"),
                        "detail": r.get("detail"), "due": r.get("due")});
        }
    }
    Value::Object(out)
}

/// The sections that sit between "Merged and decided" and "With the domains".
pub(super) fn before_domains(status: &Value) -> String {
    [
        withdrawn(status),
        risks(status),
        owed(status, "undelivered", "undelivered", "Not delivered", false),
        owed(
            status,
            "delivery_pending",
            "delivery-pending",
            "Delivery pending",
            false,
        ),
        owed(
            status,
            "waiting_on",
            "waiting-on",
            "Waiting on others",
            true,
        ),
        changes(status),
        in_flight(status),
    ]
    .concat()
}

/// The sections after "With the domains".
pub(super) fn after_domains(status: &Value) -> String {
    [
        deploys(status),
        spend(status),
        roster(status),
        problems(status),
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_like_the_old_page() {
        assert_eq!(ago(10), "just now");
        assert_eq!(ago(5 * 60), "5 min ago");
        assert_eq!(ago(3 * 3600), "3 h ago");
        assert_eq!(ago(47 * 3600), "47 h ago");
        assert_eq!(ago(72 * 3600), "3 days ago");
        assert_eq!(slug("No checks!"), "no-checks-");
    }

    #[test]
    fn a_waiting_age_drops_its_ago_and_an_old_update_is_stale() {
        let at = |iso| clock::parse(iso).unwrap();
        let now = at("2026-12-10T12:00:00Z");
        let zone = Zone::named(Some("Asia/Tokyo"));
        let waiting = with_clock(zone, now, || rel("2026-12-10T09:00:00+00:00", true));
        assert!(waiting.contains(">3 h</time>"), "{waiting}");
        assert!(waiting.contains("title=\"Thu 10 Dec, 18:00\""), "{waiting}");
        let fresh = with_clock(zone, now, || updated("2026-12-10T11:30:00+00:00"));
        assert!(!fresh.contains("updated stale"), "{fresh}");
        assert!(
            fresh.contains("30 min ago") && fresh.contains("Thu 10 Dec, 20:30"),
            "{fresh}"
        );
        let stale = with_clock(zone, now, || updated("2026-12-10T11:00:00+00:00"));
        assert!(stale.contains("class=\"updated stale\""), "{stale}");
        let ok = with_clock(zone, now, || updated("2026-12-10T11:15:00+00:00"));
        assert!(
            !ok.contains("updated stale"),
            "exactly 45 min is not yet stale: {ok}"
        );
    }
}
