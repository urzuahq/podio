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

it("lists only maintenance that has not ended", () => {
  services.bookings.scheduleMaintenance(equipmentId, { startsAt: at("2030-01-15T10:00:00Z"), endsAt: at("2030-01-15T11:00:00Z"), reason: "past" });
  services.bookings.scheduleMaintenance(equipmentId, { startsAt: at("2030-01-15T12:00:00Z"), endsAt: at("2030-01-15T14:00:00Z"), reason: "current" });
  clock = new Date("2030-01-15T12:30:00Z");
  expect(services.bookings.maintenance(equipmentId).map((w) => w.reason)).toEqual(["current"]);
});
