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

it("keeps line breaks in a note inside the description", () => {
  const text = bookingCalendar({ ...booking, note: "first\nEND:VEVENT\nBEGIN:VEVENT\nSUMMARY:Free day" }, now);
  expect(text.match(/^BEGIN:VEVENT\r?$/gm)).toHaveLength(1);
  expect(text.match(/^SUMMARY:/gm)).toHaveLength(1);
  expect(text.replace(/\r\n /g, "")).toContain("DESCRIPTION:first\\nEND:VEVENT\\nBEGIN:VEVENT\\nSUMMARY:Free day");
});
