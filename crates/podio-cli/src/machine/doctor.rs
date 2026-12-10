use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::exec::{Call, Sys};
use super::{home, Exit};
use crate::scope::Ctx;

pub(crate) const TIERS: &[&str] = &["central", "domain", "deploy", "host"];

#[derive(Default)]
struct Report {
    checks: Vec<Value>,
    notes: Vec<Value>,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool, fix: &str) {
        let mut c = Map::new();
        c.insert("check".into(), json!(name));
        c.insert("ok".into(), json!(ok));
        if !ok && !fix.is_empty() {
            c.insert("fix".into(), json!(fix));
        }
        self.checks.push(Value::Object(c));
    }
}

fn have(binary: &str) -> bool {
    super::which(binary, &[&format!(".local/bin/{binary}")]).is_some()
}

/// Whether every `{{` in `text` is closed: the prompt's placeholders can be read.
pub(crate) fn balanced(text: &str) -> bool {
    let mut depth = 0usize;
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("{{") {
            depth += 1;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("}}") {
            depth = depth.saturating_sub(1);
            rest = r;
        } else {
            let n = rest.chars().next().map_or(1, char::len_utf8);
            rest = &rest[n..];
        }
    }
    depth == 0
}

/// A tier's prompt as launch assembles it parses: the tier, central's default profile, and the
/// common rules.
fn tier_parses(kit: &Path, tier: &str) -> bool {
    let mut parts = vec![kit.join(format!("{tier}.md"))];
    if tier == "central" {
        parts.push(kit.join("prompt-profiles/code.md"));
    }
    parts.push(kit.join("common.md"));
    let mut text = String::new();
    for p in parts {
        match std::fs::read_to_string(p) {
            Ok(t) => text.push_str(&t),
            Err(_) => return false,
        }
    }
    balanced(&text)
}

fn registers_cell(file: &Path) -> bool {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|d| d.get("mcpServers").and_then(|m| m.get("cell")).is_some())
}

fn serving(port: u64) -> bool {
    let Ok(port) = u16::try_from(port) else {
        return false;
    };
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(1),
    )
    .is_ok()
}

fn page_port(dir: &Path) -> Option<u64> {
    std::fs::read_to_string(dir.join(".orch.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|d| d.get("port").and_then(Value::as_u64))
        .filter(|p| *p > 0)
}

/// RFC-7: the page's records verify. Unverified ones are a note until the scope sets
/// `page.verify: fail`; a scope with no page envelopes and no `page.verify_since` adds nothing.
fn page_records(r: &mut Report, db: &Path, scope: &str) {
    use crate::web::{envelope, verify};
    let Ok(store) = podio_state::Store::open_read_only(db, scope) else {
        return;
    };
    let check =
        envelope::keys_dir(None).and_then(|dir| verify::check_store(&store, scope, &dir, None));
    let c = match check {
        Ok(c) => c,
        Err(e) => {
            r.notes.push(json!(format!("page records in {scope}: {e}")));
            return;
        }
    };
    if c.report.findings.is_empty() && c.since.is_none() {
        return;
    }
    let bad: Vec<&verify::Finding> = c.report.problems().collect();
    let fix = format!("podio page verify -s {scope}");
    if c.fails {
        r.check(
            &format!("page records in {scope} verify"),
            bad.is_empty(),
            &fix,
        );
    }
    if let Some(first) = bad.first() {
        r.notes.push(json!(format!(
            "{} of {} page records in {scope} don't verify ({fix}); first: {}: {}",
            bad.len(),
            c.report.findings.len(),
            first.reference,
            first.problem.as_deref().unwrap_or_default()
        )));
    }
    if let Some(e) = &c.keys_error {
        r.notes.push(json!(format!("page keys for {scope}: {e}")));
    }
    if envelope::keys_are_mine(&c.keys) {
        r.notes.push(json!(format!(
            "the page keys at {} belong to this user, so page signatures in {scope} prove nothing until the page runs as its own user (RFC-7)",
            c.keys.display()
        )));
    }
}

pub(super) fn run(sys: &dyn Sys, _ctx: &Ctx) -> Result<(), Exit> {
    let home = home()?;
    let mut r = Report::default();
    r.check(
        "t3 CLI",
        have("t3") || home.join(".t3/bin/t3").exists(),
        "install T3 Code",
    );
    let gh = super::which("gh", &[]).is_some()
        && sys
            .run(&Call::new(&["gh", "auth", "status"]))
            .is_ok_and(|x| x.ok());
    r.check("gh signed in", gh, "gh auth login");
    let node = super::which("node", &[]).is_some()
        || std::fs::read_dir(home.join(".nvm/versions/node"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().join("bin/node").exists());
    r.check("node (for the exec tool)", node, "install node");
    if !have("devbox-serve") {
        r.notes.push(json!(
            "no devbox-serve here: status pages on this machine won't be reachable from other devices"
        ));
    }
    let kit = super::kit_dir()?;
    r.check(
        "kit found",
        kit.join("common.md").exists(),
        &format!(
            "set PODIO_KIT to the kit folder, or link it at {}",
            kit.display()
        ),
    );
    let root = crate::paths::state_root()?;
    if crate::relay::spool_root().is_ok_and(|s| s.exists()) {
        let mut stray: Vec<String> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("state.db"))
            .filter(|p| p.exists())
            .map(|p| p.display().to_string())
            .collect();
        stray.sort();
        r.check(
            "relayed to central (no local store)",
            stray.is_empty(),
            &format!(
                "move {} aside: a local store stops this machine relaying that scope to central",
                stray.join(", ")
            ),
        );
    } else {
        let hosts = super::hosts_file()?;
        r.check(
            "hosts.json",
            hosts.exists(),
            &format!("copy hosts.example.json to {}", hosts.display()),
        );
    }
    let mut configs = vec![home.join(".claude")];
    let mut others: Vec<_> = std::fs::read_dir(&home)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".claude-"))
        })
        .collect();
    others.sort();
    configs.extend(others);
    for cfg in configs {
        let name = cfg
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let is_link = cfg
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink());
        if cfg.is_dir() && !is_link && !["bak", "backup", ".lock"].iter().any(|x| name.contains(x))
        {
            r.check(
                &format!("exec tool registered in {name}"),
                registers_cell(&cfg.join(".claude.json")),
                "run install.sh",
            );
        }
    }
    for tier in TIERS {
        r.check(
            &format!("prompt {tier}.md parses"),
            tier_parses(&kit, tier),
            "",
        );
    }
    let mut dirs: Vec<_> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    let file = crate::paths::state_file()?;
    for d in dirs {
        let name = d.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if let Some(port) = page_port(&d) {
            r.check(
                &format!("status page {name} is serving on {port}"),
                serving(port),
                &format!("podio status init {name}"),
            );
        }
        let db = d.join(&file);
        if db.exists() {
            page_records(&mut r, &db, name);
        }
    }
    let failed: Vec<Value> = r
        .checks
        .iter()
        .filter(|c| c["ok"] == json!(false))
        .cloned()
        .collect();
    let passed = r.checks.len() - failed.len();
    let ok = failed.is_empty();
    println!(
        "{}",
        crate::messages::pretty(
            &json!({"ok": ok, "failed": failed, "passed": passed, "notes": r.notes})
        )
    );
    if ok {
        Ok(())
    } else {
        Err(Exit {
            code: 1,
            message: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braces_balance_as_the_prompt_scanner_reads_them() {
        assert!(balanced("a {{X: y}} b {{IF Z: {{W}} }}"));
        assert!(!balanced("a {{X"));
        assert!(balanced("no slots, é"));
    }
}
