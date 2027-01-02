#!/usr/bin/env node
// Runs a job's tests on a folder, in the agents' box. Its own two commands show what the tests are worth
// before any agent is graded by them, and write it beside the job:
//   grade.mjs hidden <pull request>     each hidden test fails on the start and passes five times on the merged change
//   grade.mjs existing <pull request>   which of the start's integration tests pass on both, by the rule at `list`
//   grade.mjs again <a run's folder>    grades a run from its change.patch when that failed after it was played

import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

/// Makes the folder a repository of one commit for the agents, and returns what `change` needs.
export async function begin(work) {
  await must({ work }, "git init -q && git add -Af && git commit -qm start");
  return must({ work, readOnly: true }, "tar c .git");
}

/// What was changed since, new files included, whatever the agents did to the repository.
export const change = (work, start) =>
  must({ work, readOnly: true }, "mkdir /tmp/g && tar x -C /tmp/g && export GIT_DIR=/tmp/g/.git GIT_WORK_TREE=/work && git add -A -- . ':!target' && git diff --cached --binary HEAD", start);

const testFiles = (job) => startsFiles(job).filter((f) => /^crates\/[^/]+\/tests\/[^/]+\.rs$/.test(f));
const patchOf = (job) => readFileSync(join(HERE, "jobs", String(job.pr), "hidden.patch"));
const apply = (work, patch) => must({ work }, "GIT_CEILING_DIRECTORIES=/ git apply --allow-empty -", patch);
const startsFiles = (job) => execFileSync("git", ["-C", REPO, "ls-tree", "-rz", "--name-only", job.start], { encoding: "utf8" })
  .split("\0").filter((f) => /^(crates\/[^/]+\/tests|\.cargo)\//.test(f));

/// Puts every integration test back as it was at the start, so that nobody is graded by tests they
/// changed, and cargo's settings, which could make tests skip themselves. Test files of the agent's
/// own stay: its Cargo.toml may name them, and cargo refuses to build without them.
export async function startsTests(work, job) {
  const files = startsFiles(job);
  const added = [...patchOf(job).toString().matchAll(/^\+\+\+ b\/(.+)$/gm)].map((m) => m[1]);
  await must({ work }, "xargs -0 rm -rf --", [".cargo", ...files, ...added].join("\0"));
  await must({ work }, "tar xm", archive(job.start, ...files));
}

const cargo = (work, args, env = []) => inBox({ work }, ["env", ...env, "cargo", "test", ...args], { timeoutMs: 30 * MINUTES, ...WHOLE });
/// The existing tests always run this many at a time, for the lists and for every grade.
const SIX = ["RUST_TEST_THREADS=6"];
const ownHarness = (target) => target === "task_market";

/// The tests that passed by name, from cargo's standard output alone: what a test's own programs say
/// on the other stream can land on the line of a verdict. A test that printed something of its own has its verdict on a later line.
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
  await apply(work, patchOf(job));
  const result = {};
  for (const target of new Set(job.tests.map((t) => t.target))) {
    const r = await cargo(work, ["-p", "podio-cli", "--test", target, "hidden_"]);
    printed(r.out);
    const ok = passed(r.stdout.toString());
    for (const t of job.tests) if (t.target === target) result[t.name] = ok.has(t.name);
  }
  return result;
}

/// The start's integration tests that passed, as <crate>/<file>/<test>. They have to be in place.
/// `before` is awaited ahead of every file.
async function existing(work, job, before = () => {}) {
  const ok = new Set();
  for (const file of testFiles(job)) {
    const [, crate, , name] = file.split("/");
    const target = name.slice(0, -3);
    const add = (names) => { for (const n of names) ok.add(`${crate}/${target}/${n}`); };
    const run = (args = []) => cargo(work, ["-p", crate, "--test", target, ...args], SIX);
    await before();
    const r = await run();
    // This file has a harness of its own, which stops at the first failure and prints no verdict for each.
    if (!ownHarness(target)) { add(passed(r.stdout.toString())); continue; }
    const source = (await must({ work, readOnly: true }, `cat ${file}`)).toString();
    const names = [...source.matchAll(/^ {8}\(\s*"(\w+)",\s*\w+,?\s*\),/gm)].map((m) => m[1]);
    if (r.code === 0) { add(names); continue; }
    if (!/^test \w+ \.\.\./m.test(r.stdout.toString())) continue;
    for (const n of names) if ((await run([n])).code === 0) add([n]);
  }
  return ok;
}

/// Which of these tests pass when nothing but them runs.
async function named(work, tests) {
  const ok = new Set();
  const files = Map.groupBy(tests, (t) => t.split("/").slice(0, 2).join("/"));
  for (const [file, all] of files) {
    const [crate, target] = file.split("/");
    const names = all.map((t) => t.slice(file.length + 1));
    const run = (args) => cargo(work, ["-p", crate, "--test", target, ...args], SIX);
    if (ownHarness(target)) {
      for (const n of names) if ((await run([n])).code === 0) ok.add(`${file}/${n}`);
    } else for (const n of passed((await run(["--", "--exact", ...names])).stdout.toString())) ok.add(`${file}/${n}`);
  }
  return ok;
}

/// The existing tests that count for a job. A test counts when it passes five times out of five on
/// the start and on the merged change. One that fails at least once in those ten gets a second set,
/// five times on each with only such tests running, and counts when all ten of those pass: a busy
/// machine can fail a steady test. What a job leaves out never counts.
/// `building` runs what it is given when the machine may build; `before` and `quiet` are awaited
/// ahead of every file of the first set and every round of the second.
export async function list(job, { building = (f) => f(), before, quiet = () => {} } = {}) {
  const sides = [await checkout(job.start), await checkout(job.merged)];
  try {
    const first = [];
    for (const work of sides) {
      await startsTests(work, job);
      await building(async () => {
        for (const crate of new Set(testFiles(job).map((f) => f.split("/")[1]))) {
          const built = await cargo(work, ["-p", crate, "--tests", "--no-run"]);
          if (built.code !== 0) throw new Error(built.out.slice(-2000));
        }
      });
      for (let i = 0; i < TIMES; i++) first.push(await existing(work, job, before));
    }
    const all = [...new Set(first.flatMap((r) => [...r]))].sort();
    const out = Object.keys(job.leftOut ?? {});
    const unknown = out.filter((t) => !all.includes(t));
    if (unknown.length) throw new Error(`job.json leaves out what doesn't exist: ${unknown.join(", ")}`);
    const able = all.filter((t) => !out.includes(t));
    const unsteady = able.filter((t) => !first.every((r) => r.has(t)));
    const second = [];
    for (const work of sides) {
      for (let i = 0; i < TIMES && unsteady.length; i++) {
        await quiet();
        second.push(await named(work, unsteady));
      }
    }
    const saved = unsteady.filter((t) => second.every((r) => r.has(t)));
    const fails = (t) => [first.slice(0, TIMES), first.slice(TIMES), second.slice(0, TIMES), second.slice(TIMES)].map((rs) => rs.filter((r) => !r.has(t)).length);
    return {
      keep: able.filter((t) => !unsteady.includes(t) || saved.includes(t)),
      of: all.length,
      saved,
      // For each, the failures of five: on the start and on the merged change, then the second set's.
      unsteady: Object.fromEntries(unsteady.map((t) => [t, fails(t)])),
    };
  } finally {
    for (const w of sides) rmSync(w, { recursive: true, force: true });
  }
}

/// Grades a run's change: hidden tests passed, less one for each existing test it broke. An existing
/// test is broken when it fails among the others and again on its own.
export async function grade(patch, job, printed) {
  const counts = JSON.parse(readFileSync(join(HERE, "jobs", String(job.pr), "existing.json"), "utf8"));
  const work = await checkout(job.start);
  try {
    await apply(work, patch);
    const ran = await hidden(work, job, printed);
    await startsTests(work, job);
    const still = await existing(work, job);
    const failed = counts.filter((t) => !still.has(t));
    const alone = await named(work, failed);
    const broken = failed.filter((t) => !alone.has(t));
    const ok = Object.values(ran).filter(Boolean).length;
    return { score: Math.max(0, ok - broken.length), passed: ok, of: job.tests.length, broken, hidden: ran };
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

async function again(folder) {
  const file = join(folder, "result.json");
  const result = JSON.parse(readFileSync(file, "utf8"));
  if (result.grade) throw new Error(`${result.name} has its grade`);
  result.grade = await grade(readFileSync(join(folder, "change.patch")), jobAt(result.name.split(":")[0]), (out) => appendFileSync(join(folder, "hidden.txt"), out));
  writeFileSync(file, JSON.stringify(result, null, 2) + "\n");
  console.log(`${result.name}: ${result.grade.score} of ${result.grade.of}`);
}

export const note = (pr, name, value) => writeFileSync(join(HERE, "jobs", String(pr), name), JSON.stringify(value, null, 2) + "\n");

async function main([what, pr]) {
  if (what === "again") return again(pr);
  const job = jobAt(pr);
  if (what === "existing") {
    const { keep, of, unsteady, saved } = await list(job);
    note(pr, "existing.json", keep);
    return console.log(`${pr}: ${keep.length} of ${of} count, ${saved.length} by their second set`, unsteady);
  }
  const [start, merged] = [await checkout(job.start), await checkout(job.merged)];
  try {
    if (what === "hidden") {
      const before = await hidden(start, job);
      const after = [];
      for (let i = 0; i < TIMES; i++) {
        after.push(await hidden(merged, job, (out) => { if (/FAILED|^error/m.test(out)) console.log(out.slice(-6000)); }));
      }
      const tests = job.tests.map(({ name }) => ({ name, start: before[name] ? "passed" : "failed", merged: `${after.filter((a) => a[name]).length} of ${TIMES}` }));
      note(pr, "proof.json", tests);
      const bad = tests.filter((t) => t.start !== "failed" || t.merged !== `${TIMES} of ${TIMES}`);
      console.log(`${pr}: ${tests.length - bad.length} of ${tests.length} hold`, bad);
      process.exitCode = bad.length ? 1 : 0;
    } else throw new Error("say hidden or existing");
  } finally {
    for (const w of [start, merged]) rmSync(w, { recursive: true, force: true });
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main(process.argv.slice(2));
