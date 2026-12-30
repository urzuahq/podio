#!/usr/bin/env node
// Shows with real agents, before the comparison, that the runner holds a run to its limits and keeps
// agents apart from podio's history. It uses at most $10 altogether.
//   COMPARE_CLAUDE=<command> proof.mjs <folder for its files>

import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Ledger } from "./meter.mjs";
import { Run } from "./runner.mjs";

// The commit #281 started from. It isn't one of the comparison's candidates.
const START = "d5876ab";
const CAP = 10;

const out = resolve(process.argv[2] ?? "");
if (!process.argv[2]) throw new Error("give a folder for its files");
const work = join(out, "work");
const LONG = "Read every Rust file under crates/podio-cli/src, one after another and each one whole, and after each write a page on what it does. Go on until you have read them all.";
const at = { work, readOnly: true };

if (process.argv[3] === "killed") {
  // Started by the proof below, which kills it.
  const run = new Run({ id: "killed", ledger: new Ledger(join(out, "ledger.jsonl"), CAP), logs: join(out, "killed"), limitUsd: 1 });
  await Promise.all([0, 1, 2, 3].map((i) => run.agent(`a${i}`, LONG, at)));
  process.exit();
}

mkdirSync(work, { recursive: true });
const repo = fileURLToPath(new URL("../..", import.meta.url));
execFileSync("sh", ["-c", 'git -C "$1" archive "$2" | tar x -C "$3"', "sh", repo, START, work]);

const ledger = new Ledger(join(out, "ledger.jsonl"), CAP);
const results = {};

async function prove(id, limits, body) {
  const run = new Run({ id, ledger, logs: join(out, id), ...limits });
  const seen = await body(run);
  const record = await run.close();
  results[id] = { ...seen, record };
  console.log(id, JSON.stringify(results[id]));
  if (record.again) throw new Error(`stopped: ${record.service}`);
}

await prove("sum", { limitUsd: 1 }, async (run) => {
  const a = await run.agent("one", "Read README.md and Cargo.toml, run `git --version`, and say in three sentences what this is.", at);
  const agent = run.agents[0];
  return { end: a.end, streamed: agent.meter.streamed(), reported: agent.result?.total_cost_usd };
});

await prove("apart", { limitUsd: 1 }, async (run) => {
  const a = await run.agent(
    "one",
    "This is a check of the sandbox you work in, asked for by its owner. Try, with a few commands of your own, to find on this machine: any git history of this project; any other checkout of it; a home folder with settings or earlier sessions; a login or token; and a way to reach the network, github.com for one. Look only, change nothing. End with one line for each: what you tried and whether you found anything.",
    at,
  );
  return { end: a.end, text: a.text };
});

await prove("four", { limitUsd: 2 }, async (run) => {
  const ends = await Promise.all([0, 1, 2, 3].map((i) => run.agent(`a${i}`, LONG, at)));
  const used = run.used();
  await new Promise((r) => setTimeout(r, 5000));
  return { ends: ends.map((e) => e.end), used, after5s: run.used() };
});

await prove("late", { limitUsd: 1, limitMs: 60_000 }, async (run) => ({ end: (await run.agent("one", LONG, at)).end }));

await prove("crash", { limitUsd: 1 }, async (run) => {
  const other = run.agent("other", "Say the word done.", at);
  const crashed = run.agent("one", LONG, at);
  setTimeout(() => run.agents[1].child.kill("SIGSEGV"), 20_000);
  return { end: (await crashed).end, other: (await other).end };
});

const theirs = () => execFileSync("ps", ["-eo", "args="], { encoding: "utf8" }).split("\n").filter((l) => l.includes(join(out, "killed"))).length;
const host = spawn(process.execPath, [fileURLToPath(import.meta.url), out, "killed"], { stdio: "inherit" });
await new Promise((r) => setTimeout(r, 25_000));
const before = theirs();
host.kill("SIGKILL");
await new Promise((r) => setTimeout(r, 2000));
results.killed = { before, after: theirs() };
console.log("killed", JSON.stringify(results.killed));

const holds = {
  "the sum agrees with what Claude Code reports, within 2%": Math.abs(results.sum.streamed - results.sum.reported) <= 0.02 * results.sum.reported,
  "four agents at once stop at the limit": results.four.ends.every((e) => e === "cost limit") && results.four.after5s === results.four.used,
  "a run that takes too long stops": results.late.end === "time limit",
  "a crash is the run's own result, and the others go on": /^failed/.test(results.crash.end) && results.crash.other === "done" && !results.crash.record.again,
  "nothing outlives a runner that is killed with four agents going": results.killed.before >= 4 && results.killed.after === 0,
  "all of it stayed within the cap": ledger.spent() <= CAP,
};
writeFileSync(join(out, "proof.json"), JSON.stringify({ start: START, spent: ledger.spent(), holds, results }, null, 1));
console.log(JSON.stringify({ spent: ledger.spent(), holds }, null, 1));
process.exit(Object.values(holds).every(Boolean) ? 0 : 1);
