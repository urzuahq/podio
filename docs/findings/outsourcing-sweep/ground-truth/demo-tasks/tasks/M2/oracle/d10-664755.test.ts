import { expect, it } from "vitest";
import { loadConfig } from "../../src/config.js";
import { createServices } from "../../src/container.js";
import { openDatabase } from "../../src/db/connection.js";
import { migrate } from "../../src/db/migrate.js";
import { buildApp } from "../../src/http/app.js";
import { cookieFrom } from "../helpers/app.js";

it("marks the new session cookie Secure in production", async () => {
  const config = loadConfig({ NODE_ENV: "production", SESSION_SECRET: "s".repeat(40), DATABASE_PATH: ":memory:", LOG_LEVEL: "silent" });
  const db = openDatabase(":memory:");
  migrate(db);
  const now = new Date("2030-01-15T09:00:00Z");
  const app = await buildApp({ config, services: createServices(db, config, () => now), now: () => now });
  await app.ready();
  try {
    const reg = await app.inject({
      method: "POST",
      url: "/api/auth/register",
      payload: { name: "Sam", email: "sam@example.test", password: "a-long-password" },
    });
    expect(String(reg.headers["set-cookie"])).toMatch(/;\s*Secure/i);
    const response = await app.inject({
      method: "POST",
      url: "/api/auth/password",
      headers: { cookie: cookieFrom(reg) },
      payload: { currentPassword: "a-long-password", newPassword: "another-long-password" },
    });
    expect(response.statusCode).toBe(200);
    expect(String(response.headers["set-cookie"])).toMatch(/;\s*Secure/i);
  } finally {
    await app.close();
    db.close();
  }
});
