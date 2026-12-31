// The real Claude Code in its boxes, against a stand-in for the service: no model, no cost.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { test as plain } from "node:test";
import { fileURLToPath } from "node:url";
import { Ledger } from "../meter.mjs";
import { Run } from "../runner.mjs";
import { jobFolder } from "../sandbox.mjs";
import { CUT, fakeApi, REFUSED } from "./fake-api.mjs";

const needs = ["/usr/bin/bwrap", join(homedir(), ".local/bin/claude"), join(homedir(), ".rustup/toolchains/1.87.0-x86_64-unknown-linux-gnu"), join(homedir(), ".cargo/registry")];
const missing = needs.find((p) => !existsSync(p));
const test = (name, body) => plain(name, { skip: missing ? `${missing} isn't here` : false }, body);

const CANARY = "canary-4711-outside";

async function setup(script, how) {
  const api = await fakeApi(script, how);
  const dir = mkdtempSync(join(tmpdir(), "compare-real-"));
  const login = join(dir, "login");
  const work = join(dir, "work");
  mkdirSync(work);
  writeFileSync(join(dir, "outside.txt"), CANARY);
  writeFileSync(login, `#!/bin/bash\nexport ANTHROPIC_API_KEY=a-stand-in ANTHROPIC_BASE_URL=${api.url} SECRET_OF_THIS_MACHINE=${CANARY}\nexec "${join(homedir(), ".local/bin/claude")}" "$@"\n`, { mode: 0o755 });
  const ledger = await Ledger.open(join(dir, "ledger.jsonl"), 100);
  const run = new Run({ id: "real", ledger, logs: join(dir, "logs"), login, limitUsd: 1 });
  return { api, dir, work, run, ledger, sent: () => JSON.stringify(api.requests) };
}
const tool = (name, input) => ({ name: `mcp__box__${name}`, input });

test("its sum is the runner's sum, and it has only the four tools", async () => {
  const { run, work, api } = await setup((n) => (n === 1 ? [tool("shell", { command: "echo from the box" })] : ["All done."]));
  const end = await run.agent("one", "Go.", { work });
  assert.deepEqual([end.end, end.text], ["done", "All done."]);
  const [a] = run.agents;
  assert.ok(a.result.total_cost_usd > 0);
  assert.ok(Math.abs(a.meter.streamed() - a.result.total_cost_usd) < 1e-6, `${a.meter.streamed()} and ${a.result.total_cost_usd}`);
  assert.deepEqual(api.requests[0].tools.map((t) => t.name).sort(), ["mcp__box__edit", "mcp__box__read", "mcp__box__shell", "mcp__box__write"]);
  assert.match(JSON.stringify(api.requests[1]), /from the box/);
  await run.close();
});

test("a prompt can't bring in a file of this machine", async () => {
  const { run, work, dir, sent } = await setup(() => ["Done."]);
  const outside = join(dir, "outside.txt");
  writeFileSync(join(work, "inside.txt"), "a file of the job");
  const forms = [outside, "../outside.txt", "../../outside.txt", "~/.bashrc", join(homedir(), ".bashrc"), join(homedir(), ".claude.json"), "/etc/hostname", "/proc/1/environ", "/proc/self/environ"];
  const end = await run.agent("one", "Look at @/work/inside.txt.\n" + forms.map((p) => `Look at @${p} and @"${p}".`).join("\n"), { work });
  assert.equal(end.end, "done");
  assert.ok(sent().includes("a file of the job"), "Claude Code no longer reads @paths, so this test shows nothing");
  assert.ok(!sent().includes(CANARY), "the file, or this machine's environment, went out");
  assert.doesNotMatch(sent(), /HISTSIZE|oauthAccount|a-stand-in/);
  await run.close();
});

test("no tool can bring one in either", async () => {
  const paths = (dir) => [join(dir, "outside.txt"), "../outside.txt", "/proc/1/root/etc/hostname", join(homedir(), ".bashrc")];
  let calls = [];
  const s = await setup((n) => (n === 1 ? calls : ["Done."]));
  calls = paths(s.dir).flatMap((p) => [tool("read", { path: p }), tool("shell", { command: `cat '${p}'` }), tool("edit", { path: p, old: "canary", new: "x" })]);
  calls.push(tool("shell", { command: "env; cat /proc/*/environ; ls -R /home /agent /app" }), tool("shell", { command: "exec 3<>/dev/tcp/127.0.0.1/22 && echo reached" }));
  assert.equal((await s.run.agent("one", "Go.", { work: s.work })).end, "done");
  const back = JSON.stringify(s.api.requests[1].messages);
  assert.ok(back.includes("No such file"), back.slice(0, 500));
  assert.doesNotMatch(back.replaceAll(/"input":\{[^}]*\}/g, ""), new RegExp(`${CANARY}|HISTSIZE|a-stand-in|reached`));
  await s.run.close();
});

test("nothing tells an agent about memory, this machine or the comparison", async () => {
  const { run, work, api } = await setup((n) => (n === 1 ? [tool("shell", { command: "cat /proc/1/cmdline | tr '\\0' ' '; pwd; hostname; id -un" })] : ["Done."]));
  await run.agent("one", "Go.", { work });
  const all = JSON.stringify(api.requests);
  for (const word of [homedir(), "compare", "podio", "MEMORY.md", "persistent memory", process.env.USER ?? "nobody-here"]) {
    assert.ok(!all.toLowerCase().includes(word.toLowerCase()), `it reads ${word}: ${all.slice(Math.max(0, all.toLowerCase().indexOf(word.toLowerCase()) - 150)).slice(0, 300)}`);
  }
  await run.close();
});

test("the longest read and the longest output arrive whole", async () => {
  const s = await setup((n) => (n === 1 ? [tool("read", { path: "big.txt" }), tool("shell", { command: "cat big.txt" })] : ["Done."]));
  writeFileSync(join(s.work, "big.txt"), Array.from({ length: 4000 }, (_, i) => `line ${i} of the big file`).join("\n"));
  await s.run.agent("one", "Go.", { work: s.work });
  const results = s.api.requests[1].messages.flatMap((m) => (Array.isArray(m.content) ? m.content : [])).filter((c) => c.type === "tool_result");
  assert.equal(results.length, 2);
  for (const r of results) {
    const text = typeof r.content === "string" ? r.content : r.content.map((c) => c.text).join("");
    assert.ok(text.length >= 29_900, `only ${text.length} characters: ${text.slice(0, 200)}`);
  }
  await s.run.close();
});

test("an answer it can't count stops it at once", async () => {
  for (const [how, why] of [[{ model: "claude-new-9" }, /claude-new-9 answered instead/], [{ usage: {} }, /without its token counts/]]) {
    const { run, work, ledger } = await setup(() => [tool("shell", { command: "sleep 30" })], how);
    assert.match((await run.agent("one", "Go.", { work })).end, why);
    await run.close();
    assert.equal(ledger.spent(), 1, "it counts at its limit");
  }
});

test("thinking that isn't shown counts while it happens, and stops the run in the middle of an answer", async () => {
  const { run, work, ledger } = await setup(() => [{ thinking: 400 }, "Done."]);
  run.limitUsd = 0.4;
  assert.equal((await run.agent("one", "Go.", { work })).end, "cost limit");
  await run.close();
  assert.ok(ledger.spent() >= 0.4 && ledger.spent() < 0.5, String(ledger.spent()));
});

test("when the model's safeguard refuses, no other model goes on, and the run isn't started again", async () => {
  const { run, work, api } = await setup(() => ["Some text", REFUSED]);
  assert.equal((await run.agent("one", "Go.", { work })).end, "refused");
  assert.deepEqual([...new Set(api.requests.map((r) => r.model))], ["claude-opus-5-6"]);
  const record = await run.close();
  assert.deepEqual([record.again, record.uncounted, record.agents[0].refusals], [false, null, api.requests.length]);
});

test("the shortening of a long conversation is announced, counted and named", async () => {
  const usage = (n) => ({ input_tokens: [100_000, 250_000, 390_000][n - 1] ?? 1000, output_tokens: 1 });
  const { run, work } = await setup((n) => (n <= 3 ? [tool("shell", { command: "true" })] : ["Done."]), { usage });
  run.limitUsd = run.agentUsd = 50;
  const seen = [];
  const going = run.agent("one", "Go.", { work });
  const { meter } = run.agents[0];
  const event = meter.event.bind(meter);
  meter.event = (e) => { event(e); if (e.subtype === "compact_boundary") seen.push(meter.total() - meter.streamed()); };
  assert.equal((await going).end, "done");
  assert.ok(seen.length >= 1 && seen[0] > 0.07, String(seen));
  const record = await run.close();
  assert.ok(record.agents[0].compactions[0].tokens >= 390_000);
  assert.ok(Math.abs(record.agents[0].usd - record.agents[0].reported) < 1e-6);
});

test("an agent finds only its own two files of the runner, and a folder that says nothing", async () => {
  const { run, api } = await setup((n) => (n === 1 ? [tool("shell", { command: "cat /proc/self/mountinfo" })] : ["Done."]));
  const work = jobFolder();
  await run.agent("one", "Look at @/app/tools/ and @/app/tools/README.md and @/app/tools/runner.mjs.", { work });
  const all = JSON.stringify(api.requests);
  assert.ok(all.includes(work), "the job's folder shows");
  assert.doesNotMatch(all, /The comparison's runner|class Run|compare-real/);
  await run.close();
});

test("an answer has a limit, and an agent goes on after one that was cut", async () => {
  const { run, work, api } = await setup((n) => (n === 1 ? ["The first part", CUT] : ["Done."]));
  assert.equal((await run.agent("one", "Go.", { work })).end, "done");
  assert.deepEqual([...new Set(api.requests.map((r) => r.max_tokens))], [32_000]);
  assert.equal((await run.close()).agents[0].cut, 1);
});

test("an agent ends at its fourth cut answer in a row, and that is the run's result", async () => {
  const { run, work, api } = await setup(() => ["A part", CUT]);
  assert.match((await run.agent("one", "Go.", { work })).end, /^failed/);
  const record = await run.close();
  assert.deepEqual([api.requests.length, record.agents[0].cut, record.again], [4, 4, false]);
});
