#!/usr/bin/env node
// How much work the status page does with 270 cards: to load, at rest, for an update, for a press, while
// scrolling, and over 500 updates. The numbers depend on the machine, so compare two builds on one.
//
//   cargo build -p podio-cli && node scripts/page_speed.mjs [desktop|phone4|phone6 ...] [--only load,idle,update,press,scroll,memory]
//   PODIO_BIN=<another build> node scripts/page_speed.mjs ...
//   RENDERS=<file> keeps the renders, which take minutes to make, for the next run of the same markup.
import http from "node:http";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { HEAD, ME, Site, Tab, button, row, signIn, sleep } from "./page_browser_test.mjs";

const args = process.argv.slice(2), onlyAt = args.indexOf("--only");
const only = onlyAt >= 0 ? args.splice(onlyAt, 2)[1].split(",") : ["load", "idle", "update", "press", "scroll", "memory"];
const MODES = { desktop: { phone: false, slow: 1 }, phone4: { phone: true, slow: 4 }, phone6: { phone: true, slow: 6 } };
const modes = args.length ? args : Object.keys(MODES);
const IDLE_S = Number(process.env.IDLE_S || 30), UPDATES = Number(process.env.UPDATES || 500), REPS = Number(process.env.REPS || 3), CARDS = Number(process.env.CARDS || 270);
const median = (l) => [...l].sort((a, b) => a - b)[l.length >> 1];
const ms = (n) => Math.round(n);

/** What the page is served: renders taken from the server, one at a time, and a stream that names it. */
class Shelf {
  shots = {};
  streams = new Set();
  live = true;
  constructor(site) {
    this.site = site;
    const through = site.pass.bind(site);
    site.pass = (q, a) => {
      if (this.live) return through(q, a);
      const path = q.url.split("?")[0];
      if (q.method === "POST" && path === "/todo") { a.writeHead(500, { "content-type": "application/json" }); return a.end('{"error":"kept by the test"}'); }
      if (path === "/") { a.writeHead(200, this.headers); return a.end(this.shots[this.now].html); }
      if (path === "/events") {
        a.writeHead(200, { "content-type": "text/event-stream" });
        this.streams.add(a);
        a.on("close", () => this.streams.delete(a));
        return this.tell(a);
      }
      return through(q, a);
    };
  }
  tell(a) { a.write(`event: status\ndata: ${JSON.stringify({ version: this.shots[this.now].version })}\n\n`); }
  async take(name) {
    await this.site.built();
    const r = await fetch(`http://127.0.0.1:${this.site.inner}/`, { headers: { "tailscale-user-login": ME, host: `localhost:${this.site.port}` } });
    const html = await r.text();
    this.headers = Object.fromEntries([...r.headers].filter(([k]) => !["content-length", "transfer-encoding", "connection"].includes(k)));
    this.shots[name] = { html, version: html.match(/data-version="([^"]*)"/)[1] };
  }
  show(name) { this.now = name; for (const a of this.streams) this.tell(a); }
}

async function fill(site) {
  // Every second pull request still needs a review, so half the cards offer to approve.
  const gh = join(site.dir, "bin/gh");
  writeFileSync(join(site.dir, "gh/mergestate-odd.json"), readFileSync(join(site.dir, "gh/mergestate.json"), "utf8").replace("APPROVED", "REVIEW_REQUIRED"));
  writeFileSync(join(site.dir, "gh/pr-odd.json"), readFileSync(join(site.dir, "gh/pr.json"), "utf8").replace("APPROVED", "REVIEW_REQUIRED"));
  writeFileSync(gh, readFileSync(gh, "utf8").replace('case "$1 $2" in', 'case "$*" in */pull/*[13579]|*/pull/*[13579]" "*|*"n="*[13579]) odd=-odd ;; esac\ncase "$1 $2" in')
    .replace('cat "$d/mergestate.json"', 'cat "$d/mergestate$odd.json"').replace('cat "$d/pr.json"', 'cat "$d/pr$odd.json"'));
  const ids = [];
  for (let i = 0; i < CARDS; i++) {
    const kind = i % 15;
    if (kind < 3) ids.push(["decision", site.podio("decision", "add", "--title", `Which way for part ${i}?`, "--what", "It asks which way to go.", "--why", "Both work.", "--recommend", "yes", "--reply", "yes", "--reply", "no").id]);
    else if (kind < 6) ids.push(["todo", site.todo(`Merge o/r#${100 + i}`, "--merge", `https://github.com/o/r/pull/${100 + i}@${HEAD}`)]);
    else ids.push(["todo", site.todo(`Task ${i} to look at`, ...(kind === 6 ? Array.from({ length: 30 }, (_, k) => ["--step", `Step ${k} of a long card, with some words to it`]).flat() : []))]);
  }
  return ids;
}

/** Runs `what` and returns the main thread's tasks meanwhile, longest first, in milliseconds. */
async function tasks(tab, what) {
  const events = [];
  const take = (m) => { const d = JSON.parse(m.data); if (d.method === "Tracing.dataCollected") events.push(...d.params.value); if (d.method === "Tracing.tracingComplete") done(); };
  let done;
  const over = new Promise((ok) => { done = ok; });
  tab.ws.addEventListener("message", take);
  await tab.send("Tracing.start", { transferMode: "ReportEvents", traceConfig: { includedCategories: process.env.WHERE ? ["toplevel", "disabled-by-default-devtools.timeline", "devtools.timeline", "__metadata"] : ["toplevel", "__metadata"], excludedCategories: ["*"] } });
  await what();
  await tab.send("Tracing.end");
  await over;
  tab.ws.removeEventListener("message", take);
  const main = new Set(events.filter((e) => e.name === "thread_name" && e.args.name === "CrRendererMain").map((e) => e.pid + " " + e.tid));
  const runs = events.filter((e) => /RunTask$/.test(e.name) && e.ph === "X" && main.has(e.pid + " " + e.tid)).map((e) => (e.tdur ?? e.dur) / 1000).sort((a, b) => b - a);
  if (process.env.WHERE) {
    const long = events.filter((e) => /RunTask$/.test(e.name) && e.ph === "X" && main.has(e.pid + " " + e.tid)).sort((a, b) => b.dur - a.dur)[0], by = {};
    for (const e of events) if (e.ph === "X" && e.pid === long.pid && e.tid === long.tid && e.ts >= long.ts && e.ts + e.dur <= long.ts + long.dur && e.dur > 500) by[e.name] = [(by[e.name] || [0, 0])[0] + e.dur / 1000, (by[e.name] || [0, 0])[1] + 1];
    console.log("  longest", ms(long.dur / 1000), Object.entries(by).sort((a, b) => b[1][0] - a[1][0]).slice(0, 14).map(([k, [t, n]]) => `${k} ${ms(t)}/${n}`).join(", "));
  }
  return { total: runs.reduce((a, b) => a + b, 0), longest: runs[0] || 0 };
}
/** A finger going up or down the screen in 0.6 seconds, as someone reading down a list does it. */
async function swipe(tab, way) {
  const at = (y) => [{ x: 150, y }], from = way < 0 ? 620 : 180, began = Date.now();
  await tab.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: at(from) });
  for (let t = 0; t < 600; t = Date.now() - began) {
    await tab.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: at(from + way * (440 * t) / 600) });
    await sleep(12);
  }
  await tab.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
}
const cpu = async (tab) => Object.fromEntries((await tab.send("Performance.getMetrics")).metrics.map((m) => [m.name, m.value]));
const shown = (version) => `document.readyState === "complete" && document.body?.dataset.version === ${JSON.stringify(version)}`;

async function run(mode, site, shelf, ids) {
  const { phone, slow } = MODES[mode], tab = site.tab, out = [];
  const say = (what, value) => { out.push([what, value]); console.log(`${mode.padEnd(8)} ${what.padEnd(52)} ${value}`); };
  const task = ids.filter(([k], i) => k === "todo" && i % 15 > 6)[3][1];
  const quick = () => tab.send("Emulation.setCPUThrottlingRate", { rate: 1 }), throttle = () => tab.send("Emulation.setCPUThrottlingRate", { rate: slow });
  const fresh = async () => {
    await quick();
    shelf.show("base");
    await tab.size(phone);
    await tab.go(site.origin + "/#needs");
    await tab.until(`!${button(task, "done")}.disabled`);
    if (!phone) await tab.away();
    await tab.ev("document.activeElement && document.activeElement.blur()");
    // The kit's glow on a card that has just arrived plays for some seconds, on any page.
    await tab.ev("document.getAnimations().forEach((a) => { if (Number.isFinite(a.effect.getComputedTiming().endTime)) a.finish(); })");
    await sleep(1500);
  };
  // The hand: a pointer on a row's button, or a finger held on one.
  const [hx, hy] = phone ? [330, 400] : [430, 420];
  const hand = {
    none: { on: async () => {}, off: async () => {} },
    hand: phone ? { on: () => tab.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: hx, y: hy }] }), off: () => tab.send("Input.dispatchTouchEvent", { type: "touchCancel", touchPoints: [] }) }
      : { on: () => tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: hx, y: hy }), off: () => tab.away() },
  };
  if (only.includes("load")) {
    const took = [];
    for (let i = 0; i < REPS; i++) {
      await quick();
      shelf.show("base");
      await tab.size(phone);
      await tab.send("Page.navigate", { url: "about:blank" });
      await throttle();
      const at = Date.now();
      await tab.send("Page.navigate", { url: site.origin + "/#needs" });
      const works = `(() => { try { return !!customElements.get("uk-session-list") && !${button(task, "done")}.disabled; } catch { return false; } })()`;
      while (!(await tab.ev(works).catch(() => false))) if (Date.now() - at > 300000) throw new Error("it never loaded");
      took.push(Date.now() - at);
    }
    say("load, until a tap works", `${ms(median(took))} ms`);
  }
  if (only.includes("idle")) for (const state of ["away", ...(phone ? [] : ["pointer on a button"]), "a button focused"]) {
    await fresh();
    if (state.startsWith("pointer")) { const [x, y] = await tab.at(row(task) + ".querySelector('.row-act')"); await tab.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y }); }
    if (state.endsWith("focused")) { await tab.ev(`${row(task)}.focus()`); await tab.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Shift", code: "ShiftLeft", windowsVirtualKeyCode: 16 }); await tab.ev(`${row(task)}.querySelector(".row-act").focus({ focusVisible: true })`); }
    await throttle();
    await sleep(1000);
    const a = await cpu(tab);
    await sleep(IDLE_S * 1000);
    const b = await cpu(tab);
    say(`idle, ${state}`, `${(100 * (b.TaskDuration - a.TaskDuration) / (b.Timestamp - a.Timestamp)).toFixed(2)} % of a core`);
  }
  if (only.includes("update")) for (const what of ["one", "ten", "all"]) for (const h of ["none", "hand"]) {
    const got = [], left = [], wall = [];
    for (let i = 0; i < REPS; i++) {
      await fresh();
      await throttle();
      await hand[h].on();
      await sleep(400);
      let late = false;
      got.push(await tasks(tab, async () => {
        const at = Date.now();
        shelf.show(what);
        await tab.until(shown(shelf.shots[what].version), "the update", h === "hand" ? 8000 * slow : 120000).catch(() => { late = true; });
        wall.push(Date.now() - at);
        await sleep(700);
      }));
      if (h === "hand") left.push(await tasks(tab, async () => { await hand[h].off(); await sleep(1500); await tab.ev("1"); }));
      if (late) wall.push(NaN);
    }
    const line = (l) => `total ${ms(median(l.map((x) => x.total)))} ms, longest task ${ms(median(l.map((x) => x.longest)))} ms`;
    say(`update, ${what} changed, ${h === "none" ? "no hand" : "a hand on the page"}`, `${line(got)}, shown after ${wall.some(Number.isNaN) ? "it left" : ms(median(wall)) + " ms"}${left.length ? "; once it left: " + line(left) : ""}`);
  }
  if (only.includes("press")) {
    await fresh();
    await tab.click(row(task) + ".querySelector('.uk-session__title')");
    await sleep(800);
    await tab.ev(`window.__up = 0; window.__took = []; addEventListener("pointerup", (e) => { __up = e.timeStamp; }, true); { const real = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST" && String(u).endsWith("/todo")) __took.push(performance.now() - __up); return real(u, o); }; } true`);
    await throttle();
    for (let i = 0; i < 7; i++) {
      await tab.until(`!${button(task, "done")}.disabled`);
      await sleep(1200 + 200 * slow);
      await tab.click(button(task, "done"));
      await tab.until(`__took.length > ${i}`, "the request");
    }
    say("press-up to request", `median ${ms(median(await tab.ev("__took")))} ms, most ${ms(Math.max(...(await tab.ev("__took"))))} ms`);
  }
  if (only.includes("scroll")) for (const updates of [false, true]) {
    await fresh();
    await tab.ev("scrollTo(0, 600)");
    await throttle();
    await tab.ev("window.__frames = []; { let at = 0; const f = (t) => { if (at) __frames.push(t - at); at = t; requestAnimationFrame(f); }; requestAnimationFrame(f); } true");
    let on = true, n = 0;
    const feed = (async () => { while (on && updates) { shelf.show(["one", "base", "ten", "base"][n++ % 4]); await sleep(700); } })();
    const from = await tab.ev("scrollY");
    let went = 0;
    for (let i = 0; i < 6; i++) {
      if (phone) await swipe(tab, i % 3 === 2 ? 1 : -1);
      else await tab.send("Input.synthesizeScrollGesture", { x: 250, y: 400, yDistance: i % 2 ? 900 : -900, speed: 1000, gestureSourceType: "mouse" });
      went = Math.max(went, Math.abs((await tab.ev("scrollY").catch(() => from)) - from));
      await sleep(120);
    }
    if (went < 200) throw new Error("it didn't scroll");
    const frames = await tab.ev("window.__frames || null");
    on = false;
    await feed;
    if (!frames) { say(`scrolling${updates ? " as updates arrive" : ""}`, "the page was replaced"); continue; }
    const lostFrames = frames.reduce((s, d) => s + Math.max(0, Math.round(d / 16.67) - 1), 0), all = frames.length + lostFrames;
    say(`scrolling${updates ? " as updates arrive" : ""}`, `${lostFrames} of ${all} frames dropped (${(100 * lostFrames / all).toFixed(1)} %), longest gap ${ms(Math.max(...frames))} ms`);
  }
  if (only.includes("memory")) {
    await fresh();
    const names = ["one", "base", "ten", "base", "all", "base"];
    const size = async (n) => {
      await tab.send("HeapProfiler.collectGarbage");
      await tab.send("HeapProfiler.collectGarbage");
      const m = await cpu(tab);
      say(`memory after ${n} updates`, `${(m.JSHeapUsedSize / 1e6).toFixed(1)} MB heap, ${m.Nodes} nodes, ${m.JSEventListeners} listeners, ${m.Documents} documents`);
    };
    await size(0);
    for (let i = 0; i < UPDATES; i++) {
      const name = names[i % names.length];
      shelf.show(name);
      await tab.until(shown(shelf.shots[name].version), "update " + i, 120000);
      if ((i + 1) % (UPDATES / 5) === 0) await size(i + 1);
    }
  }
  await quick();
  return out;
}

/** The renders to show: the cards, then one changed, ten more, and all changed. */
async function renders(site, shelf) {
  const ids = await fill(site);
  // The reads from GitHub come in after the cards.
  await sleep(20000);
  await shelf.take("base");
  const [, one] = ids.filter(([k], i) => k === "todo" && i % 15 > 6)[8];
  site.podio("todo", "set", String(one), "A task with other words", "--why", "There is more to say about it than there was, over some lines. ".repeat(3));
  await sleep(1500);
  await shelf.take("one");
  site.podio("todo", "set", String(one), `Task ${ids.findIndex(([, id]) => id === one)} to look at`, "--why", "It is waiting.");
  const added = Array.from({ length: 10 }, (_, i) => site.todo(`Added ${i}`));
  await sleep(1500);
  await shelf.take("ten");
  for (const id of added) site.podio("todo", "done", String(id));
  for (const [kind, id] of ids) site.podio(kind, "set", String(id), "--why", "Another reason, in a few more words than there were.");
  await sleep(3000);
  await shelf.take("all");
  return ids;
}

const site = new Site(), shelf = new Shelf(site);
let tab;
try {
  await site.start();
  tab = site.tab = await Tab.launch(site.dir, false);
  tab.site = site;
  await tab.size(false);
  const kept = process.env.RENDERS;
  let ids;
  console.log("load on the machine:", readFileSync("/proc/loadavg", "utf8").trim());
  if (kept && existsSync(kept)) ({ ids, shots: shelf.shots, headers: shelf.headers } = JSON.parse(readFileSync(kept, "utf8")));
  else {
    ids = await renders(site, shelf);
    if (kept) writeFileSync(kept, JSON.stringify({ ids, shots: shelf.shots, headers: shelf.headers }));
  }
  site.todo("Keeps the list drawn");
  await signIn(site, tab);
  console.log(Object.entries(shelf.shots).map(([k, s]) => `${k}: ${(s.html.length / 1e6).toFixed(2)} MB, ${s.html.split('class="uk-session ').length + s.html.split('class="uk-session"').length - 2} rows, ${s.html.split("<button").length - 1} buttons`).join("\n"));
  shelf.live = false;
  shelf.now = "base";
  site.built = async () => {};
  await tab.send("Performance.enable", { timeDomain: "threadTicks" });
  for (const mode of modes) await run(mode, site, shelf, ids);
  if (tab.errors.length) console.log("errors in the page:", [...new Set(tab.errors)].slice(0, 5));
} finally {
  if (tab) await tab.close();
  await site.stop();
}
