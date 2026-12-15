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

it("leaves the All bookings page unchanged", async () => {
  await bookWithNote("Tripod too", 10);
  const body = await page("/admin/bookings", admin.cookie);
  expect(body).not.toContain("Note");
  expect(body).not.toContain("Tripod too");
});
