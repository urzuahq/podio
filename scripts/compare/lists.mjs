#!/usr/bin/env node
// Writes existing.json for each job named that has none: which existing tests count, by the rule at
// `list` in grade.mjs. A busy machine fails steady tests, so it waits, before every file of the first
// set, until the load is below 20 and 8 GB of memory are free, and before every round of the second set
// for a load below 10. It stops after a job with more than ten unsteady tests: that says more of the
// machine than of the tests. COMPARE_SLOT may name a command that holds a build slot while the command
// after it runs.
//   lists.mjs <pull request>...

import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { jobAt, list, note } from "./grade.mjs";

const SLOT = process.env.COMPARE_SLOT;
const say = (...a) => console.log(new Date().toISOString().slice(11, 19), ...a);
const load = () => Number(readFileSync("/proc/loadavg", "utf8").split(" ")[0]);
const free = () => Number(/MemAvailable:\s+(\d+)/.exec(readFileSync("/proc/meminfo", "utf8"))[1]) / 1048576;

async function below(most) {
  while (free() < 8 || load() >= most) await new Promise((r) => setTimeout(r, 30_000));
}

async function building(build) {
  if (!SLOT) return build();
  const holder = spawn(SLOT, ["sh", "-c", "echo got; cat >/dev/null"], { stdio: ["pipe", "pipe", "inherit"] });
  await new Promise((got, no) => {
    holder.stdout.once("data", got);
    holder.once("error", no);
    holder.once("exit", () => no(new Error("no build slot")));
  });
  try {
    return await build();
  } finally {
    holder.stdin.end();
  }
}

for (const pr of process.argv.slice(2)) {
  if (existsSync(new URL(`jobs/${pr}/existing.json`, import.meta.url))) continue;
  say(pr, "starts");
  const { keep, of, saved, unsteady } = await list(jobAt(pr), { building, before: () => below(20), quiet: () => below(10) });
  note(pr, "existing.json", keep);
  say(`${pr}: ${keep.length} of ${of} count, ${saved.length} by their second set`, JSON.stringify(unsteady));
  if (Object.keys(unsteady).length > 10) throw new Error("more than ten unsteady tests");
}
