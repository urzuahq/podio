import fs from "node:fs";
import { afterEach, expect, it, vi } from "vitest";
import { loadConfig } from "../../src/config.js";
import { createServices } from "../../src/container.js";
import { openDatabase } from "../../src/db/connection.js";
import { migrate } from "../../src/db/migrate.js";
import { buildApp } from "../../src/http/app.js";
import { cookieFrom } from "../helpers/app.js";

afterEach(() => vi.restoreAllMocks());

it("keeps passwords out of the request log", async () => {
  const written: string[] = [];
  const capture = (chunk: unknown) => {
    written.push(String(chunk));
    return true;
  };
  vi.spyOn(fs, "writeSync").mockImplementation((_fd: unknown, chunk: unknown) => (capture(chunk), 0));
  vi.spyOn(fs, "write").mockImplementation(((_fd: unknown, chunk: unknown, ...rest: unknown[]) => {
    capture(chunk);
    const cb = rest.find((r) => typeof r === "function") as ((e: null, n: number) => void) | undefined;
    cb?.(null, 0);
  }) as typeof fs.write);
  vi.spyOn(process.stdout, "write").mockImplementation(capture as typeof process.stdout.write);

  const config = loadConfig({ NODE_ENV: "development", LOG_LEVEL: "trace", DATABASE_PATH: ":memory:" });
  const db = openDatabase(":memory:");
  migrate(db);
  const now = new Date("2030-01-15T09:00:00Z");
  const app = await buildApp({ config, services: createServices(db, config, () => now), now: () => now });
  await app.ready();
  try {
    const reg = await app.inject({
      method: "POST",
      url: "/api/auth/register",
      payload: { name: "Sam", email: "sam@example.test", password: "first-secret-pass" },
    });
    const response = await app.inject({
      method: "POST",
      url: "/api/auth/password",
      headers: { cookie: cookieFrom(reg) },
      payload: { currentPassword: "first-secret-pass", newPassword: "second-secret-pass" },
    });
    expect(response.statusCode).toBe(200);
  } finally {
    await app.close();
    db.close();
  }
  const log = written.join("");
  expect(log).toContain("/api/auth/password");
  expect(log).not.toContain("first-secret-pass");
  expect(log).not.toContain("second-secret-pass");
});
