//! The Merge card's Request <gate> and Skip <gate> buttons, on podio's gates (`podio gate`).

use podio_state::{Actor, Reads, State};
use serde_json::{json, Value};

use super::actions::{card_named, github_login, id_of, no, now_seen, writing, Outcome};
use super::{merge, App};
use crate::records::common::{py_str, text};
use crate::records::gate;
use crate::records::page::{Prs, Seen};

/// `POST /gate {todo, gate, action: request|skip, head, card}`.
pub(super) fn gate(app: &App, login: &str, body: &Value) -> Outcome {
    let Some(id) = id_of(body, "todo") else {
        return no(404, "no such task");
    };
    let st = match merge::read(app) {
        Ok(s) => s,
        Err(o) => return o,
    };
    let mt = match merge::merge_todo(&st, &id) {
        Ok(m) => m,
        Err(o) => return o,
    };
    if text(body, "head") != Some(mt.head.as_str()) {
        return no(409, "the card is for another head; reload the page");
    }
    let Some(name) = text(body, "gate").filter(|n| gate::valid_name(n)) else {
        return no(400, "bad gate name");
    };
    let card = match card_named(body) {
        Ok(c) => c,
        Err(o) => return o,
    };
    let shown = |now: &Seen<'_>| merge::card_in(app, now, &id, &card, Prs::Open);
    let still = |st: &State, reads: Reads<'_>| {
        writing(st, reads, shown).map_err(|(_, o)| py_str(o.get("error")))
    };
    if let Err(o) = now_seen(app, shown) {
        return o;
    }
    let gh_user = github_login(&st.meta, login);
    // Only central and kits write PR records; the clicker is named in the entry and its event.
    let actor = Actor::Kit("page".into());
    let (status, mut out) = match text(body, "action") {
        Some("request") => gate::request(
            &app.ctx,
            &actor,
            &mt.url,
            &mt.head,
            name,
            gh_user.as_deref(),
            &still,
        ),
        Some("skip") => gate::skip_from_page(
            &app.ctx,
            &actor,
            &mt.url,
            &mt.head,
            name,
            gh_user.as_deref().unwrap_or(login),
            &still,
        ),
        _ => return no(400, "action must be request or skip"),
    };
    // A broker's refusal, once something the card was made from changed under the write.
    let conflict = py_str(out.get("error"));
    if status == 409 && conflict.contains("conflict: ") {
        out["error"] = json!(format!("{conflict}; reload the page"));
    }
    if status == 200 {
        if let Err(e) = merge::refresh_gates(app, &id, &mt.url, &mt.head) {
            out["warning"] = json!(format!(
                "recorded, but the card's gates weren't refreshed: {e}"
            ));
        }
    }
    (status, out)
}
