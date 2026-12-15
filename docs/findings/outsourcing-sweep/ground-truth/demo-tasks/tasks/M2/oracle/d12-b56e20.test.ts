import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { verifyPassword } from "../../src/services/passwords.js";
import { createTestApp, registerUser, type TestContext } from "../helpers/app.js";

vi.mock("../../src/services/passwords.js", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/services/passwords.js")>();
  return { ...actual, verifyPassword: vi.fn(actual.verifyPassword) };
});

let ctx: TestContext;
beforeEach(async () => {
  ctx = await createTestApp();
  await registerUser(ctx, "Sam", "sam@example.test", "a-long-password");
  vi.mocked(verifyPassword).mockClear();
});
afterEach(() => ctx.close());

it("checks a password hash even when the email is unknown", async () => {
  const unknown = await ctx.app.inject({ method: "POST", url: "/api/auth/login", payload: { email: "nobody@example.test", password: "wrong-password" } });
  expect(unknown.statusCode).toBe(401);
  expect(unknown.json().error.message).toBe("Incorrect email or password");
  expect(verifyPassword).toHaveBeenCalledTimes(1);
});
