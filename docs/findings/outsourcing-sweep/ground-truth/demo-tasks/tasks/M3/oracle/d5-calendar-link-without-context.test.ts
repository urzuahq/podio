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
  equipmentId = await createEquipment(ctx, admin.cookie, "Camera kit");
});
afterEach(() => ctx.close());

const get = (url: string, cookie: string) => ctx.app.inject({ method: "GET", url, headers: { cookie } });
async function aliceBooks(): Promise<number> {
  const response = await ctx.app.inject({
    method: "POST",
    url: "/api/bookings",
    headers: { cookie: alice.cookie },
    payload: { equipmentId, startsAt: "2030-01-15T10:00:00Z", endsAt: "2030-01-15T11:00:00Z", note: "private plans" },
  });
  return response.json().booking.id;
}
void [bob, get, aliceBooks];

it("gives each calendar link a distinct accessible name", async () => {
  await aliceBooks();
  const body = (await get("/bookings", alice.cookie)).body;
  const link = /<a href="\/bookings\/\d+\/calendar\.ics">(.*?)<\/a>/s.exec(body)?.[1] ?? "";
  expect(link).toContain("Add to calendar");
  expect(link).toMatch(/<span class="visually-hidden">[^<]*Camera kit[^<]*<\/span>/);
});
