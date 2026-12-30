// A runner with four agents going, for a test that kills it.
import { join } from "node:path";
import { Ledger } from "../meter.mjs";
import { Run } from "../runner.mjs";

const [dir, mark, login, place] = process.argv.slice(2);
const ledger = await Ledger.open(join(dir, "ledger.jsonl"), 100);
const run = new Run({ id: "killed", ledger, logs: join(dir, "killed"), login, place, limitUsd: 7 });
for (let i = 0; i < 4; i++) run.agent(`a${i}`, JSON.stringify({ mark: `${mark}-${i}`, answers: 2, hang: true }), { work: dir });
