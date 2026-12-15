import { afterEach, beforeEach, expect, it } from "vitest";
import { cookieFrom, createTestApp, registerUser, type TestContext } from "../helpers/app.js";

let ctx: TestContext;
let cookie: string;
beforeEach(async () => {
  ctx = await createTestApp();
  ({ cookie } = await registerUser(ctx, "Sam", "sam@example.test", "a-long-password"));
});
afterEach(() => ctx.close());

const change = (c: string, payload: object) => ctx.app.inject({ method: "POST", url: "/api/auth/password", headers: { cookie: c }, payload });
const login = (password: string) => ctx.app.inject({ method: "POST", url: "/api/auth/login", payload: { email: "sam@example.test", password } });

it("signs in with exactly the new password", async () => {
  const response = await change(cookie, { currentPassword: "a-long-password", newPassword: "  padded passphrase  " });
  expect(response.statusCode).toBe(200);
  expect((await login("  padded passphrase  ")).statusCode).toBe(200);
  expect((await login("padded passphrase")).statusCode).toBe(401);
  void cookieFrom;
});
