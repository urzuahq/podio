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

it("links each booking to its own calendar file", async () => {
  const first = await createEquipment(ctx, admin.cookie, "Projector");
  const second = await createEquipment(ctx, admin.cookie, "Camera");
  await bookAs(bob.cookie, first, "2030-01-15T10:00");
  await bookAs(bob.cookie, first, "2030-01-17T10:00");
  const id = await bookAs(alice.cookie, second, "2030-01-16T10:00", "Alice's booking");
  expect(id).not.toBe(second);
  const page = (await get("/bookings", alice.cookie)).body;
  const href = /href="(\/bookings\/\d+\/calendar\.ics)"/.exec(page)?.[1] as string;
  expect(href).toBe(`/bookings/${id}/calendar.ics`);
  const file = await get(href, alice.cookie);
  expect(file.statusCode).toBe(200);
  expect(file.body).toContain("SUMMARY:Camera\r\n");
});
