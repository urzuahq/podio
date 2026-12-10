#![expect(
    clippy::unwrap_used,
    reason = "unwrap in test helpers is the assertion; clippy only exempts #[test] fns"
)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use podio_state::{Actor, Collection, State, Store};
use serde_json::{json, Value};
use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;
use webauthn_rs::prelude::{CreationChallengeResponse, RequestChallengeResponse, Url};

const HOST: &str = "page.example.ts.net";
const ORIGIN: &str = "https://page.example.ts.net";
const ME: &str = "me@github";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const COOKIE: &str = "__Host-podio_session";

const FAKE_GH: &str = r#"#!/bin/sh
d="$FAKE_GH_DIR"
echo "$*" >> "$d/calls"
case "$1 $2" in
  "api graphql") cat "$d/graphql.json"; exit 0 ;;
  "api user") echo me; exit 0 ;;
  "api repos/o/r/contents/.podio/config.yml") cat "$d/contents.json"; exit 0 ;;
  "api repos/o/r/contents/"*) echo "gh: Not Found (HTTP 404)" >&2; exit 1 ;;
  "api repos/o/r") echo main; exit 0 ;;
  "pr view") cat "$d/pr.json"; exit 0 ;;
  "api -X") echo '{}'; exit 0 ;;
esac
exit 2
"#;

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "podio-serve-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["bin", "gh", "home", "state"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let gh = dir.join("bin/gh");
        fs::write(&gh, FAKE_GH).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.join("gh/graphql.json"), r#"{"data": {}}"#).unwrap();
        let cfg = base64_std("page:\n  accept: true\n  merge: true\n");
        fs::write(
            dir.join("gh/contents.json"),
            json!({"content": cfg}).to_string(),
        )
        .unwrap();
        let e = Env { dir };
        e.ok("central", &["note", "start"]);
        e.edit(|st| {
            st.meta.insert("answerers".into(), json!([ME]));
        });
        e
    }

    fn cmd(&self, actor: &str) -> Command {
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let mut c = Command::new(env!("CARGO_BIN_EXE_podio"));
        c.env_clear()
            .env("PATH", path)
            .env("TZ", "UTC")
            .env("HOME", self.dir.join("home"))
            .env("FAKE_GH_DIR", self.dir.join("gh"))
            .env("PODIO_STATE_ROOT", self.dir.join("state"))
            .env("PODIO_SCOPE", "t")
            .env("PODIO_ACTOR", actor)
            .env("PODIO_PAGE_KEYS", self.keys())
            .env("GIT_CONFIG_GLOBAL", self.dir.join("home/.gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1");
        c
    }

    fn run(&self, actor: &str, args: &[&str]) -> Output {
        self.cmd(actor)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, actor: &str, args: &[&str]) -> Value {
        let o = self.run(actor, args);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
    }

    fn store(&self) -> Store {
        Store::open(self.dir.join("state/t/state.db"), "t").unwrap()
    }

    fn edit(&self, f: impl FnOnce(&mut State)) {
        self.store()
            .edit(&Actor::Central, |st| {
                f(st);
                Ok(())
            })
            .unwrap();
    }

    fn state(&self) -> State {
        self.store().read().unwrap()
    }

    fn keys(&self) -> PathBuf {
        self.dir.join("home/.config/podio/public")
    }

    fn serve(&self) -> Server {
        self.serve_with(&[], &[])
    }

    fn serve_with(&self, extra: &[&str], env: &[(&str, &Path)]) -> Server {
        let mut cmd = self.cmd("central");
        cmd.args(["serve", "--port", "0", "--origin", ORIGIN])
            .args(extra);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let addr = v["listening"].as_str().unwrap_or_default().to_string();
        assert!(!addr.is_empty(), "server didn't start: {line}");
        Server {
            child,
            addr,
            cookie: None,
            csrf: None,
        }
    }

    fn gh_calls(&self) -> String {
        fs::read_to_string(self.dir.join("gh/calls")).unwrap_or_default()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn base64_std(s: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(s)
}

struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Value,
    text: String,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

struct Server {
    child: Child,
    addr: String,
    cookie: Option<String>,
    csrf: Option<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Clone)]
struct Req<'a> {
    method: &'a str,
    path: &'a str,
    host: &'a str,
    login: Option<&'a str>,
    origin: Option<&'a str>,
    fetch_site: Option<&'a str>,
    podio: bool,
    content_type: &'a str,
    csrf: Option<String>,
    cookie: Option<String>,
    cookie_name: &'a str,
    body: Value,
}

impl Server {
    fn req(&self, method: &'static str, path: &'static str) -> Req<'static> {
        Req {
            method,
            path,
            host: HOST,
            login: Some(ME),
            origin: Some(ORIGIN),
            fetch_site: Some("same-origin"),
            podio: true,
            content_type: "application/json",
            csrf: self.csrf.clone(),
            cookie: self.cookie.clone(),
            cookie_name: COOKIE,
            body: json!({}),
        }
    }

    fn send(&self, r: &Req<'_>) -> Resp {
        let mut s = TcpStream::connect(&self.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let body = if r.method == "GET" {
            String::new()
        } else {
            r.body.to_string()
        };
        let mut h = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n",
            r.method,
            r.path,
            r.host,
            body.len()
        );
        if r.method != "GET" {
            h.push_str(&format!("Content-Type: {}\r\n", r.content_type));
        }
        for (k, v) in [
            ("Tailscale-User-Login", r.login.map(str::to_string)),
            ("Origin", r.origin.map(str::to_string)),
            ("Sec-Fetch-Site", r.fetch_site.map(str::to_string)),
            ("X-Podio", r.podio.then(|| "1".to_string())),
            ("X-Podio-Csrf", r.csrf.clone()),
            (
                "Cookie",
                r.cookie.as_ref().map(|c| format!("{}={c}", r.cookie_name)),
            ),
        ] {
            if let Some(v) = v {
                h.push_str(&format!("{k}: {v}\r\n"));
            }
        }
        h.push_str("\r\n");
        h.push_str(&body);
        s.write_all(h.as_bytes()).unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        let raw = String::from_utf8_lossy(&raw).into_owned();
        let (head, text) = raw.split_once("\r\n\r\n").unwrap();
        let mut lines = head.lines();
        let status: u16 = lines
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        Resp {
            status,
            headers,
            body: serde_json::from_str(text).unwrap_or(Value::Null),
            text: text.to_string(),
        }
    }

    fn post(&self, path: &'static str, body: Value) -> Resp {
        let mut r = self.req("POST", path);
        r.body = body;
        self.send(&r)
    }

    fn get(&self, path: &'static str) -> Resp {
        self.send(&self.req("GET", path))
    }

    fn enroll(&self, auth: &mut WebauthnAuthenticator<SoftPasskey>, code: Option<&str>) -> Resp {
        let o = self.post("/auth/register/options", json!({}));
        if o.status != 200 {
            return o;
        }
        let ccr: CreationChallengeResponse =
            serde_json::from_value(o.body["options"].clone()).unwrap();
        let cred = auth
            .do_registration(Url::parse(ORIGIN).unwrap(), ccr)
            .unwrap();
        self.post(
            "/auth/register",
            json!({"attempt": o.body["attempt"], "credential": cred, "code": code, "label": "test key"}),
        )
    }

    fn sign_in(&mut self, auth: &mut WebauthnAuthenticator<SoftPasskey>) -> Resp {
        let o = self.post("/auth/login/options", json!({}));
        if o.status != 200 {
            return o;
        }
        let rcr: RequestChallengeResponse =
            serde_json::from_value(o.body["options"].clone()).unwrap();
        let cred = auth
            .do_authentication(Url::parse(ORIGIN).unwrap(), rcr)
            .unwrap();
        let r = self.post(
            "/auth/login",
            json!({"attempt": o.body["attempt"], "credential": cred}),
        );
        if r.status == 200 {
            let c = r.header("set-cookie").unwrap();
            self.cookie = Some(
                c.split(';')
                    .next()
                    .unwrap()
                    .split_once('=')
                    .unwrap()
                    .1
                    .to_string(),
            );
            self.csrf = r.body["csrf"].as_str().map(str::to_string);
        }
        r
    }
}

impl Server {
    /// The action body with a fresh step-up for exactly that path and body.
    fn step_up(
        &self,
        auth: &mut WebauthnAuthenticator<SoftPasskey>,
        path: &str,
        body: &Value,
    ) -> Value {
        let o = self.post("/auth/stepup/options", json!({"path": path, "body": body}));
        assert_eq!(o.status, 200, "{}", o.text);
        let rcr: RequestChallengeResponse =
            serde_json::from_value(o.body["options"].clone()).unwrap();
        let cred = auth
            .do_authentication(Url::parse(ORIGIN).unwrap(), rcr)
            .unwrap();
        let mut b = body.clone();
        b["stepup"] = json!({"attempt": o.body["attempt"], "credential": cred});
        b
    }

    fn card_id(&self, subject: &str) -> String {
        let page = self.get("/cards.json");
        page.body["page"]["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["subject"] == subject)
            .unwrap_or_else(|| panic!("no card {subject}: {}", page.text))["id"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

fn authenticator() -> WebauthnAuthenticator<SoftPasskey> {
    WebauthnAuthenticator::new(SoftPasskey::new(true))
}

/// A server with one enrolled passkey, signed in.
fn signed_in(e: &Env) -> (Server, WebauthnAuthenticator<SoftPasskey>) {
    signed_in_on(e, e.serve())
}

fn signed_in_on(e: &Env, mut s: Server) -> (Server, WebauthnAuthenticator<SoftPasskey>) {
    let mut a = authenticator();
    let code = e.ok("central", &["page", "passkeys", "--enroll-code"]);
    let r = s.enroll(&mut a, code["code"].as_str());
    assert_eq!(r.status, 200, "{}", r.text);
    let r = s.sign_in(&mut a);
    assert_eq!(r.status, 200, "{}", r.text);
    (s, a)
}

#[test]
fn the_first_passkey_needs_the_one_time_code_then_signs_in() {
    let e = Env::new();
    let mut s = e.serve();
    let who = s.get("/whoami");
    assert_eq!(who.body["can_answer"], true, "{}", who.text);
    assert_eq!(who.body["session"], false);
    assert_eq!(who.body["first_enrollment"], true);
    assert!(who.body["csrf"].is_null(), "no token without a session");

    let mut a = authenticator();
    let r = s.post("/auth/register/options", json!({}));
    assert_eq!(r.status, 403, "no code, no enrollment: {}", r.text);

    let code = e.ok("central", &["page", "passkeys", "--enroll-code"]);
    let code = code["code"].as_str().unwrap().to_string();
    let r = s.enroll(&mut a, Some("WRNG-WRNG-WRNG"));
    assert_eq!(r.status, 403, "{}", r.text);
    assert!(r.text.contains("enrollment code"), "{}", r.text);
    assert!(e
        .ok("central", &["page", "passkeys", "--json"])
        .as_array()
        .unwrap()
        .is_empty());

    let r = s.enroll(&mut a, Some(&code.to_lowercase()));
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["first"], true);
    let r = s.enroll(&mut authenticator(), Some(&code));
    assert_eq!(
        r.status, 403,
        "a second passkey needs a session: {}",
        r.text
    );

    let r = s.sign_in(&mut a);
    assert_eq!(r.status, 200, "{}", r.text);
    let cookie = r.header("set-cookie").unwrap();
    for attr in [
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=43200",
    ] {
        assert!(cookie.contains(attr), "{cookie} lacks {attr}");
    }
    let who = s.get("/whoami");
    assert_eq!(who.body["session"], true, "{}", who.text);
    assert_eq!(who.body["csrf"], json!(s.csrf));
    assert_eq!(who.body["passkeys"].as_array().unwrap().len(), 1);

    let r = s.enroll(&mut authenticator(), None);
    assert_eq!(
        r.status, 200,
        "signed in, a second passkey enrolls: {}",
        r.text
    );

    let state = e.state();
    let changes = state.list(Collection::Changes);
    assert!(
        changes
            .iter()
            .filter(|c| c["text"]
                .as_str()
                .unwrap_or_default()
                .starts_with("Passkey added"))
            .count()
            == 2,
        "each enrollment is announced: {changes:?}"
    );
    let listed = e.ok("central", &["page", "passkeys", "--json"]);
    assert_eq!(listed.as_array().unwrap().len(), 2);
    let text = serde_json::to_string(&listed).unwrap();
    assert!(
        !text.contains("passkey\":"),
        "the CLI lists no key material: {text}"
    );

    let r = s.post("/auth/logout", json!({}));
    assert_eq!(r.status, 200);
    assert!(r.header("set-cookie").unwrap().contains("Max-Age=0"));
    let who = s.get("/whoami");
    assert_eq!(
        who.body["session"], false,
        "the session ended: {}",
        who.text
    );

    let files = fs::read_dir(e.dir.join("home/.config/podio")).unwrap();
    for f in files.flatten() {
        if f.path().is_file() {
            let mode = f.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{} is private", f.path().display());
        }
    }
    let sessions = fs::read_to_string(e.dir.join("home/.config/podio/page-sessions.json")).unwrap();
    assert!(
        !sessions.contains(s.cookie.as_deref().unwrap()),
        "sessions are stored hashed"
    );
}

#[test]
fn a_passkey_that_skips_user_verification_is_refused() {
    let e = Env::new();
    let s = e.serve();
    let code = e.ok("central", &["page", "passkeys", "--enroll-code"]);
    let o = s.post("/auth/register/options", json!({}));
    assert_eq!(o.status, 200, "{}", o.text);
    let mut opts = o.body["options"].clone();
    assert_eq!(
        opts["publicKey"]["authenticatorSelection"]["userVerification"],
        "required"
    );
    opts["publicKey"]["authenticatorSelection"]["userVerification"] = json!("preferred");
    let ccr: CreationChallengeResponse = serde_json::from_value(opts).unwrap();
    let cred = WebauthnAuthenticator::new(SoftPasskey::new(false))
        .do_registration(Url::parse(ORIGIN).unwrap(), ccr)
        .unwrap();
    let r = s.post(
        "/auth/register",
        json!({"attempt": o.body["attempt"], "credential": cred, "code": code["code"]}),
    );
    assert_eq!(r.status, 403, "{}", r.text);
    assert!(e
        .ok("central", &["page", "passkeys", "--json"])
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn a_sign_in_signed_for_another_origin_is_refused() {
    let e = Env::new();
    let (s, mut a) = signed_in(&e);
    let o = s.post("/auth/login/options", json!({}));
    let rcr: RequestChallengeResponse = serde_json::from_value(o.body["options"].clone()).unwrap();
    let cred = a
        .do_authentication(Url::parse("https://page.example.ts.net:8443").unwrap(), rcr)
        .unwrap();
    let r = s.post(
        "/auth/login",
        json!({"attempt": o.body["attempt"], "credential": cred}),
    );
    assert_eq!(r.status, 403, "{}", r.text);
    let r = s.post(
        "/auth/login",
        json!({"attempt": o.body["attempt"], "credential": cred}),
    );
    assert_eq!(r.status, 403, "an attempt is single-use: {}", r.text);
    assert!(r.text.contains("already used"), "{}", r.text);
}

#[test]
fn the_enrollment_code_burns_after_five_wrong_tries_and_only_central_mints_it() {
    let e = Env::new();
    let s = e.serve();
    let refused = e.run("domain/api", &["page", "passkeys", "--enroll-code"]);
    assert!(!refused.status.success());
    let code = e.ok("central", &["page", "passkeys", "--enroll-code"]);
    for _ in 0..5 {
        assert_eq!(
            s.enroll(&mut authenticator(), Some("AAAA-AAAA-AAAA"))
                .status,
            403
        );
    }
    let r = s.post("/auth/register/options", json!({}));
    assert_eq!(r.status, 403, "the code is spent: {}", r.text);
    let _ = code;
}

#[test]
fn the_last_passkey_is_removed_only_with_a_session() {
    let e = Env::new();
    let (s, _a) = signed_in(&e);
    let listed = e.ok("central", &["page", "passkeys", "--json"]);
    let id = listed[0]["id"].as_str().unwrap().to_string();
    let o = e.run("central", &["page", "passkeys", "--remove", &id]);
    assert!(!o.status.success(), "the CLI can't drop the last passkey");
    let r = s.post("/auth/passkey/remove", json!({"id": id}));
    assert_eq!(r.status, 200, "{}", r.text);
    assert!(e
        .ok("central", &["page", "passkeys", "--json"])
        .as_array()
        .unwrap()
        .is_empty());
    let who = s.get("/whoami");
    assert_eq!(who.body["session"], false, "its sessions went with it");
}

fn add_todo(e: &Env, title: &str, extra: &Value) -> i64 {
    let mut id = 0;
    e.edit(|st| {
        id = st.next_id();
        let mut t = json!({"id": id, "title": title, "since": "2026-12-10T00:00:00+00:00"});
        for (k, v) in extra.as_object().unwrap() {
            t[k] = v.clone();
        }
        st.list_mut(Collection::Todos).push(t);
    });
    id
}

fn add_decision(e: &Env, title: &str) -> i64 {
    let mut id = 0;
    e.edit(|st| {
        id = st.next_id();
        st.list_mut(Collection::Decisions).push(
            json!({"id": id, "title": title, "what": "w", "why": "y",
            "recommendation": "yes", "replies": ["yes", "no"], "since": "2026-12-10T00:00:00+00:00",
            "category": "rulesets", "page": true}),
        );
    });
    id
}

#[test]
fn every_action_refuses_a_missing_csrf_token_a_foreign_origin_and_no_session() {
    let e = Env::new();
    let id = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let (s, _a) = signed_in(&e);
    let body = json!({"id": id, "action": "done"});
    let base = {
        let mut r = s.req("POST", "/todo");
        r.body = body;
        r
    };
    let cases: Vec<(&str, Req<'_>, u16)> = vec![
        (
            "no csrf",
            Req {
                csrf: None,
                ..base.clone()
            },
            403,
        ),
        (
            "wrong csrf",
            Req {
                csrf: Some("x".repeat(43)),
                ..base.clone()
            },
            403,
        ),
        (
            "foreign origin",
            Req {
                origin: Some("https://evil.example"),
                fetch_site: None,
                ..base.clone()
            },
            403,
        ),
        (
            "cross-site fetch",
            Req {
                fetch_site: Some("cross-site"),
                ..base.clone()
            },
            403,
        ),
        (
            "neither origin nor fetch site",
            Req {
                origin: None,
                fetch_site: None,
                ..base.clone()
            },
            403,
        ),
        (
            "no page header",
            Req {
                podio: false,
                ..base.clone()
            },
            400,
        ),
        (
            "form post",
            Req {
                content_type: "text/plain",
                ..base.clone()
            },
            400,
        ),
        (
            "rebound host",
            Req {
                host: "evil.example",
                ..base.clone()
            },
            403,
        ),
        (
            "local host",
            Req {
                host: "127.0.0.1",
                ..base.clone()
            },
            403,
        ),
        (
            "no session",
            Req {
                cookie: None,
                ..base.clone()
            },
            401,
        ),
        (
            "another login's session",
            Req {
                login: Some("you@github"),
                ..base.clone()
            },
            403,
        ),
    ];
    for (what, r, want) in cases {
        let got = s.send(&r);
        assert_eq!(got.status, want, "{what}: {}", got.text);
    }
    let st = e.state();
    let t = st
        .list(Collection::Todos)
        .iter()
        .find(|t| t["id"] == id)
        .unwrap();
    assert!(t.get("done_at").is_none(), "nothing was settled: {t}");
    let ok = s.send(&base);
    assert_eq!(ok.status, 200, "{}", ok.text);
}

#[test]
fn a_login_not_in_answerers_can_neither_sign_in_nor_act() {
    let e = Env::new();
    let id = add_todo(&e, "Rotate the deploy key", &json!({"category": "secrets"}));
    let (mut s, mut a) = signed_in(&e);
    let mut r = s.req("POST", "/auth/login/options");
    r.login = Some("stranger@github");
    assert_eq!(s.send(&r).status, 403);
    e.edit(|st| {
        st.meta
            .insert("answerers".into(), json!(["someone-else@github"]));
    });
    let got = s.post("/todo", json!({"id": id, "action": "done"}));
    assert_eq!(
        got.status, 403,
        "answerers is re-read on every action: {}",
        got.text
    );
    assert_eq!(s.sign_in(&mut a).status, 403);
}

#[test]
fn todo_actions_settle_only_cards_and_refuse_a_changed_card() {
    let e = Env::new();
    let done = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let skip = add_todo(&e, "Add the NPM publish token secret", &json!({}));
    let theirs = add_todo(&e, "Pick a name", &json!({"domain": "api"}));
    let (s, _a) = signed_in(&e);
    let page = s.get("/cards.json");
    let card = page.body["page"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["subject"] == format!("todo:{done}"))
        .unwrap()
        .clone();

    let r = s.post(
        "/todo",
        json!({"id": done, "action": "note", "text": "on it"}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    let r = s.post(
        "/todo",
        json!({"id": done, "action": "done", "card": "todo:1@stale"}),
    );
    assert_eq!(r.status, 409, "a card that changed is refused: {}", r.text);
    let r = s.post(
        "/todo",
        json!({"id": done, "action": "done", "card": card["id"]}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    let r = s.post("/todo", json!({"id": done, "action": "done"}));
    assert_eq!(
        r.status, 409,
        "a settled todo is no longer a card: {}",
        r.text
    );
    let r = s.post(
        "/todo",
        json!({"id": skip, "action": "skip", "text": "later"}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    let r = s.post("/todo", json!({"id": theirs, "action": "done"}));
    assert_eq!(
        r.status, 409,
        "a domain's own item is not the person's to settle: {}",
        r.text
    );
    let r = s.post("/todo", json!({"id": skip, "action": "rm"}));
    assert_eq!(r.status, 400);

    let st = e.state();
    let todos = st.list(Collection::Todos);
    let t = todos.iter().find(|t| t["id"] == done).unwrap();
    assert_eq!(t["done_via"], "page");
    assert_eq!(t["done_by"], ME);
    assert_eq!(t["done_auth"], "passkey");
    assert_eq!(t["notes"][0]["text"], "on it");
    let k = todos.iter().find(|t| t["id"] == skip).unwrap();
    assert_eq!(k["skipped"], "later");
    assert!(todos
        .iter()
        .find(|t| t["id"] == theirs)
        .unwrap()
        .get("done_at")
        .is_none());
    let inbox = st.list(Collection::Inbox);
    assert!(
        inbox
            .iter()
            .any(|m| m["from"] == format!("user (page, {ME})")),
        "with no thread to tell, central's inbox gets it: {inbox:?}"
    );
}

#[test]
fn a_decision_takes_an_offered_reply_or_free_words() {
    let e = Env::new();
    let one = add_decision(&e, "Require reviews on main?");
    let two = add_decision(&e, "Protect tags?");
    let (s, _a) = signed_in(&e);
    let r = s.post("/answer", json!({"id": one, "reply": "maybe"}));
    assert_eq!(r.status, 400, "{}", r.text);
    let r = s.post("/answer", json!({"id": one, "reply": "yes"}));
    assert_eq!(r.status, 200, "{}", r.text);
    let r = s.post("/answer", json!({"id": one, "reply": "no"}));
    assert_eq!(r.status, 409, "answered once: {}", r.text);
    let r = s.post(
        "/answer",
        json!({"id": two, "reply": "x".repeat(1001), "free": true}),
    );
    assert_eq!(r.status, 400, "{}", r.text);
    let r = s.post(
        "/answer",
        json!({"id": two, "reply": "  only release tags  ", "free": true}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    let st = e.state();
    let ds = st.list(Collection::Decisions);
    let d1 = ds.iter().find(|d| d["id"] == one).unwrap();
    assert_eq!(
        (d1["answer"].as_str(), d1["via"].as_str(), d1["by"].as_str()),
        (Some("yes"), Some("page"), Some(ME))
    );
    let d2 = ds.iter().find(|d| d["id"] == two).unwrap();
    assert_eq!(d2["answer"], "only release tags");
    assert_eq!(d2["free"], true);
}

fn git(dir: &Path, args: &[&str], e: &Env) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", e.dir.join("home/.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn accept_commits_the_status_change_to_the_branch_and_settles_the_todo() {
    let e = Env::new();
    let bare = e.dir.join("origin.git");
    let seed = e.dir.join("seed");
    let co = e.dir.join("co");
    fs::write(
        e.dir.join("home/.gitconfig"),
        format!(
            "[user]\n\tname = Page Test\n\temail = page@example.com\n[init]\n\tdefaultBranch = main\n[url \"{}\"]\n\tinsteadOf = https://github.com/o/r.git\n",
            bare.display()
        ),
    )
    .unwrap();
    git(
        &e.dir,
        &["init", "--bare", "-q", bare.to_str().unwrap()],
        &e,
    );
    git(&e.dir, &["init", "-q", seed.to_str().unwrap()], &e);
    fs::create_dir_all(seed.join("docs/rfc")).unwrap();
    fs::write(seed.join("README.md"), "x\n").unwrap();
    git(&seed, &["add", "."], &e);
    git(&seed, &["commit", "-qm", "init"], &e);
    git(
        &seed,
        &["remote", "add", "origin", bare.to_str().unwrap()],
        &e,
    );
    git(&seed, &["push", "-q", "origin", "main"], &e);
    git(&seed, &["checkout", "-qb", "rfc-5"], &e);
    fs::write(
        seed.join("docs/rfc/RFC-5-x.md"),
        "---\nStatus: Proposed\nDate: 2026-12-01\n---\n# 5 — X\n",
    )
    .unwrap();
    git(&seed, &["add", "."], &e);
    git(&seed, &["commit", "-qm", "RFC-5"], &e);
    git(&seed, &["push", "-q", "origin", "rfc-5"], &e);
    git(
        &e.dir,
        &[
            "clone",
            "-q",
            "https://github.com/o/r.git",
            co.to_str().unwrap(),
        ],
        &e,
    );

    let id = add_todo(
        &e,
        "Accept RFC-5",
        &json!({"accept": {"repo": co.to_str().unwrap(), "branch": "rfc-5", "record": "docs/rfc/RFC-5-x.md", "id": "RFC-5"}}),
    );
    let (s, mut a) = signed_in(&e);
    let body = json!({"id": id, "card": s.card_id(&format!("todo:{id}"))});
    let r = s.post("/accept", s.step_up(&mut a, "/accept", &body));
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["auth"], "passkey+stepup");
    let sha = r.body["commit"].as_str().unwrap().to_string();
    let shown = Command::new("git")
        .args([
            "-C",
            bare.to_str().unwrap(),
            "show",
            "rfc-5:docs/rfc/RFC-5-x.md",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&shown.stdout);
    assert!(text.contains("Status: Accepted"), "{text}");
    assert!(
        text.contains("Deciders: me"),
        "the decider is the clicker's GitHub login: {text}"
    );
    let tip = Command::new("git")
        .args(["-C", bare.to_str().unwrap(), "rev-parse", "rfc-5"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&tip.stdout).trim(), sha);
    let st = e.state();
    let t = st
        .list(Collection::Todos)
        .iter()
        .find(|t| t["id"] == id)
        .unwrap();
    assert_eq!(t["done_via"], "page", "{t}");
    assert_eq!(t["done_auth"], "passkey+stepup", "{t}");
    let run = e.store().events(Some("accept.run"), 0).unwrap();
    assert_eq!(run[0].payload["auth"], "passkey+stepup");
    let again = s.post("/accept", s.step_up(&mut a, "/accept", &body));
    assert_eq!(again.status, 409, "{}", again.text);
    let wts = Command::new("git")
        .args(["-C", co.to_str().unwrap(), "worktree", "list"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&wts.stdout).lines().count(),
        1,
        "the worktree is cleaned up"
    );
}

fn gate_pr(e: &Env, head: &str, approved: u64) {
    e.edit(|st| {
        st.list_mut(Collection::Prs).push(json!({"url": "https://github.com/o/r/pull/7", "repo": "o/r", "number": 7,
            "added": "2026-12-10T00:00:00+00:00", "domain": "api", "class": "ops", "needs_person": true,
            "title": "Release workflow", "head": head}));
    });
    let report = json!({"risk": {"class": "ops", "needs_person": true, "approvals": 1, "approved": approved,
        "matched_by": [{"path": ".github/workflows/release.yml", "pattern": ".github/workflows/**", "class": "ops"}]}});
    let runs = json!([{"name": "records", "conclusion": "NEUTRAL", "summary": "garita",
        "text": format!("```json\n{report}\n```"), "detailsUrl": "https://github.com/o/r/runs/1"}]);
    let pr = json!({"state": "OPEN", "mergedAt": null, "headRefOid": head,
        "commits": {"nodes": [{"commit": {"oid": head, "committedDate": "2026-12-10T00:00:00Z",
            "checkSuites": {"nodes": [{"checkRuns": {"nodes": runs}}]}}}]}});
    fs::write(
        e.dir.join("gh/graphql.json"),
        json!({"data": {"p0": {"pullRequest": pr}}}).to_string(),
    )
    .unwrap();
    fs::write(
        e.dir.join("gh/pr.json"),
        json!({"state": "OPEN", "headRefOid": head, "latestReviews": []}).to_string(),
    )
    .unwrap();
}

#[test]
fn approve_reviews_the_exact_head_of_a_gate_card_and_never_merges() {
    let e = Env::new();
    gate_pr(&e, HEAD, 0);
    let (s, mut a) = signed_in(&e);
    let card = s.card_id("pr:o/r#7");
    let page = s.get("/");
    assert_eq!(page.status, 200);
    assert!(page.text.contains("Approve aaaaaaa"), "{}", page.text);
    assert!(page
        .header("content-security-policy")
        .unwrap()
        .contains("script-src 'self'"));

    let other = "b".repeat(40);
    let body = json!({"subject": "pr:o/r#7", "head": other, "card": card});
    let r = s.post("/approve", s.step_up(&mut a, "/approve", &body));
    assert_eq!(r.status, 409, "another head is refused: {}", r.text);
    assert!(!e.gh_calls().contains("event=APPROVE"));

    e.edit(|st| {
        st.meta
            .insert("github_logins".into(), json!({ME: "someone"}));
    });
    let body = json!({"subject": "pr:o/r#7", "head": HEAD, "card": card});
    let r = s.post("/approve", s.step_up(&mut a, "/approve", &body));
    assert_eq!(
        r.status, 403,
        "only central's own gh login approves: {}",
        r.text
    );
    e.edit(|st| {
        st.meta.remove("github_logins");
    });

    let r = s.post("/approve", s.step_up(&mut a, "/approve", &body));
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["auth"], "passkey+stepup");
    let calls = e.gh_calls();
    assert!(
        calls.contains(&format!(
            "api -X POST repos/o/r/pulls/7/reviews -f event=APPROVE -f commit_id={HEAD}"
        )),
        "{calls}"
    );
    assert!(
        !calls.contains("pr merge"),
        "the page never merges: {calls}"
    );
    let events = e.store().events(Some("approve.done"), 0).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload["auth"], "passkey+stepup");
}

fn accept_todo(e: &Env, title: &str) -> i64 {
    add_todo(
        e,
        title,
        &json!({"accept": {"repo": "o/r", "branch": "rfc-5", "record": "docs/rfc/RFC-5-x.md", "id": "RFC-5"}}),
    )
}

fn step_up_refused(r: &Resp, what: &str) {
    assert_eq!(r.status, 401, "{what}: {}", r.text);
    assert_eq!(r.body["auth"], "step_up_required", "{what}: {}", r.text);
}

fn nothing_accepted_or_approved(e: &Env, ids: &[i64]) {
    assert!(
        !e.gh_calls().contains("event=APPROVE"),
        "no review was posted: {}",
        e.gh_calls()
    );
    assert!(
        e.store().events(Some("accept.run"), 0).unwrap().is_empty(),
        "no acceptance ran"
    );
    assert!(
        e.store()
            .events(Some("approve.done"), 0)
            .unwrap()
            .is_empty(),
        "no approval was logged"
    );
    let st = e.state();
    for id in ids {
        let t = st
            .list(Collection::Todos)
            .iter()
            .find(|t| t["id"] == *id)
            .unwrap()
            .clone();
        assert!(t.get("done_at").is_none(), "nothing was settled: {t}");
    }
}

#[test]
fn approve_and_accept_without_a_step_up_are_refused() {
    let e = Env::new();
    gate_pr(&e, HEAD, 0);
    let id = accept_todo(&e, "Accept RFC-5");
    let (s, mut a) = signed_in(&e);
    let approve = json!({"subject": "pr:o/r#7", "head": HEAD, "card": s.card_id("pr:o/r#7")});
    let accept = json!({"id": id, "card": s.card_id(&format!("todo:{id}"))});

    step_up_refused(&s.post("/approve", approve.clone()), "approve, no step-up");
    step_up_refused(&s.post("/accept", accept.clone()), "accept, no step-up");
    let mut junk = approve.clone();
    junk["stepup"] = json!({"attempt": "nope", "credential": {}});
    step_up_refused(&s.post("/approve", junk), "approve, junk step-up");

    let o = s.post("/auth/login/options", json!({}));
    let rcr: RequestChallengeResponse = serde_json::from_value(o.body["options"].clone()).unwrap();
    let cred = a
        .do_authentication(Url::parse(ORIGIN).unwrap(), rcr)
        .unwrap();
    let mut signin = accept;
    signin["stepup"] = json!({"attempt": o.body["attempt"], "credential": cred});
    step_up_refused(
        &s.post("/accept", signin),
        "a sign-in assertion is not a step-up",
    );

    let mut no_csrf = s.req("POST", "/auth/stepup/options");
    no_csrf.csrf = None;
    no_csrf.body = json!({"path": "/approve", "body": approve});
    assert_eq!(s.send(&no_csrf).status, 403, "options need the CSRF token");
    let r = s.post(
        "/auth/stepup/options",
        json!({"path": "/accept", "body": {"id": id}}),
    );
    assert_eq!(r.status, 403, "a step-up names its card: {}", r.text);
    let r = s.post(
        "/auth/stepup/options",
        json!({"path": "/todo", "body": {"id": id, "action": "done", "card": "x"}}),
    );
    assert_eq!(r.status, 403, "todos take no step-up: {}", r.text);

    nothing_accepted_or_approved(&e, &[id]);
}

#[test]
fn a_step_up_for_another_card_head_or_task_is_refused() {
    let e = Env::new();
    gate_pr(&e, HEAD, 0);
    let one = accept_todo(&e, "Accept RFC-5");
    let two = accept_todo(&e, "Accept RFC-6");
    let (mut s, mut a) = signed_in(&e);
    let card = s.card_id("pr:o/r#7");
    let approve = json!({"subject": "pr:o/r#7", "head": HEAD, "card": card});

    let other_head = s.step_up(
        &mut a,
        "/approve",
        &json!({"subject": "pr:o/r#7", "head": "b".repeat(40), "card": card}),
    );
    let mut sent = approve.clone();
    sent["stepup"] = other_head["stepup"].clone();
    step_up_refused(&s.post("/approve", sent), "a step-up for another head");

    let other_card = s.step_up(
        &mut a,
        "/approve",
        &json!({"subject": "pr:o/r#7", "head": HEAD, "card": "pr:o/r#7@old"}),
    );
    let mut sent = approve.clone();
    sent["stepup"] = other_card["stepup"].clone();
    step_up_refused(&s.post("/approve", sent), "a step-up for another card id");

    let for_one = s.step_up(
        &mut a,
        "/accept",
        &json!({"id": one, "card": s.card_id(&format!("todo:{one}"))}),
    );
    let mut sent = json!({"id": two, "card": s.card_id(&format!("todo:{two}"))});
    sent["stepup"] = for_one["stepup"].clone();
    step_up_refused(&s.post("/accept", sent), "a step-up for another task");

    let accept_one = s.step_up(
        &mut a,
        "/accept",
        &json!({"id": one, "card": s.card_id(&format!("todo:{one}"))}),
    );
    let mut sent = approve.clone();
    sent["stepup"] = accept_one["stepup"].clone();
    step_up_refused(&s.post("/approve", sent), "a step-up for another action");

    let made_before = s.step_up(&mut a, "/approve", &approve);
    assert_eq!(s.sign_in(&mut a).status, 200, "a second session");
    step_up_refused(
        &s.post("/approve", made_before),
        "a step-up made in another session",
    );

    nothing_accepted_or_approved(&e, &[one, two]);
}

#[test]
fn a_step_up_is_single_use() {
    let e = Env::new();
    gate_pr(&e, HEAD, 0);
    let (s, mut a) = signed_in(&e);
    let approve = json!({"subject": "pr:o/r#7", "head": HEAD, "card": s.card_id("pr:o/r#7")});
    let sent = s.step_up(&mut a, "/approve", &approve);
    let r = s.post("/approve", sent.clone());
    assert_eq!(r.status, 200, "{}", r.text);
    step_up_refused(&s.post("/approve", sent.clone()), "the same step-up again");

    let o = s.post(
        "/auth/stepup/options",
        json!({"path": "/approve", "body": approve}),
    );
    assert_eq!(o.status, 200, "{}", o.text);
    let mut stale = sent;
    stale["stepup"]["attempt"] = o.body["attempt"].clone();
    step_up_refused(
        &s.post("/approve", stale),
        "an old assertion on a new challenge",
    );
    let reviews = e
        .gh_calls()
        .lines()
        .filter(|l| l.contains("event=APPROVE"))
        .count();
    assert_eq!(reviews, 1, "one review for one step-up");
}

fn sha256_hex(s: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn a_minted_session_can_answer_and_mark_todos_but_not_approve_or_accept() {
    let e = Env::new();
    gate_pr(&e, HEAD, 0);
    let decision = add_decision(&e, "Require reviews on main?");
    let todo = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let accept = accept_todo(&e, "Accept RFC-5");
    let (real, mut a) = signed_in(&e);

    let dir = e.dir.join("home/.config/podio");
    let creds: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("passkeys.json")).unwrap()).unwrap();
    let cred = creds["credentials"][0]["id"].as_str().unwrap();
    let path = dir.join("page-sessions.json");
    let mut sessions: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let token = "minted-by-a-process-running-as-the-same-user";
    sessions["sessions"][sha256_hex(token)] =
        json!({"login": ME, "credential": cred, "created": 0, "expires": 4_102_444_800_i64});
    fs::write(&path, sessions.to_string()).unwrap();
    let mut s = e.serve();
    s.cookie = Some(token.to_string());
    let who = s.get("/whoami");
    assert_eq!(
        who.body["session"], true,
        "the minted session is live: {}",
        who.text
    );
    s.csrf = who.body["csrf"].as_str().map(str::to_string);

    let r = s.post("/answer", json!({"id": decision, "reply": "yes"}));
    assert_eq!(r.status, 200, "answers keep the session alone: {}", r.text);
    let r = s.post("/todo", json!({"id": todo, "action": "done"}));
    assert_eq!(r.status, 200, "todos keep the session alone: {}", r.text);

    let approve = json!({"subject": "pr:o/r#7", "head": HEAD, "card": s.card_id("pr:o/r#7")});
    let acc = json!({"id": accept, "card": s.card_id(&format!("todo:{accept}"))});
    step_up_refused(&s.post("/approve", approve.clone()), "minted approve");
    step_up_refused(&s.post("/accept", acc), "minted accept");
    let o = s.post(
        "/auth/stepup/options",
        json!({"path": "/approve", "body": approve}),
    );
    assert_eq!(o.status, 200, "a challenge is no use without the passkey");
    let borrowed = real.step_up(&mut a, "/approve", &approve);
    step_up_refused(
        &s.post("/approve", borrowed),
        "the real session's step-up from the minted session",
    );

    nothing_accepted_or_approved(&e, &[accept]);
    let st = e.state();
    let d = st
        .list(Collection::Decisions)
        .iter()
        .find(|d| d["id"] == decision)
        .unwrap()
        .clone();
    assert_eq!(d["auth"], "passkey");
}

#[test]
fn the_session_cookie_has_the_host_prefix_and_the_old_name_is_ignored() {
    let e = Env::new();
    let todo = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let mut s = e.serve();
    let mut a = authenticator();
    let code = e.ok("central", &["page", "passkeys", "--enroll-code"]);
    assert_eq!(s.enroll(&mut a, code["code"].as_str()).status, 200);
    let r = s.sign_in(&mut a);
    assert_eq!(r.status, 200, "{}", r.text);
    let cookie = r.header("set-cookie").unwrap();
    assert!(cookie.starts_with("__Host-podio_session="), "{cookie}");
    for attr in ["Secure", "Path=/", "HttpOnly", "SameSite=Strict"] {
        assert!(
            cookie.split("; ").any(|p| p == attr),
            "{cookie} lacks {attr}"
        );
    }
    assert!(
        !cookie.to_ascii_lowercase().contains("domain="),
        "a __Host- cookie has no Domain: {cookie}"
    );

    let mut old = s.req("GET", "/whoami");
    old.cookie_name = "podio_session";
    let who = s.send(&old);
    assert_eq!(who.body["session"], false, "{}", who.text);
    let mut old = s.req("POST", "/todo");
    old.cookie_name = "podio_session";
    old.body = json!({"id": todo, "action": "done"});
    let r = s.send(&old);
    assert_eq!(
        r.status, 401,
        "the old cookie name is not a session: {}",
        r.text
    );
    assert_eq!(
        s.post("/todo", json!({"id": todo, "action": "done"}))
            .status,
        200
    );
}

#[test]
fn the_page_renders_cards_merged_and_domain_items_and_streams_changes() {
    let e = Env::new();
    add_todo(
        &e,
        "Turn on <b>branch</b> protection",
        &json!({"category": "rulesets"}),
    );
    add_todo(&e, "Pick a name", &json!({"domain": "api"}));
    let s = e.serve();
    let page = s.get("/");
    assert_eq!(page.status, 200);
    assert!(
        page.text
            .contains("Turn on &lt;b&gt;branch&lt;/b&gt; protection"),
        "{}",
        page.text
    );
    assert!(page.text.contains("With the domains"), "{}", page.text);
    assert!(page.text.contains("Pick a name"));
    assert!(page.text.contains("data-action=\"done\""));
    let mut r = s.req("GET", "/");
    r.host = "evil.example";
    assert_eq!(s.send(&r).status, 403, "a rebound host gets nothing");
    let local = format!("127.0.0.1:{}", s.addr.rsplit(':').next().unwrap());
    let host: &'static str = Box::leak(local.into_boxed_str());
    r.host = host;
    assert_eq!(s.send(&r).status, 200, "this machine reads its own page");

    let mut stream = TcpStream::connect(&s.addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(stream, "GET /events HTTP/1.1\r\nHost: {HOST}\r\n\r\n").unwrap();
    let mut reader = BufReader::new(stream);
    let first = read_event(&mut reader);
    add_todo(&e, "Add the release secret", &json!({}));
    let started = std::time::Instant::now();
    let second = read_event(&mut reader);
    assert_ne!(first, second, "a change reaches the page");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "within two seconds or so"
    );
}

fn read_event(r: &mut BufReader<TcpStream>) -> String {
    let mut line = String::new();
    loop {
        line.clear();
        r.read_line(&mut line).unwrap();
        if let Some(d) = line.trim_end().strip_prefix("data: ") {
            return d.to_string();
        }
    }
}

fn verify_page(e: &Env, extra: &[&str]) -> (bool, Value) {
    let mut args = vec!["page", "verify"];
    args.extend_from_slice(extra);
    let o = e.run("central", &args);
    (
        o.status.success(),
        serde_json::from_slice(&o.stdout).unwrap_or(Value::Null),
    )
}

fn problem_of<'a>(report: &'a Value, reference: &str) -> Option<&'a str> {
    report["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["ref"] == reference)
        .and_then(|r| r["problem"].as_str())
}

fn doctor(e: &Env) -> Value {
    let o = e.run("central", &["doctor"]);
    serde_json::from_slice(&o.stdout).unwrap_or(Value::Null)
}

#[test]
fn unsigned_by_default_nothing_changes_and_doctor_says_nothing() {
    let e = Env::new();
    let id = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let (s, _a) = signed_in(&e);
    let who = s.get("/whoami");
    assert_eq!(who.body["signing"], false);
    assert_eq!(
        who.body["step_up"],
        json!(["/accept", "/approve", "/apply"])
    );
    let r = s.post("/todo", json!({"id": id, "action": "done"}));
    assert_eq!(r.status, 200, "{}", r.text);
    let st = e.state();
    let t = st
        .list(Collection::Todos)
        .iter()
        .find(|t| t["id"] == id)
        .unwrap();
    assert!(
        t.get("page_envelope").is_none(),
        "no envelope while page.sign is off"
    );
    assert!(!e.keys().exists(), "no key is made while page.sign is off");
    let d = doctor(&e);
    assert!(
        !d.to_string().contains("page records"),
        "doctor is silent without envelopes or page.verify_since: {d}"
    );
}

#[test]
fn a_signing_page_signs_every_action_and_binds_the_answer_to_the_passkey() {
    let e = Env::new();
    e.ok("central", &["config", "set", "page.sign", "true"]);
    let todo = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let dec = add_decision(&e, "Require reviews on main?");
    let (s, mut a) = signed_in(&e);
    let who = s.get("/whoami");
    assert_eq!(who.body["signing"], true, "{}", who.text);
    assert!(who.body["step_up"]
        .as_array()
        .unwrap()
        .contains(&json!("/answer")));

    let r = s.post(
        "/todo",
        json!({"id": todo, "action": "note", "text": "on it"}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    let r = s.post("/todo", json!({"id": todo, "action": "done"}));
    assert_eq!(r.status, 200, "{}", r.text);

    let card = s.card_id(&format!("decision:{dec}"));
    let body = json!({"id": dec, "reply": "yes", "card": card});
    let r = s.post("/answer", body.clone());
    assert_eq!(r.status, 401, "a signed answer needs a step-up: {}", r.text);
    assert_eq!(r.body["auth"], "step_up_required");
    let r = s.post("/answer", s.step_up(&mut a, "/answer", &body));
    assert_eq!(r.status, 200, "{}", r.text);

    let st = e.state();
    let d = st
        .list(Collection::Decisions)
        .iter()
        .find(|d| d["id"] == dec)
        .unwrap();
    let env = &d["page_envelope"];
    assert_eq!(
        (env["kind"].as_str(), env["login"].as_str()),
        (Some("answer"), Some(ME))
    );
    assert_eq!(env["action"], body);
    assert!(
        env["page"]["sig"].is_string() && env["assertion"]["signature"].is_string(),
        "{env}"
    );
    assert_eq!(d["auth"], "passkey+stepup");
    let t = st
        .list(Collection::Todos)
        .iter()
        .find(|t| t["id"] == todo)
        .unwrap();
    assert_eq!(t["page_envelope"]["action"]["action"], "done");
    assert_eq!(t["notes"][0]["page_envelope"]["action"]["action"], "note");

    let (ok, report) = verify_page(&e, &[]);
    assert!(ok, "{report}");
    assert_eq!(report["verified"], 4, "{report}");
    assert_eq!(
        report["isolated"], false,
        "same-user keys prove nothing yet"
    );
}

#[test]
fn verify_and_doctor_flag_a_forged_replayed_or_unsigned_page_record() {
    let e = Env::new();
    e.ok("central", &["config", "set", "page.sign", "true"]);
    let one = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let two = add_todo(&e, "Add the NPM publish token secret", &json!({}));
    let (s, _a) = signed_in(&e);
    for id in [one, two] {
        let r = s.post("/todo", json!({"id": id, "action": "done"}));
        assert_eq!(r.status, 200, "{}", r.text);
    }
    assert!(verify_page(&e, &[]).0);

    e.edit(|st| {
        let ts = st.list_mut(Collection::Todos);
        let i = ts.iter().position(|t| t["id"] == one).unwrap();
        let env = ts[i]["page_envelope"].clone();
        let mut forged = env.clone();
        forged["action"]["action"] = json!("skip");
        ts[i]["page_envelope"] = forged;
        let j = ts.iter().position(|t| t["id"] == two).unwrap();
        let mut copied = env;
        copied["action"]["id"] = json!(two);
        ts[j]["page_envelope"] = copied;
        let k = st.next_id();
        st.list_mut(Collection::Todos)
            .push(json!({"id": k, "title": "x",
            "since": "2026-12-10T00:00:00+00:00", "done_at": "2026-12-11T00:00:00+00:00",
            "done_via": "page", "done_by": ME, "done_auth": "passkey"}));
    });
    let (ok, report) = verify_page(&e, &[]);
    assert!(!ok, "{report}");
    let forged = problem_of(&report, &format!("todo:{one} done")).unwrap();
    assert!(forged.contains("doesn't verify"), "{forged}");
    let moved = problem_of(&report, &format!("todo:{two} done")).unwrap();
    assert!(moved.contains("doesn't verify"), "{moved}");
    assert_eq!(report["unsigned_before_since"], 1, "{report}");

    let (_, report) = verify_page(&e, &["--since", "2026-12-01T00:00:00Z"]);
    assert_eq!(report["unsigned_before_since"], 0, "{report}");
    let unsigned = report["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            r["problem"]
                .as_str()
                .is_some_and(|p| p.starts_with("unsigned"))
        })
        .count();
    assert_eq!(
        unsigned, 1,
        "the unsigned record counts from --since: {report}"
    );

    let d = doctor(&e);
    assert!(
        d["notes"]
            .to_string()
            .contains("page records in t don't verify"),
        "warn mode notes it: {d}"
    );
    assert!(
        !d["failed"].to_string().contains("page records in t verify"),
        "{d}"
    );
    e.ok("central", &["config", "set", "page.verify", "fail"]);
    let d = doctor(&e);
    assert!(
        d["failed"].to_string().contains("page records in t verify"),
        "fail mode fails: {d}"
    );
}

#[test]
fn a_copied_envelope_on_another_subject_is_a_replay() {
    let e = Env::new();
    e.ok("central", &["config", "set", "page.sign", "true"]);
    let one = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let two = add_todo(&e, "Add the NPM publish token secret", &json!({}));
    let (s, _a) = signed_in(&e);
    let r = s.post(
        "/todo",
        json!({"id": one, "action": "note", "text": "same"}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    e.edit(|st| {
        let ts = st.list_mut(Collection::Todos);
        let i = ts.iter().position(|t| t["id"] == one).unwrap();
        let note = ts[i]["notes"][0].clone();
        let j = ts.iter().position(|t| t["id"] == two).unwrap();
        ts[j]["notes"] = json!([note]);
    });
    let (ok, report) = verify_page(&e, &[]);
    assert!(!ok, "{report}");
    let p = problem_of(&report, &format!("todo:{two} note 1")).unwrap();
    assert!(
        p.contains("another action") || p.contains("same envelope"),
        "{p}"
    );
}

struct Broker {
    child: Child,
    socket: PathBuf,
}

impl Drop for Broker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn my_uid(e: &Env) -> u32 {
    use std::os::unix::fs::MetadataExt as _;
    fs::metadata(&e.dir).unwrap().uid()
}

fn broker(e: &Env, uid: u32) -> Broker {
    let socket = e.dir.join("run/page.sock");
    let mut child = e
        .cmd("central")
        .args(["page", "broker", "--socket"])
        .arg(&socket)
        .args(["--allow-uid", &uid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    assert_eq!(v["allow_uid"], uid, "broker didn't start: {line}");
    Broker { child, socket }
}

fn ask_broker(b: &Broker, req: &Value) -> Value {
    use std::os::unix::net::UnixStream;
    let mut s = UnixStream::connect(&b.socket).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    s.write_all(format!("{req}\n").as_bytes()).unwrap();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap_or(Value::Null)
}

#[test]
fn a_page_on_the_broker_never_opens_the_store_and_its_actions_verify() {
    let e = Env::new();
    let todo = add_todo(
        &e,
        "Turn on branch protection",
        &json!({"category": "rulesets"}),
    );
    let dec = add_decision(&e, "Require reviews on main?");
    let b = broker(&e, my_uid(&e));
    let nowhere = e.dir.join("no-store-here");
    let s = e.serve_with(
        &["--broker", b.socket.to_str().unwrap()],
        &[("PODIO_STATE_ROOT", &nowhere)],
    );
    let (s, mut a) = signed_in_on(&e, s);
    assert!(!nowhere.exists(), "the page made no store");
    assert_eq!(s.get("/whoami").body["signing"], true);

    let r = s.post("/todo", json!({"id": todo, "action": "done"}));
    assert_eq!(r.status, 200, "{}", r.text);
    let card = s.card_id(&format!("decision:{dec}"));
    let body = json!({"id": dec, "reply": "no", "card": card});
    let r = s.post("/answer", s.step_up(&mut a, "/answer", &body));
    assert_eq!(r.status, 200, "{}", r.text);

    let st = e.state();
    let d = st
        .list(Collection::Decisions)
        .iter()
        .find(|d| d["id"] == dec)
        .unwrap();
    assert_eq!(
        (d["answer"].as_str(), d["via"].as_str()),
        (Some("no"), Some("page"))
    );
    let t = st
        .list(Collection::Todos)
        .iter()
        .find(|t| t["id"] == todo)
        .unwrap();
    let env = t["page_envelope"].clone();
    assert_eq!(env["action"]["action"], "done");
    let acts = e.store().events(Some("page.act"), 0).unwrap();
    assert!(
        acts.iter()
            .any(|ev| ev.key.as_deref() == env["nonce"].as_str()),
        "the nonce is spent"
    );
    let added = e.store().events(Some("page.passkey_added"), 0).unwrap();
    assert!(
        added[0].payload["page_envelope"]["page"]["sig"].is_string(),
        "the enrollment is signed"
    );
    let (ok, report) = verify_page(&e, &[]);
    assert!(ok, "{report}");

    let again = ask_broker(&b, &json!({"verb": "act", "envelope": env}));
    assert_eq!(again["status"], 409, "a replay is refused: {again}");
    let mut forged = env.clone();
    forged["action"]["action"] = json!("skip");
    forged["nonce"] = json!("fresh-nonce");
    let r = ask_broker(&b, &json!({"verb": "act", "envelope": forged}));
    assert_eq!(r["status"], 403, "{r}");
    assert!(
        r["out"]["error"]
            .as_str()
            .unwrap()
            .contains("doesn't verify"),
        "{r}"
    );
    let mut unsigned = env;
    unsigned.as_object_mut().unwrap().remove("page");
    let r = ask_broker(&b, &json!({"verb": "act", "envelope": unsigned}));
    assert_eq!(r["status"], 403, "{r}");
}

#[test]
fn the_broker_refuses_a_caller_that_is_not_the_page_user() {
    let e = Env::new();
    let b = broker(&e, my_uid(&e) + 1);
    for req in [
        json!({"verb": "cards"}),
        json!({"verb": "act", "envelope": {}}),
    ] {
        let r = ask_broker(&b, &req);
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(r["status"], 403, "{r}");
        assert!(
            r["error"].as_str().unwrap().contains("not the page's user"),
            "{r}"
        );
    }
    use std::os::unix::fs::PermissionsExt as _;
    let mode = fs::metadata(&b.socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o660, "the socket is owner and group only");
}
