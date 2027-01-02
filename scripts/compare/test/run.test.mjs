import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { begin, change, checkout, jobAt, passed, startsTests } from "../grade.mjs";
import { fill, place, play } from "../run.mjs";
import { jobFolder } from "../sandbox.mjs";

const at = (p) => new URL(`../${p}`, import.meta.url);
const texts = Object.fromEntries(readdirSync(at("arms")).map((f) => [f.slice(0, -3), readFileSync(at(`arms/${f}`), "utf8")]));

async function played(arm, says = {}) {
  const asked = [];
  const run = {
    stopped: null,
    agent: async (name, prompt, { readOnly }) => {
      asked.push({ name, prompt, readOnly });
      return { name, end: "done", text: `report of ${name}`, ...says[name] };
    },
  };
  await play(run, arm, texts, { brief: "THE BRIEF", work: "/nowhere", diff: async () => "THE CHANGE" });
  return asked;
}

test("the plan runs its steps, its reviews at most twice, and hands each report on", async () => {
  const asked = await played("plan");
  assert.deepEqual(asked.map((a) => a.name), ["where", "cases", "build", "review-1", "fix-1", "review-2", "fix-2"]);
  assert.deepEqual(asked.filter((a) => a.readOnly).map((a) => a.name), ["where", "cases", "review-1", "review-2"]);
  for (const a of asked) assert.ok(a.prompt.includes("THE BRIEF") && !a.prompt.includes("{{"), a.name);
  assert.ok(asked[2].prompt.includes("report of where") && asked[2].prompt.includes("report of cases"));
  assert.ok(asked[3].prompt.includes("THE CHANGE"));
  assert.ok(asked[6].prompt.includes("report of review-2") && !asked[6].prompt.includes("report of review-1"));
});

test("a review without faults ends the plan, and a missing report is named", async () => {
  const asked = await played("plan", { where: { text: "", end: "refused" }, "review-1": { text: "NONE\n" } });
  assert.deepEqual(asked.map((a) => a.name), ["where", "cases", "build", "review-1"]);
  assert.match(asked[2].prompt, /There is no report: this agent ended without one, refused/);
});

test("a refused builder's files are graded as it left them", async () => {
  assert.equal((await played("plan", { build: { end: "refused", text: "" } })).length, 3);
});

test("one agent alone gets the brief and nothing more", async () => {
  const [a, ...more] = await played("alone");
  assert.equal(more.length, 0);
  assert.ok(a.prompt.includes("THE BRIEF") && !a.prompt.includes("{{") && !a.readOnly);
});

test("what a value holds isn't filled in again", () => {
  assert.equal(fill("{{a}} {{b}}", { a: "{{b}} $&", b: "x" }), "{{b}} $& x");
});

test("a verdict is read from its own line or a later one", () => {
  const out = "test a ... ok\ntest b ... FAILED\ntest c ... noise\nmore\nok\ntest d ...\ntest e ... ignored\n";
  assert.deepEqual([...passed(out)], ["a", "c"]);
});

test("a run isn't played again once any of its tries has a result", (t) => {
  const out = jobFolder();
  t.after(() => rmSync(out, { recursive: true, force: true }));
  assert.equal(place(out, "1:plan:1"), join(out, "1-plan-1"));
  mkdirSync(join(out, "1-plan-1"));
  assert.equal(place(out, "1:plan:1"), join(out, "1-plan-1-again-2"));
  mkdirSync(join(out, "1-plan-1-again-2"));
  writeFileSync(join(out, "1-plan-1-again-2/result.json"), "{}");
  assert.equal(place(out, "1:plan:1"), null);
});

test("the change has files that are new, whatever was done to the repository", async (t) => {
  const work = jobFolder();
  t.after(() => rmSync(work, { recursive: true, force: true }));
  writeFileSync(join(work, "a"), "one\n");
  const start = await begin(work);
  rmSync(join(work, ".git"), { recursive: true });
  writeFileSync(join(work, "b"), "two\n");
  const diff = (await change(work, start)).toString();
  assert.match(diff, /^\+two$/m);
  assert.ok(!diff.includes("one"));
});

const has = (commit) => { try { execFileSync("git", ["cat-file", "-e", `${commit}^{commit}`], { stdio: "ignore" }); return true; } catch { return false; } };

test("grading puts back the start's tests and cargo's settings, and leaves the agent's own tests", { skip: !has(jobAt(292).start) && "this clone lacks the start" }, async (t) => {
  const job = jobAt(292);
  const work = await checkout(job.start);
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const tests = join(work, "crates/podio-cli/tests");
  const was = readFileSync(join(tests, "serve.rs"), "utf8");
  writeFileSync(join(tests, "serve.rs"), "");
  rmSync(join(tests, "records.rs"));
  for (const f of ["mine.rs", "hidden_292.rs"]) writeFileSync(join(tests, f), "mine");
  for (const d of ["serve", "ours"]) {
    mkdirSync(join(tests, d), { recursive: true });
    for (const f of ["main.rs", "part.rs"]) writeFileSync(join(tests, d, f), "mine");
  }
  mkdirSync(join(work, ".cargo"));
  writeFileSync(join(work, ".cargo/config.toml"), "[env]\nPODIO_TEST_BROKER = '1'\n");
  await startsTests(work, job);
  assert.equal(readFileSync(join(tests, "serve.rs"), "utf8"), was);
  const left = readdirSync(tests);
  assert.ok(left.includes("records.rs") && left.includes("mine.rs") && !left.includes("hidden_292.rs"));
  assert.ok(!readdirSync(join(tests, "serve")).includes("main.rs") && readdirSync(join(tests, "serve")).includes("part.rs"));
  assert.ok(readdirSync(join(tests, "ours")).includes("main.rs"));
  assert.ok(!readdirSync(work).includes(".cargo"));
});

for (const pr of readdirSync(at("jobs"))) {
  test(`job ${pr} has every test it names, and nothing private in its brief`, () => {
    const job = JSON.parse(readFileSync(at(`jobs/${pr}/job.json`), "utf8"));
    const patch = readFileSync(at(`jobs/${pr}/hidden.patch`), "utf8");
    assert.equal(String(job.pr), pr);
    for (const t of job.tests) assert.ok(patch.includes(`fn ${t.name}(`), t.name);
    assert.ok(!/hidden|review found/i.test(readFileSync(at(`jobs/${pr}/brief.md`), "utf8")));
  });
}
