//! The page asks the repo's judge about every Apply card filed under `page.apply_judge` and,
//! on an allow with `mode: on`, applies it (`records::todo::judge_pending`). Only the page does:
//! as its own user, with its own clone and root-owned tools, so an agent can't choose a verdict.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use podio_state::Collection;
use serde_json::Value;

use super::App;
use crate::records::common::py_str;
use crate::records::derive::todo_open;

/// How often the page looks for Apply cards waiting on the judge.
const EVERY: Duration = Duration::from_secs(10);

/// The patches this page has put to the judge, by task and sha256. The page, not the store,
/// owns this: a card an agent sets back to pending is not judged again.
static ASKED: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);

/// The ids of open Apply cards waiting on the judge, and their patches' sha256.
fn waiting(app: &App) -> Vec<(String, String)> {
    let Ok(st) = super::merge::read(app) else {
        return Vec::new();
    };
    st.list(Collection::Todos)
        .iter()
        .filter(|t| todo_open(t) && t["apply"]["judge"]["kind"] == "pending")
        .map(|t| (py_str(t.get("id")), py_str(t["apply"].get("sha256"))))
        .collect()
}

/// Judges every waiting card once; whether any changed.
pub(super) fn judge_waiting(app: &App) -> bool {
    let mut ctx = app.ctx.clone();
    ctx.actor = Some("kit/apply-judge".into());
    let mut changed = false;
    for (id, sha) in waiting(app) {
        let first = ASKED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_or_insert_with(HashSet::new)
            .insert((format!("{}/{id}", app.scope), sha.clone()));
        if !first {
            continue;
        }
        match crate::records::todo::judge_pending(&ctx, &id, "page") {
            Ok(r) => changed |= r.get("judged").and_then(Value::as_bool) == Some(true),
            Err(e) => {
                // Nothing was stored, so the card is tried again on the next pass.
                ASKED
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get_or_insert_with(HashSet::new)
                    .remove(&(format!("{}/{id}", app.scope), sha));
                eprintln!("podio: judging todo {id}: {e}");
            }
        }
    }
    changed
}

pub(super) fn watch(app: &Arc<App>) {
    let app = Arc::clone(app);
    std::thread::spawn(move || loop {
        if judge_waiting(&app) {
            app.rebuild(true);
        }
        std::thread::sleep(EVERY);
    });
}
