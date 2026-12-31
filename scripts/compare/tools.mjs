#!/usr/bin/env node
// The only tools an agent of the comparison has, as an MCP server on stdio. Each works in the box.
//   tools.mjs <work folder> [ro] [<toolchain> <crates>]

import { createInterface } from "node:readline";
import { inBox } from "./sandbox.mjs";

const [work, mode, toolchain, crates] = process.argv.slice(2);
const box = { work, readOnly: mode === "ro", toolchain, crates };
const text = (description) => ({ type: "string", description });

const TOOLS = {
  shell: {
    description: "Run a bash command in /work, the job's folder. Processes end when the command does. There is no network.",
    properties: { command: text("The command."), timeout_seconds: { type: "integer", description: "At most 1200; 300 if left out." } },
    required: ["command"],
    async run({ command, timeout_seconds }) {
      const asked = Number.isFinite(timeout_seconds) ? timeout_seconds : 300;
      const s = Math.min(Math.max(1, asked), 1200);
      const r = await inBox(box, ["bash", "-c", command], { timeoutMs: s * 1000 });
      const end = r.late ? `stopped after ${s} s` : `exit ${r.code}`;
      return `${r.out}${r.dropped ? `\n[${r.dropped} more characters left out]` : ""}\n[${end}]`;
    },
  },
  read: {
    description: "Read a text file, with line numbers; at most 30000 characters at a time.",
    properties: {
      path: text("Relative to /work."),
      offset: { type: "integer", description: "First line, from 1." },
      limit: { type: "integer", description: "Lines; 2000 if left out." },
    },
    required: ["path"],
    async run({ path, offset, limit: asked }) {
      const s = (await bytes(path)).toString().split("\n");
      const from = Number.isInteger(offset) ? Math.max(1, offset) : 1;
      const limit = Number.isInteger(asked) ? Math.max(1, asked) : 2000;
      return s.slice(from - 1, from - 1 + limit).map((l, i) => `${from + i}\t${l}`).join("\n").slice(0, 30_000);
    },
  },
  write: {
    description: "Write a file, replacing it if it is there.",
    properties: { path: text("Relative to /work."), content: text("The whole file.") },
    required: ["path", "content"],
    run: ({ path, content }) => save(path, content),
  },
  edit: {
    description: "Replace exact text in a file. The old text must be there exactly once, unless all is true.",
    properties: {
      path: text("Relative to /work."), old: text("The exact text."), new: text("What takes its place."),
      all: { type: "boolean", description: "Replace every one." },
    },
    required: ["path", "old", "new"],
    async run({ path, old, new: next, all = false }) {
      const s = exact(await bytes(path));
      const n = old ? s.split(old).length - 1 : 0;
      if (n === 0) throw new Error("the old text isn't in the file");
      if (n > 1 && !all) throw new Error(`the old text is there ${n} times`);
      return save(path, s.split(old).join(next));
    },
  },
};

async function bytes(path) {
  const r = await inBox(box, ["cat", "--", path], { keep: 20_000_000 });
  if (r.code !== 0) throw new Error(r.out.trim());
  if (r.dropped) throw new Error("the file is over 20 MB; use the shell for it");
  return r.stdout;
}

/// What is read to be written back has to come back byte for byte.
function exact(b) {
  const s = b.toString();
  if (!Buffer.from(s).equals(b)) throw new Error("the file isn't UTF-8 text; use the shell for it");
  return s;
}

async function save(path, content) {
  const r = await inBox(box, ["bash", "-c", 'mkdir -p -- "$(dirname -- "$1")" && cat > "$1"', "save", path], { stdin: content });
  if (r.code !== 0) throw new Error(r.out.trim());
  return `wrote ${path}`;
}

async function answer(m) {
  if (m.method === "initialize") {
    return { protocolVersion: m.params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "box", version: "1" } };
  }
  if (m.method === "tools/list") {
    const tools = Object.entries(TOOLS).map(([name, t]) => ({
      name, description: t.description, inputSchema: { type: "object", properties: t.properties, required: t.required },
    }));
    return { tools };
  }
  if (m.method === "tools/call") {
    try {
      const out = await TOOLS[m.params.name].run(m.params.arguments ?? {});
      return { content: [{ type: "text", text: out || "(nothing)" }] };
    } catch (e) {
      return { content: [{ type: "text", text: String(e.message ?? e) }], isError: true };
    }
  }
  if (m.method === "ping") return {};
  return null;
}

const say = (o) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...o }) + "\n");
const lines = createInterface({ input: process.stdin });
lines.on("line", async (line) => {
  if (!line.trim()) return;
  let m;
  try { m = JSON.parse(line); } catch { return say({ id: null, error: { code: -32700, message: "not JSON" } }); }
  if (m?.id === undefined) return;
  try {
    const result = await answer(m);
    say({ id: m.id, ...(result ? { result } : { error: { code: -32601, message: `no method ${m.method}` } }) });
  } catch (e) {
    say({ id: m.id, error: { code: -32603, message: String(e.message ?? e) } });
  }
});
// Whoever started it is gone, and what still runs in the box goes with it.
lines.on("close", () => process.exit(0));
