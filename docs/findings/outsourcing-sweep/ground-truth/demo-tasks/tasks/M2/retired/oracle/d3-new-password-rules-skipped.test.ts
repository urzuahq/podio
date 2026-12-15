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

it("applies the registration length rules to the new password", async () => {
  const short = await change(cookie, { currentPassword: "a-long-password", newPassword: "123456789" });
  expect(short.statusCode).toBe(400);
  expect(short.json().error.fields.newPassword).toBeTruthy();
  const long = await change(cookie, { currentPassword: "a-long-password", newPassword: "x".repeat(201) });
  expect(long.statusCode).toBe(400);
  expect((await login("a-long-password")).statusCode).toBe(200);
});
