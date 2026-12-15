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

it("labels the maintenance table", async () => {
  ctx.services.bookings.scheduleMaintenance(equipmentId, { startsAt: new Date("2030-01-16T08:00:00Z"), endsAt: new Date("2030-01-16T12:00:00Z"), reason: "Lens" });
  const body = (await ctx.app.inject({ method: "GET", url: `/equipment/${equipmentId}`, headers: { cookie: alice.cookie } })).body;
  const start = body.indexOf('id="maintenance-heading"');
  expect(start).toBeGreaterThan(-1);
  const section = body.slice(body.lastIndexOf("<section", start), body.indexOf("</section>", start));
  expect(section).toContain('aria-labelledby="maintenance-heading"');
  expect(section).toMatch(/<caption[^>]*>[^<]*Laser cutter[^<]*<\/caption>/);
  expect(section.match(/<th scope="col">/g)).toHaveLength(3);
});
