use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::exec::{Call, Fail, Sys};
use super::{out, tail, Exit, Result};
use crate::scope::Ctx;

pub(super) const PROBE: &str = r#"
echo "host=$(hostname -s)"
echo "os=$(uname -s)"
echo "uptime=$(uptime | sed 's/.*up \([^,]*\),.*/\1/')"
for m in / /data /home /tmp; do [ -d "$m" ] && df -Pk "$m" 2>/dev/null | awk -v m="$m" 'NR==2{printf "disk %s=%s %d %d\n", m, $6, $4/1048576, $2/1048576}'; done
if command -v systemctl >/dev/null; then
  echo "failed_system=$(systemctl --failed --no-legend 2>/dev/null | wc -l | tr -d ' ')"
  echo "failed_user=$(systemctl --user --failed --no-legend 2>/dev/null | wc -l | tr -d ' ')"
fi
for t in t3 "$HOME/.local/bin/t3" "$HOME/.t3/bin/t3"; do command -v "$t" >/dev/null 2>&1 && { echo "t3=$("$t" --version 2>/dev/null | awk '{print $2}')"; break; }; done
for s in devbox-serve "$HOME/.local/bin/devbox-serve"; do command -v "$s" >/dev/null 2>&1 && { echo "served=$("$s" list 2>/dev/null | grep -o 'ts.net:[0-9]*' | cut -d: -f2 | tr '\n' ' ')"; break; }; done
"#;

/// The limits a probe runs under, from the config registry.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub connect: Duration,
    pub probe: Duration,
    pub disk_warn_percent: u64,
}

impl Limits {
    pub(crate) fn of(ctx: &Ctx) -> Limits {
        Limits {
            connect: super::seconds(ctx, "hosts.connect_timeout"),
            probe: super::seconds(ctx, "hosts.probe_timeout"),
            disk_warn_percent: super::count(ctx, "hosts.disk_warn_percent"),
        }
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

pub(crate) fn ssh_argv(host: &str, connect: Duration, command: &str) -> Vec<String> {
    vec![
        "ssh".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        format!("ConnectTimeout={}", connect.as_secs()),
        host.into(),
        command.into(),
    ]
}

fn unreachable(name: &str, error: &str) -> Value {
    json!({"name": name, "reachable": false, "error": error})
}

/// One machine's health: reachable, disks, failed units, its t3 and what it serves.
pub(crate) fn probe(sys: &dyn Sys, host: &Value, limits: Limits) -> Value {
    let name = text(host.get("name"));
    let local = truthy(host.get("local"));
    let call = if local {
        Call::new(&["bash", "-c", PROBE])
    } else {
        let ssh = text(host.get("ssh"));
        // An ssh "host" starting with - would be read as an option.
        if ssh.is_empty() || ssh.starts_with('-') {
            return unreachable(&name, &format!("ssh host {ssh:?}: not a host"));
        }
        Call::new(&ssh_argv(&ssh, limits.connect, "bash -s")).stdin(PROBE)
    };
    let r = match sys.run(&call.timeout(limits.probe)) {
        Ok(r) => r,
        Err(Fail::Timeout) => return unreachable(&name, "timeout"),
        Err(Fail::Spawn(e)) => return unreachable(&name, &tail(&e, 200)),
    };
    if !r.ok() && r.stdout.is_empty() {
        return unreachable(&name, &tail(&r.stderr, 200));
    }
    parse(&name, &r.stdout, limits.disk_warn_percent)
}

fn parse(name: &str, stdout: &str, warn_percent: u64) -> Value {
    let mut o = Map::new();
    o.insert("name".into(), json!(name));
    o.insert("reachable".into(), json!(true));
    o.insert("disks".into(), json!({}));
    let mut disks = Map::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("disk ") {
            let Some((m, fields)) = rest.split_once('=') else {
                continue;
            };
            let f: Vec<&str> = fields.split_whitespace().collect();
            let num = |i: usize| f.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            disks.insert(
                m.into(),
                json!({"on": f.first().copied().unwrap_or(""), "free_gb": num(1), "size_gb": num(2)}),
            );
        } else if let Some((k, v)) = line.split_once('=') {
            o.insert(k.into(), json!(v.trim()));
        }
    }
    disks.retain(|_, d| d["size_gb"].as_u64().unwrap_or(0) > 0);
    let mut warnings: Vec<Value> = disks
        .iter()
        .filter(|(_, d)| {
            let (free, size) = (
                d["free_gb"].as_u64().unwrap_or(0),
                d["size_gb"].as_u64().unwrap_or(0),
            );
            free * 100 < size * warn_percent
        })
        .map(|(m, d)| json!(format!("{m} {} GB free", d["free_gb"])))
        .collect();
    for k in ["failed_system", "failed_user"] {
        let n = text(o.get(k));
        if o.contains_key(k) && n != "0" && !n.is_empty() {
            let kind = k.split('_').nth(1).unwrap_or(k);
            warnings.push(json!(format!("{kind} units failed: {n}")));
        }
    }
    o.insert("disks".into(), Value::Object(disks));
    o.insert("warnings".into(), Value::Array(warnings));
    Value::Object(o)
}

/// Every machine probed in parallel, in the order given.
pub(crate) fn probe_all(sys: &dyn Sys, hosts: &[Value], limits: Limits) -> Vec<Value> {
    std::thread::scope(|s| {
        let handles: Vec<_> = hosts
            .iter()
            .map(|h| s.spawn(move || probe(sys, h, limits)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("a probe thread doesn't panic"))
            .collect()
    })
}

pub(super) fn run_hosts(sys: &dyn Sys, ctx: &Ctx, as_json: bool) -> std::result::Result<(), Exit> {
    let hosts = super::hosts_or_here()?;
    let res = probe_all(sys, &hosts, Limits::of(ctx));
    let mut versions: Vec<String> = res
        .iter()
        .map(|r| text(r.get("t3")))
        .filter(|v| !v.is_empty())
        .collect();
    versions.sort();
    versions.dedup();
    let summary = json!({"hosts": res, "t3_versions_match": versions.len() <= 1});
    if as_json {
        out(&summary);
        return Ok(());
    }
    for r in &res {
        println!("{}", host_line(r));
    }
    if versions.len() > 1 {
        println!("WARN t3 versions differ: {}", versions.join(", "));
    }
    Ok(())
}

fn host_line(r: &Value) -> String {
    let name = text(r.get("name"));
    if r["reachable"] != json!(true) {
        return format!("{name}: UNREACHABLE ({})", text(r.get("error")));
    }
    let disks: Vec<String> = r["disks"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, d)| format!("{k} {}G free", d["free_gb"]))
                .collect()
        })
        .unwrap_or_default();
    let warnings: Vec<String> = r["warnings"]
        .as_array()
        .map(|a| a.iter().map(|w| text(Some(w))).collect())
        .unwrap_or_default();
    let warn = if warnings.is_empty() {
        String::new()
    } else {
        format!("  WARN {}", warnings.join("; "))
    };
    let or = |k: &str, d: &str| r.get(k).map_or_else(|| d.to_string(), |v| text(Some(v)));
    format!(
        "{name}: up {}, t3 {}, {}, served [{}]{warn}",
        or("uptime", "?"),
        or("t3", "-"),
        disks.join(", "),
        or("served", "").trim(),
    )
}

/// Python's `shlex.quote`.
pub(crate) fn sh_quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

fn kit_pull(sys: &dyn Sys, host: &Value, rel: &str, connect: Duration, limit: Duration) -> Value {
    let name = text(host.get("name"));
    let ssh = text(host.get("ssh"));
    if ssh.starts_with('-') {
        return json!({"name": name, "ok": false, "error": format!("ssh host {ssh:?}: not a host")});
    }
    let q = sh_quote(rel);
    let cmd = format!(
        "GIT_TERMINAL_PROMPT=0 git -C ~/{q} pull -q --ff-only && git -C ~/{q} rev-parse --short HEAD"
    );
    match sys.run(&Call::new(&ssh_argv(&ssh, connect, &cmd)).timeout(limit)) {
        Err(Fail::Timeout) => json!({"name": name, "ok": false, "error": "timeout"}),
        Err(Fail::Spawn(e)) => json!({"name": name, "ok": false, "error": tail(&e, 300)}),
        Ok(r) if !r.ok() => json!({"name": name, "ok": false, "error": tail(&r.stderr, 300)}),
        Ok(r) => json!({"name": name, "ok": true, "head": r.stdout.trim()}),
    }
}

fn git(sys: &dyn Sys, repo: &Path, args: &[&str]) -> Result<super::exec::Ran> {
    let mut argv = vec!["git".to_string(), "-C".into(), repo.display().to_string()];
    argv.extend(args.iter().map(|a| (*a).to_string()));
    sys.run(&Call::new(&argv)).map_err(|e| match e {
        Fail::Timeout => "git timed out".to_string(),
        Fail::Spawn(e) => e,
    })
}

fn kit_repo(sys: &dyn Sys) -> Result<PathBuf> {
    let kit = super::kit_dir()?;
    let kit = kit
        .canonicalize()
        .map_err(|e| format!("no kit at {}: {e}; set PODIO_KIT", kit.display()))?;
    let top = git(sys, &kit, &["rev-parse", "--show-toplevel"])?;
    if !top.ok() {
        return Err(format!(
            "the kit at {} is not a git checkout",
            kit.display()
        ));
    }
    Ok(PathBuf::from(top.stdout.trim()))
}

pub(super) fn run_kit(sys: &dyn Sys, ctx: &Ctx) -> std::result::Result<(), Exit> {
    let repo = kit_repo(sys)?;
    let pushed = git(sys, &repo, &["push", "-q", "origin", "HEAD"])?;
    if !pushed.ok() {
        eprintln!("{}", pushed.stderr.trim());
        return Err(Exit {
            code: 1,
            message: None,
        });
    }
    let head = git(sys, &repo, &["rev-parse", "--short", "HEAD"])?
        .stdout
        .trim()
        .to_string();
    let path = super::hosts_file()?;
    let hosts = if path.exists() {
        super::read_hosts(&path)?
    } else {
        Vec::new()
    };
    let far: Vec<&Value> = hosts
        .iter()
        .filter(|h| truthy(h.get("ssh")) && !truthy(h.get("local")))
        .collect();
    let home = super::home()?;
    let home = home.canonicalize().unwrap_or(home);
    let rel = repo
        .strip_prefix(&home)
        .map_err(|_| format!("the kit's checkout {} is not under HOME", repo.display()))?
        .display()
        .to_string();
    let (connect, limit) = (
        super::seconds(ctx, "hosts.connect_timeout"),
        super::seconds(ctx, "kit.pull_timeout"),
    );
    let res: Vec<Value> = std::thread::scope(|s| {
        let handles: Vec<_> = far
            .iter()
            .map(|h| {
                let rel = &rel;
                s.spawn(move || kit_pull(sys, h, rel, connect, limit))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("a pull thread doesn't panic"))
            .collect()
    });
    let behind = res
        .iter()
        .any(|x| x["ok"] != json!(true) || x["head"] != json!(head));
    out(&json!({"head": head, "hosts": res}));
    if behind {
        return Err(Exit {
            code: 1,
            message: None,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::exec::Ran;
    use super::*;
    use std::sync::Mutex;

    struct Fake {
        reply: fn(&Call) -> std::result::Result<Ran, Fail>,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl Sys for Fake {
        fn run(&self, call: &Call) -> std::result::Result<Ran, Fail> {
            self.calls.lock().unwrap().push(call.argv.clone());
            (self.reply)(call)
        }
    }

    fn fake(reply: fn(&Call) -> std::result::Result<Ran, Fail>) -> Fake {
        Fake {
            reply,
            calls: Mutex::new(Vec::new()),
        }
    }

    const LIMITS: Limits = Limits {
        connect: Duration::from_secs(6),
        probe: Duration::from_secs(25),
        disk_warn_percent: 10,
    };

    #[expect(clippy::unnecessary_wraps, reason = "the shape a fake reply returns")]
    fn ran(stdout: &str) -> std::result::Result<Ran, Fail> {
        Ok(Ran {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    #[test]
    fn a_probe_reads_disks_units_and_versions() {
        let sys = fake(|_| {
            ran("host=box\nos=Linux\nuptime=3 days\ndisk /=/ 5 100\ndisk /data=/data 0 0\nfailed_system=2\nfailed_user=0\nt3=0.9.1\nserved=8780 \n")
        });
        let r = probe(&sys, &json!({"name": "box", "ssh": "box"}), LIMITS);
        assert_eq!(
            crate::records::common::dumps(&r),
            r#"{"name": "box", "reachable": true, "disks": {"/": {"on": "/", "free_gb": 5, "size_gb": 100}}, "host": "box", "os": "Linux", "uptime": "3 days", "failed_system": "2", "failed_user": "0", "t3": "0.9.1", "served": "8780", "warnings": ["/ 5 GB free", "system units failed: 2"]}"#
        );
        assert_eq!(
            sys.calls.lock().unwrap()[0],
            [
                "ssh",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=6",
                "box",
                "bash -s"
            ]
        );
        assert_eq!(
            host_line(&r),
            "box: up 3 days, t3 0.9.1, / 5G free, served [8780]  WARN / 5 GB free; system units failed: 2"
        );
    }

    #[test]
    fn unreachable_hosts_say_why() {
        let sys = fake(|_| Err(Fail::Timeout));
        let r = probe(&sys, &json!({"name": "far", "ssh": "far"}), LIMITS);
        assert_eq!(
            r,
            json!({"name": "far", "reachable": false, "error": "timeout"})
        );
        assert_eq!(host_line(&r), "far: UNREACHABLE (timeout)");
        let sys = fake(|_| {
            Ok(Ran {
                code: Some(255),
                stdout: String::new(),
                stderr: "ssh: no route\n".into(),
            })
        });
        let r = probe(&sys, &json!({"name": "far", "ssh": "far"}), LIMITS);
        assert_eq!(r["error"], "ssh: no route");
    }

    #[test]
    fn an_ssh_host_that_reads_as_an_option_is_never_run() {
        let sys = fake(|_| ran(""));
        let r = probe(
            &sys,
            &json!({"name": "x", "ssh": "-oProxyCommand=sh"}),
            LIMITS,
        );
        assert_eq!(r["reachable"], false);
        assert!(sys.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn local_hosts_run_the_probe_here() {
        let sys = fake(|c| {
            assert_eq!(c.argv[0], "bash");
            ran("host=here\n")
        });
        let r = probe(&sys, &json!({"name": "here", "local": true}), LIMITS);
        assert_eq!(r["host"], "here");
    }

    #[test]
    fn quoting_matches_shlex() {
        assert_eq!(sh_quote("code/kit"), "code/kit");
        assert_eq!(sh_quote("my kit"), "'my kit'");
        assert_eq!(sh_quote("it's"), "'it'\"'\"'s'");
        assert_eq!(sh_quote(""), "''");
    }

    #[test]
    fn a_kit_pull_reports_the_head_or_the_error() {
        let ok = fake(|_| ran("abc123\n"));
        let r = kit_pull(
            &ok,
            &json!({"name": "b", "ssh": "b"}),
            "code/kit",
            LIMITS.connect,
            LIMITS.probe,
        );
        assert_eq!(r, json!({"name": "b", "ok": true, "head": "abc123"}));
        assert!(ok.calls.lock().unwrap()[0][6]
            .starts_with("GIT_TERMINAL_PROMPT=0 git -C ~/code/kit pull"));
        let late = fake(|_| Err(Fail::Timeout));
        let r = kit_pull(
            &late,
            &json!({"name": "b", "ssh": "b"}),
            "k",
            LIMITS.connect,
            LIMITS.probe,
        );
        assert_eq!(r["error"], "timeout");
    }
}
