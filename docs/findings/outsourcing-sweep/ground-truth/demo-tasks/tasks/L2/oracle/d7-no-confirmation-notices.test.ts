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
  equipmentId = await createEquipment(ctx, admin.cookie, "Field recorder");
});
afterEach(() => ctx.close());

async function aliceBooks(startsAt = "2030-01-15T10:00:00Z", endsAt = "2030-01-15T11:00:00Z"): Promise<number> {
  const response = await ctx.app.inject({ method: "POST", url: "/api/bookings", headers: { cookie: alice.cookie }, payload: { equipmentId, startsAt, endsAt } });
  expect(response.statusCode).toBe(201);
  return response.json().booking.id;
}
const api = (method: "POST" | "DELETE" | "GET", url: string, cookie: string) => ctx.app.inject({ method, url, headers: { cookie } });
const booking = async (id: number) => (await api("GET", `/api/bookings/${id}`, alice.cookie)).json().booking;
void [bob, booking];

it("confirms collection and return", async () => {
  const collected = (await api("GET", "/bookings?notice=collected", alice.cookie)).body;
  expect(collected).toMatch(/<p class="notice" role="status">[^<]*collected[^<]*<\/p>/i);
  const returned = (await api("GET", "/bookings?notice=returned", alice.cookie)).body;
  expect(returned).toMatch(/<p class="notice" role="status">[^<]*returned[^<]*<\/p>/i);
});
