#!/usr/bin/env node
// The status page in a real browser while its store changes under it: nothing the person is doing may
// move, reset or be lost, and the document is never replaced. Needs Node 22+ and a Chromium: `CHROME`,
// or one that Playwright installed. Runs a page server of its own on a temporary store.
//
//   cargo build -p podio-cli && node scripts/page_browser_test.mjs [--shots DIR] [--part 1/4] [case ...]
//
// All of it takes about 45 minutes; `--part` runs one of several parts.
import { spawn, execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import net from "node:net";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";

const PODIO = resolve(process.env.PODIO_BIN || "target/debug/podio");
const args = process.argv.slice(2);
const shotsAt = args.indexOf("--shots");
const SHOTS = shotsAt >= 0 ? resolve(args.splice(shotsAt, 2)[1]) : null;
const partAt = args.indexOf("--part");
const [PART, PARTS] = partAt >= 0 ? args.splice(partAt, 2)[1].split("/").map(Number) : [1, 1];
if (!(Number.isInteger(PART) && Number.isInteger(PARTS) && PART >= 1 && PART <= PARTS)) throw new Error("--part takes one of several, such as 1/4");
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
/** A free port below the ones the system hands out by itself: a case that shuts its door and opens it
 * again must find the port still free. */
const freePort = async () => {
  for (;;) {
    const port = 20000 + Math.floor(Math.random() * 12000);
    if (await new Promise((ok) => { const s = net.createServer().once("error", () => ok(false)).listen(port, "127.0.0.1", () => s.close(() => ok(true))); })) return port;
  }
};

const GH = `#!/bin/sh
d="$FAKE_GH_DIR"
echo "$*" >> "$d/calls"
case "$1 $2" in
  "api user") echo me ;;
  "api graphql") case "$*" in *isInMergeQueue*|*latestOpinionatedReviews*) cat "$d/mergestate.json" ;; *) echo '{"data":{}}' ;; esac ;;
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
  /** `asks` are the ids of the reviews that ask for changes. */
  pr(head, review = "APPROVED", merged = false, asks = []) {
    writeFileSync(join(this.dir, "gh/pr.json"), JSON.stringify({
      url: "https://github.com/o/r/pull/7", state: "OPEN", headRefOid: head, baseRefName: "main", reviewDecision: review,
      author: { login: "someone" }, latestReviews: [], mergeable: "MERGEABLE", additions: 3, deletions: 1, changedFiles: 1,
      files: [{ path: "src/a.rs", additions: 3, deletions: 1 }], statusCheckRollup: [],
    }));
    writeFileSync(join(this.dir, "gh/mergestate.json"), JSON.stringify({
      data: { repository: { pullRequest: { state: merged ? "MERGED" : "OPEN", headRefOid: head, isInMergeQueue: false, mergeCommit: merged ? { oid: "c".repeat(40) } : null, autoMergeRequest: null,
        reviewDecision: review, latestOpinionatedReviews: { nodes: asks.map((id) => ({ id, state: "CHANGES_REQUESTED", author: { __typename: "User", login: "else" } })), pageInfo: { hasNextPage: false } } } } },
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
  /** Waits until the server's page has just the cards the store holds. */
  async built() {
    const ids = (kind) => this.podio(kind, "list").map((x) => `${kind}:${x.id}`);
    const want = [...ids("todo"), ...ids("decision")].sort().join();
    for (let i = 0; i < 200; i++) {
      const doc = await (await fetch(`http://127.0.0.1:${this.inner}${this.base}/cards.json`)).json();
      if ((doc.page?.cards || []).map((c) => c.subject).sort().join() === want) return;
      await sleep(50);
    }
    throw new Error("the server never drew every card");
  }
  async kill() { const gone = new Promise((r) => this.server.once("exit", r)); this.server.kill("SIGKILL"); await gone; }
  /** What the door does itself: `(request) => {status, body}`, or nothing to let it through. */
  answer = () => null;
  /** Holds the answer to a request for a diff until it resolves. */
  diff = null;
  slow = 0;
  pass(q, a) {
    // The script and the styles from the source, to try a change without a build.
    const from = process.env.PODIO_WEB && { "/page.js": ["patch.js", "hand.js", "page.js"], "/page.css": ["page.css"] }[q.url];
    if (from) { a.writeHead(200, { "content-type": q.url.endsWith("js") ? "text/javascript" : "text/css" }); a.end(from.map((f) => readFileSync(join(process.env.PODIO_WEB, f), "utf8")).join("\n")); return; }
    const own = this.answer(q);
    if (own) { a.writeHead(own.status, { "content-type": "application/json" }); a.end(JSON.stringify(own.body || {})); return; }
    const headers = { ...q.headers, "tailscale-user-login": ME };
    const up = http.request({ host: "127.0.0.1", port: this.inner, path: q.url, method: q.method, headers }, (r) => {
      if (!(r.headers["content-type"] || "").startsWith("text/html")) {
        if (q.url.startsWith("/diff") && this.diff) { this.diff.then(() => { a.writeHead(r.statusCode, r.headers); r.pipe(a); }); return; }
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

/** Runs in the page: presses made of the events a browser sends, all at once, for the moments a test
 * can't hit from outside. `between` runs with the press down, and `after` once it is let go. */
function handTools() {
  window.__fetch = window.fetch.bind(window);
  const wait = async (f) => { if (f) await f(); };
  window.__tap = async (x, y, { touch = false, between, after } = {}) => {
    const at = () => document.elementFromPoint(x, y) || document.body, kind = touch ? "touch" : "mouse";
    const send = (type, on, more = {}) => on.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, isPrimary: true, pointerType: kind, clientX: x, clientY: y, button: 0, ...more }));
    const first = at();
    const finger = (type, on) => { if (touch) { const t = new Touch({ identifier: 1, target: first, clientX: x, clientY: y }); first.dispatchEvent(new TouchEvent(type, { bubbles: true, cancelable: true, touches: on ? [t] : [], changedTouches: [t] })); } };
    send("pointerdown", first);
    finger("touchstart", true);
    await wait(between);
    const last = at();
    send("pointerup", touch && first.isConnected ? first : last);
    finger("touchend", false);
    await wait(after);
    const on = at();
    if (first === on || first.contains(on) || on.contains(first)) on.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1, clientX: x, clientY: y }));
  };
  window.__pressKey = async (key, { between } = {}) => {
    const e = document.activeElement, send = (type) => (document.activeElement || document.body).dispatchEvent(new KeyboardEvent(type, { key, bubbles: true, cancelable: true }));
    if (send("keydown") && key === "Enter") e.click();
    await wait(between);
    if (send("keyup") && key === " ") e.click();
  };
}

/** Runs in the page: presses every kind of button while every kind of change arrives, before the press,
 * with it down, and between letting go and the click. The server's page is served from here, with one
 * thing changed in it; what is sent is kept and answered with an error, so nothing settles. */
async function grid({ a, d, m, other }) {
  const $ = (s, e = document) => e.querySelector(s), sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const real = window.fetch, posts = [];
  let html = await (await real("/")).text(), who = await (await real("/whoami")).text(), n = 0;
  const base = html, me = who;
  window.fetch = async (u, o) => {
    if (o && o.method === "POST") { posts.push({ path: String(u), body: JSON.parse(o.body) }); return new Response(JSON.stringify({ error: "kept by the test" }), { status: 500 }); }
    if (u === "/") { read = n; return new Response(html, { headers: { "content-type": "text/html" } }); }
    if (u === "/whoami") return new Response(who);
    return real(u, o);
  };
  let read = 0;
  // The hand's clock runs on by as much as the test says, so it needn't wait for a hand to be gone.
  let skew = 0;
  const now = performance.now.bind(performance);
  performance.now = () => now() + skew;
  const itemOf = (id) => $(`.detail-item[data-for*="todo:${id}@"], .detail-item[data-for*="decision:${id}@"]`);
  const rowOf = (id) => $(`.uk-session[data-id*="todo:${id}@"], .uk-session[data-id*="decision:${id}@"]`);
  const act = (id, action, reply) => [...itemOf(id).querySelectorAll(`button.act[data-action="${action}"]`)].find((b) => !b.dataset.free && (!reply || b.dataset.reply === reply));
  const buttons = [
    { name: "Done", open: a, at: () => act(a, "done") },
    { name: "Not doing", open: a, at: () => act(a, "skip") },
    { name: "a reply", open: d, at: () => act(d, "answer", "yes"), taps: 2 },
    { name: "the reply beside it", open: d, at: () => act(d, "answer", "no"), taps: 2 },
    { name: "Send", open: d, at: () => itemOf(d).querySelector("button.act[data-free]"), taps: 2, text: "free" },
    { name: "Save note", open: a, at: () => act(a, "note"), text: "note" },
    { name: "Merge", open: m, at: () => act(m, "merge"), taps: 2 },
    { name: "Merge all", view: "#prs", open: m, at: () => $(".batch button.act"), taps: 2 },
    { name: "a row's Done", open: a, at: () => rowOf(a).querySelector(".row-act"), taps: 2 },
  ];
  const each = (doc, sel, f) => { for (const e of doc.querySelectorAll(sel)) f(e); };
  const reid = (doc) => { for (const id of new Set([...doc.querySelectorAll(".detail-item")].map((e) => e.dataset.for))) each(doc, "[data-for], [data-id], [data-card], [data-items]", (e) => { for (const k of ["for", "id", "card", "items"]) if (e.dataset[k]) e.dataset[k] = e.dataset[k].replace(id, id + "0"); }); };
  const long = "It says more than it did, over more than one line of the card. ".repeat(6);
  const changes = [
    ["the headline", (doc) => { $(".headline", doc).textContent = long; }],
    ["a section above", (doc) => $("#view-prs", doc).insertAdjacentHTML("beforebegin", '<section class="config-errors"><h2>Config errors</h2><ul><li>One</li><li>Two</li></ul></section>')],
    ["a note", (doc) => each(doc, ".detail-item .meta", (e) => e.insertAdjacentHTML("afterend", `<div class="note muted">Note: ${long}</div>`))],
    ["a longer title", (doc) => { reid(doc); each(doc, ".uk-session__title, .detail-item .title", (e) => e.append(" " + long)); }],
    ["a longer reason", (doc) => { reid(doc); each(doc, ".detail-item .uk-prose", (e) => e.insertAdjacentHTML("beforeend", `<p>${long}</p>`)); }],
    ["a link", (doc) => { reid(doc); each(doc, ".detail-item .meta", (e) => e.insertAdjacentHTML("afterend", '<p class="links"><a href="https://example.com/">A link</a></p>')); }],
    ["a check going red", (doc) => each(doc, ".detail-item .actions", (e) => e.insertAdjacentHTML("beforebegin", '<div class="merge-error">Checks red: ci</div>'))],
    ["other words on the button", (doc) => { reid(doc); each(doc, ".detail-item button.act", (e) => { e.textContent = "Now " + e.textContent; }); }],
    ["words that take more lines", (doc) => { reid(doc); each(doc, ".detail-item button.act, .row-act", (e) => { e.textContent += " " + long; }); }],
    ["another request for changes to go past", (doc) => { reid(doc); each(doc, ".detail-item button.act, .row-act", (e) => { e.dataset.overrideUnmet = '["changes requested by else [PRR_2]"]'; }); }],
    ["a new row", (doc) => { const r = $(".uk-session", doc).cloneNode(true), i = $(".detail-item", doc).cloneNode(true); r.dataset.id = i.dataset.for = "todo:99@new"; r.dataset.since = "9999999999999"; i.id = "item-99"; $(".uk-section__rows", doc).prepend(r); $("#detail", doc).append(i); }],
    ["a row going", (doc) => { each(doc, `.uk-session[data-id*="todo:${other}@"], .detail-item[data-for*="todo:${other}@"]`, (e) => e.remove()); }],
    ["the Merge all bar going", (doc) => $(".batch", doc).remove()],
    ["the sign-in box", () => { who = JSON.stringify({ ...JSON.parse(me), first_enrollment: true, session: JSON.parse(me).session, notify_tool_offered: null, github: null, passkeys: [], auth_required: false }); }],
  ];
  // What no writer of the page does: a button changed under a press without the gate. The press alone
  // must notice, so each of these is refused, whatever the gate holds.
  const sneaks = [
    ["its card changed", (e) => { e.dataset.card = (e.dataset.card || "") + "0"; }],
    ["what it does changed", (e) => { e.dataset.reply = e.dataset.head = "another"; }],
    ["its words changed", (e) => { (e.querySelector(".uk-btn__label, .uk-option__label") || e).textContent = "Delete it all"; }],
    ["the card around it changed", (e) => { const at = e.closest(".detail-item, .uk-session"); if (at) at.dataset[at.dataset.for ? "for" : "id"] += "0"; else e.dataset.items = "[]"; }],
  ];
  const settle = () => sleep(12);
  const bring = async (change) => {
    const doc = new DOMParser().parseFromString(base, "text/html");
    who = me;
    change(doc);
    doc.body.dataset.version = "v" + ++n;
    html = "<!doctype html>" + doc.documentElement.outerHTML;
    window.dispatchEvent(new Event("focus"));
    // Under a press the page only reads it, and brings it in later.
    for (let i = 0, held = 0; i < 80 && held < 4 && document.body.dataset.version !== "v" + n; i++) { await sleep(5); if (podioHand.busy && read === n) held++; }
    await settle();
  };
  const quiet = async () => {
    document.documentElement.dispatchEvent(new PointerEvent("pointerleave"));
    if (document.activeElement) document.activeElement.blur();
    // The page's clocks for a change start once it is drawn.
    await new Promise((ok) => requestAnimationFrame(() => setTimeout(ok, 1)));
    skew += 60000;
    await settle();
  };
  const said = () => $("#notices").textContent;
  const hover = (x, y) => (document.elementFromPoint(x, y) || document.body).dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerType: "mouse", clientX: x, clientY: y }));
  const middle = (e) => { const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; };
  async function one(b, [what, change], when, input) {
    await quiet();
    await bring(() => {});
    await quiet();
    // The page looks for a hand that has gone every quarter of a second.
    for (let i = 0; i < 200 && !base.includes(`data-for="${itemOf(b.open)?.dataset.for}"`); i++) await sleep(5);
    if (location.hash !== (b.view || "#needs")) { location.hash = b.view || "#needs"; await settle(); }
    rowOf(b.open).querySelector(".uk-session__title").click();
    await settle();
    __mine();
    for (const x of document.querySelectorAll("#notices button")) x.click();
    for (const t of document.querySelectorAll(".detail-item textarea")) t.value = "";
    const name = [b.name, what, when, input].join(", "), wrong = [];
    if (b.text) {
      const t = itemOf(b.open).querySelector(`textarea[data-field=${b.text}]`);
      __mine();
      t.closest("details").open = true;
      t.focus();
      t.value = "typed";
      t.dispatchEvent(new Event("input", { bubbles: true }));
      __mine();
    }
    const e = b.at();
    e.scrollIntoView({ block: "center" });
    await quiet();
    let [x, y] = middle(e), held = () => {};
    const press = async (more) => (input === "hold" ? __tap(x, y, { touch: true, between: async () => { await (more && more.between && more.between()); const armed = e.dataset.state === "armed"; await sleep(armed ? 660 : 0); if (armed) held(); }, after: more && more.after }) : input === "key" ? (e.focus(), __pressKey("Enter", more)) : __tap(x, y, { touch: input === "touch", ...more }));
    if (b.taps === 2) {
      if (input === "mouse") hover(x, y);
      await press();
      await settle();
      if (e.dataset.state !== "armed") return { wrong: [name + ": the first press didn't arm it: " + said()] };
      [x, y] = middle(e);
    }
    posts.length = 0;
    if (input === "mouse") hover(x, y);
    if (input === "key") e.focus();
    const loose = input === "touch" || input === "hold";
    // Its middle: the kit draws a pressed button a little smaller.
    const [cx, cy] = middle(e), stays = (moment) => {
      const [nx, ny] = middle(e);
      if (!e.isConnected || Math.abs(nx - cx) > 1 || Math.abs(ny - cy) > 1) wrong.push(`${name}: it moved ${moment}, by ${Math.round(nx - cx)}, ${Math.round(ny - cy)} px${e.isConnected ? "" : ", and is gone"}`);
    };
    let shown = null;
    if (when !== "before") held = () => stays("as the hold ended");
    const read = (on) => (on ? JSON.stringify({ ...on.dataset }) + on.textContent.trim() : "");
    const look = () => { const on = input === "key" ? document.activeElement : document.elementFromPoint(x, y); shown = on && on.closest("button.act, .row-act"); };
    const past = when.endsWith("past the gate"), undo = [];
    const slip = () => {
      const at = e.closest(".detail-item, .uk-session"), label = e.querySelector(".uk-btn__label, .uk-option__label") || e, data = { ...e.dataset }, words = label.textContent, card = at && { ...at.dataset };
      undo.push(() => { for (const [el, was] of [[e, data], [at, card]]) if (el) { for (const k of Object.keys(el.dataset)) if (!(k in was)) delete el.dataset[k]; Object.assign(el.dataset, was); } label.textContent = data.label ?? words; delete e.dataset.state; delete e.dataset.label; });
      __mine();
      change(e);
    };
    if (past) {
      look();
      await press({ between: when.startsWith("down") ? async () => slip() : null, after: when.startsWith("up") ? async () => slip() : null });
    } else if (when === "before") {
      await bring(change);
      if (!loose) stays("before the press");
      look();
      await press();
    } else {
      look();
      await press({ between: when === "down" ? async () => { await bring(change); stays("under the press"); } : null, after: when === "up" ? async () => { await bring(change); stays("before the click"); } : null });
    }
    await settle();
    // What a refused hold says waits for the finger to be gone, and the page looks 20 times a second.
    for (let i = 0; i < 60 && !posts.length && !said(); i++) await sleep(5);
    const sent = posts.filter((p) => !p.path.startsWith("/auth"));
    if (past && sent.length) wrong.push(`${name}: sent ${JSON.stringify(sent[0].body)}, though it had changed since it was pressed`);
    if (sent.length > 1) wrong.push(`${name}: sent ${sent.length} times`);
    if (!sent.length) {
      const armedOnly = b.taps === 2 && e.dataset.state === "armed";
      if (!said()) wrong.push(`${name}: nothing was sent and nothing was said${armedOnly ? ", and it is still armed" : ""}`);
      if ($("button[data-state=armed]")) wrong.push(`${name}: a refused press left a button armed`);
    } else {
      const { body } = sent[0], on = b.want;
      if (on && JSON.stringify(body) !== on) wrong.push(`${name}: sent ${JSON.stringify(body)}, not ${on}`);
      else if (!on) b.want = JSON.stringify(body);
      if (when === "before" && loose && shown !== e) wrong.push(`${name}: another button was under the finger, and it was sent`);
    }
    // Put back by the test, which may be a while after its press.
    __mine();
    for (const f of undo) f();
    return { wrong, sent: sent.length, refused: sent.length ? 0 : 1 };
  }
  window.__grid = {
    buttons, changes,
    async run(i, input) {
      const all = { wrong: [], sent: 0, refused: 0 }, b = buttons[i];
      // What it sends when nothing changes is what it says.
      b.want = null;
      await one(b, ["nothing", () => {}], "before", input);
      if (!b.want) all.wrong.push(`${b.name}, ${input}: sent nothing with nothing changed: ${said()}`);
      for (const change of changes) for (const when of input === "hold" ? ["before", "down"] : ["before", "down", "up"]) {
        const r = await one(b, change, when, input);
        all.wrong.push(...r.wrong);
        all.sent += r.sent || 0;
        all.refused += r.refused || 0;
      }
      for (const change of sneaks) for (const when of input === "mouse" || input === "touch" ? ["down, past the gate", "up, past the gate"] : ["down, past the gate"]) {
        const r = await one(b, change, when, input);
        all.wrong.push(...r.wrong);
        all.refused += r.refused || 0;
      }
      return all;
    },
  };
  return true;
}

/** Runs in the page: writes down every change to it that didn't go through its gate. What the person
 * did a moment before is theirs, and what the kit marks on its own elements moves nothing. */
function watchGate() {
  let depth = 0, input = 0, on = null;
  const found = window.__bypassed = [];
  const LOOKS = /^(aria-|data-|title$|tabindex$|id$|role$|disabled$)/;
  // Who last wrote to a node, so that a change found names what made it.
  const wrote = new WeakMap(), sign = (e) => { if (on && e) wrote.set(e, new Error().stack.split("\n").map((l) => l.trim()).filter((l) => l && l !== "Error").slice(2, 5).join(" < ")); };
  for (const [proto, names, of] of [[Node.prototype, ["appendChild", "insertBefore", "removeChild", "replaceChild"], (e) => e], [Element.prototype, ["append", "prepend", "replaceChildren", "insertAdjacentHTML", "insertAdjacentElement"], (e) => e], [Element.prototype, ["remove", "before", "after", "replaceWith"], (e) => e.parentNode]])
    for (const name of names) { const real = proto[name]; proto[name] = function (...a) { sign(of(this)); return real.apply(this, a); }; }
  for (const [proto, name] of [[Node.prototype, "textContent"], [Element.prototype, "innerHTML"]]) { const real = Object.getOwnPropertyDescriptor(proto, name); Object.defineProperty(proto, name, { ...real, set(v) { sign(this); real.set.call(this, v); } }); }
  const note = (records) => {
    if (Date.now() - input < 100) return;
    for (const r of records) {
      const e = r.target.nodeType === 1 ? r.target : r.target.parentElement;
      if (!e || e.closest("#notices, [data-copy], uk-undo-bar, .uk-palette__empty, uk-count-header, .uk-session-list__empty") || (r.type === "attributes" && LOOKS.test(r.attributeName))) continue;
      if (r.attributeName === "style" && e.matches(".uk-hold") && [...e.style].every((k) => k === "--uk-hold-progress")) continue;
      const nodes = [...r.addedNodes, ...r.removedNodes];
      if (nodes.length && nodes.every((n) => n.nodeType === 1 && (n.hidden || n.matches(".uk-session") || n.matches(".uk-session__digit, .uk-session__more, .uk-sr-only")))) continue;
      found.push([r.type, r.attributeName || "", e.localName + "." + e.className, (e.textContent || "").slice(0, 40), `${Date.now() - input} ms after the last input, by`, wrote.get(r.target) || "something else"].join(" "));
    }
  };
  for (const ev of ["pointerdown", "pointerup", "click", "keydown", "keyup", "input", "toggle", "hashchange", "touchend"]) addEventListener(ev, () => { input = Date.now(); }, true);
  window.__mine = () => { input = Date.now(); };
  addEventListener("load", () => setTimeout(() => {
    on = new MutationObserver(note);
    on.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true });
  }, 1500));
  window.podioGateWatch = {
    enter() { if (!depth++ && on) note(on.takeRecords()); },
    leave() { if (!--depth && on) on.takeRecords(); },
    /** A write that changes the page once and not again keeps something the page can't take back. */
    once(name) { found.push(`"${name}" changed something besides the document`); },
  };
}

/** One tab, driven over the DevTools protocol. */
class Tab {
  static async launch(dir, watched = true) {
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
    await t.send("Page.addScriptToEvaluateOnNewDocument", { source: `${watched ? `(${watchGate})();` : ""} (${handTools})()` });
    await t.send("WebAuthn.enable");
    t.auth = (await t.send("WebAuthn.addVirtualAuthenticator", { options: {
      protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true,
    } })).authenticatorId;
    return t;
  }
  /** Another tab of the same browser, which shares its storage and its session. */
  async beside(url) {
    const { targetId } = await this.send("Target.createTarget", { url: "about:blank" });
    const t = new Tab(), host = new URL(this.ws.url).host;
    Object.assign(t, { n: 0, waits: new Map(), gone: null, loads: 0, errors: [], site: this.site, ws: new WebSocket(`ws://${host}/devtools/page/${targetId}`), shut: () => { t.ws.close(); return this.send("Target.closeTarget", { targetId }); } });
    await new Promise((ok) => t.ws.addEventListener("open", ok));
    t.ws.addEventListener("message", (m) => { const d = JSON.parse(m.data), w = t.waits.get(d.id); if (w) { t.waits.delete(d.id); if (d.error) w.no(new Error(d.error.message)); else w.ok(d.result); } if (d.method === "Page.loadEventFired") t.loads++; });
    for (const d of ["Page", "Runtime"]) await t.send(d + ".enable");
    await t.size(false);
    await t.go(url);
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
  at(sel) { return this.ev(`(() => { const e = ${sel}; const middle = () => { const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; };
    e.scrollIntoViewIfNeeded();
    // Behind the phone's tab bar counts as in view, but no one can press it there.
    const over = document.elementFromPoint(...middle());
    if (!over || !(e.contains(over) || over.contains(e))) e.scrollIntoView({ block: "center" });
    return middle(); })()`); }
  /** Presses `sel` as a hand does: it goes there first, and comes down once the button is where it
   * looked. A press sent to where it was before an update is a press beside it. */
  async down(sel) {
    let [x, y] = await this.at(sel);
    for (let i = 0; i < 20; i++) {
      if (!this.phone) await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      await this.ev("new Promise((ok) => requestAnimationFrame(() => requestAnimationFrame(() => ok(true))))");
      const [nx, ny] = await this.at(sel);
      if (Math.abs(nx - x) < 1 && Math.abs(ny - y) < 1) break;
      [x, y] = [nx, ny];
    }
    this.point = [x, y];
    if (this.phone) return this.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    return this.send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", clickCount: 1 });
  }
  async up() {
    const [x, y] = this.point;
    if (this.phone) return this.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    return this.send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", clickCount: 1 });
  }
  async click(sel) { await this.down(sel); await this.up(); await sleep(50); }
  /** Off everything that can be pressed: beside the page's column, and clear of the tabs, which stay at
   * the top of a page that is scrolled. */
  away() { return this.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 1, y: 430 }); }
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
/** Presses Enter where the focus is. */
async function enter(tab) {
  for (const type of ["keyDown", "keyUp"]) await tab.send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, ...(type === "keyDown" ? { text: "\r" } : {}) });
}
/** Leaves the next passkey prompt open until `confirmPrompt`; the authenticator then answers it. */
const holdPrompt = (tab) => tab.ev(`(() => { window.__gets = window.__ended = 0; const real = navigator.credentials.get.bind(navigator.credentials);
  const pressed = new Promise((ok) => { window.__confirm = ok; });
  navigator.credentials.get = (o) => { __gets++; return pressed.then(() => real(o)).finally(() => __ended++); }; return true; })()`);
const confirmPrompt = (tab) => tab.ev("__confirm(), true");

/** Writes down every place `sel` takes on the screen, frame by frame, and each action that is posted. */
const watchPlace = (tab, sel) => tab.ev(`(() => { const e = ${sel}; window.__e = e; window.__places = []; window.__lifted = Infinity; addEventListener("pointerup", () => { __lifted = performance.now(); }, { capture: true, once: true });
  window.__run = (window.__run || 0) + 1; const run = __run;
  const look = () => { if (run !== __run) return; if (e.isConnected) { const r = e.getBoundingClientRect(), at = [r.left, r.top, performance.now()]; const last = __places.at(-1); if (!last || last[0] !== at[0] || last[1] !== at[1]) __places.push(at); } requestAnimationFrame(look); };
  look();
  if (!window.__posts) { window.__posts = []; const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && !window.__other) __posts.push(JSON.parse(o.body).action || String(u)); return real(u, o); }; }
  __posts.length = 0; return true; })()`);
/** It stayed where it was: all the time, or only for the 0.7 s after a finger lifted in which another
 * tap may follow. */
async function keptPlace(tab, what, tapped = false) {
  const places = await tab.ev(`__places.filter((p, i) => !i || !${tapped} || p[2] < __lifted + 650)`), [x, y] = places[0];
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

/** Runs in the page: each button of a card that is as new as the server's, with other words than there. */
async function staleWords() {
  const got = window.__fetch ? await __fetch(location.pathname).catch(() => null) : null;
  if (!got || !got.ok || !(got.headers.get("content-type") || "").startsWith("text/html")) return [];
  const d = new DOMParser().parseFromString(await got.text(), "text/html"), wrong = [];
  const words = (b) => (b.querySelector(".uk-btn__label, .uk-option__label") || b).textContent.trim();
  const which = (b) => [b.dataset.action, b.dataset.pick, b.dataset.reply, b.dataset.free, b.dataset.gate, b.dataset.op, b.dataset.override, b.dataset.overrideRed].join();
  const cards = new Map([...d.querySelectorAll(".uk-session, .detail-item")].map((e) => [e.dataset.for ? "item " + e.dataset.for : e.dataset.id, e]));
  for (const e of document.querySelectorAll(".uk-session, .detail-item")) {
    const now = cards.get(e.dataset.for ? "item " + e.dataset.for : e.dataset.id);
    if (!now) continue;
    const says = new Map([...now.querySelectorAll("button.act, .row-act")].map((b) => [which(b), words(b)]));
    for (const b of e.querySelectorAll("button.act, .row-act")) if (says.has(which(b)) && says.get(which(b)) !== words(b)) wrong.push(`${words(b)}, not ${says.get(which(b))}`);
  }
  return wrong;
}

/** Serves the page with todo `b`'s row, detail and palette entry `n` times over, as a store with that
 * many cards would. */
const many = (b, n = 268) => {
  const whole = (h, at) => {
    const from = h.lastIndexOf("<", at), name = h.slice(from + 1).match(/^[\w-]+/)[0], tags = new RegExp(`<(/?)${name}\\b`, "g");
    tags.lastIndex = from;
    for (let deep = 0, m; (m = tags.exec(h)); ) if (!(deep += m[1] ? -1 : 1)) return h.slice(from, h.indexOf(">", m.index) + 1);
    throw new Error("no end");
  };
  return (h) => {
    const parts = [...h.matchAll(new RegExp(`(?<=<[^<>]*class="(uk-session|detail-item|uk-palette__item)[ "][^<>]*) data-(id|for)="todo:${b}@`, "g"))].map((m) => whole(h, m.index));
    assert.equal(parts.length, 3, "its row, its detail and its palette entry");
    for (const p of parts) h = h.replace(p, () => p + Array.from({ length: n }, (_, k) => p.replaceAll(`todo:${b}@`, `todo:${1000 + k}@`).replaceAll(`id="item-${b}`, `id="item-${1000 + k}`)).join(""));
    return h;
  };
};

/** Runs in the page: presses `first`, a control or a key, and then twice, `ms` after the list has
 * changed, where another card's button is now than was before, well away from the first press. */
const twice = `async (first, ms, touch, changes) => {
  const spots = () => [...document.querySelectorAll(".row-act, .detail-item:not([hidden]) button.act:not(:disabled)")].map((e) => ({ e, id: (e.closest(".uk-session")?.dataset.id || e.closest(".detail-item").dataset.for), r: e.getBoundingClientRect() })).filter((x) => x.r.width && !x.e.closest("[inert]") && x.r.top > 70 && x.r.bottom < innerHeight - 60);
  const middle = (r) => [r.left + r.width / 2, r.top + r.height / 2], sleep = (n) => new Promise((ok) => setTimeout(ok, n));
  const on = first(), key = typeof on === "string", [fx, fy] = key ? [-999, -999] : middle(on.getBoundingClientRect()), was = spots(), start = () => (key ? (document.querySelector(".uk-session[aria-selected=true]").focus(), ["keydown", "keyup"].forEach((type) => document.activeElement.dispatchEvent(new KeyboardEvent(type, { key: on, bubbles: true, cancelable: true })))) : __tap(fx, fy, { touch })), list = () => spots().map((x) => x.id + Math.round(x.r.top)).join(), old = list();
  const card = () => document.querySelector('.detail-item:not([hidden])')?.dataset.for.split('@')[0], full = () => document.querySelector('main').hasAttribute('data-full'), shown = [card(), full()].join();
  window.__posts.length = 0;
  if (!changes) start();
  for (const end = performance.now() + 15000; list() === old; await new Promise(requestAnimationFrame)) if (performance.now() > end) return { error: "the list never changed" };
  // The page counts from when the change is drawn.
  let at = performance.now();
  requestAnimationFrame(() => setTimeout(() => { at = performance.now(); }, 0));
  if (changes) start();
  await new Promise((ok) => requestAnimationFrame(() => setTimeout(ok, 0)));
  await sleep(ms - (performance.now() - at));
  let hit = null;
  for (const n of spots()) for (const o of was) {
    const l = Math.max(n.r.left, o.r.left), t = Math.max(n.r.top, o.r.top), r = Math.min(n.r.right, o.r.right), b = Math.min(n.r.bottom, o.r.bottom), x = (l + r) / 2, y = (t + b) / 2;
    if (n.id !== o.id && r - l > 8 && b - t > 4 && Math.hypot(x - fx, y - fy) > 60 && document.elementFromPoint(x, y)?.closest(".row-act, button.act") === n.e) hit ??= { x, y, was: o.id, is: n.id };
  }
  if (!hit) return { error: "no button where another was" };
  const one = performance.now() - at, opened = [card(), full()].join() !== shown;
  await __tap(hit.x, hit.y, { touch });
  await sleep(40);
  const two = performance.now() - at;
  await __tap(hit.x, hit.y, { touch });
  await sleep(400);
  return { ...hit, one, two, opened, sent: __posts.length, armed: document.querySelectorAll("[data-state=armed]").length, says: document.querySelector("#notices").textContent };
}`;
/** Runs in the page: what `twiceAt` and the cases with it look at. `rows` are the row buttons on the
 * screen, and `swap` a spot where one of `then` was that another has `now`, and had `before`. */
const rowTools = `window.__rows = () => [...document.querySelectorAll(".row-act")].map((e) => ({ e, id: e.closest(".uk-session").dataset.id.split("@")[0], r: e.getBoundingClientRect() })).filter((x) => x.r.height && x.r.top > 70 && x.r.bottom < innerHeight - 90);
  window.__swap = (then, now, before) => { for (const n of now) for (const o of then) { const t = Math.max(n.r.top, o.r.top), b = Math.min(n.r.bottom, o.r.bottom), l = Math.max(n.r.left, o.r.left), r = Math.min(n.r.right, o.r.right), x = (l + r) / 2, y = (t + b) / 2; const back = !before || before.some((x) => x.id === n.id && Math.abs(x.r.top - n.r.top) < 1); if (back && n.id !== o.id && b - t > 4 && r - l > 8 && document.elementFromPoint(x, y)?.closest(".row-act") === n.e) return { x, y, was: o.id, is: n.id }; } return null; };
  window.__wait = (n) => new Promise((ok) => setTimeout(ok, n));
  window.__changed = async (old, ms = 15000) => { const key = (l) => l.map((x) => x.id + Math.round(x.r.top)).join(); for (const end = performance.now() + ms; performance.now() < end; await new Promise(requestAnimationFrame)) { const is = __rows(); if (key(is) !== key(old)) return is; } return null; };
  window.__twiceAt = async (spot, touch) => { __posts.length = 0; const at = performance.now(); await __tap(spot.x, spot.y, { touch }); await __wait(40); const two = performance.now() - at; await __tap(spot.x, spot.y, { touch }); await __wait(400); return { was: spot.was, is: spot.is, two, sent: __posts.length, armed: document.querySelectorAll("[data-state=armed]").length, says: document.querySelector("#notices").textContent }; }; true`;
// On a slow machine the second press may come after the 0.7 s, and then it arms.
const refused = (what, r) => [...(r.sent || (r.armed && r.two < 650) ? [`${what}, where ${r.was} was and ${r.is} is: ${r.sent} sent, ${r.armed} armed`] : []), ...(/changed just before/.test(r.says) ? [] : [`${what}, where ${r.was} was and ${r.is} is: it says "${r.says}"`])];
/** Runs in the page: has `start` do something that moves what the page shows, and presses twice, `ms`
 * after it, where another button is now than was before, well away from where it began. */
const moveTools = `window.__p = []; { const f = window.fetch; window.fetch = (u, o) => { if (o?.method === "POST") { __p.push(JSON.parse(o.body)); return Promise.resolve(new Response(JSON.stringify({ error: "kept by the test" }), { status: 500 })); } return f(u, o); }; }
  window.__list = () => [...document.querySelectorAll(".uk-session")].filter((r) => r.getBoundingClientRect().height);
  window.__pick = (n) => document.querySelector("#inbox").select(__list().at(n).dataset.id, true);
  window.__key = (key) => { for (const type of ["keydown", "keyup"]) document.querySelector(".uk-session[aria-selected=true]").dispatchEvent(new KeyboardEvent(type, { key, bubbles: true, cancelable: true })); };
  window.__sort = (how) => { const s = document.querySelector("#sort"); s.value = [...s.options].find((o) => o.textContent.startsWith(how)).value; s.dispatchEvent(new Event("change", { bubbles: true })); };
  window.__press = async (e, dy) => { const r = e.getBoundingClientRect(), x = r.left + Math.min(60, r.width / 2), y = dy === undefined ? r.top + r.height / 2 : r.top + dy; await __tap(x, y, { touch: matchMedia("(max-width: 899px)").matches }); return [x, y]; };
  window.__moved = async (start, ms) => { const wait = (n) => new Promise((ok) => setTimeout(ok, n)), touch = matchMedia("(max-width: 899px)").matches;
    const acts = () => [...document.querySelectorAll(".row-act, button.act:not(:disabled)")].filter((e) => !e.closest("[inert], [hidden]")).map((e) => { const h = e.closest(".detail-item, .uk-session, .batch"); return { e, id: (h?.dataset.for || h?.dataset.id || "all").split("@")[0] + " " + (e.dataset.action || "row"), r: e.getBoundingClientRect() }; }).filter((x) => x.r.width && x.r.height && x.r.top > 4 && x.r.bottom < innerHeight - 4);
    const was = acts(), from = await start(), began = performance.now(); await wait(ms); let hit = null;
    for (const n of acts()) if (!n.e.closest("#detail")) for (const o of was) { const l = Math.max(n.r.left, o.r.left), t = Math.max(n.r.top, o.r.top), r = Math.min(n.r.right, o.r.right), b = Math.min(n.r.bottom, o.r.bottom), x = (l + r) / 2, y = (t + b) / 2; if (n.id !== o.id && r - l > 6 && b - t > 4 && (!Array.isArray(from) || Math.hypot(x - from[0], y - from[1]) > 60) && document.elementFromPoint(x, y)?.closest(".row-act, button.act") === n.e) hit ??= { x, y, was: o.id, is: n.id }; }
    if (!hit) return null;
    __p.length = 0; await __tap(hit.x, hit.y, { touch }); await wait(40); const two = performance.now() - began; await __tap(hit.x, hit.y, { touch }); await wait(350);
    return { was: hit.was, is: hit.is, two, sent: __p.length, armed: document.querySelectorAll("[data-state=armed]").length, says: document.querySelector("#notices").textContent }; }; true`;
/** What `twice` found that shouldn't be: a press is refused for 0.7 s, and says so, and then counts. */
const missed = (ms, r) => {
  if (r.error) return [`${ms} ms: ${r.error}`];
  if (ms >= 900) return r.sent === 1 ? [] : [`${ms} ms: by then it counts, and ${r.sent} were sent: ${r.says}`];
  const where = `${ms} ms, where ${r.was.split("@")[0]} was and ${r.is.split("@")[0]} is`;
  if (r.one > 650) return [`${where}: this machine pressed only after ${Math.round(r.one)} ms`];
  // On a slow machine the second press may come after the 0.7 s, and then it arms.
  return [...(r.sent || (r.armed && r.two < 650) ? [`${where}: ${r.sent} sent, ${r.armed} armed`] : []), ...(/changed just before/.test(r.says) ? [] : [`${where}: it says "${r.says}"`])];
};
/** Closes a notice as the list changes, by its button or its link, and presses another row. */
async function afterNotice(site, tab, link) {
  const ids = [], wrong = [];
  for (let i = 0; i < 24; i++) ids.push(site.todo(`Task ${i}`));
  await signIn(site, tab);
  for (const ms of [80, 250, 500, 900]) {
    const open = ids.pop();
    site.answer = (q) => (q.method === "POST" && q.url === "/todo" ? { status: 200, body: { id: open, action: "note", ...(link ? { url: "https://example.com/" } : {}) } } : null);
    await tab.ev("sessionStorage.clear()");
    await tab.go(site.origin + "/#needs");
    await tab.click(row(open) + ".querySelector('.uk-session__title')");
    await tab.click(item(open) + ".querySelector('details.free summary')");
    await tab.click(item(open) + ".querySelector('textarea[data-field=note]')");
    await tab.type("A note");
    await sleep(900);
    await tab.click(button(open, "note"));
    const first = `document.querySelector("#notices ${link ? "a" : "button"}")`;
    await tab.until(`!!${first}`, "the notice");
    site.answer = () => null;
    await tab.ev(`document.activeElement.blur(), addEventListener("click", (e) => { if (e.target.closest("#notices a")) e.preventDefault(); }, true), scrollTo(0, 0), true`);
    await tab.away();
    await sleep(1500);
    await watchPlace(tab, first);
    const done = tab.ev(`(${twice})(() => ${first}, ${ms}, false, true)`);
    await sleep(200);
    site.podio("todo", "add", `Another, ${ms}`, "--why", "It is waiting.");
    wrong.push(...missed(ms, await done));
  }
  assert.deepEqual(wrong, []);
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
      if (how === "on it") await keptPlace(tab, how, true);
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
    // A section that comes in above the list, with the pointer on a row's button.
    const b = site.todo("Another one"), act = row(b) + ".querySelector('.row-act')";
    await showItem(site, tab, b);
    const [rx, ry] = await tab.at(act);
    await watchPlace(tab, act);
    await move(tab, rx, ry);
    site.rewrite = (h) => h.replace('<div class="view" id="view-prs"', '<section class="config-errors"><h2>Config errors</h2><ul><li>One</li><li>Two</li><li>Three</li></ul></section>$&');
    site.todo("Something to read the page again for");
    await sleep(5000);
    await keptPlace(tab, "a section above, held");
    assert.ok(!(await tab.ev("!!document.querySelector('.config-errors')")));
    await tab.until("!!document.querySelector('.config-errors')", "the section, though the pointer stays", 12000);
    await sleep(500);
    await keptPlace(tab, "a section above, at rest");
    await tab.shot("section-around-a-resting-pointer-desktop");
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

  async "every button, whatever changes and whenever: it stays put, and sends what it said when it was pressed, or nothing"(site, tab) {
    const other = site.todo("Another task"), a = site.todo("First task"), d = decision(site, "Ship it?");
    const [m] = [7, 8].map((k) => site.todo(`Merge o/r#${k}`, "--merge", `https://github.com/o/r/pull/${k}@${HEAD}`));
    await signIn(site, tab);
    await tab.go(site.origin + "/#prs");
    await tab.until(`!!${button(m, "merge")} && !!document.querySelector(".batch")`, "the merge buttons");
    await tab.ev(`(${grid})(${JSON.stringify({ a, d, m, other })})`);
    const sizes = await tab.ev("[__grid.buttons.length, __grid.changes.length]");
    let sent = 0, refused = 0;
    const wrong = [];
    for (const input of ["mouse", "touch", "key"]) for (let b = 0; b < sizes[0]; b++) {
      const r = await tab.ev(`__grid.run(${b}, "${input}")`);
      wrong.push(...r.wrong);
      sent += r.sent;
      refused += r.refused;
    }
    // On a phone a risky button is held, and the hold is the press.
    await tab.size(true);
    await sleep(300);
    const held = await tab.ev(`__grid.run(__grid.buttons.findIndex((b) => b.name === "Merge"), "hold")`);
    wrong.push(...held.wrong);
    assert.ok(held.sent > 5, `a hold sends: ${held.sent}`);
    assert.deepEqual(wrong, []);
    assert.ok(sent > 50 && refused > 50, `both happen: ${sent} sent, ${refused} refused`);
    console.log(`     ${sent} presses sent what they said, ${refused} were refused and said so`);
  },

  async "an answer begun in an empty box is asked about when the question changes under it"(site, tab) {
    const d = decision(site, "Which region do we delete?");
    await signIn(site, tab);
    for (const phone of [false, true]) {
      await tab.size(phone);
      site.podio("decision", "set", String(d), "--title", "Which region do we delete?");
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      await tab.until(`${item(d)}.textContent.includes("do we delete")`);
      await tab.click(row(d) + ".querySelector('.uk-session__title')");
      await sleep(400);
      await tab.click(item(d) + ".querySelector('details.free summary')");
      const box = item(d) + ".querySelector('textarea[data-field=free]')", send = item(d) + ".querySelector('button.act[data-free]')";
      await tab.click(box);
      if (!phone) await tab.away();
      site.podio("decision", "set", String(d), "--title", "Which region is production?");
      await tab.until(`${item(d)}.textContent.includes("is production?")`, "the new question");
      await tab.until("document.querySelector('.detail__pos').textContent.includes('changed since you wrote')", "a line that says so, before anything is typed");
      await tab.type("eu-west, all of it");
      await sleep(900);
      await tab.click(send);
      await tab.until(`${item(d)}.querySelector('.result').textContent === "The question changed. Check your answer still fits, then send."`, "asked first");
      await tab.click(send);
      await sleep(500);
      assert.equal(site.podio("decision", "list").length, 1, "one press after being asked only arms it");
    }
    // The sign is there after a reload, and stays while the text is written again.
    await tab.size(false);
    site.podio("decision", "set", String(d), "--title", "Which region is idle?");
    await tab.go(site.origin + "/#needs");
    await tab.until(`${item(d)}.textContent.includes("is idle?")`);
    await tab.until("document.querySelector('.detail__pos').textContent.includes('changed since you wrote')", "the sign after a reload");
    await tab.click(item(d) + ".querySelector('textarea[data-field=free]')");
    await tab.ev("document.activeElement.select()");
    await tab.type("something else");
    assert.ok(await tab.ev("document.querySelector('.detail__pos').textContent.includes('changed since you wrote')"), "it is said until it is confirmed");
    await sleep(900);
    await tab.click(item(d) + ".querySelector('button.act[data-free]')");
    await tab.until("!document.querySelector('.detail__pos').textContent.includes('changed since you wrote')", "and no longer");
    assert.equal(site.podio("decision", "list").length, 1);
  },

  async "a change above the card puts no other button under the hand"(site, tab) {
    const long = (n) => `${n}, and here is all that has to be said about it so that the reply takes a line of its own`;
    const d = site.podio("decision", "add", "--title", "Which one?", "--what", "It asks.", "--why", "Why.", "--recommend", "Neither", "--reply", long("First"), "--reply", long("Second")).id;
    const [t1, t2] = [site.todo("Task one"), site.todo("Task two")];
    await signIn(site, tab);
    const above = (on) => { site.rewrite = on ? (h) => h.replace('<div class="view" id="view-prs"', '<section class="config-errors"><h2>Config errors</h2><ul><li>One</li></ul></section>$&') : (h) => h; };
    let n = 0;
    const again = () => site.podio("note", "again " + ++n);
    // A mouse on the second reply.
    await tab.go(site.origin + "/#needs");
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await sleep(1000);
    const second = `[...${item(d)}.querySelectorAll('button.act[data-reply]')][1]`, [x, y] = await tab.at(second);
    await watchPlace(tab, second);
    await move(tab, x, y);
    above(true);
    site.podio("todo", "set", String(t1), "Task one, reworded");
    await sleep(2500);
    const press = async () => { for (const type of ["mousePressed", "mouseReleased"]) await tab.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 }); };
    await press();
    await sleep(300);
    await press();
    await tab.until(`!${row(d)} || ${row(d)}.dataset.acted !== undefined`, "the reply that was aimed at");
    const answer = JSON.stringify(site.podio("decision", "list", "--all").find((q) => q.id === d).answer);
    assert.ok(answer.includes("Second") && !answer.includes("First"), answer);
    // A finger aiming at task two's row as the same comes in above: it may move, but the tap counts for nothing else.
    await tab.size(true);
    above(false);
    await tab.go(site.origin + "/#needs");
    await sleep(500);
    for (const wait of [30, 200, 450]) {
      const act = row(t2) + ".querySelector('.row-act')", [tx, ty] = await tab.at(act);
      await tab.ev(`window.__hit = false; new MutationObserver((_, o) => { if (!document.querySelector(".config-errors")) return; o.disconnect(); setTimeout(async () => { await __tap(${tx}, ${ty}, { touch: true }); __hit = true; }, ${wait}); }).observe(document.body, { subtree: true, childList: true }); true`);
      above(true);
      site.podio("decision", "add", "--title", `Another ${wait}?`, "--what", "It asks.", "--why", "Why.", "--recommend", "yes", "--reply", "yes", "--reply", "no");
      await tab.until("__hit");
      await sleep(200);
      assert.ok(await tab.ev("!document.querySelector('[data-state=armed]')"), `${wait} ms: nothing is armed`);
      assert.ok(await tab.ev("/nothing was sent/.test(document.querySelector('#notices').textContent)"), `${wait} ms: it says so`);
      above(false);
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      await sleep(500);
    }
    assert.equal(site.podio("todo", "list").length, 2);
  },

  async "the Merge all bar coming or going never moves Merge from under the pointer"(site, tab) {
    const m = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`);
    await signIn(site, tab);
    await tab.go(site.origin + "/#prs");
    const merge = button(m, "merge");
    await tab.until(`!!${merge} && !${merge}.disabled`);
    await sleep(1000);
    const [x, y] = await tab.at(merge);
    await watchPlace(tab, merge);
    await move(tab, x, y);
    site.todo("Merge o/r#8", "--merge", `https://github.com/o/r/pull/8@${HEAD}`);
    await sleep(4000);
    await keptPlace(tab, "the bar held");
    await tab.click(merge);
    assert.equal(await tab.ev(`${merge}.dataset.state`), "armed", "the press isn't lost");
    await keptPlace(tab, "and through the press");
    await tab.away();
    await tab.until("!!document.querySelector('.batch')", "the bar, once the pointer is away");
  },

  async "on a phone, Not doing is never recorded as Done"(site, tab) {
    await signIn(site, (site.todo("The first one"), tab));
    await tab.size(true);
    // The change comes first, then the finger, held for a while: as long as the eye takes, and longer.
    for (const [wait, hold] of [[50, 200], [100, 500], [300, 250], [400, 120]]) {
      const id = site.todo(`Aimed at ${wait}, ${hold}`), skip = button(id, "skip");
      await showItem(site, tab, id);
      const [x, y] = await tab.at(skip);
      await tab.ev(`window.__done = false; window.__sent = []; const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && !window.__other) __sent.push(JSON.parse(o.body).action); return real(u, o); };
        new MutationObserver((_, o) => { if (!${item(id)}?.querySelector(".note")) return; o.disconnect(); setTimeout(async () => { await __tap(${x}, ${y}, { touch: true, between: () => new Promise((ok) => setTimeout(ok, ${hold})) }); __done = true; }, ${wait}); }).observe(document.body, { subtree: true, childList: true }); true`);
      await noteFromElsewhere(tab, id, "a note that takes two lines ".repeat(3));
      await tab.until("__done", "the tap");
      await sleep(400);
      assert.ok(!(await tab.ev("__sent")).includes("done"), `${wait} ms after, held ${hold} ms: Done was recorded`);
      assert.ok(await tab.ev("/just changed|nothing was sent/.test(document.querySelector('#notices').textContent)"), "and it says so");
      site.podio("todo", "done", String(id));
    }
  },

  async "look again is true: the new version is there when the page says it"(site, tab) {
    const d = decision(site, "Ship it?"), no = `[...${item(d)}.querySelectorAll('button.act[data-reply]')].find((x) => x.dataset.reply === "no")`;
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.until(`!${no}.disabled`);
    // Pressed once and left to go back, with the pointer and focus still on it.
    await tab.click(no);
    assert.equal(await tab.ev(`${no}.dataset.state`), "armed");
    await sleep(500);
    site.podio("decision", "set", String(d), "--reply", "yes", "--reply", "later");
    await tab.until(`!${no} || ${no}.dataset.state !== "armed"`, "it stops waiting", 20000);
    if (await tab.ev(`!!${no}`)) {
      const [x, y] = await tab.at(no);
      for (const type of ["mousePressed", "mouseReleased"]) await tab.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
      await tab.until("document.querySelector('#notices').textContent.includes('Look again')");
    }
    assert.ok(await tab.ev(`!${no} && ${item(d)}.textContent.includes("later")`), "the new replies are on the screen by then");
    assert.equal(site.podio("decision", "list").length, 1);
  },

  async "on a phone a refused tap leaves nothing armed"(site, tab) {
    site.pr(HEAD, "REVIEW_REQUIRED");
    const m = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`);
    site.podio("config", "page.github_every=1s");
    await signIn(site, tab);
    await tab.size(true);
    const both = `${item(m)}.querySelector('button.act[data-action=approve-merge], button.act[data-action=merge]:not([data-override])')`;
    for (const [to, action, was] of [["APPROVED", "merge", "approve-merge"], ["REVIEW_REQUIRED", "approve-merge", "merge"]]) {
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      await tab.until(`${both}?.dataset.action === "${was}"`, was, 40000);
      await tab.click(row(m) + ".querySelector('.uk-session__title')");
      await tab.until(`!${both}.disabled`);
      await sleep(1000);
      const [x, y] = await tab.at(both);
      await tab.ev(`window.__done = false; new MutationObserver((_, o) => { if (${both}?.dataset.action !== "${action}") return; o.disconnect(); setTimeout(async () => { await __tap(${x}, ${y}, { touch: true }); __done = true; }, 60); }).observe(document.body, { subtree: true, childList: true }); true`);
      site.pr(HEAD, to);
      await tab.until("__done", `${action} under the finger`, 60000);
      assert.ok(await tab.ev("!document.querySelector('[data-state=armed]') && !/Hold to send/.test(document.querySelector('.detail').textContent)"), "nothing is armed");
      assert.ok(await tab.ev("document.querySelector('#notices').textContent.includes('nothing was sent')"));
    }
  },

  async "the diff loading moves nothing"(site, tab) {
    const m = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`), merge = button(m, "merge");
    await signIn(site, tab);
    for (const phone of [false, true]) {
      await tab.size(phone);
      await tab.go(site.origin + "/#needs");
      await tab.until(`!!${merge} && !${merge}.disabled`);
      await tab.click(row(m) + ".querySelector('.uk-session__title')");
      await sleep(500);
      let open;
      site.diff = new Promise((ok) => { open = ok; });
      await tab.click(item(m) + ".querySelector('details.diff summary')");
      await tab.until(`${item(m)}.querySelector(".diffbox").textContent.includes("Loading")`);
      await watchPlace(tab, merge);
      open();
      await tab.until(`${item(m)}.querySelector(".diffbox").textContent.includes("a line")`, "the diff");
      await sleep(300);
      await keptPlace(tab, "the diff loading");
      await tab.shot(`diff-loaded-${phone ? "phone" : "desktop"}`);
      site.diff = null;
    }
  },

  async "a hand that leaves while an update is put in doesn't keep it out"(site, tab) {
    const a = site.todo("The first one");
    await signIn(site, tab);
    const done = button(a, "done"), top = `${done}.getBoundingClientRect().top`;
    // Longer each time, so that what is below it always moves.
    let n = 0;
    for (const phone of [true, false]) for (const hand of ["leaves", "stays", "moves each time"]) {
      const what = `${phone ? "phone" : "desktop"}, ${hand}`, says = `${item(a)}.textContent.includes("${what}")`;
      await tab.size(phone);
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      await tab.click(row(a) + ".querySelector('.uk-session__title')");
      if (!phone) await tab.away();
      await sleep(1200);
      const [x, y] = await tab.at(done), [bx, by] = await tab.at(button(a, "skip"));
      // How the hand is changes once the update has been put in, and before the page notes how it is:
      // the page's clock runs past the time a hand is waited for, or the hand goes to the button beside it, ten times over.
      await tab.ev(`(() => { const now = performance.now.bind(performance), apply = podioPatch.apply; let skew = 0; performance.now = () => now() + skew; window.__held = false; window.__applied = 0;
        const point = (type, x, y) => document.elementFromPoint(x, y).dispatchEvent(new PointerEvent(type, { bubbles: true, pointerType: "mouse", clientX: x, clientY: y }));
        podioPatch.apply = (...x) => { const out = apply(...x); __applied++; if (podioHand.holds && out.held) __held = true;
          if ("${hand}" === "leaves" && !skew && podioHand.holds) skew = 20000;
          if ("${hand}" === "moves each time" && __applied <= 10) point("pointermove", __applied % 2 ? ${bx} : ${x}, __applied % 2 ? ${by} : ${y});
          return out; }; return true; })()`);
      let open;
      site.gate = new Promise((ok) => { open = ok; });
      site.podio("todo", "set", String(a), "--why", `${what}. `.repeat(20 * ++n));
      await sleep(2500);
      if (phone && hand === "leaves") await tab.ev(`__tap(${x}, ${y} - 40, { touch: true }).then(() => true)`);
      else await move(tab, x, y);
      const was = await tab.ev(top);
      open();
      site.gate = null;
      await tab.until("window.__held", `${what}: the hand to hold it back`, 5000);
      if (hand === "stays") {
        const asked = await tab.ev("__applied");
        await sleep(3000);
        assert.ok(!(await tab.ev(says)) && Math.abs((await tab.ev(top)) - was) <= 1, `${what}: a hand that is there holds the page`);
        assert.ok((await tab.ev("__applied")) - asked <= 1, `${what}: it isn't asked again and again: ${(await tab.ev("__applied")) - asked} times`);
      }
      if (hand === "moves each time") {
        await tab.until("__applied >= 11", `${what}: it asks each time`, 8000);
        await sleep(1500);
        const asked = await tab.ev("__applied");
        await sleep(2000);
        assert.ok((await tab.ev("__applied")) - asked <= 1 && !(await tab.ev(says)), `${what}: and then no more, with the hand still there`);
      }
      // Out of the window: any place on a phone's screen may be near a button.
      if (hand !== "leaves") await tab.ev(`document.documentElement.dispatchEvent(new PointerEvent("pointerleave")), true`);
      await tab.until(says, `${what}: the update, once the hand has gone`, 5000);
      await sleep(1000);
      const tries = await tab.ev("__applied");
      await sleep(3000);
      assert.equal((await tab.ev("__applied")) - tries, 0, `${what}: the page is idle at the end`);
      assert.ok(tries < 25, `${what}: it asked ${tries} times`);
      console.log(`     ${what}: put in with ${tries} tries`);
    }
  },

  async "a finger that has scrolled and rests has nothing move under it"(site, tab) {
    await signIn(site, (site.todo("The first one"), tab));
    await tab.size(true);
    const touch = (type, ...at) => tab.send("Input.dispatchTouchEvent", { type, touchPoints: at.map(([x, y], id) => ({ x, y, id })) });
    const long = "A much longer reason than there was. ".repeat(8);
    let b, n = 0;
    const open = async (what) => {
      b = site.todo(what, ...Array.from({ length: 40 }, (_, i) => ["--step", `Step ${i} to take`]).flat());
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      await tab.click(row(b) + ".querySelector('.uk-session__title')");
      await sleep(1000);
      assert.ok(await tab.ev("document.querySelector('main').hasAttribute('data-full') && document.querySelector('#detail').scrollHeight > 1200"), "a plain tap opens it, and it is long");
      await tab.ev(`document.querySelector("#detail").scrollTop = 500; window.__li = [...${item(b)}.querySelectorAll("li")][25]; window.__off = () => __li.getBoundingClientRect().top + document.querySelector("#detail").scrollTop; window.__sent = 0; { const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST") __sent++; return real(u, o); }; } true`);
      await sleep(500);
      await tab.ev("window.__was = __off(); true");
    };
    const update = () => site.podio("todo", "set", String(b), "--why", `Take ${++n}. ${long}`), came = () => `${item(b)}.textContent.includes("Take ${n}.")`;
    const scroll = async () => { await touch("touchStart", [200, 600]); await touch("touchMove", [200, 560]); };
    const quiet = async (what) => assert.deepEqual(await tab.ev("[__sent, document.querySelectorAll('[data-state=armed]').length]"), [0, 0], `${what}: nothing is sent or armed`);
    for (const rest of [0, 1000, 3000]) {
      const what = `rests ${rest} ms, then an update`;
      await open(what);
      await scroll();
      await sleep(rest);
      update();
      await sleep(2500);
      assert.ok(!(await tab.ev(came())) && Math.abs(await tab.ev("__off() - __was")) <= 1, `${what}: it moved ${await tab.ev("__off() - __was")} px`);
      await touch("touchEnd");
      await tab.until(came(), `${what}: the update, once the finger is gone`, 3000);
      await quiet(what);
    }
    // One that stays: at ten seconds without a sign of it the update comes in.
    await open("stays");
    await scroll();
    const at = Date.now();
    update();
    await sleep(8000);
    assert.ok(!(await tab.ev(came())), "held until then");
    await tab.until(came(), "the update, with the finger still there", 6000);
    console.log(`     a finger that stays holds an update for ${((Date.now() - at) / 1000).toFixed(1)} s`);
    await touch("touchEnd");
    await quiet("stays");
    // Of two fingers one goes, and the other still holds.
    await open("two fingers");
    await scroll();
    await touch("touchStart", [200, 560], [300, 300]);
    await touch("touchEnd", [200, 560]);
    update();
    await sleep(2500);
    assert.ok(!(await tab.ev(came())), "held by the finger that is left");
    await touch("touchEnd");
    await tab.until(came(), "the update, once both are gone", 3000);
    await quiet("two fingers");
    // The page is put away under it, and its end is never told.
    await open("put away");
    await scroll();
    await tab.ev(`Object.defineProperty(document, "hidden", { value: true, configurable: true }); document.dispatchEvent(new Event("visibilitychange")); delete document.hidden; true`);
    update();
    await tab.until(came(), "updates to go on", 4000);
    await touch("touchEnd");
    // A flick goes on by itself after the finger, as far and as smoothly with an update on its way.
    const far = [];
    for (const busy of [false, true]) {
      await open(`a flick, ${busy ? "with" : "without"} an update`);
      await tab.ev(`document.querySelector("#detail").scrollTop = 0; window.__gaps = []; { let last = 0; const f = (t) => { if (last) __gaps.push(t - last); last = t; requestAnimationFrame(f); }; requestAnimationFrame(f); } true`);
      await sleep(400);
      if (busy) update();
      await touch("touchStart", [200, 600]);
      for (let y = 570; y >= 300; y -= 30) { await touch("touchMove", [200, y]); await sleep(12); }
      await touch("touchEnd");
      await sleep(700);
      far.push(await tab.ev(`document.querySelector("#detail").scrollTop`));
      assert.ok(await tab.ev("Math.max(...__gaps.slice(-60)) < 120"), `a gap of ${await tab.ev("Math.max(...__gaps.slice(-60))")} ms`);
      if (busy) await tab.until(came(), "the update, after the flick", 4000);
      await quiet("a flick");
    }
    assert.ok(far[0] > 200 && far[1] > far[0] * 0.8, `it went ${far[1]} px, and ${far[0]} px without an update`);
    console.log(`     a flick went ${Math.round(far[0])} px, and ${Math.round(far[1])} px with an update on its way`);
  },

  async "a finger whose target is taken out under it isn't thought to be still down"(site, tab) {
    const t = site.todo("The first one");
    await signIn(site, tab);
    await tab.size(true);
    await tab.go(site.origin + "/#needs");
    await sleep(500);
    await tab.ev(`(() => { __mine(); const d = document.createElement("div"); d.id = "under"; d.style = "position:fixed;inset:300px 0 auto 0;height:200px"; document.body.append(d); })()`);
    // A browser tells the end of a touch only to the node it began on, and a scroll cancels the pointer.
    await tab.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: 100, y: 450 }] });
    for (let y = 440; y > 340; y -= 20) await tab.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: 100, y }] });
    await tab.ev("__mine(); document.querySelector('#under').remove()");
    await tab.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await sleep(1200);
    assert.equal(await tab.ev("podioHand.down"), false);
    site.podio("todo", "set", String(t), "The first one, reworded");
    await tab.until(`${row(t)}.textContent.includes("reworded")`, "updates go on");
  },

  async "a press on a button that has just gone out of use says so"(site, tab) {
    const a = site.todo("First task"), done = button(a, "done");
    await signIn(site, tab);
    await tab.size(true);
    await showItem(site, tab, a);
    const [x, y] = await tab.at(done), me = await tab.ev("(async () => (await fetch('/whoami')).json())()");
    site.answer = (q) => (q.url === "/whoami" ? { status: 200, body: { ...me, can_answer: false } } : null);
    await tab.ev(`window.dispatchEvent(new Event("focus")); true`);
    await tab.until(`${done}.disabled`);
    await tab.ev(`__tap(${x}, ${y}, { touch: true })`);
    await tab.until("/nothing was sent|isn't available/.test(document.querySelector('#notices').textContent)", "a word about it", 3000);
  },

  async "a press that loses the window is refused, also when its click comes"(site, tab) {
    const id = site.todo("Send the reminder");
    await signIn(site, tab);
    for (const how of ["blur", "pointercancel", "another tab"]) {
      site.podio("todo", "set", String(id), "Send the reminder");
      await showItem(site, tab, id);
      const done = button(id, "done");
      await tab.send("Page.bringToFront");
      await watchPlace(tab, done);
      await tab.down(done);
      if (how === "another tab") {
        // Only a full browser takes the focus away: the headless shell has none to lose.
        await tab.ev("window.__blurs = 0; addEventListener('blur', () => { __blurs++; }); true");
        const { targetId } = await tab.send("Target.createTarget", { url: "about:blank" });
        await sleep(500);
        const lost = await tab.ev("__blurs");
        console.log(`     the page ${lost ? "lost" : "can't lose"} its focus in this browser`);
        await tab.send("Target.closeTarget", { targetId });
        if (!lost) { await tab.away(); await tab.up(); continue; }
      } else await tab.ev(how === "blur" ? `window.dispatchEvent(new Event("blur")), true` : `${done}.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, isPrimary: true, pointerType: "mouse" })), true`);
      site.podio("todo", "set", String(id), "Delete the account");
      await sleep(3500);
      await tab.up();
      await sleep(500);
      assert.deepEqual(await tab.ev("__posts"), [], `${how}: sent`);
      assert.ok(await tab.ev("/nothing was sent/.test(document.querySelector('#notices').textContent)"), `${how}: it says so`);
    }
  },

  async "an armed button is armed for what it was, and for nothing it becomes"(site, tab) {
    const d = decision(site, "Keep the backups?"), yes = `[...${item(d)}.querySelectorAll('button.act[data-reply]')].find((x) => x.dataset.reply === "yes")`;
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.until(`!!${yes} && !${yes}.disabled`);
    await sleep(900);
    await watchPlace(tab, yes);
    // The page is served late, and its first answer is still the old card.
    let late = true;
    const old = await (await fetch(site.origin + "/")).text();
    site.rewrite = (h) => { if (!late) return h; return old.replace(/data-version="[^"]*"/, `data-version="late${Date.now()}"`); };
    await tab.click(yes);
    await tab.until(`${yes}.dataset.state === "armed"`);
    site.podio("decision", "set", String(d), "--title", "Delete the backups?");
    await sleep(400);
    await tab.click(yes);
    await tab.until("__posts.length === 1", "the press that is refused");
    let armed = false;
    for (let i = 0; i < 24 && !armed; i++) {
      if (await tab.ev(`!!${yes} && !${yes}.disabled && ${yes}.dataset.state !== "armed"`)) { await tab.click(yes); armed = await tab.ev(`${yes}.dataset.state === "armed"`); }
      await sleep(50);
    }
    assert.ok(armed, "armed on the old card");
    late = false;
    await tab.until(`${item(d)}.textContent.includes("Delete the backups?") || Date.now() - (window.__from ||= Date.now()) > 4000`, "the new card, if it comes in");
    if (await tab.ev(`${item(d)}.textContent.includes("Delete the backups?")`)) assert.notEqual(await tab.ev(`${yes}.dataset.state`), "armed", "still armed on another question");
    await sleep(900);
    await tab.click(yes);
    await sleep(600);
    assert.equal(site.podio("decision", "list").length, 1, "one press answered it");
  },

  async "a second tap after an action that finishes a card does nothing to the next"(site, tab) {
    await signIn(site, (site.todo("The first one"), tab));
    const kinds = [
      ["Done", (id) => button(id, "done"), 1], ["Not doing", (id) => button(id, "skip"), 1],
      ["a reply", (id) => `${item(id)}.querySelector('button.act[data-reply=yes]')`, 2], ["Send", (id) => `${item(id)}.querySelector('button.act[data-free]')`, 2],
      ["a row's Done", (id) => `${row(id)}.querySelector('.row-act')`, 2],
    ];
    const left = () => ["todo", "decision"].reduce((n, k) => n + site.podio(k, "list").length, 0);
    for (const phone of [true, false]) for (const [name, at, taps] of kinds) for (const wait of name === "Done" ? [0, 150, 350, 550] : [0, 400]) {
      if (name === "a row's Done" && wait) continue;
      const what = `${name}, ${phone ? "phone" : "desktop, opened by its address"}, ${wait} ms`;
      await tab.size(phone);
      // Two alike, so that the next has the same button in the same place.
      const add = () => (/reply|Send/.test(name) ? decision(site, "Ship it?") : site.todo("To do"));
      const [a] = [add(), add()], n = left();
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      if (name !== "a row's Done") { await tab.ev(`location.hash = "#item-" + encodeURIComponent(${item(a)}.dataset.for)`); await sleep(400); }
      const b = at(a);
      if (name === "Send") {
        await tab.ev(`__mine(); document.querySelectorAll("details.free").forEach((d) => { d.open = true; })`);
        await tab.click(`${item(a)}.querySelector('textarea[data-field=free]')`);
        await tab.type("eu-west");
      }
      await tab.until(`!${b}.disabled`, what);
      await sleep(1000);
      if (taps === 2) { await tab.click(b); await tab.until(`${b}.dataset.state === "armed"`, what + ": armed"); }
      const [x, y] = await tab.at(b);
      // The tap after it, and more as soon as another card is there.
      await tab.ev(`window.__tapped = 0; { const mine = ${item(a)}; const more = async () => { __tapped++; await __tap(${x}, ${y}, { touch: ${phone} }); setTimeout(async () => { await __tap(${x}, ${y}, { touch: ${phone} }); __tapped++; }, 90); };
        const see = () => { if (mine.hidden || !mine.isConnected || !document.querySelector("main").hasAttribute("data-full")) return void setTimeout(more, ${wait}); requestAnimationFrame(see); }; if (${name !== "a row's Done"}) requestAnimationFrame(see); } true`);
      await tab.click(b);
      await tab.ev(`__tap(${x}, ${y}, { touch: ${phone} })`);
      if (name !== "a row's Done") await tab.until("__tapped === 2", what + ": the taps");
      await sleep(700);
      assert.equal(left(), n - 1, `${what}: only the one it was on is over`);
    }
  },

  async "a rule list that changes never puts another Revoke under the pointer"(site, tab) {
    site.todo("The first one");
    await signIn(site, tab);
    // The rules are of this test: the page is told of them, and what it revokes is kept.
    await tab.send("Page.addScriptToEvaluateOnNewDocument", { source: `window.__revoked = []; { const real = window.fetch; window.__rules = ["alpha", "beta", "gamma", "delta"].map((k) => ({ key: "allow." + k, rule: "Allow " + k, scope: "t", login: "me@github", at: "2026-12-01T00:00:00Z" }));
      window.fetch = async (u, o) => { if (String(u).endsWith("/security/set")) { const b = JSON.parse(o.body); __revoked.push(b.key); await new Promise((ok) => setTimeout(ok, 900)); __rules = __rules.filter((r) => r.key !== b.key); return new Response(JSON.stringify({ key: b.key }), { status: 200 }); }
        const r = await real(u, o); if (!String(u).endsWith("/whoami")) return r; return new Response(JSON.stringify({ ...(await r.json()), allow_rules: __rules })); }; }` });
    await tab.go(site.origin + "/#more");
    await tab.until("!!document.querySelector('details.settings')");
    await tab.ev("__mine(); document.querySelector('details.settings').open = true");
    const revoke = (k) => `document.querySelector('.allow-item button[data-key="allow.${k}"]')`;
    await tab.until(`!!${revoke("alpha")} && !${revoke("alpha")}.disabled`);
    await sleep(900);
    await tab.click(revoke("alpha"));
    await tab.click(revoke("alpha"));
    await tab.until("__revoked.length === 1");
    const [x, y] = await tab.at(revoke("gamma"));
    await watchPlace(tab, revoke("gamma"));
    await move(tab, x, y);
    await sleep(3000);
    await keptPlace(tab, "the rule aimed at");
    for (let i = 0; i < 2; i++) { for (const type of ["mousePressed", "mouseReleased"]) await tab.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 }); await sleep(300); }
    assert.deepEqual(await tab.ev("__revoked"), ["allow.alpha", "allow.gamma"]);
    await tab.away();
    await tab.until(`!${revoke("alpha")} && !${revoke("gamma")}`, "the list, once the pointer is away");
  },

  async "a setting being typed isn't lost when an earlier one is saved"(site, tab) {
    site.todo("The first one");
    await signIn(site, tab);
    await tab.send("Page.addScriptToEvaluateOnNewDocument", { source: `{ const real = window.fetch; window.__rules = [{ key: "allow.alpha", rule: "Allow alpha", scope: "t", login: "me@github", at: "2026-12-01T00:00:00Z" }];
      window.fetch = async (u, o) => { if (String(u).endsWith("/security/set")) { window.__asked = true; await new Promise((ok) => setTimeout(ok, 1500)); __rules = []; return new Response(JSON.stringify({ key: "allow.alpha" }), { status: 200 }); }
        const r = await real(u, o); if (!String(u).endsWith("/whoami")) return r; return new Response(JSON.stringify({ ...(await r.json()), allow_rules: __rules })); }; }` });
    await tab.go(site.origin + "/#more");
    const revoke = "document.querySelector('.allow-item button')", box = "document.querySelector('input[aria-label=gates_off]')";
    await tab.until(`!!${revoke} && !${revoke}.disabled`);
    await tab.ev("__mine(); document.querySelector('details.settings').open = true");
    await sleep(900);
    await tab.click(revoke);
    await tab.click(revoke);
    await tab.until("window.__asked");
    await tab.click(box);
    await tab.type("half a wo");
    await sleep(2500);
    assert.deepEqual(await tab.ev(`[${box}.value, document.activeElement === ${box}]`), ["half a wo", true]);
  },

  async "a setting's text field shows what is stored after every answer, and changes only from that"(site, tab) {
    const file = join(site.dir, "home/.config/podio/security.json"), stored = () => JSON.parse(readFileSync(file, "utf8"));
    site.podio("security", "set", "gates_off", "x");
    site.podio("security", "set", "gates_off", "bot", "--scope", "t");
    site.todo("The first one");
    await signIn(site, tab);
    const row = "[...document.querySelectorAll('details.settings li')].find((e) => e.querySelector('[aria-label=gates_off]'))", box = `${row}.querySelector('input')`;
    await tab.ev("__mine(); document.querySelector('details.settings').open = true");
    await sleep(900);
    const shows = () => tab.ev(`[${box}.value, ${row}.querySelector('.muted').textContent]`), machine = (v) => " this scope's own; the whole machine's is " + v;
    const said = (text) => tab.until(`[...document.querySelectorAll('#notices *')].some((e) => e.textContent.includes(${JSON.stringify(text)}))`, text);
    const change = async (text) => { await tab.click(box); await tab.ev(`${box}.select()`); await tab.type(text); await enter(tab); };
    assert.deepEqual(await shows(), ["bot", machine("x")]);
    await change("y");
    await said('["x"] → ["y"]');
    await tab.until(`${box}.value === "bot"`, "the scope's own value again");
    assert.deepEqual(await shows(), ["bot", machine("y")]);
    const doc = stored();
    doc.machine.gates_off = ["zz"];
    writeFileSync(file, JSON.stringify(doc));
    await change("w");
    await said("Couldn't change gates_off");
    await tab.until(`${box}.value === "bot"`, "the scope's own value after a refusal");
    assert.deepEqual(await shows(), ["bot", machine("zz")]);
    assert.deepEqual(stored().machine.gates_off, ["zz"]);
    await change("w");
    await said('["zz"] → ["w"]');
    assert.deepEqual(stored().machine.gates_off, ["w"]);
  },

  async "a setting changed elsewhere isn't replaced from a panel that never showed it"(site, tab) {
    const file = join(site.dir, "home/.config/podio/security.json"), stored = () => JSON.parse(readFileSync(file, "utf8"));
    site.podio("security", "set", "gates_off", "x");
    site.todo("The first one");
    await signIn(site, tab);
    const box = "document.querySelector('input[aria-label=gates_off]')";
    await tab.ev("__mine(); document.querySelector('details.settings').open = true");
    await sleep(900);
    await tab.click(box);
    await tab.ev(`${box}.select()`);
    await tab.type("half");
    const doc = stored();
    doc.machine.gates_off = ["zz"];
    writeFileSync(file, JSON.stringify(doc));
    // The page has read it by now, and leaves the panel as it is while someone types there.
    const reads = await tab.ev("performance.getEntriesByName(location.origin + '/whoami').length");
    await tab.ev("window.dispatchEvent(new Event('focus'))");
    await tab.until(`performance.getEntriesByName(location.origin + '/whoami').length > ${reads}`, "a newer read");
    await sleep(500);
    await enter(tab);
    await tab.until("[...document.querySelectorAll('#notices *')].some((e) => e.textContent.includes(\"Couldn't change gates_off\"))");
    assert.deepEqual(stored().machine.gates_off, ["zz"]);
  },

  async "what is typed while a note is being saved stays, and is saved next"(site, tab) {
    const id = site.todo("The first one");
    await signIn(site, tab);
    await showItem(site, tab, id);
    const box = `${item(id)}.querySelector('textarea[data-field=note]')`, save = button(id, "note");
    await tab.ev(`__mine(); ${box}.closest("details").open = true`);
    await tab.click(box);
    await tab.type("The first part");
    await sleep(900);
    site.slow = 1500;
    await tab.click(save);
    await tab.click(box);
    await tab.type(", and more");
    await tab.until(`${item(id)}.querySelector(".result").textContent !== "Working…" && !${save}.disabled`, "the first to be saved");
    assert.equal(await tab.ev(`${box}.value`), ", and more");
    site.slow = 0;
    await sleep(1200);
    await tab.click(save);
    await tab.until(`${item(id)}.textContent.includes(", and more") && ${box}.value === ""`, "the second", 6000).catch(async () => { await tab.click(save); await tab.until(`${box}.value === ""`, "the second, once confirmed"); });
    const notes = JSON.stringify(site.podio("todo", "list"));
    assert.ok(notes.includes("The first part") && notes.includes(", and more"), notes);
  },

  async "all of a long headline can be read, and it moves nothing"(site, tab) {
    const id = site.todo("The first one"), long = "Merge the release first, then answer the two questions about the region, and look at the failed run before anything else because it holds up everybody. ".repeat(2).trim();
    await signIn(site, tab);
    site.rewrite = (h) => h.replace(/<h1 class="headline"[^>]*>[^<]*<\/h1>/, `<h1 class="headline" title="${long}">${long}</h1>`);
    for (const phone of [false, true]) {
      await tab.size(phone);
      await tab.go(site.origin + "/#needs");
      await sleep(1000);
      const act = `${row(id)}.querySelector('.row-act')`;
      await watchPlace(tab, act);
      const more = "document.querySelector('#headline-more')";
      assert.ok(await tab.ev(`!!${more} && !${more}.hidden`), "it says there is more");
      assert.ok(await tab.ev(`(() => { const a = ${more}.getBoundingClientRect(); return [...document.querySelectorAll("#sort, #views a, #keys")].every((e) => { const b = e.getBoundingClientRect(); return !b.width || a.right <= b.left || a.left >= b.right || a.bottom <= b.top || a.top >= b.bottom; }) && a.right <= innerWidth; })()`), "it covers nothing else that can be pressed");
      await tab.shot(`headline-cut-${phone ? "phone" : "desktop"}`);
      await tab.click(more);
      const all = "document.querySelector('#headline-all')";
      assert.ok(await tab.ev(`(() => { const e = ${all}, r = e.getBoundingClientRect(); return !e.hidden && e.textContent === ${JSON.stringify(long)} && e.scrollHeight <= e.clientHeight + 1 && r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight; })()`), "all of it is on the screen");
      await tab.shot(`headline-open-${phone ? "phone" : "desktop"}`);
      await tab.click(all);
      assert.ok(await tab.ev(`${all}.hidden`), "a press on it closes it");
      await keptPlace(tab, "the row's button");
    }
    site.rewrite = (h) => h;
    await tab.go(site.origin + "/#needs");
    assert.ok(await tab.ev("document.querySelector('#headline-more')?.hidden !== false"), "a short one needs no button");
  },

  async "a page with 270 cards loads and takes an update without stopping"(site, tab) {
    const a = site.todo("The first one"), b = site.todo("One of many");
    await signIn(site, tab);
    site.rewrite = many(b);
    const works = `(() => { try { return document.querySelectorAll(".uk-session").length > 260 && !!customElements.get("uk-session-list") && !${button(a, "done")}.disabled; } catch { return false; } })()`;
    for (const [phone, slow, most] of [[false, 1, 6000], [true, 4, 25000]]) {
      await tab.size(phone);
      await tab.send("Page.navigate", { url: "about:blank" });
      await tab.send("Emulation.setCPUThrottlingRate", { rate: slow });
      const at = Date.now();
      await tab.send("Page.navigate", { url: site.origin + "/#needs" });
      await tab.until(works, "a page that works", 120000).catch(() => {});
      const took = Date.now() - at;
      assert.ok(took < most, `${phone ? "phone" : "desktop"}: it took ${took} ms until a tap works`);
      await tab.ev("window.__long = 0; new PerformanceObserver((l) => { for (const e of l.getEntries()) __long = Math.max(__long, e.duration); }).observe({ type: 'longtask' }); true");
      site.podio("todo", "set", String(a), `The first one, reworded ${slow}`);
      await tab.until(`${row(a)}.textContent.includes("reworded ${slow}")`, "the update");
      await sleep(1500);
      const long = await tab.ev("__long");
      assert.ok(long < 300 * slow, `${phone ? "phone" : "desktop"}: a task of ${Math.round(long)} ms for one card`);
      await tab.send("Emulation.setCPUThrottlingRate", { rate: 1 });
      console.log(`     ${phone ? "phone at 4x" : "desktop"}: ${took} ms until a tap works, longest task of an update ${Math.round(long)} ms`);
    }
  },

  async "a press beside the open headline, or on it, closes it and presses nothing else"(site, tab) {
    const [id] = Array.from({ length: 8 }, (_, i) => site.todo(`Task ${i}`)), long = "Merge the release first, then answer the two questions about the region, and look at the failed run before anything else because it holds up everybody. ".repeat(2).trim();
    await signIn(site, tab);
    site.rewrite = (h) => h.replace(/<h1 class="headline"[^>]*>[^<]*<\/h1>/, `<h1 class="headline" title="${long}">${long}</h1>`);
    const all = "document.querySelector('#headline-all')", more = "document.querySelector('#headline-more')", act = `${row(id)}.querySelector('.row-act')`;
    for (const phone of [true, false]) {
      await tab.size(phone);
      await tab.go(site.origin + "/#needs");
      await tab.until(`!${act}.disabled`);
      await tab.click(more);
      await sleep(900);
      const [x, y] = await tab.ev(`(() => { const a = ${all}.getBoundingClientRect(), r = [...document.querySelectorAll(".row-act")].map((e) => e.getBoundingClientRect()).find((r) => r.top > a.bottom && r.bottom < innerHeight - 80); return [r.left + r.width / 2, r.top + r.height / 2]; })()`);
      const was = await tab.ev("location.hash");
      const press = async () => { for (const type of phone ? ["touchStart", "touchEnd"] : ["mouseMoved", "mousePressed", "mouseReleased"]) await tab.send(phone ? "Input.dispatchTouchEvent" : "Input.dispatchMouseEvent", phone ? { type, touchPoints: type === "touchEnd" ? [] : [{ x, y }] } : { type, x, y, ...(type === "mouseMoved" ? {} : { button: "left", clickCount: 1 }) }); };
      await watchPlace(tab, act);
      await press();
      await sleep(100);
      const what = phone ? "phone" : "mouse";
      assert.ok(await tab.ev(`${all}.hidden`), `${what}: it closes`);
      const none = async (press) => assert.deepEqual(await tab.ev(`[location.hash, document.querySelectorAll("[data-state=armed]").length, __posts.length]`), [was, 0, 0], `${what}: nothing under it is pressed, ${press}`);
      await none("by the same press");
      await press();
      await sleep(300);
      await none("nor by a second one that follows at once");
      // Safari sends the click of a tap only to an element with a handler of its own.
      assert.ok(await tab.ev(`[${all}, document.querySelector("#headline-shade")].every((e) => typeof e.onclick === "function")`), "both can be tapped in Safari");
    }
  },

  async "the button for new rows goes when it is pressed, and a second click there presses nothing"(site, tab) {
    const ids = [];
    for (let i = 0; i < 24; i++) ids.push(site.todo(`Task ${i}`));
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.away();
    await tab.ev("scrollTo(0, 500)");
    await sleep(1200);
    const pill = "document.querySelector('#new-rows')";
    const press = async (x, y) => { for (const type of ["mousePressed", "mouseReleased"]) await tab.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 }); };
    for (const twice of [false, true]) {
      const n = site.todo(`One more, ${twice}`);
      await tab.until(`!${pill}.hidden`);
      await sleep(1200);
      const [x, y] = await tab.at(pill);
      await move(tab, x, y);
      await sleep(300);
      await watchPlace(tab, pill);
      const was = await tab.ev("location.hash");
      // What comes in may bring a button to where the mouse is.
      if (twice) await tab.ev(`${pill}.addEventListener("click", () => setTimeout(() => { const r = [...document.querySelectorAll(".row-act")].map((e) => e.getBoundingClientRect()).find((r) => r.top > 0); window.__under = r && r.left; const s = new CSSStyleSheet(); s.replaceSync("#inbox .row-act { position: relative; left: " + (${x} - r.left - r.width / 2) + "px }"); document.adoptedStyleSheets = [s]; scrollBy(0, [...document.querySelectorAll(".row-act")].map((e) => e.getBoundingClientRect()).find((r) => r.top > 0).top + 10 - ${y}); }, 0), { once: true }), true`);
      await press(x, y);
      await sleep(twice ? 200 : 500);
      if (twice) {
        assert.ok(await tab.ev(`!!document.elementFromPoint(${x}, ${y}).closest(".row-act")`), "a button lies there now");
        await press(x, y);
        await sleep(300);
        assert.deepEqual(await tab.ev(`[document.querySelectorAll("[data-state=armed]").length, __posts.length]`), [0, 0], "the second click presses nothing");
        assert.equal(await tab.ev("location.hash"), was);
      }
      assert.ok(await tab.ev(`${pill}.hidden && !!${row(n)}`), "it goes, though the mouse stays, and the row is in");
      if (!twice) { await sleep(13000); assert.ok(await tab.ev("document.querySelector('#live').hidden && !podioHand.waiting"), "and nothing waits for the mouse"); }
      await tab.ev("document.adoptedStyleSheets = [], true");
      await tab.away();
      await tab.ev("scrollTo(0, 500)");
      await sleep(1500);
    }
  },

  async "a second click where a notice was closed presses nothing"(site, tab) {
    const a = site.todo("First task"), b = site.todo("Second task");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await tab.until(`!${button(a, "done")}.disabled`);
    await sleep(900);
    await tab.click(button(a, "done"));
    const close = "document.querySelector('#notices button')", act = `${row(b)}.querySelector(".row-act")`;
    await tab.until(`!!${close} && !${row(a)}`, "the notice");
    await sleep(1500);
    const [x, y] = await tab.at(close), click = async () => { for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) await tab.send("Input.dispatchMouseEvent", { type, x, y, ...(type === "mouseMoved" ? {} : { button: "left", clickCount: 1 }) }); };
    await watchPlace(tab, act);
    await click();
    // On a full screen a notice lies over a button; here one is brought to where it was.
    await tab.ev(`(() => { const s = new CSSStyleSheet(), put = (x, y) => { s.replaceSync("#inbox .row-act { position: fixed !important; left: " + x + "px; top: " + y + "px }"); const r = ${act}.getBoundingClientRect(); return [${x} - r.left - r.width / 2, ${y} - r.top - r.height / 2]; }; document.adoptedStyleSheets = [s]; put(...put(0, 0)); return true; })()`);
    await sleep(200);
    assert.ok(await tab.ev(`document.elementFromPoint(${x}, ${y}).closest(".row-act") === ${act}`), "the button lies there");
    await click();
    await sleep(300);
    assert.deepEqual(await tab.ev(`[document.querySelectorAll("[data-state=armed]").length, __posts.length]`), [0, 0]);
  },

  async "after new rows are brought in, a press on another row counts only for what was seen there"(site, tab) {
    for (let i = 0; i < 24; i++) site.todo(`Task ${i}`);
    await signIn(site, tab);
    const wrong = [], pill = "document.querySelector('#new-rows')";
    for (const phone of [false, true]) for (const ms of [80, 200, 350, 500, 900]) {
      await tab.size(phone);
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      if (!phone) await tab.away();
      await tab.ev("scrollTo(0, 500)");
      await sleep(1000);
      await watchPlace(tab, pill);
      site.todo(`One more, ${phone} ${ms}`);
      await tab.until(`!${pill}.hidden`);
      await sleep(900);
      wrong.push(...missed(ms, await tab.ev(`(${twice})(() => ${pill}, ${ms}, ${phone}, false)`)).map((w) => `${phone ? "phone" : "desktop"}, ${w}`));
    }
    assert.deepEqual(wrong, []);
  },

  async "after a card is opened, a press elsewhere counts only for what was seen there"(site, tab) {
    for (let i = 0; i < 24; i++) site.todo(`Task ${i}`);
    await signIn(site, tab);
    const wrong = [];
    for (const phone of [false, true]) for (const by of ["its row", "a key"]) for (const ms of [80, 250, 500, 900]) {
      await tab.size(phone);
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      if (!phone) await tab.away();
      // One near the top is selected, so that neither the key nor the tap scrolls the list.
      await tab.ev("document.querySelector('#inbox').select([...document.querySelectorAll('.uk-session')].sort((a, b) => a.getBoundingClientRect().top - b.getBoundingClientRect().top)[1].dataset.id, false), scrollTo(0, 0), true");
      await sleep(1000);
      await watchPlace(tab, "document.querySelector('.uk-session__title')");
      const first = by === "its row" ? "[...document.querySelectorAll('.uk-session:not([aria-selected=true]) .uk-session__title')].at(2)" : '"ArrowDown"';
      const done = tab.ev(`(${twice})(() => ${first}, ${ms}, ${phone}, true)`);
      await sleep(200);
      site.todo(`Another, ${phone} ${by} ${ms}`);
      const r = await done;
      if (!r.error && !r.opened) wrong.push(`${phone ? "phone" : "desktop"}, by ${by}, ${ms} ms: no card was opened`);
      wrong.push(...missed(ms, r).map((w) => `${phone ? "phone" : "desktop"}, by ${by}, ${w}`));
    }
    assert.deepEqual(wrong, []);
  },

  async "a press after the page has scrolled or moved by itself counts only for what was seen there"(site, tab) {
    for (let i = 0; i < 22; i++) site.todo(`Task ${i}`);
    for (let i = 0; i < 3; i++) decision(site, `Decide ${i}`);
    await signIn(site, tab);
    const wrong = [], press = (sel) => `() => __press(document.querySelector(${JSON.stringify(sel)}))`, cleared = async (ms) => { await tab.ev("__pick(0), __key('e'), true"); await sleep(ms); };
    // What moves the page, what comes before it, and on which screens it can.
    const moves = [
      ["1 new, with the oldest first", async () => { await tab.ev("__sort('Oldest'), scrollTo(0, 300), true"); await sleep(900); site.todo("One more"); await tab.until("!document.querySelector('#new-rows').hidden", "1 new"); await sleep(900); }, press("#new-rows"), [80, 200, 350, 500, 900]],
      ["the open tab again, to the top", async () => { await tab.ev("(() => { const at = __list().map((r) => r.getBoundingClientRect().top); scrollTo(0, at[6] - at[1]); })(), true"); await sleep(900); }, press("a[data-view-link=needs]")],
      ["another tab", async () => { await tab.ev("scrollTo(0, 500), true"); await sleep(900); }, press("a[data-view-link=decisions]")],
      ["another order", async () => {}, "async () => __sort('Oldest')"],
      ["a row cut off at the lower edge", async () => { await tab.ev("(() => { const r = __list().find((r) => r.getBoundingClientRect().bottom > innerHeight - 40); scrollBy(0, r.getBoundingClientRect().top - innerHeight + 30); })(), true"); await sleep(900); }, "() => __press(__list().find((r) => { const b = r.getBoundingClientRect(); return b.top < innerHeight - 8 && b.bottom > innerHeight; }), 12)", undefined, [false]],
      ["a card picked in the palette", async () => {}, "async () => { document.querySelector('uk-command-palette').dispatchEvent(new CustomEvent('uk-command', { detail: { id: __list().at(-2).dataset.id }, bubbles: true })); }", undefined, [false]],
      ["a row cleared", async () => { await tab.ev("__pick(0), true"); await sleep(1200); }, "async () => __key('e')"],
      ["Undo", () => cleared(1500), press("uk-undo-bar button")],
      ["Show cleared", () => cleared(9000), press("#show-cleared"), undefined, [false]],
      ["Back from a card", async () => { await tab.click("[...document.querySelectorAll('.uk-session')][1].querySelector('.uk-session__title')"); await sleep(1200); }, press(".detail__back"), undefined, [true]],
    ];
    for (const [name, before, start, times = [80, 500, 900], screens = [false, true]] of moves) for (const phone of screens) for (const ms of times) {
      const what = `${name}, ${phone ? "phone" : "desktop"}, ${ms} ms`;
      await tab.size(phone);
      await tab.ev("sessionStorage.clear(), localStorage.clear()");
      await tab.go(site.origin + "/#needs");
      if (!phone) await tab.away();
      await sleep(900);
      await tab.ev(moveTools);
      await before();
      if (!phone) await tab.away();
      const r = await tab.ev(`__moved(${start}, ${ms})`);
      if (name.startsWith("the open tab")) assert.equal(await tab.ev("scrollY"), 0, `${what}: it goes to the top`);
      if (!r) wrong.push(`${what}: no button where another was`);
      else if (ms < 700) wrong.push(...refused(what, r));
      else if (r.sent !== 1) wrong.push(`${what}: it counts by then, and ${r.sent} were sent: ${r.says}`);
    }
    assert.deepEqual(wrong, []);
  },

  async "the page scrolls nothing outside the one place that records it"(site) {
    // What may: inside a change that is recorded already, or where no other card's button can come in.
    const may = [
      "redraw(); top.scrollIntoView({ block: \"start\" });", // the security settings
      "return box.focus();", "field(b).focus();", // the box of the card pressed on
      "if (id !== shownId) pane.scrollTop = 0;", // another card is shown in the detail
      "at.scrollIntoView({ block: \"start\" });", "} else if (!first) window.scrollTo(0, 0);", // `followHash`, recorded
      "if (pane > 0 && subjectOf(was) === subjectOf(shownId)) $(\"#detail\").scrollTop = pane;", // as the page loads
      "row.scrollIntoView({ block: \"nearest\" });", "if (!narrow.matches) row.focus();", // the palette, recorded
      "if (fresh) fresh.scrollIntoView({ block: \"center\" });", // "1 new", recorded
    ];
    const js = await (await fetch(site.origin + "/page.js")).text(), own = js.slice(js.indexOf("\n})();", js.indexOf("const podioHand")));
    const found = own.split("\n").filter((l) => /\.(scrollIntoView|scrollTo|scrollBy)\(|\.scrollTop = |\.focus\((?!\{ preventScroll: true \})/.test(l) && !l.includes("hand.moves(")).map((l) => l.trim()).filter((l) => !may.some((x) => l.includes(x)));
    assert.deepEqual(found, [], "send it through `hand.moves`, or name it here with the reason");
  },

  async "after two changes of which the second puts things back, a press counts for neither"(site, tab) {
    for (let i = 0; i < 14; i++) site.todo(`Task ${i}`);
    await signIn(site, tab);
    const wrong = [];
    for (const phone of [false, true]) for (const gap of [250, 400, 600]) for (const ms of [60, 900]) {
      await tab.size(phone);
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      if (!phone) await tab.away();
      await sleep(1000);
      await watchPlace(tab, "document.querySelector('.uk-session')");
      await tab.ev(rowTools);
      const what = `${phone ? "phone" : "desktop"}, ${gap} ms apart, ${ms} ms after`;
      const r = await tab.ev(`(async () => { const rows = document.querySelector(".uk-section__rows"), extra = rows.firstElementChild.cloneNode(true); extra.dataset.id = "todo:9999@x";
        __mine(); podioHand.after(() => rows.prepend(extra)); await __wait(${gap}); const between = __rows(); __mine(); podioHand.after(() => extra.remove()); await __wait(${ms});
        const spot = __swap(between, __rows()); return spot ? __twiceAt(spot, ${phone}) : null; })()`);
      if (!r) wrong.push(`${what}: no button where another was`);
      else if (ms < 700) wrong.push(...refused(what, r));
      else if (r.sent !== 1) wrong.push(`${what}: it counts by then, and ${r.sent} were sent: ${r.says}`);
    }
    assert.deepEqual(wrong, []);
  },

  async "after updates held back by a finger come in, a press on another row counts only for what was seen there"(site, tab) {
    for (let i = 0; i < 14; i++) site.todo(`Task ${i}`);
    await signIn(site, tab);
    await tab.size(true);
    const wrong = [];
    for (const back of [false, true]) for (const ms of [60, 300, 500]) {
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      await sleep(1000);
      await watchPlace(tab, "document.querySelector('.uk-session')");
      await tab.ev(rowTools);
      // A finger that rests on a row's title, and drags away from it at the end, so that it opens nothing.
      const [x, y] = await tab.at("[...document.querySelectorAll('.uk-session__title')].at(1)"), touch = (type, ...at) => tab.send("Input.dispatchTouchEvent", { type, touchPoints: at.map(([a, b]) => ({ x: a, y: b })) });
      await tab.ev("window.__old = __rows(), true");
      await touch("touchStart", [x, y]);
      const n = site.todo(`Held, ${back} ${ms}`);
      await sleep(1300);
      if (back) { site.todo(`Held as well, ${ms}`); await sleep(100); site.podio("todo", "done", String(n)); } else site.todo(`Held too, ${ms}`);
      await sleep(1300);
      assert.ok(await tab.ev("__changed(__old, 100).then((x) => !x)"), "nothing came in under the finger");
      const done = tab.ev(`(async () => { const now = await __changed(__old); if (!now) return null; await __wait(${ms}); const spot = __swap(__old, __rows()); return spot ? __twiceAt(spot, true) : null; })()`);
      await touch("touchMove", [x + 60, y]);
      await touch("touchEnd");
      const r = await done, what = `${back ? "one came and went" : "two came"}, ${ms} ms after`;
      wrong.push(...(r ? refused(what, r) : [`${what}: no button where another was`]));
    }
    assert.deepEqual(wrong, []);
  },

  async "a row finished here as another comes in: a press between the two or after them counts for neither"(site, tab) {
    for (let i = 0; i < 14; i++) site.todo(`Task ${i}`);
    await signIn(site, tab);
    const wrong = [], met = {};
    // After its action the card shown gives way to the next, and the page pauses. For another row it doesn't.
    for (const shown of [true, false]) for (const phone of [false, true]) for (const when of ["between", "after"]) for (let turn = 0, had = 0; turn < 6 && had < 2; turn++) {
      await tab.size(phone);
      await tab.ev("sessionStorage.clear()");
      await tab.go(site.origin + "/#needs");
      if (!phone) await tab.away();
      // The server draws at most once a second.
      await sleep(1300);
      await watchPlace(tab, "document.querySelector('.uk-session')");
      await tab.ev(rowTools);
      await tab.ev(`document.querySelector("#inbox").select(__rows()[${shown ? 0 : 3}].e.closest(".uk-session").dataset.id, false), scrollTo(0, 0), true`);
      await sleep(900);
      const done = tab.ev(`(async () => { const old = __rows(), top = old[0], x = top.r.left + top.r.width / 2, y = top.r.top + top.r.height / 2;
        await __tap(x, y, { touch: ${phone} }); await __wait(60); await __tap(x, y, { touch: ${phone} });
        ${phone ? "" : `document.documentElement.dispatchEvent(new PointerEvent("pointerleave"));`}
        const one = await __changed(old, 6000), at = performance.now(); if (!one) return { gap: null };
        if (${when === "between"}) { await __wait(40); const spot = __swap(old, __rows()); const r = spot && await __twiceAt(spot, ${phone}); return { gap: 0, r }; }
        const two = await __changed(one, 3000), gap = Math.round(performance.now() - at); if (!two || gap > 640) return { gap: null };
        await __wait(40); const spot = __swap(one, __rows(), old); return { gap, r: spot && await __twiceAt(spot, ${phone}) }; })()`);
      await sleep(100 + turn * 130);
      site.todo(`New, ${shown} ${phone} ${when} ${turn}`);
      const { gap, r } = await done;
      if (gap === null || !r) continue;
      had++;
      met[when] = (met[when] || 0) + 1;
      wrong.push(...refused(`${phone ? "phone" : "desktop"}, ${shown ? "the card shown" : "another row"}, ${when}${when === "after" ? `, the two ${gap} ms apart` : ""}`, r));
    }
    console.log(`     pressed ${met.between} times between the two changes and ${met.after} times after them`);
    assert.ok(met.between >= 4 && met.after >= 4, "both were met");
    assert.deepEqual(wrong, []);
  },

  async "after a notice's close button, a press on another row counts only for what was seen there"(site, tab) { await afterNotice(site, tab, false); },

  async "after a notice's link, a press on another row counts only for what was seen there"(site, tab) { await afterNotice(site, tab, true); },

  async "a control under a mouse at rest doesn't drift, however many updates come"(site, tab) {
    const ids = [];
    for (let i = 0; i < 30; i++) { ids.push(site.todo(`Task ${i}`)); if (i === 0) await sleep(1100); }
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    // A line that isn't a whole number of pixels, and a scroll that drops the part, as Safari's does.
    await tab.ev(`(() => { const s = new CSSStyleSheet(); s.replaceSync(".uk-session__title { line-height: 22.6px !important; }"); document.adoptedStyleSheets = [s]; const real = window.scrollBy; window.scrollBy = (x, y) => real.call(window, x, Math.trunc(y)); return true; })()`);
    await tab.away();
    await tab.ev("scrollTo(0, 1e6)");
    await sleep(1200);
    const act = `${row(ids[0])}.querySelector(".row-act")`, top = `${act}.getBoundingClientRect().top`;
    const [x, y] = await tab.at(act);
    await move(tab, x, y);
    await sleep(10500);
    const from = await tab.ev(top), seen = [];
    for (let i = 1; i <= 12; i++) {
      site.podio("todo", "set", String(ids[i + 5]), `Task ${i}, longer: a title that takes one more line of the list than it did, and with it moves whatever is below`);
      await tab.until(`${row(ids[i + 5])}.textContent.includes("longer")`, `update ${i}`, 12000);
      seen.push(Math.round(((await tab.ev(top)) - from) * 100) / 100);
    }
    console.log(`     off by ${seen.join(", ")} px`);
    assert.ok(seen.every((d) => Math.abs(d) <= 1), `it drifted: ${seen}`);
  },

  async "an update that comes in parts changes each card whole, and a press between two parts is on what it shows"(site, tab) {
    const b = site.todo("One of many"), copies = many(b, 100);
    // The newest is listed first, and of two made in one second the first: a second later is certain.
    await sleep(1100);
    const a = site.todo("The first one");
    await signIn(site, tab);
    let k = 0;
    site.rewrite = (h) => copies(h).replace(/(data-(?:id|for|card)="todo:\d+@[^"]*)"/g, `$1x${k}"`).replaceAll("One of many", k % 2 ? `One of many, ${k}, with so much more to say that its title takes another line of the list and of the card` : `One of many, ${k}`);
    site.answer = (q) => (q.method === "POST" && q.url === "/todo" ? { status: 500, body: { error: "kept by the test" } } : null);
    for (const phone of [false, true]) {
      await tab.size(phone);
      await tab.go(site.origin + "/#needs");
      await tab.until(`document.querySelectorAll(".uk-session").length > 100 && !${button(a, "done")}.disabled`);
      await tab.ev(`(() => {
        window.__torn = []; window.__parts = new Set(); window.__pressed = [];
        const said = (e) => (e.textContent.match(/One of many, (\\d+)/) || [])[1];
        const look = () => {
          const items = new Map([...document.querySelectorAll(".detail-item")].map((e) => [e.dataset.for, e])), listed = new Map([...document.querySelectorAll(".uk-palette__item")].map((e) => [e.dataset.id, e]));
          let fresh = 0;
          for (const row of document.querySelectorAll(".uk-session")) {
            const id = row.dataset.id, item = items.get(id), entry = listed.get(id), want = said(row);
            if (want === undefined) continue;
            if (!item || !entry || said(item) !== want || said(entry) !== want || !id.endsWith("x" + want) || [...item.querySelectorAll("[data-card]")].some((x) => x.dataset.card !== id)) __torn.push(id + " says " + want);
            if (id.endsWith(window.__k)) fresh++;
          }
          __parts.add(fresh);
        };
        new MessageChannel(); setInterval(look, 0); look();
        const real = window.fetch;
        window.fetch = (u, o) => { if (o && o.method === "POST") __pressed.at(-1).sent = JSON.parse(o.body).card; return real(u, o); };
        window.__press = async (e) => { const r = e.getBoundingClientRect(), x = r.left + r.width / 2, y = r.top + r.height / 2, on = document.elementFromPoint(x, y)?.closest("button.act, .row-act"); if (!on) return; const home = on.closest(".detail-item, .uk-session"); __pressed.push({ shown: home.dataset.for || home.dataset.id }); await __tap(x, y, { touch: ${phone} }); };
      })()`);
      const [x, y] = await tab.at(row(a) + ".querySelector('.row-act')");
      for (let turn = 0; turn < 6; turn++) {
        k++;
        await tab.ev(`window.__k = "x${k}"; window.__since = 0; window.__over = false; __parts.clear(); __pressed.length = 0; document.querySelectorAll("#notices button").forEach((e) => e.click()); true`);
        if (!phone && turn >= 3) {
          await watchPlace(tab, `document.elementFromPoint(${x}, ${y}).closest(".row-act")`);
          await move(tab, x, y);
        }
        await tab.send("Emulation.setCPUThrottlingRate", { rate: 4 });
        // A press in each of the first parts, on a card's Done and on a row's. It arms the row's, which
        // changes its size, so a turn that watches a button's place has none.
        if (phone || turn < 3) await tab.ev(`(() => { const parts = new Set(); let n = 0; const see = () => { const now = document.querySelectorAll('.uk-session[data-id$="x${k}"]').length; if (now && !parts.has(now) && n < 4 && !__over) { parts.add(now); n++; __press(n % 2 ? document.querySelector(".detail-item:not([hidden]) button.act[data-action=done]") || document.querySelector(".row-act") : [...document.querySelectorAll(".row-act")].find((e) => { const r = e.getBoundingClientRect(); return r.top > 150 && r.bottom < innerHeight - 100; })); } if (n < 4 && !__over) setTimeout(see, 0); }; see(); })()`);
        site.podio("note", `turn ${phone} ${turn}`);
        site.podio("todo", "set", String(a), `The first one, turn ${k}`);
        if (!phone && turn >= 3) {
          await sleep(4000);
          await keptPlace(tab, "through every part");
        } else await tab.until("__pressed.length >= 4 || Date.now() - (window.__since ||= Date.now()) > 6000", "the presses");
        // The mouse that pressed is still there, and the page would wait ten seconds for it. No press
        // comes after it has left, which would put it back.
        await tab.ev("__over = true");
        await tab.away();
        await tab.until(`document.querySelectorAll('.uk-session[data-id$="x${k}"]').length > 100`, "every part", 30000);
        await tab.send("Emulation.setCPUThrottlingRate", { rate: 1 });
        const { torn, parts, pressed } = await tab.ev("({ torn: __torn.slice(0, 5), parts: [...__parts], pressed: __pressed })");
        assert.deepEqual(torn, [], "a card half changed");
        assert.ok(parts.length > 3, `it came in parts: ${parts}`);
        for (const p of pressed) assert.ok(!p.sent || p.sent === p.shown, `sent ${p.sent} for ${p.shown}`);
        await sleep(900);
      }
    }
  },

  async "a second finger can't hold a button unrecorded"(site, tab) {
    site.pr(HEAD, "APPROVED");
    const m = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`), merge = button(m, "merge");
    await signIn(site, tab);
    await tab.size(true);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(m) + ".querySelector('.uk-session__title')");
    await tab.until(`!!${merge} && !${merge}.disabled`);
    await sleep(1000);
    await tab.ev(`window.__held = 0; document.addEventListener("uk-hold", () => { __held++; }, true); window.__sent = 0; { const real = window.fetch; window.fetch = (u, o) => { if (String(u).endsWith("/merge")) __sent++; return real(u, o); }; } true`);
    await tab.click(merge);
    await tab.until(`${merge}.dataset.state === "armed"`);
    const [x, y] = await tab.at(merge), rest = { x: 60, y: 200, id: 1 };
    await tab.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [rest] });
    await tab.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [rest, { x, y, id: 2 }] });
    await sleep(1000);
    await tab.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await sleep(300);
    assert.equal(await tab.ev("__held + __sent"), 0);
  },

  async "a card that grows under a resting pointer isn't left cut once it has gone"(site, tab) {
    const id = site.todo("The first one"), done = button(id, "done");
    await signIn(site, tab);
    await showItem(site, tab, id);
    const [x, y] = await tab.at(done);
    await move(tab, x, y);
    await noteFromElsewhere(tab, id, "a long note ".repeat(40));
    await tab.until(noted(id), "the note, though the pointer stays", 20000);
    await sleep(300);
    await tab.away();
    await tab.until("!document.querySelector('#detail').style.height", "the detail to have its own height again", 5000);
    const cut = await tab.ev(`(() => { ${done}.scrollIntoView({ block: "nearest" }); const p = document.querySelector("#detail"), b = ${done}.getBoundingClientRect(), r = p.getBoundingClientRect(); return b.bottom > r.bottom || b.top < r.top; })()`);
    assert.ok(!cut, "Done shows whole");
  },

  async "a press refused on a page too old for its server says to reload"(site, tab) {
    const id = site.todo("The first one");
    await signIn(site, tab);
    await showItem(site, tab, id);
    site.rewrite = (h) => h.replace(/data-page="\d+"/, 'data-page="0"');
    site.podio("todo", "set", String(id), "Another thing");
    await tab.until("!document.querySelector('#stale').hidden", "the page to say it is old");
    await sleep(900);
    await tab.click(button(id, "done"));
    await tab.until("/nothing was sent/.test(document.querySelector('#notices').textContent)", "the refusal");
    assert.ok(await tab.ev("/Reload the page/.test(document.querySelector('#notices').textContent)"), await tab.ev("document.querySelector('#notices').textContent"));
    assert.equal(site.podio("todo", "list").length, 1);
  },

  async "the detail follows a row the kit selects by itself, with a hand there or not"(site, tab) {
    const [a, b, c] = ["The first one", "The second one", "The third one"].map((t) => site.todo(t));
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    const shows = (id) => tab.ev(`(() => { const on = [...document.querySelectorAll(".detail-item:not([hidden])")].map((e) => e.dataset.for.split("@")[0]); return JSON.stringify(on); })()`).then((x) => assert.equal(x, `["todo:${id}"]`));
    const kit = (id) => tab.ev(`document.querySelector("#inbox").select(${row(id)}.dataset.id, false), true`);
    await tab.click(row(a) + ".querySelector('.uk-session__title')");
    await tab.away();
    await sleep(1500);
    await shows(a);
    await kit(b);
    await sleep(700);
    await shows(b);
    // With the pointer on a button of the card shown, that card stays until the pointer has gone.
    const [x, y] = await tab.at(button(b, "done"));
    await move(tab, x, y);
    await sleep(1500);
    site.podio("todo", "set", String(c), "The third one", "--why", "A reason that takes some lines. ".repeat(20));
    await sleep(1500);
    await kit(c);
    await sleep(1500);
    const at = JSON.parse(await tab.ev(`JSON.stringify([...document.querySelectorAll(".detail-item:not([hidden])")].map((e) => e.dataset.for.split("@")[0]))`));
    assert.ok(at.length === 1 && [`todo:${b}`, `todo:${c}`].includes(at[0]), `one card is shown: ${at}`);
    await tab.away();
    await sleep(1200);
    await shows(c);
    assert.ok(await tab.ev("document.querySelector('.detail__pos').textContent.startsWith('3 of 3') || document.querySelector('.detail__pos').textContent.includes(' of 3')"));
  },

  async "a change that is taken back leaves every style as it was"(site, tab) {
    const t = site.todo("The first one");
    await signIn(site, tab);
    await showItem(site, tab, t);
    const [x, y] = await tab.at(button(t, "done"));
    await tab.ev(`__mine(); document.querySelector("main").style.paddingBottom = "77px"; document.querySelector("#detail").style.minHeight = "301px"; true`);
    await move(tab, x, y);
    await sleep(300);
    assert.equal(await tab.ev(`podioHand.write("a test", () => { document.querySelector("main").style.paddingBottom = "0px"; document.querySelector("#detail").style.minHeight = ""; ${item(t)}.style.marginTop = "90px"; })`), false, "it would move Done");
    assert.deepEqual(await tab.ev(`[getComputedStyle(document.querySelector("main")).paddingBottom, getComputedStyle(document.querySelector("#detail")).minHeight, getComputedStyle(${item(t)}).marginTop]`), ["77px", "301px", "0px"]);
  },

  async "updates that wait for a hand say so, quietly"(site, tab) {
    const t = site.todo("The first one"), d = decision(site, "Ship it?");
    await signIn(site, tab);
    const live = "document.querySelector('#live')", said = `!${live}.hidden && ${live}.textContent === "Updates paused"`;
    // A pointer that rests for minutes on a button the update would move sideways.
    const no = `[...${item(d)}.querySelectorAll('button.act[data-reply]')].find((x) => x.dataset.reply === "no")`;
    await tab.go(site.origin + "/#needs");
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await tab.away();
    await sleep(1000);
    const [x, y] = await tab.at(no);
    await watchPlace(tab, no);
    await move(tab, x, y);
    site.podio("decision", "set", String(d), "--reply", "yes, as soon as it is green", "--reply", "no");
    await sleep(8000);
    assert.ok(await tab.ev(`${live}.hidden`), "not for a hand that has only just come to rest");
    await tab.until(said, "the note", 12000);
    await tab.shot("updates-paused-desktop");
    await keptPlace(tab, "with the note");
    assert.ok(await tab.ev(`document.elementFromPoint(${x}, ${y}).closest("button") === ${no}`));
    const over = `(() => { const a = ${live}.getBoundingClientRect(), b = ${no}.getBoundingClientRect(); return a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top; })()`;
    assert.ok(!(await tab.ev(over)), "it isn't over the button");
    await tab.away();
    await tab.until(`${live}.hidden && ${item(d)}.textContent.includes("as soon as it is green")`, "it goes when they go on", 4000);
    // Pressed where the note has its place, it goes elsewhere.
    await tab.ev(`(() => { __mine(); const b = document.createElement("button"); b.id = "under"; b.textContent = "Under it"; b.style.cssText = "position:fixed;top:62px;right:30px;width:110px;height:32px"; document.body.append(b); })()`);
    await sleep(900);
    await tab.down("document.querySelector('#under')");
    site.podio("todo", "set", String(t), "The first one, in between");
    await tab.until(said, "the note, for a mouse that stays down", 9000);
    assert.ok(!(await tab.ev(over.replace(no, "document.querySelector('#under')"))), "it isn't over the button pressed");
    await tab.up();
    await tab.ev("__mine(); document.querySelector('#under').remove()");
    await tab.away();
    await tab.until(`${live}.hidden`, "it goes with the press", 4000);
    // A hold to send is over long before.
    await tab.size(true);
    await tab.go(site.origin + "/#needs");
    await sleep(900);
    await tab.down(row(t) + ".querySelector('.uk-session__title')");
    site.podio("todo", "set", String(t), "The first one, reworded");
    await sleep(3000);
    assert.ok(await tab.ev(`${live}.hidden`), "not for a hold");
    await tab.until(said, "the note, for a finger that stays", 6000);
    await tab.shot("updates-paused-phone");
    await tab.up();
    await tab.until(`${live}.hidden && ${row(t)}.textContent.includes("reworded")`, "it goes with the finger", 6000);
  },

  async "a press whose end never comes doesn't stop the updates"(site, tab) {
    const t = site.todo("The first one");
    await signIn(site, tab);
    const goes = async (what, start, phone, ms = 17000, says = ms > 9000) => {
      await tab.size(phone);
      await tab.go(site.origin + "/#needs");
      await sleep(900);
      await start();
      const word = `Reworded, ${what}`;
      site.podio("todo", "set", String(t), word);
      if (says) await tab.until("!document.querySelector('#live').hidden && document.querySelector('#live').textContent === 'Updates paused'", `the page to say it waits: ${what}`, 9000);
      await tab.until(`${row(t)}.textContent.includes(${JSON.stringify(word)})`, `updates to go on: ${what}`, ms);
      await tab.until("document.querySelector('#live').hidden", "and to say it no more", 3000);
    };
    const title = row(t) + ".querySelector('.uk-session__title')";
    await goes("a touch without an end", () => tab.ev(`(() => { const e = ${title}, r = e.getBoundingClientRect(), t = new Touch({ identifier: 1, target: e, clientX: r.left + 5, clientY: r.top + 5 }); e.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerType: "touch", clientX: r.left + 5, clientY: r.top + 5 })); e.dispatchEvent(new TouchEvent("touchstart", { bubbles: true, touches: [t], changedTouches: [t] })); })()`), true);
    const press = (type, more = "") => `(() => { const e = ${title}, r = e.getBoundingClientRect(); e.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerType: "${type}", clientX: r.left + 5, clientY: r.top + 5, buttons: 1 })); ${more} return true; })()`;
    for (const [what, more] of [["a capture lost", `e.dispatchEvent(new PointerEvent("lostpointercapture", { bubbles: true, isPrimary: true, pointerType: "touch", buttons: 0 }));`], ["a press cancelled", `e.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, isPrimary: true, pointerType: "touch" }));`], ["the page left", `window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }));`]]) {
      await goes(what, async () => { await tab.ev(press("touch", more)); assert.equal(await tab.ev("podioHand.down"), false, what); }, true, 5000);
    }
    await goes("the page put away mid-touch", () => tab.ev(`(() => { const e = ${title}, r = e.getBoundingClientRect(), t = new Touch({ identifier: 1, target: e, clientX: r.left + 5, clientY: r.top + 5 }); e.dispatchEvent(new TouchEvent("touchstart", { bubbles: true, touches: [t], changedTouches: [t] })); Object.defineProperty(document, "hidden", { value: true, configurable: true }); document.dispatchEvent(new Event("visibilitychange")); delete document.hidden; })()`), true, 5000);
    await goes("a mouse let go outside", async () => { await tab.ev(`${title}.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerType: "mouse", clientX: 100, clientY: 300 }))`); await tab.away(); }, false, 5000);
    await goes("a key let go as another", async () => { await tab.ev(`${button(t, "done")}.focus()`); await tab.ev(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "1", code: "Digit1", bubbles: true, cancelable: true })), document.activeElement.dispatchEvent(new KeyboardEvent("keyup", { key: "!", code: "Digit1", bubbles: true })), document.activeElement.blur(), true`); }, false, 5000);
    await goes("a dialog that swallows the key's end", async () => { await tab.ev(`(() => { const b = document.createElement("button"); b.id = "asks"; b.onclick = () => confirm("Sure?"); __mine(); document.querySelector("#more, main").append(b); b.focus(); })()`); await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" }); await sleep(300); const down = await tab.ev("__mine(); document.querySelector('#asks').remove(); podioHand.down"); console.log(`     a dialog ${down ? "leaves the key down" : "takes the focus, which ends the press"} in this browser`); }, false, 17000, false);
  },

  async "a screen that turns or shrinks under a press sends nothing it didn't show"(site, tab) {
    site.pr(HEAD, "APPROVED");
    const t = site.todo("The first one"), m = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`);
    await signIn(site, tab);
    const wide = (w, h, mobile) => tab.send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile });
    const watch = `window.__sent = []; { const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && !String(u).includes("/auth")) __sent.push(JSON.parse(o.body)); return real(u, o); }; } true`;
    // A phone turned with a finger on Done, and turned back.
    for (const [from, to] of [[[390, 780], [780, 390]], [[780, 390], [390, 780]]]) {
      await tab.size(true);
      await wide(...from, true);
      await tab.go(site.origin + "/#needs");
      await tab.ev(watch);
      await tab.click(row(t) + ".querySelector('.uk-session__title')");
      await tab.until(`!${button(t, "done")}.disabled`);
      await sleep(900);
      const id = await tab.ev(`${item(t)}.dataset.for`);
      await tab.down(button(t, "skip"));
      await wide(...to, true);
      await sleep(700);
      await tab.up();
      await sleep(700);
      const sent = await tab.ev("__sent");
      assert.ok(await tab.ev("!podioHand.down && document.querySelector('#notices').textContent.includes('nothing was sent. Look again.')") || sent.length, "it says so, and that nothing newer waits");
      for (const x of sent) assert.ok(x.action === "skip" && x.card === id, "another action was sent");
    }
    // A window made narrow with the mouse down on Merge, which a phone holds.
    await tab.size(false);
    await tab.go(site.origin + "/#needs");
    await tab.ev(watch);
    await tab.click(row(m) + ".querySelector('.uk-session__title')");
    const merge = button(m, "merge");
    await tab.until(`!!${merge} && !${merge}.disabled`);
    await sleep(900);
    await tab.click(merge);
    await tab.until(`${merge}.dataset.state === "armed"`);
    await tab.down(merge);
    await wide(400, 860, false);
    await sleep(700);
    await tab.up();
    await sleep(900);
    assert.deepEqual(await tab.ev("__sent"), []);
  },

  async "a page the browser's Back brings back has what was typed, and is up to date"(site, tab) {
    const d = decision(site, "Which region do we delete?"), t = site.todo("Another one");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await tab.click(item(d) + ".querySelector('details.free summary')");
    const box = item(d) + ".querySelector('textarea[data-field=free]')", send = item(d) + ".querySelector('button.act[data-free]')";
    await tab.click(box);
    await tab.type("eu-west");
    await sleep(900);
    await tab.click(send);
    assert.equal(await tab.ev(`${send}.dataset.state`), "armed");
    const n = tab.loads;
    await tab.send("Page.navigate", { url: site.origin + "/whoami" });
    await tab.loaded(n);
    site.podio("decision", "set", String(d), "--title", "Which region is production?");
    await sleep(1500);
    await tab.ev("history.back()").catch(() => {});
    await tab.until(`location.pathname === "/" && document.readyState === "complete" && !!document.querySelector(".uk-session")`, "the page again");
    await tab.until(`${item(d)}.textContent.includes("is production?")`, "the newest version", 8000);
    await sleep(1000);
    assert.equal(await tab.ev(`${box}.value`), "eu-west");
    assert.equal(await tab.ev("document.querySelectorAll('[data-state=armed]').length"), 0);
    await tab.until(`!${send}.disabled`);
    await tab.click(send);
    await sleep(400);
    await tab.click(send);
    await sleep(700);
    assert.equal(site.podio("decision", "list").length, 1, "asked first");
    site.podio("todo", "set", String(t), "Another one, reworded");
    await tab.until(`${row(t)}.textContent.includes("reworded")`, "updates to go on");
  },

  async "Clear and Undo hold while updates arrive"(site, tab) {
    const [a, b, c] = ["First task", "Second task", "Third task"].map((x) => site.todo(x));
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    const key = async (k, code, n) => { for (const type of ["keyDown", "keyUp"]) await tab.send("Input.dispatchKeyEvent", { type, key: k, code, windowsVirtualKeyCode: n }); };
    const state = () => tab.ev(`JSON.stringify({ rows: [...document.querySelectorAll(".uk-session:not([hidden])")].map((r) => r.dataset.id.split("@")[0]).sort(), shown: [...document.querySelectorAll(".detail-item:not([hidden])")].map((r) => r.dataset.for.split("@")[0]), selected: document.querySelector("#inbox").selected?.split("@")[0], title: document.title.match(/^\\(\\d+\\)/)?.[0], tab: document.querySelector("[data-view-count=needs]").textContent, cleared: document.querySelector("#show-cleared").hidden ? "" : document.querySelector("#show-cleared").textContent })`).then(JSON.parse);
    const clear = async (id) => { await tab.click(row(id) + ".querySelector('.uk-session__title')"); await tab.away(); await key("e", "KeyE", 69); };
    // Undone while its card changes and another comes in.
    await clear(a);
    await tab.until(`${row(a)}.hidden`);
    site.podio("todo", "set", String(a), "First task, reworded");
    const d = site.todo("Fourth task");
    await sleep(700);
    await key("Escape", "Escape", 27);
    await sleep(1000);
    await tab.ev("document.activeElement.blur()");
    await sleep(2500);
    let now = await state();
    assert.deepEqual(now.rows, [a, b, c, d].map((x) => `todo:${x}`).sort());
    assert.ok(await tab.ev(`${row(a)}.textContent.includes("reworded") && ${item(a)}.textContent.includes("reworded")`));
    assert.deepEqual([now.title, now.tab, now.cleared], ["(4)", "4", ""]);
    assert.equal(now.shown[0], now.selected);
    // Cleared for good, while its card changes: the changed one is a new one, and shows.
    await clear(b);
    site.podio("todo", "set", String(b), "Second task, reworded");
    await sleep(5000);
    now = await state();
    assert.ok(now.rows.includes(`todo:${b}`) && await tab.ev(`${row(b)}.textContent.includes("reworded")`));
    assert.deepEqual([now.title, now.tab, now.cleared], ["(4)", "4", ""]);
    // Cleared, and nothing else changes: it stays away, and the detail follows.
    await clear(c);
    await sleep(4000);
    site.podio("todo", "set", String(d), "Fourth task, reworded");
    await tab.until(`${row(d)}.textContent.includes("reworded")`);
    await sleep(500);
    now = await state();
    assert.ok(!now.rows.includes(`todo:${c}`));
    assert.deepEqual([now.title, now.tab, now.cleared], ["(3)", "3", "Show cleared (1)"]);
    assert.equal(now.shown[0], now.selected);
    // Two in a row, the second within the first one's undo.
    await clear(a);
    await sleep(300);
    await clear(d);
    await sleep(300);
    await key("Escape", "Escape", 27);
    await sleep(4000);
    now = await state();
    assert.deepEqual(now.rows, [b, d].map((x) => `todo:${x}`).sort(), "only the last is undone");
    assert.deepEqual([now.title, now.tab, now.cleared], ["(2)", "2", "Show cleared (2)"]);
  },

  async "two tabs of one browser: an answer in one is never given again in the other"(site, tab) {
    const d = decision(site, "Ship it?"), t = site.todo("Another one");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    const other = await tab.beside(site.origin + "/#needs");
    const reply = (x) => `[...${item(d)}.querySelectorAll('button.act[data-reply]')].find((b) => b.dataset.reply === "${x}")`;
    for (const x of [tab, other]) await x.until(`!!${reply("no")} && !${reply("no")}.disabled`);
    await sleep(900);
    await tab.send("Page.bringToFront");
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await sleep(900);
    await tab.click(reply("yes"));
    await other.ev(`${row(d)}.querySelector(".uk-session__title").click()`);
    await sleep(900);
    await other.ev(`${reply("no")}.click()`);
    assert.equal(await other.ev(`${reply("no")}.dataset.state`), "armed");
    await tab.click(reply("yes"));
    await tab.until(`${row(d)} === null || ${row(d)}.dataset.acted !== undefined`, "the answer");
    await other.ev(`${reply("no")}?.click()`);
    await sleep(2500);
    const answer = JSON.stringify(site.podio("decision", "list", "--all").find((q) => q.id === d).answer);
    assert.ok(answer.includes("yes") && !answer.includes('"no"'), answer);
    // What is cleared in one is cleared in the other by its next update.
    site.podio("todo", "set", String(t), "Another one, reworded");
    await other.until(`${row(t)}.textContent.includes("reworded")`, "updates in the other");
    await other.shut();
  },

  async "Approve all and Merge all send the list that was held or armed, or nothing"(site, tab) {
    site.pr(HEAD, "APPROVED");
    const [m, n] = [7, 8].map((k) => site.todo(`Merge o/r#${k}`, "--merge", `https://github.com/o/r/pull/${k}@${HEAD}`));
    await signIn(site, tab);
    let version = 1;
    // The bar is put in here: its cards need a gate, which this store has none of.
    site.rewrite = (h) => { const items = JSON.stringify([[m, HEAD, `one${version}`], [n, HEAD, `two${version}`]]).replaceAll('"', "&quot;");
      return h.replace(/(<div class="view" id="view-prs"[^>]*>)/, `$1<uk-batch-approval class="uk-batch approve-batch" pattern="p" fixed><p class="uk-batch__summary">Approve these <span data-count>2</span></p><ul class="uk-batch__items"><li class="uk-batch__item" data-id="${m}"><span>one ${version}</span></li><li class="uk-batch__item" data-id="${n}"><span>two ${version}</span></li></ul><div class="uk-batch__actions"><uk-hold-button duration="1500"><button type="button" class="uk-btn uk-btn--go act merge-btn" data-action="approve-batch" data-card="approve-batch@${version}" data-policy="p" data-items="${items}" data-arm="Tap again to approve these 2">Hold to approve all 2</button></uk-hold-button></div><p class="result" role="status"></p></uk-batch-approval>`); };
    site.answer = (q) => (q.method === "POST" && /\/(approve|merge)-batch$/.test(q.url) ? { status: 500, body: { error: "kept by the test" } } : null);
    const bar = "document.querySelector('.approve-batch button.act')", all = "document.querySelector('.batch:not(.approve-batch) button.act[data-action=merge-batch]')";
    const watch = `window.__sent = []; { const real = window.fetch; window.fetch = (u, o) => { if (/(approve|merge)-batch$/.test(String(u))) __sent.push([String(u), JSON.parse(o.body).card, o.body]); return real(u, o); }; } true`;
    const change = () => { version++; site.podio("todo", "set", String(m), `Merge o/r#7, take ${version}`); };
    for (const phone of [false, true]) {
      await tab.size(phone);
      await tab.go(site.origin + "/#prs");
      await tab.ev(watch);
      await tab.until(`!!${bar} && !${bar}.disabled && !!${all} && !${all}.disabled`, "both bars");
      await sleep(1000);
      // The list is approved whole, so no line of it can be taken out.
      await tab.click("document.querySelector('.approve-batch .uk-batch__item span')");
      assert.deepEqual(await tab.ev(`[!!document.querySelector(".approve-batch input"), document.querySelector(".approve-batch").hasAttribute("fixed"), document.querySelector(".approve-batch [data-count]").textContent]`), [false, true, "2"]);
      // Held with nothing changing.
      let card = await tab.ev(`${bar}.dataset.card`);
      await tab.down(bar);
      await sleep(1900);
      await tab.up();
      await sleep(600);
      assert.deepEqual((await tab.ev("__sent")).map((x) => x[1]), [card], "a hold sends its list");
      // Held while a card changes.
      await tab.ev("__sent.length = 0");
      await sleep(2500);
      card = await tab.ev(`${bar}.dataset.card`);
      await tab.down(bar);
      change();
      await sleep(1900);
      assert.equal(await tab.ev(`${bar}.dataset.card`), card, "the bar stays under the hold");
      await tab.up();
      await sleep(600);
      let sent = await tab.ev("__sent");
      for (const x of sent) assert.equal(x[1], card);
      // They asked for the newer list by pressing, so it comes in under a mouse that stays, too.
      await tab.until(`${bar}.dataset.card !== "${card}"`, "the new list", 4000);
      await tab.away();
      // Merge all, armed as a card changes: what is sent is what it showed when it was pressed.
      await tab.ev("__sent.length = 0");
      await sleep(1000);
      if (phone && await tab.ev(`!!${all}.closest("uk-hold-button")`)) continue;
      await tab.click(all);
      await tab.until(`${all}.dataset.state === "armed"`);
      const items = await tab.ev(`${all}.dataset.items`);
      change();
      await sleep(2500);
      await tab.click(all);
      await sleep(900);
      sent = await tab.ev("__sent");
      if (!sent.length) assert.ok(await tab.ev("document.querySelector('#notices').textContent.includes('nothing was sent')"));
      for (const x of sent) assert.equal(JSON.stringify(JSON.parse(x[2]).items), JSON.stringify(JSON.parse(items)));
    }
  },

  async "a button's words are always the server's own, however it stops being armed"(site, tab) {
    site.pr(HEAD, "APPROVED");
    const a = site.todo("First task"), d = decision(site, "Ship it?"), z = site.todo("Another task");
    const [m] = [7, 8].map((k) => site.todo(`Merge o/r#${k}`, "--merge", `https://github.com/o/r/pull/${k}@${HEAD}`));
    await signIn(site, tab);
    let take = 0;
    // Each take changes what every button says and does, and with it every card's id. An id ends in hex
    // digits, so its mark begins with a letter that is none.
    const served = (h) => (take ? h.replace(/(data-(?:id|for|card)="[^"]*@[^"]*)"/g, `$1x${take}"`)
      .replace(/(<button[^>]*class="[^"]*\b(?:act|row-act)\b[^"]*"[^>]*>(?:<span class="[^"]*__label">)?)([^<]+)/g, `$1Take ${take}: $2`)
      .replace(/data-(confirm|arm)="/g, `data-$1="Take ${take}: `) : h);
    // While `late`, the page is given its old version again and again, as from a server that lags.
    let late = false;
    site.rewrite = (h) => (late ? served(h).replace(/data-version="[^"]*"/, `data-version="late${Date.now()}"`) : served(h));
    site.answer = (q) => (q.method === "POST" && !q.url.startsWith("/auth") ? { status: 409, body: { error: "the card changed; reload and look again", github_asked: false } } : null);
    const kinds = [
      ["a reply", d, `${item(d)}.querySelector('button.act[data-reply=yes]')`, `${item(d)}.querySelector('button.act[data-reply=no]')`],
      ["Merge", m, button(m, "merge"), button(m, "done")],
      ["a row's Done", a, `${row(a)}.querySelector('.row-act')`, button(a, "done")],
      ["a row's Merge", m, `${row(m)}.querySelector('.row-act')`, button(m, "done")],
      ["a row's answer", d, `${row(d)}.querySelector('.row-act')`, `${item(d)}.querySelector('button.act[data-reply=no]')`],
      ["Merge all", null, "document.querySelector('.batch button.act')", null],
    ];
    // What each button says against the server's page, on the screen and to a screen reader.
    const right = async (what, sel) => {
      const wrong = await tab.ev(`(async () => { const d = new DOMParser().parseFromString(await (await fetch("/")).text(), "text/html"), all = (r) => [...r.querySelectorAll("button.act, .row-act")], own = (b) => b.innerText.trim() || (b.querySelector(".uk-btn__label, .uk-option__label") || b).textContent.trim();
        const of = (b) => (b.closest(".detail-item, .uk-session, .batch")?.className.split(" ")[0] || "") + (b.closest(".detail-item")?.dataset.for || b.closest(".uk-session")?.dataset.id || "") + [b.dataset.action || b.dataset.pick, b.dataset.reply, b.dataset.free, b.dataset.override].join();
        const says = new Map(all(d).map((b) => [of(b), (b.querySelector(".uk-btn__label, .uk-option__label") || b).textContent.trim()]));
        return all(document).filter((b) => says.get(of(b)) !== own(b).replace(/^Ctrl\\+\\d+/, "")).map((b) => of(b) + ": says " + own(b) + ", not " + says.get(of(b))); })()`);
      assert.deepEqual(wrong, [], what);
      assert.equal(await tab.ev("document.querySelectorAll('[data-state=armed], .said, [data-said]').length"), 0, `${what}: nothing is left armed`);
      const { result } = await tab.send("Runtime.evaluate", { expression: sel }), { nodes } = await tab.send("Accessibility.queryAXTree", { objectId: result.objectId, role: "button" });
      const name = nodes[0]?.name?.value ?? "", want = await tab.ev(`(${sel}.querySelector(".uk-btn__label") || ${sel}).textContent.trim()`);
      if (nodes.length) assert.equal(name, want, `${what}: to a screen reader`);
    };
    for (const phone of [false, true]) {
      await tab.size(phone);
      for (const [name, id, target, other] of kinds) for (const way of ["the update", "its timer", "another button", "a lost press"]) {
        if (!other && (way === "the update" || (phone && way === "its timer"))) continue;
        const what = `${name}, ${way}, ${phone ? "phone" : "desktop"}`;
        take = 0;
        await tab.ev("sessionStorage.clear()");
        await tab.go(site.origin + (id === m || !id ? "/#prs" : "/#needs"));
        if (id) { await tab.click(row(id) + ".querySelector('.uk-session__title')"); if (phone && /row/.test(name)) { await tab.click("document.querySelector('.detail__back')"); await sleep(300); } }
        if (!phone) await tab.away();
        await tab.until(`!!${target} && !${target}.disabled`, what);
        await sleep(900);
        if (way === "the update") {
          if (phone && /row/.test(name)) continue;
          // A press the server refuses has the next version brought in whatever is armed by then.
          late = true;
          await tab.click(other);
          if (await tab.ev(`${other}.dataset.state === "armed"`)) { await sleep(150); await tab.click(other); }
          // The page looks for the next version for 2.5 seconds, and in that time the buttons work.
          for (let i = 0; i < 40 && !(await tab.ev(`${target}.dataset.state === "armed"`)); i++) {
            if (await tab.ev(`!${target}.disabled && !document.querySelector("[data-busy]")`)) await tab.click(target);
            else await sleep(30);
          }
        } else await tab.click(target);
        // On a phone a row's risky button opens its card instead.
        if (phone && !(await tab.ev(`${target}.dataset.state === "armed"`)) && /row/.test(name)) continue;
        await tab.until(`${target}.dataset.state === "armed"`, what + ": armed", 3000);
        assert.ok(await tab.ev(`/^(Tap again|Hold to send)/.test(${target}.innerText.trim())`), `${what}: it asks: ${await tab.ev(`${target}.innerText`)}`);
        take = 1;
        late = false;
        site.podio("todo", "set", String(z), `Another task, ${what}`);
        if (way === "another button") {
          await sleep(900);
          await tab.ev(`${button(z, "done")} && ${row(z)}.querySelector(".row-act").click(), true`);
        } else if (way === "a lost press") {
          await sleep(900);
          await tab.down(target);
          await tab.ev("window.dispatchEvent(new Event('blur')), true");
          await tab.up();
        }
        if (!phone) await tab.away();
        await tab.until(`!${target} || ${target}.dataset.state !== "armed"`, what + ": it isn't armed any more", name === "Merge all" ? 70000 : 9000);
        if (way === "another button") await tab.ev("document.querySelectorAll('[data-state=armed]').forEach((b) => b.blur()), document.activeElement?.blur(), true");
        await tab.until(`document.querySelectorAll('.uk-session[data-id$="x1"]').length >= 5 && !document.querySelector("[data-state=armed]") && !document.querySelector(".batch button.act")?.dataset.arm.startsWith("Tap")`, what + ": the next version", 12000);
        await right(what, target);
      }
    }
  },

  async "a button that says Copied for a moment has the server's newest words after it"(site, tab) {
    const t = site.todo("The first one");
    await signIn(site, tab);
    let words = "Copy";
    site.rewrite = (h) => h.replace(/(class="detail-item"[^>]*>(?:(?!class="detail-item")[^])*?<div class="[^"]*meta[^"]*">)/g, `$1<button type="button" class="uk-btn uk-btn--sm" data-copy="x">${words}</button>`);
    await tab.go(site.origin + "/#needs");
    const copy = `${item(t)}.querySelector("[data-copy]")`;
    assert.equal(await tab.ev(`${copy}.innerText`), "Copy");
    await sleep(900);
    await tab.click(copy);
    await tab.away();
    await tab.until(`/^Cop(ied|y failed)$/.test(${copy}.innerText)`, "it to say so");
    words = "Copy the command";
    site.podio("todo", "set", String(t), "The first one, reworded");
    await tab.until(`${copy}.innerText === "Copy the command"`, "the newest words", 8000);
    await sleep(3500);
    assert.equal(await tab.ev(`${copy}.innerText`), "Copy the command", "and they stay");
  },

  async "a left press made with the right button down is a press like any other"(site, tab) {
    const id = site.todo("Send the reminder");
    await signIn(site, tab);
    await showItem(site, tab, id);
    const done = button(id, "done"), [x, y] = await tab.at(done);
    await tab.ev(`window.__sent = []; { const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && String(u).endsWith("/todo")) __sent.push(JSON.parse(o.body).card); return real(u, o); }; } true`);
    const mouse = (type, button, buttons) => tab.send("Input.dispatchMouseEvent", { type, x, y, button, buttons, clickCount: type === "mouseMoved" ? 0 : 1 });
    const card = await tab.ev(`${item(id)}.dataset.for`);
    await mouse("mouseMoved", "none", 0);
    await mouse("mousePressed", "right", 2);
    await mouse("mousePressed", "left", 3);
    site.podio("todo", "set", String(id), "Delete the account");
    await sleep(3000);
    await mouse("mouseReleased", "left", 2);
    await sleep(500);
    await mouse("mouseReleased", "right", 0);
    await sleep(700);
    for (const sent of await tab.ev("__sent")) assert.equal(sent, card, "sent for the card as it was pressed");
    assert.equal(site.podio("todo", "list").length, 1, "the changed task isn't done");
    // With nothing changing it does what it says, and the page goes on.
    await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
    await tab.away();
    await tab.until(`${item(id)}.textContent.includes("Delete the account")`, "updates to go on", 5000);
    await sleep(900);
    await mouse("mouseMoved", "none", 0);
    const [nx, ny] = await tab.at(done);
    assert.ok(Math.abs(nx - x) < 20 && Math.abs(ny - y) < 10);
    await mouse("mousePressed", "right", 2);
    await mouse("mousePressed", "left", 3);
    await mouse("mouseReleased", "left", 2);
    await mouse("mouseReleased", "right", 0);
    await tab.until(`!${row(id)} || ${row(id)}.dataset.acted !== undefined`, "Done", 5000);
  },

  async "a key held down never sends what it armed, whatever key is held beside it"(site, tab) {
    site.pr(HEAD, "APPROVED");
    const m = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`), d = decision(site, "Ship it?");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.ev(`window.__sent = []; { const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && !String(u).includes("/auth/")) __sent.push(String(u)); return real(u, o); }; } true`);
    for (const [id, sel] of [[m, button(m, "merge")], [m, `${row(m)}.querySelector(".row-act")`], [d, `${item(d)}.querySelector('button.act[data-reply=yes]')`]]) {
      await tab.click(row(id) + ".querySelector('.uk-session__title')");
      await tab.away();
      await tab.until(`!!${sel} && !${sel}.disabled`);
      for (const [name, modifiers] of [["alone", 0], ["Super", 4], ["Ctrl", 2], ["Alt", 1], ["Shift", 8]]) for (const [key, code, vk, text] of [["Enter", "Enter", 13, "\r"], [" ", "Space", 32, " "]]) {
        await sleep(800);
        await tab.ev(`${sel}.focus()`);
        const send = (type, more = {}) => tab.send("Input.dispatchKeyEvent", { type, key, code, windowsVirtualKeyCode: vk, modifiers, ...(type === "keyDown" ? { text, unmodifiedText: text } : {}), ...more });
        await send("keyDown");
        for (let i = 0; i < 25; i++) { await send("keyDown", { autoRepeat: true }); await sleep(35); }
        await send("keyUp");
        await sleep(150);
        assert.deepEqual(await tab.ev("__sent"), [], `${name}, ${code}: one hold sent it`);
        await tab.ev("document.activeElement.blur()");
      }
    }
  },

  async "a button armed by keyboard goes back by itself, and on Escape"(site, tab) {
    site.pr(HEAD, "APPROVED");
    const m = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`), d = decision(site, "Ship it?");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    const key = async (k, vk, text) => { await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: k, code: k, windowsVirtualKeyCode: vk, ...(text ? { text } : {}) }); await tab.send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code: k, windowsVirtualKeyCode: vk }); };
    for (const [id, sel] of [[m, `${row(m)}.querySelector(".row-act")`], [m, button(m, "merge")], [d, `${item(d)}.querySelector('button.act[data-reply=yes]')`]]) {
      await tab.click(row(id) + ".querySelector('.uk-session__title')");
      await tab.away();
      await tab.until(`!!${sel} && !${sel}.disabled`);
      await sleep(900);
      for (const way of ["by itself", "on Escape"]) {
        // By the keyboard, so that the focus shows and counts as a hand.
        await key("Shift", 16);
        await tab.ev(`${sel}.focus({ focusVisible: true })`);
        const words = await tab.ev(`${sel}.innerText`);
        await key("Enter", 13, "\r");
        await tab.until(`${sel}.dataset.state === "armed"`, `${way}: armed`, 2000);
        if (way === "on Escape") await key("Escape", 27);
        await sleep(way === "on Escape" ? 300 : 4600);
        assert.deepEqual(await tab.ev(`[${sel}.dataset.state ?? null, ${sel}.innerText, document.activeElement === ${sel}, document.querySelector("#live").hidden]`), [null, words, true, true], way);
        await sleep(300);
      }
    }
  },

  async "an update waits at most ten seconds for a mouse that rests, however many more come"(site, tab) {
    const ids = [];
    for (let i = 0; i < 44; i++) { ids.push(site.todo(`Task ${i}`)); if (i === 0) await sleep(1100); }
    await signIn(site, tab);
    const last = ids[0], longer = " with a title that takes one more line of the list than it did, and one more of the card as well";
    const watch = () => tab.ev(`(() => { window.__sent = []; window.__came = {}; const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && String(u).endsWith("/todo")) __sent.push(JSON.parse(o.body)); return real(u, o); };
      const see = () => { for (const m of document.querySelector("#inbox").textContent.matchAll(/Mark (\\d+)\\./g)) __came[m[1]] ??= Date.now(); requestAnimationFrame(see); }; see(); window.__moves = 0; addEventListener("pointermove", (e) => { if (e.isTrusted) __moves++; }, true); return true; })()`);
    const tabLink = "document.querySelector('#views a[data-view-link=needs]')";
    // Where the mouse rests: on the tab bar, stuck to the top of a page scrolled down, on a row's button,
    // and on the button of the card shown.
    const spots = { "the stuck tab bar": tabLink, "a row's button": `${row(last)}.querySelector(".row-act")`, "the card's button": button(last, "done") };
    let n = 0, longest = 0;
    // Each update makes a card taller that no other has changed, so each would move the list down.
    const next = () => { n++; site.podio("todo", "set", String(ids[n]), `Mark ${n}.${longer}`); };
    for (const [where, sel] of Object.entries(spots)) {
      await tab.go(site.origin + "/#needs");
      await watch();
      await tab.click(row(last) + ".querySelector('.uk-session__title')");
      await tab.away();
      await tab.until(`!${button(last, "done")}.disabled`);
      await tab.ev("scrollTo(0, 1e6)");
      await sleep(1200);
      assert.ok(await tab.ev("scrollY > 300"), "scrolled down");
      const [x, y] = await tab.ev(`(() => { const r = ${sel}.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; })()`);
      await move(tab, x, y);
      await sleep(300);
      await tab.ev(`window.__moves = 0; window.__rest = ${sel}; window.__restAt = __rest.getBoundingClientRect().top; true`);
      // A new version of a card above, every five seconds for a minute.
      const rested = Date.now(), asked = {};
      for (let i = 0; i < 12; i++) {
        asked[n + 1] = Date.now();
        next();
        await sleep(Math.max(0, rested + (i + 1) * 5000 - Date.now()));
      }
      await sleep(8000);
      const shown = await tab.ev("[...document.querySelectorAll('.uk-session__title')].filter((e) => e.textContent.includes('Mark ')).length");
      const came = await tab.ev("__came"), waits = Object.entries(asked).map(([k, at]) => [Math.round((at - rested) / 1000), came[k] ? came[k] - at : null]);
      console.log(`     on ${where}: ${waits.map(([at, w]) => `${at} s: ${w === null ? "never" : (w / 1000).toFixed(1)}`).join(", ")} (${shown} in the list at the end, moves seen: ${await tab.ev("__moves")}, it moved ${await tab.ev("Math.round(__rest.getBoundingClientRect().top - __restAt)")} px)`);
      for (const [at, w] of waits) {
        assert.ok(w !== null, `${where}: the update made ${at} s after the mouse came to rest never came in`);
        assert.ok(w < 13000, `${where}: an update waited ${w} ms`);
        if (at >= 15) assert.ok(w < 4000, `${where}: with the mouse at rest for ${at} s, an update still waited ${w} ms`);
        longest = Math.max(longest, w);
      }
      assert.equal(await tab.ev("__moves"), 0, "the mouse didn't move");
      assert.ok(await tab.ev("Math.abs(__rest.getBoundingClientRect().top - __restAt) <= 1"), "and what it rests on stayed");
      await tab.away();
    }
    console.log(`     the longest wait: ${(longest / 1000).toFixed(1)} s`);
    // A press during the hold: once, for the card as it is shown.
    await tab.go(site.origin + "/#needs");
    await watch();
    await tab.click(row(last) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.until(`!${button(last, "done")}.disabled`);
    await tab.ev("scrollTo(0, 1e6)");
    await sleep(1200);
    const [tx, ty] = await tab.ev(`(() => { const r = ${tabLink}.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; })()`);
    await move(tab, tx, ty);
    next();
    await sleep(3000);
    assert.ok(!(await tab.ev(`__came[${n}]`)), "held");
    const card = await tab.ev(`${item(last)}.dataset.for`);
    await tab.click(button(last, "done"));
    await tab.until(`!${row(last)} || ${row(last)}.dataset.acted !== undefined`, "the press to count", 5000);
    await tab.away();
    await tab.until(`!!__came[${n}]`, "the update", 5000);
    await sleep(1500);
    assert.deepEqual(await tab.ev("__sent.map((x) => [x.action, x.card])"), [["done", card]], "sent once, for the card shown");
    assert.ok(!site.podio("todo", "list").some((t) => t.id === last), "and it is done");
    // A card whose own new version would push the button under the mouse sideways waits for the mouse,
    // and says so. The rest of the page doesn't wait with it.
    const d = decision(site, "Ship it?"), no = `[...${item(d)}.querySelectorAll('button.act[data-reply]')].find((x) => x.dataset.reply === "no")`;
    await tab.go(site.origin + "/#needs");
    await watch();
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await tab.away();
    await tab.until(`!${no}.disabled`);
    await sleep(1200);
    const [nx, ny] = await tab.at(no);
    await move(tab, nx, ny);
    site.podio("decision", "set", String(d), "--reply", "yes, as soon as it is green", "--reply", "no");
    await sleep(11000);
    const beside = [];
    for (let i = 0; i < 6; i++) { const at = Date.now(); next(); await sleep(5000); const came = await tab.ev(`__came[${n}] ?? null`); assert.ok(came, `another card, ${i * 5 + 11} s after the mouse came to rest`); beside.push(came - at); }
    assert.ok(Math.max(...beside) < 4000, `others waited ${beside}`);
    assert.ok(await tab.ev("document.querySelector('.detail__pos').textContent.includes('new version waiting') && !document.querySelector('#live').hidden"), "the card that waits says so");
    console.log(`     beside a card that waits for the mouse for ${Math.round((11000 + 30000) / 1000)} s, others took at most ${(Math.max(...beside) / 1000).toFixed(1)} s`);
    await tab.away();
    await tab.until(`${item(d)}.textContent.includes("as soon as it is green")`, "it comes once the mouse has gone", 4000);
  },

  async "a change that goes around the gate is noticed"(site, tab) {
    site.todo("First task");
    await tab.go(site.origin + "/#needs");
    await sleep(2000);
    assert.deepEqual(await tab.ev("__bypassed"), []);
    await tab.ev("setTimeout(() => { document.querySelector('.headline').textContent = 'Written by the way'; }, 0), true");
    await tab.until("__bypassed.length === 1", "the change that no gate knew of");
    await tab.ev("__bypassed.length = 0");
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
    assert.equal(await tab.ev(`${button(d, "answer")}.innerText`), "Tap again: yes");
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
    await sleep(900);
    await tab.down(button(d, "answer"));
    site.podio("decision", "set", String(d), "--what", "A third question.");
    site.podio("todo", "set", String(a), "First task, again");
    await sleep(2500);
    assert.ok(await tab.ev(`!${item(d)}.textContent.includes("A third question") && !${row(a)}.textContent.includes("again")`), "nothing comes in under a press");
    await tab.up();
    await tab.away();
    await tab.until(`${item(d)}.textContent.includes("A third question")`, "it changes once let go");
    await tab.until(`${row(a)}.textContent.includes("again")`);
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
    await tab.ev(`window.__b = ${button(m, "merge")}; window.__held = 0; window.__early = false; document.addEventListener("uk-hold", () => __held++, true); new MutationObserver(() => { if (!__held && ${row(a)}?.textContent.includes("reworded")) __early = true; }).observe(document.body, { subtree: true, childList: true, characterData: true })`);
    await tab.down("window.__b");
    await tab.until("__b.dataset.holding !== undefined");
    site.podio("todo", "set", String(a), "First task, reworded");
    await tab.until("__held === 1", "the hold goes through");
    // The prompt that opens then takes the end of the press for itself, so what matters is before it.
    assert.equal(await tab.ev("__early"), false, "nothing comes in under the finger");
    await tab.up();
    await tab.until(`${row(a)}.textContent.includes("reworded")`, "the other card, with the finger up");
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
    await tab.click(button(a, "done"));
    await tab.until(`${row(a)} && ${row(a)}.dataset.acted !== undefined`, "the row at once, before any page is read");
    site.gate = null;
    open();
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
    await sleep(900);
    // The server knows of the change and the page doesn't yet.
    let open;
    const reads = site.pages;
    site.gate = new Promise((ok) => { open = ok; });
    site.podio("todo", "set", String(a), "First task, reworded");
    while (site.pages === reads) await sleep(20);
    await tab.click(button(a, "done"));
    await tab.until(`${item(a)}.querySelector(".result").textContent.includes("nothing was sent. A newer version is waiting")`, "the refusal, true to what is on the screen");
    site.gate = null;
    open();
    await tab.until(`${item(a)}.textContent.includes("reworded")`, "the new version");
    const c = site.todo("Third task");
    await tab.until(`!!${row(c)}`, "a later update");
    assert.ok(await tab.ev("document.querySelector('#stale').hidden"));
    // Accepted, but the card never shows it: it is offered again, and nothing breaks.
    await sleep(900);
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
    await sleep(900);
    await tab.click(send);
    await tab.until(`${said} === "The question changed. Check your answer still fits, then send."`);
    assert.ok(await tab.ev(`${send}.dataset.state !== "armed"`), "nothing is armed either");
    assert.equal(open(), 1);
    await tab.shot("answer-to-another-version-desktop");
    // Changed again after they confirmed: asked again. Then a real reload, which restores the text.
    site.podio("decision", "set", String(d), "--title", "Which region is staging?");
    await tab.until(`${item(d)}.textContent.includes("Which region is staging?")`);
    await sleep(900);
    await tab.click(send);
    await tab.until(`${said}.startsWith("The question changed")`);
    site.podio("decision", "set", String(d), "--title", "Which region is idle?");
    await tab.go(site.origin + "/#needs");
    await tab.until(`${box}.value === "eu-west, all of it" && !${send}.disabled && ${item(d)}.textContent.includes("Which region is idle?")`, "the restored text, on the newest question");
    await sleep(900);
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
    await sleep(900);
    await tab.click(item(a) + ".querySelector('textarea[data-field=reason]')");
    await tab.type("did it");
    await tab.away();
    site.podio("todo", "set", String(a), "Another task entirely");
    await tab.until(`${item(a)}.textContent.includes("Another task entirely")`);
    await sleep(900);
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
    await sleep(900);
    await tab.click(item(a) + ".querySelector('details.free summary')");
    await tab.click(item(a) + ".querySelector('textarea[data-field=note]')");
    await tab.type("check X");
    await tab.away();
    await tab.mark();
    const tip = repo.change("We adopt Y instead.");
    await tab.until(`${item(a)}.dataset.for.endsWith(":${tip}")`, "the new tip");
    assert.ok(await tab.ev(`!${item(a)}.hidden && ${row(a)}.getAttribute("aria-selected") === "true" && ${row(a)}.dataset.id === ${item(a)}.dataset.for && document.activeElement.value === "check X"`));
    await tab.same(`todo:${a}`, `todo:${b}`);
    await sleep(900);
    const notes = () => JSON.stringify(site.podio("todo", "list").find((t) => t.id === a)).includes("check X");
    await tab.click(button(a, "note"));
    await tab.until(`${item(a)}.querySelector(".result").textContent.includes("Check what you wrote still fits")`);
    assert.ok(!notes());
    await tab.click(button(a, "note"));
    await tab.until(`${item(a)}.querySelector("textarea[data-field=note]").value === ""`, "the note goes through");
    assert.ok(notes());
    await tab.until(`!!${item(a)}.querySelector(".note")`, "the note on the card");
    await sleep(900);
    await tab.click(button(a, "done"));
    await tab.until(`!${row(a)}`, "Done takes the id with its tip");
  },

  async "an approval over changes requested names only the requests its button showed"(site, tab) {
    site.pr(HEAD, "CHANGES_REQUESTED", false, ["PRR_1"]);
    site.podio("config", "page.github_every=1s");
    const m = site.todo("Merge o/r#7", "--merge", `https://github.com/o/r/pull/7@${HEAD}`), b = button(m, "approve-merge");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    await tab.until(`!!${b} && !${b}.disabled && ${b}.dataset.overrideUnmet.includes("PRR_1")`, "the button that goes over the request", 40000);
    await tab.ev(`window.__sent = []; { const real = window.fetch; window.fetch = (u, o) => { if (u.endsWith("/approve-merge")) __sent.push(o.body); return real(u, o); }; }`);
    await holdPrompt(tab);
    await sleep(900);
    await tab.click(b);
    await tab.click(b);
    await tab.until("__gets === 1", "the prompt");
    site.pr(HEAD, "CHANGES_REQUESTED", false, ["PRR_2"]);
    await sleep(3000);
    assert.ok(await tab.ev(`${b}.dataset.overrideUnmet.includes("PRR_1")`), "the button stays while the prompt is open");
    await confirmPrompt(tab);
    await tab.until("document.querySelector('#notices').textContent.includes('Approve and merge failed')", "the refusal");
    const sent = await tab.ev("__sent");
    assert.ok(sent.length > 0 && sent.every((x) => x.includes("PRR_1") && !x.includes("PRR_2")), sent.join());
    await tab.away();
    await tab.until(`${b}?.dataset.overrideUnmet.includes("PRR_2")`, "the button for the newer request", 40000);
    await tab.shot("over-changes-requested-desktop");
    await tab.size(true);
    await tab.shot("over-changes-requested-phone");
    assert.ok(await tab.ev(`${b}.scrollWidth <= ${b}.clientWidth + 1 && ${b}.getBoundingClientRect().right <= innerWidth`), "its words are never cut");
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
    assert.ok(await tab.ev(`!!${all}`), "the button under the pointer stays while the pointer is on it");
    await tab.away();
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
    await sleep(900);
    reword(7, m, "Merge something else");
    await tab.click(b);
    await tab.click(b);
    await tab.away();
    await tab.until(`${result}.includes("not kept for merging: the card changed. Look again.")`, "the warning");
    await tab.until(`${item(m)}.textContent.includes("Merge something else")`, "the new version");
    await sleep(1500);
    assert.ok(await tab.ev(`!${item(m)}.hidden && ${row(m)}.dataset.acted === undefined && ${row(m)}.dataset.gone === undefined && !${b}.disabled`), "the card stays open, and the page on it");
    assert.ok(await tab.ev(`${result}.includes("Look again") && ${notice}.includes("not kept for merging") && !/reload|nothing was sent/i.test(${notice})`), await tab.ev(notice));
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
    await sleep(900);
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
    await sleep(900);
    site.slow = 1500;
    await tab.ev(`window.__posts = 0; const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && String(u).endsWith("/todo")) __posts++; return real(u, o); }; true`);
    const [x, y] = await tab.at(button(ids[2], "done"));
    await tab.ev(`[window.__x, window.__y] = [${x}, ${y}]; window.__replied = window.__left = 0; new MutationObserver(() => { const r = ${row(ids[2])}; if (!__replied && r && r.dataset.acted !== undefined) __replied = performance.now(); if (__replied && !__left && ${item(ids[2])}?.hidden !== false) { __left = performance.now(); setTimeout(() => __tap(__x, __y), 100); } }).observe(document.body, { subtree: true, childList: true, attributes: true })`);
    await tab.click(button(ids[2], "done"));
    // The same spot again and again, as someone does who thinks the first one was lost.
    for (const end = Date.now() + 4500; Date.now() < end; await sleep(180)) {
      for (const type of ["mousePressed", "mouseReleased"]) await tab.send("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
    }
    assert.equal(await tab.ev("__posts"), 1, "while they press on");
    assert.equal(await tab.ev("__left"), 0, "the settled card stays under a hand that goes on pressing");
    await tab.until("__left > 0", "the page moves on once they stop");
    // One more, a moment after another card has come up there, is made in the page.
    await sleep(1000);
    assert.ok(await tab.ev("document.querySelector('#notices').textContent.includes('changed just before you pressed it')"));
    assert.equal(await tab.ev("__posts"), 1);
    assert.equal(site.podio("todo", "list").length, 4);
  },

  async "a key let go on a button that changed under it does nothing but say so"(site, tab) {
    const a = site.todo("First task"), d = decision(site, "Ship it?");
    await signIn(site, tab);
    await tab.go(site.origin + "/#needs");
    const key = (type, k) => tab.send("Input.dispatchKeyEvent", { type, key: k, code: k === "1" ? "Digit1" : k === " " ? "Space" : k, windowsVirtualKeyCode: k === "1" ? 49 : k === " " ? 32 : 13, ...(type === "keyDown" ? { text: k === "Enter" ? "\r" : k } : {}) });
    const said = "document.querySelector('#notices').textContent.includes('nothing was sent. Look again.')";
    for (const k of ["Enter", " "]) {
      await tab.click(row(a) + ".querySelector('.uk-session__title')");
      await tab.away();
      await tab.until(`!${button(a, "done")}.disabled`);
      await sleep(1000);
      await tab.ev(`${button(a, "done")}.focus()`);
      await key("keyDown", k);
      site.podio("todo", "set", String(a), `First task, reworded for ${k === " " ? "Space" : k}`);
      await sleep(2000);
      assert.ok(!(await tab.ev(`${item(a)}.textContent.includes("reworded for ${k === " " ? "Space" : k}")`)), "nothing changes under the press");
      await key("keyUp", k);
      await tab.until(said, `the refusal: ${k}`);
      assert.ok(await tab.ev(`${item(a)}.textContent.includes("reworded for ${k === " " ? "Space" : k}")`), "look again, and there it is");
      assert.equal(site.podio("todo", "list").length, 1);
      await tab.ev("document.querySelector('#notices .uk-btn[aria-label=Dismiss]').click()");
      await tab.until(`!(${said})`);
    }
    await tab.click(row(d) + ".querySelector('.uk-session__title')");
    await tab.away();
    await sleep(1000);
    await key("keyDown", "1");
    site.podio("decision", "set", String(d), "--what", "It was reworded.");
    await sleep(2000);
    await key("keyUp", "1");
    await tab.until(said, "the refusal of a number key");
    assert.ok(await tab.ev(`!document.querySelector("[data-state=armed]") && ${item(d)}.textContent.includes("It was reworded")`), "nor does a number key arm");
    assert.equal(site.podio("decision", "list").length, 1);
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
      await sleep(900);
      // Aimed before the note comes, whose line moves the button down.
      const [x, y] = await tab.at(done);
      if (keyed) await tab.ev(`${done}.focus()`);
      await tab.ev(`window.__came = false; new MutationObserver((_, o) => { if (!${item(id)}?.querySelector(".note")) return; o.disconnect(); __came = true;
        if (${when === "as it shows"}) (${keyed} ? __pressKey("Enter") : __tap(${x}, ${y}));
      }).observe(${item(id)}, { subtree: true, childList: true }); true`);
      assert.equal(await note(id), 200);
      if (when !== "before it shows") await tab.until("__came", "the note");
      if (when === "a moment later") await sleep(700);
      if (when !== "as it shows") {
        if (!keyed) await tab.click(done);
        else for (const type of ["keyDown", "keyUp"]) await tab.send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, ...(type === "keyDown" ? { text: "\r" } : {}) });
      }
      const says = `/changed just before|nothing was sent/.test(document.querySelector("#notices").textContent)`;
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
    await sleep(900);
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
    await sleep(900);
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

export { Site, Tab, HEAD, ME, sleep, signIn, item, row, button };

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  let failed = 0;
  const chosen = Object.entries(CASES).filter(([name]) => !args.length || args.some((a) => name.includes(a)));
  if (!chosen.length) throw new Error("no such case");
  for (const [name, run] of chosen.filter((_, i) => i % PARTS === PART - 1)) {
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
      assert.deepEqual(await tab.ev("window.__bypassed || []"), [], "changes that went around the gate");
      assert.deepEqual(await tab.ev(`(${staleWords})()`).catch(() => []), [], "buttons with other words than the server gives them");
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
}
