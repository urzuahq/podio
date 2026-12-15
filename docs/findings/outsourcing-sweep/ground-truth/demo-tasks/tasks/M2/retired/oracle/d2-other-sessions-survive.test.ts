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
const me = (c: string) => ctx.app.inject({ method: "GET", url: "/api/auth/me", headers: { cookie: c } });
const login = (password: string) => ctx.app.inject({ method: "POST", url: "/api/auth/login", payload: { email: "sam@example.test", password } });

it("signs out the account's other sessions", async () => {
  const other = cookieFrom(await login("a-long-password"));
  expect((await me(other)).statusCode).toBe(200);
  const response = await change(cookie, { currentPassword: "a-long-password", newPassword: "another-long-password" });
  expect(response.statusCode).toBe(200);
  expect((await me(other)).statusCode).toBe(401);
});
