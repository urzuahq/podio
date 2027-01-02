//! A PR's risk verdict as garita itself gives it at the PR's head, and which recorded ones count
//! (spec/state.md, Pull requests).

use podio_state::{Actor, Collection, State};
use serde_json::{json, Map, Value};

use super::common::{find, is_set, obj, text, Res};
use super::github::gh;
use crate::scope::Ctx;

const CONFIGS: [&str; 2] = [".garita/config.yaml", ".garita/config.yml"];

pub(crate) enum Answer {
    /// garita's `risk` object.
    Said(Value),
    /// The branch the PR goes into has no garita config.
    NoConfig,
    Unknown(String),
}

pub(crate) struct Asked {
    /// The PR's head on GitHub, when it could be read.
    pub head: Option<String>,
    /// Whether the PR goes into the default branch, whose policy no open PR can change.
    main: bool,
    pub answer: Answer,
}

/// What a caller says of a PR: it can only make the verdict stricter.
pub(crate) struct Claim {
    pub class: Option<String>,
    pub needs_person: bool,
}

/// Whether the verdict recorded on `pr` is for `head`: one for another head, or for none, says
/// nothing about it.
pub(crate) fn counts(pr: &Value, head: &str) -> bool {
    !head.is_empty() && text(&pr["garita"], "head") == Some(head)
}

/// The page, as the store names it in `garita.by`.
const PAGE: &str = "kit/page";

/// Whether the verdict recorded on `pr` is for `head` and the page's own. The store takes this `by`
/// from the page alone, and no command runs under a `kit/` name.
pub(crate) fn by_page(pr: &Value, head: &str) -> bool {
    counts(pr, head) && text(&pr["garita"], "by") == Some(PAGE)
}

/// The `garita` field for a `risk` object, at `head` when the verdict counts there.
pub(crate) fn field(risk: &Value, source: &str, head: Option<&str>) -> Value {
    let of = |k: &str| risk.get(k).cloned().unwrap_or(Value::Null);
    let mut v = json!({
        "source": source,
        "enforced": of("enforced"),
        "approvals": of("approvals"),
        "author_counts": of("author_counts"),
        "required": risk.get("required").and_then(Value::as_array).into_iter().flatten()
            .map(|c| c.get("check").cloned().unwrap_or(Value::Null)).collect::<Vec<_>>(),
    });
    if let Some(h) = head {
        v["head"] = json!(h);
    }
    v
}

fn api(path: &str) -> Result<Option<Value>, String> {
    let (ok, so, se) = gh(&["api", path]);
    if ok {
        return serde_json::from_str(&so)
            .map(Some)
            .map_err(|e| format!("GitHub's answer for {path} isn't JSON: {e}"));
    }
    if se.contains("(HTTP 404)") {
        Ok(None)
    } else {
        Err(format!("can't read {path}: {se}"))
    }
}

/// Runs garita on the PR's head against the branch it goes into, both as GitHub has them now.
pub(crate) fn ask(url: &str) -> Asked {
    let mut asked = Asked {
        head: None,
        main: false,
        answer: Answer::NoConfig,
    };
    if let Err(why) = ask_into(url, &mut asked) {
        asked.answer = Answer::Unknown(why);
    }
    asked
}

fn ask_into(url: &str, asked: &mut Asked) -> Result<(), String> {
    let (repo, number) = crate::web::merge_gh::repo_of(url).ok_or("not a GitHub PR URL")?;
    let missing = |what: &str| format!("GitHub shows no {what} for {url}");
    let pr = api(&format!("repos/{repo}/pulls/{number}"))?.ok_or_else(|| missing("PR"))?;
    let head = text(&pr["head"], "sha").ok_or_else(|| missing("head"))?;
    asked.head = Some(head.to_string());
    let base = text(&pr["base"], "ref").ok_or_else(|| missing("base branch"))?;
    asked.main = text(&pr["base"]["repo"], "default_branch") == Some(base);
    let tip = api(&format!("repos/{repo}/git/ref/heads/{base}"))?;
    let tip = tip
        .as_ref()
        .and_then(|t| text(&t["object"], "sha"))
        .ok_or_else(|| missing("base commit"))?;
    for path in CONFIGS {
        if api(&format!("repos/{repo}/contents/{path}?ref={tip}"))?.is_some() {
            asked.answer = Answer::Said(crate::proof::risk_at(&repo, &number, head, tip)?);
            return Ok(());
        }
    }
    Ok(())
}

/// Puts what garita answered on the row, with a stricter claim kept. A guarded class, or a need for
/// the person, that central recorded by hand stays over garita's. Without garita's answer a recorded verdict stays for its own head,
/// and a claim is the domain's own word: it never leaves the person out.
pub(crate) fn apply(
    guard: &[String],
    pr: &mut Map<String, Value>,
    asked: &Asked,
    claim: Option<&Claim>,
) {
    let guarded = |c: &str| guard.iter().any(|g| g == c);
    let row = Value::Object(pr.clone());
    let recorded = text(&row, "class").unwrap_or("unknown").to_string();
    let source = text(&row["garita"], "source");
    let by_hand = !is_set(row.get("garita")) || source == Some("recorded");
    let claimed = claim
        .and_then(|c| c.class.as_deref())
        .filter(|c| !c.is_empty());
    let (class, needs, verdict) = match &asked.answer {
        Answer::Said(risk) => {
            let said = text(risk, "class").unwrap_or("unknown");
            let head = asked.head.as_deref().filter(|_| asked.main);
            let needs = risk["needs_person"] != json!(false);
            let said_by = text(risk, "source").unwrap_or("none");
            if by_hand && guarded(&recorded) && !guarded(said) {
                (recorded, true, field(risk, "recorded", head))
            } else {
                let class = claimed
                    .filter(|c| (guarded(c) || *c == "unknown") && !guarded(said))
                    .unwrap_or(said);
                let kept = source == Some("recorded")
                    && recorded != "unknown"
                    && row["needs_person"] != json!(false);
                let needs = needs || kept || claim.is_some_and(|c| c.needs_person);
                let by = if kept { "recorded" } else { said_by };
                (class.to_string(), needs, field(risk, by, head))
            }
        }
        Answer::NoConfig | Answer::Unknown(_) => {
            let Some(c) = claimed else { return };
            let stricter = guarded(c) && !guarded(&recorded);
            let open = matches!(asked.answer, Answer::NoConfig)
                && !is_set(row["garita"].get("head"))
                && source != Some("recorded")
                && !guarded(&recorded);
            if !(stricter || open) {
                return;
            }
            (c.to_string(), true, json!({"source": "domain"}))
        }
    };
    pr.insert("class".into(), json!(class));
    pr.insert("needs_person".into(), json!(needs));
    pr.insert("garita".into(), verdict);
}

/// Asks garita about a tracked PR and records the answer on its row. The page's own answer never
/// loosens what is recorded for that head; where the base has no garita config, what central
/// recorded for it becomes the page's. An answer `drop` says yes to, given the store as it is then
/// and the head garita was asked about, isn't recorded.
pub(crate) fn refresh(
    ctx: &Ctx,
    actor: &Actor,
    url: &str,
    drop: impl Fn(&State, &str) -> bool,
) -> Res<Asked> {
    let asked = ask(url);
    let page = actor.to_string() == PAGE;
    let said = matches!(asked.answer, Answer::Said(_));
    if said || page && matches!(asked.answer, Answer::NoConfig) {
        let mut store = ctx.open().or_else(super::common::die)?;
        store.edit(actor, |st: &mut State| {
            if drop(st, asked.head.as_deref().unwrap_or_default()) {
                return Ok(());
            }
            let guard = super::page::guarded(st);
            let i = find(st, Collection::Prs, "url", url, "PR")?;
            let pr = &mut st.list_mut(Collection::Prs)[i];
            let here = page && asked.head.as_deref().is_some_and(|h| counts(pr, h));
            if said {
                let claim = here.then(|| Claim {
                    class: text(pr, "class").map(str::to_string),
                    needs_person: pr["needs_person"] != json!(false),
                });
                apply(&guard, obj(pr), &asked, claim.as_ref());
            }
            if page && (said || here && text(&pr["garita"], "by") == Some("central")) {
                pr["garita"]["by"] = json!(PAGE);
            }
            Ok(())
        })?;
    }
    Ok(asked)
}

/// Who writes garita's own answer from a command.
pub(crate) fn writer() -> Actor {
    Actor::Kit("garita".into())
}
