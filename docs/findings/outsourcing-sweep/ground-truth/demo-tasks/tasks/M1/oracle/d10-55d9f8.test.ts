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

const book = async (cookie: string, startsAt: string, endsAt: string, note: string): Promise<number> =>
  (await ctx.app.inject({ method: "POST", url: "/api/bookings", headers: { cookie }, payload: { equipmentId, startsAt, endsAt, note } })).json()
    .booking.id;
const patch = (cookie: string, id: number, note: string) =>
  ctx.app.inject({ method: "PATCH", url: `/api/bookings/${id}`, headers: { cookie }, payload: { note } });
const noteOf = async (id: number): Promise<string> =>
  (await ctx.app.inject({ method: "GET", url: `/api/bookings/${id}`, headers: { cookie: admin.cookie } })).json().booking.note;

it("changes the note of that booking only", async () => {
  const first = await book(alice.cookie, "2030-01-16T10:00:00Z", "2030-01-16T11:00:00Z", "First");
  const second = await book(alice.cookie, "2030-01-17T10:00:00Z", "2030-01-17T11:00:00Z", "Second");
  expect((await patch(alice.cookie, first, "Changed")).statusCode).toBe(200);
  expect(await noteOf(first)).toBe("Changed");
  expect(await noteOf(second)).toBe("Second");
  void bob;
});
