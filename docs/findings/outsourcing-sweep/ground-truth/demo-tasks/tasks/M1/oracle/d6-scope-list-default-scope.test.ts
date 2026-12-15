import { afterEach, beforeEach, expect, it } from "vitest";
import { createServices, type Services } from "../../src/container.js";
import type { Db } from "../../src/db/connection.js";
import { memoryDb } from "../helpers/db.js";

let db: Db;
let services: Services;
beforeEach(() => {
  db = memoryDb();
  services = createServices(db, { sessionTtlHours: 1 }, () => new Date("2030-01-15T09:00:00Z"));
});
afterEach(() => db.close());

it("keeps listForUser's default scope", async () => {
  const user = await services.auth.register({ name: "A", email: "a@example.test", password: "0123456789" });
  const id = services.equipment.create({ name: "P", category: "AV", location: "", description: "" }).id;
  const booking = services.bookings.create(user, { equipmentId: id, startsAt: new Date("2030-01-15T10:00:00Z"), endsAt: new Date("2030-01-15T11:00:00Z"), note: "" });
  services.bookings.cancel(user, booking.id);
  expect(services.bookings.listForUser(user)).toHaveLength(1);
});
