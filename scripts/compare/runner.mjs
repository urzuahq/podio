// Runs the agents of one run and holds the run to its limits. Both arms go through it.

import { spawn } from "node:child_process";
import { accessSync, constants, createWriteStream, mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { AgentMeter } from "./meter.mjs";

export const MODEL = "claude-opus-5-6";
export const EFFORT = "high";
const TOOLS = fileURLToPath(new URL("./tools.mjs", import.meta.url));
const NAMES = ["edit", "read", "shell", "write"].map((t) => `mcp__box__${t}`);

/// Errors that aren't the agent's doing: only these let a run be started again.
/// A request the service refused for what is in it, such as one that is too long, isn't one.
const SERVICE = /api error:? \(?(401|403|429|5\d\d)|connection error|request timed out|overloaded|(rate|usage|session|weekly) limit/i;

/// Everything an agent starts lives in one process namespace. The kernel ends the namespace with its
/// first process, and that one with the runner: nothing goes on without a meter, however the runner
/// dies and whatever stands between it and Claude Code. The files stay as they are.
const TIED = ["--die-with-parent", "--unshare-pid", "--dev-bind", "/", "/", "--proc", "/proc"];

const ended = (a) => a.child.exitCode !== null || a.child.signalCode !== null;

export class Run {
  /// `claude` is the command that starts Claude Code with its login. The login stays with it, outside
  /// the box, and no tool of an agent sees it.
  constructor({ id, limitUsd = 10, limitMs = 2 * 3600_000, ledger, logs, claude = process.env.COMPARE_CLAUDE }) {
    if (!claude) throw new Error("set COMPARE_CLAUDE to the command that starts Claude Code with its login");
    accessSync(claude, constants.X_OK);
    Object.assign(this, { id, limitUsd, limitMs, ledger, logs, claude });
    this.agents = [];
    this.stopped = null;
    this.service = null;
    mkdirSync(logs, { recursive: true });
    this.key = ledger.open(id, limitUsd, () => this.used());
    this.started = Date.now();
    this.timer = setTimeout(() => this.stop("time limit"), limitMs).unref();
  }

  used() {
    return this.agents.reduce((sum, a) => sum + a.meter.total(), 0);
  }

  check() {
    if (this.used() >= this.limitUsd) this.stop("cost limit");
    else if (this.ledger.used() >= this.ledger.cap) this.stop("cap on everything");
  }

  /// Stops every agent of the run at once; none starts after it.
  stop(why) {
    if (this.stopped) return;
    this.stopped = why;
    for (const a of this.agents) kill(a);
  }

  /// One agent, from its prompt to its last words. Resolves also when it is stopped or fails.
  agent(name, prompt, { work, readOnly = false }) {
    if (this.stopped) return Promise.resolve({ name, end: this.stopped, text: "" });
    // Its own empty settings folder: no settings, hooks, memory or instructions of this machine.
    const settings = join(this.logs, `${name}-settings`);
    mkdirSync(settings, { recursive: true });
    const server = { command: process.execPath, args: [TOOLS, work, readOnly ? "ro" : "rw"], env: {} };
    const args = [
      "-p", "--model", MODEL, "--effort", EFFORT,
      "--output-format", "stream-json", "--verbose", "--include-partial-messages",
      "--tools", "", "--strict-mcp-config", "--mcp-config", JSON.stringify({ mcpServers: { box: server } }),
      "--allowedTools", NAMES.join(","), "--setting-sources", "", "--disable-slash-commands",
      "--no-session-persistence", "--max-budget-usd", Math.max(0.01, this.limitUsd - this.used()).toFixed(2),
    ];
    const env = {
      HOME: homedir(), PATH: process.env.PATH, XDG_RUNTIME_DIR: process.env.XDG_RUNTIME_DIR ?? "",
      CLAUDE_CONFIG_DIR: settings, MCP_TOOL_TIMEOUT: "1260000",
    };
    const child = spawn("bwrap", [...TIED, "--chdir", settings, this.claude, ...args], { env, detached: true });
    const a = { name, child, meter: new AgentMeter(), end: null, stderr: "" };
    this.agents.push(a);
    const log = createWriteStream(join(this.logs, `${name}.jsonl`));
    child.stdin.on("error", () => {});
    child.stdin.end(prompt);
    child.stderr.on("data", (b) => { a.stderr = (a.stderr + b).slice(-4000); });
    createInterface({ input: child.stdout }).on("line", (line) => {
      let e;
      try { e = JSON.parse(line); } catch { return; }
      if (e.type !== "stream_event") log.write(line + "\n");
      if (e.type === "system" && e.subtype === "init") {
        const has = [...(e.tools ?? [])].sort();
        if (has.join() !== NAMES.join()) this.stop(`${name} has other tools: ${has.join(", ")}`);
      }
      try { a.meter.event(e); } catch (err) { this.stop(String(err.message)); }
      if (e.type === "result") a.result = e;
      this.check();
    });
    return new Promise((resolve) => {
      child.on("error", (err) => { a.stderr += String(err); });
      child.on("close", (code, signal) => {
        log.end();
        a.end = this.ending(a, signal ?? code);
        resolve({ name, end: a.end, text: typeof a.result?.result === "string" ? a.result.result : "" });
      });
    });
  }

  /// How an agent ended. One that fails by its own doing doesn't stop the others.
  ending(a, how) {
    const res = a.result;
    if (res && !res.is_error) return "done";
    if (this.stopped) return this.stopped;
    if (res?.subtype === "error_max_budget_usd") {
      this.stop("cost limit");
      return "cost limit";
    }
    const said = String(res ? (res.result ?? res.subtype) : a.stderr).trim();
    if (SERVICE.test(said)) {
      this.service = said.slice(0, 500);
      this.stop("service");
      return "service";
    }
    return `failed (${how}): ${said.slice(0, 300)}`;
  }

  /// Ends the run and writes down what it used, whatever its end was.
  async close() {
    clearTimeout(this.timer);
    this.stop("closed");
    await Promise.all(this.agents.map((a) => (ended(a) ? null : new Promise((ok) => a.child.once("close", ok)))));
    const record = {
      end: this.stopped === "closed" ? "done" : this.stopped,
      again: this.service !== null,
      service: this.service,
      ms: Date.now() - this.started,
      agents: this.agents.map((a) => ({ name: a.name, end: a.end, usd: a.meter.total(), reported: a.result?.total_cost_usd ?? null })),
    };
    this.ledger.close(this.key, record);
    return record;
  }
}

/// At once and without asking: an agent that is asked to stop goes on using tokens while it does.
/// Its tools end with it, and what runs in the box ends with them.
function kill(a) {
  if (ended(a)) return;
  try { process.kill(-a.child.pid, "SIGKILL"); } catch {}
}
