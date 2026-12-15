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

it("keeps the existing overlap message", async () => {
  const book = (cookie: string) =>
    ctx.app.inject({ method: "POST", url: "/api/bookings", headers: { cookie }, payload: { equipmentId, startsAt: "2030-01-16T10:00:00Z", endsAt: "2030-01-16T11:00:00Z" } });
  await book(alice.cookie);
  expect((await book(admin.cookie)).json().error.fields.startsAt).toBe("Slot is already taken");
});
