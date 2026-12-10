//! The page: HTML rendered on the server from the `page cards` document. Every value from the store
//! or GitHub is escaped; links are kept only when they are http(s).

use std::fmt::Write as _;

use serde_json::Value;

use crate::records::common::py_str;

pub(super) const CSS: &str = include_str!("page.css");
pub(super) const JS: &str = include_str!("page.js");

pub(super) fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn link(url: &str, label: &str) -> String {
    let safe = url.starts_with("https://") || url.starts_with("http://");
    if safe {
        format!(
            "<a href=\"{}\" rel=\"noopener noreferrer\" target=\"_blank\">{}</a>",
            esc(url),
            esc(label)
        )
    } else {
        esc(label)
    }
}

fn when(v: &Value, k: &str) -> String {
    let t = s(v, k);
    if t.is_empty() {
        String::new()
    } else {
        format!("<time datetime=\"{0}\">{0}</time>", esc(t))
    }
}

fn button(action: &str, card: &Value, label: &str, extra: &[(&str, &str)]) -> String {
    let mut b = format!(
        "<button type=\"button\" class=\"act\" data-action=\"{}\" data-subject=\"{}\" data-card=\"{}\"",
        esc(action),
        esc(s(card, "subject")),
        esc(s(card, "id"))
    );
    for (k, v) in extra {
        let _ = write!(b, " data-{k}=\"{}\"", esc(v));
    }
    let _ = write!(b, " disabled>{}</button>", esc(label));
    b
}

fn body_of(card: &Value) -> String {
    let mut h = String::new();
    for (k, label) in [
        ("what", "What"),
        ("why", "Why"),
        ("recommendation", "Recommendation"),
        ("reason", ""),
    ] {
        let t = s(card, k);
        if !t.is_empty() {
            if label.is_empty() {
                let _ = write!(h, "<p>{}</p>", esc(t));
            } else {
                let _ = write!(h, "<p><b>{label}:</b> {}</p>", esc(t));
            }
        }
    }
    if let Some(steps) = card
        .get("steps")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        h.push_str("<ol class=\"steps\">");
        for st in steps {
            let _ = write!(h, "<li>{}</li>", esc(&py_str(Some(st))));
        }
        h.push_str("</ol>");
    }
    if let Some(req) = card
        .get("requires")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        h.push_str("<ul class=\"requires\">");
        for r in req {
            let _ = write!(
                h,
                "<li><code>{}</code> <span class=\"muted\">{}</span></li>",
                esc(s(r, "path")),
                esc(s(r, "pattern"))
            );
        }
        h.push_str("</ul>");
    }
    let setting = s(card, "setting");
    if !setting.is_empty() {
        let _ = write!(h, "<p class=\"muted\">Required by: {}</p>", esc(setting));
    }
    if let Some(links) = card.get("links").and_then(Value::as_array) {
        let ls: Vec<String> = links
            .iter()
            .map(|l| link(s(l, "url"), s(l, "label")))
            .collect();
        if !ls.is_empty() {
            let _ = write!(h, "<p class=\"links\">{}</p>", ls.join(" · "));
        }
    }
    if let Some(acc) = card.get("accept").filter(|a| a.is_object()) {
        h.push_str(&accept_html(card, acc));
    }
    if let Some(ap) = card.get("apply").filter(|a| a.is_object()) {
        let files: Vec<String> = ap["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| format!("<code>{}</code>", esc(&py_str(Some(f)))))
            .collect();
        let _ = write!(
            h,
            "<p class=\"muted\">Applies to <code>{}</code>: {}</p><details class=\"patch\" data-key=\"patch:{}\"><summary>The patch</summary><pre>{}</pre></details>",
            esc(s(ap, "branch")),
            files.join(", "),
            esc(s(card, "id")),
            esc(s(ap, "patch"))
        );
    }
    h
}

/// Everything Accept writes, as its last check found it: the button writes nothing else.
fn accept_html(card: &Value, acc: &Value) -> String {
    let check = &card["accept_check"];
    let mut h = String::from("<dl class=\"accept\">");
    let mut row = |label: &str, value: String| {
        let _ = write!(h, "<dt>{label}</dt><dd>{value}</dd>");
    };
    let gh_repo = s(check, "repo");
    let path = format!("<code>{}</code>", esc(s(acc, "repo")));
    row(
        "Repo",
        if gh_repo.is_empty() {
            path
        } else {
            format!(
                "<code>{}</code> <span class=\"muted\">{path}</span>",
                esc(gh_repo)
            )
        },
    );
    let head = s(check, "head");
    let at = if head.is_empty() {
        String::new()
    } else {
        let short: String = head.chars().take(7).collect();
        format!(" at <code title=\"{}\">{}</code>", esc(head), esc(&short))
    };
    row(
        "Branch",
        format!("<code>{}</code>{at}", esc(s(acc, "branch"))),
    );
    let id = s(acc, "id");
    let id = if id.is_empty() {
        String::new()
    } else {
        format!(" ({})", esc(id))
    };
    row(
        "Record",
        format!("<code>{}</code>{id}", esc(s(acc, "record"))),
    );
    let title = s(check, "title");
    if !title.is_empty() {
        row("Title", esc(title));
    }
    if check["head"].is_string() {
        row(
            "Status",
            check["status"]
                .as_str()
                .map_or("<span class=\"muted\">missing</span>".into(), esc),
        );
    }
    let rows = |key: &str| -> Vec<Vec<String>> {
        acc.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_array)
            .map(|r| r.iter().map(|x| esc(&py_str(Some(x)))).collect())
            .collect()
    };
    let set: Vec<String> = rows("set")
        .iter()
        .map(|r| format!("<code>{}</code>", r.join(": ")))
        .collect();
    if !set.is_empty() {
        row("Also sets", set.join("<br>"));
    }
    let also: Vec<String> = rows("also")
        .iter()
        .map(|r| match r.split_first() {
            Some((path, line)) => format!("<code>{path}</code>: <code>{}</code>", line.join(": ")),
            None => String::new(),
        })
        .collect();
    if !also.is_empty() {
        row("In other records", also.join("<br>"));
    }
    h.push_str("</dl>");
    let summary = s(check, "summary");
    let url = s(check, "url");
    if !summary.is_empty() || !url.is_empty() {
        h.push_str("<div class=\"record\"><p class=\"record-label\">What you're accepting</p>");
        h.push_str(&record_text(summary));
        if !url.is_empty() {
            let _ = write!(h, "<p>{}</p>", link(url, "Read the full record on GitHub"));
        }
        h.push_str("</div>");
    }
    let error = s(check, "error");
    if !error.is_empty() {
        let _ = write!(
            h,
            "<p class=\"error\">Last try failed: <span class=\"pre\">{}</span></p>",
            esc(error)
        );
    }
    h
}

/// A Markdown list item's text.
fn list_item(l: &str) -> Option<&str> {
    let l = l.trim_start();
    l.strip_prefix("- ")
        .or_else(|| l.strip_prefix("* "))
        .or_else(|| {
            let (n, rest) = l.split_once(". ")?;
            (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then_some(rest)
        })
        .map(str::trim_start)
}

/// A record's summary as paragraphs, and as a list where every line of a paragraph is an item.
fn record_text(text: &str) -> String {
    let mut h = String::new();
    for block in text.split("\n\n").map(str::trim).filter(|b| !b.is_empty()) {
        let lines: Vec<&str> = block.lines().collect();
        if lines.iter().all(|l| list_item(l).is_some()) {
            h.push_str("<ul>");
            for l in lines {
                let _ = write!(h, "<li>{}</li>", esc(list_item(l).unwrap_or(l)));
            }
            h.push_str("</ul>");
        } else {
            let _ = write!(h, "<p>{}</p>", esc(block));
        }
    }
    h
}

/// The Accept button, pinned to the branch tip its last check found; none while it can't run.
fn accept_button(card: &Value) -> String {
    let check = &card["accept_check"];
    let head = s(check, "head");
    if check["ok"] != Value::Bool(true) || head.is_empty() {
        let why: Vec<String> = check["blocked"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|b| esc(&py_str(Some(b))))
            .collect();
        return if why.is_empty() {
            "<span class=\"muted\">Checking the branch…</span>".into()
        } else {
            format!(
                "<span class=\"muted\">Accept is blocked: {}</span>",
                why.join("; ")
            )
        };
    }
    let short: String = head.chars().take(7).collect();
    button(
        "accept",
        card,
        &format!("Accept at {short}"),
        &[("head", head)],
    )
}

/// The Apply button, pinned to the patch and the head its last check found; none while the patch
/// doesn't apply.
fn apply_button(card: &Value) -> String {
    let ap = &card["apply"];
    let check = &card["apply_check"];
    let head = s(check, "head");
    if check["ok"] != Value::Bool(true) || head.is_empty() {
        let why: Vec<String> = check["blocked"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|b| esc(&py_str(Some(b))))
            .collect();
        return if why.is_empty() {
            "<span class=\"muted\">Checking whether the patch applies…</span>".into()
        } else {
            format!(
                "<span class=\"muted\">Apply is blocked: {}</span>",
                why.join("; ")
            )
        };
    }
    let short: String = head.chars().take(7).collect();
    button(
        "apply",
        card,
        &format!("Apply to {} at {short}", s(ap, "branch")),
        &[("head", head), ("sha256", s(ap, "sha256"))],
    )
}

fn actions_of(card: &Value) -> String {
    let acts: Vec<&str> = card
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut h = String::new();
    let mut reason = false;
    for a in &acts {
        match *a {
            "review" => {
                let u = s(card, "url");
                if !u.is_empty() {
                    let _ = write!(h, "{} ", link(u, "Review on GitHub"));
                }
            }
            "approve" => {
                let head = s(card, "head");
                let short: String = head.chars().take(7).collect();
                h.push_str(&button(
                    "approve",
                    card,
                    &format!("Approve {short}"),
                    &[("head", head)],
                ));
            }
            "answer" => {
                for r in card
                    .get("replies")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let r = py_str(Some(r));
                    let mut extra = vec![("reply", r.as_str())];
                    if s(card, "category") == "policy" {
                        extra.push(("stepup", "1"));
                    }
                    h.push_str(&button("answer", card, &r, &extra));
                }
                let _ = write!(h, "<details class=\"free\" data-key=\"free:{}\"><summary>Answer in your own words</summary><textarea data-field=\"free\" maxlength=\"1000\" rows=\"3\"></textarea>", esc(s(card, "id")));
                h.push_str(&button(
                    "answer",
                    card,
                    "Send",
                    &[("free", "1"), ("field", "free")],
                ));
                h.push_str("</details>");
            }
            "accept" => h.push_str(&accept_button(card)),
            "done" | "skip" => {
                if !reason {
                    reason = true;
                    h.push_str("<textarea class=\"reason\" data-field=\"reason\" maxlength=\"1000\" rows=\"1\" placeholder=\"Reason (optional)\" aria-label=\"Reason\"></textarea>");
                }
                let label = if *a == "done" { "Done" } else { "Not doing" };
                h.push_str(&button(a, card, label, &[("field", "reason")]));
            }
            "note" => {
                let _ = write!(h, "<details class=\"free\" data-key=\"note:{}\"><summary>Add a note</summary><textarea data-field=\"note\" maxlength=\"1000\" rows=\"2\"></textarea>", esc(s(card, "id")));
                h.push_str(&button("note", card, "Save note", &[("field", "note")]));
                h.push_str("</details>");
            }
            "apply" => h.push_str(&apply_button(card)),
            _ => {}
        }
    }
    if h.is_empty() {
        String::new()
    } else {
        format!("<div class=\"actions\">{h}</div><p class=\"result\" role=\"status\"></p>")
    }
}

fn card_html(card: &Value) -> String {
    let kind = s(card, "kind");
    let title = s(card, "title");
    let title = if title.is_empty() {
        s(card, "subject")
    } else {
        title
    };
    let url = s(card, "url");
    let head = if url.is_empty() {
        esc(title)
    } else {
        link(url, title)
    };
    let urgent = if card.get("urgent") == Some(&Value::Bool(true)) {
        " urgent"
    } else {
        ""
    };
    let domain = s(card, "domain");
    let domain = if domain.is_empty() {
        String::new()
    } else {
        format!(" · {}", esc(domain))
    };
    format!(
        "<article class=\"card {kind}{urgent}\" data-id=\"{id}\"><div class=\"title\"><span class=\"kind\">{cat}</span>{head}</div><div class=\"meta\">since {since}{domain}</div>{body}{acts}</article>",
        kind = esc(kind),
        id = esc(s(card, "id")),
        cat = esc(s(card, "category")),
        since = when(card, "since"),
        body = body_of(card),
        acts = actions_of(card),
    )
}

fn merged_html(m: &Value) -> String {
    let title = s(m, "title");
    let title = if title.is_empty() {
        s(m, "subject")
    } else {
        title
    };
    let u = s(m, "url");
    let t = if u.is_empty() {
        esc(title)
    } else {
        link(u, title)
    };
    let answer = s(m, "answer");
    let answer = if answer.is_empty() {
        String::new()
    } else {
        format!(" — {}", esc(answer))
    };
    format!(
        "<li><span class=\"kind\">{}</span>{t}{answer} <span class=\"muted\">{}</span></li>",
        esc(s(m, "kind")),
        when(m, "at")
    )
}

fn item_html(i: &Value) -> String {
    let title = s(i, "title");
    let title = if title.is_empty() {
        s(i, "subject")
    } else {
        title
    };
    let u = s(i, "url");
    let t = if u.is_empty() {
        esc(title)
    } else {
        link(u, title)
    };
    let gate = i
        .get("gate")
        .and_then(|g| g.get("status"))
        .and_then(Value::as_str)
        .map(|g| format!(" <span class=\"gate {0}\">{0}</span>", esc(g)))
        .unwrap_or_default();
    format!("<li><span class=\"kind\">{}</span>{t}{gate} <span class=\"muted\">last progress {}</span></li>", esc(s(i, "kind")), when(i, "last_progress"))
}

/// The whole page for one build of the cards document.
pub(super) fn page(scope: &str, doc: &Value, version: &str) -> String {
    let cards: Vec<&Value> = doc
        .get("cards")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let merged: Vec<&Value> = doc
        .get("merged")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let domains: Vec<&Value> = doc
        .get("domain_items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let mut h = String::new();
    let _ = write!(
        h,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{} · podio</title><link rel=\"stylesheet\" href=\"/page.css\"><script src=\"/page.js\" defer></script></head><body data-version=\"{}\"><div id=\"notices\" class=\"notices\" role=\"status\" aria-live=\"polite\"></div><main>",
        esc(scope),
        esc(version)
    );
    let headline = if cards.is_empty() {
        "Nothing needs you.".to_string()
    } else {
        format!(
            "{} need{} you.",
            cards.len(),
            if cards.len() == 1 { "s" } else { "" }
        )
    };
    let gh = doc
        .get("github")
        .map(|g| s(g, "status"))
        .unwrap_or_default();
    let gh_note = match gh {
        "unavailable" => format!(
            "<span class=\"error\">GitHub unavailable: {}</span>",
            esc(s(&doc["github"], "reason"))
        ),
        "off" => "<span class=\"stale\">GitHub not read</span>".to_string(),
        _ => String::new(),
    };
    let _ = write!(
        h,
        "<header><div class=\"scope\">{}</div><h1 class=\"headline\">{}</h1><div class=\"meta\"><span>built {}</span>{}<span id=\"live\" class=\"stale\" hidden>reconnecting…</span><span id=\"stale\" class=\"stale\" hidden>updated; <button type=\"button\" id=\"reload\">reload</button></span><button type=\"button\" id=\"theme\" class=\"theme\">Theme</button></div><div id=\"auth\" class=\"auth\"></div></header>",
        esc(scope),
        esc(&headline),
        when(doc, "at"),
        gh_note
    );
    if let Some(errs) = doc
        .get("config_errors")
        .and_then(Value::as_array)
        .filter(|e| !e.is_empty())
    {
        h.push_str("<section class=\"config-errors\"><h2>Config errors</h2><ul>");
        for e in errs {
            let _ = write!(h, "<li>{}</li>", esc(&py_str(Some(e))));
        }
        h.push_str("</ul></section>");
    }
    let _ = write!(
        h,
        "<section><h2>For you <span class=\"count\">{}</span></h2>",
        cards.len()
    );
    if cards.is_empty() {
        h.push_str("<p class=\"empty\">No exceptions. Domains are finishing their own work.</p>");
    }
    for c in &cards {
        h.push_str(&card_html(c));
    }
    h.push_str("</section>");
    let _ = write!(
        h,
        "<section><details class=\"fold\" data-key=\"sec:merged\" open><summary><h2>Merged and decided <span class=\"count\">{}</span></h2></summary><p class=\"muted\">since {}</p><ul class=\"list\">",
        merged.len(),
        when(doc, "merged_since")
    );
    for m in &merged {
        h.push_str(&merged_html(m));
    }
    h.push_str("</ul></details></section>");
    if !domains.is_empty() {
        h.push_str("<section><details class=\"fold\" data-key=\"sec:domains\" open><summary><h2>With the domains</h2></summary>");
        for d in &domains {
            let name = d
                .get("domain")
                .and_then(Value::as_str)
                .unwrap_or("no domain");
            let items: Vec<&Value> = d
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .collect();
            let _ = write!(h, "<details class=\"domain\" data-key=\"domain:{0}\"><summary>{0} <span class=\"count\">{1}</span></summary><ul class=\"list\">", esc(name), items.len());
            for i in items {
                h.push_str(&item_html(i));
            }
            h.push_str("</ul></details>");
        }
        h.push_str("</details></section>");
    }
    h.push_str("</main></body></html>");
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_are_escaped_and_only_web_links_kept() {
        let doc = json!({"at": "2026-12-10T12:00:00+00:00", "github": {"status": "ok"},
            "cards": [{"id": "todo:1@x", "subject": "todo:1", "kind": "todo", "category": "accept",
                "title": "<script>alert(1)</script>", "since": "2026-12-10T00:00:00+00:00",
                "links": [{"label": "bad", "url": "javascript:alert(1)"}, {"label": "ok", "url": "https://example.com/?a=\"b"}],
                "actions": ["done", "skip", "note"]}],
            "merged": [], "domain_items": []});
        let h = page("s<", &doc, "v1");
        assert!(!h.contains("<script>alert"), "title is escaped");
        assert!(h.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!h.contains("javascript:"), "non-web links are dropped");
        assert!(h.contains("href=\"https://example.com/?a=&quot;b\""));
        assert!(h.contains("data-action=\"done\""));
        assert!(h.contains("<title>s&lt; · podio</title>"));
    }

    #[test]
    fn an_accept_card_shows_all_it_writes_and_a_button_only_when_checked() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        let card = |check: Value| {
            json!({"id": "todo:1@d", "subject": "todo:1", "kind": "todo", "category": "accept",
                "title": "Accept RFC-5", "actions": ["accept", "done"],
                "accept": {"repo": "/w/r", "branch": "rfc-5", "record": "docs/rfc/RFC-5-x.md", "id": "RFC-5",
                    "set": [["Review", "<b>2027</b>"]], "also": [["docs/rfc/RFC-4-y.md", "Superseded-by", "RFC-5"]]},
                "accept_check": check})
        };
        let ok = card_html(&card(json!({"ok": true, "head": head, "repo": "o/r"})));
        for shown in [
            "<code>o/r</code> <span class=\"muted\"><code>/w/r</code></span>",
            "<code>rfc-5</code> at <code title=\"0123456789abcdef0123456789abcdef01234567\">0123456</code>",
            "<code>docs/rfc/RFC-5-x.md</code> (RFC-5)",
            "<code>Review: &lt;b&gt;2027&lt;/b&gt;</code>",
            "<code>docs/rfc/RFC-4-y.md</code>: <code>Superseded-by: RFC-5</code>",
            "data-action=\"accept\"",
            "data-head=\"0123456789abcdef0123456789abcdef01234567\"",
        ] {
            assert!(ok.contains(shown), "{shown}: {ok}");
        }
        let blocked = card_html(&card(
            json!({"ok": false, "head": null, "blocked": ["rfc-5 is <gone>"]}),
        ));
        assert!(!blocked.contains("data-action=\"accept\""), "{blocked}");
        assert!(
            blocked.contains("Accept is blocked: rfc-5 is &lt;gone&gt;"),
            "{blocked}"
        );
        assert!(!card_html(&card(Value::Null)).contains("data-action=\"accept\""));
    }
}
