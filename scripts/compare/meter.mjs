// Counts what a set of agents uses, from the token counts in Claude Code's stream, while they run.

import { randomUUID } from "node:crypto";
import { appendFileSync, existsSync, readFileSync } from "node:fs";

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

/// One agent's use. A stream names each answer's tokens when it starts and again, growing, until it ends.
export class AgentMeter {
  answers = new Map();
  current = null;
  extra = 0;

  event(e) {
    if (e.type === "stream_event" && e.event.type === "message_start") {
      const m = e.event.message;
      this.current = m.id;
      this.answers.set(m.id, { model: m.model, usage: { ...m.usage } });
    } else if (e.type === "stream_event" && e.event.type === "content_block_delta" && this.current) {
      // The stream counts an answer's own tokens only when it ends. Until then its length stands
      // in, at three characters to a token, so an answer that is cut off counts as well.
      const a = this.answers.get(this.current);
      const d = e.event.delta;
      a.length = (a.length ?? 0) + (d.text ?? d.thinking ?? d.partial_json ?? "").length;
      a.usage.output_tokens = Math.max(a.usage.output_tokens ?? 0, Math.ceil(a.length / 3));
    } else if (e.type === "stream_event" && e.event.type === "message_delta" && this.current) {
      Object.assign(this.answers.get(this.current).usage, e.event.usage);
    } else if (e.type === "result" && typeof e.total_cost_usd === "number") {
      // Claude Code also makes small calls of its own that the stream doesn't show.
      this.extra = Math.max(this.extra, e.total_cost_usd - this.streamed());
    }
  }

  streamed() {
    let sum = 0;
    for (const a of this.answers.values()) sum += cost(a.model, a.usage);
    return sum;
  }

  total() {
    return this.streamed() + this.extra;
  }
}

/// What everything has used, in a file that outlives the runner, and what may still be used. A run
/// writes a line as it opens, at its full limit, and one as it ends, at what it used. One that
/// never ended, because its runner died, goes on counting at its limit.
export class Ledger {
  constructor(file, cap) {
    this.file = file;
    this.cap = cap;
    this.running = new Map();
  }

  /// The last line of every run that this runner isn't running now.
  spent() {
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
  open(id, limit, used) {
    let bound = this.spent() + limit;
    for (const run of this.running.values()) bound += Math.max(run.limit, run.used());
    if (bound > this.cap + 1e-9) {
      throw new Error(`${id} could take the total to $${bound.toFixed(2)}, past the cap of $${this.cap}`);
    }
    const run = `${id} ${randomUUID()}`;
    this.write({ run, state: "open", usd: limit });
    this.running.set(run, { limit, used });
    return run;
  }

  close(run, record) {
    this.write({ run, state: "ended", usd: this.running.get(run).used(), ...record });
    this.running.delete(run);
  }

  write(line) {
    appendFileSync(this.file, JSON.stringify(line) + "\n", { flush: true });
  }
}
