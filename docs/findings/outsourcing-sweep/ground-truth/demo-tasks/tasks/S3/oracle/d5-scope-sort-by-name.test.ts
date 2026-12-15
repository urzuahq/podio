import { afterEach, beforeEach, expect, it } from "vitest";
import type { Db } from "../../src/db/connection.js";
import { EquipmentRepository } from "../../src/repositories/equipment.js";
import { memoryDb } from "../helpers/db.js";

let db: Db;
beforeEach(() => {
  db = memoryDb();
});
afterEach(() => db.close());

it("still sorts by category, then name", () => {
  const repo = new EquipmentRepository(db);
  repo.create({ name: "Zoom lens", category: "AV", location: "", description: "" });
  repo.create({ name: "Adapter", category: "Photo", location: "", description: "" });
  expect(repo.list().map((e) => e.name)).toEqual(["Zoom lens", "Adapter"]);
});
