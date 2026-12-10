//! The status pages' own host name (RFC-7 §2): `podio page host --print` writes the Tailscale
//! steps for the person to run, and `podio doctor` warns while a page's host name also serves
//! other ports. Both only read Tailscale state; podio never changes it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::Value;

use super::exec::{Call, Sys};
use super::status::{page_state, scope_dir};
use super::Result;
use crate::scope::Ctx;

/// Tailscale Services need this client version or later on the host.
const MIN_VERSION: (u64, u64) = (1, 86);

/// What `podio page host` was asked for.
pub(crate) struct Want {
    pub print: bool,
    pub scopes: Vec<String>,
    pub service: String,
    pub tailnet: Option<String>,
}

/// One scope's page: its local port and the origins it serves today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Page {
    pub scope: String,
    pub port: u16,
    pub origins: Vec<String>,
}

/// What `tailscale version` and `tailscale status --json` say about this machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Node {
    pub version: Option<String>,
    pub name: String,
    pub suffix: String,
    pub tags: Vec<String>,
}

/// Everything the printed steps are made from.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    pub service: String,
    pub node: Node,
    pub pages: Vec<Page>,
    pub logins: Vec<String>,
}

fn ok_stdout(sys: &dyn Sys, argv: &[&str]) -> Option<String> {
    let call = Call::new(argv).timeout(std::time::Duration::from_secs(10));
    sys.run(&call)
        .ok()
        .filter(super::exec::Ran::ok)
        .map(|r| r.stdout)
}

fn tailscale_json(sys: &dyn Sys, argv: &[&str]) -> Option<Value> {
    serde_json::from_str(&ok_stdout(sys, argv)?).ok()
}

pub(crate) fn node(sys: &dyn Sys) -> Option<Node> {
    let st = tailscale_json(sys, &["tailscale", "status", "--json"])?;
    let me = st.get("Self")?;
    let name = me
        .get("DNSName")
        .and_then(Value::as_str)?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let suffix = st
        .get("MagicDNSSuffix")
        .and_then(Value::as_str)
        .map(|s| s.trim_end_matches('.').to_ascii_lowercase())
        .or_else(|| name.split_once('.').map(|(_, s)| s.to_string()))?;
    let tags = me
        .get("Tags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let version = ok_stdout(sys, &["tailscale", "version"])
        .and_then(|o| o.lines().next().map(|l| l.trim().to_string()))
        .filter(|v| !v.is_empty());
    Some(Node {
        version,
        name,
        suffix,
        tags,
    })
}

fn version_ok(v: &str) -> Option<bool> {
    let mut parts = v.split(['.', '-']).map(str::parse::<u64>);
    let major = parts.next()?.ok()?;
    let minor = parts.next()?.ok()?;
    Some((major, minor) >= MIN_VERSION)
}

/// Every scope under the state root with a status page, by name.
fn all_pages() -> Vec<String> {
    let Ok(root) = crate::paths::state_root() else {
        return Vec::new();
    };
    let mut out: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| page_state(&e.path()).get("port").is_some())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    out.sort();
    out
}

/// The origins a page's `.orch.json` records: `origins`, else its `url` when that is https.
pub(crate) fn origins_of(st: &serde_json::Map<String, Value>) -> Vec<String> {
    if let Some(list) = st.get("origins").and_then(Value::as_array) {
        return list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
    }
    st.get("url")
        .and_then(Value::as_str)
        .filter(|u| u.starts_with("https://"))
        .map(|u| vec![u.trim_end_matches('/').to_string()])
        .unwrap_or_default()
}

pub(crate) fn page_of(scope: &str) -> Result<Page> {
    let st = page_state(&scope_dir(scope)?);
    let port = st
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or_else(|| format!("no status page for {scope}; run `podio status init {scope}`"))?;
    Ok(Page {
        scope: scope.to_string(),
        port,
        origins: origins_of(&st),
    })
}

fn answerers(ctx: &Ctx, scope: &str) -> Vec<String> {
    let mut c = ctx.clone();
    c.scope = Some(scope.to_string());
    c.open_read_only()
        .ok()
        .and_then(|s| s.read().ok())
        .and_then(|st| st.meta.get("answerers").cloned())
        .and_then(|a| serde_json::from_value(a).ok())
        .unwrap_or_default()
}

fn valid_service(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub(crate) fn print(ctx: &Ctx, want: &Want) -> Result<()> {
    if !want.print {
        return Err(
            "podio page host only prints the steps, and never changes Tailscale: add --print"
                .into(),
        );
    }
    if !valid_service(&want.service) {
        return Err(format!(
            "--service {}: lowercase letters, digits and dashes, without `svc:`",
            want.service
        ));
    }
    let scopes = if want.scopes.is_empty() {
        all_pages()
    } else {
        want.scopes.clone()
    };
    if scopes.is_empty() {
        return Err("no status pages on this machine; run `podio status init <scope>`".into());
    }
    let pages = scopes
        .iter()
        .map(|s| page_of(s))
        .collect::<Result<Vec<_>>>()?;
    let mut node = node(&super::exec::Real).unwrap_or_default();
    if let Some(t) = &want.tailnet {
        node.suffix = t.trim_end_matches('.').to_ascii_lowercase();
    }
    if node.suffix.is_empty() {
        return Err("can't read the tailnet's name from `tailscale status --json`; pass --tailnet <tailnet>.ts.net".into());
    }
    let logins: BTreeSet<String> = scopes.iter().flat_map(|s| answerers(ctx, s)).collect();
    let plan = Plan {
        service: want.service.clone(),
        node,
        pages,
        logins: logins.into_iter().collect(),
    };
    print!("{}", steps(&plan)?);
    Ok(())
}

/// The port a page takes on the service: the one `devbox-serve` gives it on the machine's name,
/// so only the host name changes.
fn public_port(p: &Page) -> Result<u16> {
    p.port.checked_add(10000).ok_or_else(|| {
        format!(
            "{}'s page is on port {}, too high to map to port + 10000",
            p.scope, p.port
        )
    })
}

fn host_of(origin: &str) -> String {
    crate::web::parse_origin(origin).map_or_else(|_| String::new(), |s| s.rp_id)
}

fn origin_port(origin: &str) -> Option<u16> {
    crate::web::parse_origin(origin)
        .ok()
        .and_then(|s| s.origin.port_or_known_default())
}

/// The printed steps: checks, the admin console, this machine's commands, the restart with both
/// origins, enrollment on the new name, the check, retiring the old name and the rollback.
pub(crate) fn steps(plan: &Plan) -> Result<String> {
    let svc = format!("svc:{}", plan.service);
    let host = format!("{}.{}", plan.service, plan.node.suffix);
    let rows = plan
        .pages
        .iter()
        .map(|p| {
            let port = public_port(p)?;
            let new = format!("https://{host}:{port}");
            let old: Vec<String> = p
                .origins
                .iter()
                .filter(|o| host_of(o) != host)
                .cloned()
                .collect();
            Ok((p, port, new, old))
        })
        .collect::<Result<Vec<_>>>()?;
    let ports: Vec<String> = rows
        .iter()
        .map(|(_, port, _, _)| port.to_string())
        .collect();
    let mut s = String::new();
    let w = &mut s;
    let _ = writeln!(
        w,
        "# The status pages' own host name: {svc}, reached as {host}"
    );
    let _ = writeln!(
        w,
        "# podio prints these steps and runs none of them. One service holds every scope's page"
    );
    let _ = writeln!(
        w,
        "# on its own port: the pages share one passkey file and one session file, so one host"
    );
    let _ = writeln!(
        w,
        "# name and one passkey enrollment serve them all. Another machine serving pages uses its"
    );
    let _ = writeln!(
        w,
        "# own service (--service podio-<machine>): a service with two hosts splits traffic."
    );
    let _ = writeln!(w);
    let _ = writeln!(w, "## Checks on this machine");
    match &plan.node.version {
        Some(v) => match version_ok(v) {
            Some(true) => {
                let _ = writeln!(w, "- tailscale {v}: Services need 1.86.0 or later: ok");
            }
            _ => {
                let _ = writeln!(
                    w,
                    "- tailscale {v}: Services need 1.86.0 or later: UPDATE TAILSCALE FIRST"
                );
            }
        },
        None => {
            let _ = writeln!(
                w,
                "- tailscale version unknown: Services need 1.86.0 or later on this machine"
            );
        }
    }
    let tag = plan.node.tags.first().cloned();
    if plan.node.tags.is_empty() {
        let _ = writeln!(
            w,
            "- this machine has no tag: a service host must be tagged. Admin console: Machines → {} → Edit ACL tags",
            if plan.node.name.is_empty() { "this machine" } else { &plan.node.name }
        );
    } else {
        let _ = writeln!(
            w,
            "- this machine is tagged ({}): a service host must be: ok",
            plan.node.tags.join(", ")
        );
    }
    let _ = writeln!(w);
    let _ = writeln!(w, "## 1. Admin console: define the service");
    let _ = writeln!(w, "Services → Advertise → Define a Service");
    let _ = writeln!(w, "  Name:        {}", plan.service);
    let _ = writeln!(
        w,
        "  Description: podio status pages ({})",
        rows.iter()
            .map(|(p, _, _, _)| p.scope.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(
        w,
        "  Endpoints:   {}",
        ports
            .iter()
            .map(|p| format!("tcp:{p}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let _ = writeln!(w);
    let _ = writeln!(w, "## 2. Admin console: access controls (policy file)");
    let src = if plan.logins.is_empty() {
        vec!["<your tailnet login>".to_string()]
    } else {
        plan.logins.clone()
    };
    let grant = serde_json::json!({"src": src, "dst": [svc], "ip": ports});
    let _ = writeln!(
        w,
        "Add to \"grants\" (only the people who answer on the page):"
    );
    let _ = writeln!(w, "  {grant}");
    let approver = tag.unwrap_or_else(|| "tag:<this machine's tag>".into());
    let auto = serde_json::json!({"services": {svc.clone(): [approver]}});
    let _ = writeln!(
        w,
        "Optional, to skip approving the host by hand in step 4, add to \"autoApprovers\":"
    );
    let _ = writeln!(w, "  {auto}");
    if plan.node.tags.len() > 1 {
        let _ = writeln!(
            w,
            "  (any one of this machine's tags: {})",
            plan.node.tags.join(", ")
        );
    }
    let _ = writeln!(w);
    let _ = writeln!(w, "## 3. On this machine: serve each page on the service");
    for (p, port, _, _) in &rows {
        let _ = writeln!(
            w,
            "tailscale serve --service={svc} --https={port} http://127.0.0.1:{}",
            p.port
        );
    }
    let _ = writeln!(w);
    let _ = writeln!(w, "## 4. Admin console: approve this machine as the host");
    let _ = writeln!(
        w,
        "Services → {} → Service hosts → {} → Approve (skip with the autoApprovers entry)",
        plan.service,
        if plan.node.name.is_empty() {
            "this machine"
        } else {
            plan.node.name.split('.').next().unwrap_or_default()
        }
    );
    let _ = writeln!(w);
    let _ = writeln!(
        w,
        "## 5. On this machine: restart each page with the new origin first, the old kept"
    );
    for (p, _, new, old) in &rows {
        let mut line = format!("podio status init {} --origin {new}", p.scope);
        for o in old {
            let _ = write!(line, " --origin {o}");
        }
        let _ = writeln!(w, "{line}");
    }
    let _ = writeln!(
        w,
        "Each page then answers on both names; each name has its own passkeys and sessions."
    );
    let _ = writeln!(w);
    let _ = writeln!(w, "## 6. Enroll a passkey on {host}");
    let (_, _, first_new, _) = &rows[0];
    let _ = writeln!(w, "podio page passkeys --enroll-code --origin {first_new}");
    let _ = writeln!(
        w,
        "Open {first_new}/ within 15 minutes, enroll with the code, then add more passkeys there"
    );
    let _ = writeln!(
        w,
        "while signed in. One passkey on {host} signs in to every scope's page."
    );
    let _ = writeln!(w);
    let _ = writeln!(w, "## 7. Check");
    for (_, _, new, _) in &rows {
        let _ = writeln!(w, "Open {new}/whoami on another device on the tailnet");
    }
    let _ = writeln!(
        w,
        "\"login\" must be your tailnet login. If it is null, the service doesn't pass who you are,"
    );
    let _ = writeln!(
        w,
        "and the page can't sign anyone in there: roll back and give the page its own tailscaled"
    );
    let _ = writeln!(w, "node instead (RFC-7 §2).");
    let _ = writeln!(
        w,
        "podio doctor   # no \"shares its host name\" note for {host}"
    );
    let _ = writeln!(w);
    let _ = writeln!(
        w,
        "## 8. Retire the old name, once a rollback is no longer needed"
    );
    for (p, _, new, old) in &rows {
        let _ = writeln!(w, "podio status init {} --origin {new}", p.scope);
        let on_node = old
            .iter()
            .any(|o| !plan.node.name.is_empty() && host_of(o) == plan.node.name);
        if on_node || old.iter().any(|o| origin_port(o) == Some(p.port + 10000)) {
            let _ = writeln!(w, "devbox-serve off {}", p.port);
        }
    }
    let old_hosts: BTreeSet<String> = rows
        .iter()
        .flat_map(|(_, _, _, old)| old.iter().map(|o| host_of(o)))
        .filter(|h| !h.is_empty())
        .collect();
    if !old_hosts.is_empty() {
        let _ = writeln!(
            w,
            "podio page passkeys --remove <id>   # each passkey whose rp_id is {} (see --json)",
            old_hosts.into_iter().collect::<Vec<_>>().join(" or ")
        );
    }
    let _ = writeln!(w);
    let _ = writeln!(w, "## Rollback (any time before step 8)");
    for (p, _, _, old) in &rows {
        if old.is_empty() {
            let _ = writeln!(
                w,
                "podio status off {s} && podio status init {s}",
                s = p.scope
            );
        } else {
            let mut line = format!("podio status init {}", p.scope);
            for o in old {
                let _ = write!(line, " --origin {o}");
            }
            let _ = writeln!(w, "{line}");
        }
    }
    let _ = writeln!(w, "tailscale serve drain {svc}");
    let _ = writeln!(w, "tailscale serve clear {svc}");
    let _ = writeln!(
        w,
        "Admin console: Services → {} → delete the service; remove its grant and autoApprovers entry.",
        plan.service
    );
    let _ = writeln!(
        w,
        "The old name's serves and passkeys were never removed, so sign-in there works as before."
    );
    Ok(s)
}

/// One port `tailscale serve` answers on a host name, and where it sends the traffic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Served {
    pub port: String,
    pub target: String,
}

fn local_port(target: &str) -> Option<u16> {
    let rest = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("https+insecure://"))
        .or_else(|| target.strip_prefix("https://"))
        .unwrap_or(target);
    let authority = rest.split('/').next()?;
    let (h, p) = authority.rsplit_once(':')?;
    matches!(h, "127.0.0.1" | "localhost" | "[::1]")
        .then(|| p.parse().ok())
        .flatten()
}

fn add_config(out: &mut BTreeMap<String, Vec<Served>>, cfg: &Value, default_host: Option<&str>) {
    let mut web_ports: BTreeSet<(String, String)> = BTreeSet::new();
    if let Some(web) = cfg.get("Web").and_then(Value::as_object) {
        for (hp, conf) in web {
            let (h, port) = hp.rsplit_once(':').unwrap_or((hp.as_str(), "443"));
            let h = h.to_ascii_lowercase();
            let targets: Vec<String> = conf
                .get("Handlers")
                .and_then(Value::as_object)
                .map(|hs| {
                    hs.values()
                        .map(|x| {
                            x.get("Proxy")
                                .or_else(|| x.get("Path"))
                                .and_then(Value::as_str)
                                .unwrap_or("(content)")
                                .to_string()
                        })
                        .collect()
                })
                .unwrap_or_default();
            for t in if targets.is_empty() {
                vec!["(content)".to_string()]
            } else {
                targets
            } {
                out.entry(h.clone()).or_default().push(Served {
                    port: port.to_string(),
                    target: t,
                });
            }
            web_ports.insert((h, port.to_string()));
        }
    }
    let (Some(host), Some(tcp)) = (default_host, cfg.get("TCP").and_then(Value::as_object)) else {
        return;
    };
    for (port, h) in tcp {
        if web_ports.contains(&(host.to_string(), port.clone())) {
            continue;
        }
        if let Some(fwd) = h.get("TCPForward").and_then(Value::as_str) {
            out.entry(host.to_string()).or_default().push(Served {
                port: port.clone(),
                target: fwd.to_string(),
            });
        }
    }
}

/// Every host name `tailscale serve status --json` answers on, with its ports: the machine's own
/// name, each service's name, and foreground sessions.
pub(crate) fn served_hosts(status: &Value, node: Option<&Node>) -> BTreeMap<String, Vec<Served>> {
    let mut out = BTreeMap::new();
    let mine = node.map(|n| n.name.as_str()).filter(|n| !n.is_empty());
    add_config(&mut out, status, mine);
    if let Some(fg) = status.get("Foreground").and_then(Value::as_object) {
        for cfg in fg.values() {
            add_config(&mut out, cfg, mine);
        }
    }
    if let Some(svcs) = status.get("Services").and_then(Value::as_object) {
        for (name, cfg) in svcs {
            let svc_host = node
                .filter(|n| !n.suffix.is_empty())
                .map(|n| format!("{}.{}", name.trim_start_matches("svc:"), n.suffix));
            add_config(&mut out, cfg, svc_host.as_deref());
        }
    }
    out
}

/// For each page origin, what else answers on its host name: ports whose traffic goes neither to
/// this machine's status pages nor is the same page. The pages share one passkey and session
/// file, so they may share a name; anything else on it receives the session cookie.
pub(crate) fn shared(
    status: &Value,
    node: Option<&Node>,
    pages: &[Page],
) -> Vec<(String, String, Vec<Served>)> {
    let hosts = served_hosts(status, node);
    let page_ports: BTreeSet<u16> = pages.iter().map(|p| p.port).collect();
    let mut out = Vec::new();
    for p in pages {
        for o in &p.origins {
            let h = host_of(o);
            if h.is_empty() {
                continue;
            }
            let mut others: Vec<Served> = hosts
                .get(&h)
                .into_iter()
                .flatten()
                .filter(|s| local_port(&s.target).is_none_or(|lp| !page_ports.contains(&lp)))
                .cloned()
                .collect();
            others.sort_by_key(|s| s.port.parse::<u32>().unwrap_or(u32::MAX));
            if !others.is_empty() {
                out.push((p.scope.clone(), o.clone(), others));
            }
        }
    }
    out
}

/// `podio doctor`'s notes: one per page origin whose host name serves other ports too.
pub(crate) fn doctor_notes(sys: &dyn Sys, pages: &[Page]) -> Vec<String> {
    if pages.iter().all(|p| p.origins.is_empty()) {
        return Vec::new();
    }
    let Some(status) = tailscale_json(sys, &["tailscale", "serve", "status", "--json"]) else {
        return vec!["can't read `tailscale serve status --json`: not checked whether a status page shares its host name".into()];
    };
    let node = node(sys);
    shared(&status, node.as_ref(), pages)
        .into_iter()
        .map(|(scope, origin, others)| {
            let list: Vec<String> = others
                .iter()
                .map(|s| format!(":{} → {}", s.port, s.target))
                .collect();
            format!(
                "status page {scope} shares its host name: {origin} is on a name that also serves {} ({}), which receive its session cookie; `podio page host --print {scope}` gives it its own",
                if others.len() == 1 { "another port" } else { "other ports" },
                list.join(", ")
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node() -> Node {
        Node {
            version: Some("1.104.7".into()),
            name: "devbox.tail24e0dd.ts.net".into(),
            suffix: "tail24e0dd.ts.net".into(),
            tags: vec!["tag:devbox".into()],
        }
    }

    fn pages() -> Vec<Page> {
        vec![
            Page {
                scope: "taskmarket".into(),
                port: 8781,
                origins: vec!["https://devbox.tail24e0dd.ts.net:18781".into()],
            },
            Page {
                scope: "urzuahq".into(),
                port: 8782,
                origins: vec!["https://devbox.tail24e0dd.ts.net:18782".into()],
            },
        ]
    }

    fn plan() -> Plan {
        Plan {
            service: "podio".into(),
            node: node(),
            pages: pages(),
            logins: vec!["me@github".into()],
        }
    }

    #[test]
    fn steps_name_one_service_with_a_port_per_scope() {
        let s = steps(&plan()).unwrap();
        for want in [
            "svc:podio, reached as podio.tail24e0dd.ts.net",
            "tailscale 1.104.7: Services need 1.86.0 or later: ok",
            "this machine is tagged (tag:devbox)",
            "  Name:        podio\n",
            "  Description: podio status pages (taskmarket, urzuahq)\n",
            "  Endpoints:   tcp:18781,tcp:18782\n",
            r#"{"src":["me@github"],"dst":["svc:podio"],"ip":["18781","18782"]}"#,
            r#"{"services":{"svc:podio":["tag:devbox"]}}"#,
            "tailscale serve --service=svc:podio --https=18781 http://127.0.0.1:8781\n",
            "tailscale serve --service=svc:podio --https=18782 http://127.0.0.1:8782\n",
            "Services → podio → Service hosts → devbox → Approve",
            "podio status init taskmarket --origin https://podio.tail24e0dd.ts.net:18781 --origin https://devbox.tail24e0dd.ts.net:18781\n",
            "podio status init urzuahq --origin https://podio.tail24e0dd.ts.net:18782 --origin https://devbox.tail24e0dd.ts.net:18782\n",
            "podio page passkeys --enroll-code --origin https://podio.tail24e0dd.ts.net:18781\n",
            "Open https://podio.tail24e0dd.ts.net:18782/whoami on another device",
            "podio status init urzuahq --origin https://podio.tail24e0dd.ts.net:18782\ndevbox-serve off 8782\n",
            "rp_id is devbox.tail24e0dd.ts.net",
            "podio status init urzuahq --origin https://devbox.tail24e0dd.ts.net:18782\n",
            "tailscale serve drain svc:podio\ntailscale serve clear svc:podio\n",
        ] {
            assert!(s.contains(want), "missing {want:?} in:\n{s}");
        }
        let rollback = s.split("## Rollback").nth(1).unwrap();
        assert!(!rollback.contains("podio.tail24e0dd"), "{rollback}");
        assert!(!s.contains(":443"), "port 443 is never touched");
    }

    #[test]
    fn steps_flag_an_old_or_untagged_machine_and_a_page_without_an_old_origin() {
        let mut p = plan();
        p.node.version = Some("1.84.2".into());
        p.node.tags.clear();
        p.logins.clear();
        p.pages[0].origins.clear();
        p.service = "podio-devbox".into();
        let s = steps(&p).unwrap();
        assert!(
            s.contains("1.84.2: Services need 1.86.0 or later: UPDATE"),
            "{s}"
        );
        assert!(s.contains("has no tag"), "{s}");
        assert!(s.contains(r#""src":["<your tailnet login>"]"#), "{s}");
        assert!(s.contains("tag:<this machine's tag>"), "{s}");
        assert!(s.contains("podio-devbox.tail24e0dd.ts.net:18781"), "{s}");
        assert!(
            s.contains("podio status init taskmarket --origin https://podio-devbox.tail24e0dd.ts.net:18781\n"),
            "{s}"
        );
        assert!(
            s.contains("podio status off taskmarket && podio status init taskmarket\n"),
            "{s}"
        );
    }

    #[test]
    fn rerunning_after_the_move_keeps_the_new_origin_out_of_the_old_list() {
        let mut p = plan();
        p.pages[1]
            .origins
            .insert(0, "https://podio.tail24e0dd.ts.net:18782".into());
        let s = steps(&p).unwrap();
        assert!(s.contains("podio status init urzuahq --origin https://podio.tail24e0dd.ts.net:18782 --origin https://devbox.tail24e0dd.ts.net:18782\n"), "{s}");
    }

    #[test]
    fn versions_compare_by_major_and_minor() {
        assert_eq!(version_ok("1.104.7"), Some(true));
        assert_eq!(version_ok("1.86.0"), Some(true));
        assert_eq!(version_ok("1.85.9"), Some(false));
        assert_eq!(version_ok("2.0.0"), Some(true));
        assert_eq!(version_ok("dev"), None);
    }

    #[test]
    fn a_service_name_is_checked() {
        assert!(valid_service("podio"));
        assert!(valid_service("podio-devbox2"));
        for bad in ["", "svc:podio", "Podio", "-podio", "podio-", "po dio"] {
            assert!(!valid_service(bad), "{bad}");
        }
    }

    fn serve_status() -> Value {
        json!({
            "TCP": {"443": {"HTTPS": true}, "18780": {"HTTPS": true}, "18782": {"HTTPS": true},
                    "18790": {"HTTPS": true}, "2222": {"TCPForward": "127.0.0.1:22"}},
            "Web": {
                "devbox.tail24e0dd.ts.net:443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:3773"}}},
                "devbox.tail24e0dd.ts.net:18780": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:8780"}}},
                "devbox.tail24e0dd.ts.net:18782": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:8782"}}},
                "devbox.tail24e0dd.ts.net:18790": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:8790"}}}
            },
            "Services": {"svc:podio": {
                "TCP": {"18782": {"HTTPS": true}},
                "Web": {"podio.tail24e0dd.ts.net:18782": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:8782"}}}}
            }}
        })
    }

    #[test]
    fn a_page_on_the_machine_name_shares_it_and_one_on_the_service_does_not() {
        let mut pages = vec![
            Page {
                scope: "example".into(),
                port: 8780,
                origins: vec!["https://devbox.tail24e0dd.ts.net:18780".into()],
            },
            Page {
                scope: "urzuahq".into(),
                port: 8782,
                origins: vec![
                    "https://podio.tail24e0dd.ts.net:18782".into(),
                    "https://devbox.tail24e0dd.ts.net:18782".into(),
                ],
            },
        ];
        let got = shared(&serve_status(), Some(&node()), &pages);
        let origins: Vec<&str> = got.iter().map(|(_, o, _)| o.as_str()).collect();
        assert_eq!(
            origins,
            [
                "https://devbox.tail24e0dd.ts.net:18780",
                "https://devbox.tail24e0dd.ts.net:18782"
            ]
        );
        let ports: Vec<&str> = got[0].2.iter().map(|s| s.port.as_str()).collect();
        assert_eq!(
            ports,
            ["443", "2222", "18790"],
            "pages don't count; the rest do"
        );
        pages[1].origins.remove(1);
        pages.remove(0);
        assert!(shared(&serve_status(), Some(&node()), &pages).is_empty());
    }

    #[test]
    fn a_second_handler_on_the_service_name_is_shared() {
        let mut st = serve_status();
        st["Services"]["svc:podio"]["Web"]["podio.tail24e0dd.ts.net:18799"] =
            json!({"Handlers": {"/": {"Proxy": "http://127.0.0.1:5173"}}});
        st["Services"]["svc:podio"]["TCP"]["5432"] = json!({"TCPForward": "127.0.0.1:5432"});
        let pages = vec![Page {
            scope: "urzuahq".into(),
            port: 8782,
            origins: vec!["https://podio.tail24e0dd.ts.net:18782".into()],
        }];
        let got = shared(&st, Some(&node()), &pages);
        assert_eq!(got.len(), 1, "{got:?}");
        let ports: Vec<&str> = got[0].2.iter().map(|s| s.port.as_str()).collect();
        assert_eq!(ports, ["5432", "18799"]);
    }

    #[test]
    fn local_ports_are_read_from_proxy_targets() {
        assert_eq!(local_port("http://127.0.0.1:8782"), Some(8782));
        assert_eq!(local_port("http://localhost:8782/x"), Some(8782));
        assert_eq!(local_port("127.0.0.1:22"), Some(22));
        assert_eq!(local_port("http://10.0.0.2:8782"), None);
        assert_eq!(local_port("unix:/run/x.sock"), None);
    }
}
