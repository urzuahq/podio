import { afterEach, beforeEach, expect, it } from "vitest";
import { createServices, type Services } from "../../src/container.js";
import type { Db } from "../../src/db/connection.js";
import type { User } from "../../src/types.js";
import { memoryDb } from "../helpers/db.js";

let db: Db;
let services: Services;
let clock: Date;
let alice: User;
let equipmentId: number;
beforeEach(async () => {
  db = memoryDb();
  clock = new Date("2030-01-15T09:00:00Z");
  services = createServices(db, { sessionTtlHours: 1 }, () => clock);
  await services.auth.register({ name: "Ada", email: "ada@example.test", password: "0123456789" });
  alice = await services.auth.register({ name: "Alice", email: "alice@example.test", password: "0123456789" });
  equipmentId = services.equipment.create({ name: "Projector", category: "AV", location: "", description: "" }).id;
});
afterEach(() => db.close());

const at = (iso: string) => new Date(iso);
const slot = (startsAt: string, endsAt: string) => ({ equipmentId, startsAt: at(startsAt), endsAt: at(endsAt), note: "" });
void [alice, slot];

it("refuses a window over a confirmed booking", () => {
  services.bookings.create(alice, slot("2030-01-16T10:00:00Z", "2030-01-16T11:00:00Z"));
  expect(() =>
    services.bookings.scheduleMaintenance(equipmentId, { startsAt: at("2030-01-16T09:00:00Z"), endsAt: at("2030-01-16T10:30:00Z"), reason: "" }),
  ).toThrow(/booking/);
  expect(services.bookings.maintenance(equipmentId)).toEqual([]);
});
