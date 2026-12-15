import { expect, it } from "vitest";
import { noticeText } from "../../src/views/layout.js";

it("keeps the existing notices", () => {
  expect(noticeText("cancelled")).toBe("Booking cancelled.");
  expect(noticeText("booked")).toBe("Booking confirmed.");
});
