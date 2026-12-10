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
        for sub in ["bin", "gh", "home", "state", "tmp"] {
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
            .env("TMPDIR", self.dir.join("tmp"))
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

    fn serve(&self) -> Server {
        self.serve_on(&[ORIGIN])
    }

    fn serve_on(&self, origins: &[&str]) -> Server {
        let mut args = vec!["serve", "--port", "0"];
        for o in origins {
            args.extend(["--origin", o]);
        }
        let mut child = self
            .cmd("central")
            .args(args)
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
                r.cookie.as_ref().map(|c| format!("podio_session={c}")),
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

fn authenticator() -> WebauthnAuthenticator<SoftPasskey> {
    WebauthnAuthenticator::new(SoftPasskey::new(true))
}

/// A server with one enrolled passkey, signed in.
fn signed_in(e: &Env) -> (Server, WebauthnAuthenticator<SoftPasskey>) {
    let mut s = e.serve();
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

#[test]
fn serve_refuses_to_start_without_an_origin() {
    let e = Env::new();
    let o = e.run("central", &["serve", "--port", "0"]);
    assert!(!o.status.success(), "no --origin, no server");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("--origin"), "{err}");
    assert!(o.stdout.is_empty(), "nothing was listening");
}

#[test]
fn a_forged_host_from_loopback_is_refused_for_reads_and_actions() {
    let e = Env::new();
    let (s, _a) = signed_in(&e);
    let port = s.addr.rsplit(':').next().unwrap().to_string();
    let loopback = format!("127.0.0.1:{port}");
    for host in [
        "evil.example.ts.net",
        "page.example.ts.net:8443",
        "other.ts.net",
        "page.example.ts.net.evil.test",
    ] {
        for path in ["/", "/page.js", "/page.css", "/cards.json", "/whoami"] {
            let mut r = s.req("GET", path);
            r.host = host;
            let got = s.send(&r);
            assert_eq!(got.status, 403, "GET {path} as {host}: {}", got.text);
        }
        let origin = format!("https://{host}");
        for path in ["/answer", "/todo", "/auth/login/options", "/auth/logout"] {
            let mut r = s.req("POST", path);
            r.host = host;
            r.origin = Some(&origin);
            let got = s.send(&r);
            assert_eq!(got.status, 403, "POST {path} as {host}: {}", got.text);
        }
    }
    let mut r = s.req("GET", "/cards.json");
    r.host = &loopback;
    assert_eq!(s.send(&r).status, 200, "this machine may read");
    let mut r = s.req("POST", "/answer");
    r.host = &loopback;
    let got = s.send(&r);
    assert_eq!(got.status, 403, "but not act: {}", got.text);
}

#[test]
fn a_session_ends_at_its_ttl_on_the_server() {
    let e = Env::new();
    e.ok("central", &["config", "set", "page.session_ttl", "1s"]);
    let (s, _a) = signed_in(&e);
    let who = s.get("/whoami");
    assert!(who.body["session_expires"].is_string(), "{}", who.text);
    std::thread::sleep(Duration::from_millis(2100));
    let who = s.get("/whoami");
    assert_eq!(who.body["session"], false, "expired: {}", who.text);
    assert!(who.body["csrf"].is_null());
    let r = s.post("/answer", json!({"id": 1, "reply": "yes"}));
    assert_eq!(
        r.status, 401,
        "an expired cookie acts for nothing: {}",
        r.text
    );
}

#[test]
fn a_session_ttl_over_a_day_is_capped_at_a_day() {
    let e = Env::new();
    e.ok("central", &["config", "set", "page.session_ttl", "72h"]);
    let mut s = e.serve();
    let mut a = authenticator();
    let code = e.ok("central", &["page", "passkeys", "--enroll-code"]);
    assert_eq!(s.enroll(&mut a, code["code"].as_str()).status, 200);
    let r = s.sign_in(&mut a);
    assert_eq!(r.status, 200, "{}", r.text);
    let cookie = r.header("set-cookie").unwrap();
    assert!(cookie.contains("Max-Age=86400"), "{cookie}");
}

#[test]
fn a_session_dies_with_its_passkey() {
    let e = Env::new();
    let (s, _a) = signed_in(&e);
    let r = s.enroll(&mut authenticator(), None);
    assert_eq!(r.status, 200, "{}", r.text);
    let listed = e.ok("central", &["page", "passkeys", "--json"]);
    let first = listed[0]["id"].as_str().unwrap().to_string();
    assert_eq!(s.get("/whoami").body["session"], true);
    let o = e.run("central", &["page", "passkeys", "--remove", &first]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let who = s.get("/whoami");
    assert_eq!(who.body["session"], false, "{}", who.text);
    let r = s.post("/answer", json!({"id": 1, "reply": "yes"}));
    assert_eq!(r.status, 401, "{}", r.text);
}

#[test]
fn a_signature_counter_that_goes_backwards_is_refused() {
    let e = Env::new();
    let (mut s, mut a) = signed_in(&e);
    let path = e.dir.join("home/.config/podio/passkeys.json");
    let mut doc: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    fn raise(v: &mut Value) -> usize {
        match v {
            Value::Object(m) => {
                let mut n = 0;
                if let Some(c) = m.get_mut("counter") {
                    *c = json!(1000);
                    n += 1;
                }
                n + m.values_mut().map(raise).sum::<usize>()
            }
            Value::Array(xs) => xs.iter_mut().map(raise).sum(),
            _ => 0,
        }
    }
    assert_eq!(raise(&mut doc), 1, "{doc}");
    fs::write(&path, doc.to_string()).unwrap();
    let r = s.sign_in(&mut a);
    assert_eq!(r.status, 403, "a cloned key is refused: {}", r.text);
    assert!(r.text.contains("sign-in refused"), "{}", r.text);
}

#[test]
fn removing_a_passkey_needs_a_session_and_the_person_or_central() {
    let e = Env::new();
    let (s, _a) = signed_in(&e);
    let mut anon = s.req("POST", "/auth/passkey/remove");
    anon.cookie = None;
    anon.csrf = None;
    anon.body = json!({"id": "whatever"});
    assert_eq!(s.send(&anon).status, 401, "no session, no removal");

    let e = Env::new();
    let (mut s, mut a) = signed_in(&e);
    assert_eq!(s.sign_in(&mut a).status, 200);
    let r = s.enroll(&mut authenticator(), None);
    assert_eq!(r.status, 200, "{}", r.text);
    let id = e.ok("central", &["page", "passkeys", "--json"])[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let o = e.run("domain/api", &["page", "passkeys", "--remove", &id]);
    assert!(!o.status.success(), "an agent can't remove a passkey");
    assert_eq!(
        e.ok("central", &["page", "passkeys", "--json"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let o = e.run("central", &["page", "passkeys", "--remove", &id]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let state = e.state();
    let changes = state.list(Collection::Changes);
    assert!(
        changes.iter().any(|c| {
            let t = c["text"].as_str().unwrap_or_default();
            t.starts_with("Passkey removed") && t.contains("by central")
        }),
        "the log names who removed it: {changes:?}"
    );
    s.cookie = None;
}

#[test]
fn a_sign_in_flood_cannot_keep_the_real_login_out() {
    let e = Env::new();
    let (mut s, mut a) = signed_in(&e);
    let first = s.post("/auth/login/options", json!({}));
    assert_eq!(first.status, 200, "{}", first.text);
    for i in 0..300 {
        let r = s.post("/auth/login/options", json!({}));
        assert_eq!(r.status, 200, "attempt {i}: {}", r.text);
    }
    let rcr: RequestChallengeResponse =
        serde_json::from_value(first.body["options"].clone()).unwrap();
    let cred = a
        .do_authentication(Url::parse(ORIGIN).unwrap(), rcr)
        .unwrap();
    let r = s.post(
        "/auth/login",
        json!({"attempt": first.body["attempt"], "credential": cred}),
    );
    assert_eq!(r.status, 403, "the oldest was dropped: {}", r.text);
    let r = s.sign_in(&mut a);
    assert_eq!(r.status, 200, "the real sign-in still works: {}", r.text);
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
    let (s, _a) = signed_in(&e);
    let r = s.post("/accept", json!({"id": id}));
    assert_eq!(r.status, 200, "{}", r.text);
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
    let again = s.post("/accept", json!({"id": id}));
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
    let (s, _a) = signed_in(&e);
    let page = s.get("/");
    assert_eq!(page.status, 200);
    assert!(page.text.contains("Approve aaaaaaa"), "{}", page.text);
    assert!(page
        .header("content-security-policy")
        .unwrap()
        .contains("script-src 'self'"));

    let other = "b".repeat(40);
    let r = s.post("/approve", json!({"subject": "pr:o/r#7", "head": other}));
    assert_eq!(r.status, 409, "another head is refused: {}", r.text);
    assert!(!e.gh_calls().contains("event=APPROVE"));

    e.edit(|st| {
        st.meta
            .insert("github_logins".into(), json!({ME: "someone"}));
    });
    let r = s.post("/approve", json!({"subject": "pr:o/r#7", "head": HEAD}));
    assert_eq!(
        r.status, 403,
        "only central's own gh login approves: {}",
        r.text
    );
    e.edit(|st| {
        st.meta.remove("github_logins");
    });

    let r = s.post("/approve", json!({"subject": "pr:o/r#7", "head": HEAD}));
    assert_eq!(r.status, 200, "{}", r.text);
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

const CI: &str = "name: ci\non: push\njobs:\n  test:\n    runs-on: ubuntu-latest\n";

fn out(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// An origin whose default branch turns Apply on and a working branch `fix-ci` with a commit of
/// its own, a checkout of it, and a todo whose Apply card (made by `podio todo add --apply`)
/// changes the CI workflow. Returns the origin, the seed clone, the checkout and the todo id.
fn apply_setup(e: &Env) -> (PathBuf, PathBuf, PathBuf, i64) {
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
    let cfg = "page:\n  apply: true\n  accept: true\n  merge: true\n";
    fs::write(
        e.dir.join("gh/contents.json"),
        json!({"content": base64_std(cfg)}).to_string(),
    )
    .unwrap();
    git(&e.dir, &["init", "--bare", "-q", bare.to_str().unwrap()], e);
    git(&e.dir, &["init", "-q", seed.to_str().unwrap()], e);
    fs::create_dir_all(seed.join(".github/workflows")).unwrap();
    fs::create_dir_all(seed.join(".podio")).unwrap();
    fs::write(seed.join(".podio/config.yml"), cfg).unwrap();
    fs::write(seed.join(".github/workflows/ci.yml"), CI).unwrap();
    fs::write(seed.join("README.md"), "x\n").unwrap();
    git(&seed, &["add", "."], e);
    git(&seed, &["commit", "-qm", "init"], e);
    git(
        &seed,
        &["remote", "add", "origin", bare.to_str().unwrap()],
        e,
    );
    git(&seed, &["push", "-q", "origin", "main"], e);
    git(&seed, &["checkout", "-qb", "fix-ci"], e);
    fs::write(seed.join("README.md"), "x\ny\n").unwrap();
    git(&seed, &["commit", "-qam", "readme"], e);
    git(&seed, &["push", "-q", "origin", "fix-ci"], e);
    fs::write(
        seed.join(".github/workflows/ci.yml"),
        format!("{CI}    timeout-minutes: 10\n"),
    )
    .unwrap();
    let patch = format!("{}\n", out(&seed, &["diff"]));
    git(&seed, &["checkout", "--", "."], e);
    let patch_file = e.dir.join("change.patch");
    fs::write(&patch_file, patch).unwrap();
    git(
        &e.dir,
        &[
            "clone",
            "-q",
            "https://github.com/o/r.git",
            co.to_str().unwrap(),
        ],
        e,
    );
    let added = e.ok(
        "central",
        &[
            "todo",
            "add",
            "Give CI a timeout",
            "--why",
            "runs hang",
            "--apply",
            co.to_str().unwrap(),
            "fix-ci",
            patch_file.to_str().unwrap(),
        ],
    );
    (bare, seed, co, added["id"].as_i64().unwrap())
}

/// The todo's card on the served page, once its Apply check has run.
fn apply_card(s: &Server, id: i64) -> Value {
    for _ in 0..100 {
        let doc = s.get("/cards.json").body;
        let card = doc["page"]["cards"]
            .as_array()
            .and_then(|cs| cs.iter().find(|c| c["subject"] == format!("todo:{id}")))
            .cloned();
        if let Some(c) = card.filter(|c| c.get("apply_check").is_some()) {
            return c;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("no Apply card for todo {id}");
}

fn apply_body(card: &Value, id: i64) -> Value {
    json!({"id": id, "sha256": card["apply"]["sha256"], "head": card["apply_check"]["head"],
           "card": card["id"]})
}

fn leftovers(e: &Env, co: &Path) -> (usize, Vec<String>) {
    let wts = out(co, &["worktree", "list"]).lines().count();
    let tmp = fs::read_dir(e.dir.join("tmp"))
        .unwrap()
        .flatten()
        .map(|d| d.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("podio-apply"))
        .collect();
    (wts, tmp)
}

#[test]
fn apply_commits_the_patch_to_the_branch_at_the_shown_head_and_cleans_up() {
    let e = Env::new();
    let (bare, _seed, co, id) = apply_setup(&e);
    let (s, _a) = signed_in(&e);
    let card = apply_card(&s, id);
    let tip = out(&bare, &["rev-parse", "fix-ci"]);
    assert_eq!(card["actions"][0], "apply", "{card}");
    assert_eq!(card["category"], "workflows");
    assert_eq!(card["apply_check"]["ok"], true, "{card}");
    assert_eq!(card["apply_check"]["head"], tip.as_str());
    let page = s.get("/").text;
    assert!(
        page.contains(&format!("Apply to fix-ci at {}", &tip[..7])),
        "the button names the branch and head: {page}"
    );
    assert!(
        page.contains("timeout-minutes: 10"),
        "the page shows the patch"
    );

    let r = s.post("/apply", apply_body(&card, id));
    assert_eq!(r.status, 200, "{}", r.text);
    let sha = r.body["commit"].as_str().unwrap().to_string();
    assert_eq!(out(&bare, &["rev-parse", "fix-ci"]), sha);
    assert_eq!(
        out(&bare, &["rev-parse", "fix-ci^"]),
        tip,
        "on the shown head"
    );
    let ci = out(&bare, &["show", "fix-ci:.github/workflows/ci.yml"]);
    assert!(ci.contains("timeout-minutes: 10"), "{ci}");
    let msg = out(&bare, &["log", "-1", "--format=%B", "fix-ci"]);
    assert!(msg.starts_with("Give CI a timeout"), "{msg}");
    assert!(
        msg.contains(&format!("Applied-from-page: todo {id}, sha256 ")),
        "{msg}"
    );
    assert!(msg.contains("Applied-by: me"), "{msg}");
    assert_eq!(
        out(&bare, &["diff", "--name-only", "fix-ci^", "fix-ci"]),
        ".github/workflows/ci.yml",
        "only the patch's file changed"
    );
    assert_eq!(
        leftovers(&e, &co),
        (1, vec![]),
        "worktree and temp files removed"
    );

    let st = e.state();
    let t = st
        .list(Collection::Todos)
        .iter()
        .find(|t| t["id"] == id)
        .unwrap();
    assert_eq!(
        (&t["done_via"], &t["done_by"], &t["done_auth"]),
        (&json!("page"), &json!(ME), &json!("passkey")),
        "{t}"
    );
    let events = String::from_utf8_lossy(&e.run("central", &["log", "--json"]).stdout).into_owned();
    assert!(events.contains("apply.done"), "{events}");
    let again = s.post("/apply", apply_body(&card, id));
    assert_eq!(again.status, 409, "{}", again.text);
}

#[test]
fn apply_refuses_no_session_another_patch_a_changed_card_and_a_moved_head() {
    let e = Env::new();
    let (bare, seed, co, id) = apply_setup(&e);
    let (s, _a) = signed_in(&e);
    let card = apply_card(&s, id);
    let body = apply_body(&card, id);

    let mut r = s.req("POST", "/apply");
    r.cookie = None;
    r.csrf = None;
    r.body = body.clone();
    let r = s.send(&r);
    assert_eq!(r.status, 401, "no session: {}", r.text);
    let mut r = s.req("POST", "/apply");
    r.csrf = None;
    r.body = body.clone();
    let r = s.send(&r);
    assert_eq!(r.status, 403, "no CSRF token: {}", r.text);
    let mut r = s.req("POST", "/apply");
    r.origin = Some("https://evil.example");
    r.body = body.clone();
    let r = s.send(&r);
    assert_eq!(r.status, 403, "a foreign origin: {}", r.text);

    let mut other = body.clone();
    other["sha256"] = json!("0".repeat(64));
    let r = s.post("/apply", other);
    assert_eq!(r.status, 409, "another patch: {}", r.text);
    assert!(r.text.contains("not the one the page showed"), "{}", r.text);

    let mut unbound = body.clone();
    unbound.as_object_mut().unwrap().remove("card");
    let r = s.post("/apply", unbound);
    assert_eq!(r.status, 400, "the card id is required: {}", r.text);

    let mut stale = body.clone();
    stale["card"] = json!(format!("todo:{id}@2000-01-01T00:00:00+00:00"));
    let r = s.post("/apply", stale);
    assert_eq!(r.status, 409, "another card id: {}", r.text);
    assert!(r.text.contains("card changed"), "{}", r.text);

    let mut other_head = body.clone();
    other_head["head"] = json!("b".repeat(40));
    let r = s.post("/apply", other_head);
    assert_eq!(r.status, 409, "a head the card didn't show: {}", r.text);
    assert!(r.text.contains("card changed"), "{}", r.text);

    e.edit(|st| {
        let t = st
            .list_mut(Collection::Todos)
            .iter_mut()
            .find(|t| t["id"] == id)
            .unwrap();
        t["why"] = json!("a different reason");
    });
    let r = s.post("/apply", body.clone());
    assert_eq!(r.status, 409, "the card's words changed: {}", r.text);
    assert!(r.text.contains("card changed"), "{}", r.text);
    e.edit(|st| {
        let t = st
            .list_mut(Collection::Todos)
            .iter_mut()
            .find(|t| t["id"] == id)
            .unwrap();
        t["why"] = json!("runs hang");
    });

    fs::write(seed.join("README.md"), "x\ny\nz\n").unwrap();
    git(&seed, &["commit", "-qam", "more"], &e);
    git(&seed, &["push", "-q", "origin", "fix-ci"], &e);
    let moved = out(&bare, &["rev-parse", "fix-ci"]);
    let r = s.post("/apply", body);
    assert_eq!(r.status, 409, "a moved head: {}", r.text);
    assert!(r.text.contains("moved"), "{}", r.text);
    assert_eq!(
        out(&bare, &["rev-parse", "fix-ci"]),
        moved,
        "nothing pushed"
    );
    assert_eq!(leftovers(&e, &co), (1, vec![]));
    let st = e.state();
    let t = st
        .list(Collection::Todos)
        .iter()
        .find(|t| t["id"] == id)
        .unwrap();
    assert!(t.get("done_at").is_none(), "still open: {t}");
    let events = String::from_utf8_lossy(&e.run("central", &["log", "--json"]).stdout).into_owned();
    assert!(events.contains("apply.failed"), "{events}");
}

#[test]
fn a_looser_policy_waits_for_the_page_answer_and_a_stricter_one_applies_at_once() {
    let e = Env::new();
    let policy = |e: &Env| e.ok("central", &["policy"]);
    let r = e.ok("central", &["config", "deploy=auto"]);
    let first = r["awaiting_page"][0]["decision"].as_i64().unwrap();
    assert_eq!(policy(&e)["deploy"], "ask", "not applied until confirmed");
    let o = e.run(
        "central",
        &["decision", "answer", &first.to_string(), "apply"],
    );
    assert!(!o.status.success(), "chat can't confirm a relaxation");

    let (s, _a) = signed_in(&e);
    let cards = s.get("/cards.json").body;
    let card = cards["page"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["subject"] == format!("decision:{first}"))
        .cloned()
        .unwrap_or_else(|| panic!("a policy decision is always a card: {cards}"));
    assert_eq!(card["category"], "policy");
    assert_eq!(card["actions"], json!(["answer"]));

    let r = s.post(
        "/answer",
        json!({"id": first, "reply": "apply", "free": true}),
    );
    assert_eq!(r.status, 400, "offered replies only: {}", r.text);
    let r = s.post(
        "/answer",
        json!({"id": first, "reply": "keep ask", "card": card["id"]}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(policy(&e)["deploy"], "ask", "kept");

    let r = e.ok("central", &["config", "deploy=auto"]);
    let second = r["awaiting_page"][0]["decision"].as_i64().unwrap();
    assert_eq!(policy(&e)["deploy"], "ask");
    let r = s.post("/answer", json!({"id": second, "reply": "apply"}));
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["applied"], json!([second]), "{}", r.text);
    let st = e.state();
    assert_eq!(st.meta["deploy"], "auto");
    let via = &st.meta["policy_via"]["deploy"];
    assert_eq!(
        (&via["via"], &via["by"], &via["decision"]),
        (&json!("page"), &json!(ME), &json!(second)),
        "{via}"
    );
    let d = st
        .list(Collection::Decisions)
        .iter()
        .find(|d| d["id"] == second)
        .unwrap();
    assert!(d.get("applied_at").is_some(), "{d}");

    let r = e.ok("central", &["config", "deploy=ask"]);
    assert!(r.get("awaiting_page").is_none(), "{r}");
    assert_eq!(policy(&e)["deploy"], "ask", "stricter applies at once");
}

const NEW_HOST: &str = "podio.example.ts.net:18782";
const NEW_ORIGIN: &str = "https://podio.example.ts.net:18782";

/// A request to one of the server's two names, with the given cookie and CSRF token.
fn on(
    s: &Server,
    path: &'static str,
    (host, origin): (&'static str, &'static str),
    cookie: Option<&str>,
    body: Value,
) -> Resp {
    let mut r = s.req(if path == "/whoami" { "GET" } else { "POST" }, path);
    r.host = host;
    r.origin = Some(origin);
    r.cookie = cookie.map(str::to_string);
    r.csrf = cookie.map(|c| csrf_of(s, (host, origin), c));
    r.body = body;
    s.send(&r)
}

fn csrf_of(s: &Server, (host, origin): (&'static str, &'static str), cookie: &str) -> String {
    let mut r = s.req("GET", "/whoami");
    r.host = host;
    r.origin = Some(origin);
    r.cookie = Some(cookie.to_string());
    s.send(&r).body["csrf"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_default()
}

fn enroll_on(
    s: &Server,
    site: (&'static str, &'static str),
    a: &mut WebauthnAuthenticator<SoftPasskey>,
    cookie: Option<&str>,
    code: Option<&str>,
) -> Resp {
    let o = on(s, "/auth/register/options", site, cookie, json!({}));
    if o.status != 200 {
        return o;
    }
    let ccr: CreationChallengeResponse = serde_json::from_value(o.body["options"].clone()).unwrap();
    let cred = a.do_registration(Url::parse(site.1).unwrap(), ccr).unwrap();
    on(
        s,
        "/auth/register",
        site,
        cookie,
        json!({"attempt": o.body["attempt"], "credential": cred, "code": code}),
    )
}

/// Signs in on one name; the session cookie it set.
fn sign_in_on(
    s: &Server,
    site: (&'static str, &'static str),
    a: &mut WebauthnAuthenticator<SoftPasskey>,
) -> String {
    let o = on(s, "/auth/login/options", site, None, json!({}));
    assert_eq!(o.status, 200, "{}", o.text);
    let rcr: RequestChallengeResponse = serde_json::from_value(o.body["options"].clone()).unwrap();
    let cred = a
        .do_authentication(Url::parse(site.1).unwrap(), rcr)
        .unwrap();
    let r = on(
        s,
        "/auth/login",
        site,
        None,
        json!({"attempt": o.body["attempt"], "credential": cred}),
    );
    assert_eq!(r.status, 200, "{}", r.text);
    let c = r.header("set-cookie").unwrap();
    let pair = c.split(';').next().unwrap();
    pair.split_once('=').unwrap().1.to_string()
}

#[test]
fn an_old_and_a_new_name_serve_side_by_side_each_with_its_own_passkeys_and_sessions() {
    let e = Env::new();
    let s = e.serve_on(&[NEW_ORIGIN, ORIGIN]);
    let old = (HOST, ORIGIN);
    let new = (NEW_HOST, NEW_ORIGIN);
    let mut a = authenticator();
    let code = e.ok("central", &["page", "passkeys", "--enroll-code"]);
    assert!(code.get("rp_id").is_none(), "{code}");
    let r = enroll_on(&s, old, &mut a, None, code["code"].as_str());
    assert_eq!(r.status, 200, "{}", r.text);
    let old_cookie = sign_in_on(&s, old, &mut a);
    assert_eq!(
        on(&s, "/whoami", old, Some(&old_cookie), json!({})).body["session"],
        true
    );

    let who = on(&s, "/whoami", new, Some(&old_cookie), json!({}));
    assert_eq!(
        who.body["session"], false,
        "the old name's cookie opens nothing here: {}",
        who.text
    );
    assert!(who.body["csrf"].is_null());
    assert_eq!(who.body["first_enrollment"], true, "{}", who.text);
    assert_eq!(
        who.body["enroll_command"],
        "podio page passkeys --enroll-code --origin https://podio.example.ts.net:18782"
    );
    let mut forged = s.req("POST", "/auth/register/options");
    forged.host = NEW_HOST;
    forged.origin = Some(NEW_ORIGIN);
    forged.cookie = Some(old_cookie.clone());
    forged.csrf = Some(csrf_of(&s, old, &old_cookie));
    let r = s.send(&forged);
    assert_eq!(
        r.status, 403,
        "a replayed cookie can't add a passkey: {}",
        r.text
    );
    assert!(
        r.text
            .contains("--enroll-code --origin https://podio.example.ts.net:18782"),
        "{}",
        r.text
    );
    let mut act = forged.clone();
    act.path = "/answer";
    act.body = json!({"id": 1, "reply": "yes"});
    assert_eq!(s.send(&act).status, 401, "nor act");
    let r = on(&s, "/auth/login/options", new, None, json!({}));
    assert_eq!(
        r.status, 403,
        "the old passkey isn't for this name: {}",
        r.text
    );

    let refused = e.run("central", &["page", "passkeys", "--enroll-code"]);
    assert!(
        !refused.status.success(),
        "a passkey exists: no machine-wide code"
    );
    let refused = e.run(
        "domain/api",
        &["page", "passkeys", "--enroll-code", "--origin", NEW_ORIGIN],
    );
    assert!(!refused.status.success(), "only central or the person");
    let code = e.ok(
        "central",
        &["page", "passkeys", "--enroll-code", "--origin", NEW_ORIGIN],
    );
    assert_eq!(code["rp_id"], "podio.example.ts.net");
    assert_eq!(code["open"], NEW_ORIGIN);
    let code = code["code"].as_str().unwrap().to_string();
    let r = enroll_on(&s, old, &mut authenticator(), None, Some(&code));
    assert_eq!(
        r.status, 403,
        "a code for the new name doesn't enroll on the old: {}",
        r.text
    );

    let mut b = authenticator();
    let r = enroll_on(&s, new, &mut b, None, Some(&code));
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["first"], true);
    let new_cookie = sign_in_on(&s, new, &mut b);
    assert_eq!(
        on(&s, "/whoami", new, Some(&new_cookie), json!({})).body["session"],
        true
    );
    assert_eq!(
        on(&s, "/whoami", old, Some(&new_cookie), json!({})).body["session"],
        false,
        "and the new cookie opens nothing on the old name"
    );
    let r = enroll_on(&s, new, &mut authenticator(), None, Some(&code));
    assert_eq!(r.status, 403, "the code was used up: {}", r.text);
    let refused = e.run(
        "central",
        &["page", "passkeys", "--enroll-code", "--origin", NEW_ORIGIN],
    );
    assert!(!refused.status.success(), "the new name has a passkey now");

    let again = sign_in_on(&s, old, &mut a);
    assert_eq!(
        on(&s, "/whoami", old, Some(&again), json!({})).body["session"],
        true,
        "the old name still signs in, for a rollback"
    );
    let listed = e.ok("central", &["page", "passkeys", "--json"]);
    let mut rps: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["rp_id"].as_str().unwrap())
        .collect();
    rps.sort_unstable();
    assert_eq!(rps, ["page.example.ts.net", "podio.example.ts.net"]);
    let state = e.state();
    let changes = state.list(Collection::Changes);
    assert!(
        changes.iter().any(|c| c["text"]
            .as_str()
            .unwrap_or_default()
            .contains("first page passkey on podio.example.ts.net")),
        "{changes:?}"
    );
}
