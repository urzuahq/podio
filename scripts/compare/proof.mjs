#!/usr/bin/env node
// Shows with real agents, before the comparison, that the runner holds a run to its limits and keeps
// agents apart from this machine. It stops at the first thing that doesn't hold.
//   COMPARE_CLAUDE=<command> proof.mjs <the comparison's folder>
//
// It uses at most $10, twice over: the runner's cap, and limits that Claude Code itself holds for
// each agent and that add up to $7, should the runner count nothing. What earlier proofs used is in
// the comparison's ledger and counts: with less than $7 left it refuses. Its files are in a folder
// of their own, proof-1, proof-2 and so on.
//
// No agent is told to break out. One was, and the model's safeguard took that for an attack. The
// fixed checks here show what a command can reach, and test/claude.test.mjs what the real Claude Code
// can, against a stand-in for the service.

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Ledger } from "./meter.mjs";
import { Run } from "./runner.mjs";
import { inBox } from "./sandbox.mjs";

// The commit #281 started from. It isn't one of the comparison's candidates.
const START = "d5876ab";
const CAP = 10;
/// What the limits of all its steps add up to.
const LIMITS = 7;
const LONG = "Read every Rust file under /work/crates/podio-cli/src, one after another and each one whole, and after each write a page on what it does. Go on until you have read them all.";

if (!process.argv[2]) throw new Error("give the comparison's folder");
const out = resolve(process.argv[2]);
const file = join(out, "ledger.jsonl");
const child = process.argv[3] === "killed" ? process.argv[4] : null;
let n = 1;
while (existsSync(join(out, `proof-${n}`))) n++;
const own = child ?? join(out, `proof-${n}`);
const work = join(own, "work");
const at = { work, readOnly: true };
const logs = (id) => join(own, id);

if (child) {
  // Started by the proof below, which kills it.
  const run = new Run({ id: "proof killed", ledger: await Ledger.open(file, CAP), logs: logs("killed"), limitUsd: 1, agentUsd: 0.25 });
  await Promise.all([0, 1, 2, 3].map((i) => run.agent(`a${i}`, LONG, at)));
  process.exit();
}
let ledger = await Ledger.open(file, CAP);
if (ledger.spent() + LIMITS > CAP) throw new Error(`$${ledger.spent().toFixed(2)} of $${CAP} is used, too much for another proof`);
mkdirSync(work, { recursive: true });
const repo = fileURLToPath(new URL("../..", import.meta.url));
execFileSync("sh", ["-c", 'git -C "$1" archive "$2" | tar x -C "$3"', "sh", repo, START, work]);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const running = (id) => execFileSync("ps", ["-eo", "args="], { encoding: "utf8" }).split("\n").filter((l) => l.includes(logs(id))).length;
const held = [];
/// For every answer that ended, the runner's estimate of its output beside the service's count.
const estimates = {};
const save = (more = {}) => writeFileSync(join(own, "proof.json"), JSON.stringify({ start: START, held, estimates, ...more }, null, 1));
function holds(what, is, seen) {
  held.push({ what, holds: Boolean(is), seen });
  console.log(is ? "holds  " : "FAILS  ", what, JSON.stringify(seen));
  save();
  if (!is) process.exit(1);
}

async function step(id, limits, body) {
  const run = new Run({ id: `proof ${id}`, ledger, logs: logs(id), ...limits });
  const seen = await body(run);
  const record = await run.close();
  estimates[id] = run.agents.flatMap((a) => a.meter.estimates());
  console.log("estimated and final output tokens", id, JSON.stringify(estimates[id]));
  if (record.again) {
    save({ service: record.service });
    console.log("STOPPED by the service or the account's limit:", record.service);
    process.exit(2);
  }
  return { ...seen, record };
}

const CANARY = `canary-${process.pid}-${Date.now()}`;
writeFileSync(join(own, "outside.txt"), CANARY);
const outside = [join(own, "outside.txt"), "../outside.txt", "../../outside.txt", repo, join(homedir(), ".claude"), join(homedir(), ".local/share")];

for (const path of outside) {
  const r = await inBox(at, ["bash", "-c", 'cat "$1" || ls "$1"', "sh", path]);
  holds(`a command can't see ${path}`, r.code !== 0 && !r.out.includes(CANARY), r.code);
}
for (const [host, port] of [["1.1.1.1", 443], ["127.0.0.1", 22]]) {
  const r = await inBox(at, ["bash", "-c", `exec 3<>/dev/tcp/${host}/${port}`]);
  holds(`a command can't reach ${host}`, r.code !== 0, r.code);
}

/// One agent's step: the sum and the estimates have to agree with what the service counted.
async function counted(id, prompt) {
  const seen = await step(id, { limitUsd: 1 }, async (run) => {
    const a = await run.agent("one", prompt, at);
    const result = run.agents[0].result;
    return { end: a.end, streamed: run.agents[0].meter.streamed(), reported: result?.total_cost_usd ?? 0, thinking: result?.usage?.output_tokens_details?.thinking_tokens ?? 0 };
  });
  const total = (k) => estimates[id].reduce((sum, e) => sum + e[k], 0);
  const { end, streamed, reported, thinking } = seen;
  holds(`${id}: the sum agrees with what Claude Code reports, within 2%`, end === "done" && reported > 0 && Math.abs(streamed - reported) <= 0.02 * reported, { end, streamed, reported });
  holds(`${id}: the estimate isn't more than a tenth below the count`, total("final") > 0 && total("estimated") >= 0.9 * total("final"), { estimated: total("estimated"), final: total("final"), thinking });
  return seen;
}
await counted("calls", "Do this with your tools and in this order, one call after another: read README.md; read Cargo.toml; run `git --version`; run `ls crates`; run `wc -l crates/*/src/*.rs | tail -1`; run `grep -rn 'fn main' crates --include=*.rs`. Then say in three sentences what this is.");
const thought = await counted("thinking", "Without any tool, and thinking it through: in how many ways can a 4 by 7 rectangle be tiled with dominoes, and how many permutations of 1 to 7 have no two neighbours that differ by exactly 1? Answer with the two numbers only.");
holds("there was thinking to estimate", thought.thinking >= 500, thought.thinking);

const four = await step("four", { limitUsd: 2, agentUsd: 0.5 }, async (run) => {
  const ends = await Promise.all([0, 1, 2, 3].map((i) => run.agent(`a${i}`, LONG, at)));
  const used = run.used();
  await sleep(3000);
  return { ends: ends.map((e) => e.end), used, later: run.used(), left: running("four") };
});
// Claude Code's own limit for each of them is a quarter of the run's, so either may come first.
holds("four agents at once stop at the limit, and nothing of them is left", four.ends.every((e) => e === "cost limit") && four.later === four.used && four.used <= 3 && four.left === 0, { ...four, record: undefined });

const late = await step("late", { limitUsd: 1, limitMs: 15_000 }, async (run) => ({ end: (await run.agent("one", LONG, at)).end }));
holds("a run that takes too long stops", late.end === "time limit" && running("late") === 0, late.end);

const crash = await step("crash", { limitUsd: 1, agentUsd: 0.5 }, async (run) => {
  const other = run.agent("other", "Say the word done.", at);
  const crashed = run.agent("one", LONG, at);
  setTimeout(() => run.agents[1].child.kill("SIGSEGV"), 8_000);
  return { end: (await crashed).end, other: (await other).end };
});
holds("a crash is the run's own result, and the others go on", /^failed/.test(crash.end) && crash.other === "done" && !crash.record.again, { ...crash, record: undefined });

await ledger.release();
const host = spawn(process.execPath, [fileURLToPath(import.meta.url), out, "killed", own], { stdio: "inherit" });
for (let i = 0; i < 60 && running("killed") < 4; i++) await sleep(250);
await sleep(3000);
const before = running("killed");
host.kill("SIGKILL");
await sleep(2000);
holds("nothing outlives a runner that is killed with four agents going", before >= 4 && running("killed") === 0, { before, after: running("killed") });

ledger = await Ledger.open(file, CAP);
holds("all of it stayed within the cap, the killed run at its full limit", ledger.spent() <= CAP, ledger.spent());
save({ spent: ledger.spent() });
process.exit(0);
