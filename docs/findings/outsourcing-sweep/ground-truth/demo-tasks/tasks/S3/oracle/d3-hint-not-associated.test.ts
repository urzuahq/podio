import { afterEach, beforeEach, expect, it } from "vitest";
import { createTestApp, setupUsers, type SignedIn, type TestContext } from "../helpers/app.js";

let ctx: TestContext;
let alice: SignedIn;
beforeEach(async () => {
  ctx = await createTestApp();
  ({ alice } = await setupUsers(ctx));
});
afterEach(() => ctx.close());

it("ties the search hint to the search field", async () => {
  const body = (await ctx.app.inject({ method: "GET", url: "/equipment", headers: { cookie: alice.cookie } })).body;
  const input = /<input id="f-search"[^>]*>/.exec(body)?.[0] ?? "";
  const ref = /aria-describedby="([^"]+)"/.exec(input)?.[1];
  expect(ref).toBeTruthy();
  const hint = new RegExp(`<p[^>]*id="${ref}"[^>]*>([^<]*)</p>`).exec(body)?.[1] ?? "";
  expect(hint).toMatch(/location/i);
});
