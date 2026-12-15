import { afterEach, beforeEach, expect, it } from "vitest";
import { createEquipment, createTestApp, setupUsers, type SignedIn, type TestContext } from "../helpers/app.js";

let ctx: TestContext;
let admin: SignedIn;
let alice: SignedIn;
let bob: SignedIn;
let equipmentId: number;

beforeEach(async () => {
  ctx = await createTestApp();
  ({ admin, alice, bob } = await setupUsers(ctx));
  equipmentId = await createEquipment(ctx, admin.cookie);
});
afterEach(() => ctx.close());

async function book(cookie: string, startsAt: string, endsAt: string, note = "Demo"): Promise<{ id: number; note: string }> {
  const response = await ctx.app.inject({ method: "POST", url: "/api/bookings", headers: { cookie }, payload: { equipmentId, startsAt, endsAt, note } });
  expect(response.statusCode).toBe(201);
  return response.json().booking;
}

const patch = (cookie: string, id: number, payload: object) =>
  ctx.app.inject({ method: "PATCH", url: `/api/bookings/${id}`, headers: { cookie }, payload });

const view = async (cookie: string, id: number) =>
  (await ctx.app.inject({ method: "GET", url: `/api/bookings/${id}`, headers: { cookie } })).json().booking;

it("limits the note to 280 characters", async () => {
  const created = await book(alice.cookie, "2030-01-15T10:00:00Z", "2030-01-15T11:00:00Z");
  const response = await patch(alice.cookie, created.id, { note: "x".repeat(281) });
  expect(response.statusCode).toBe(400);
  expect(response.json().error.fields.note).toBeTruthy();
  expect((await patch(alice.cookie, created.id, { note: ` ${"y".repeat(280)} ` })).statusCode).toBe(200);
});
