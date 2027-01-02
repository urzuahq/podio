#!/usr/bin/env node
// Runs a job's tests on a folder, in the agents' box. Its own two commands show what the tests are worth
// before any agent is graded by them, and write it beside the job:
//   grade.mjs hidden <pull request>     each hidden test fails on the start and passes five times on the merged change
//   grade.mjs existing <pull request>   which of the start's integration tests pass five times on both

import { execFileSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { inBox, jobFolder } from "./sandbox.mjs";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const REPO = fileURLToPath(new URL("../..", import.meta.url));
const TIMES = 5;
const MINUTES = 60_000;

export const jobAt = (pr) => JSON.parse(readFileSync(join(HERE, "jobs", String(pr), "job.json"), "utf8"));

const WHOLE = { keep: 500_000_000 };

async function must(box, script, stdin) {
  const r = await inBox(box, ["bash", "-c", `set -eo pipefail; ${script}`], { ...WHOLE, stdin });
  if (r.code !== 0 || r.dropped) throw new Error(`${script}: ${r.out.slice(-500)}`);
  return r.stdout;
}

const archive = (commit, ...paths) => execFileSync("git", ["-C", REPO, "archive", commit, "--", ...paths], { maxBuffer: 500_000_000 });

// What an agent left is only ever touched from inside the box: a link or a git setting in it could
// otherwise reach this machine's files.

export async function checkout(commit) {
  const work = jobFolder();
  await must({ work }, "tar xm", archive(commit, "."));
  return work;
}

/// A copy without what was built. A file put back with an old date would otherwise leave the agent's
/// own build of it in use.
async function fresh(work) {
  const files = await must({ work, readOnly: true }, "tar c --exclude=./target --exclude=./.git .");
  const copy = jobFolder();
  await must({ work: copy }, "tar xm", files);
  return copy;
}

/// Makes the folder a repository of one commit for the agents, and returns what `change` needs.
export async function begin(work) {
  await must({ work }, "git init -q && git add -A && git commit -qm start");
  return must({ work, readOnly: true }, "tar c .git");
}

/// What was changed since, new files included, whatever the agents did to the repository.
export const change = (work, start) =>
  must({ work, readOnly: true }, "mkdir /tmp/g && tar x -C /tmp/g && export GIT_DIR=/tmp/g/.git GIT_WORK_TREE=/work && git add -A -- . ':!target' && git diff --cached --binary HEAD", start);

/// Puts every integration test back as it was at the start, so that nobody is graded by tests they changed.
const startsTests = (work, job) => must({ work }, "rm -rf crates/*/tests && tar xm", archive(job.start, ":(glob)crates/*/tests/**"));

const cargo = (work, args) => inBox({ work }, ["cargo", "test", ...args], { timeoutMs: 30 * MINUTES, ...WHOLE });

/// The tests that passed by name. A test that printed something of its own has its verdict on a later line.
export function passed(out) {
  const names = new Set();
  let open = null;
  for (const line of out.split("\n")) {
    const begun = /^test (\S+)(?: - should panic)? \.\.\.(.*)$/.exec(line);
    if (begun) open = begun[1];
    if (open && /(^|\s)ok$/.test(begun ? begun[2] : line)) names.add(open);
    if (open && /(^|\s)(ok|FAILED|ignored)$/.test(begun ? begun[2] : line)) open = null;
  }
  return names;
}

/// Every hidden test with whether it passed. One that didn't compile or didn't end hasn't. `printed`
/// gets what the tests printed.
export async function hidden(work, job, printed = () => {}) {
  await startsTests(work, job);
  await must({ work }, "GIT_CEILING_DIRECTORIES=/ git apply -", readFileSync(join(HERE, "jobs", String(job.pr), "hidden.patch")));
  const result = {};
  for (const target of new Set(job.tests.map((t) => t.target))) {
    const r = await cargo(work, ["-p", "podio-cli", "--test", target, "hidden_"]);
    printed(r.out);
    const ok = passed(r.out);
    for (const t of job.tests) if (t.target === target) result[t.name] = ok.has(t.name);
  }
  return result;
}

/// The start's integration tests that passed, as <crate>/<file>/<test>.
export async function existing(work, job) {
  await startsTests(work, job);
  const ok = new Set();
  const files = (await must({ work, readOnly: true }, "ls crates/*/tests/*.rs")).toString().trim().split("\n");
  for (const file of files) {
    const [, crate, , name] = file.split("/");
    const target = name.slice(0, -3);
    const add = (names) => { for (const n of names) ok.add(`${crate}/${target}/${n}`); };
    const run = (args = []) => cargo(work, ["-p", crate, "--test", target, ...args]);
    const r = await run();
    // This file has a harness of its own, which stops at the first failure and prints no verdict for each.
    if (target !== "task_market") { add(passed(r.out)); continue; }
    const source = (await must({ work, readOnly: true }, `cat ${file}`)).toString();
    const names = [...source.matchAll(/^ {8}\(\s*"(\w+)",\s*\w+,?\s*\),/gm)].map((m) => m[1]);
    if (r.code === 0) { add(names); continue; }
    if (!/^test \w+ \.\.\./m.test(r.out)) continue;
    for (const n of names) if ((await run([n])).code === 0) add([n]);
  }
  return ok;
}

/// Grades what a run left: hidden tests passed, less one for each existing test it broke.
export async function grade(work, job, printed) {
  const counts = JSON.parse(readFileSync(join(HERE, "jobs", String(job.pr), "existing.json"), "utf8"));
  const copy = await fresh(work);
  try {
    const ran = await hidden(copy, job, printed);
    const still = await existing(copy, job);
    const broken = counts.filter((t) => !still.has(t));
    const ok = Object.values(ran).filter(Boolean).length;
    return { score: Math.max(0, ok - broken.length), passed: ok, of: job.tests.length, broken, hidden: ran };
  } finally {
    rmSync(copy, { recursive: true, force: true });
  }
}

async function main([what, pr]) {
  const job = jobAt(pr);
  const note = (name, value) => writeFileSync(join(HERE, "jobs", pr, name), JSON.stringify(value, null, 2) + "\n");
  const [start, merged] = [await checkout(job.start), await checkout(job.merged)];
  try {
    if (what === "hidden") {
      const before = await hidden(start, job);
      const after = [];
      for (let i = 0; i < TIMES; i++) {
        after.push(await hidden(merged, job, (out) => { if (/FAILED|^error/m.test(out)) console.log(out.slice(-6000)); }));
      }
      const tests = job.tests.map(({ name }) => ({ name, start: before[name] ? "passed" : "failed", merged: `${after.filter((a) => a[name]).length} of ${TIMES}` }));
      note("proof.json", tests);
      const bad = tests.filter((t) => t.start !== "failed" || t.merged !== `${TIMES} of ${TIMES}`);
      console.log(`${pr}: ${tests.length - bad.length} of ${tests.length} hold`, bad);
      process.exitCode = bad.length ? 1 : 0;
    } else if (what === "existing") {
      const runs = [];
      for (const work of [start, merged]) for (let i = 0; i < TIMES; i++) runs.push(await existing(work, job));
      const all = [...new Set(runs.flatMap((r) => [...r]))].sort();
      const keep = all.filter((t) => runs.every((r) => r.has(t)));
      note("existing.json", keep);
      console.log(`${pr}: ${keep.length} of ${all.length} pass every time`, all.filter((t) => !keep.includes(t)));
    } else throw new Error("say hidden or existing");
  } finally {
    for (const w of [start, merged]) rmSync(w, { recursive: true, force: true });
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main(process.argv.slice(2));
