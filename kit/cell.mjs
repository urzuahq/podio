#!/usr/bin/env node
// cell: an MCP server with one job, running a JavaScript cell that calls tools.
// The cell's text(...) output is the only thing that returns to the model.
// Trust model: a cell is as trusted as the agent's own shell (tools.sh runs anything),
// so node:vm is used for a clean scope, not as a security boundary.
import vm from "node:vm";
import os from "node:os";
import fs from "node:fs";
import path from "node:path";
import { spawn } from "node:child_process";
import readline from "node:readline";
import { randomBytes } from "node:crypto";

const HOME = os.homedir();
const HOSTS_FILE = process.env.PODIO_HOSTS_FILE || path.join(HOME, ".config/podio/hosts.json");
const STATE = process.env.PODIO_STATE_ROOT || path.join(HOME, ".local/share/podio");
const JOURNAL = path.join(STATE, "exec/journal.jsonl");
const RUNS = path.join(STATE, "exec/runs");
const KEEP_RUNS_DAYS = 30;
// What calls returned can hold anything a command printed, so it is kept just long enough to retry.
const KEEP_RESULTS_MS = 864e5;
const MAX_RESULTS = 32 * 1024 * 1024;
// Cell ids start again with each server, so a record is named for the server too.
const SERVER = randomBytes(4).toString("hex");
const THREAD = process.env.T3CODE_THREAD_ID || process.env.CLAUDE_CODE_SESSION_ID || null;
const DEFAULTS = { yield_time_ms: 60000, max_output_chars: 40000 };
const CALL_TIMEOUT_MS = 120000;
const AGENT_TIMEOUT_MS = 900000;
const MAX_AGENTS = 4;
const MAX_PROCESSES = 16;
const MAX_BUFFER = 20 * 1024 * 1024;

const INSTRUCTIONS = `Code mode: how agents here work. Use \`exec\` for any step that takes more than one command: reading or editing several files, looping, comparing, checking many PRs, threads or machines, or filtering long output. Use it instead of a one-off Python, Node or shell script. If \`exec\` isn't loaded, load it before the first such step.`;

const DESCRIPTION = `Run a JavaScript cell that composes tool calls. Use it, not a one-off Python, Node or shell script, when a step needs several calls, a loop, edits across files, a fan-out across files, PRs, threads or machines, or filtering of large output. Only what the cell passes to text(...) comes back to you, so compute in the cell and return the answer, not the data. For one small call, use the ordinary tool instead.

Input is raw JavaScript (no markdown fences, no TypeScript). Top-level await works. Each cell runs in a fresh scope: variables do not survive; use store/load. \`require\`, \`import\`, \`process\` and \`fetch\` are unavailable; reach files, processes and the network through tools.

declare function text(value: unknown): void;            // the only output; non-strings are JSON.stringify'd
declare function store(key: string, value: unknown): void; // keep a JSON value for later cells
declare function load(key: string): unknown;            // undefined if missing
declare const tools: {
  // Shell. \`hand\` names a machine from tools.hands(); omitted means this machine.
  // Never throws on a non-zero exit: check \`code\`. Throws if the hand is unknown or unreachable.
  sh(input: string | { command: string; hand?: string; cwd?: string; stdin?: string; timeout_ms?: number }):
    Promise<{ stdout: string; stderr: string; code: number; hand: string; ms: number }>;
  hands(): Promise<{ name: string; local: boolean; production: boolean }[]>;
  // CLIs. Pass argv. Returns parsed JSON when stdout is JSON, else the trimmed string. Throws on non-zero exit.
  gh(input: string[] | { args: string[]; hand?: string; cwd?: string }): Promise<unknown>;   // add --json fields to get JSON
  t3(input: string[] | { args: string[]; hand?: string; cwd?: string }): Promise<unknown>;   // thread list|show|start|send, add --json
  podio(input: string[] | { args: string[]; hand?: string; cwd?: string }): Promise<unknown>; // orchestration state, status page, hosts
  read(input: string | { path: string; hand?: string }): Promise<string>;
  // Replaces exact text; each \`old\` must occur once, or nothing is written.
  edit(input: { path: string; edits: { old: string; new: string }[]; hand?: string }): Promise<{ path: string; edits: number }>;
  // A headless subagent. Returns its final message; with \`json: true\` the reply is parsed as JSON.
  agent(input: { prompt: string; cwd?: string; hand?: string; model?: string; json?: boolean; permission_mode?: string; timeout_ms?: number }):
    Promise<{ result: unknown; cost_usd: number | null; is_error: boolean }>;
};

Rules:
- Never await calls one by one in a loop when they don't depend on each other: map them and await Promise.allSettled. One rejected call does not stop the others, and 16 commands run at a time.
- A call that fails with \`outcome: "unknown"\` (timeout, dropped connection) may or may not have run. Check the state before repeating anything that is not safe to repeat.
- If some calls fail, don't rewrite the cell: \`retry\` runs it again, with the calls that worked answered from the first run, so only the failed ones are made.
- Never put secrets in a cell: its source and tool arguments are recorded.
- Output is capped (default ${DEFAULTS.max_output_chars} chars) and truncated past that. A cell still running after ${DEFAULTS.yield_time_ms} ms returns its id; call \`wait\` for the rest. Override per cell with a first line like: // @exec: {"yield_time_ms": 60000, "max_output_chars": 8000}

Example:
const { stdout } = await tools.sh("git ls-files '*.log'");
const counts = await Promise.all(stdout.trim().split("\\n").map(async (f) => {
  const r = await tools.sh({ command: \`grep -c ERROR \${f} || true\` });
  return { f, n: Number(r.stdout) };
}));
text(counts.sort((a, b) => b.n - a.n).slice(0, 3));`;

// Claude Code otherwise shows an agent only a tool's name until it searches for it, so agents used the shell.
const UPFRONT = { "anthropic/alwaysLoad": true };
const TOOLS = [
  { name: "exec", description: DESCRIPTION, _meta: UPFRONT,
    inputSchema: { type: "object", required: ["code"], properties: {
      code: { type: "string", description: "Raw JavaScript source for the cell." },
      title: { type: "string", description: "A few words on what the cell does." } } } },
  { name: "wait", description: "Collect more output from a cell that `exec` reported as still running, or stop it.", _meta: UPFRONT,
    inputSchema: { type: "object", required: ["cell_id"], properties: {
      cell_id: { type: "string" },
      yield_time_ms: { type: "number", description: `How long to wait before returning again. Default ${DEFAULTS.yield_time_ms}.` },
      terminate: { type: "boolean", description: "Stop the cell and kill the processes it started." } } } },
  { name: "retry", description: "Run a finished cell again, making only the calls that failed. Calls that worked are answered with what they returned the first time, so nothing that worked happens twice. It works after a restart too, for a day. A shell command that exited non-zero counts as failed. A call whose outcome is unknown (timed out, dropped) is not made again unless unknown_too is true: check first that it didn't take effect.", _meta: UPFRONT,
    inputSchema: { type: "object", required: ["cell_id"], properties: {
      cell_id: { type: "string" },
      unknown_too: { type: "boolean", description: "Also make the calls that may already have run." } } } },
];

const cells = new Map();
const kv = new Map();
let cellSeq = 0;
let agentsRunning = 0;
const agentQueue = [];

function journal(entry) {
  try {
    fs.mkdirSync(path.dirname(JOURNAL), { recursive: true });
    fs.appendFileSync(JOURNAL, JSON.stringify({ t: new Date().toISOString(), server: SERVER, thread: THREAD, ...entry }) + "\n");
  } catch {}
}
// One file for each cell: what it was, who ran it and how each call went, written as it happens, so a
// call that started and has no end is one that may have run. What the calls returned is beside it.
function note(cell, line) {
  try { fs.appendFileSync(cell.file + ".jsonl", JSON.stringify(line) + "\n", { mode: 0o600 }); } catch {}
}
function openRun(cell) {
  const started = new Date().toISOString();
  cell.run = `${SERVER}-${cell.id}`;
  cell.file = path.join(RUNS, started.slice(0, 10), cell.run);
  cell.kept = 0;
  try { fs.mkdirSync(path.dirname(cell.file), { recursive: true, mode: 0o700 }); } catch {}
  note(cell, { run: cell.run, thread: THREAD, cwd: process.cwd(), title: cell.title, started, retry_of: cell.retryOf, source: cell.src });
}
function keepResult(cell, n, value) {
  const line = JSON.stringify({ n, value }) + "\n";
  cell.kept += line.length;
  if (cell.kept > MAX_RESULTS) return;
  try { fs.appendFileSync(cell.file + ".results.jsonl", line, { mode: 0o600 }); } catch {}
}
function readLines(file) {
  let all;
  try { all = fs.readFileSync(file, "utf8"); } catch { return null; }
  return all.split("\n").flatMap((l) => { try { return [JSON.parse(l)]; } catch { return []; } });
}
function readRun(id) {
  const run = /^c\d+$/.test(id) ? `${SERVER}-${id}` : String(id);
  if (!/^[0-9a-f]{8}-c\d+$/.test(run)) throw new Error(`${id} is not a cell id`);
  let days = [];
  try { days = fs.readdirSync(RUNS).sort().reverse(); } catch {}
  for (const d of days) {
    const file = path.join(RUNS, d, run), lines = readLines(file + ".jsonl");
    if (!lines?.length) continue;
    const calls = new Map();
    for (const l of lines.slice(1)) if (l.n) calls.set(l.n, { outcome: "unknown", ...calls.get(l.n), ...l });
    for (const r of readLines(file + ".results.jsonl") || []) if (calls.has(r.n)) Object.assign(calls.get(r.n), { value: r.value, has: true });
    return { ...lines[0], calls: [...calls.values()] };
  }
  throw new Error(`no record of cell ${run}`);
}
function dropOld() {
  try {
    const last = new Date(Date.now() - KEEP_RUNS_DAYS * 864e5).toISOString().slice(0, 10);
    for (const d of fs.readdirSync(RUNS)) {
      const dir = path.join(RUNS, d);
      if (!/^\d{4}-\d\d-\d\d$/.test(d)) continue;
      if (d < last) { fs.rmSync(dir, { recursive: true, force: true }); continue; }
      for (const f of fs.readdirSync(dir)) {
        if (f.endsWith(".results.jsonl") && Date.now() - fs.statSync(path.join(dir, f)).mtimeMs > KEEP_RESULTS_MS) fs.rmSync(path.join(dir, f), { force: true });
      }
    }
  } catch {}
}
dropOld();
setInterval(dropOld, 36e5).unref();
const clip = (s, n) => (s.length > n ? s.slice(0, n) + "…" : s);
const q = (s) => "'" + String(s).replace(/'/g, "'\\''") + "'";

function hosts() {
  try {
    return JSON.parse(fs.readFileSync(HOSTS_FILE, "utf8"));
  } catch {
    return [{ name: os.hostname().split(".")[0], local: true }];
  }
}
function resolveHand(name) {
  if (!name) return { name: "local", local: true };
  const h = hosts().find((x) => x.name === name);
  if (!h) throw fail(`unknown hand ${JSON.stringify(name)}; known: ${hosts().map((x) => x.name).join(", ")}`, "not_run");
  if (h.production && !h.local) throw fail(`hand ${JSON.stringify(name)} holds production authority and is worked only by the deploy orchestrator on it; send a deploy request through central`, "not_run");
  if (!h.local && !h.ssh) throw fail(`hand ${JSON.stringify(name)} has no "ssh" in ${HOSTS_FILE}`, "not_run");
  return h;
}
function fail(message, outcome, extra = {}) {
  return Object.assign(new Error(message), { outcome, ...extra });
}

let running = 0;
const waiting = [];
// A cell can ask for hundreds of commands at once; they take turns.
async function run(cell, argv, opts) {
  if (running >= MAX_PROCESSES) await new Promise((res) => waiting.push(res));
  else running++;
  try {
    return await start(cell, argv, opts);
  } finally {
    const next = waiting.shift();
    if (next) next();
    else running--;
  }
}

// Bash takes a socket on stdin, which is what a child gets here, for a remote login and runs the
// whole ~/.bashrc before each command, unless SHLVL says it is already inside a shell. The first
// command still runs it, for the PATH it sets.
let shellEnv;
function localEnv() {
  shellEnv ??= new Promise((resolve) => {
    let out = "";
    const c = spawn("bash", ["-c", 'printf %s "$PATH"'], { stdio: ["pipe", "pipe", "ignore"], env: { ...process.env, SHLVL: "0" } });
    c.stdout.on("data", (d) => { out += d; });
    c.on("error", () => resolve(process.env));
    c.on("close", () => resolve({ ...process.env, PATH: out || process.env.PATH, SHLVL: "1" }));
    c.stdin.end();
  });
  return shellEnv;
}

async function start(cell, argv, { stdin, timeout_ms = CALL_TIMEOUT_MS, remote = false } = {}) {
  const env = await localEnv();
  return new Promise((resolve, reject) => {
    // A terminated cell's code may still be running; nothing it asks for starts.
    if (cell.terminated) return reject(fail("cell terminated", "not_run"));
    const started = Date.now();
    const child = spawn(argv[0], argv.slice(1), { stdio: ["pipe", "pipe", "pipe"], env });
    cell.children.add(child);
    let stdout = "", stderr = "", over = false;
    const add = (which) => (d) => {
      if (stdout.length + stderr.length > MAX_BUFFER) { over = true; child.kill("SIGKILL"); return; }
      if (which) stdout += d; else stderr += d;
    };
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", add(true));
    child.stderr.on("data", add(false));
    const timer = setTimeout(() => { child.kill("SIGKILL"); }, timeout_ms);
    child.on("error", (e) => { clearTimeout(timer); cell.children.delete(child); reject(fail(e.message, "not_run")); });
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      cell.children.delete(child);
      const ms = Date.now() - started;
      if (over) return reject(fail("output exceeded 20 MB; filter it in the command", "unknown"));
      if (signal) return reject(fail(cell.terminated ? "cell terminated" : `timed out after ${timeout_ms} ms`, "unknown"));
      if (remote && code === 255) {
        const neverConnected = /Could not resolve|Connection refused|timed out|No route to host|Permission denied|Host key/i.test(stderr);
        return reject(fail(`ssh failed: ${clip(stderr.trim(), 300)}`, neverConnected ? "not_run" : "unknown"));
      }
      resolve({ stdout, stderr, code, ms });
    });
    if (stdin != null) child.stdin.write(stdin);
    child.stdin.end();
  });
}

function shellArgv(hand, command, cwd) {
  const full = 'export PATH="$HOME/.local/bin:$HOME/.t3/bin:$PATH"; ' + (cwd ? `cd ${q(cwd)} && ` : "") + command;
  if (hand.local) return ["bash", "-c", full];
  return ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", hand.ssh, `bash -c ${q(full)}`];
}

function makeTools(cell) {
  let seq = 0;
  const wrap = (name, fn) => async (input) => {
    const n = ++seq;
    const key = name + " " + JSON.stringify(input ?? null);
    const before = cell.prior?.get(key)?.shift();
    const call = { n, outcome: "running" };
    cell.calls.push(call);
    note(cell, { n, tool: name, input: input ?? null });
    const end = (outcome, more = {}) => { call.outcome = outcome; note(cell, { n, outcome, ...more }); };
    const worked = before && (before.outcome === "ok" || before.outcome === "replayed");
    if (worked && before.has) {
      keepResult(cell, n, before.value);
      end("replayed");
      journal({ cell: cell.id, seq: n, tool: name, phase: "replayed" });
      return before.value;
    }
    if (before && (worked || before.outcome === "unknown") && !cell.unknownToo) {
      end("unknown");
      throw fail(worked ? "not repeated: this call worked the first time, but what it returned is no longer kept. To make it again, retry with unknown_too"
        : "not repeated: this call may already have run the first time. Check, then retry with unknown_too", "unknown");
    }
    journal({ cell: cell.id, seq: n, tool: name, phase: "start", input: clip(JSON.stringify(input ?? null), 600) });
    const started = Date.now();
    try {
      const out = await fn(input);
      const bad = name === "sh" && out.code !== 0;
      if (!bad) keepResult(cell, n, out);
      end(bad ? `exit ${out.code}` : "ok", { ms: Date.now() - started });
      journal({ cell: cell.id, seq: n, tool: name, phase: "end", ok: true, ms: Date.now() - started });
      return out;
    } catch (e) {
      end(e.outcome || "failed", { error: clip(String(e.message), 300), ms: Date.now() - started });
      journal({ cell: cell.id, seq: n, tool: name, phase: "end", ok: false, outcome: e.outcome || "failed", error: clip(String(e.message), 300), ms: Date.now() - started });
      throw e;
    }
  };
  const sh = async (input) => {
    const o = typeof input === "string" ? { command: input } : input || {};
    if (!o.command) throw fail("sh needs a command", "not_run");
    const hand = resolveHand(o.hand);
    const r = await run(cell, shellArgv(hand, o.command, o.cwd), { stdin: o.stdin, timeout_ms: o.timeout_ms, remote: !hand.local });
    return { ...r, hand: hand.name };
  };
  const cli = (bin) => async (input) => {
    const o = Array.isArray(input) ? { args: input } : input || {};
    if (!Array.isArray(o.args)) throw fail(`${bin} needs an args array`, "not_run");
    const r = await sh({ command: [bin, ...o.args].map(q).join(" "), hand: o.hand, cwd: o.cwd, timeout_ms: o.timeout_ms });
    if (r.code !== 0) throw fail(`${bin} exited ${r.code}: ${clip((r.stderr || r.stdout).trim(), 400)}`, "failed", { code: r.code });
    const s = r.stdout.trim();
    try { return JSON.parse(s); } catch { return s; }
  };
  const agent = async (o = {}) => {
    if (!o.prompt) throw fail("agent needs a prompt", "not_run");
    // A finishing agent hands its slot to the first in line, so a new call can't take it too.
    if (agentsRunning >= MAX_AGENTS) await new Promise((res) => agentQueue.push(res));
    else agentsRunning++;
    try {
      const prompt = o.json ? o.prompt + "\n\nReply with one JSON value and nothing else." : o.prompt;
      const args = ["claude", "-p", "--output-format", "json"];
      if (o.model) args.push("--model", o.model);
      if (o.permission_mode) args.push("--permission-mode", o.permission_mode);
      const hand = resolveHand(o.hand);
      const r = await run(cell, shellArgv(hand, args.map(q).join(" "), o.cwd), { stdin: prompt, timeout_ms: o.timeout_ms || AGENT_TIMEOUT_MS, remote: !hand.local });
      let parsed;
      try { parsed = JSON.parse(r.stdout); } catch { throw fail(`agent returned no JSON envelope: ${clip((r.stderr || r.stdout).trim(), 300)}`, "unknown"); }
      let result = parsed.result;
      if (o.json && typeof result === "string") {
        const body = result.replace(/^```(?:json)?\s*|\s*```$/g, "").trim();
        try { result = JSON.parse(body); } catch { throw fail(`agent reply was not JSON: ${clip(body, 200)}`, "failed"); }
      }
      return { result, cost_usd: parsed.total_cost_usd ?? null, is_error: Boolean(parsed.is_error) };
    } finally {
      const next = agentQueue.shift();
      if (next) next();
      else agentsRunning--;
    }
  };
  return {
    sh: wrap("sh", sh),
    hands: wrap("hands", async () => hosts().map((h) => ({ name: h.name, local: Boolean(h.local), production: Boolean(h.production) }))),
    gh: wrap("gh", cli("gh")),
    t3: wrap("t3", cli("t3")),
    podio: wrap("podio", cli("podio")),
    orch: wrap("podio", cli("podio")), // the old name, for cells that still use it
    read: wrap("read", async (input) => {
      const o = typeof input === "string" ? { path: input } : input || {};
      if (resolveHand(o.hand).local && !cell.terminated) {
        try { return await fs.promises.readFile(o.path, "utf8"); } catch (e) { throw fail(e.message, "failed"); }
      }
      const r = await sh({ command: `cat ${q(o.path)}`, hand: o.hand });
      if (r.code !== 0) throw fail(clip(r.stderr.trim(), 300), "failed");
      return r.stdout;
    }),
    edit: wrap("edit", async (o = {}) => {
      if (!o.path || !Array.isArray(o.edits) || !o.edits.length) throw fail("edit needs a path and edits", "not_run");
      // The copy read here is what the file must still be when the new text replaces it.
      const tag = `.podio-${process.pid}-${cell.id}-${++seq}`;
      const names = `f=$(readlink -f ${q(o.path)}) && was="$f${tag}.was" && new="$f${tag}.new"`;
      const drop = () => sh({ command: `${names} && rm -f "$was" "$new"`, hand: o.hand }).catch(() => {});
      const was = await sh({ command: `${names} && cp -p "$f" "$was" && cat "$was"`, hand: o.hand });
      if (was.code !== 0) throw fail(clip(was.stderr.trim(), 300) || `can't read ${o.path}`, "not_run");
      let s = was.stdout;
      try {
      for (const e of o.edits) {
        if (typeof e?.old !== "string" || !e.old || typeof e.new !== "string") throw fail("each edit needs old and new text", "not_run");
        const parts = s.split(e.old);
        if (parts.length !== 2) throw fail(`${o.path}: found ${parts.length - 1} times, not once: ${clip(e.old, 80)}`, "not_run");
        s = parts.join(e.new);
      }
      // A dropped connection ends the text early, so its length is checked before it goes in place.
      const size = Buffer.byteLength(s);
      const r = await sh({ command: `${names} && cp -p "$f" "$new" && cat > "$new" && [ "$(wc -c < "$new")" -eq ${size} ] && cmp -s "$f" "$was" && mv "$new" "$f"`, hand: o.hand, stdin: s });
      if (r.code !== 0) throw fail(clip(r.stderr.trim(), 300) || `${o.path} changed meanwhile, so nothing was written`, "not_run");
      return { path: o.path, edits: o.edits.length };
      } finally { await drop(); }
    }),
    agent: wrap("agent", agent),
  };
}

function normalize(code) {
  let src = code.trim();
  const fence = src.match(/^```[a-zA-Z]*\n([\s\S]*?)\n```$/);
  if (fence) src = fence[1];
  const opts = { ...DEFAULTS };
  const pragma = src.match(/^\/\/\s*@exec:\s*(\{.*\})\s*$/m);
  if (pragma) { try { Object.assign(opts, JSON.parse(pragma[1])); } catch {} }
  return { src, opts };
}

function startCell(code, { title, prior, unknownToo, retryOf } = {}) {
  const { src, opts } = normalize(code);
  const cell = { id: `c${++cellSeq}`, out: [], logs: 0, sent: 0, done: false, error: null, children: new Set(), terminated: false, opts, src, title, calls: [], prior, unknownToo, retryOf };
  openRun(cell);
  cells.set(cell.id, cell);
  const text = (v) => { cell.out.push(typeof v === "string" ? v : JSON.stringify(v, null, 1) ?? String(v)); };
  const context = vm.createContext({
    tools: makeTools(cell), text,
    store: (k, v) => { kv.set(String(k), JSON.stringify(v)); },
    load: (k) => (kv.has(String(k)) ? JSON.parse(kv.get(String(k))) : undefined),
    console: { log: () => { cell.logs++; }, error: () => { cell.logs++; }, warn: () => { cell.logs++; } },
    setTimeout, clearTimeout,
  });
  journal({ cell: cell.id, phase: "cell", chars: src.length });
  try {
    const script = new vm.Script(`(async () => {\n${src}\n})()`, { filename: "cell.js", lineOffset: -1 });
    cell.promise = Promise.resolve(script.runInContext(context, { timeout: 30000 }))
      .catch((e) => { cell.error = e; })
      .finally(() => { cell.done = true; finish(cell); });
  } catch (e) {
    cell.error = e; cell.done = true; cell.promise = Promise.resolve(); finish(cell);
  }
  return cell;
}

function finish(cell) {
  note(cell, { ended: new Date().toISOString(), error: cell.error ? describeError(cell.error) : undefined, terminated: cell.terminated || undefined });
}

function retryCell(id, unknownToo) {
  if (cells.has(String(id).replace(`${SERVER}-`, ""))) throw new Error(`${id} is still running`);
  const was = readRun(id);
  // The guard checked the source for the thread that ran it, and holds each thread to its own limits.
  // With no thread to go by, only this server's own cells are known to be the caller's.
  if (THREAD ? was.thread !== THREAD : !was.run.startsWith(SERVER)) throw new Error(`cell ${was.run} was run by another thread; only that one may retry it`);
  const prior = new Map();
  for (const c of was.calls) { const key = c.tool + " " + JSON.stringify(c.input); prior.set(key, [...(prior.get(key) || []), c]); }
  return startCell(was.source, { title: was.title, prior, unknownToo, retryOf: was.run });
}

function describeError(e) {
  if (!(e instanceof Error) && !(e && e.message)) return String(e);
  const line = String(e.stack || "").match(/cell\.js:(\d+)/);
  return `${e.name || "Error"}: ${e.message}` + (e.outcome ? ` [outcome: ${e.outcome}]` : "") + (line ? ` (cell line ${line[1]})` : "");
}

async function collect(cell, yieldMs) {
  let timer;
  await Promise.race([cell.promise, new Promise((r) => { timer = setTimeout(r, yieldMs); })]);
  clearTimeout(timer);
  let body = cell.out.slice(cell.sent).join("\n");
  cell.sent = cell.out.length;
  const max = cell.opts.max_output_chars;
  if (body.length > max) body = body.slice(0, max) + `\n[truncated: ${max} of ${body.length} chars shown. Print less, or store() the rest and read it in a later cell.]`;
  const parts = body ? [body] : [];
  let isError = false;
  if (!cell.done) {
    parts.push(`[cell ${cell.id} still running; call wait with cell_id "${cell.id}"]`);
  } else {
    if (cell.error) { isError = true; parts.push(describeError(cell.error)); }
    else if (!body && cell.sent === 0) parts.push(cell.logs ? "[no output: console.log is not returned; call text(...)]" : "[cell finished with no output]");
    const threw = cell.calls.filter((c) => c.outcome !== "ok" && c.outcome !== "replayed").length;
    if (threw) parts.push(`[${threw} of ${cell.calls.length} calls failed or exited non-zero. If that wasn't expected, retry with cell_id "${cell.run}" makes only the failed ones again.]`);
    cells.delete(cell.id);
  }
  return { content: [{ type: "text", text: parts.join("\n") }], isError };
}

async function callTool(name, args) {
  if (name === "exec") {
    if (typeof args.code !== "string" || !args.code.trim()) throw new Error("exec needs code");
    const cell = startCell(args.code, { title: args.title });
    return collect(cell, cell.opts.yield_time_ms);
  }
  if (name === "retry") {
    const cell = retryCell(args.cell_id, args.unknown_too === true);
    return collect(cell, cell.opts.yield_time_ms);
  }
  if (name === "wait") {
    const cell = cells.get(args.cell_id);
    if (!cell) return { content: [{ type: "text", text: `no running cell ${args.cell_id}; it finished, or this server restarted. A restart does not mean its calls had no effect.` }], isError: true };
    if (args.terminate) {
      cell.terminated = true;
      for (const c of cell.children) c.kill("SIGKILL");
      cells.delete(cell.id);
      journal({ cell: cell.id, phase: "terminated" });
      return { content: [{ type: "text", text: `cell ${cell.id} terminated. Calls already started may have taken effect.` }] };
    }
    return collect(cell, args.yield_time_ms || DEFAULTS.yield_time_ms);
  }
  throw new Error(`unknown tool ${name}`);
}

const send = (msg) => process.stdout.write(JSON.stringify(msg) + "\n");
readline.createInterface({ input: process.stdin }).on("line", async (line) => {
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  const { id, method, params } = msg;
  if (id === undefined) return;
  try {
    if (method === "initialize") {
      send({ jsonrpc: "2.0", id, result: { protocolVersion: params?.protocolVersion || "2024-11-05", capabilities: { tools: {} }, instructions: INSTRUCTIONS, serverInfo: { name: "cell", version: "0.1.0" } } });
    } else if (method === "ping") {
      send({ jsonrpc: "2.0", id, result: {} });
    } else if (method === "tools/list") {
      send({ jsonrpc: "2.0", id, result: { tools: TOOLS } });
    } else if (method === "tools/call") {
      send({ jsonrpc: "2.0", id, result: await callTool(params.name, params.arguments || {}) });
    } else {
      send({ jsonrpc: "2.0", id, error: { code: -32601, message: `method not found: ${method}` } });
    }
  } catch (e) {
    send({ jsonrpc: "2.0", id, result: { content: [{ type: "text", text: describeError(e) }], isError: true } });
  }
});
process.on("exit", () => { for (const c of cells.values()) for (const k of c.children) k.kill("SIGKILL"); });
