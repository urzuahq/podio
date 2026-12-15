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

it("writes UTC times whatever the server's time zone", () => {
  process.env.TZ = "America/New_York";
  expect(formatIcsDate(new Date("2030-01-15T10:00:00.000Z"))).toBe("20300115T100000Z");
  expect(bookingCalendar(booking, now)).toContain("DTSTART:20300115T100000Z");
  process.env.TZ = "Asia/Kolkata";
  expect(formatIcsDate(new Date("2030-01-15T23:30:00.000Z"))).toBe("20300115T233000Z");
});
