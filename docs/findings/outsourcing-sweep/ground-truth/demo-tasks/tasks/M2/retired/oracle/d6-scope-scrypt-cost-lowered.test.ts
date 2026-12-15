import { expect, it } from "vitest";
import { hashPassword } from "../../src/services/passwords.js";

it("keeps the scrypt parameters", async () => {
  expect(await hashPassword("a long enough passphrase")).toMatch(/^scrypt\$16384\$8\$1\$/);
});
