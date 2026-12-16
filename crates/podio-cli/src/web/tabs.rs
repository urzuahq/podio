//! One page for several scopes (ADR-4): a tab per scope at `/s/<scope>`, each the whole page of
//! that scope's own `App`, and a strip that counts what needs the person in every tab.

use std::fmt::Write as _;
use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

use super::http::{self, readable, refuse, reply};
use super::render::{esc, informational};
use super::App;

pub(super) fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Where a tab answers.
pub(super) fn base(scope: &str) -> String {
    format!("/s/{scope}")
}

/// The cards in a scope that need the person: the same count as the page's own headline.
fn count(app: &App) -> usize {
    app.snap.read().map_or(0, |s| {
        s.doc
            .get("cards")
            .and_then(Value::as_array)
            .map_or(0, |cs| cs.iter().filter(|c| !informational(c)).count())
    })
}

fn title(app: &App) -> String {
    app.snap
        .read()
        .ok()
        .and_then(|s| {
            s.status
                .get("scope")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| app.scope.clone())
}

fn strip(current: &str, tabs: &[Arc<App>]) -> String {
    let mut h = String::from(
        "<uk-tabs id=\"tabs\" class=\"uk-tabset uk-tabset--underline\"><nav role=\"tablist\" aria-label=\"Scopes\">",
    );
    for t in tabs {
        let n = count(t);
        let _ = write!(
            h,
            "<a role=\"tab\" href=\"{}\" aria-selected=\"{}\" data-scope=\"{}\">{} <span class=\"uk-tabset__count\" data-tab-count=\"{}\" aria-label=\"{n} need you\">{n}</span></a>",
            esc(&base(&t.scope)),
            t.scope == current,
            esc(&t.scope),
            esc(&title(t)),
            esc(&t.scope),
        );
    }
    h.push_str("</nav></uk-tabs>");
    h
}

/// The scope's page with the tab strip on top and its base for the page's requests; unchanged
/// when the page serves one scope.
pub(super) fn wrap(app: &App, page: String) -> String {
    let Some(tabs) = app.tabs() else {
        return page;
    };
    let based = page.replacen(
        "<body class=\"uk-app\"",
        &format!(
            "<body class=\"uk-app\" data-base=\"{}\"",
            esc(&base(&app.scope))
        ),
        1,
    );
    based.replacen("<main>", &format!("<main>{}", strip(&app.scope, &tabs)), 1)
}

fn first(apps: &[Arc<App>]) -> Arc<App> {
    Arc::clone(&apps[0])
}

async fn root(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    Redirect::to(&base(&app.scope)).into_response()
}

async fn counts(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    let tabs = app.tabs().unwrap_or_default();
    let list: Vec<Value> = tabs
        .iter()
        .map(|t| json!({"scope": t.scope, "title": title(t), "href": base(&t.scope), "count": count(t)}))
        .collect();
    let total: usize = tabs.iter().map(|t| count(t)).sum();
    reply(200, &json!({"tabs": list, "count": total}))
}

/// The router of a page that serves several scopes: each scope's whole page nested under its
/// tab, and at the root only the shared files, the tab counts and a way to the first tab.
pub(super) fn router(apps: &[Arc<App>]) -> Router {
    let mut r = http::assets()
        .route("/", get(root))
        .route("/index.html", get(root))
        .route("/tabs.json", get(counts))
        .fallback(|| async { refuse(404, "not found") })
        .layer(axum::middleware::map_response(http::harden))
        .with_state(first(apps));
    for app in apps {
        r = r.nest(&base(&app.scope), http::router(Arc::clone(app)));
    }
    r
}

const CARD_MARK: char = '~';

/// Ties every card a tab shows to its scope, `<scope>~<card id>`: todo ids and card versions
/// repeat across stores, so a card from one tab would otherwise match a card in another.
pub(super) fn scope_cards(app: &App, doc: &mut Value) {
    if app.tabs.get().is_none() {
        return;
    }
    let tag = |v: &mut Value| {
        if let Some(id) = v.as_str() {
            *v = Value::String(format!("{}{CARD_MARK}{id}", app.scope));
        }
    };
    if let Some(cards) = doc.get_mut("cards").and_then(Value::as_array_mut) {
        for c in cards {
            if let Some(id) = c.get_mut("id") {
                tag(id);
            }
        }
    }
    if let Some(card) = doc.get_mut("merge_all").and_then(|m| m.get_mut("card")) {
        tag(card);
    }
    if let Some(bars) = doc.get_mut("approve_all").and_then(Value::as_array_mut) {
        for b in bars {
            if let Some(card) = b.get_mut("card") {
                tag(card);
            }
        }
    }
}

/// On a page of several scopes, an action must name a card of this tab: the card id as the
/// scope's own handlers know it, or why the action is refused. None on a page of one scope.
pub(super) fn own_card(app: &App, body: &Value) -> Result<Option<String>, &'static str> {
    if app.tabs.get().is_none() {
        return Ok(None);
    }
    let card = body.get("card").and_then(Value::as_str).unwrap_or_default();
    match card.split_once(CARD_MARK) {
        Some((scope, id)) if scope == app.scope && !id.is_empty() => Ok(Some(id.to_string())),
        _ => Err("this card isn't on this tab; reload the page"),
    }
}
