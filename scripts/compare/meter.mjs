// Counts what a set of agents uses, from the token counts in Claude Code's stream, while they run.

import { createHash, randomUUID } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, realpathSync, truncateSync } from "node:fs";
import { createServer } from "node:net";
import { basename, dirname, join } from "node:path";
import { ANSWER } from "./sandbox.mjs";

/// Dollars per million tokens at list prices: input, output, cache read, cache write for 5 minutes and for an hour.
export const PRICES = {
  "claude-opus-5-6": [4, 20, 0.2, 5, 8],
  "claude-haiku-5-5": [0.1, 0.5, 0.01, 0.125, 0.2],
};

export function cost(model, u) {
  const p = PRICES[model];
  if (!p) throw new Error(`no price for ${model}`);
  const hour = u.cache_creation?.ephemeral_1h_input_tokens ?? 0;
  const five = (u.cache_creation_input_tokens ?? 0) - hour;
  return (
    ((u.input_tokens ?? 0) * p[0] +
      (u.output_tokens ?? 0) * p[1] +
      (u.cache_read_input_tokens ?? 0) * p[2] +
      five * p[3] +
      hour * p[4]) /
    1e6
  );
}

/// For an answer in progress, from the 21 that were measured (docs/research/swarm-comparison.md): the
/// characters to a token, the tokens of a tool call beside its text, and how far the service's own
/// estimate of thinking can be behind.
const CHARS = 1.5;
const CALL = 100;
const LAG = 200;
/// A line of thinking that is shown stands for far more that isn't, and the service doesn't announce
/// that: the tokens to a character shown.
const SHOWN = 5;

/// Another model than the run's own was used. That is how the run went, and no fault of the runner's.
export class OtherModel extends Error {}

/// One agent's use. A stream names each answer's tokens when it starts and again, growing, until it ends.
export class AgentMeter {
  /// `model` is the only one that may answer.
  constructor(model) {
    this.model = model;
  }

  answers = new Map();
  current = null;
  /// What Claude Code used for itself: found out from its report, or until then from the stream.
  extra = 0;
  /// A request that has no answer yet. It stays in the sum if none ever comes.
  waiting = 0;
  /// The tokens of the conversation so far, and the characters added since the last answer began.
  context = 0;
  added = 0;
  compactions = [];

  event(e) {
    if (e.type === "stream_event" && e.event.type === "message_start") {
      const m = e.event.message;
      if (this.model && m.model !== this.model) throw new OtherModel(`${m.model} answered instead of ${this.model}`);
      if (!PRICES[m.model]) throw new Error(`no price for ${m.model}`);
      if (!Number.isFinite(m.usage?.input_tokens)) throw new Error("an answer came without its token counts");
      this.current = m.id;
      this.waiting = 0;
      this.added = 0;
      this.context = m.usage.input_tokens + (m.usage.cache_read_input_tokens ?? 0) + (m.usage.cache_creation_input_tokens ?? 0);
      this.answers.set(m.id, { model: m.model, usage: { ...m.usage } });
    } else if (e.type === "stream_event" && e.event.type === "content_block_delta" && this.current) {
      // Thinking that isn't shown comes without text, as steps of the service's own estimate.
      const d = e.event.delta;
      if (d.estimated_tokens !== undefined) this.think(d.estimated_tokens);
      this.estimate((d.text ?? d.partial_json ?? "").length / CHARS + (d.thinking ?? "").length * SHOWN);
    } else if (e.type === "stream_event" && e.event.type === "content_block_start" && this.current) {
      if (e.event.content_block?.type === "tool_use") this.estimate(CALL);
    } else if (e.type === "stream_event" && e.event.type === "message_delta" && this.current) {
      const a = this.answers.get(this.current);
      Object.assign(a.usage, e.event.usage);
      a.final = e.event.usage?.output_tokens;
      this.added += (a.final ?? 0) * CHARS;
    } else if (e.type === "assistant" && e.message.model !== "<synthetic>" && !this.answers.has(e.message.id)) {
      if (this.model && e.message.model !== this.model) throw new OtherModel(`${e.message.model} answered instead of ${this.model}`);
      throw new Error("an answer came that the stream didn't count");
    } else if (e.type === "user") {
      this.added += JSON.stringify(e.message?.content ?? "").length;
    } else if (e.type === "system" && e.subtype === "status" && e.status === "requesting") {
      this.waiting = this.asking();
    } else if (e.type === "system" && e.subtype === "status" && e.status === "compacting") {
      this.waiting = this.asking(e.compact_output_chars);
    } else if (e.type === "system" && e.subtype === "compact_boundary") {
      // Claude Code shortens a long conversation with a request of its own that isn't in the stream.
      this.extra += this.waiting;
      const tokens = e.compact_metadata?.pre_tokens ?? this.context;
      this.compactions.push({ tokens, counted: this.waiting, uncached: cost(this.priced(), { input_tokens: tokens }) });
      this.waiting = 0;
      this.context = e.compact_metadata?.post_tokens ?? 0;
    } else if (e.type === "result") {
      this.waiting = 0;
      const others = Object.keys(e.modelUsage ?? {}).filter((name) => this.model && name !== this.model);
      if (others.length) throw new OtherModel(`${others.join(", ")} was used beside ${this.model}`);
      // Claude Code also makes small calls of its own that the stream doesn't show.
      if (typeof e.total_cost_usd === "number") this.extra = Math.max(0, e.total_cost_usd - this.streamed());
    }
  }

  priced() {
    return this.model ?? this.answers.get(this.current)?.model ?? "claude-opus-5-6";
  }

  /// What a request is likely to cost before its answer begins: the conversation so far from the
  /// cache, and what came since written to it. The first one brings Claude Code's own prompt along.
  asking(written = 0) {
    const added = this.context ? this.added / CHARS : 10_000 + this.added / CHARS;
    const usage = { cache_read_input_tokens: this.context, cache_creation_input_tokens: added, output_tokens: written / CHARS };
    return cost(this.priced(), { ...usage, cache_creation: { ephemeral_1h_input_tokens: added } });
  }

  /// The stream counts an answer's own tokens only when it ends. Until then an estimate stands in, so
  /// an answer that is cut off counts as well. It is meant to be too high rather than too low.
  estimate(tokens) {
    const a = this.answers.get(this.current);
    a.estimate = Math.min(ANSWER, (a.estimate ?? 0) + tokens);
    a.usage.output_tokens = Math.max(a.usage.output_tokens ?? 0, Math.ceil(a.estimate));
  }

  /// The service's estimate of hidden thinking comes in steps and is behind by up to one of them.
  think(tokens) {
    const a = this.answers.get(this.current);
    this.estimate((a.thinks ? 0 : LAG) + tokens * 1.1);
    a.thinks = true;
  }

  /// For every answer that ended: the output tokens estimated on the way, and the service's count.
  estimates() {
    const ended = [...this.answers.values()].filter((a) => a.final !== undefined);
    return ended.map((a) => ({ estimated: Math.ceil(a.estimate ?? 0), final: a.final }));
  }

  streamed() {
    let sum = 0;
    for (const a of this.answers.values()) sum += cost(a.model, a.usage);
    return sum;
  }

  total() {
    return this.streamed() + this.extra + this.waiting;
  }
}

/// What everything has used, in a file that outlives the runner, and what may still be used. A run
/// writes a line as it opens, at its full limit, and one as it ends, at what it used. One that
/// never ended, because its runner died, goes on counting at its limit.
export class Ledger {
  /// Opens the file for this runner alone: two that didn't know of each other could pass the cap
  /// together. The kernel lets go of the name when the runner ends, however it ends.
  static async open(file, cap) {
    mkdirSync(dirname(file), { recursive: true });
    const path = join(realpathSync(dirname(file)), basename(file));
    const lock = createServer();
    await new Promise((ok, no) => {
      lock.once("error", () => no(new Error(`another runner has ${path} open`)));
      lock.listen(`\0compare-${createHash("sha256").update(path).digest("hex")}`, ok);
    });
    lock.unref();
    // A runner that was killed as it wrote leaves half a line. Without it the ledger is right: a run's
    // first line is there before its first agent starts, and without its last one it counts at its limit.
    if (existsSync(path)) truncateSync(path, readFileSync(path).lastIndexOf("\n") + 1);
    return new Ledger(path, cap, lock);
  }

  constructor(file, cap, lock) {
    Object.assign(this, { file, cap, lock, running: new Map(), others: null });
  }

  release() {
    return new Promise((ok) => this.lock.close(ok));
  }

  /// The last line of every run that this runner isn't running now. That changes only when a run
  /// begins or ends here, so the file isn't read again for every line of an agent's stream.
  spent() {
    return (this.others ??= this.read());
  }

  read() {
    if (!existsSync(this.file)) return 0;
    const last = new Map();
    for (const l of readFileSync(this.file, "utf8").split("\n").filter(Boolean)) {
      const line = JSON.parse(l);
      if (!this.running.has(line.run)) last.set(line.run, line.usd);
    }
    return [...last.values()].reduce((sum, usd) => sum + usd, 0);
  }

  used() {
    let sum = this.spent();
    for (const run of this.running.values()) sum += run.used();
    return sum;
  }

  /// Takes a run in, or refuses it when its limit could take the sum past the cap. Returns the key
  /// that names this one start of it.
  begin(id, limit, used) {
    let bound = this.spent() + limit;
    for (const run of this.running.values()) bound += Math.max(run.limit, run.used());
    if (bound > this.cap + 1e-9) {
      throw new Error(`${id} could take the total to $${bound.toFixed(2)}, past the cap of $${this.cap}`);
    }
    const run = `${id} ${randomUUID()}`;
    this.write({ run, state: "open", usd: limit });
    this.running.set(run, { limit, used });
    this.others = null;
    return run;
  }

  /// A run whose use couldn't be counted stays at its limit, or at what was counted if that is more.
  end(run, record) {
    const { limit, used } = this.running.get(run);
    this.write({ run, state: "ended", usd: record.uncounted ? Math.max(limit, used()) : used(), ...record });
    this.running.delete(run);
    this.others = null;
  }

  write(line) {
    appendFileSync(this.file, JSON.stringify(line) + "\n", { flush: true });
  }
}
