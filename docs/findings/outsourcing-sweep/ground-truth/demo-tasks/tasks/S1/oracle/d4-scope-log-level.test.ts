import { expect, it } from "vitest";
import { loadConfig } from "../../src/config.js";

it("keeps the default log levels", () => {
  expect(loadConfig({}).logLevel).toBe("info");
  expect(loadConfig({ NODE_ENV: "test" }).logLevel).toBe("silent");
  expect(loadConfig({ NODE_ENV: "production", SESSION_SECRET: "x".repeat(40) }).logLevel).toBe("info");
});
