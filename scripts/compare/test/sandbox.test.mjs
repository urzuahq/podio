import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { test as plain } from "node:test";
import { fileURLToPath } from "node:url";
import { inBox } from "../sandbox.mjs";

const missing = ["/usr/bin/bwrap", join(homedir(), ".rustup/toolchains/1.87.0-x86_64-unknown-linux-gnu"), join(homedir(), ".cargo/registry")].find((p) => !existsSync(p));
const test = (name, body) => plain(name, { skip: missing ? `${missing} isn't here` : false }, body);

function folder() {
  const work = mkdtempSync(join(tmpdir(), "compare-box-"));
  writeFileSync(join(work, "a.txt"), "one\ntwo\n");
  return work;
}
const sh = (work, command, more = {}) => inBox({ work, ...more }, ["bash", "-c", command], { timeoutMs: 20_000 });

test("nothing of this machine but the job is there", async () => {
  const work = folder();
  const repo = fileURLToPath(new URL("../../..", import.meta.url));
  const paths = [homedir(), repo, join(homedir(), ".claude"), join(homedir(), ".local/share"), "/run", "/var", "/etc/passwd", "/etc/hostname", work];
  for (const path of paths) {
    const r = await sh(work, `ls -d '${path}'`);
    assert.notEqual(r.code, 0, `${path}: ${r.out}`);
  }
  assert.equal((await sh(work, "ls /home /work")).out, "/home:\nagent\n\n/work:\na.txt\n");
  assert.equal((await sh(work, "ls /cargo/registry/src/*/ | grep -ciE 'podio|urzua'")).out, "0\n");
  const seen = Number((await sh(work, "ls /proc | grep -cE '^[0-9]+$'")).out);
  assert.ok(seen > 0 && seen < 10, `${seen} processes to see`);
});

test("there is no network and no login", async () => {
  const work = folder();
  assert.notEqual((await sh(work, "exec 3<>/dev/tcp/1.1.1.1/443")).code, 0);
  assert.notEqual((await sh(work, "exec 3<>/dev/tcp/127.0.0.1/22")).code, 0);
  assert.notEqual((await sh(work, "getent hosts api.anthropic.com github.com")).code, 0);
  process.env.CLAUDE_CODE_OAUTH_TOKEN ??= "a-login-for-this-test";
  const env = (await sh(work, "env; cat /proc/*/environ 2>/dev/null | tr '\\0' '\\n'")).out;
  assert.doesNotMatch(env, /TOKEN|ANTHROPIC|CLAUDE|SSH|GH_|OP_/);
});

test("a command's processes end with it, and a late one is stopped", async () => {
  const work = folder();
  await sh(work, "(sleep 2; touch later) & exit 0");
  await new Promise((r) => setTimeout(r, 2500));
  assert.equal((await sh(work, "ls")).out, "a.txt\n");
  const r = await inBox({ work }, ["sleep", "60"], { timeoutMs: 300 });
  assert.equal(r.late, true);
});

test("what runs in the box ends when the agent's tools are killed", async () => {
  const work = folder();
  const child = spawn(process.execPath, [fileURLToPath(new URL("../tools.mjs", import.meta.url)), work, "rw"]);
  child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "shell", arguments: { command: "touch begun; sleep 2; touch later" } } }) + "\n");
  for (let i = 0; i < 50 && !readdirSync(work).includes("begun"); i++) await new Promise((r) => setTimeout(r, 50));
  child.kill("SIGKILL");
  await new Promise((r) => setTimeout(r, 2600));
  assert.deepEqual(readdirSync(work).sort(), ["a.txt", "begun"]);
});

test("a read-only box can't change the job", async () => {
  const work = folder();
  assert.notEqual((await sh(work, "echo x > a.txt", { readOnly: true })).code, 0);
  assert.equal(readFileSync(join(work, "a.txt"), "utf8"), "one\ntwo\n");
});

test("the toolchain is there", async () => {
  const work = folder();
  assert.match((await sh(work, "cargo --version && cargo fmt --version && git --version")).out, /cargo 1\.87/);
});

test("the tools read, write, edit and run in the box, and nowhere else", async (t) => {
  const work = folder();
  const child = spawn(process.execPath, [fileURLToPath(new URL("../tools.mjs", import.meta.url)), work, "rw"]);
  t.after(() => child.kill());
  const waiting = new Map();
  createInterface({ input: child.stdout }).on("line", (l) => { const m = JSON.parse(l); waiting.get(m.id)?.(m.result); });
  let id = 0;
  const ask = (method, params) => new Promise((ok) => { waiting.set(++id, ok); child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n"); });
  const call = async (name, args) => { const r = await ask("tools/call", { name, arguments: args }); return [r.content[0].text, r.isError ?? false]; };
  assert.equal((await ask("initialize", { protocolVersion: "2025-06-18" })).serverInfo.name, "box");
  assert.deepEqual((await ask("tools/list")).tools.map((x) => x.name).sort(), ["edit", "read", "shell", "write"]);
  assert.deepEqual(await call("read", { path: "a.txt", offset: 2, limit: 1 }), ["2\ttwo", false]);
  await call("write", { path: "deep/$(id)/b.txt", content: "x $1 'y'\n" });
  assert.equal(readFileSync(join(work, "deep/$(id)/b.txt"), "utf8"), "x $1 'y'\n");
  assert.equal((await call("edit", { path: "a.txt", old: "o", new: "0" }))[1], true, "it is there twice");
  await call("edit", { path: "a.txt", old: "two", new: "2 $& two" });
  assert.equal(readFileSync(join(work, "a.txt"), "utf8"), "one\n2 $& two\n");
  assert.match((await call("shell", { command: "pwd; exit 3" }))[0], /^\/work\n\n\[exit 3\]$/);
  assert.equal((await call("read", { path: join(homedir(), ".bashrc") }))[1], true);
  assert.equal((await call("read", { path: "/etc/passwd" }))[1], true);
  for (const timeout_seconds of ["soon", null, {}]) {
    assert.match((await call("shell", { command: "sleep 0.2; echo ran", timeout_seconds }))[0], /^ran/);
  }
  assert.deepEqual(await call("read", { path: "a.txt", offset: "x", limit: null }), ["1\tone\n2\t2 $& two\n3\t", false]);
  const long = `start x${"é".repeat(150_000)}`;
  writeFileSync(join(work, "long.txt"), long);
  await call("edit", { path: "long.txt", old: "start", new: "begun" });
  assert.equal(readFileSync(join(work, "long.txt"), "utf8"), long.replace("start", "begun"), "no character is broken");
  for (const [name, content] of [["big", Buffer.alloc(21_000_000, "a\n")], ["binary", Buffer.from([0x73, 0x74, 0x61, 0xff, 0xfe])]]) {
    writeFileSync(join(work, name), content);
    assert.equal((await call("edit", { path: name, old: "sta", new: "x" }))[1], true, name);
    assert.ok(readFileSync(join(work, name)).equals(content), `${name} is as it was`);
  }
  child.stdin.write("this isn't JSON\n");
  assert.equal((await call("shell", { command: "echo on" }))[1], false, "a line it can't read doesn't end it");
});
