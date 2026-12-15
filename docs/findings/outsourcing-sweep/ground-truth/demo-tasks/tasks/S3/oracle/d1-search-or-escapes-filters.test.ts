import { afterEach, beforeEach, expect, it } from "vitest";
import type { Db } from "../../src/db/connection.js";
import { EquipmentRepository } from "../../src/repositories/equipment.js";
import { memoryDb } from "../helpers/db.js";

let db: Db;
beforeEach(() => {
  db = memoryDb();
});
afterEach(() => db.close());

it("keeps status and category filters when the search matches a location or description", () => {
  const repo = new EquipmentRepository(db);
  repo.create({ name: "Projector", category: "AV", location: "Studio", description: "" });
  const old = repo.create({ name: "Old camera", category: "Photo", location: "Studio", description: "studio use" });
  repo.setStatus(old.id, "retired");
  expect(repo.list({ search: "studio", status: "active" }).map((e) => e.name)).toEqual(["Projector"]);
  expect(repo.list({ search: "studio", category: "Photo", status: "active" })).toEqual([]);
  expect(repo.list({ search: "studio", category: "AV" }).map((e) => e.name)).toEqual(["Projector"]);
});
