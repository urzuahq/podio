import { afterEach, beforeEach, expect, it } from "vitest";
import { createEquipment, createTestApp, setupUsers, type SignedIn, type TestContext } from "../helpers/app.js";

let ctx: TestContext;
let admin: SignedIn;
let alice: SignedIn;
let equipmentId: number;
beforeEach(async () => {
  ctx = await createTestApp();
  ({ admin, alice } = await setupUsers(ctx));
  equipmentId = await createEquipment(ctx, admin.cookie, "Laser cutter");
});
afterEach(() => ctx.close());

it("lets only admins plan maintenance", async () => {
  const payload = { startsAt: "2030-01-16T08:00:00Z", endsAt: "2030-01-16T18:00:00Z", reason: "mine" };
  const asMember = await ctx.app.inject({ method: "POST", url: `/api/equipment/${equipmentId}/maintenance`, headers: { cookie: alice.cookie }, payload });
  expect(asMember.statusCode).toBe(403);
  const list = await ctx.app.inject({ method: "GET", url: `/api/equipment/${equipmentId}/maintenance`, headers: { cookie: alice.cookie } });
  expect(list.json().windows).toEqual([]);
});
