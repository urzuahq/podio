import { afterEach, beforeEach, expect, it } from "vitest";
import { cookieFrom, createTestApp, registerUser, type TestContext } from "../helpers/app.js";

let ctx: TestContext;
let cookie: string;
beforeEach(async () => {
  ctx = await createTestApp();
  ({ cookie } = await registerUser(ctx, "Sam", "sam@example.test", "a-long-password"));
});
afterEach(() => ctx.close());

const me = (c: string) => ctx.app.inject({ method: "GET", url: "/api/auth/me", headers: { cookie: c } });

it("ends the session used for the change and signs the caller in with a new cookie", async () => {
  const response = await ctx.app.inject({
    method: "POST",
    url: "/api/auth/password",
    headers: { cookie },
    payload: { currentPassword: "a-long-password", newPassword: "another-long-password" },
  });
  expect(response.statusCode).toBe(200);
  expect((await me(cookie)).statusCode).toBe(401);
  const fresh = cookieFrom(response);
  expect(fresh).not.toBe(cookie);
  expect((await me(fresh)).statusCode).toBe(200);
});
