//! The page as the scope's one sender of notifications: once the person turned their notification tool on
//! (`notify_tool`), new items on the "For you" list gather for `notify.gather` and go out in one
//! run of it.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use podio_state::{Actor, State};
use serde_json::{json, Value};

use super::App;
use crate::records::github::{run_bounded_input, token_cmd_error};
use crate::records::notify;

const SEND_LIMIT: Duration = Duration::from_secs(30);
const TRIES: u8 = 3;

#[derive(Default)]
struct Outbox {
    /// When this server first saw each item not yet announced.
    seen: HashMap<String, Instant>,
    /// Entries whose command failed, and how often it was run.
    again: Vec<(Value, u8)>,
}

/// What a tool reads on stdin.
fn message(scope: &str, e: &Value) -> Value {
    json!({
        "scope": scope,
        "title": e["title"],
        "message": e["message"],
        "link": e["link"],
        "urgency": e["urgency"],
    })
}

fn run(program: &Path, named: &Path, scope: &str, e: &Value) -> Result<(), String> {
    let mut cmd = Command::new(program);
    crate::proof::tool_env(&mut cmd);
    let input = message(scope, e).to_string().into_bytes();
    let (ok, out, err) = run_bounded_input(cmd, SEND_LIMIT, Some(input));
    if ok {
        return Ok(());
    }
    let why = token_cmd_error(&out, &err);
    let name = named.display();
    Err(if why.is_empty() {
        format!("{name} failed and said nothing")
    } else {
        format!("{name} failed: {why}")
    })
}

fn edit<T>(app: &App, f: impl FnOnce(&mut State) -> T) -> Result<T, String> {
    app.ctx.open().and_then(|mut s| {
        s.edit(&Actor::Kit("page".into()), |st| Ok(f(st)))
            .map_err(|e: podio_state::Error| e.to_string())
    })
}

fn log(app: &App, kind: &str, payload: &Value) {
    let logged = app.ctx.open().and_then(|s| {
        s.append_event(
            &Actor::Kit("page".into()),
            kind,
            payload["key"].as_str(),
            payload,
        )
        .map_err(|e| e.to_string())
    });
    if let Err(e) = logged {
        eprintln!("podio serve: can't log {kind}: {e}");
    }
}

impl Outbox {
    /// Whether the oldest unannounced item has gathered long enough. The first look at a scope only
    /// records what is there, so it is due at once.
    fn due(&mut self, st: &State, now: Instant) -> bool {
        let Some(fresh) = notify::unannounced(st) else {
            return true;
        };
        self.seen.retain(|k, _| fresh.contains(k));
        for k in fresh {
            self.seen.entry(k).or_insert(now);
        }
        let gather = Duration::from_secs(u64::try_from(notify::gather(&st.meta)).unwrap_or(120));
        self.seen
            .values()
            .min()
            .is_some_and(|t| now.duration_since(*t) >= gather)
    }

    fn pass(&mut self, app: &App) -> Result<bool, String> {
        let Some(tool) = notify::turned_on(&app.scope) else {
            *self = Outbox::default();
            return Ok(false);
        };
        // Nothing is claimed while it can't run, so what gathers goes out once it can.
        let Ok(program) = tool.copy() else {
            return Ok(false);
        };
        let st = app
            .ctx
            .open_read_only()
            .and_then(|s| s.read().map_err(|e| e.to_string()))?;
        let due = self.due(&st, Instant::now());
        let mut out = std::mem::take(&mut self.again);
        if due || notify::has_queued(&st) {
            let link = notify::page_url(&app.ctx);
            let claimed = edit(app, |st| {
                let mut es = notify::take_queued(st);
                if due {
                    es.extend(notify::pending(st, link.as_deref()));
                }
                es
            });
            match claimed {
                Ok(es) => out.extend(es.into_iter().map(|e| (e, 0))),
                Err(e) => {
                    self.again = out;
                    return Err(e);
                }
            }
            if due {
                self.seen.clear();
            }
        }
        let any = !out.is_empty();
        for (e, tried) in out {
            let mut payload = notify::emitted(&e);
            match run(&program, tool.path(), &app.scope, &e) {
                Ok(()) => log(app, "notify.emitted", &payload),
                Err(_) if tried + 1 < TRIES => self.again.push((e, tried + 1)),
                Err(why) => {
                    payload["error"] = json!(why);
                    log(app, "notify.failed", &payload);
                }
            }
        }
        Ok(any)
    }
}

/// How often the page looks, in seconds: `PODIO_NOTIFY_EVERY`, else 15.
fn every() -> u64 {
    std::env::var("PODIO_NOTIFY_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(15)
}

/// Sends for as long as the server runs, whenever a tool is turned on.
pub(super) fn watch(app: &Arc<App>) {
    let app = Arc::clone(app);
    std::thread::spawn(move || {
        let mut outbox = Outbox::default();
        loop {
            std::thread::sleep(Duration::from_secs(every()));
            match outbox.pass(&app) {
                Ok(true) => app.rebuild(true),
                Ok(false) => {}
                Err(e) => eprintln!("podio serve: can't send notifications: {e}"),
            }
        }
    });
}
