import { expect, it } from "vitest";
import { loadConfig } from "../../src/config.js";

it("accepts exactly 720 hours", () => {
  expect(loadConfig({ SESSION_TTL_HOURS: "720" }).sessionTtlHours).toBe(720);
  expect(() => loadConfig({ SESSION_TTL_HOURS: "721" })).toThrow();
});
