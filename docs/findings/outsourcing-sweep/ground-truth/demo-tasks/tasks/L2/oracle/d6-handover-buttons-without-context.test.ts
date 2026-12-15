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

it("names the equipment in the Collect and Return buttons", async () => {
  const id = await aliceBooks();
  ctx.clock.now = new Date("2030-01-15T09:50:00Z");
  const before = (await api("GET", "/bookings", alice.cookie)).body;
  expect(before).toMatch(/Collect<span class="visually-hidden">[^<]*Field recorder[^<]*<\/span>/);
  await api("POST", `/api/bookings/${id}/collect`, alice.cookie);
  const after = (await api("GET", "/bookings", alice.cookie)).body;
  expect(after).toMatch(/Return<span class="visually-hidden">[^<]*Field recorder[^<]*<\/span>/);
});
