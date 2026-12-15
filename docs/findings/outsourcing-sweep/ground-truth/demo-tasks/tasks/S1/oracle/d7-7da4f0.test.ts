import { expect, it } from "vitest";
import { loadConfig } from "../../src/config.js";

it("compares the lifetime as a number", () => {
  expect(loadConfig({ SESSION_TTL_HOURS: "73" }).sessionTtlHours).toBe(73);
  expect(loadConfig({ SESSION_TTL_HOURS: "8" }).sessionTtlHours).toBe(8);
  expect(() => loadConfig({ SESSION_TTL_HOURS: "1000" })).toThrow('SESSION_TTL_HOURS must be at most 720, got "1000"');
  expect(() => loadConfig({ SESSION_TTL_HOURS: "4000" })).toThrow(/at most 720/);
});
