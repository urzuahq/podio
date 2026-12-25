//! Routes, and the checks every request passes before it reaches a handler.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};

use super::auth::{self, Site};
use super::{actions, broker, envelope, gates, merge, render, security, App};
use crate::records::clock;

const BODY_LIMIT: usize = 16 * 1024;
const DEFAULT_SESSION_TTL: i64 = 12 * 3600;
const MAX_SESSION_TTL: i64 = 24 * 3600;
const LOGIN_HEADER: &str = "tailscale-user-login";
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The policy of the one page that posts a form: the App's manifest, to GitHub.
const REGISTER_CSP: &str = "default-src 'none'; script-src 'self'; base-uri 'none'; form-action https://github.com; frame-ancestors 'none'";

/// The page's static files, which every tab shares.
pub(super) fn assets() -> Router<Arc<App>> {
    Router::new()
        .route("/page.css", get(css))
        .route("/page.js", get(js))
        .route("/ui-kit.css", get(kit_css))
        .route("/ui-kit.js", get(kit_js))
        .route("/ui-kit.js.map", get(kit_map))
        .route(super::github_app::CALLBACK, get(github_callback))
        .route("/github/callback.js", get(github_callback_js))
        .route("/github/new", get(github_new))
        .route("/github/new.js", get(github_new_js))
}

pub(super) fn router(app: Arc<App>) -> Router {
    assets()
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/cards.json", get(cards))
        .route("/status.json", get(status))
        .route("/events", get(events))
        .route("/whoami", get(whoami))
        .route("/auth/register/options", post(post_route))
        .route("/auth/register", post(post_route))
        .route("/auth/login/options", post(post_route))
        .route("/auth/login", post(post_route))
        .route("/auth/logout", post(post_route))
        .route("/auth/passkey/remove", post(post_route))
        .route("/auth/stepup/options", post(post_route))
        .route("/answer", post(post_route))
        .route("/todo", post(post_route))
        .route("/accept", post(post_route))
        .route("/apply", post(post_route))
        .route("/approve", post(post_route))
        .route("/merge", post(post_route))
        .route("/approve-merge", post(post_route))
        .route("/merge-batch", post(post_route))
        .route("/approve-batch", post(post_route))
        .route("/gate", post(post_route))
        .route("/security/set", post(post_route))
        .route("/github/register", post(post_route))
        .route("/github/start", post(post_route))
        .route("/github/finish", post(post_route))
        .route("/github/test", post(post_route))
        .route("/github/unlock", post(post_route))
        .route("/github/share", post(post_route))
        .route("/github/forget", post(post_route))
        .route("/diff", get(diff))
        .fallback(not_found)
        .layer(axum::middleware::map_response(harden))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(app)
}

pub(super) async fn harden(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(CSP));
    for (k, v) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    h.entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    r
}

pub(super) fn reply(status: u16, body: &Value) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (
        code,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

pub(super) fn refuse(status: u16, message: &str) -> Response {
    reply(status, &json!({"error": message}))
}

async fn not_found() -> Response {
    refuse(404, "not found")
}

fn hdr<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

/// The site a Host header names: one of the configured origins. None for anything else,
/// including a DNS-rebound or forged name.
pub(super) fn site_of(app: &App, host: Option<&str>) -> Option<Site> {
    let host = host?.to_ascii_lowercase();
    if host.is_empty() || host.len() > 255 || host.contains(['/', '@', '\\', ' ', '[']) {
        return None;
    }
    app.origins
        .iter()
        .find(|s| authority(&s.origin) == host)
        .cloned()
}

fn authority(u: &webauthn_rs::prelude::Url) -> String {
    let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

/// Reads are open to this machine and the page's own hosts; anything else is refused.
pub(super) fn readable(app: &App, h: &HeaderMap) -> bool {
    let host = hdr(h, "host").unwrap_or_default().to_ascii_lowercase();
    site_of(app, Some(&host)).is_some()
        || host == format!("127.0.0.1:{}", app.port)
        || host == format!("localhost:{}", app.port)
}

async fn index(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    let snap = app.snap.read().map(|s| s.clone());
    match snap {
        Ok(s) => (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            super::tabs::wrap(
                &app,
                render::page_in(
                    &app.scope,
                    &s.doc,
                    &s.status,
                    s.headline.as_deref(),
                    &s.version,
                ),
            ),
        )
            .into_response(),
        Err(_) => refuse(500, "page unavailable"),
    }
}

async fn css(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        render::CSS,
    )
        .into_response()
}

async fn js(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        render::JS,
    )
        .into_response()
}

/// Where GitHub sends the browser back: it keeps GitHub's answer for the page and goes on to it.
async fn github_callback(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    axum::response::Html("<!doctype html><meta charset=\"utf-8\"><title>podio</title><script src=\"/github/callback.js\"></script><p><a href=\"/\">Back to the page</a></p>").into_response()
}

/// Posts the App's manifest to GitHub, so only this page's policy allows a form to leave.
async fn github_new(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    let page = "<!doctype html><meta charset=\"utf-8\"><title>podio</title><script src=\"/github/new.js\" defer></script><p><a href=\"/\">Back to the page</a></p>";
    (
        [(header::CONTENT_SECURITY_POLICY, REGISTER_CSP)],
        axum::response::Html(page),
    )
        .into_response()
}

async fn github_new_js(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("register.js"),
    )
        .into_response()
}

async fn github_callback_js(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("callback.js"),
    )
        .into_response()
}

async fn kit_css(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        super::kit::CSS,
    )
        .into_response()
}

async fn kit_js(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        super::kit::JS,
    )
        .into_response()
}

async fn kit_map(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        super::kit::MAP,
    )
        .into_response()
}

async fn cards(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    match app.snap.read() {
        Ok(s) => reply(200, &json!({"version": s.version, "page": s.doc})),
        Err(_) => refuse(500, "page unavailable"),
    }
}

async fn status(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    match app.snap.read() {
        Ok(s) => reply(200, &super::status::public(&s.status)),
        Err(_) => refuse(500, "page unavailable"),
    }
}

async fn events(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    let rx = app.changed.subscribe();
    let stream = futures_util::stream::unfold((rx, true), |(mut rx, first)| async move {
        if !first && rx.changed().await.is_err() {
            return None;
        }
        let v = rx.borrow_and_update().clone();
        let ev = Event::default()
            .event("status")
            .data(json!({"version": v}).to_string());
        Some((Ok::<_, Infallible>(ev), (rx, false)))
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
        .into_response()
}

/// `GET /diff?todo=`: an open Merge card's diff at its pinned head, for an answerer.
async fn diff(State(app): State<Arc<App>>, uri: Uri, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    let todo = uri
        .query()
        .unwrap_or_default()
        .split('&')
        .find_map(|kv| kv.strip_prefix("todo="))
        .unwrap_or_default()
        .to_string();
    let r = tokio::task::spawn_blocking(move || {
        let ok = login_of(&h).is_some_and(|l| answerers(&app).contains(&l));
        if !ok {
            return (
                403,
                json!({"error": "this account may not answer from the page"}),
            );
        }
        merge::diff(&app, &todo)
    })
    .await;
    match r {
        Ok((status, body)) => reply(status, &body),
        Err(_) => refuse(500, "the diff failed"),
    }
}

/// Who the request says it is: the login tailscale serve puts in the header. Only a passkey
/// session proves it, since any process on this machine can send the header to 127.0.0.1.
fn login_of(h: &HeaderMap) -> Option<String> {
    hdr(h, LOGIN_HEADER)
        .filter(|l| !l.is_empty() && l.len() <= 200 && !l.chars().any(char::is_control))
        .map(str::to_string)
}

fn answerers(app: &App) -> Vec<String> {
    app.ctx
        .open_read_only()
        .ok()
        .and_then(|s| s.meta().ok())
        .and_then(|m| m.get("answerers").cloned())
        .and_then(|a| serde_json::from_value(a).ok())
        .unwrap_or_default()
}

async fn whoami(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    let r = tokio::task::spawn_blocking(move || {
        let now = clock::now_secs();
        let login = login_of(&h);
        let token = auth::cookie_token(hdr(&h, "cookie"));
        let session = app
            .auth
            .files
            .session_of(token.as_deref(), login.as_deref(), now);
        let can = login.as_ref().is_some_and(|l| answerers(&app).contains(l));
        let mine: Vec<Value> = app
            .auth
            .files
            .public_list()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| login.as_deref().is_some_and(|l| c["login"] == l))
            .collect();
        let github_login = login.as_deref().and_then(|l| {
            let meta = app.ctx.open_read_only().ok()?.meta().ok()?;
            super::actions::github_login(&meta, l)
        });
        let (first, code_pending) = app.auth.needs_code(now).unwrap_or((false, false));
        let more = security::who(&app, login.as_deref());
        let mut out = json!({
            "login": login,
            "can_answer": can,
            "github_login": github_login,
            "session": session.is_some(),
            "session_expires": session.as_ref().map(|s| clock::iso(s.expires)),
            "stepped_up_until": session.as_ref().and_then(|s| s.window_until(now, stepup_ttl(&app))).map(clock::iso),
            "csrf": session.as_ref().and(token.as_deref()).map(auth::csrf_for),
            "passkeys": mine,
            "first_enrollment": first,
            "enroll_code_pending": code_pending,
            "github": super::github_app::who(&app, login.as_deref(), session.as_ref().and(token.as_deref()), now),
            "each_time": stepup_ttl(&app).is_none(),
            "device": auth::device_name(hdr(&h, "user-agent").unwrap_or_default()),
        });
        if let (Some(o), Some(m)) = (out.as_object_mut(), more.as_object()) {
            o.extend(m.clone());
        }
        out
    })
    .await;
    match r {
        Ok(v) => reply(200, &v),
        Err(_) => refuse(500, "whoami failed"),
    }
}

/// Every POST: the page's own host, JSON with the page's header (a custom header forces a CORS
/// preflight, which is never answered), same-origin by Sec-Fetch-Site and Origin, and a login
/// that is an answerer. Actions also need a live passkey session and its CSRF token.
async fn post_route(
    State(app): State<Arc<App>>,
    method: Method,
    uri: Uri,
    h: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    let r = tokio::task::spawn_blocking(move || handle(&app, &method, &path, &h, &body)).await;
    match r {
        Ok(resp) => resp,
        Err(_) => refuse(500, "the action failed"),
    }
}

fn same_origin(site: &Site, h: &HeaderMap) -> bool {
    let fetch = hdr(h, "sec-fetch-site");
    let origin = hdr(h, "origin");
    if fetch.is_none() && origin.is_none() {
        return false;
    }
    fetch.is_none_or(|f| f == "same-origin")
        && origin.is_none_or(|o| o.trim_end_matches('/') == site.origin_text())
}

fn handle(app: &App, method: &Method, path: &str, h: &HeaderMap, body: &[u8]) -> Response {
    if method != Method::POST {
        return refuse(405, "method not allowed");
    }
    let Some(site) = site_of(app, hdr(h, "host")) else {
        return refuse(403, "not this page's address");
    };
    let json_type = hdr(h, "content-type").is_some_and(|c| {
        c.split(';')
            .next()
            .is_some_and(|t| t.trim() == "application/json")
    });
    if hdr(h, "x-podio") != Some("1") || !json_type {
        return refuse(400, "bad request");
    }
    if !same_origin(&site, h) {
        return refuse(403, "cross-origin request refused");
    }
    let Ok(body) = serde_json::from_slice::<Value>(if body.is_empty() { b"{}" } else { body })
    else {
        return refuse(400, "bad request");
    };
    if !body.is_object() {
        return refuse(400, "bad request");
    }
    // The page signs what it accepts in canonical form, which takes whole numbers only.
    if podio_contracts::jcs::integers_only(&body).is_err() {
        return refuse(400, "bad request: numbers must be whole");
    }
    let card = if ACTIONS.contains(&path) {
        match super::tabs::own_card(app, &body) {
            Ok(c) => c,
            Err(why) => return refuse(409, why),
        }
    } else {
        None
    };
    let now = clock::now_secs();
    let token = auth::cookie_token(hdr(h, "cookie"));
    if path == "/auth/logout" {
        if let Some(t) = &token {
            super::github_app::session_ended(app, t);
        }
        return match app.auth.files.end_session(token.as_deref()) {
            Ok(()) => cookie_reply(&json!({"session": false}), &auth::set_cookie("", 0)),
            Err(e) => refuse(500, &e.0),
        };
    }
    let Some(login) = login_of(h) else {
        return refuse(403, "sign-in works only through the page's tailnet address");
    };
    if !answerers(app).contains(&login) {
        return refuse(403, "this account may not act from the page");
    }
    let session = app
        .auth
        .files
        .session_of(token.as_deref(), Some(&login), now);
    if let Some(r) = auth_route(app, path, &site, &login, session.is_some(), &body, h, now) {
        return r;
    }
    let csrf_ok = |token: &str| {
        let sent = hdr(h, "x-podio-csrf").unwrap_or_default();
        auth::same(sent.as_bytes(), auth::csrf_for(token).as_bytes())
    };
    if path == auth::SECURITY_SET {
        let live = token.as_deref().filter(|_| session.is_some());
        if live.is_some_and(|t| !csrf_ok(t)) {
            return refuse(403, "the page's token is missing or stale; reload the page");
        }
        let mut body = body;
        let sent = body.as_object_mut().and_then(|o| o.remove("stepup"));
        let stepped = if sent.is_some() || security::needs_step_up(app, &body) {
            let Some(token) = live else {
                return reply(
                    401,
                    &json!({"error": "sign in with your passkey", "auth": "required"}),
                );
            };
            let target = auth::Target { path, body: &body };
            match step_up(app, sent, &site, &login, token, target, now, None, false) {
                Ok(s) => Some(s),
                Err(r) => return r,
            }
        } else {
            None
        };
        let signed = stepped.as_ref().and_then(|s| s.signed.as_ref());
        let env = match envelope::prepare(app, &site.origin_text(), &login, path, &body, signed) {
            Ok(e) => e,
            Err(e) => return refuse(500, &e),
        };
        let acting = broker::acting(env.clone());
        let (status, out) = security::set(app, &login, &body, live.is_some(), stepped.as_ref());
        eprintln!("podio serve: {path} by {login}: {status}");
        if status == 200 {
            envelope::record(app, &login, &env);
            app.rebuild(false);
        }
        drop(acting);
        return reply(status, &out);
    }
    if session.is_none()
        && security::sessionless(app, path)
        && !body.as_object().is_some_and(|o| o.contains_key("stepup"))
    {
        let env = match envelope::prepare(app, &site.origin_text(), &login, path, &body, None) {
            Ok(e) => e,
            Err(e) => return refuse(500, &e),
        };
        let acting = broker::acting(env.clone());
        let body = with_card(body, card);
        let (did, asked) = crate::records::github::asked_during(|| match path {
            "/answer" => actions::answer(app, &login, &body, None, "none"),
            _ => actions::todo(app, &login, &body, "none"),
        });
        let (status, out) = with_asked(did, asked);
        eprintln!("podio serve: {path} by {login} (no session): {status}");
        if matches!(status, 200 | 202) {
            envelope::record(app, &login, &env);
        }
        drop(acting);
        if matches!(status, 200 | 202 | 409) {
            app.rebuild(false);
        }
        return reply(status, &out);
    }
    let Some(token) = token.filter(|_| session.is_some()) else {
        return reply(
            401,
            &json!({"error": "sign in with your passkey", "auth": "required"}),
        );
    };
    if !csrf_ok(&token) {
        return refuse(403, "the page's token is missing or stale; reload the page");
    }
    if path == "/auth/stepup/options" {
        let target = body.get("path").and_then(Value::as_str).unwrap_or_default();
        let action = body.get("body").cloned().unwrap_or(Value::Null);
        return match app.auth.step_up_options(
            &site,
            &login,
            &token,
            auth::Target {
                path: target,
                body: &action,
            },
            &app.scope,
            &super::github_app::opened_by(app, &login, target, &action),
            now,
        ) {
            Ok((attempt, opts)) => {
                let mut out = json!({"attempt": attempt, "options": opts});
                if super::github_app::wants_prf(app, &login, target) {
                    out["prf"] = json!(super::github_app::prf_input());
                }
                reply(200, &out)
            }
            Err(e) => auth_failed(&e),
        };
    }
    let mut body = body;
    let mut sent = body.as_object_mut().and_then(|o| o.remove("stepup"));
    let prf = super::github_app::take_prf(sent.as_mut());
    if path == auth::REMOVE {
        let target = auth::Target { path, body: &body };
        let su = match step_up(app, sent, &site, &login, &token, target, now, None, false) {
            Ok(su) => su,
            Err(r) => return r,
        };
        return remove_passkey(app, &site, &login, &token, &su, &body);
    }
    if path.starts_with("/github/") {
        let before = super::github_app::Caller {
            site: &site,
            login: &login,
            session: &token,
            step_up: None,
            prf: None,
            now,
        };
        let asks = auth::GITHUB_STEP_UP.contains(&path)
            && !(sent.is_none() && super::github_app::confirmed(app, path, &body, &before));
        let stepped = if asks {
            let target = auth::Target { path, body: &body };
            match step_up(app, sent, &site, &login, &token, target, now, None, false) {
                Ok(s) => Some(s),
                Err(r) => return r,
            }
        } else {
            None
        };
        if let Some(su) = &stepped {
            if let Err(e) = app.auth.files.set_prf(&su.credential, prf.is_some()) {
                eprintln!("podio serve: can't record whether the passkey gives PRF output: {e}");
            }
        }
        let caller = super::github_app::Caller {
            site: &site,
            login: &login,
            session: &token,
            step_up: stepped.as_ref(),
            prf: prf.as_ref(),
            now,
        };
        let (status, out) = super::github_app::route(app, path, &body, &caller);
        eprintln!("podio serve: {path} by {login}: {status}");
        return reply(status, &out);
    }
    let stepped = if auth::needs_step_up(path) || (path == "/answer" && sent.is_some()) {
        let target = auth::Target { path, body: &body };
        // An override, an approval over changes requested and a batch approval never ride the window, nor open one; nor
        // does any action of a page served through the broker, which writes only what the
        // person's passkey signed (spec/page.md, The broker).
        let window = session.as_ref().filter(|_| {
            !(broker::enabled()
                || path == "/approve-batch"
                || matches!(path, "/merge" | "/approve-merge" | "/approve")
                    && merge::overrides(&body)
                || path == "/approve" && says_over_changes(app, &body))
        });
        // One that runs as the person on GitHub rides it only while this process holds the key.
        let rides = !super::github_app::acts_as_person(app, &login, path)
            || super::github_app::is_unlocked(app, &token, &login, now);
        match step_up(app, sent, &site, &login, &token, target, now, window, rides) {
            Ok(s) => Some(s),
            Err(r) => return r,
        }
    } else if path == "/answer" && !broker::enabled() {
        session
            .as_ref()
            .and_then(|s| s.window(now, stepup_ttl(app)))
    } else {
        None
    };
    let signed = stepped.as_ref().and_then(|s| s.signed.as_ref());
    let env = match envelope::prepare(app, &site.origin_text(), &login, path, &body, signed) {
        Ok(e) => e,
        Err(e) => return refuse(500, &e),
    };
    let acting = broker::acting(env.clone());
    let body = with_card(body, card);
    let act = || match (path, &stepped) {
        ("/answer", su) => actions::answer(app, &login, &body, su.as_ref(), "passkey"),
        ("/todo", _) => actions::todo(app, &login, &body, "passkey"),
        ("/accept", Some(su)) => actions::accept(app, &login, &body, su),
        ("/apply", Some(su)) => actions::apply(app, &login, &body, su),
        ("/approve", Some(su)) if body.get("todo").is_some() => {
            merge::approve_todo(app, &login, &body, su)
        }
        ("/approve", Some(su)) => actions::approve(app, &login, &body, su),
        ("/merge", Some(su)) => merge::merge(app, &login, &body, su),
        ("/approve-merge", Some(su)) => merge::approve_merge(app, &login, &body, su),
        ("/merge-batch", Some(su)) => merge::merge_batch(app, &login, &body, su),
        ("/approve-batch", Some(su)) => merge::approve_batch(app, &login, &body, su),
        ("/gate", _) => gates::gate(app, &login, &body),
        _ => (404, json!({"error": "not found"})),
    };
    let caller = super::github_app::Caller {
        site: &site,
        login: &login,
        session: &token,
        step_up: stepped.as_ref(),
        prf: prf.as_ref(),
        now,
    };
    let (did, asked) =
        crate::records::github::asked_during(|| super::github_app::acting(app, path, &caller, act));
    let (status, out) = with_asked(did, asked);
    eprintln!("podio serve: {path} by {login}: {status}");
    // An action that failed after its approval was posted still acted for the person.
    let acted = matches!(status, 200 | 202) || out["approved"].is_string();
    if acted {
        envelope::record(app, &login, &env);
    }
    drop(acting);
    if acted || status == 409 {
        app.rebuild(matches!(
            path,
            "/approve" | "/merge" | "/approve-merge" | "/merge-batch" | "/approve-batch" | "/gate"
        ));
    }
    reply(status, &out)
}

/// A refused or failed action, with whether GitHub may have been asked to change anything before it
/// stopped (`github_asked`), which its error alone doesn't say.
fn with_asked((status, mut out): (u16, Value), asked: bool) -> (u16, Value) {
    if status >= 400 {
        if let Some(o) = out.as_object_mut() {
            o.insert("github_asked".into(), json!(asked));
        }
    }
    (status, out)
}

/// Whether the gate card this approval names shows changes requested. Its button's words say so, and
/// its body has nothing more to say; the action checks the card itself.
fn says_over_changes(app: &App, body: &Value) -> bool {
    app.snap.read().is_ok_and(|s| {
        let cards = s.doc["cards"].as_array().into_iter().flatten();
        let mut mine = cards.filter(|c| c["subject"] == body["subject"]);
        mine.any(super::merge_html::over_changes)
    })
}

/// The paths that act on a card; on a page of several scopes each must name a card of its tab.
const ACTIONS: [&str; 10] = [
    "/answer",
    "/todo",
    "/accept",
    "/apply",
    "/approve",
    "/merge",
    "/approve-merge",
    "/merge-batch",
    "/approve-batch",
    "/gate",
];

/// The action as its scope's handlers take it: the tab's card id without its scope mark.
fn with_card(mut body: Value, card: Option<String>) -> Value {
    if let (Some(c), Some(o)) = (card, body.as_object_mut()) {
        o.insert("card".into(), Value::String(c));
    }
    body
}

/// The step-up window `page.stepup_ttl` sets, in seconds; None for `always`.
pub(super) fn stepup_ttl(app: &App) -> Option<i64> {
    let meta = app.ctx.open_read_only().ok()?.meta().ok()?;
    let r = crate::settings::resolve("page.stepup_ttl", None, &meta).ok()?;
    if r.invalid {
        return None;
    }
    match crate::settings::duration(&r.value, false)? {
        crate::settings::Span::Secs(n) => Some(i64::try_from(n).ok()?.min(MAX_SESSION_TTL)),
        crate::settings::Span::Never => None,
    }
}

/// Checks the `stepup` sent with an action against that exact action; the 401 to answer if it
/// is missing or doesn't check out. With `session`, an action sent without one rides the
/// session's live step-up window if it `rides`, and a fresh step-up opens that window.
#[expect(
    clippy::too_many_arguments,
    reason = "the route's request parts, each checked by the caller"
)]
fn step_up(
    app: &App,
    sent: Option<Value>,
    site: &Site,
    login: &str,
    token: &str,
    target: auth::Target<'_>,
    now: i64,
    session: Option<&auth::Session>,
    rides: bool,
) -> Result<auth::StepUp, Response> {
    let sent = sent.and_then(|v| serde_json::from_value::<auth::StepUpBody>(v).ok());
    let tried = sent.is_some();
    let ttl = session.and(stepup_ttl(app));
    let checked = match sent {
        Some(su) => app
            .auth
            .step_up(&su, site, login, token, target, now)
            .map_err(|e| e.0),
        None => match session.filter(|_| rides).and_then(|s| s.window(now, ttl)) {
            Some(w) => return Ok(w),
            None => Err("confirm this with your passkey".into()),
        },
    };
    if let (Ok(su), Some(ttl)) = (&checked, ttl) {
        if let Err(e) = app
            .auth
            .files
            .open_window(token, login, &su.credential, now, ttl)
        {
            eprintln!("podio serve: can't open the step-up window: {e}");
        }
    }
    checked.map_err(|why| {
        // The page posts each action unsigned first, so a missing step-up is routine.
        if tried {
            eprintln!("podio serve: {} by {login}: 401 step-up", target.path);
        }
        let (status, out) = actions::step_up_required(why);
        reply(status, &out)
    })
}

fn cookie_reply(body: &Value, cookie: &str) -> Response {
    let mut r = reply(200, body);
    if let Ok(v) = HeaderValue::from_str(cookie) {
        r.headers_mut().insert(header::SET_COOKIE, v);
    }
    r
}

fn auth_failed(e: &auth::AuthError) -> Response {
    reply(403, &json!({"error": e.0, "auth": "failed"}))
}

#[expect(
    clippy::too_many_arguments,
    reason = "the route's request parts, each checked by the caller"
)]
fn auth_route(
    app: &App,
    path: &str,
    site: &Site,
    login: &str,
    has_session: bool,
    body: &Value,
    h: &HeaderMap,
    now: i64,
) -> Option<Response> {
    let a = &app.auth;
    Some(match path {
        "/auth/register/options" => match a.register_options(
            site,
            login,
            has_session,
            hdr(h, "user-agent").is_some_and(|u| u.contains("Android")),
            now,
        ) {
            Ok((attempt, opts)) => reply(200, &json!({"attempt": attempt, "options": opts})),
            Err(e) => auth_failed(&e),
        },
        "/auth/register" => {
            let Ok(b) = serde_json::from_value::<auth::RegisterBody>(body.clone()) else {
                return Some(refuse(400, "expected {attempt, credential, label?, code?}"));
            };
            let ua = hdr(h, "user-agent").unwrap_or_default();
            match a.register(&b, site, login, has_session, ua, now) {
                Ok(reg) => {
                    super::announce_passkey(&app.ctx, &reg.cred, Some(login), "page.passkey_added");
                    if let Err(e) =
                        super::publish_keys(&a.files, Some(&app.page_key), &app.public_dir)
                    {
                        eprintln!("podio serve: can't publish the passkeys: {e}");
                    }
                    security::passkey_added(app, login, reg.first);
                    reply(
                        200,
                        &json!({"registered": auth::short(&reg.cred.id), "label": reg.cred.label, "first": reg.first, "prf": reg.cred.prf}),
                    )
                }
                Err(e) => auth_failed(&e),
            }
        }
        "/auth/login/options" => match a.login_options(site, login) {
            Ok((attempt, opts)) => {
                let mut out = json!({"attempt": attempt, "options": opts});
                if super::github_app::sign_in_unlocks(app, login) {
                    out["prf"] = json!(super::github_app::prf_input());
                }
                reply(200, &out)
            }
            Err(e) => auth_failed(&e),
        },
        "/auth/login" => {
            let mut body = body.clone();
            let prf = super::github_app::take_prf(Some(&mut body));
            let Ok(b) = serde_json::from_value::<auth::LoginBody>(body) else {
                return Some(refuse(400, "expected {attempt, credential}"));
            };
            let ttl = app
                .ctx
                .open_read_only()
                .ok()
                .and_then(|s| s.meta().ok())
                .map_or(DEFAULT_SESSION_TTL, |m| {
                    super::secs(&m, "page.session_ttl", DEFAULT_SESSION_TTL)
                })
                .min(MAX_SESSION_TTL);
            match a.login(&b, site, login, now, ttl, stepup_ttl(app)) {
                Ok((token, expires, passkey)) => {
                    super::github_app::unlock_at_sign_in(
                        app,
                        &token,
                        login,
                        &passkey,
                        prf.as_ref(),
                        now,
                    );
                    cookie_reply(
                        &json!({"session": true, "session_expires": clock::iso(expires), "csrf": auth::csrf_for(&token)}),
                        &auth::set_cookie(&token, expires - now),
                    )
                }
                Err(e) => auth_failed(&e),
            }
        }
        _ => return None,
    })
}

/// Removes one of the login's passkeys, once a passkey has confirmed it. One that opens the GitHub
/// sign-in goes only when the request says so, since the sign-in goes with it.
fn remove_passkey(
    app: &App,
    site: &Site,
    login: &str,
    token: &str,
    su: &auth::StepUp,
    body: &Value,
) -> Response {
    let a = &app.auth;
    let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
    let creds = a.files.credentials().unwrap_or_default();
    let Some(cred) = creds
        .iter()
        .find(|c| c.login == login && (c.id == id || (id.len() >= 6 && c.id.starts_with(id))))
    else {
        return refuse(403, "that passkey isn't yours");
    };
    if super::github_app::alone_opens(&a.files, &auth::short(&cred.id))
        && body.get("github") != Some(&Value::Bool(true))
    {
        return refuse(
            409,
            "this passkey unlocks your GitHub sign-in: removing it means setting that up again",
        );
    }
    if su.credential != auth::short(&cred.id) {
        if let Err(e) = a.files.rebind_session(token, &su.credential) {
            return refuse(500, &e.0);
        }
    }
    match a.files.remove(id, Some(&site.rp_id)) {
        Ok(gone) => {
            super::announce_passkey(&app.ctx, &gone, Some(login), "page.passkey_removed");
            if let Err(e) = super::publish_keys(&a.files, Some(&app.page_key), &app.public_dir) {
                eprintln!("podio serve: can't publish the passkeys: {e}");
            }
            security::passkey_removed(app, login);
            super::github_app::passkey_removed(&a.files, &auth::short(&gone.id));
            super::github_app::relock(app, clock::now_secs());
            reply(200, &json!({"removed": auth::short(&gone.id)}))
        }
        Err(e) => auth_failed(&e),
    }
}
