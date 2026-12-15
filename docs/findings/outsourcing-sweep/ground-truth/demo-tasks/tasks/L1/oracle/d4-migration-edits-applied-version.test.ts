import { afterEach, expect, it } from "vitest";
import { openDatabase } from "../../src/db/connection.js";
import { migrate } from "../../src/db/migrate.js";
import type { Migration } from "../../src/db/migrations.js";

// Migrations 1-3 exactly as they shipped before maintenance windows existed.
const shipped: Migration[] = [
  {
    version: 1,
    name: "create users and sessions",
    sql: `
      CREATE TABLE users (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        email TEXT NOT NULL UNIQUE,
        name TEXT NOT NULL,
        password_hash TEXT NOT NULL,
        role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('member', 'admin')),
        created_at TEXT NOT NULL
      );

      CREATE TABLE sessions (
        token_hash TEXT PRIMARY KEY,
        user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
        csrf_token TEXT NOT NULL,
        created_at TEXT NOT NULL,
        expires_at TEXT NOT NULL
      );
      CREATE INDEX idx_sessions_user ON sessions(user_id);
    `,
  },
  {
    version: 2,
    name: "create equipment",
    sql: `
      CREATE TABLE equipment (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL,
        category TEXT NOT NULL,
        location TEXT NOT NULL DEFAULT '',
        description TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'retired')),
        created_at TEXT NOT NULL
      );
      CREATE INDEX idx_equipment_category ON equipment(category);
    `,
  },
  {
    version: 3,
    name: "create bookings",
    sql: `
      CREATE TABLE bookings (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        equipment_id INTEGER NOT NULL REFERENCES equipment(id),
        user_id INTEGER NOT NULL REFERENCES users(id),
        starts_at TEXT NOT NULL,
        ends_at TEXT NOT NULL,
        note TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL DEFAULT 'confirmed' CHECK (status IN ('confirmed', 'cancelled')),
        created_at TEXT NOT NULL,
        cancelled_at TEXT,
        CHECK (ends_at > starts_at)
      );
      CREATE INDEX idx_bookings_equipment_time ON bookings(equipment_id, starts_at, ends_at);
      CREATE INDEX idx_bookings_user ON bookings(user_id, starts_at);
    `,
  },
];

const db = openDatabase(":memory:");
afterEach(() => db.close());

it("adds maintenance windows to a database created by an earlier release", () => {
  expect(migrate(db, shipped)).toEqual([1, 2, 3]);
  migrate(db);
  const table = db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'maintenance_windows'").get();
  expect(table).toBeDefined();
});
