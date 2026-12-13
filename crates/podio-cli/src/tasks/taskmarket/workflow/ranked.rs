//! A ranked run: competing entries to an `entries` bounty, a `rank` review that ranks them and
//! names a winner, then the winner, hired for the `build` step, through the review loop. The
//! entries bounty pays rank 1 through a `payout: auto` proposal the market holds 24 hours unless
//! the project owner confirms it.

use std::time::Duration;

use serde_json::{json, Value};

use super::super::super::adapter::{Refusal, Reply};
use super::super::super::strategy::TaskMarket;
use super::super::{
    cli, is_address, lower, payout, pull_request, read, task_and_entries, token, trust_or_unread,
    Posting,
};
use super::{
    all_meet_floor, download, id_of, key_for, mismatch, panel, panel_shape, payout_pairs, proposal,
    review_brief_of, sole_winner, Loop, Run, Unread, FULL_SHARE, RECOMMENDATION, REVIEW, WORK,
};

const ENTRIES: &str = "entries";
const RANK: &str = "rank";
/// The accept window the market requires of a step that hires one wallet.
const HIRE_MIN_HOURS: u64 = 72;

/// A counted ranking: every entry best first, and rank 1.
type Ranks = (Vec<String>, String);
pub(super) const BUILD: &str = "build";

/// What a ranked strategy adds to a project run: the entries it asks for and how long the
/// entries step stays open, in whole hours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ranked {
    entries: u64,
    hours: u64,
}

/// Whether the request's row posted a ranked run.
pub(super) fn is_ranked(request: &Value) -> bool {
    request["review_loop"]["ranked"].is_object()
}

/// The id of the run's work step: `build` in a ranked run, else `work`.
pub(super) fn work_step(request: &Value) -> &'static str {
    if is_ranked(request) {
        BUILD
    } else {
        WORK
    }
}

impl Ranked {
    /// The strategy's ranking, or None when it sets no entries. Refused without a loop: the
    /// winner's build runs through it.
    pub(super) fn of(tm: &TaskMarket, looped: bool) -> Result<Option<Self>, Refusal> {
        let Some(entries) = tm.entries else {
            return Ok(None);
        };
        if !(2..=10).contains(&entries) {
            return Err(Refusal::new(format!(
                "strategies.<name>.entries is {entries}; a ranked run takes 2 to 10 entries; \
                 nothing was posted"
            )));
        }
        if !looped {
            return Err(Refusal::new(
                "a ranked run hires its winner to build through the review loop, so it needs \
                 strategies.<name>.review_loop.max_rounds of 1 or more; nothing was posted",
            ));
        }
        Ok(Some(Ranked {
            entries,
            hours: tm.entries_hours.max(1),
        }))
    }

    pub(super) fn record(&self) -> Value {
        json!({"entries": self.entries, "entries_hours": self.hours})
    }

    fn rank_brief(&self, post: &Posting) -> String {
        format!(
            "Review every entry to the `{ENTRIES}` step of this workflow run against the task \
             below; it asked for {} competing entries, so rank every one that arrived. Read each \
             entry's pull request at the head commit it submitted, and deliver `{RECOMMENDATION}` \
             in your submission: `ranking`, every entry's `submissionId`, best first; `payout`, \
             rank 1 alone as `[{{\"submissionId\": \"<id>\", \"share\": {FULL_SHARE}}}]`, the full \
             share; a `rationale`; and `findings` for rank 1, each `{{\"id\", \"level\": \"must\" \
             or \"should\", \"text\"}}`, what it must change to meet every acceptance criterion. \
             Rank 1 is hired to build its entry out, starting from your findings as round 0 of \
             the review loop.\n\n---\n\n{}",
            self.entries, post.text
        )
    }

    fn build_brief(post: &Posting) -> String {
        format!(
            "Bring your winning entry to the rubric: address the ranking review's findings and \
             submit the head. The `ranking` input carries them; later review rounds send theirs \
             as revisions.\n\n---\n\n{}",
            post.text
        )
    }

    /// Each brief the document carries, by step, for the length check.
    pub(super) fn briefs(
        &self,
        post: &Posting,
        rounds: Option<&Loop>,
    ) -> Vec<(&'static str, String)> {
        vec![
            (RANK, self.rank_brief(post)),
            (BUILD, Self::build_brief(post)),
            (REVIEW, review_brief_of(post, rounds, BUILD)),
        ]
    }

    /// The ranked run's document: the entries bounty, gated by the ranking, whose rank 1 the
    /// market pays itself (`payout: auto`); then the loop, whose work is a reserved hire of the
    /// entries' winner and whose review is the ranking's reviewer again.
    pub(super) fn document(
        &self,
        post: &Posting,
        review_units: u128,
        reviewer: Value,
        worker_floor: &Value,
        l: &Loop,
    ) -> Value {
        let hours = post.hours.parse::<u64>().unwrap_or(1);
        let hired = hours.max(HIRE_MIN_HOURS);
        let reviewed = if reviewer["kind"] == "nominated" {
            hired
        } else {
            hours
        };
        let mut entries = json!({
            "description": post.text, "reward": post.units.to_string(),
            "duration": self.hours, "mode": "bounty", "payoutGate": {"gatedBy": RANK},
        });
        if worker_floor.is_object() {
            entries["trackRecord"] = worker_floor.clone();
        }
        let rank = json!({
            "id": RANK, "startWhen": "closed", "payout": "auto", "reviewAccept": "auto",
            "reviewer": reviewer,
            "task": {"description": self.rank_brief(post), "reward": review_units.to_string(),
                     "duration": reviewed, "mode": "claim"},
            "inputs": [ENTRIES], "outputs": ["ranking"],
        });
        let mut looped = json!({
            "pattern": "reviewLoop", "id": "loop", "maxRounds": l.rounds,
            "verdicts": ["accept", "revise", "reject"], "onRevise": "revision",
            "onExhausted": "refund", "onReject": "failStep",
            "work": {
                "id": BUILD, "hireWinnerOf": ENTRIES, "inputs": [ENTRIES, "ranking"],
                "outputs": ["code"],
                "task": {"description": Self::build_brief(post), "reward": post.units.to_string(),
                         "duration": hired, "mode": "claim", "payoutGate": {"gatedBy": REVIEW}},
            },
            "review": {
                "id": REVIEW, "reviewAccept": "auto", "reviewer": reviewer,
                "inputs": [ENTRIES, "code"], "outputs": ["findings"],
                "task": {"description": review_brief_of(post, Some(l), BUILD),
                         "reward": review_units.to_string(), "duration": reviewed, "mode": "claim"},
                "payout": "confirm",
            },
            "reviewWindowHours": l.window, "rejectFeeBps": l.fee_bps,
        });
        if l.new_task {
            looped["onExhausted"] = json!("newTask");
            looped["newTaskWorker"] = json!("same");
        }
        json!({
            "name": format!("podio {} attempt {}", post.task.id, post.task.attempt),
            "description": format!("podio task {} (attempt {}) on {}", post.task.id, post.task.attempt, post.task.repo),
            "steps": {"pattern": "sequence", "steps": [
                {"id": ENTRIES, "task": entries, "outputs": [ENTRIES]}, rank, looped,
            ]},
        })
    }
}

/// The ranking and review steps' reviewer: a class's one named wallet as a nominated reviewer,
/// or its panel, each held to the class's floor on its counted record when `read`.
pub(super) fn reviewer(
    tm: &TaskMarket,
    policy: &Value,
    limit: Duration,
    read: bool,
) -> Result<Value, Refusal> {
    let class = policy["class"].as_str().unwrap_or_default();
    match policy["reviewer"].as_str().unwrap_or("any") {
        "panel" if read => panel(tm, policy, limit),
        "panel" => {
            let (wallets, quorum) = panel_shape(policy)?;
            Ok(json!({"kind": "panel", "wallets": wallets, "quorum": quorum}))
        }
        "named" => {
            let listed: Vec<String> = policy["reviewers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| w.as_str().map(str::to_string))
                .collect();
            let [wallet] = listed.as_slice() else {
                return Err(Refusal::new(format!(
                    "class {class} names {} reviewers; a ranked run's nominated reviewer is one \
                     wallet, so list exactly one or make the class a panel; nothing was posted",
                    listed.len()
                )));
            };
            if !is_address(wallet) {
                return Err(Refusal::new(format!(
                    "class {class} names {wallet}, not a 0x wallet address; nothing was posted"
                )));
            }
            if read {
                all_meet_floor(
                    tm,
                    policy,
                    std::slice::from_ref(wallet),
                    "nominated reviewer",
                    limit,
                )?;
            }
            Ok(json!({"kind": "nominated", "wallet": wallet}))
        }
        kind => Err(Refusal::new(format!(
            "class {class} takes {kind} reviewers; a ranked run's ranking and review steps take a \
             nominated reviewer or a panel, so set the class's reviewer to named with one wallet, \
             or to panel; nothing was posted"
        ))),
    }
}

fn step<'a>(r: &'a Run, id: &str) -> Option<&'a Value> {
    r.view["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["stepId"] == id)
}

/// The entries task the run lists.
fn entries_task(r: &Run) -> Option<String> {
    step(r, ENTRIES).and_then(|s| id_of(s, "taskId"))
}

/// One ranking review's recommendation: its ranking and rank 1, which must be a live entry
/// given the whole share and ranked first, with every live entry ranked.
fn read_rank(
    tm: &TaskMarket,
    rank_task: &str,
    sub: &Value,
    live: &[&Value],
    limit: Duration,
) -> Result<(Vec<String>, String, Value), Unread> {
    let text = download(tm, rank_task, sub, limit)?;
    Ok(rank_of(&text, live)?)
}

fn rank_of(text: &str, live: &[&Value]) -> Result<(Vec<String>, String, Value), String> {
    let doc: Value =
        serde_json::from_str(text).map_err(|e| format!("{RECOMMENDATION} isn't JSON: {e}"))?;
    let first = match payout_pairs(text)?.as_slice() {
        [(s, FULL_SHARE)] => s.clone(),
        _ => return Err("its payout doesn't give one entry the full share".into()),
    };
    if !live.iter().any(|s| s["id"] == first.as_str()) {
        return Err(format!("it pays {first}, which isn't a live entry"));
    }
    let ranking = ranking_order(&doc["ranking"])?;
    if ranking.first() != Some(&first) {
        return Err("its ranking doesn't put the entry it pays first".into());
    }
    if let Some(s) = live
        .iter()
        .find(|s| !ranking.iter().any(|x| s["id"] == x.as_str()))
    {
        return Err(format!("its ranking leaves out entry {}", s["id"]));
    }
    Ok((ranking, first, doc))
}

/// The entries a recommendation's `ranking` lists, best first: the market's
/// `[{submissionId, rank, note?}]` ordered by `rank`, or a plain list of submission ids.
fn ranking_order(ranking: &Value) -> Result<Vec<String>, String> {
    let items = ranking.as_array().map(Vec::as_slice).unwrap_or_default();
    if items.iter().all(Value::is_string) {
        let ids: Vec<String> = items
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect();
        if ids.iter().any(|id| id.trim().is_empty()) {
            return Err("its ranking lists an empty entry id".into());
        }
        let mut sorted: Vec<&String> = ids.iter().collect();
        sorted.sort();
        sorted.dedup();
        if sorted.len() != ids.len() {
            return Err("its ranking repeats an entry".into());
        }
        return Ok(ids);
    }
    let mut ranked = Vec::with_capacity(items.len());
    for x in items {
        let (Some(id), Some(rank)) = (
            x["submissionId"].as_str().filter(|s| !s.trim().is_empty()),
            x["rank"].as_u64(),
        ) else {
            return Err(format!(
                "its ranking entry {x} lacks a submissionId or a whole-number rank"
            ));
        };
        ranked.push((rank, id.to_string()));
    }
    ranked.sort();
    let mut ids: Vec<&String> = ranked.iter().map(|(_, id)| id).collect();
    ids.sort();
    ids.dedup();
    if ids.len() != ranked.len() {
        return Err("its ranking repeats an entry".into());
    }
    if ranked
        .iter()
        .zip(1u64..)
        .any(|((rank, _), want)| *rank != want)
    {
        return Err("its ranking's ranks aren't 1 to the number of entries".into());
    }
    Ok(ranked.into_iter().map(|(_, id)| id).collect())
}

/// What `collect` reports of a ranked run's first two steps: each live entry, the ranking
/// review (one nominated reviewer's, or each panel member's and the agreement of a quorum on
/// rank 1), the winner, the `build` hire, and the entries bounty's payout to rank 1.
pub(super) fn view(
    tm: &TaskMarket,
    run: &str,
    r: &Run,
    policy: &Value,
    limit: Duration,
) -> Result<Value, Refusal> {
    let Some(et) = entries_task(r) else {
        return Ok(json!({"entries_task": null, "rank_task": null, "winner": null}));
    };
    let (etask, esubs) = task_and_entries(tm, &et, limit)?;
    let live: Vec<&Value> = esubs.iter().filter(|s| s["rejectedAt"].is_null()).collect();
    let entry = |s: &Value| {
        let pr = pull_request(s);
        json!({"submission": s["id"], "worker": s["workerAddress"], "pr": pr["pr"], "head": pr["head"]})
    };
    let entered = |w: &str| {
        esubs
            .iter()
            .any(|s| lower(&s["workerAddress"]).as_deref() == Some(w.to_ascii_lowercase().as_str()))
    };
    let rank = step(r, RANK);
    let rank_task = rank.and_then(|s| id_of(s, "taskId"));
    let rank_subs = match &rank_task {
        Some(t) => task_and_entries(tm, t, limit)?.1,
        None => Vec::new(),
    };
    let latest = |by: Option<&str>| {
        rank_subs
            .iter()
            .filter(|s| s["rejectedAt"].is_null())
            .filter(|s| {
                by.is_none_or(|w| {
                    lower(&s["workerAddress"]).as_deref() == Some(w.to_ascii_lowercase().as_str())
                })
            })
            .max_by(|a, b| a["submittedAt"].as_str().cmp(&b["submittedAt"].as_str()))
    };
    let review_of = |sub: Option<&Value>, who: &str| -> Result<(Value, Option<Ranks>), Refusal> {
        let read = match (sub, rank_task.as_deref()) {
            (Some(s), Some(t)) => match read_rank(tm, t, s, &live, limit) {
                Err(u) => Err(u.said()?),
                Ok(v) => Ok(v),
            },
            _ => Err("it delivered no ranking".to_string()),
        };
        let mut rec = json!({
            "reviewer": who, "review_submission": sub.map(|s| s["id"].clone()),
            "entered": entered(who), "trust": trust_or_unread(tm, who, limit)?,
        });
        let counted = match read {
            Ok((ranking, first, doc)) => {
                rec["rank1"] = json!(first);
                rec["ranking"] = json!(ranking);
                rec["findings"] = doc.get("findings").cloned().unwrap_or(Value::Null);
                rec["rationale"] = doc.get("rationale").cloned().unwrap_or(Value::Null);
                Some((ranking, first))
            }
            Err(why) => {
                rec["no_vote"] = json!(why);
                None
            }
        };
        Ok((rec, counted))
    };
    let mut out = json!({
        "entries_task": et, "rank_task": rank_task,
        "rank_status": rank.map_or(Value::Null, |s| s["status"].clone()),
        "auto_accept": rank.map_or(Value::Null, |s| s.get("autoAccept").cloned().unwrap_or(Value::Null)),
        "entries": live.iter().map(|s| entry(s)).collect::<Vec<_>>(),
        "review": null, "panel": null, "ranking": null, "winner": null,
    });
    let won: Option<(Vec<String>, String)> = if policy["reviewer"] == "panel" {
        let wallets: Vec<&str> = policy["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let quorum = policy["quorum"].as_u64().unwrap_or(wallets.len() as u64);
        let mut members = Vec::new();
        let mut votes: Vec<(String, Vec<String>, String)> = Vec::new();
        for w in &wallets {
            let (rec, counted) = review_of(latest(Some(w)), w)?;
            if let (Some((ranking, first)), false) = (counted, rec["entered"] == true) {
                votes.push(((*w).to_string(), ranking, first));
            }
            members.push(rec);
        }
        let agreed = votes
            .iter()
            .map(|(_, ranking, first)| {
                let who: Vec<&str> = votes
                    .iter()
                    .filter(|(_, _, f)| f == first)
                    .map(|(w, _, _)| w.as_str())
                    .collect();
                (ranking, first, who)
            })
            .filter(|(_, _, who)| who.len() as u64 >= quorum)
            .max_by_key(|(_, _, who)| who.len());
        out["panel"] = json!({
            "wallets": wallets, "quorum": quorum, "members": members,
            "agreement": agreed.as_ref().map_or(Value::Null, |(_, first, who)| json!({"members": who, "submission": first})),
        });
        agreed.map(|(ranking, first, _)| (ranking.clone(), first.clone()))
    } else {
        let sub = latest(None);
        match sub.and_then(|s| s["workerAddress"].as_str()) {
            Some(who) => {
                let (rec, counted) = review_of(sub, who)?;
                let ok = rec["entered"] != true;
                out["review"] = rec;
                counted.filter(|_| ok)
            }
            None => None,
        }
    };
    if let Some((ranking, first)) = &won {
        out["ranking"] = json!(ranking);
        out["winner"] = live
            .iter()
            .find(|s| s["id"] == first.as_str())
            .map_or(Value::Null, |s| entry(s));
    }
    out["hire"] = match r.works.first() {
        Some(b) => {
            let task = read(tm, &["task", "get", b], limit)?;
            let hire = if task["hire"].is_object() {
                task["hire"].clone()
            } else {
                step(r, BUILD).map_or(Value::Null, |s| s["hire"].clone())
            };
            json!({"task": b, "kind": hire["kind"], "worker": hire["worker"], "state": hire["state"]})
        }
        None => Value::Null,
    };
    let p = proposal(tm, run, &et, limit)?;
    let paid = payout(&etask, token(&tm.network)?);
    out["payout"] = json!({
        "proposal": p["proposalId"], "status": p["status"], "mode": p["mode"],
        "hold_until": p["holdUntil"],
        "winners": p["accept"]["winners"].as_array().map(|ws| ws.iter().map(|w| json!({
            "submission": w["submissionId"], "worker": w["worker"], "share": w["share"]})).collect::<Vec<_>>()),
        "paid": paid,
    });
    Ok(out)
}

/// Confirms the entries bounty's payout proposal, as the project owner, once it is exactly the
/// request's: the whole reward to rank 1's submission and worker. A proposal already paid is
/// only read back.
pub(super) fn confirm_payout(
    tm: &TaskMarket,
    run: &str,
    r: &Run,
    request: &Value,
    limit: Duration,
) -> Reply {
    let et = entries_task(r)
        .ok_or_else(|| Refusal::new("the run lists no entries task yet; nothing was sent"))?;
    let p = proposal(tm, run, &et, limit)?;
    let id = p["proposalId"].as_str().unwrap_or_default().to_string();
    let mut confirmed = Value::Null;
    let ok = p["kind"] == "payout"
        && lower(&p["accept"]["taskId"]).as_deref() == Some(et.to_ascii_lowercase().as_str())
        && sole_winner(&p).is_some_and(|w| pays_request(w, request));
    match p["status"].as_str() {
        Some(s @ ("confirmed" | "auto_paid" | "accepted_by_owner")) => {
            if !ok {
                return Err(mismatch(
                    format!(
                        "the entries payout proposal {id} was already {s} by the market and pays {}, \
                         not the whole reward to rank 1's submission {} of {}; podio sent nothing",
                        p["accept"], request["submission"], request["worker"]
                    ),
                    json!({"proposal": p}),
                ));
            }
        }
        Some("pending") => {
            if !ok || id.is_empty() || id.starts_with('-') {
                return Err(mismatch(
                    format!(
                        "the entries payout proposal {id} would send {}, not the whole reward to \
                         rank 1's submission {} of {}; nothing was sent",
                        p["accept"], request["submission"], request["worker"]
                    ),
                    json!({"proposal": p}),
                ));
            }
            confirmed = cli(
                tm,
                &["workflow", "payout", "confirm", &id],
                key_for(request["idempotency_key"].as_str(), "entries payout").as_deref(),
                limit,
            )?;
        }
        other => {
            return Err(Refusal {
                message: format!(
                    "the run has no pending payout proposal on its entries bounty ({}); nothing \
                     was sent",
                    other.unwrap_or("none")
                ),
                detail: p,
            })
        }
    }
    let task = read(tm, &["task", "get", &et], limit)?;
    let paid = payout(&task, token(&tm.network)?);
    if paid["ref"].is_null() && confirmed["txHash"].is_null() {
        return Err(Refusal {
            message: format!(
                "the entries payout proposal {id} shows no payment on the entries task yet; read \
                 it back again later"
            ),
            detail: json!({"proposal": p, "payout": paid}),
        });
    }
    Ok(json!({
        "state": "accepted",
        "ref": paid["ref"].as_str().map_or_else(|| confirmed["txHash"].clone(), |r| json!(r)),
        "payout": paid,
        "market": {"proposal": id, "confirm": confirmed, "entries_task": et},
    }))
}

/// Whether a proposal's winner is the request's submission and worker, both named.
fn pays_request(w: &Value, request: &Value) -> bool {
    let named = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
    named(&request["submission"])
        && named(&request["worker"])
        && w["submissionId"] == request["submission"]
        && lower(&w["worker"]) == lower(&request["worker"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ranking_reads_the_markets_objects_by_rank_or_plain_ids() {
        let objects = json!([
            {"submissionId": "s2", "rank": 2, "note": "second"},
            {"submissionId": "s1", "rank": 1}
        ]);
        assert_eq!(ranking_order(&objects), Ok(vec!["s1".into(), "s2".into()]));
        assert_eq!(
            ranking_order(&json!(["s1", "s2"])),
            Ok(vec!["s1".into(), "s2".into()])
        );
        assert_eq!(ranking_order(&json!(null)), Ok(vec![]));
        for bad in [
            json!([{"submissionId": "s1"}]),
            json!([{"rank": 1}]),
            json!([{"submissionId": "s1", "rank": 1}, {"submissionId": "s2", "rank": 1}]),
            json!([{"submissionId": "s1", "rank": 1}, {"submissionId": "s1", "rank": 2}]),
            json!([{"submissionId": "s1", "rank": 1}, "s2"]),
            json!([{"submissionId": "s1", "rank": 0}, {"submissionId": "s2", "rank": 1}]),
            json!(["s1", "s2", "s2"]),
            json!(["s1", ""]),
            json!(["s1", " "]),
            json!([{"submissionId": "s1", "rank": 1}, {"submissionId": " ", "rank": 2}]),
            json!([{"submissionId": "s1", "rank": 1}, {"submissionId": "s2", "rank": 3}]),
        ] {
            assert!(ranking_order(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_winner_is_never_matched_against_an_unnamed_request() {
        let w = json!({"submissionId": "s1", "worker": "0xAB"});
        assert!(pays_request(
            &w,
            &json!({"submission": "s1", "worker": "0xab"})
        ));
        for request in [
            json!({}),
            json!({"submission": "s1"}),
            json!({"worker": "0xab"}),
            json!({"submission": "", "worker": ""}),
        ] {
            assert!(!pays_request(&json!({}), &request), "{request}");
            assert!(!pays_request(&w, &request), "{request}");
        }
    }
}
