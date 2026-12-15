import { afterEach, expect, it } from "vitest";
import type { BookingDetail } from "../../src/types.js";
import { bookingCalendar, foldLine, formatIcsDate } from "../../src/util/ics.js";

const booking: BookingDetail = {
  id: 7,
  equipmentId: 3,
  userId: 2,
  startsAt: "2030-01-15T10:00:00.000Z",
  endsAt: "2030-01-15T11:30:00.000Z",
  note: "",
  status: "confirmed",
  createdAt: "2030-01-10T08:00:00.000Z",
  cancelledAt: null,
  equipmentName: "Projector A",
  userName: "Alice",
};
const now = new Date("2030-01-14T12:00:00Z");
const zone = process.env.TZ;
afterEach(() => {
  if (zone === undefined) delete process.env.TZ;
  else process.env.TZ = zone;
});
void [bookingCalendar, foldLine, formatIcsDate, booking, now];

it("folds by octets and never splits a character", () => {
  const note = "Réservé pour l'équipe vidéo, salle polyvalente, étage élevé ".repeat(3) + "🎥".repeat(10);
  const text = bookingCalendar({ ...booking, note }, now);
  for (const line of text.split("\r\n")) expect(Buffer.byteLength(line)).toBeLessThanOrEqual(75);
  expect(text).not.toContain("�");
  const unfolded = text.replace(/\r\n /g, "");
  expect(unfolded).toContain("🎥".repeat(10));
  expect(foldLine("x".repeat(75))).toBe("x".repeat(75));
});
