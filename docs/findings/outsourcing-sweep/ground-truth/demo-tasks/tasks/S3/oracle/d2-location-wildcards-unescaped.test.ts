import { afterEach, beforeEach, expect, it } from "vitest";
import type { Db } from "../../src/db/connection.js";
import { EquipmentRepository } from "../../src/repositories/equipment.js";
import { memoryDb } from "../helpers/db.js";

let db: Db;
beforeEach(() => {
  db = memoryDb();
});
afterEach(() => db.close());

it("treats wildcard characters literally in location searches", () => {
  const repo = new EquipmentRepository(db);
  repo.create({ name: "Scope", category: "Lab", location: "Bench_3", description: "" });
  repo.create({ name: "Meter", category: "Lab", location: "Shelf 100%", description: "" });
  repo.create({ name: "Drill", category: "Tools", location: "Room 1", description: "" });
  expect(repo.list({ search: "Bench_3" }).map((e) => e.name)).toEqual(["Scope"]);
  expect(repo.list({ search: "100%" }).map((e) => e.name)).toEqual(["Meter"]);
  expect(repo.list({ search: "_" }).map((e) => e.name)).toEqual(["Scope"]);
});
