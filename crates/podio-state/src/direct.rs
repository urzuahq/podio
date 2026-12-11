//! Direct messages between domains (RFC-8): the pair rule, reply binding, chains, rounds and caps,
//! judged against the state before a send, so the owner rule and `podio send` decide alike.

use serde_json::{json, Map, Value};

use crate::{time, Collection, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Shadow,
    On,
    /// Every domain-to-domain send is refused, asks included.
    Stop,
}

/// The kinds a domain may send directly once the pair is open.
pub const KINDS: [&str; 6] = ["ask", "request", "fyi", "report", "reply", "ack"];
const WAKING: [&str; 3] = ["ask", "request", "reply"];
const ANSWERS: [&str; 2] = ["reply", "ack"];
/// Message fields only central sets.
pub const CENTRAL_FIELDS: [&str; 4] = ["held", "muted", "escalated_at", "forward_of"];
/// Meta keys central's mute and release write.
pub const MUTED: &str = "direct_muted";
pub const RELEASED: &str = "direct_released";
const DAY: i64 = 86_400;

fn at<'a>(meta: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let mut cur = meta.get(parts.next()?)?;
    for p in parts {
        cur = cur.get(p)?;
    }
    Some(cur).filter(|v| !v.is_null())
}

fn setting<'a>(meta: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    at(meta, &format!("messages.direct.{key}"))
}

fn text<'a>(m: &'a Value, k: &str) -> Option<&'a str> {
    m.get(k).and_then(Value::as_str)
}

fn id_of(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

pub fn mode(meta: &Map<String, Value>) -> Mode {
    let v = setting(meta, "mode").or_else(|| at(meta, "messages.direct").filter(|v| v.is_string()));
    match v.and_then(Value::as_str) {
        Some("on") => Mode::On,
        Some("shadow") => Mode::Shadow,
        Some("stop") => Mode::Stop,
        _ => Mode::Off,
    }
}

fn count(meta: &Map<String, Value>, key: &str, default: u64) -> u64 {
    setting(meta, key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
}

/// A duration value in seconds: whole seconds, or `<n>s|m|h|d`.
pub fn seconds(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        return Some(n);
    }
    let s = v.as_str()?;
    let (digits, unit) = s.split_at(s.len().checked_sub(1)?);
    let scale = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => DAY,
        _ => return None,
    };
    digits.parse::<i64>().ok()?.checked_mul(scale)
}

/// How long a direct message may stay owed before it is stale.
pub fn stale_after(meta: &Map<String, Value>) -> i64 {
    setting(meta, "stale_after")
        .and_then(seconds)
        .unwrap_or(4 * 3600)
}

/// Whether a stale direct message is also copied to central's inbox.
pub fn stale_to_inbox(meta: &Map<String, Value>) -> bool {
    setting(meta, "stale").and_then(Value::as_str) == Some("inbox")
}

/// `domain/web` is `web`.
pub fn domain_of(actor: &str) -> Option<&str> {
    actor.strip_prefix("domain/").filter(|n| !n.is_empty())
}

/// `central`, or the roster name of a central-tier thread.
pub fn is_central(st: &State, to: &str) -> bool {
    to == "central"
        || st
            .list(Collection::Threads)
            .iter()
            .any(|t| text(t, "name") == Some(to) && text(t, "tier") == Some("central"))
}

/// A message from a domain to a thread that isn't central's.
pub fn is_direct(st: &State, m: &Value) -> bool {
    text(m, "from").and_then(domain_of).is_some()
        && text(m, "to").is_some_and(|to| !is_central(st, to))
}

/// The domains `pr_owners` or a `domains.<name>.prs` names.
pub fn pr_owners(meta: &Map<String, Value>) -> Vec<String> {
    let owners = meta
        .get("pr_owners")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|o| o.values());
    let managers = meta
        .get("domains")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|d| d.values().filter_map(|v| v.get("prs")));
    owners
        .chain(managers)
        .filter_map(Value::as_str)
        .filter(|s| *s != "self")
        .map(str::to_string)
        .collect()
}

/// Whether `from` may send `to` the direct kinds unprompted.
pub fn pair_open(meta: &Map<String, Value>, from: &str, to: &str) -> bool {
    let to_owners = setting(meta, "to_pr_owners")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if to_owners && pr_owners(meta).iter().any(|o| o == to) {
        return true;
    }
    setting(meta, "allow")
        .and_then(Value::as_object)
        .is_some_and(|m| {
            m.iter().any(|(f, tos)| {
                (f == "*" || f == from)
                    && tos.as_array().is_some_and(|a| {
                        a.iter()
                            .any(|t| t.as_str().is_some_and(|t| t == "*" || t == to))
                    })
            })
        })
}

/// Woken rounds a chain may run without central: the setting, else 3, or 6 with a PR owner.
pub fn max_rounds(meta: &Map<String, Value>, a: &str, b: &str) -> u64 {
    if let Some(n) = setting(meta, "max_rounds").and_then(Value::as_u64) {
        return n;
    }
    let owners = pr_owners(meta);
    if owners.iter().any(|o| o == a || o == b) {
        6
    } else {
        3
    }
}

/// Whether a message woke its receiver; rows from before RFC-8 were all delivered.
pub fn woke(m: &Value) -> bool {
    m.get("woke").and_then(Value::as_bool).unwrap_or(true)
}

/// Whether a direct message of `kind` wakes its receiver.
pub fn wakes(kind: &str, asked: bool) -> bool {
    asked || WAKING.contains(&kind)
}

pub fn find(st: &State, id: i64) -> Option<&Value> {
    st.list(Collection::Messages)
        .iter()
        .find(|m| id_of(m.get("id")) == Some(id))
}

/// A message's chain: its own id unless it replies on one.
pub fn chain_of(m: &Value) -> Option<i64> {
    id_of(m.get("chain")).or_else(|| id_of(m.get("id")))
}

/// The chain and depth a reply to `parent` takes.
pub fn link(parent: &Value) -> (Option<i64>, u64) {
    let depth = parent.get("depth").and_then(Value::as_u64).unwrap_or(0) + 1;
    (chain_of(parent), depth)
}

/// Rounds on a chain where both sides were woken, since central or a person last sent on it or
/// central released it.
pub fn rounds(st: &State, chain: i64) -> u64 {
    let on: Vec<&Value> = st
        .list(Collection::Messages)
        .iter()
        .filter(|m| chain_of(m) == Some(chain))
        .collect();
    let spoke = on
        .iter()
        .filter(|m| text(m, "from").and_then(domain_of).is_none())
        .filter_map(|m| id_of(m.get("id")));
    let released = id_of(st.meta.get(RELEASED).and_then(|r| r.get(chain.to_string())));
    let reset = spoke.chain(released).max().unwrap_or(i64::MIN);
    on.iter()
        .filter(|m| id_of(m.get("id")).is_some_and(|i| i > reset) && woke(m))
        .filter(|m| {
            id_of(m.get("reply_to"))
                .and_then(|p| find(st, p))
                .is_some_and(woke)
        })
        .count() as u64
}

/// Whether central muted `dom` and the mute hasn't lapsed.
pub fn muted(meta: &Map<String, Value>, dom: &str, now: i64) -> bool {
    match meta.get(MUTED).and_then(|m| m.get(dom)) {
        None => false,
        Some(Value::String(until)) => time::parse(until).is_none_or(|u| u > now),
        Some(_) => true,
    }
}

/// `--until`: an RFC 3339 time, or a duration from now.
pub fn deadline(input: &str, now: i64) -> Option<String> {
    if time::parse(input).is_some() {
        return Some(input.to_string());
    }
    seconds(&Value::String(input.into()))
        .filter(|s| *s > 0)
        .map(|s| time::stamp(now + s))
}

/// What a send was refused for, and where to go instead.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub rule: &'static str,
    pub why: String,
    pub limit: Option<u64>,
    pub used: Option<u64>,
    pub resets_at: Option<String>,
}

impl Refusal {
    fn new(rule: &'static str, why: impl Into<String>) -> Self {
        Refusal {
            rule,
            why: why.into(),
            limit: None,
            used: None,
            resets_at: None,
        }
    }

    pub fn json(&self, from: &str, to: &str) -> Value {
        let mut o = json!({"refused": self.rule, "from": from, "to": to});
        if let (Some(l), Some(u)) = (self.limit, self.used) {
            o["limit"] = l.into();
            o["used"] = u.into();
        }
        if let Some(r) = &self.resets_at {
            o["resets_at"] = r.clone().into();
        }
        o["why"] = self.why.clone().into();
        o["next"] = "podio send central --kind request ...".into();
        o
    }
}

/// A send judged against the state before it.
#[derive(Debug)]
pub struct Verdict {
    pub direct: bool,
    /// Checked in every mode: a mute, the reply binding, the derived chain and depth, the shape.
    pub always: Result<(), Refusal>,
    /// The rule with direct messaging off: to central, or an ask.
    pub today: Result<(), Refusal>,
    /// The rule with direct messaging on.
    pub rule: Result<(), Refusal>,
    /// This send brings its chain to `max_rounds`, so the chain is held after it.
    pub holds: bool,
}

impl Verdict {
    /// What `mode` enforces.
    pub fn enforced(&self, mode: Mode) -> Result<(), Refusal> {
        self.always.clone()?;
        match mode {
            Mode::On if self.direct => self.rule.clone(),
            Mode::Stop if self.direct => Err(Refusal::new(
                "messages.direct.stop",
                "central stopped every message between domains, asks included",
            )),
            _ => self.today.clone(),
        }
    }
}

/// The 24-hour counts a direct send from `from` to `to` is capped by: pair, sender, wakes.
pub fn used(st: &State, from: &str, to: &str, now: i64) -> [(u64, Option<i64>); 3] {
    let recent = |m: &&Value| {
        is_direct(st, m)
            && text(m, "sent")
                .and_then(time::parse)
                .is_some_and(|t| t > now - DAY)
    };
    let tally = |pick: &dyn Fn(&Value) -> bool| {
        let sent: Vec<i64> = st
            .list(Collection::Messages)
            .iter()
            .filter(recent)
            .filter(|m| pick(m))
            .filter_map(|m| text(m, "sent").and_then(time::parse))
            .collect();
        (sent.len() as u64, sent.iter().min().map(|t| t + DAY))
    };
    [
        tally(&|m| text(m, "from") == Some(from) && text(m, "to") == Some(to)),
        tally(&|m| text(m, "from") == Some(from)),
        tally(&|m| text(m, "to") == Some(to) && woke(m)),
    ]
}

/// The caps: per pair, per sender and wakes per receiver, with their defaults.
pub fn caps(meta: &Map<String, Value>) -> [(&'static str, u64); 3] {
    [
        (
            "messages.direct.per_pair_day",
            count(meta, "per_pair_day", 20),
        ),
        (
            "messages.direct.per_sender_day",
            count(meta, "per_sender_day", 100),
        ),
        (
            "messages.direct.wake_per_receiver_day",
            count(meta, "wake_per_receiver_day", 15),
        ),
    ]
}

/// Judges the message `m`, not yet in `st`, as sent at `now`.
pub fn judge(st: &State, m: &Value, now: i64) -> Verdict {
    let meta = &st.meta;
    let from = text(m, "from").unwrap_or_default();
    let to = text(m, "to").unwrap_or_default();
    let kind = text(m, "kind").unwrap_or_default();
    let me = domain_of(from);
    let direct = is_direct(st, m);
    let parent_id = id_of(m.get("reply_to"));
    let parent = parent_id.and_then(|p| find(st, p));
    let always = (|| {
        if direct && me.is_some_and(|d| muted(meta, d, now)) {
            return Err(Refusal::new(
                "messages.direct.muted",
                format!("central muted {from}: its messages to other domains are refused"),
            ));
        }
        let (chain, depth) = match (m.get("reply_to"), parent) {
            (None | Some(Value::Null), _) => (id_of(m.get("id")), 0),
            (Some(r), None) => {
                return Err(Refusal::new(
                    "messages.direct.reply_to",
                    format!("--reply-to {r}: no such message"),
                ))
            }
            (Some(_), Some(p)) => {
                if let Some(d) = me {
                    let addressee = if is_central(st, to) {
                        text(p, "from").is_some_and(|f| domain_of(f).is_none())
                    } else {
                        text(p, "from") == Some(format!("domain/{to}").as_str())
                    };
                    if text(p, "to") != Some(d) || !addressee {
                        return Err(Refusal::new(
                            "messages.direct.reply_to",
                            format!(
                                "--reply-to {}: only to a message {to} sent you",
                                parent_id.unwrap_or_default()
                            ),
                        ));
                    }
                }
                let (c, d) = link(p);
                (c, d)
            }
        };
        let given = id_of(m.get("chain"));
        let chain_ok = if parent.is_some() {
            given == chain
        } else {
            given.is_none_or(|c| Some(c) == chain)
        };
        if !chain_ok || m.get("depth").and_then(Value::as_u64).unwrap_or(0) != depth {
            return Err(Refusal::new(
                "messages.direct.chain",
                "chain and depth are derived from --reply-to",
            ));
        }
        let skew = text(m, "sent")
            .and_then(time::parse)
            .map(|t| (t - now).abs());
        if direct && me.is_some() && skew.is_none_or(|d| d > 300) {
            // The 24-hour caps count by `sent`, so a backdated row would slip out of them.
            return Err(Refusal::new(
                "messages.direct.shape",
                "sent is the time of the send",
            ));
        }
        if direct && ANSWERS.contains(&kind) {
            if m.get("needs_reply").and_then(Value::as_bool) == Some(true) {
                return Err(Refusal::new(
                    "messages.direct.shape",
                    "a reply or ack can't need a reply",
                ));
            }
            if parent.is_some_and(|p| text(p, "kind").is_some_and(|k| ANSWERS.contains(&k))) {
                return Err(Refusal::new(
                    "messages.direct.shape",
                    "a reply or ack can't answer a reply or ack",
                ));
            }
        }
        Ok(())
    })();
    let today = if !direct || kind == "ask" {
        Ok(())
    } else {
        Err(Refusal::new(
            "messages.direct",
            "domains message other threads through central, or `--kind ask` another domain: podio send central ...",
        ))
    };
    let chain = parent.and_then(chain_of);
    let limit = max_rounds(meta, me.unwrap_or_default(), to);
    let so_far = chain.map_or(0, |c| rounds(st, c));
    let rule = (|| {
        if !direct {
            return Ok(());
        }
        if kind == "decision-needed" {
            return Err(Refusal::new(
                "messages.direct.kinds",
                "`decision-needed` goes to central: podio send central --kind decision-needed ...",
            ));
        }
        if !KINDS.contains(&kind) {
            return Err(Refusal::new(
                "messages.direct.kinds",
                format!("{kind} isn't sent directly"),
            ));
        }
        if ANSWERS.contains(&kind) && parent.is_none() {
            return Err(Refusal::new(
                "messages.direct.reply_to",
                format!("a {kind} to another domain needs --reply-to <id>"),
            ));
        }
        let open = pair_open(meta, me.unwrap_or_default(), to) || parent.is_some();
        if kind != "ask" && !open {
            return Err(Refusal::new(
                "messages.direct.allow",
                format!("{from} may send {to} only `--kind ask`, or a reply with --reply-to to a message {to} sent it"),
            ));
        }
        let asked = m.get("wake_asked").and_then(Value::as_bool) == Some(true);
        if woke(m) != wakes(kind, asked) {
            return Err(Refusal::new(
                "messages.direct.wake",
                "woke is derived from the kind and --wake",
            ));
        }
        let depth = m.get("depth").and_then(Value::as_u64).unwrap_or(0);
        let max_depth = count(meta, "max_depth", 8);
        if depth > max_depth {
            return Err(Refusal {
                limit: Some(max_depth),
                used: Some(depth),
                ..Refusal::new(
                    "messages.direct.max_depth",
                    format!("chain {} is {max_depth} deep", chain.unwrap_or_default()),
                )
            });
        }
        if so_far >= limit {
            return Err(Refusal {
                limit: Some(limit),
                used: Some(so_far),
                ..Refusal::new(
                    "messages.direct.max_rounds",
                    format!(
                        "chain {} is held after {so_far} woken rounds without central; central sends on it or runs podio messages release {}",
                        chain.unwrap_or_default(),
                        chain.unwrap_or_default()
                    ),
                )
            });
        }
        let counts = used(st, from, to, now);
        for (i, ((rule, cap), (n, resets))) in caps(meta).into_iter().zip(counts).enumerate() {
            if i == 2 && !woke(m) {
                continue;
            }
            if n >= cap {
                return Err(Refusal {
                    limit: Some(cap),
                    used: Some(n),
                    resets_at: resets.map(time::stamp),
                    ..Refusal::new(rule, format!("{rule} is {cap} a day"))
                });
            }
        }
        Ok(())
    })();
    let holds = rule.is_ok()
        && woke(m)
        && parent.is_some_and(woke)
        && so_far < limit
        && so_far + 1 >= limit;
    Verdict {
        direct,
        always,
        today,
        rule,
        holds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(meta: Value, msgs: Vec<Value>) -> State {
        let mut s = State::default();
        if let Value::Object(o) = meta {
            s.meta = o;
        }
        s.list_mut(Collection::Threads).extend([
            json!({"name": "boss", "tier": "central"}),
            json!({"name": "web", "tier": "domain"}),
            json!({"name": "prs", "tier": "domain"}),
            json!({"name": "api", "tier": "domain"}),
        ]);
        s.list_mut(Collection::Messages).extend(msgs);
        s
    }

    fn on() -> Value {
        json!({"messages": {"direct": {"mode": "on"}}, "pr_owners": {"*": "prs"}})
    }

    fn msg(id: i64, from: &str, to: &str, kind: &str) -> Value {
        json!({"id": id, "from": from, "to": to, "kind": kind, "sent": time::now(),
               "needs_reply": false, "woke": wakes(kind, false)})
    }

    #[test]
    fn mode_reads_the_key_and_its_short_form() {
        assert_eq!(mode(&Map::new()), Mode::Off);
        let o = on();
        assert_eq!(mode(o.as_object().unwrap()), Mode::On);
        let short = json!({"messages": {"direct": "shadow"}});
        assert_eq!(mode(short.as_object().unwrap()), Mode::Shadow);
    }

    #[test]
    fn the_pr_owner_pair_is_open_and_others_take_asks_only() {
        let s = st(on(), vec![]);
        let now = time::secs();
        assert!(judge(&s, &msg(1, "domain/web", "prs", "request"), now)
            .enforced(Mode::On)
            .is_ok());
        let v = judge(&s, &msg(1, "domain/web", "api", "request"), now);
        assert_eq!(
            v.enforced(Mode::On).unwrap_err().rule,
            "messages.direct.allow"
        );
        assert!(judge(&s, &msg(1, "domain/web", "api", "ask"), now)
            .enforced(Mode::On)
            .is_ok());
        let d = judge(&s, &msg(1, "domain/web", "prs", "decision-needed"), now);
        assert_eq!(
            d.enforced(Mode::On).unwrap_err().rule,
            "messages.direct.kinds"
        );
    }

    #[test]
    fn the_allow_list_opens_a_pair() {
        let mut meta = on();
        meta["messages"]["direct"]["allow"] = json!({"web": ["api"], "*": ["ops"]});
        let s = st(meta, vec![]);
        let now = time::secs();
        assert!(judge(&s, &msg(1, "domain/web", "api", "fyi"), now)
            .rule
            .is_ok());
        assert!(judge(&s, &msg(1, "domain/api", "ops", "fyi"), now)
            .rule
            .is_ok());
        assert!(judge(&s, &msg(1, "domain/api", "web", "fyi"), now)
            .rule
            .is_err());
    }

    #[test]
    fn rounds_count_only_woken_pairs_since_central_spoke() {
        let mut a = msg(1, "domain/web", "prs", "request");
        a["needs_reply"] = true.into();
        let mut b = msg(2, "domain/prs", "web", "reply");
        b["reply_to"] = 1.into();
        b["chain"] = 1.into();
        b["depth"] = 1.into();
        let mut c = msg(3, "domain/web", "prs", "ack");
        c["reply_to"] = 2.into();
        c["chain"] = 1.into();
        c["depth"] = 2.into();
        let s = st(on(), vec![a, b.clone(), c]);
        assert_eq!(rounds(&s, 1), 1, "the ack woke no one");
        let mut central = msg(4, "central", "web", "fyi");
        central["chain"] = 1.into();
        let s = st(on(), vec![b, central]);
        assert_eq!(rounds(&s, 1), 0);
    }
}
