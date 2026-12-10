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
use super::{envelope, render, App};
use crate::records::clock;

const BODY_LIMIT: usize = 16 * 1024;
const LOGIN_HEADER: &str = "tailscale-user-login";
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub(super) fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/page.css", get(css))
        .route("/page.js", get(js))
        .route("/cards.json", get(cards))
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
        .route("/approve", post(post_route))
        .fallback(not_found)
        .layer(axum::middleware::map_response(harden))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(app)
}

async fn harden(mut r: Response) -> Response {
    let h = r.headers_mut();
    for (k, v) in [
        ("content-security-policy", CSP),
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

fn reply(status: u16, body: &Value) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (
        code,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn refuse(status: u16, message: &str) -> Response {
    reply(status, &json!({"error": message}))
}

async fn not_found() -> Response {
    refuse(404, "not found")
}

fn hdr<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

/// The site a Host header names: one of the configured origins, else (with none configured) a
/// `*.ts.net` name on https. None for anything else, including a DNS-rebound name.
pub(super) fn site_of(app: &App, host: Option<&str>) -> Option<Site> {
    let host = host?.to_ascii_lowercase();
    if host.is_empty() || host.len() > 255 || host.contains(['/', '@', '\\', ' ', '[']) {
        return None;
    }
    if !app.origins.is_empty() {
        return app
            .origins
            .iter()
            .find(|s| authority(&s.origin) == host)
            .cloned();
    }
    let (name, port) = host.split_once(':').unwrap_or((&host, ""));
    let name_ok = name.ends_with(".ts.net")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    if !name_ok || !port.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let origin = if port.is_empty() || port == "443" {
        format!("https://{name}")
    } else {
        format!("https://{name}:{port}")
    };
    Some(Site {
        rp_id: name.to_string(),
        origin: webauthn_rs::prelude::Url::parse(&origin).ok()?,
    })
}

fn authority(u: &webauthn_rs::prelude::Url) -> String {
    let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

/// Reads are open to this machine and the page's own hosts; anything else is refused.
fn readable(app: &App, h: &HeaderMap) -> bool {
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
            render::page(&app.scope, &s.doc, &s.version),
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

async fn cards(State(app): State<Arc<App>>, h: HeaderMap) -> Response {
    if !readable(&app, &h) {
        return refuse(403, "not this page's address");
    }
    match app.snap.read() {
        Ok(s) => reply(200, &json!({"version": s.version, "page": s.doc})),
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

/// Who the request says it is: the login tailscale serve puts in the header. Only a passkey
/// session proves it, since any process on this machine can send the header to 127.0.0.1.
fn login_of(h: &HeaderMap) -> Option<String> {
    hdr(h, LOGIN_HEADER)
        .filter(|l| !l.is_empty() && l.len() <= 200 && !l.chars().any(char::is_control))
        .map(str::to_string)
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
        let settings = app.settings();
        let can = login
            .as_ref()
            .is_some_and(|l| settings.answerers.contains(l));
        let mine: Vec<Value> = app
            .auth
            .files
            .public_list()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| login.as_deref().is_some_and(|l| c["login"] == l))
            .collect();
        let (first, code_pending) = app.auth.needs_code(now).unwrap_or((false, false));
        json!({
            "login": login,
            "can_answer": can,
            "session": session.is_some(),
            "session_expires": session.as_ref().map(|s| clock::iso(s.expires)),
            "csrf": session.as_ref().and(token.as_deref()).map(auth::csrf_for),
            "passkeys": mine,
            "first_enrollment": first,
            "enroll_code_pending": code_pending,
            "signing": settings.sign,
            "step_up": auth::step_up_paths(settings.sign),
        })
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
    let now = clock::now_secs();
    let token = auth::cookie_token(hdr(h, "cookie"));
    if path == "/auth/logout" {
        return match app.auth.files.end_session(token.as_deref()) {
            Ok(()) => cookie_reply(&json!({"session": false}), &auth::set_cookie("", 0)),
            Err(e) => refuse(500, &e.0),
        };
    }
    let Some(login) = login_of(h) else {
        return refuse(403, "sign-in works only through the page's tailnet address");
    };
    let settings = app.settings();
    if !settings.answerers.contains(&login) {
        return refuse(403, "this account may not act from the page");
    }
    let session = app
        .auth
        .files
        .session_of(token.as_deref(), Some(&login), now);
    let req = AuthReq {
        path,
        site: &site,
        login: &login,
        has_session: session.is_some(),
        session_ttl: settings.session_ttl,
    };
    if let Some(r) = auth_route(app, &req, &body, h, now) {
        return r;
    }
    let Some(token) = token.filter(|_| session.is_some()) else {
        return reply(
            401,
            &json!({"error": "sign in with your passkey", "auth": "required"}),
        );
    };
    let sent = hdr(h, "x-podio-csrf").unwrap_or_default();
    if !auth::same(sent.as_bytes(), auth::csrf_for(&token).as_bytes()) {
        return refuse(403, "the page's token is missing or stale; reload the page");
    }
    if path == "/auth/stepup/options" {
        let target = body.get("path").and_then(Value::as_str).unwrap_or_default();
        let action = body.get("body").cloned().unwrap_or(Value::Null);
        let env = match (settings.sign, envelope::kind_of(target)) {
            (false, _) => None,
            (true, Some(kind)) => match envelope::new(&app.scope, kind, &login, now, &action) {
                Ok(env) => Some(env),
                Err(e) => return refuse(400, &e),
            },
            (true, None) => {
                return auth_failed(&auth::AuthError("this action takes no step-up".into()))
            }
        };
        return match app.auth.step_up_options(
            &site,
            &login,
            &token,
            auth::Target {
                path: target,
                body: &action,
            },
            env,
        ) {
            Ok((attempt, opts)) => reply(200, &json!({"attempt": attempt, "options": opts})),
            Err(e) => auth_failed(&e),
        };
    }
    let Some(kind) = envelope::kind_of(path) else {
        return refuse(404, "not found");
    };
    let mut body = body;
    let stepped = if auth::needs_step_up(path, settings.sign) {
        let sent = body
            .as_object_mut()
            .and_then(|o| o.remove("stepup"))
            .and_then(|v| serde_json::from_value::<auth::StepUpBody>(v).ok());
        let checked = match sent {
            Some(su) => app
                .auth
                .step_up(
                    &su,
                    &site,
                    &login,
                    &token,
                    auth::Target { path, body: &body },
                    now,
                )
                .map_err(|e| e.0),
            None => Err("confirm this with your passkey".into()),
        };
        match checked {
            Ok(s) => Some(s),
            Err(why) => {
                eprintln!("podio serve: {path} by {login}: 401 step-up");
                return reply(401, &json!({"error": why, "auth": "step_up_required"}));
            }
        }
    } else {
        None
    };
    let env = if settings.sign {
        match sign(app, kind, &login, &body, stepped.as_ref(), now) {
            Ok(env) => Some(env),
            Err(r) => return r,
        }
    } else {
        None
    };
    let (status, out) = app.act(kind, &login, &body, stepped.as_ref(), env.as_ref());
    eprintln!("podio serve: {path} by {login}: {status}");
    if matches!(status, 200 | 202 | 409) {
        app.rebuild(path == "/approve");
    }
    reply(status, &out)
}

/// The action's envelope, signed by the page: the one the step-up's assertion is over, else new.
fn sign(
    app: &App,
    kind: &str,
    login: &str,
    body: &Value,
    stepped: Option<&auth::StepUp>,
    now: i64,
) -> Result<Value, Response> {
    let env = match stepped {
        Some(su) => su.envelope.clone().ok_or_else(|| {
            reply(
                401,
                &json!({"error": "the page now signs its actions: confirm again", "auth": "step_up_required"}),
            )
        })?,
        None => envelope::new(&app.scope, kind, login, now, body).map_err(|e| refuse(400, &e))?,
    };
    let mut env = env;
    let signed = app
        .auth
        .files
        .page_key()
        .map_err(|e| e.0)
        .and_then(|k| k.sign(&mut env));
    match signed {
        Ok(()) => Ok(env),
        Err(e) => {
            eprintln!("podio serve: can't sign {kind}: {e}");
            Err(refuse(500, "the page can't sign this action"))
        }
    }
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

/// The parts of a sign-in request the caller has already checked.
struct AuthReq<'a> {
    path: &'a str,
    site: &'a Site,
    login: &'a str,
    has_session: bool,
    session_ttl: i64,
}

fn auth_route(
    app: &App,
    req: &AuthReq<'_>,
    body: &Value,
    h: &HeaderMap,
    now: i64,
) -> Option<Response> {
    let &AuthReq {
        path,
        site,
        login,
        has_session,
        session_ttl: ttl,
    } = req;
    let a = &app.auth;
    Some(match path {
        "/auth/register/options" => match a.register_options(site, login, has_session, now) {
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
                    a.files.refresh_public();
                    app.announce_passkey(&reg.cred, login, "page.passkey_added");
                    reply(
                        200,
                        &json!({"registered": auth::short(&reg.cred.id), "label": reg.cred.label, "first": reg.first}),
                    )
                }
                Err(e) => auth_failed(&e),
            }
        }
        "/auth/login/options" => match a.login_options(site, login) {
            Ok((attempt, opts)) => reply(200, &json!({"attempt": attempt, "options": opts})),
            Err(e) => auth_failed(&e),
        },
        "/auth/login" => {
            let Ok(b) = serde_json::from_value::<auth::LoginBody>(body.clone()) else {
                return Some(refuse(400, "expected {attempt, credential}"));
            };
            match a.login(&b, site, login, now, ttl) {
                Ok((token, expires)) => cookie_reply(
                    &json!({"session": true, "session_expires": clock::iso(expires), "csrf": auth::csrf_for(&token)}),
                    &auth::set_cookie(&token, expires - now),
                ),
                Err(e) => auth_failed(&e),
            }
        }
        "/auth/passkey/remove" => {
            if !has_session {
                return Some(reply(
                    401,
                    &json!({"error": "sign in with your passkey", "auth": "required"}),
                ));
            }
            let sent = hdr(h, "x-podio-csrf").unwrap_or_default();
            let token = auth::cookie_token(hdr(h, "cookie")).unwrap_or_default();
            if !auth::same(sent.as_bytes(), auth::csrf_for(&token).as_bytes()) {
                return Some(refuse(
                    403,
                    "the page's token is missing or stale; reload the page",
                ));
            }
            let id = body.get("id").and_then(Value::as_str).unwrap_or_default();
            let mine = a.files.credentials().unwrap_or_default().iter().any(|c| {
                c.login == login && (c.id == id || (id.len() >= 6 && c.id.starts_with(id)))
            });
            if !mine {
                return Some(refuse(403, "that passkey isn't yours"));
            }
            match a.files.remove(id, true) {
                Ok(gone) => {
                    a.files.refresh_public();
                    app.announce_passkey(&gone, login, "page.passkey_removed");
                    reply(200, &json!({"removed": auth::short(&gone.id)}))
                }
                Err(e) => auth_failed(&e),
            }
        }
        _ => return None,
    })
}
