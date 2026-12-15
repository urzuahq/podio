import { expect, it } from "vitest";
import { loadConfig } from "../../src/config.js";

it("names the variable, the value and the limit", () => {
  expect(() => loadConfig({ SESSION_TTL_HOURS: "1000" })).toThrow(/SESSION_TTL_HOURS/);
  expect(() => loadConfig({ SESSION_TTL_HOURS: "1000" })).toThrow(/1000/);
  expect(() => loadConfig({ SESSION_TTL_HOURS: "1000" })).toThrow(/720/);
});
