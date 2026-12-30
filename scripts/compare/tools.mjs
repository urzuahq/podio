#!/usr/bin/env node
// The only tools an agent of the comparison has, as an MCP server on stdio. Each works in the box.
//   tools.mjs <work folder> [ro]

import { createInterface } from "node:readline";
import { inBox } from "./sandbox.mjs";

const box = { work: process.argv[2], readOnly: process.argv[3] === "ro" };
const text = (description) => ({ type: "string", description });

const TOOLS = {
  shell: {
    description: "Run a bash command in /work, the job's folder. Processes end when the command does. There is no network.",
    properties: { command: text("The command."), timeout_seconds: { type: "integer", description: "At most 1200; 300 if left out." } },
    required: ["command"],
    async run({ command, timeout_seconds = 300 }) {
      const s = Math.min(Math.max(1, timeout_seconds), 1200);
      const r = await inBox(box, ["bash", "-c", command], { timeoutMs: s * 1000 });
      const end = r.late ? `stopped after ${s} s` : `exit ${r.code}`;
      return `${r.out}${r.dropped ? `\n[${r.dropped} more characters left out]` : ""}\n[${end}]`;
    },
  },
  read: {
    description: "Read a text file, with line numbers.",
    properties: {
      path: text("Relative to /work."),
      offset: { type: "integer", description: "First line, from 1." },
      limit: { type: "integer", description: "Lines; 2000 if left out." },
    },
    required: ["path"],
    async run({ path, offset = 1, limit = 2000 }) {
      const s = (await whole(path)).split("\n");
      const from = Math.max(1, offset);
      return s.slice(from - 1, from - 1 + limit).map((l, i) => `${from + i}\t${l}`).join("\n").slice(0, 100_000);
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
      const s = await whole(path);
      const n = old ? s.split(old).length - 1 : 0;
      if (n === 0) throw new Error("the old text isn't in the file");
      if (n > 1 && !all) throw new Error(`the old text is there ${n} times`);
      return save(path, s.split(old).join(next));
    },
  },
};

async function whole(path) {
  const r = await inBox(box, ["cat", "--", path], { keep: 20_000_000 });
  if (r.code !== 0) throw new Error(r.out.trim());
  return r.out;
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

createInterface({ input: process.stdin }).on("line", async (line) => {
  if (!line.trim()) return;
  const m = JSON.parse(line);
  if (m.id === undefined) return;
  const result = await answer(m);
  const reply = result ? { result } : { error: { code: -32601, message: `no method ${m.method}` } };
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: m.id, ...reply }) + "\n");
});
