// Runs the agents of one run and holds the run to its limits. Both arms go through it.

import { spawn } from "node:child_process";
import { accessSync, constants, createWriteStream, mkdirSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { AgentMeter, OtherModel } from "./meter.mjs";
import { tiedArgs, writeLauncher } from "./sandbox.mjs";

export const MODEL = "claude-opus-5-6";
export const EFFORT = "high";
const NAMES = ["edit", "read", "shell", "write"].map((t) => `mcp__box__${t}`);

/// Errors that aren't the agent's doing: only these let a run be started again.
/// A request the service refused for what is in it, such as one that is too long, isn't one.
const SERVICE = /api error:? \(?(401|403|429|5\d\d)|connection error|request timed out|overloaded|(rate|usage|session|weekly) limit/i;

export class Run {
  /// `login` is a command that puts the login in its environment and then starts Claude Code from
  /// `place`, where it finds `program`. `agentUsd` is a limit each agent gets from Claude Code itself, should the meter fail.
  /// `startBelow` is the part of the account's five-hour or weekly limit from which no run goes on that has only begun.
  constructor({
    id, limitUsd = 10, limitMs = 2 * 3600_000, agentUsd = limitUsd, startBelow = 0.7, ledger, logs,
    login = process.env.COMPARE_CLAUDE, place = join(homedir(), ".local/bin/claude"), program = place,
  }) {
    if (!login) throw new Error("set COMPARE_CLAUDE to the command that starts Claude Code with its login");
    accessSync(login, constants.X_OK);
    accessSync(place, constants.X_OK);
    // The launcher lies over `place` and starts what it points to. Were that `place` itself, the
    // launcher would start the launcher.
    if (dirname(realpathSync(place)) === realpathSync(dirname(place))) throw new Error(`${place} has to be a link to Claude Code in another folder`);
    Object.assign(this, { id, limitUsd, limitMs, agentUsd, startBelow, ledger, logs, login, place, program });
    this.uncounted = null;
    this.agents = [];
    this.stopped = null;
    this.service = null;
    this.broken = null;
    this.window = null;
    mkdirSync(logs, { recursive: true });
    this.key = ledger.begin(id, limitUsd, () => this.used());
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

  /// Only the service knows how much of the account's limit is used, and says so with its first answer.
  /// So a run finds out by starting. From an agent's second answer on it goes on, whatever the share.
  begun(windows) {
    if (this.stopped) return;
    // The two can come apart, and only the first of each says how the account stood at the start.
    const first = (known, w) => (!known && Number.isFinite(w?.utilization) ? { used: w.utilization, resetsAt: w.resetsAt } : null);
    const told = { fiveHour: first(this.window?.fiveHour, windows?.five_hour), week: first(this.window?.week, windows?.seven_day) };
    if (!told.fiveHour && !told.week) return;
    this.window = { fiveHour: this.window?.fiveHour ?? told.fiveHour, week: this.window?.week ?? told.week };
    if (this.agents.some((a) => a.meter.answers.size > 1)) return;
    // The week first: when both are reached, its reset is the one to wait for.
    for (const [name, w] of [["weekly", told.week], ["five-hour", told.fiveHour]]) {
      if (!(w?.used >= this.startBelow)) continue;
      this.service = `${Math.round(w.used * 100)}% of the account's ${name} limit is used`;
      return this.stop(`${name} limit`);
    }
  }

  /// The runner can't hold this run to the rules, through no doing of its agents: it starts again, and
  /// this try counts at its full limit.
  fault(why) {
    this.uncounted ??= why;
    if (!this.stopped) this.broken = why;
    this.stop(why);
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
    const launcher = join(this.logs, `${name}-start`, basename(this.place));
    mkdirSync(settings, { recursive: true });
    mkdirSync(dirname(launcher), { recursive: true });
    writeLauncher(launcher, { program: this.program, settings, work, readOnly });
    const server = { command: "/app/node/node", args: ["/app/tools/tools.mjs", "/work", readOnly ? "ro" : "rw", "/rust", "/crates"], env: {} };
    const args = [
      "-p", "--model", MODEL, "--effort", EFFORT,
      "--output-format", "stream-json", "--verbose", "--include-partial-messages",
      "--tools", "", "--strict-mcp-config", "--mcp-config", JSON.stringify({ mcpServers: { box: server } }),
      "--allowedTools", NAMES.join(","), "--setting-sources", "", "--disable-slash-commands",
      "--no-session-persistence", "--max-budget-usd", Math.max(0.01, Math.min(this.agentUsd, this.limitUsd - this.used())).toFixed(2),
    ];
    const env = { HOME: homedir(), PATH: process.env.PATH, XDG_RUNTIME_DIR: process.env.XDG_RUNTIME_DIR ?? "" };
    const tied = tiedArgs({ launcher, place: this.place });
    const child = spawn("bwrap", [...tied, "--chdir", "/", this.login, ...args], { env, detached: true });
    const a = { name, child, meter: new AgentMeter(MODEL), end: null, stderr: "", refusals: 0, cut: 0 };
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
        if (has.join() !== NAMES.join()) this.fault(`${name} has other tools: ${has.join(", ")}`);
      }
      if (e.type === "rate_limit_event") this.begun(e.rate_limit_info?.unifiedWindows);
      if (e.type === "result") a.result = e;
      if (e.event?.type === "message_delta" && e.event.delta?.stop_reason === "refusal") a.refusals++;
      if (e.event?.type === "message_delta" && e.event.delta?.stop_reason === "max_tokens") a.cut++;
      try {
        a.meter.event(e);
        this.check();
      } catch (err) {
        if (err instanceof OtherModel) {
          this.uncounted ??= err.message;
          this.stop(`another model: ${err.message}`);
        } else this.fault(`can't count: ${err.message ?? err}`);
      }
    });
    a.done = new Promise((resolve) => {
      child.on("error", (err) => { a.stderr += String(err); });
      child.on("close", (code, signal) => {
        log.end();
        a.end = this.ending(a, signal ?? code);
        resolve({ name, end: a.end, text: typeof a.result?.result === "string" ? a.result.result : "" });
      });
    });
    return a.done;
  }

  /// How an agent ended. One that fails by its own doing doesn't stop the others.
  ending(a, how) {
    const res = a.result;
    // The model's safeguard ended it. That is how this agent did, and nothing to start again for.
    if (res?.stop_reason === "refusal") return "refused";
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
    await Promise.all(this.agents.map((a) => a.done));
    const record = {
      end: this.stopped === "closed" ? "done" : this.stopped,
      uncounted: this.uncounted,
      again: this.service !== null || this.broken !== null,
      service: this.service,
      window: this.window,
      ms: Date.now() - this.started,
      agents: this.agents.map((a) => ({ name: a.name, end: a.end, refusals: a.refusals, cut: a.cut, compactions: a.meter.compactions, usd: a.meter.total(), reported: a.result?.total_cost_usd ?? null })),
    };
    this.ledger.end(this.key, record);
    return record;
  }
}

/// At once and without asking: an agent that is asked to stop goes on using tokens while it does.
/// The kernel ends its tools, and what runs in the boxes, with it.
function kill(a) {
  try { process.kill(-a.child.pid, "SIGKILL"); } catch {}
}
