import type { LightMyRequestResponse } from "fastify";
import { afterEach, beforeEach, expect, it } from "vitest";
import { createEquipment, createTestApp, setupUsers, type SignedIn, type TestContext } from "../helpers/app.js";

let ctx: TestContext;
let admin: SignedIn;
let alice: SignedIn;
let bob: SignedIn;
beforeEach(async () => {
  ctx = await createTestApp();
  ({ admin, alice, bob } = await setupUsers(ctx));
});
afterEach(() => ctx.close());

const get = (url: string, cookie: string) => ctx.app.inject({ method: "GET", url, headers: { cookie } });
function csrfFrom(response: LightMyRequestResponse): string {
  return /name="_csrf" value="([^"]+)"/.exec(response.body)?.[1] as string;
}
async function bookAs(cookie: string, equipmentId: number, startsAt: string, note = ""): Promise<number> {
  const token = csrfFrom(await get("/equipment", cookie));
  const endsAt = startsAt.replace("T10:", "T11:");
  await ctx.app.inject({
    method: "POST",
    url: "/bookings",
    headers: { cookie, "content-type": "application/x-www-form-urlencoded" },
    payload: new URLSearchParams({ _csrf: token, equipmentId: String(equipmentId), startsAt, endsAt, note }).toString(),
  });
  const mine = await ctx.app.inject({ method: "GET", url: "/api/bookings", headers: { cookie } });
  const ids = mine.json().bookings.map((b: { id: number }) => b.id) as number[];
  return Math.max(...ids);
}

it("keeps the calendar file out of shared caches", async () => {
  const equipmentId = await createEquipment(ctx, admin.cookie);
  const id = await bookAs(alice.cookie, equipmentId, "2030-01-15T10:00", "Door code 4471");
  const response = await get(`/bookings/${id}/calendar.ics`, alice.cookie);
  expect(response.statusCode).toBe(200);
  expect(String(response.headers["cache-control"] ?? "")).not.toMatch(/public|s-maxage/i);
  void bob;
});
