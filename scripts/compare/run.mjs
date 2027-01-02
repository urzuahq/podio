#!/usr/bin/env node
// Plays runs of the comparison, at most two at a time, and grades each:
//   COMPARE_CLAUDE=<command> run.mjs <the comparison's folder> <cap in dollars> <pull request>:<alone|plan>:<number>…
// Each run's files are in a folder of its name; one that has a result isn't played again. The folder
// also holds `claude-program`, the one version of Claude Code that arms/claude.json names.

import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { begin, change, checkout, grade, jobAt } from "./grade.mjs";
import { Ledger } from "./meter.mjs";
import { Run } from "./runner.mjs";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const ROUNDS = 2;

/// Puts values in a text once: what looks like a place inside a value stays as it is.
export const fill = (text, values) => text.replace(/\{\{(\w+)\}\}/g, (_, name) => values[name]);

const words = (r) => r.text.trim() || `(There is no report: this agent ended without one, ${r.end}.)`;

/// One arm's agents from first to last. `diff` gives the change as it stands.
export async function play(run, arm, texts, { brief, work, diff }) {
  const ask = (name, text, values, readOnly) => run.agent(name, fill(texts[text], { brief, ...values }), { work, readOnly });
  if (arm === "alone") return void (await ask("alone", "alone", {}, false));
  const [where, cases] = await Promise.all([ask("where", "where", {}, true), ask("cases", "cases", {}, true)]);
  const built = await ask("build", "build", { where: words(where), cases: words(cases) }, false);
  if (built.end === "refused") return;
  for (let i = 1; i <= ROUNDS && !run.stopped; i++) {
    const review = await ask(`review-${i}`, "review", { change: await diff() }, true);
    if (review.text.trim() === "NONE") return;
    await ask(`fix-${i}`, "fix", { faults: words(review) }, false);
  }
}

/// The folder of a run's next try, or null when one of its tries has a result.
export function place(out, name) {
  const first = join(out, name.replaceAll(":", "-"));
  let own = first;
  for (let i = 2; existsSync(own); i++) {
    if (existsSync(join(own, "result.json"))) return null;
    own = `${first}-again-${i}`;
  }
  return own;
}

async function one(name, { out, ledger, program }) {
  const [pr, arm, n] = name.split(":");
  const job = jobAt(pr);
  const read = (...p) => readFileSync(join(HERE, ...p), "utf8");
  const texts = Object.fromEntries((arm === "alone" ? ["alone"] : ["where", "cases", "build", "review", "fix"]).map((t) => [t, read("arms", `${t}.md`)]));
  const brief = read("jobs", pr, "brief.md").trim();
  const own = place(out, name);
  if (!own) return console.log(`${name}: has a result`);
  const work = await checkout(job.start);
  try {
    const start = await begin(work);
    const run = new Run({ id: name, ledger, logs: own, program });
    const diff = async () => (await change(work, start)).toString();
    let fault = null;
    let record;
    try {
      await play(run, arm, texts, { brief, work, diff });
    } catch (e) {
      fault = e;
      run.fault(String(e.message ?? e));
    } finally {
      record = await run.close();
    }
    const patch = await change(work, start);
    writeFileSync(join(own, "change.patch"), patch);
    // Written before grading too: what was paid for is on record even if the grader fails.
    const result = { name, ...record, grade: null };
    const note = () => writeFileSync(join(own, record.again ? "partial.json" : "result.json"), JSON.stringify(result, null, 2) + "\n");
    note();
    if (!record.again) {
      try {
        result.grade = await grade(patch, job, (out) => appendFileSync(join(own, "hidden.txt"), out));
      } catch (e) {
        result.ungraded = String(e.message ?? e);
      }
      note();
    }
    const usd = record.agents.reduce((s, a) => s + a.usd, 0).toFixed(2);
    console.log(`${name}: ${record.end}, $${usd}, ${Math.round(record.ms / 60_000)} min, ${result.grade ? `${result.grade.score} of ${result.grade.of}` : result.ungraded ? `not graded: ${result.ungraded}` : `to start again: ${record.service ?? fault ?? record.end}`}`);
    return !record.again;
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

async function main([folder, cap, ...names]) {
  if (!folder || !(Number(cap) > 0) || !names.length) throw new Error("give the folder, the cap and the runs");
  const unlisted = [...new Set(names.map((n) => n.split(":")[0]))].filter((pr) => !existsSync(join(HERE, "jobs", pr, "existing.json")));
  if (unlisted.length) throw new Error(`no existing.json yet for ${unlisted.join(", ")}: nothing could be graded`);
  const out = resolve(folder);
  mkdirSync(out, { recursive: true });
  const program = join(out, "claude-program");
  const frozen = JSON.parse(readFileSync(join(HERE, "arms/claude.json"), "utf8"));
  if (createHash("sha256").update(readFileSync(program)).digest("hex") !== frozen.sha256) throw new Error(`${program} isn't Claude Code ${frozen.version}`);
  const ledger = await Ledger.open(join(out, "ledger.jsonl"), Number(cap));
  // One that has to start again was stopped by the service, the account or this machine, and so would the next be.
  let go = true;
  const next = async () => {
    while (go && names.length) if ((await one(names.shift(), { out, ledger, program })) === false) go = false;
  };
  await Promise.all([next(), next()]);
  if (names.length) console.log(`not started: ${names.join(" ")}`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main(process.argv.slice(2));
