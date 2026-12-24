#!/usr/bin/env node
// The status page in a real browser while its store changes under it: nothing the person is doing may
// move, reset or be lost, and the document is never replaced. Needs Node 22+ and a Chromium: `CHROME`,
// or one that Playwright installed. Runs a page server of its own on a temporary store.
//
//   cargo build -p podio-cli && node scripts/page_browser_test.mjs [--shots DIR] [case ...]
import { spawn, execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const PODIO = resolve(process.env.PODIO_BIN || "target/debug/podio");
const args = process.argv.slice(2);
const shotsAt = args.indexOf("--shots");
const SHOTS = shotsAt >= 0 ? resolve(args.splice(shotsAt, 2)[1]) : null;
const ME = "me@github";
const HEAD = "a".repeat(40), HEAD2 = "b".repeat(40);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function chrome() {
  if (process.env.CHROME) return process.env.CHROME;
  const root = join(homedir(), ".cache/ms-playwright");
  const found = (existsSync(root) ? readdirSync(root) : []).sort().reverse().flatMap((d) => [
    join(root, d, "chrome-linux64/chrome"), join(root, d, "chrome-linux/chrome"),
    join(root, d, "chrome-headless-shell-linux64/chrome-headless-shell"),
  ]).find(existsSync);
  if (!found) throw new Error("no Chromium: set CHROME to one");
  return found;
}
const freePort = () => new Promise((ok) => {
  const s = net.createServer().listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => ok(port)); });
});

const GH = `#!/bin/sh
d="$FAKE_GH_DIR"
echo "$*" >> "$d/calls"
case "$1 $2" in
  "api user") echo me ;;
  "api graphql") case "$*" in *isInMergeQueue*) cat "$d/mergestate.json" ;; *) echo '{"data":{}}' ;; esac ;;
  "pr checks") echo "no required checks reported on the 'x' branch" >&2; exit 1 ;;
  "pr merge"|"pr comment") exit 0 ;;
  "repo view") echo '{"squashMergeAllowed": true}' ;;
  "api -H") echo "+a line" ;;
  "api repos/o/r/contents/.podio/config.yml") cat "$d/contents.json" ;;
  "api repos/o/r") echo main ;;
  "pr view") case "$*" in *"--jq .baseRefName"*) echo main ;; *) cat "$d/pr.json" ;; esac ;;
  "pr list") echo '[]' ;;
  "api -X") case "$*" in *event=APPROVE*) [ -e "$d/on-approve" ] && sh "$d/on-approve" "$*" >/dev/null ;; esac; echo '{}' ;;
  "api --paginate") case "$*" in *rules/branches*) echo '[]' ;; *) exit 1 ;; esac ;;
  *) exit 1 ;;
esac
`;

/** A temporary store, a page server on it, and a door in front that can shut or change what it serves. */
class Site {
  more = [];
  base = "";
  async start() {
    this.dir = mkdtempSync(join(tmpdir(), "podio-page-test-"));
    for (const d of ["bin", "gh", "home", "state", "tmp"]) mkdirSync(join(this.dir, d));
    writeFileSync(join(this.dir, "bin/gh"), GH);
    chmodSync(join(this.dir, "bin/gh"), 0o755);
    const content = Buffer.from("page:\n  accept: true\n  merge: true\n").toString("base64");
    writeFileSync(join(this.dir, "gh/contents.json"), JSON.stringify({ content }));
    this.pr(HEAD);
    this.port = await freePort();
    this.origin = `http://localhost:${this.port}`;
    this.podio("note", "start");
    this.podio("config", `answerers=${ME}`);
    await this.serve();
    this.sockets = new Set();
    this.rewrite = (html) => html;
    this.pages = 0;
    this.door = http.createServer((q, a) => this.pass(q, a));
    this.door.on("connection", (s) => { this.sockets.add(s); s.on("close", () => this.sockets.delete(s)); });
    await this.open();
  }
  pr(head, review = "APPROVED", merged = false) {
    writeFileSync(join(this.dir, "gh/pr.json"), JSON.stringify({
      url: "https://github.com/o/r/pull/7", state: "OPEN", headRefOid: head, baseRefName: "main", reviewDecision: review,
      author: { login: "someone" }, latestReviews: [], mergeable: "MERGEABLE", additions: 3, deletions: 1, changedFiles: 1,
      files: [{ path: "src/a.rs", additions: 3, deletions: 1 }], statusCheckRollup: [],
    }));
    writeFileSync(join(this.dir, "gh/mergestate.json"), JSON.stringify({
      data: { repository: { pullRequest: { state: merged ? "MERGED" : "OPEN", headRefOid: head, isInMergeQueue: false, mergeCommit: merged ? { oid: "c".repeat(40) } : null, autoMergeRequest: null } } },
    }));
  }
  env() {
    return {
      PATH: `${join(this.dir, "bin")}:${process.env.PATH}`, TZ: "UTC", HOME: join(this.dir, "home"), TMPDIR: join(this.dir, "tmp"),
      PODIO_STATE_ROOT: join(this.dir, "state"), PODIO_SCOPE: "t", PODIO_ACTOR: "central", FAKE_GH_DIR: join(this.dir, "gh"),
    };
  }
  podio(...a) {
    const out = execFileSync(PODIO, a, { env: this.env(), encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    try { return JSON.parse(out); } catch { return out; }
  }
  git(dir, ...a) { return execFileSync("git", ["-C", dir, ...a], { env: this.env(), encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim(); }
  /** A repo with a proposed record on branch `rfc-5`: its origin, a clone to push from and a checkout. */
  repo() {
    const [bare, seed, co] = ["origin.git", "seed", "co"].map((d) => join(this.dir, d)), record = "docs/rfc/RFC-5-x.md";
    writeFileSync(join(this.dir, "home/.gitconfig"), `[user]\n\tname = Page Test\n\temail = page@example.com\n[init]\n\tdefaultBranch = main\n[url "${bare}"]\n\tinsteadOf = https://github.com/o/r.git\n`);
    this.git(this.dir, "init", "--bare", "-q", bare);
    this.git(this.dir, "init", "-q", seed);
    mkdirSync(join(seed, "docs/rfc"), { recursive: true });
    writeFileSync(join(seed, "README.md"), "x\n");
    const push = (branch) => { this.git(seed, "add", "."); this.git(seed, "commit", "-qm", "change"); this.git(seed, "push", "-q", bare, branch); };
    push("main");
    this.git(seed, "checkout", "-qb", "rfc-5");
    const write = (why) => writeFileSync(join(seed, record), `---\nStatus: Proposed\nDate: 2026-12-01\n---\n# 5 — X\n\n## Decision\n\n${why}\n`);
    write("We adopt X.");
    push("rfc-5");
    this.git(this.dir, "clone", "-q", "https://github.com/o/r.git", co);
    return { co, record, change: (why) => { write(why); push("rfc-5"); return this.git(seed, "rev-parse", "HEAD"); } };
  }
  todo(title, ...more) { const t = this.podio("todo", "add", title, "--why", "It is waiting.", ...more); return t.id; }
  async serve() {
    this.server = spawn(PODIO, ["serve", "--port", "0", "--origin", this.origin, ...this.more], { env: this.env(), stdio: ["ignore", "pipe", "inherit"] });
    const line = await new Promise((ok, no) => { this.server.stdout.once("data", (d) => ok(String(d))); this.server.once("exit", () => no(new Error("the page server stopped"))); });
    this.inner = Number(JSON.parse(line.split("\n")[0]).listening.split(":").pop());
  }
  /** Waits until the server's page has every card the store holds. */
  async built() {
    const open = this.podio("todo", "list").length + this.podio("decision", "list").length;
    for (let i = 0; i < 200; i++) {
      const doc = await (await fetch(`http://127.0.0.1:${this.inner}${this.base}/cards.json`)).json();
      if (doc.page?.cards?.length === open) return;
      await sleep(50);
    }
    throw new Error("the server never drew every card");
  }
  async kill() { const gone = new Promise((r) => this.server.once("exit", r)); this.server.kill("SIGKILL"); await gone; }
  /** What the door does itself: `(request) => {status, body}`, or nothing to let it through. */
  answer = () => null;
  slow = 0;
  pass(q, a) {
    const own = this.answer(q);
    if (own) { a.writeHead(own.status, { "content-type": "application/json" }); a.end(JSON.stringify(own.body || {})); return; }
    const headers = { ...q.headers, "tailscale-user-login": ME };
    const up = http.request({ host: "127.0.0.1", port: this.inner, path: q.url, method: q.method, headers }, (r) => {
      if (!(r.headers["content-type"] || "").startsWith("text/html")) {
        setTimeout(() => { a.writeHead(r.statusCode, r.headers); r.on("error", () => a.destroy()).pipe(a); }, q.method === "POST" ? this.slow : 0);
        return;
      }
      this.pages++;
      let body = "";
      r.setEncoding("utf8").on("data", (d) => { body += d; }).on("end", async () => {
        await this.gate;
        const h = { ...r.headers };
        delete h["content-length"];
        a.writeHead(r.statusCode, h);
        a.end(this.rewrite(body));
      });
    });
    up.on("error", () => a.destroy());
    a.on("close", () => up.destroy());
    q.pipe(up);
  }
  open() { return new Promise((r) => this.door.listen(this.port, "127.0.0.1", r)); }
  async shut() { const done = new Promise((r) => this.door.close(r)); for (const s of this.sockets) s.destroy(); await done; }
  async stop() {
    if (this.server) await this.kill();
    if (this.door) await this.shut();
    rmSync(this.dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
}

/** One tab, driven over the DevTools protocol. */
class Tab {
  static async launch(dir) {
    const proc = spawn(chrome(), ["--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run", "--remote-debugging-port=0", `--user-data-dir=${join(dir, "chrome")}`, "about:blank"], { stdio: ["ignore", "ignore", "pipe"], detached: true });
    const url = await new Promise((ok, no) => {
      let err = "";
      proc.stderr.on("data", (d) => { err += d; const m = err.match(/ws:\/\/\S+/); if (m) ok(m[0]); });
      proc.once("exit", () => no(new Error("the browser stopped: " + err)));
    });
    const list = await (await fetch(`http://${new URL(url).host}/json/list`)).json();
    const t = new Tab();
    t.proc = proc;
    t.ws = new WebSocket(list.find((x) => x.type === "page").webSocketDebuggerUrl);
    await new Promise((ok) => t.ws.addEventListener("open", ok));
    t.n = 0;
    t.waits = new Map();
    t.gone = null;
    // A browser that goes away answers nothing more: what waits on it fails now, and so does the rest.
    const ended = (why) => {
      t.gone ??= new Error("the browser went away: " + why);
      for (const w of t.waits.values()) w.no(t.gone);
      t.waits.clear();
    };
    t.ws.addEventListener("close", () => ended("its connection closed"));
    proc.once("exit", (code, signal) => ended(signal ? "killed by " + signal : "exit " + code));
    t.loads = 0;
    t.errors = [];
    t.ws.addEventListener("message", (m) => {
      const d = JSON.parse(m.data);
      if (d.id) { const w = t.waits.get(d.id); t.waits.delete(d.id); if (d.error) w.no(new Error(d.error.message)); else w.ok(d.result); }
      if (d.method === "Page.javascriptDialogOpening") t.send("Page.handleJavaScriptDialog", { accept: true, promptText: "Test key" }).catch(() => {});
      if (d.method === "Page.loadEventFired") t.loads++;
      if (d.method === "Runtime.exceptionThrown") t.errors.push(d.params.exceptionDetails.exception?.description || d.params.exceptionDetails.text);
      if (d.method === "Runtime.consoleAPICalled" && d.params.type === "error") t.errors.push(d.params.args.map((a) => a.description || a.value).join(" "));
    });
    for (const d of ["Page", "Runtime", "DOM"]) await t.send(d + ".enable");
    await t.send("WebAuthn.enable");
    t.auth = (await t.send("WebAuthn.addVirtualAuthenticator", { options: {
      protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true,
    } })).authenticatorId;
    return t;
  }
  send(method, params = {}) {
    if (this.gone) return Promise.reject(this.gone);
    const id = ++this.n;
    return new Promise((ok, no) => { this.waits.set(id, { ok, no }); this.ws.send(JSON.stringify({ id, method, params })); });
  }
  async ev(expression) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true });
    if (r.exceptionDetails) throw new Error(expression + "\n" + (r.exceptionDetails.exception?.description || r.exceptionDetails.text));
    return r.result.value;
  }
  async until(expression, what = expression, ms = 30000) {
    const end = Date.now() + ms;
    const at = Date.now();
    while (Date.now() < end) {
      if (await this.ev(expression)) { if (process.env.TRACE) console.log(`     ${Date.now() - at} ms: ${what.slice(-90)}`); return; }
      await sleep(50);
    }
    throw new Error("waited for: " + what);
  }
  async size(phone, dark = false) {
    this.phone = phone;
    await this.send("Emulation.setDeviceMetricsOverride", { width: phone ? 390 : 1280, height: phone ? 780 : 860, deviceScaleFactor: phone ? 2 : 1, mobile: phone });
    await this.send("Emulation.setTouchEmulationEnabled", { enabled: phone });
    await this.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }] });
  }
  async go(url) {
    await this.site.built();
    // Another tab of the same page changes only the hash, which loads nothing.
    await this.send("Page.navigate", { url: "about:blank" });
    const n = this.loads;
    await this.send("Page.navigate", { url });
    await this.loaded(n);
    await this.until("!!document.querySelector('.uk-session') && document.readyState === 'complete'");
    await sleep(300);
  }
  async loaded(before) {
    for (const end = Date.now() + 30000; this.loads === before; await sleep(20)) {
      if (this.gone) throw this.gone;
      if (Date.now() > end) throw new Error("the page never loaded");
    }
  }
  at(sel) { return this.ev(`(() => { const e = ${sel}; e.scrollIntoViewIfNeeded(); const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; })()`); }
  async down(sel) {
    const [x, y] = await this.at(sel);
    this.point = [x, y];
    if (this.phone) return this.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    return this.send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", clickCount: 1 });
  }
  async up() {
    const [x, y] = this.point;
    if (this.phone) return this.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    return this.send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", clickCount: 1 });
  }
  async click(sel) { await this.down(sel); await this.up(); await sleep(50); }
  away() { return this.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 5, y: 5 }); }
  type(text) { return this.send("Input.insertText", { text }); }
  async shot(name) {
    if (!SHOTS) return;
    mkdirSync(SHOTS, { recursive: true });
    const { data } = await this.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(SHOTS, name + ".png"), Buffer.from(data, "base64"));
  }
  /** Marks the document and remembers each node, so a case can tell a kept one from a copy. */
  mark() {
    return this.ev(`(() => { window.__mark = Math.random(); window.__loads = performance.timeOrigin; window.__n = {};
      for (const e of document.querySelectorAll(".uk-session, .detail-item")) window.__n[(e.dataset.for ? "i " : "r ") + (e.dataset.for || e.dataset.id).split("@")[0]] = e; return true; })()`);
  }
  async same(...subjects) {
    assert.ok(await this.ev("typeof window.__mark === 'number' && window.__loads === performance.timeOrigin"), "the document was replaced");
    for (const s of subjects) for (const k of ["r", "i"]) {
      assert.ok(await this.ev(`(() => { const e = __n["${k} ${s}"]; return !!e && e.isConnected; })()`), `the ${k === "r" ? "row" : "detail"} of ${s} was replaced`);
    }
  }
  /** Ends the browser with its helper processes, which would write its folder again. */
  async close() {
    this.ws.close();
    const over = this.proc.exitCode !== null || this.proc.signalCode !== null;
    const gone = over ? null : new Promise((r) => this.proc.once("exit", r));
    try { process.kill(-this.proc.pid, "SIGKILL"); } catch (e) { if (e.code !== "ESRCH") throw e; }
    await gone;
  }
}

const row = (id) => `document.querySelector('.uk-session[data-id*="todo:${id}@"], .uk-session[data-id*="decision:${id}@"]')`;
const item = (id) => `document.querySelector('.detail-item[data-for*="todo:${id}@"], .detail-item[data-for*="decision:${id}@"]')`;
const button = (id, action) => `${item(id)}.querySelector('button.act[data-action="${action}"]:not([data-free])')`;
const decision = (site, title, ...more) => site.podio("decision", "add", "--title", title, "--what", "What it asks.", "--why", "Why it asks.", "--recommend", "yes", "--reply", "yes", "--reply", "no", ...more).id;

async function signIn(site, tab) {
  await tab.go(site.origin + (site.base || "/") + "#more");
  const { code } = site.podio("page", "passkeys", "--enroll-code");
  await tab.until("!!document.querySelector('#enroll-code')");
  await tab.ev(`document.querySelector('#enroll-code').value = ${JSON.stringify(code)}`);
  await tab.click("document.querySelector('#auth .uk-btn--primary')");
  await tab.until("[...document.querySelectorAll('#account')].some((e) => e.textContent.includes('Signed in as'))", "a session");
}
/** Leaves the next passkey prompt open until `confirmPrompt`; the authenticator then answers it. */
const holdPrompt = (tab) => tab.ev(`(() => { window.__gets = window.__ended = 0; const real = navigator.credentials.get.bind(navigator.credentials);
  const pressed = new Promise((ok) => { window.__confirm = ok; });
  navigator.credentials.get = (o) => { __gets++; return pressed.then(() => real(o)).finally(() => __ended++); }; return true; })()`);
const confirmPrompt = (tab) => tab.ev("__confirm(), true");

/** Writes down every place `sel` takes on the screen, frame by frame, and each action that is posted. */
const watchPlace = (tab, sel) => tab.ev(`(() => { const e = ${sel}; window.__e = e; window.__places = [];
  window.__run = (window.__run || 0) + 1; const run = __run;
  const look = () => { if (run !== __run) return; if (e.isConnected) { const r = e.getBoundingClientRect(), at = [r.left, r.top]; const last = __places.at(-1); if (!last || last[0] !== at[0] || last[1] !== at[1]) __places.push(at); } requestAnimationFrame(look); };
  look();
  if (!window.__posts) { window.__posts = []; const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && !window.__other) __posts.push(JSON.parse(o.body).action || String(u)); return real(u, o); }; }
  __posts.length = 0; return true; })()`);
async function keptPlace(tab, what) {
  const places = await tab.ev("__places"), [x, y] = places[0];
  for (const [a, b] of places) assert.ok(Math.abs(a - x) <= 1 && Math.abs(b - y) <= 1, `${what}: it moved from ${x},${y} to ${a},${b}`);
}
/** A note left on `id` from another tab of the same person. */
const noteFromElsewhere = async (tab, id, text = "from another tab") => assert.equal(await tab.ev(`(async () => { window.__other = true; try { const me = await (await fetch("/whoami")).json();
  return (await fetch("/todo", { method: "POST", headers: { "Content-Type": "application/json", "X-Podio": "1", "X-Podio-Csrf": me.csrf },
    body: JSON.stringify({ id: "${id}", action: "note", text: ${JSON.stringify(text)}, card: ${item(id)}.dataset.for }) })).status; } finally { window.__other = false; } })()`), 200);
const noted = (id) => `!!${item(id)}?.querySelector(".note")`;
const actedOnce = async (tab, id, what) => {
  await tab.until(`!${row(id)} || ${row(id)}.dataset.acted !== undefined`, `${what}: Done to act`);
  await sleep(300);
  assert.deepEqual(await tab.ev("__posts"), ["done"], `${what}: once`);
  assert.ok(!(await tab.ev("document.querySelector('#notices').textContent")).includes("just changed"), `${what}: a press that reached its button isn't told off`);
};
const move = (tab, x, y) => tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
async function showItem(site, tab, id) {
  await tab.ev("sessionStorage.clear()");
  await tab.go(site.origin + "/#needs");
  await tab.click(row(id) + ".querySelector('.uk-session__title')");
  if (!tab.phone) await tab.away();
  await tab.until(`!${button(id, "done")}.disabled`);
  await sleep(1000);
}

const CASES = {
  async "a note arriving never moves Done from under the pointer"(site, tab) {
    site.todo("The first one");
    await signIn(site, tab);
    for (const how of ["on it", "beside it", "mid-press"]) {
      const id = site.todo(`Pointer ${how}`), done = button(id, "done");
      await showItem(site, tab, id);
      const [x, y] = await tab.at(done), under = await tab.ev(`${done}.getBoundingClientRect().bottom`);
      await watchPlace(tab, done);
      if (how === "beside it") await move(tab, x, under + 14);
      else await move(tab, x, y);
      if (how === "mid-press") await tab.down(done);
      await noteFromElsewhere(tab, id);
      await sleep(2500);
      await keptPlace(tab, how);
      if (how === "mid-press") await tab.up();
      else await tab.click(done);
      await actedOnce(tab, id, how);
      await keptPlace(tab, how);
    }
    // Moving away lets it in at once.
    const id = site.todo("Pointer moves away"), done = button(id, "done");
    await showItem(site, tab, id);
    const [x, y] = await tab.at(done);
    await move(tab, x, y);
    await noteFromElsewhere(tab, id);
    await tab.until("document.querySelector('.detail__pos').textContent.includes('new version waiting')");
    await tab.shot("held-under-the-pointer-desktop");
    assert.ok(!(await tab.ev(noted(id))));
    await tab.away();
    await tab.until(noted(id), "the note, once the pointer is away", 1500);
  },

  async "a note arriving never moves Done from under a finger"(site, tab) {
    site.todo("The first one");
    await signIn(site, tab);
    await tab.size(true);
    const touch = (type, x, y) => tab.send("Input.dispatchTouchEvent", { type, touchPoints: type === "touchEnd" ? [] : [{ x, y }] });
    for (const how of ["on it", "as it lifts"]) {
      const id = site.todo(`Finger ${how}`), done = button(id, "done");
      await showItem(site, tab, id);
      const [x, y] = await tab.at(done);
      if (how === "as it lifts") await noteFromElsewhere(tab, id);
      await touch("touchStart", x, y);
      await watchPlace(tab, done);
      if (how === "on it") {
        await noteFromElsewhere(tab, id);
        await sleep(2500);
      }
      await keptPlace(tab, how);
      await touch("touchEnd");
      await actedOnce(tab, id, how);
      if (how === "on it") await keptPlace(tab, how);
    }
    // Beside it: the finger rests near Done, then lifts, and only then does the note come in.
    const id = site.todo("Finger beside it"), done = button(id, "done");
    await showItem(site, tab, id);
    await watchPlace(tab, done);
    const [x, top] = await tab.ev(`(() => { const r = ${done}.getBoundingClientRect(); return [r.left + r.width / 2, r.top]; })()`);
    await touch("touchStart", x, top - 10);
    await noteFromElsewhere(tab, id);
    await sleep(2500);
    await keptPlace(tab, "beside it");
    await touch("touchEnd");
    await tab.until(noted(id), "the note, once the finger is away", 3000);
    // While they scroll, nothing on the screen moves but by their scrolling.
    const b = site.todo("Scrolled", ...Array.from({ length: 40 }, (_, i) => ["--step", `Step ${i} to take`]).flat());
    await showItem(site, tab, b);
    await tab.ev(`document.querySelector("#detail").scrollTop = 500; window.__li = [...${item(b)}.querySelectorAll("li")][25]; window.__off = () => __li.getBoundingClientRect().top + document.querySelector("#detail").scrollTop; window.__was = __off(); true`);
    await touch("touchStart", 200, 600);
    await touch("touchMove", 200, 560);
    await noteFromElsewhere(tab, b);
    for (let i = 0; i < 12; i++) { await touch("touchMove", 200, 540 - i * 10); await sleep(150); }
    assert.ok(Math.abs(await tab.ev("__off() - __was")) <= 1, "held while they scroll");
    await touch("touchEnd");
    await tab.until(noted(b), "the note, once they stop", 3000);
  },

  async "a note arriving never moves Done while it has keyboard focus"(site, tab) {
    const id = site.todo("The only one"), done = button(id, "done");
    await signIn(site, tab);
    await showItem(site, tab, id);
    const key = async (k, code, text) => { for (const type of ["keyDown", "keyUp"]) await tab.send("Input.dispatchKeyEvent", { type, key: k, code: k, windowsVirtualKeyCode: code, ...(text && type === "keyDown" ? { text } : {}) }); };
    await key("Tab", 9);
    await tab.ev(`${done}.focus()`);
    assert.ok(await tab.ev(`${done}.matches(":focus-visible")`));
    await watchPlace(tab, done);
    await noteFromElsewhere(tab, id);
    await sleep(2500);
    await keptPlace(tab, "focused");
    await key("Enter", 13, "\r");
    await actedOnce(tab, id, "focused");
  },

  async "a pointer at rest doesn't freeze the page, and what comes in moves nothing under it"(site, tab) {
    site.todo("The first one");
    await signIn(site, tab);
    const id = site.todo("Rested on"), done = button(id, "done");
    await showItem(site, tab, id);
    const [x, y] = await tab.at(done);
    await watchPlace(tab, done);
    await move(tab, x, y);
    await noteFromElsewhere(tab, id, "a long note ".repeat(30));
    await sleep(6000);
    assert.ok(!(await tab.ev(noted(id))), "held at first");
    await tab.until(noted(id), "the note, though the pointer stays", 9000);
    await sleep(500);
    await keptPlace(tab, "at rest");
    await tab.shot("came-in-around-a-resting-pointer-desktop");
    await tab.click(done);
    await actedOnce(tab, id, "at rest");
    // A header that grows, with the pointer on a row's button at the top of the page.
    const b = site.todo("Another one"), act = row(b) + ".querySelector('.row-act')";
    await showItem(site, tab, b);
    const [rx, ry] = await tab.at(act);
    await watchPlace(tab, act);
    await move(tab, rx, ry);
    site.rewrite = (h) => h.replace(/(<h1 class="headline">)[^<]*/, "$1" + "A long headline that wraps over several lines of the page. ".repeat(8));
    site.todo("Something to read the page again for");
    await sleep(5000);
    await keptPlace(tab, "headline, held");
    await tab.until("document.querySelector('.headline').textContent.includes('several lines')", "the headline, though the pointer stays", 10000);
    await sleep(500);
    await keptPlace(tab, "headline, at rest");
    await tab.shot("headline-around-a-resting-pointer-desktop");
    // What would move a button sideways can't be made up for by scrolling: it waits, and says so.
    const d = decision(site, "Ship it?"), no = `[...${item(d)}.querySelectorAll('button.act[data-reply]')].find((x) => x.dataset.reply === "no")`;
    await tab.ev("sessionStorage.clear()");
    await tab.go(site.origin + "/#needs");
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.until(`!${no}.disabled`);
    await sleep(1000);
    const [nx, ny] = await tab.at(no);
    await watchPlace(tab, no);
    await move(tab, nx, ny);
    site.podio("decision", "set", String(d), "--reply", "yes, as soon as it is green", "--reply", "no");
    await sleep(13000);
    await keptPlace(tab, "sideways");
    assert.ok(await tab.ev("document.querySelector('.detail__pos').textContent.includes('new version waiting')"));
    await tab.away();
    await tab.until(`${item(d)}.textContent.includes("as soon as it is green")`, "the new answers", 1500);
  },

  async "the sign-in box never moves a button under the pointer"(site, tab) {
    const a = site.todo("First task"), act = row(a) + ".querySelector('.row-act')";
    await signIn(site, tab);
    await showItem(site, tab, a);
    const me = await tab.ev("(async () => (await fetch('/whoami')).json())()");
    const [x, y] = await tab.at(act);
    await watchPlace(tab, act);
    await move(tab, x, y);
    // The session ended elsewhere: the box at the top says so when the window gets focus again.
    site.answer = (q) => (q.url === "/whoami" ? { status: 200, body: { ...me, session: false, csrf: null } } : null);
    await tab.ev("window.dispatchEvent(new Event('focus')), true");
    await sleep(2500);
    await keptPlace(tab, "the sign-in box, held");
    const shown = "document.querySelector('#auth').textContent.includes('Sign in with your passkey')";
    assert.ok(!(await tab.ev(shown)));
    await tab.until(shown, "the box, though the pointer stays", 12000);
    await sleep(300);
    await keptPlace(tab, "the sign-in box, at rest");
    assert.equal(await tab.ev("document.querySelectorAll('#auth .uk-btn--primary').length"), 1, "drawn once");
  },

  async "a new row never moves the row button under the pointer"(site, tab) {
    const a = site.todo("First task"), act = row(a) + ".querySelector('.row-act')";
    await signIn(site, tab);
    await showItem(site, tab, a);
    const [x, y] = await tab.at(act);
    await watchPlace(tab, act);
    await move(tab, x, y);
    const b = site.todo("Second task");
    await tab.until("document.querySelector('#new-rows').textContent === '1 new' && !document.querySelector('#new-rows').hidden");
    await sleep(1500);
    await keptPlace(tab, "a new row");
    await tab.until(`!!${row(b)}`, "the row, though the pointer stays", 12000);
    await sleep(300);
    await keptPlace(tab, "a new row, at rest");
    await tab.shot("new-row-around-a-resting-pointer-desktop");
    await tab.click(act);
    await tab.click(act);
    await actedOnce(tab, a, "a row's own button");
  },

  async "a reply being typed keeps its text, cursor and place"(site, tab) {
    const a = site.todo("First task"), b = site.todo("Second task");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await tab.click(item(a) + ".querySelector('details.free summary')");
    await tab.click(item(a) + ".querySelector('textarea[data-field=note]')");
    await tab.type("hello world");
    await tab.ev("document.activeElement.setSelectionRange(5, 5)");
    await tab.away();
    await tab.mark();
    const state = `(() => { const t = document.activeElement; return [t.dataset.field, t.value, t.selectionStart, t.selectionEnd, Math.round(t.getBoundingClientRect().top), Math.round(t.getBoundingClientRect().left), t.closest("details").open].join("|"); })()`;
    const before = await tab.ev(state);
    const c = site.todo("A third task");
    await tab.until(`!!${row(c)}`, "the new row");
    site.podio("todo", "set", String(b), "The second task, renamed");
    await tab.until(`${row(b)}.textContent.includes("renamed")`, "the renamed row");
    assert.equal(await tab.ev(state), before);
    site.podio("todo", "set", String(a), "--why", "It is waiting, and now for a much longer reason than it was before, one that takes several lines in the detail. ".repeat(4));
    await tab.until(`${item(a)}.textContent.includes("much longer reason")`, "the open item's own change");
    assert.equal(await tab.ev(state), before, "an update to the item itself moves nothing in it");
    assert.ok(await tab.ev("document.documentElement.scrollHeight <= innerHeight"), "the page doesn't grow under it");
    await tab.type(",");
    assert.equal(await tab.ev("document.activeElement.value"), "hello, world");
    await tab.same(`todo:${a}`, `todo:${b}`);
    await tab.shot("typing-while-updating-desktop");
  },

  async "an open item changes quietly, and one that is over stays until they move on"(site, tab) {
    const a = site.todo("First task"), b = site.todo("Second task");
    await tab.go(site.origin + "/#needs");
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await tab.click(item(a) + ".querySelector('details.free summary')");
    await tab.away();
    await tab.mark();
    await tab.ev(`window.__said = []; new MutationObserver((ms) => { for (const m of ms) { const e = m.target.nodeType === 1 ? m.target : m.target.parentElement; const live = e && e.closest("[aria-live], [role=status], [role=alert]"); if (live && live.getAttribute("aria-live") !== "off" && !live.hidden && live.textContent.trim()) __said.push(live.textContent); } }).observe(document.body, { subtree: true, childList: true, characterData: true })`);
    site.podio("todo", "set", String(a), "First task, reworded");
    await tab.until(`${item(a)}.textContent.includes("reworded")`);
    assert.ok(await tab.ev(`!${item(a)}.hidden && ${item(a)}.querySelector("details.free").open`), "its section stays open");
    site.podio("todo", "done", String(a));
    await tab.until("document.querySelector('.detail__pos').textContent === 'This is done'");
    assert.ok(await tab.ev(`!${item(a)}.hidden && ${row(a)}.hasAttribute("data-gone")`));
    assert.equal(await tab.ev("document.title.match(/^\\((\\d+)\\)/)[1]"), "1", "what is over isn't counted");
    assert.deepEqual(await tab.ev("__said"), [], "nothing is announced for an update they didn't ask for");
    await tab.same(`todo:${a}`, `todo:${b}`);
    await tab.shot("this-is-done-desktop");
    await tab.click(row(b) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.until(`!${row(a)} && !${item(a)}`, "it goes once they move on");
    site.podio("todo", "done", String(b));
    await tab.until("document.querySelector('.detail__pos').textContent === 'This is done'");
    await tab.click("document.querySelector('.detail__next')");
    await tab.away();
    await tab.until("!document.querySelector('.uk-session')", "the last one goes too");
    const c = site.todo("After an empty list");
    await tab.until(`!!${row(c)} && !${item(c)}.hidden`, "and the next one is shown");
    await tab.same();
  },

  async "a selection isn't lost, and the new version comes once it is let go"(site, tab) {
    const a = site.todo("First task");
    await tab.go(site.origin + "/#needs");
    await tab.mark();
    await tab.ev(`getSelection().selectAllChildren(${item(a)}.querySelector(".uk-prose"))`);
    const text = await tab.ev("getSelection().toString()");
    site.podio("todo", "set", String(a), "First task, reworded", "--why", "Another reason.");
    const c = site.todo("Another task");
    await tab.until(`!!${row(c)}`);
    assert.equal(await tab.ev("getSelection().toString()"), text);
    assert.ok(await tab.ev(`!${row(a)}.textContent.includes("reworded")`), "a card changes whole or not at all");
    await tab.until("document.querySelector('.detail__pos').textContent.includes('new version waiting')", "a quiet sign of it");
    await tab.shot("new-version-waiting-desktop");
    await tab.ev("getSelection().removeAllRanges()");
    await tab.until(`${item(a)}.textContent.includes("Another reason") && ${row(a)}.textContent.includes("reworded") && !document.querySelector(".detail__pos").textContent.includes("waiting")`);
    await tab.same(`todo:${a}`);
  },

  async "new rows wait for a scrolled phone, and a button brings them in"(site, tab) {
    const ids = [];
    for (let i = 0; i < 14; i++) ids.push(site.todo(`Task number ${i}`));
    await tab.size(true);
    await tab.go(site.origin + "/#needs");
    await tab.mark();
    await tab.ev("window.scrollTo(0, 400)");
    const places = "[...document.querySelectorAll('.uk-session')].map((r) => [r.dataset.id, r.getBoundingClientRect().top])";
    const still = async (was) => {
      const now = await tab.ev(places);
      assert.deepEqual(now.map((r) => r[0]), was.map((r) => r[0]), "the rows stay in their order");
      for (const [i, [id, top]] of now.entries()) assert.ok(Math.abs(top - was[i][1]) <= 1, `${id} moved from ${was[i][1]} to ${top}`);
    };
    await sleep(300);
    const before = await tab.ev(places);
    const n1 = site.todo("New one"), n2 = site.todo("New two");
    await tab.until("document.querySelector('#new-rows').textContent === '2 new' && !document.querySelector('#new-rows').hidden");
    await sleep(1500);
    await still(before);
    assert.equal(await tab.ev("document.querySelector('[data-view-count=needs]').textContent"), "16", "the tab counts them");
    await tab.shot("two-new-phone-light");
    await tab.size(true, true);
    await tab.shot("two-new-phone-dark");
    // One above goes: the rows on the screen stay where they are, and it only dims.
    site.podio("todo", "done", String(ids[13]));
    await tab.until(`${row(ids[13])}.hasAttribute("data-gone")`);
    await still(before);
    await tab.click("document.querySelector('#new-rows')");
    await tab.until(`!!${row(n1)} && !!${row(n2)} && document.querySelector('#new-rows').hidden`);
    assert.ok(await tab.ev(`(() => { const r = ${row(n2)}.getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; })()`), "the new rows are on the screen");
    await tab.same(`todo:${ids[0]}`);
    // An item open over the list, scrolled: what is read stays put.
    await tab.ev("window.scrollTo(0, 0)");
    site.podio("todo", "set", String(ids[0]), ...Array.from({ length: 40 }, (_, i) => ["--step", `Step ${i} to take`]).flat());
    await tab.until(`${item(ids[0])}.textContent.includes("Step 39")`);
    await tab.click(row(ids[0]) + ".querySelector('.uk-session__title')");
    await tab.until("document.querySelector('main').hasAttribute('data-full')");
    await tab.ev("document.querySelector('#detail').scrollTop = 700");
    const seen = `Math.round([...${item(ids[0])}.querySelectorAll("li")].find((l) => l.textContent.includes("Step 25")).getBoundingClientRect().top)`;
    const top = await tab.ev(seen);
    site.podio("todo", "set", String(ids[0]), "--why", "A much longer reason than there was. ".repeat(12));
    await tab.until(`${item(ids[0])}.textContent.includes("much longer")`);
    assert.ok(Math.abs((await tab.ev(seen)) - top) <= 1, "the detail keeps its place");
    await tab.shot("open-item-phone-dark");
    await tab.size(true);
    await tab.shot("open-item-phone-light");
    site.podio("todo", "done", String(ids[0]));
    await tab.until("document.querySelector('.detail__pos').textContent === 'This is done'");
    await tab.shot("this-is-done-phone-light");
    await tab.click("document.querySelector('.detail__back')");
    await tab.until("!document.querySelector('main').hasAttribute('data-full')");
    await tab.same();
  },

  async "a cleared card stays cleared until it changes, and comes back when asked"(site, tab) {
    const a = site.todo("First task"), b = site.todo("Second task");
    await tab.go(site.origin + "/#needs");
    await tab.mark();
    const press = async () => { for (const type of ["keyDown", "keyUp"]) await tab.send("Input.dispatchKeyEvent", { type, key: "e", code: "KeyE", windowsVirtualKeyCode: 69 }); };
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await press();
    await tab.away();
    await tab.until(`!${row(a)}`, "the undo window to end");
    const c = site.todo("Third task");
    await tab.until(`!!${row(c)}`);
    assert.ok(await tab.ev(`!${row(a)} && document.querySelector("#show-cleared").textContent === "Show cleared (1)" && document.title.startsWith("(2)")`));
    await tab.click("document.querySelector('#show-cleared')");
    await tab.until(`!!${row(a)} && document.querySelector("#show-cleared").hidden && document.title.startsWith("(3)")`);
    await tab.same(`todo:${a}`, `todo:${b}`);
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await press();
    await tab.until(`!${row(a)}`);
    await tab.away();
    site.podio("todo", "set", String(a), "First task, reworded");
    await tab.until(`!!${row(a)} && ${row(a)}.textContent.includes("reworded")`, "a changed card is a new one");
    await tab.same(`todo:${a}`, `todo:${b}`);
  },

  async "a mouse over the list holds new rows back"(site, tab) {
    const a = site.todo("First task");
    await tab.go(site.origin + "/#needs");
    await tab.mark();
    const [x, y] = await tab.at(row(a));
    await tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    const b = site.todo("Second task");
    await tab.until("document.querySelector('#new-rows').textContent === '1 new'");
    assert.ok(await tab.ev(`!${row(b)}`));
    await tab.shot("one-new-desktop-light");
    await tab.size(false, true);
    await tab.shot("one-new-desktop-dark");
    await tab.away();
    await tab.until(`!!${row(b)} && document.querySelector('#new-rows').hidden`, "it comes in once the pointer leaves");
    await tab.same(`todo:${a}`);
  },

  async "an armed button and a press in progress stay as they are, and the old version is never sent"(site, tab) {
    const d = decision(site, "Ship it?"), a = site.todo("First task");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.mark();
    await tab.until(`!${button(d, "answer")}.disabled`);
    await tab.click(button(d, "answer"));
    assert.equal(await tab.ev(`${button(d, "answer")}.textContent`), "Tap again: yes");
    await tab.ev(`window.__b = ${button(d, "answer")}`);
    site.podio("decision", "set", String(d), "--what", "Something else entirely.");
    site.podio("todo", "set", String(a), "First task, reworded");
    await tab.until(`${row(a)}.textContent.includes("reworded")`, "the rest of the page goes on");
    assert.ok(await tab.ev(`__b.isConnected && __b.dataset.state === "armed" && !${item(d)}.textContent.includes("Something else")`), "what they armed is what is shown");
    await tab.click("window.__b");
    await tab.until(`${item(d)}.querySelector(".result").textContent.includes("nothing was sent")`);
    await tab.until(`${item(d)}.textContent.includes("Something else entirely")`);
    assert.equal(site.podio("decision", "list").length, 1, "the answer wasn't recorded");
    await tab.shot("changed-while-armed-desktop");
    // A press held down while its card changes.
    await sleep(600);
    await tab.down(button(d, "answer"));
    site.podio("decision", "set", String(d), "--what", "A third question.");
    site.podio("todo", "set", String(a), "First task, again");
    await tab.until(`${row(a)}.textContent.includes("again")`);
    assert.ok(await tab.ev(`!${item(d)}.textContent.includes("A third question")`));
    await tab.up();
    await tab.away();
    await tab.until(`${item(d)}.textContent.includes("A third question")`, "it changes once let go");
    await tab.same(`decision:${d}`, `todo:${a}`);
  },

  async "a hold on a phone isn't broken by an update"(site, tab) {
    site.podio("todo", "add", "Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`);
    const a = site.todo("First task"), m = a - 1;
    await signIn(site, tab);
    await tab.size(true);
    await tab.until(`!!${item(m)} && !!${button(m, "merge")}`, "a merge button");
    await tab.go(site.origin + "/#needs");
    await tab.click(row(m) + ".querySelector('.uk-session__title')");
    await tab.until(`!!${button(m, "merge")}.closest("uk-hold-button") && !${button(m, "merge")}.disabled`);
    await tab.mark();
    await holdPrompt(tab);
    await tab.click(button(m, "merge"));
    await tab.until(`${button(m, "merge")}.dataset.state === "armed"`);
    await tab.ev(`window.__b = ${button(m, "merge")}; window.__held = 0; document.addEventListener("uk-hold", () => __held++, true)`);
    await tab.down("window.__b");
    await tab.until("__b.dataset.holding !== undefined");
    site.podio("todo", "set", String(a), "First task, reworded");
    await tab.until(`${row(a)}.textContent.includes("reworded")`);
    await tab.until("__held === 1", "the hold goes through");
    await tab.up();
    await tab.until(`${item(m)}.querySelector(".result").textContent.startsWith("Confirm with your passkey")`);
    await tab.shot("passkey-prompt-phone-light");
    await tab.same(`todo:${m}`);
  },

  async "an open passkey prompt survives, and confirms only what was shown"(site, tab) {
    site.podio("todo", "add", "Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`);
    const a = site.todo("First task"), m = a - 1;
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.until(`!!${button(m, "merge")}`, "a merge button");
    await tab.click(row(m) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.mark();
    await holdPrompt(tab);
    await tab.until(`!${button(m, "merge")}.disabled`);
    await tab.click(button(m, "merge"));
    await tab.click(button(m, "merge"));
    await tab.away();
    await tab.until("__gets === 1", "the prompt");
    site.podio("todo", "set", String(a), "First task, reworded");
    await tab.until(`${row(a)}.textContent.includes("reworded")`);
    await tab.ev("window.dispatchEvent(new Event('focus'))");
    site.pr(HEAD2);
    site.podio("todo", "set", String(m), "--merge", `https://github.com/o/r/pull/7@${HEAD2}`);
    const c = site.todo("Another task");
    await tab.until(`!!${row(c)}`);
    assert.equal(await tab.ev("__ended"), 0, "the prompt is still open");
    assert.ok(await tab.ev(`${item(m)}.textContent.includes("aaaaaaa") && !${item(m)}.textContent.includes("bbbbbbb")`), "the card still shows what they are confirming");
    await confirmPrompt(tab);
    await tab.until(`${item(m)}.querySelector(".result").textContent.includes("so nothing was sent. Look again.")`, "the server refuses it and the page says so");
    await tab.until(`${item(m)}.textContent.includes("bbbbbbb") && !${item(m)}.textContent.includes("aaaaaaa")`, "the new head");
    assert.ok(!execFileSync("cat", [join(site.dir, "gh/calls")], { encoding: "utf8" }).includes("pr merge"), "nothing merged");
    await tab.same(`todo:${m}`, `todo:${a}`);
    await tab.shot("refused-after-prompt-desktop");
  },

  async "their own action changes its row at once, and an older answer doesn't bring it back"(site, tab) {
    const a = site.todo("First task"), b = site.todo("Second task");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await tab.mark();
    await tab.until(`!${button(a, "done")}.disabled`);
    await tab.ev(`window.__back = 0; const list = document.querySelector("#inbox"); let went = false; new MutationObserver(() => { const r = ${row(a)}; if (!r || r.dataset.acted !== undefined) went = true; else if (went) __back++; }).observe(list, { subtree: true, childList: true, attributes: true })`);
    // A page read before the action, answered after it.
    let open;
    const reads = site.pages;
    site.gate = new Promise((ok) => { open = ok; });
    site.podio("todo", "set", String(b), "Second task, reworded");
    while (site.pages === reads) await sleep(20);
    await sleep(300);
    // The button is let go only after the server's page has dropped the card.
    await tab.click(button(a, "done"));
    await tab.ev(`${item(a)}.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }))`);
    await tab.until(`${row(a)} && ${row(a)}.dataset.acted !== undefined`, "the row at once, before any page is read");
    site.gate = null;
    open();
    await site.built();
    await sleep(1500);
    assert.ok(await tab.ev(`${row(a)}.dataset.acted !== undefined && ${row(a)}.dataset.gone === undefined`), "it waits for the press to end");
    await tab.ev(`document.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }))`);
    await tab.until(`!${row(a)}`);
    await tab.until(`!${item(b)}.hidden && ${row(b)}.textContent.includes("reworded")`, "the next one opens");
    await sleep(1000);
    assert.equal(await tab.ev("__back"), 0);
    await tab.same(`todo:${b}`);
  },

  async "a press the server refuses shows the new version, and updates go on"(site, tab) {
    const a = site.todo("First task"), b = site.todo("Second task");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.mark();
    site.podio("todo", "set", String(b), "Second task, reworded");
    await tab.until(`${row(b)}.textContent.includes("reworded")`, "one update");
    await sleep(600);
    // The server knows of the change and the page doesn't yet.
    let open;
    const reads = site.pages;
    site.gate = new Promise((ok) => { open = ok; });
    site.podio("todo", "set", String(a), "First task, reworded");
    while (site.pages === reads) await sleep(20);
    await tab.click(button(a, "done"));
    await tab.until(`${item(a)}.querySelector(".result").textContent.includes("nothing was sent")`, "the refusal");
    site.gate = null;
    open();
    await tab.until(`${item(a)}.textContent.includes("reworded")`, "the new version");
    const c = site.todo("Third task");
    await tab.until(`!!${row(c)}`, "a later update");
    assert.ok(await tab.ev("document.querySelector('#stale').hidden"));
    // Accepted, but the card never shows it: it is offered again, and nothing breaks.
    await sleep(600);
    site.answer = (q) => (q.url === "/todo" ? { status: 200, body: { message: "ok" } } : null);
    await tab.click(button(a, "done"));
    await tab.until(`${row(a)}.dataset.acted !== undefined`);
    await tab.until(`${row(a)}.dataset.acted === undefined && !${button(a, "done")}.disabled`, "it is offered again", 60000);
    site.answer = () => null;
    const d = site.todo("Fourth task");
    await tab.until(`!!${row(d)}`, "a later update");
    assert.ok(await tab.ev("document.querySelector('#stale').hidden"));
    await tab.same(`todo:${a}`, `todo:${b}`);
  },

  async "what was typed is never sent on another version of the card until it is confirmed there"(site, tab) {
    const d = decision(site, "Which region do we delete?"), a = site.todo("First task");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await tab.click(item(d) + ".querySelector('details.free summary')");
    const box = item(d) + ".querySelector('textarea[data-field=free]')", send = item(d) + ".querySelector('button.act[data-free]')";
    const said = item(d) + ".querySelector('.result').textContent";
    await tab.click(box);
    await tab.type("eu-west, all of it");
    await tab.ev("document.activeElement.setSelectionRange(3, 3)");
    await tab.away();
    await tab.mark();
    const open = () => site.podio("decision", "list").length;
    site.podio("decision", "set", String(d), "--title", "Which region is production?");
    await tab.until(`${item(d)}.textContent.includes("Which region is production?")`, "the new question");
    assert.equal(await tab.ev("[document.activeElement.value, document.activeElement.selectionStart].join('|')"), "eu-west, all of it|3");
    await tab.until("document.querySelector('.detail__pos').textContent.includes('changed since you wrote')");
    await sleep(600);
    await tab.click(send);
    await tab.until(`${said} === "The question changed. Check your answer still fits, then send."`);
    assert.ok(await tab.ev(`${send}.dataset.state !== "armed"`), "nothing is armed either");
    assert.equal(open(), 1);
    await tab.shot("answer-to-another-version-desktop");
    // Changed again after they confirmed: asked again. Then a real reload, which restores the text.
    site.podio("decision", "set", String(d), "--title", "Which region is staging?");
    await tab.until(`${item(d)}.textContent.includes("Which region is staging?")`);
    await sleep(600);
    await tab.click(send);
    await tab.until(`${said}.startsWith("The question changed")`);
    site.podio("decision", "set", String(d), "--title", "Which region is idle?");
    await tab.go(site.origin + "/#needs");
    await tab.until(`${box}.value === "eu-west, all of it" && !${send}.disabled && ${item(d)}.textContent.includes("Which region is idle?")`, "the restored text, on the newest question");
    await sleep(600);
    await tab.click(send);
    await tab.until(`${said}.startsWith("The question changed")`, "a restored text is asked about too");
    assert.equal(open(), 1);
    await tab.click(send);
    await tab.until(`${send}.dataset.state === "armed"`);
    await tab.click(send);
    await tab.until(`!${row(d)}`, "confirmed on the version shown, it goes through");
    const sent = site.podio("decision", "list", "--all").find((x) => x.id === d);
    assert.ok(JSON.stringify(sent).includes("eu-west, all of it"));
    // A reason sent with Done is typed text too, from the row's own button as well.
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await sleep(600);
    await tab.click(item(a) + ".querySelector('textarea[data-field=reason]')");
    await tab.type("did it");
    await tab.away();
    site.podio("todo", "set", String(a), "Another task entirely");
    await tab.until(`${item(a)}.textContent.includes("Another task entirely")`);
    await sleep(600);
    await tab.click(row(a) + ".querySelector('.row-act')");
    await tab.click(row(a) + ".querySelector('.row-act')");
    await tab.until(`${item(a)}.querySelector(".result").textContent.includes("Check what you wrote still fits")`);
    assert.equal(site.podio("todo", "list").length, 1);
    await tab.click(button(a, "done"));
    await tab.until(`!${row(a)}`);
  },

  async "an Accept card whose branch moves keeps its place, and its id's branch tip counts for what was typed"(site, tab) {
    site.podio("config", "page.github_every=2s");
    const repo = site.repo();
    const a = site.todo("Accept RFC-5", "--accept", repo.co, "rfc-5", repo.record), b = site.todo("Second task");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.until(`!!${button(a, "accept")} && /@.+:[0-9a-f]{64}:[0-9a-f]{40}$/.test(${item(a)}.dataset.for)`, "an id with a digest and a tip");
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await sleep(600);
    await tab.click(item(a) + ".querySelector('details.free summary')");
    await tab.click(item(a) + ".querySelector('textarea[data-field=note]')");
    await tab.type("check X");
    await tab.away();
    await tab.mark();
    const tip = repo.change("We adopt Y instead.");
    await tab.until(`${item(a)}.dataset.for.endsWith(":${tip}")`, "the new tip");
    assert.ok(await tab.ev(`!${item(a)}.hidden && ${row(a)}.getAttribute("aria-selected") === "true" && ${row(a)}.dataset.id === ${item(a)}.dataset.for && document.activeElement.value === "check X"`));
    await tab.same(`todo:${a}`, `todo:${b}`);
    await sleep(600);
    const notes = () => JSON.stringify(site.podio("todo", "list").find((t) => t.id === a)).includes("check X");
    await tab.click(button(a, "note"));
    await tab.until(`${item(a)}.querySelector(".result").textContent.includes("Check what you wrote still fits")`);
    assert.ok(!notes());
    await tab.click(button(a, "note"));
    await tab.until(`${item(a)}.querySelector("textarea[data-field=note]").value === ""`, "the note goes through");
    assert.ok(notes());
    await tab.until(`!!${item(a)}.querySelector(".note")`, "the note on the card");
    await sleep(600);
    await tab.click(button(a, "done"));
    await tab.until(`!${row(a)}`, "Done takes the id with its tip");
  },

  async "a batch goes on past a card that changed, and says to look again at that one"(site, tab) {
    site.pr(HEAD, "APPROVED", true);
    const a = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`), b = site.todo("Merge o/r#8", "--merge", `https://github.com/o/r/pull/8@${HEAD}`);
    await signIn(site, tab);
    const all = "document.querySelector('.batch button.act[data-action=merge-batch]')";
    await tab.go(site.origin + "/#prs");
    await tab.until(`!!${all} && !${all}.disabled`, "Merge all");
    assert.ok(await tab.ev(`JSON.parse(${all}.dataset.items).every((i) => i.length === 3 && [...document.querySelectorAll(".uk-session")].some((r) => r.dataset.id === i[2]))`), "each item names the card it shows");
    await holdPrompt(tab);
    await tab.click(all);
    await tab.click(all);
    await tab.until("__gets === 1", "the prompt");
    site.podio("todo", "set", String(b), "Merge something else");
    await sleep(1500);
    await confirmPrompt(tab);
    const said = "document.querySelector('#notices').textContent";
    await tab.until(`${said}.includes("not merged: the card changed; look again")`);
    assert.ok(await tab.ev(`${said}.includes("1 of 2 went through") && !/reload/i.test(${said})`), await tab.ev(said));
    await tab.until(`!${row(a)} && !!${row(b)} && !document.querySelector(".batch")`, "only the unchanged one is settled, and the bar goes");
    assert.ok(await tab.ev(`${said}.includes("look again")`), "what was refused is still said");
    await tab.shot("batch-with-a-changed-card-desktop");
  },

  async "an approval that isn't kept leaves its card open, and says so"(site, tab) {
    site.pr(HEAD, "REVIEW_REQUIRED");
    const [m, n] = [7, 8].map((k) => site.todo(`Merge o/r#${k}`, "--merge", `https://github.com/o/r/pull/${k}@${HEAD}`));
    // The card's words change as its approval is posted.
    const env = Object.entries(site.env()).map(([k, v]) => `export ${k}='${v}'`).join("\n");
    const reword = (pull, id, to) => writeFileSync(join(site.dir, "gh/on-approve"), `${env}\ncase "$1" in *pulls/${pull}/*) '${PODIO}' todo set ${id} '${to}' ;; esac\n`);
    await signIn(site, tab);
    const b = button(m, "approve-merge"), result = `${item(m)}.querySelector(".result").textContent`, notice = "document.querySelector('#notices').textContent";
    await tab.go(site.origin + "/#prs");
    await tab.until(`!!${b} && !!${button(n, "approve-merge")} && !!document.querySelector(".batch")`, "the approve buttons and Merge all");
    await tab.click(row(m) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.until(`!${b}.disabled`);
    await tab.mark();
    await sleep(600);
    reword(7, m, "Merge something else");
    await tab.click(b);
    await tab.click(b);
    await tab.away();
    await tab.until(`${result}.includes("not kept for merging: the card changed; look again")`, "the warning");
    await tab.until(`${item(m)}.textContent.includes("Merge something else")`, "the new version");
    await sleep(1500);
    assert.ok(await tab.ev(`!${item(m)}.hidden && ${row(m)}.dataset.acted === undefined && ${row(m)}.dataset.gone === undefined && !${b}.disabled`), "the card stays open, and the page on it");
    assert.ok(await tab.ev(`${result}.includes("look again") && ${notice}.includes("not kept for merging") && !/reload|nothing was sent/i.test(${notice})`), await tab.ev(notice));
    await tab.same(`todo:${m}`);
    await tab.shot("approved-but-not-kept-desktop");
    // The same in a batch: one goes through, the other is approved and stays.
    reword(8, n, "Merge another thing");
    const all = "document.querySelector('.batch button.act[data-action=merge-batch]')";
    await tab.click(all);
    await tab.click(all);
    await tab.away();
    await tab.until(`${notice}.includes("1 of 2 went through")`, "the batch");
    assert.ok(await tab.ev(`${notice}.includes("#${n}: approved at aaaaaaa on GitHub, but not kept for merging: the card changed; look again")`), await tab.ev(notice));
    await tab.until(`${row(n)}.textContent.includes("Merge another thing")`);
    assert.ok(await tab.ev(`${row(n)}.dataset.acted === undefined && !${button(n, "approve-merge")}.disabled`), "the one that isn't kept stays open");
    // What the page says when a refusal comes after GitHub was asked.
    site.answer = (q) => (q.url === "/approve-merge" ? { status: 409, body: { error: "the card changed; reload the page", github_asked: true } } : null);
    await tab.click(row(n) + ".querySelector('.uk-session__title')");
    await sleep(600);
    await tab.click(button(n, "approve-merge"));
    await tab.click(button(n, "approve-merge"));
    await tab.until(`${item(n)}.querySelector(".result").textContent.includes("GitHub may already have been asked")`);
    assert.ok(!(await tab.ev(`${item(n)}.querySelector(".result").textContent`)).includes("nothing was sent"));
  },

  async "after a slow action, taps on the same spot act on no other card"(site, tab) {
    const ids = [1, 2, 3, 4, 5].map((n) => site.todo(`Task number ${n}`));
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(ids[2]) + ".querySelector('.uk-session__title')");
    await tab.until(`!${button(ids[2], "done")}.disabled`);
    await sleep(600);
    site.slow = 1500;
    await tab.ev(`window.__posts = 0; const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && String(u).endsWith("/todo")) __posts++; return real(u, o); }; true`);
    const [x, y] = await tab.at(button(ids[2], "done"));
    await tab.click(button(ids[2], "done"));
    // In the page, so a slow machine can't miss the moment.
    await tab.ev(`new Promise((done) => { let seen = null, at = 0; const t = setInterval(() => {
      const e = document.elementFromPoint(${x}, ${y}); if (e) e.click();
      const shown = document.querySelector(".detail-item:not([hidden])");
      if (${row(ids[2])} && ${row(ids[2])}.dataset.acted !== undefined && !at) { at = performance.now(); window.__replied = at; }
      if (at && !seen && shown !== ${item(ids[2])}) { seen = performance.now(); window.__stayed = seen - at; }
      if (seen && performance.now() - seen > 300) { clearInterval(t); done(true); }
    }, 25); })`);
    assert.ok(await tab.ev("window.__stayed >= 700"), "the settled card stays until the page moves on");
    await sleep(1000);
    assert.equal(await tab.ev("__posts"), 1);
    assert.equal(site.podio("todo", "list").length, 4);
  },

  async "a key pressed as the card changes does nothing but say so"(site, tab) {
    const a = site.todo("First task"), d = decision(site, "Ship it?");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.until(`!${button(a, "done")}.disabled`);
    await sleep(600);
    // A click with no pointer behind it is what Enter and Space make.
    const when = (id, act) => tab.ev(`${button(id, id === a ? "done" : "answer")}.focus(); window.__hit = false; new MutationObserver((_, o) => { if (${item(id)}.textContent.includes("reworded")) { o.disconnect(); ${act}; __hit = true; } }).observe(${item(id)}, { subtree: true, childList: true, characterData: true }); true`);
    await when(a, "document.activeElement.click()");
    site.podio("todo", "set", String(a), "First task, reworded");
    await tab.until("__hit");
    await sleep(1500);
    assert.equal(site.podio("todo", "list").length, 1, "the new text wasn't settled by a key meant for the old");
    assert.ok(await tab.ev("document.querySelector('#notices').textContent.includes('just changed')"));
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await tab.away();
    await sleep(600);
    await when(d, `document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "1", bubbles: true, cancelable: true }))`);
    site.podio("decision", "set", String(d), "--what", "It was reworded.");
    await tab.until("__hit");
    assert.ok(await tab.ev(`!${item(d)}.querySelector("[data-state=armed]")`), "nor does a number key arm");
  },

  async "Done pressed as a note arrives from another tab acts or says why not"(site, tab) {
    site.todo("The first one");
    await signIn(site, tab);
    const note = (id) => tab.ev(`(async () => { const me = await (await fetch("/whoami")).json();
      return (await fetch("/todo", { method: "POST", headers: { "Content-Type": "application/json", "X-Podio": "1", "X-Podio-Csrf": me.csrf },
        body: JSON.stringify({ id: "${id}", action: "note", text: "from another tab", card: ${item(id)}.dataset.for }) })).status; })()`);
    const open = (id) => site.podio("todo", "list").some((t) => t.id === id);
    for (const how of ["pointer", "keyboard"]) for (const when of ["before it shows", "as it shows", "a moment later"]) {
      const what = `${how}, ${when}`, id = site.todo(what), done = button(id, "done"), keyed = how === "keyboard";
      await tab.ev("sessionStorage.clear()"); // the last refusal's notice
      await tab.go(site.origin + "/#needs");
      await tab.click(row(id) + ".querySelector('.uk-session__title')");
      await tab.away();
      await tab.until(`!${done}.disabled && !document.querySelector("#notices").textContent.trim()`);
      await sleep(600);
      // Aimed before the note comes, whose line moves the button down.
      const [x, y] = await tab.at(done);
      if (keyed) await tab.ev(`${done}.focus()`);
      await tab.ev(`window.__came = false; new MutationObserver((_, o) => { if (!${item(id)}?.querySelector(".note")) return; o.disconnect(); __came = true;
        if (${when === "as it shows"}) (${keyed} ? document.activeElement : document.elementFromPoint(${x}, ${y})).dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: ${keyed ? 0 : 1}, clientX: ${x}, clientY: ${y} }));
      }).observe(${item(id)}, { subtree: true, childList: true }); true`);
      assert.equal(await note(id), 200);
      if (when !== "before it shows") await tab.until("__came", "the note");
      if (when === "a moment later") await sleep(700);
      if (when !== "as it shows") {
        if (!keyed) await tab.click(done);
        else for (const type of ["keyDown", "keyUp"]) await tab.send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, ...(type === "keyDown" ? { text: "\r" } : {}) });
      }
      const says = `/just changed|nothing was sent/.test(document.querySelector("#notices").textContent)`;
      await tab.until(`!${row(id)} || ${row(id)}.dataset.acted !== undefined || ${says}`, "an answer to the press: " + what, 8000);
      const said = await tab.ev(says);
      assert.equal(open(id), said, `it acts, or says why not: ${what}`);
      if (when === "as it shows" && !keyed) assert.ok(said, `not on what is there now: ${what}`);
      if (keyed) assert.ok(!said, `Done has focus and asks the same, so it acts: ${what}`);
      if (when === "a moment later") assert.ok(!said, `and Done is Done again after that: ${what}`);
    }
  },

  async "a page that can't be read says so after 30 seconds, whatever has focus"(site, tab) {
    const a = site.todo("First task");
    await tab.go(site.origin + "/#needs");
    await tab.mark();
    const shown = "!document.querySelector('#live').hidden";
    const focus = "window.dispatchEvent(new Event('focus')), true";
    site.answer = (q) => (q.url === "/" ? { status: 502 } : null);
    site.podio("todo", "set", String(a), "First task, reworded");
    await sleep(20000);
    assert.ok(!(await tab.ev(shown)), "not at once");
    await tab.until(shown, "it says so with the stream up", 20000);
    await tab.shot("not-up-to-date-desktop");
    site.answer = () => null;
    await tab.until(`!(${shown}) && ${row(a)}.textContent.includes("reworded")`, "it catches up", 45000);
    await site.shut();
    const at = Date.now();
    while (Date.now() - at < 28000) { await sleep(4000); await tab.ev(focus); }
    await tab.until(shown, "focus doesn't start the wait again", 9000);
    await tab.ev(focus);
    await sleep(500);
    assert.ok(await tab.ev(shown), "nor hides it");
    await site.open();
    await tab.until(`!(${shown})`, "it stops saying so", 45000);
    await tab.same(`todo:${a}`);
  },

  async "a restart and a short drop say nothing, and a long one says so after 30 seconds"(site, tab) {
    const a = site.todo("First task");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.mark();
    const quiet = "document.querySelector('#live').hidden && document.querySelector('#stale').hidden && !document.querySelector('#notices').textContent.trim()";
    await tab.until(quiet, "the sign-in's notice to go");
    await site.kill();
    await sleep(1500);
    await site.serve();
    const b = site.todo("After the restart");
    await tab.until(`!!${row(b)}`, "the page to catch up");
    assert.ok(await tab.ev(quiet));
    await tab.until(`!${button(a, "done")}.disabled`, "still signed in");
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await sleep(600);
    await tab.click(button(a, "done"));
    await tab.until(`!${row(a)}`, "an action from before the restart's page");
    await site.shut();
    await sleep(12000);
    assert.ok(await tab.ev(quiet), "a short drop is silent");
    await site.open();
    const c = site.todo("After the drop");
    await tab.away();
    await tab.until(`!!${row(c)}`, "the page to catch up", 40000);
    await site.shut();
    const went = Date.now();
    await sleep(25000);
    assert.ok(await tab.ev(quiet), "not before 30 seconds");
    await tab.until("!document.querySelector('#live').hidden", "it says so", 12000);
    assert.ok(Date.now() - went >= 29000);
    await tab.shot("not-connected-desktop");
    await site.open();
    await tab.until("document.querySelector('#live').hidden", "it stops saying so", 40000);
    await tab.same();
  },

  async "a tab of a page with several scopes updates in place too"(site, tab) {
    await site.kill();
    site.podio("--scope", "u", "note", "start");
    site.more = ["--tab", "u"];
    site.base = "/s/t";
    await site.serve();
    const a = site.todo("First task"), b = site.todo("Second task");
    site.podio("--scope", "u", "config", `answerers=${ME}`);
    await signIn(site, tab);
    await tab.go(site.origin + "/s/t#needs");
    await tab.click(row(b) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.mark();
    site.podio("todo", "set", String(a), "First task, reworded");
    const c = site.todo("Third task");
    await tab.until(`!!${row(c)} && ${row(a)}.textContent.includes("reworded")`);
    await sleep(600);
    await tab.click(button(b, "done"));
    await tab.until(`!${row(b)}`);
    await tab.same(`t~todo:${a}`);
  },

  async "a changed page build keeps working while it can, and asks when it can't"(site, tab) {
    const a = site.todo("First task");
    await tab.go(site.origin + "/#needs");
    await tab.mark();
    site.rewrite = (h) => h.replace("</main>", '<p id="from-a-later-build">More</p></main>').replace(/data-ui-kit="[^"]*"/, 'data-ui-kit="v9"');
    const b = site.todo("Second task");
    await tab.until(`!!${row(b)} && !!document.querySelector("#from-a-later-build")`);
    assert.ok(await tab.ev("document.querySelector('#stale').hidden"));
    site.rewrite = (h) => h.replace(/data-page="\d+"/, 'data-page="999"');
    site.todo("Third task");
    await tab.until("!document.querySelector('#stale').hidden");
    assert.equal(await tab.ev("document.querySelector('#stale').textContent"), "Updated. Reload when ready. Reload");
    await tab.same(`todo:${a}`);
    await tab.shot("updated-desktop");
    const n = tab.loads;
    await tab.click("document.querySelector('#reload')");
    await tab.loaded(n);
    assert.equal(await tab.ev("typeof window.__mark"), "undefined", "only the button reloads");
  },
};

let failed = 0;
for (const [name, run] of Object.entries(CASES)) {
  if (args.length && !args.some((a) => name.includes(a))) continue;
  const site = new Site();
  let tab;
  const at = Date.now();
  try {
    await site.start();
    tab = await Tab.launch(site.dir);
    tab.site = site;
    await tab.size(false);
    await run(site, tab);
    assert.deepEqual(tab.errors, [], "errors in the page");
    console.log(`ok   ${name} (${((Date.now() - at) / 1000).toFixed(1)} s)`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}\n${e.stack}\n${tab ? tab.errors.join("\n") : ""}`);
    if (tab) await tab.shot("failed-" + name.slice(0, 40).replace(/\W+/g, "-")).catch(() => {});
  } finally {
    if (tab) await tab.close();
    await site.stop().catch((e) => console.log(String(e)));
  }
}
process.exitCode = failed ? 1 : 0;
