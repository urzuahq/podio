import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { appendFileSync, chmodSync, mkdirSync, mkdtempSync, readdirSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test as plain } from "node:test";
import { fileURLToPath } from "node:url";
import { AgentMeter, cost, Ledger } from "../meter.mjs";
import { Run } from "../runner.mjs";

/// A stand-in for Claude Code, and a login command that starts it and stays in between.
async function setup(cap = 100) {
  const dir = mkdtempSync(join(tmpdir(), "compare-test-"));
  const place = join(dir, "bin/claude");
  const login = join(dir, "login");
  mkdirSync(join(dir, "bin"));
  mkdirSync(join(dir, "work"));
  symlinkSync(fileURLToPath(new URL("./fake-claude.mjs", import.meta.url)), place);
  writeFileSync(login, `#!/bin/bash\nsleep 0.05\n"${place}" "$@"\ncode=$?\nexit $code\n`);
  chmodSync(login, 0o755);
  const ledger = await Ledger.open(join(dir, "ledger.jsonl"), cap);
  const run = (id, more = {}) => new Run({ id, ledger, logs: join(dir, id), login, place, ...more });
  return { dir, ledger, run, login, place, at: { work: join(dir, "work") } };
}
const skip = spawnSync("bwrap", ["--version"]).status === 0 ? false : "bubblewrap isn't here";
const test = (name, body) => plain(name, { skip }, body);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/// How many processes on the machine have `mark` in their command line.
const count = (mark) => execFileSync("ps", ["-eo", "args="], { encoding: "utf8" }).split("\n").filter((l) => l.includes(mark) && !l.includes("host.mjs")).length;
async function until(what) {
  for (let i = 0; i < 100 && !what(); i++) await sleep(50);
  return what();
}
const near = (a, b) => assert.ok(Math.abs(a - b) < 0.0001, `${a} is not ${b}`);
const plan = JSON.stringify;

test("an agent's use is what Claude Code reports, its own small calls included", async () => {
  const { ledger, run, at } = await setup();
  const r = run("a");
  const done = await r.agent("one", plan({ answers: 3, unseen: 0.05 }), at);
  assert.deepEqual([done.end, done.text], ["done", "finished"]);
  near(r.used(), 0.65);
  const record = await r.close();
  assert.equal(record.end, "done");
  near(record.agents[0].reported, 0.65);
  near(ledger.spent(), 0.65);
});

test("four agents at once stop together at the run's limit, deaf ones too", async () => {
  const { dir, run, at } = await setup();
  const mark = `four${process.pid}`;
  const r = run("four", { limitUsd: 2 });
  const ends = await Promise.all([0, 1, 2, 3].map((i) => r.agent(`a${i}`, plan({ answers: 500, ms: 60, mark: `${mark}-${i}`, deaf: i === 3 }), at)));
  assert.deepEqual(ends.map((e) => e.end), Array(4).fill("cost limit"));
  // Each of the four can have an answer or two on its way when the sum is reached.
  assert.ok(r.used() >= 2 && r.used() <= 3, String(r.used()));
  assert.ok(await until(() => count(mark) === 0), "something of theirs still runs");
  const used = r.used();
  await sleep(300);
  assert.equal(r.used(), used, "nothing is used after the stop");
  assert.equal((await r.agent("late", "{}", at)).end, "cost limit", "none starts after the stop");
  assert.equal((await r.close()).again, false, "the run's own limit never lets it start again");
});

test("nothing outlives a runner that is killed, and its run counts at the full limit", async () => {
  const { dir, ledger, login, place } = await setup();
  await ledger.release();
  const mark = `killed${process.pid}`;
  const host = spawn(process.execPath, [fileURLToPath(new URL("./host.mjs", import.meta.url)), dir, mark, login, place], { stdio: "ignore" });
  // For each of the four agents, a child of its own and a command in the box.
  assert.ok(await until(() => count(`child-${mark}`) === 4 && count(`boxed-${mark}`) >= 4), "they never started");
  const theirs = () => count(dir);
  assert.ok(theirs() >= 8, "the login command and the boxes stay in between");
  host.kill("SIGKILL");
  assert.ok(await until(() => count(mark) === 0), "something of theirs still runs");
  assert.ok(await until(() => theirs() === 0), "an agent still runs");
  const again = await Ledger.open(join(dir, "ledger.jsonl"), 10);
  near(again.spent(), 7);
  assert.throws(() => again.begin("next", 4, () => 0), /past the cap/);
});

test("an answer that was finished isn't recorded as cut off", async () => {
  const { run, at } = await setup();
  const r = run("last", { limitUsd: 0.2 });
  assert.equal((await r.agent("one", plan({}), at)).end, "done");
  const record = await r.close();
  assert.deepEqual([record.end, record.agents[0].end], ["cost limit", "done"]);
});

test("a runner without a way to start Claude Code says so at once", async () => {
  const { run } = await setup();
  assert.throws(() => run("none", { login: "" }), /COMPARE_CLAUDE/);
  assert.throws(() => run("none", { place: "/nowhere/claude" }), /ENOENT/);
  assert.throws(() => run("none", { place: process.execPath }), /has to be a link/);
});

test("a run that takes too long is stopped, and counts what it used", async () => {
  const { ledger, run, at } = await setup();
  const r = run("slow", { limitMs: 800 });
  assert.equal((await r.agent("one", plan({ hang: true }), at)).end, "time limit");
  const record = await r.close();
  assert.deepEqual([record.end, record.again], ["time limit", false]);
  near(ledger.spent(), 0.2);
});

test("a crash is the run's result; an outage or the account's limit lets it start again", async () => {
  const { ledger, run, at } = await setup();
  const crash = run("crash");
  assert.match((await crash.agent("one", plan({ crash: true }), at)).end, /^failed \(3\)/);
  assert.equal((await crash.close()).again, false);
  for (const error of ["I can't do this", "API Error: 400 prompt is too long"]) {
    const gave = run(error.replace(/\W/g, "-"));
    await gave.agent("one", plan({ error }), at);
    assert.equal((await gave.close()).again, false, error);
  }
  for (const error of ["API Error: 529 Overloaded", "You've hit your usage limit"]) {
    const r = run(error.replace(/\W/g, "-"));
    const other = r.agent("other", plan({ hang: true }), at);
    assert.equal((await r.agent("one", plan({ error, ms: 400 }), at)).end, "service");
    assert.equal((await other).end, "service", "the others stop with it");
    const record = await r.close();
    assert.deepEqual([record.again, record.service], [true, error]);
  }
  near(ledger.spent(), 1.4);
});

test("from 70% of the five-hour or the weekly limit no run goes on that has only begun; one that is under way does", async () => {
  const { run, at } = await setup();
  const late = run("late");
  const ends = await Promise.all([0, 1].map((i) => late.agent(`a${i}`, plan({ window: [0.7], hang: true }), at)));
  assert.deepEqual(ends.map((e) => e.end), Array(2).fill("five-hour limit"));
  const record = await late.close();
  assert.deepEqual([record.end, record.again, record.window.fiveHour], ["five-hour limit", true, { used: 0.7, resetsAt: 1798679400 }]);
  const week = run("week");
  assert.equal((await week.agent("one", plan({ window: [0.9], week: 0.7, hang: true }), at)).end, "weekly limit");
  const waits = await week.close();
  assert.deepEqual([waits.again, waits.window.week], [true, { used: 0.7, resetsAt: 1798992000 }]);
  const going = run("going");
  assert.equal((await going.agent("one", plan({ answers: 2, window: [0.69, 0.95] }), at)).end, "done");
  const kept = await going.close();
  assert.deepEqual([kept.end, kept.again, kept.window.fiveHour.used], ["done", false, 0.69]);
  const alone = run("week-alone");
  alone.begun({ five_hour: { utilization: 0.3, resetsAt: 1 } });
  alone.begun({ seven_day: { utilization: 0.8, resetsAt: 2 } });
  const apart = await alone.close();
  assert.equal(apart.end, "weekly limit", "also when the service names the two apart");
  assert.deepEqual(apart.window, { fiveHour: { used: 0.3, resetsAt: 1 }, week: { used: 0.8, resetsAt: 2 } });
  const told = run("told-late");
  assert.equal((await told.agent("one", plan({ answers: 4, window: [null, null, 0.71] }), at)).end, "done");
  assert.equal((await told.close()).again, false, "a share that comes late stops nothing");
  const over = run("over", { limitUsd: 0.2 });
  await over.agent("one", plan({ hang: true }), at);
  over.begun({ five_hour: { utilization: 0.75, resetsAt: 1 } });
  assert.equal((await over.close()).again, false, "a run that has stopped isn't started again for the share");
});

test("the cap holds everything: no run starts that could pass it, also after a restart", async () => {
  const { dir, ledger, login, place, run, at } = await setup(3);
  const a = run("a", { limitUsd: 2 });
  assert.throws(() => run("b", { limitUsd: 2 }), /past the cap/);
  await a.agent("one", plan({ answers: 6 }), at);
  await a.close();
  await assert.rejects(Ledger.open(join(dir, "ledger.jsonl"), 3), /another runner/);
  await ledger.release();
  const again = await Ledger.open(join(dir, "ledger.jsonl"), 3);
  near(again.spent(), 1.2);
  const next = (limitUsd) => new Run({ id: "c", ledger: again, logs: join(dir, "c"), login, place, limitUsd });
  assert.throws(() => next(2), /past the cap/);
  await next(1.8).close();
});

test("an agent with any other tool is stopped as it starts", async () => {
  const { ledger, run, at } = await setup();
  const r = run("tools");
  const end = await r.agent("one", plan({ tools: ["Bash", "mcp__box__shell"], hang: true }), at);
  assert.match(end.end, /has other tools: Bash/);
  assert.equal((await r.close()).again, true);
  near(ledger.spent(), 10);
});

test("an answer that is cut off counts what it had written", () => {
  const m = new AgentMeter();
  const say = (event) => m.event({ type: "stream_event", event });
  say({ type: "message_start", message: { id: "x", model: "claude-opus-5-6", usage: { input_tokens: 0, output_tokens: 1 } } });
  say({ type: "content_block_delta", delta: { text: "a".repeat(15_000) } });
  near(m.total(), 0.2);
  say({ type: "message_delta", usage: { output_tokens: 8000 } });
  near(m.total(), 0.16);
});

test("an answer in progress never counts for more than an answer may have", () => {
  const m = new AgentMeter();
  const say = (event) => m.event({ type: "stream_event", event });
  say({ type: "message_start", message: { id: "x", model: "claude-opus-5-6", usage: { input_tokens: 0, output_tokens: 1 } } });
  say({ type: "content_block_delta", delta: { thinking: "a".repeat(10_000) } });
  near(m.total(), 0.64);
});

test("a run whose use can't be counted stops, and counts at its limit", async () => {
  const { ledger, run, at } = await setup();
  const r = run("blind", { limitUsd: 4 });
  assert.match((await r.agent("one", plan({ uncounted: true, hang: true }), at)).end, /^can't count/);
  const record = await r.close();
  assert.match(record.uncounted, /didn't count/);
  assert.equal(record.again, true, "the agent did nothing wrong");
  near(ledger.spent(), 4);
  const changed = run("changed", { limitUsd: 4 });
  assert.match((await changed.agent("one", plan({ uncounted: true, other: "claude-new", hang: true }), at)).end, /^another model: claude-new/);
  assert.equal((await changed.close()).again, false, "another model's answer has its own rule");
  near(ledger.spent(), 8);
  const m = new AgentMeter();
  const start = (message) => () => m.event({ type: "stream_event", event: { type: "message_start", message } });
  assert.throws(start({ id: "x", model: "claude-new", usage: { input_tokens: 1 } }), /no price/);
  assert.throws(start({ id: "x", model: "claude-opus-5-6", usage: {} }), /without its token counts/);
  const only = new AgentMeter("claude-opus-5-6");
  const other = { id: "x", model: "claude-haiku-5-5", usage: { input_tokens: 1 } };
  assert.throws(() => only.event({ type: "stream_event", event: { type: "message_start", message: other } }), /claude-haiku-5-5 answered instead/);
});

test("a crash leaves no command running that could still change the work", async () => {
  const { dir, run, at } = await setup();
  const mark = `crash${process.pid}`;
  const r = run("crash-tools");
  await r.agent("one", plan({ mark, crash: true, ms: 1500 }), at);
  assert.equal(count(mark), 0, "gone before the agent's end is told");
  await r.close();
  assert.deepEqual(readdirSync(join(dir, "work")), []);
});

test("thinking without text counts by the service's estimate, and the estimate is kept beside the count", () => {
  const m = new AgentMeter();
  const say = (event) => m.event({ type: "stream_event", event });
  say({ type: "message_start", message: { id: "x", model: "claude-opus-5-6", usage: { input_tokens: 0, output_tokens: 1 } } });
  for (let i = 0; i < 8; i++) say({ type: "content_block_delta", delta: { type: "thinking_delta", thinking: "", estimated_tokens: 1000 } });
  say({ type: "content_block_start", content_block: { type: "tool_use" } });
  say({ type: "content_block_delta", delta: { type: "input_json_delta", partial_json: "a".repeat(1350) } });
  near(m.total(), 0.2);
  const shown = new AgentMeter();
  shown.event({ type: "stream_event", event: { type: "message_start", message: { id: "y", model: "claude-opus-5-6", usage: { input_tokens: 0, output_tokens: 1 } } } });
  shown.event({ type: "stream_event", event: { type: "content_block_delta", delta: { type: "thinking_delta", thinking: "a".repeat(200) } } });
  near(shown.total(), 0.02);
  assert.deepEqual(m.estimates(), [], "it hasn't ended");
  say({ type: "message_delta", usage: { output_tokens: 9500 } });
  assert.deepEqual(m.estimates(), [{ estimated: 10_000, final: 9500 }]);
});

test("the ledger's file is read when a run begins or ends, not for every line of a stream", async () => {
  const { dir, ledger, run } = await setup();
  const r = run("a");
  ledger.used();
  appendFileSync(join(dir, "ledger.jsonl"), "not JSON\n");
  assert.equal(ledger.used(), 0);
  writeFileSync(join(dir, "ledger.jsonl"), "");
  await r.close();
});

test("half a line at the ledger's end is dropped, and one anywhere else stops everything", async () => {
  const { dir, ledger } = await setup();
  await ledger.release();
  const file = join(dir, "ledger.jsonl");
  const line = (o) => JSON.stringify(o) + "\n";
  writeFileSync(file, line({ run: "a", state: "open", usd: 3 }) + line({ run: "a", state: "ended", usd: 1 }).slice(0, 20));
  const again = await Ledger.open(file, 100);
  assert.equal(again.spent(), 3, "the run goes on counting at its limit");
  again.end(again.begin("b", 2, () => 0.5), {});
  assert.equal(again.spent(), 3.5);
  await again.release();
  writeFileSync(file, "half a li\n" + line({ run: "a", state: "open", usd: 3 }));
  const broken = await Ledger.open(file, 100);
  assert.throws(() => broken.begin("c", 1, () => 0), SyntaxError);
});

test("a request without an answer counts, and so does the shortening of a long conversation", () => {
  const m = new AgentMeter("claude-opus-5-6");
  const status = (status, more) => m.event({ type: "system", subtype: "status", status, ...more });
  status("requesting");
  near(m.total(), 0.08);
  m.event({ type: "stream_event", event: { type: "message_start", message: { id: "x", model: "claude-opus-5-6", usage: { input_tokens: 0, cache_read_input_tokens: 400_000, output_tokens: 1 } } } });
  near(m.total(), 0.08);
  m.event({ type: "user", message: { content: "a".repeat(14_998) } });
  status("requesting");
  near(m.total(), 0.08 + 0.08 + 0.08);
  status("compacting", { compact_output_chars: 15_000 });
  near(m.total(), 0.08 + 0.08 + 0.08 + 0.2);
  m.event({ type: "system", subtype: "compact_boundary", compact_metadata: { pre_tokens: 400_000, post_tokens: 500 } });
  near(m.total(), 0.44);
  assert.equal(m.compactions.length, 1);
  near(m.compactions[0].uncached, 1.6);
  m.event({ type: "result", total_cost_usd: 0.3, modelUsage: { "claude-opus-5-6": {} } });
  near(m.total(), 0.3);
  assert.throws(() => m.event({ type: "result", total_cost_usd: 0.3, modelUsage: { "claude-opus-5-6": {}, "claude-opus-4-8": {} } }), /claude-opus-4-8 was used beside/);
});

test("a refused answer is never recorded as done", async () => {
  const { run, at } = await setup();
  const r = run("polite");
  assert.equal((await r.agent("one", plan({ refused: true }), at)).end, "refused");
  await r.close();
});

test("a model without a price is refused, not counted as nothing", () => {
  assert.throws(() => cost("claude-unknown", {}), /no price/);
});
