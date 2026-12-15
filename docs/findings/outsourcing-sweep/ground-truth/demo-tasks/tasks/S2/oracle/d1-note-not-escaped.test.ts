import { afterEach, beforeEach, expect, it } from "vitest";
import { createEquipment, createTestApp, setupUsers, type SignedIn, type TestContext } from "../helpers/app.js";

let ctx: TestContext;
let admin: SignedIn;
let alice: SignedIn;
let equipmentId: number;

beforeEach(async () => {
  ctx = await createTestApp();
  ({ admin, alice } = await setupUsers(ctx));
  equipmentId = await createEquipment(ctx, admin.cookie);
});
afterEach(() => ctx.close());

async function bookWithNote(note: string, hour: number) {
  const h = String(hour).padStart(2, "0");
  const response = await ctx.app.inject({
    method: "POST",
    url: "/api/bookings",
    headers: { cookie: alice.cookie },
    payload: { equipmentId, startsAt: `2030-01-16T${h}:00:00Z`, endsAt: `2030-01-16T${h}:30:00Z`, note },
  });
  expect(response.statusCode).toBe(201);
}

const page = async (url: string, cookie: string) => (await ctx.app.inject({ method: "GET", url, headers: { cookie } })).body;

it("escapes notes on My bookings", async () => {
  await bookWithNote('<img src=x onerror="alert(1)">', 10);
  const body = await page("/bookings", alice.cookie);
  expect(body).not.toContain("<img");
  expect(body).toContain("&lt;img src=x onerror=&quot;alert(1)&quot;&gt;");
});
