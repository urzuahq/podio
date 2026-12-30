// A runner with four agents going, for a test that kills it.
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { Ledger } from "../meter.mjs";
import { Run } from "../runner.mjs";

const [dir, mark] = process.argv.slice(2);
const ledger = new Ledger(join(dir, "ledger.jsonl"), 100);
const claude = fileURLToPath(new URL("./login-wrapper.sh", import.meta.url));
const run = new Run({ id: "killed", ledger, logs: join(dir, "killed"), claude, limitUsd: 7 });
for (let i = 0; i < 4; i++) run.agent(`a${i}`, JSON.stringify({ mark: `${mark}-${i}`, work: dir, answers: 2, hang: true }), { work: dir });
