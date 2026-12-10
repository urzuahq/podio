//! The page's security settings: `POST /security/set` and the settings panel's values, and
//! `page_auth`, which lets answer and todo run without a passkey session when it is off.

use podio_state::Actor;
use serde_json::{json, Value};

use super::actions::{github_login, Outcome};
use super::App;
use crate::machine::security::{self, Change};
use crate::records::common::text;

/// The routes `page_auth` may leave open without a session; every other action needs one.
const OPEN_WHEN_OFF: [&str; 2] = ["/answer", "/todo"];

/// Whether `path` runs without a passkey session: answer and todo, while `page_auth` is off or
/// leaves the route out of `page_auth_actions`.
pub(super) fn sessionless(app: &App, path: &str) -> bool {
    if !OPEN_WHEN_OFF.contains(&path) {
        return false;
    }
    let scope = Some(app.scope.as_str());
    if security::page_auth(scope) != "passkey" {
        return true;
    }
    let route = path.trim_start_matches('/');
    !security::setting("page_auth_actions", scope)
        .as_array()
        .is_some_and(|a| a.iter().any(|x| x == route))
}

/// `POST /security/set {key, value, scope_only?}`. Loosening a setting while a passkey exists
/// needs a passkey session; so does `github_read_token_cmd`, a command the server runs.
pub(super) fn set(app: &App, login: &str, body: &Value, has_session: bool) -> Outcome {
    let key = text(body, "key").unwrap_or_default();
    if key == "github_read_token_cmd" && !has_session {
        return (
            401,
            json!({"error": "github_read_token_cmd names a command the server runs; sign in with your passkey to change it", "auth": "required"}),
        );
    }
    let scope = (body.get("scope_only") == Some(&Value::Bool(true))).then_some(app.scope.as_str());
    let value = body.get("value").cloned().unwrap_or(Value::Null);
    let (old, new) = match security::set_from_page(key, &value, scope, has_session) {
        Ok(c) => c,
        Err(e) => return (403, json!({"error": e, "auth": "failed"})),
    };
    if old != new {
        let change = Change {
            key,
            old: &old,
            new: &new,
            scope,
            via: "page",
            auth: if has_session { "passkey" } else { "none" },
        };
        security::log_as(&app.ctx, &Actor::User(login.to_string()), &change);
    }
    (
        200,
        json!({"key": key, "from": old, "to": new, "scope": scope.unwrap_or("machine")}),
    )
}

/// What `/whoami` adds for the settings panel and the auth banner.
pub(super) fn who(app: &App, login: Option<&str>) -> Value {
    let scope = Some(app.scope.as_str());
    let gh = login.and_then(|l| {
        app.ctx
            .open_read_only()
            .ok()
            .and_then(|s| s.read().ok())
            .and_then(|st| github_login(&st, l))
    });
    let page_auth = security::page_auth(scope);
    json!({
        "github_login": gh,
        "page_auth": page_auth,
        "auth_required": page_auth == "passkey",
        "security": security::effective(scope),
    })
}

fn log_page_auth(app: &App, login: &str, old: &Value, new: &str) {
    let new = json!(new);
    let change = Change {
        key: "page_auth",
        old,
        new: &new,
        scope: None,
        via: "page",
        auth: "passkey",
    };
    security::log_as(&app.ctx, &Actor::User(login.to_string()), &change);
}

/// The first passkey turns `page_auth` on for the machine.
pub(super) fn passkey_added(app: &App, login: &str, first: bool) {
    if !first {
        return;
    }
    match security::turn_page_auth("passkey") {
        Ok(Some(old)) => log_page_auth(app, login, &old, "passkey"),
        Ok(None) => {}
        Err(e) => eprintln!("podio serve: can't turn page_auth on: {e}"),
    }
}

/// Removing the last passkey turns `page_auth` off, since nothing can sign in.
pub(super) fn passkey_removed(app: &App, login: &str) {
    if app.auth.files.credentials().is_ok_and(|c| !c.is_empty()) {
        return;
    }
    match security::turn_page_auth("off") {
        Ok(Some(old)) => log_page_auth(app, login, &old, "off"),
        Ok(None) => {}
        Err(e) => eprintln!("podio serve: can't turn page_auth off: {e}"),
    }
}
