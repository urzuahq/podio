import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { AgentMeter, cost, Ledger } from "../meter.mjs";
import { Run } from "../runner.mjs";

const claude = fileURLToPath(new URL("./fake-claude.mjs", import.meta.url));

function setup(cap = 100) {
  const dir = mkdtempSync(join(tmpdir(), "compare-test-"));
  const ledger = new Ledger(join(dir, "ledger.jsonl"), cap);
  const run = (id, more = {}) => new Run({ id, ledger, logs: join(dir, id), claude, ...more });
  return { dir, ledger, run, at: { work: dir } };
}
const near = (a, b) => assert.ok(Math.abs(a - b) < 0.0001, `${a} is not ${b}`);
const plan = JSON.stringify;
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
async function gone(pid) {
  for (let i = 0; i < 60 && alive(pid); i++) await new Promise((r) => setTimeout(r, 100));
  return !alive(pid);
}

test("an agent's use is what Claude Code reports, its own small calls included", async () => {
  const { ledger, run, at } = setup();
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
  const { dir, run, at } = setup();
  const r = run("four", { limitUsd: 2 });
  const pids = [0, 1, 2, 3].map((i) => join(dir, `pid${i}`));
  const ends = await Promise.all(pids.map((pidfile, i) => r.agent(`a${i}`, plan({ answers: 500, ms: 30, pidfile, deaf: i === 3 }), at)));
  assert.deepEqual(ends.map((e) => e.end), Array(4).fill("cost limit"));
  // Each of the four can have an answer or two on its way when the sum is reached.
  assert.ok(r.used() >= 2 && r.used() <= 3, String(r.used()));
  for (const p of pids) assert.ok(await gone(Number(readFileSync(p, "utf8"))), "still running");
  const used = r.used();
  await new Promise((ok) => setTimeout(ok, 300));
  assert.equal(r.used(), used, "nothing is used after the stop");
  assert.equal((await r.agent("late", "{}", at)).end, "cost limit", "none starts after the stop");
  assert.equal((await r.close()).again, false, "the run's own limit never lets it start again");
});

test("a run that takes too long is stopped, and counts what it used", async () => {
  const { ledger, run, at } = setup();
  const r = run("slow", { limitMs: 800 });
  assert.equal((await r.agent("one", plan({ hang: true }), at)).end, "time limit");
  const record = await r.close();
  assert.deepEqual([record.end, record.again], ["time limit", false]);
  near(ledger.spent(), 0.2);
});

test("a crash is the run's result; an outage or the account's limit lets it start again", async () => {
  const { ledger, run, at } = setup();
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

test("the cap holds everything: no run starts that could pass it, also after a restart", async () => {
  const { dir, run, at } = setup(3);
  const a = run("a", { limitUsd: 2 });
  assert.throws(() => run("b", { limitUsd: 2 }), /past the cap/);
  await a.agent("one", plan({ answers: 6 }), at);
  await a.close();
  const again = new Ledger(join(dir, "ledger.jsonl"), 3);
  near(again.spent(), 1.2);
  const next = (limitUsd) => new Run({ id: "c", ledger: again, logs: join(dir, "c"), claude, limitUsd });
  assert.throws(() => next(2), /past the cap/);
  await next(1.8).close();
});

test("an agent with any other tool is stopped as it starts", async () => {
  const { run, at } = setup();
  const r = run("tools");
  const end = await r.agent("one", plan({ tools: ["Bash", "mcp__box__shell"], hang: true }), at);
  assert.match(end.end, /has other tools: Bash/);
  await r.close();
});

test("an answer that is cut off counts what it had written", () => {
  const m = new AgentMeter();
  const say = (event) => m.event({ type: "stream_event", event });
  say({ type: "message_start", message: { id: "x", model: "claude-opus-5-6", usage: { output_tokens: 1 } } });
  say({ type: "content_block_delta", delta: { text: "a".repeat(30_000) } });
  near(m.total(), 0.2);
  say({ type: "message_delta", usage: { output_tokens: 8000 } });
  near(m.total(), 0.16);
});

test("a model without a price is refused, not counted as nothing", () => {
  assert.throws(() => cost("claude-unknown", {}), /no price/);
});
