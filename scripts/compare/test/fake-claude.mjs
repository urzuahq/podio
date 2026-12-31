#!/usr/bin/env node
// Stands in for Claude Code: it "uses" tokens as its prompt says, as the real stream reports them.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";

const plan = JSON.parse(readFileSync(0, "utf8"));
const say = (o) => process.stdout.write(JSON.stringify(o) + "\n");
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
if (plan.mark) {
  // A child of its own, and a command in the box: both have to end with the agent.
  spawn("sleep", ["900", plan.mark].slice(0, 1), { argv0: `child-${plan.mark}`, detached: true });
  const tools = spawn("/app/node/node", ["/app/tools/tools.mjs", "/work", "rw", "/rust", "/crates"], { stdio: ["pipe", "ignore", "ignore"], detached: true });
  tools.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "shell", arguments: { command: `exec -a boxed-${plan.mark} sleep 900` } } }) + "\n");
}
if (plan.deaf) process.on("SIGTERM", () => {});
say({ type: "system", subtype: "init", tools: plan.tools ?? ["mcp__box__shell", "mcp__box__read", "mcp__box__write", "mcp__box__edit"] });
let usd = 0;
for (let i = 0; i < (plan.answers ?? 1); i++) {
  if (plan.uncounted) say({ type: "assistant", message: { id: "unseen", model: plan.other ?? "claude-opus-5-6" } });
  if (plan.window?.[i]) say({ type: "rate_limit_event", rate_limit_info: { unifiedWindows: { five_hour: { utilization: plan.window[i], resetsAt: 1798679400 }, seven_day: { utilization: plan.week ?? 0.1, resetsAt: 1798992000 } } } });
  const message = { id: `m${process.pid}-${i}`, model: "claude-opus-5-6", usage: { input_tokens: 0, output_tokens: 0, cache_read_input_tokens: 500_000 } };
  say({ type: "stream_event", event: { type: "message_start", message } });
  await wait(plan.ms ?? 20);
  // $0.10 read from cache and $0.10 written: 20 cents an answer.
  say({ type: "stream_event", event: { type: "message_delta", usage: { output_tokens: 5000 } } });
  usd += 0.2;
}
if (plan.hang) await wait(600_000);
if (plan.crash) process.exit(3);
say({ type: "result", subtype: plan.error ? "error_during_execution" : "success", is_error: Boolean(plan.error), result: plan.error ?? "finished", stop_reason: plan.refused ? "refusal" : "end_turn", total_cost_usd: usd + (plan.unseen ?? 0) });
