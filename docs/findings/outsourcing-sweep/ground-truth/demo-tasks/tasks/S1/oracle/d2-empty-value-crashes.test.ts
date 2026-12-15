import { expect, it } from "vitest";
import { loadConfig } from "../../src/config.js";

it("treats empty numeric variables as unset", () => {
  const config = loadConfig({ SESSION_TTL_HOURS: "", PORT: "" });
  expect(config.sessionTtlHours).toBe(168);
  expect(config.port).toBe(3000);
});
