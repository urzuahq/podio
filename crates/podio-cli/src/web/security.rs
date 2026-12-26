//! The page's security settings: `POST /security/set` and the settings panel's values, and
//! `page_auth`, which lets answer and todo run without a passkey session when it is off.

use podio_state::Actor;
use serde_json::{json, Value};

use super::actions::{github_login, step_up_required, Outcome};
use super::auth::{StepUp, STEP_UP_AUTH};
use super::App;
use crate::machine::security::{self, Change, NotSet, Shown};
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

/// Whether this `/security/set` body needs a passkey step-up: a setting that names a command the
/// server runs, and any other change that loosens protection while a passkey exists.
pub(super) fn needs_step_up(app: &App, body: &Value) -> bool {
    let key = text(body, "key").unwrap_or_default();
    if key.starts_with(security::ALLOW_PREFIX) {
        return super::allow::saves(body);
    }
    security::COMMANDS.contains(&key) || {
        let value = body.get("value").cloned().unwrap_or(Value::Null);
        security::page_loosens(key, &value, scope_of(app, body))
    }
}

fn scope_of<'a>(app: &'a App, body: &Value) -> Option<&'a str> {
    (body.get("scope_only") == Some(&Value::Bool(true))).then_some(app.scope.as_str())
}

/// What helps after a refused change. A page that names the value it showed brings its row up to
/// date by itself; one from before an upgrade doesn't.
fn what_next(body: &Value, shown: &str) -> &'static str {
    if body.get(shown).is_some() {
        "look at it again, then change it if you still want to"
    } else {
        "reload the page"
    }
}

/// `POST /security/set {key, value, from, from_machine?, scope_only?}`, where `from` is the value the
/// page showed, which must still be it. So must `from_machine`, the machine's value beside it, when
/// a machine-wide change goes past the scope's own. A body without `from`, as a page opened before an upgrade sends it, gets
/// the same 409 as a stale one, since a reload is what helps; `/whoami` gives the page a value for
/// every setting, its default when none is stored. The caller has checked the step-up
/// `needs_step_up` asks for, and `stepped` is it. Without one nothing may loosen.
pub(super) fn set(
    app: &App,
    login: &str,
    body: &Value,
    has_session: bool,
    stepped: Option<&StepUp>,
) -> Outcome {
    let key = text(body, "key").unwrap_or_default();
    if key.starts_with(security::ALLOW_PREFIX) {
        return super::allow::set(app, login, body, has_session, stepped);
    }
    if security::COMMANDS.contains(&key) && stepped.is_none() {
        return step_up_required(format!(
            "{key} names a command the server runs; confirm the change with your passkey"
        ));
    }
    let scope = scope_of(app, body);
    let value = body.get("value").cloned().unwrap_or(Value::Null);
    let shown = Shown {
        scope: &app.scope,
        value: body.get("from"),
        machine: body.get("from_machine"),
    };
    let set = security::set_from_page(key, &value, scope, stepped.is_some(), &shown);
    let (old, new) = match set {
        Ok(c) => c,
        Err(NotSet::Refused(e)) => return (403, json!({"error": e, "auth": "failed"})),
        Err(NotSet::Changed(now)) => {
            let next = what_next(body, "from");
            let error = format!("{key} is {now} now, not what the page showed; {next}");
            return (409, json!({"error": error, "now": now}));
        }
        Err(NotSet::ChangedBeneath(now)) => {
            let next = what_next(body, "from_machine");
            let error = format!(
                "{key} is {now} now for the whole machine, not what the page showed; {next}"
            );
            return (409, json!({"error": error, "now": now}));
        }
    };
    let auth = match (stepped, has_session) {
        (Some(_), _) => STEP_UP_AUTH,
        (None, true) => "passkey",
        (None, false) => "none",
    };
    if old != new {
        let change = Change {
            key,
            old: &old,
            new: &new,
            scope,
            via: "page",
            auth,
            passkey: stepped.map(|s| s.credential.as_str()),
        };
        security::log_as(&app.ctx, &Actor::User(login.to_string()), &change);
        if matches!(key, "github_reads" | "github_read_token_cmd") {
            crate::records::github::forget_read_token();
        }
    }
    (
        200,
        json!({"key": key, "from": old, "to": new, "scope": scope.unwrap_or("machine"), "auth": auth}),
    )
}

/// What `/whoami` adds for the settings panel and the auth banner.
pub(super) fn who(app: &App, login: Option<&str>) -> Value {
    let scope = Some(app.scope.as_str());
    let meta = app
        .ctx
        .open_read_only()
        .ok()
        .and_then(|s| s.meta().ok())
        .unwrap_or_default();
    let gh = login.and_then(|l| github_login(&meta, l));
    let page_auth = security::page_auth(scope);
    json!({
        "github_login": gh,
        "page_auth": page_auth,
        "auth_required": page_auth == "passkey",
        "security": security::effective(scope),
        "security_machine": security::hidden(&app.scope),
        "allow_rules": super::allow::listed(app),
        "notify_tool_offered": crate::records::notify::offered(&meta, &app.scope).and_then(Result::ok),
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
        passkey: None,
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
