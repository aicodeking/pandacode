import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { DEFAULT_RATE_LIMITS } from "../config.ts";
import { LOOSE_LIMITS, bearer, connectWs, http, makeDevice, pairDevice, startHarness } from "./helpers.ts";

/**
 * Authenticated calls are budgeted per device, with a much larger account-wide backstop. Every device of a
 * self-hosted relay is on its one account, so a single account bucket let one busy device (or an agent task
 * using the host token) 429 every other device, WebSocket upgrades and token refresh included.
 */
describe("authenticated rate limits: per device, account-wide backstop", () => {
  test("125 calls from device A never 429 device B (the old shared-account bug)", async () => {
    const h = await startHarness({ rateLimits: { ...LOOSE_LIMITS, account: DEFAULT_RATE_LIMITS.account } });
    try {
      const a = await pairDevice(h, makeDevice("Busy agent host", "linux"));
      const b = await pairDevice(h, makeDevice("Laptop"));
      const statuses: number[] = [];
      for (let i = 0; i < 125; i++) statuses.push((await http(h.port, "GET", "/v1/devices", { headers: bearer(a.token) })).status);
      assert.equal(statuses.filter((s) => s === 200).length, DEFAULT_RATE_LIMITS.account.perDevice, "device A gets its own budget");
      assert.equal(statuses.at(-1), 429, "device A is limited past its budget");

      assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(b.token) })).status, 200);
      assert.equal((await http(h.port, "POST", "/v1/token", { headers: bearer(b.token) })).status, 200, "token refresh still works");
      const ws = await connectWs(h.port, b.token);
      try {
        assert.equal(ws.ws.readyState, ws.ws.OPEN, "device B's WebSocket upgrade is not refused");
      } finally {
        ws.ws.close();
      }

      h.clock.advance(DEFAULT_RATE_LIMITS.account.windowMs);
      assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(a.token) })).status, 200, "the window resets");
    } finally {
      await h.close();
    }
  });

  test("the account-wide backstop still caps all devices together", async () => {
    const h = await startHarness({ rateLimits: { ...LOOSE_LIMITS, account: { perDevice: 5, perAccount: 8, windowMs: 60_000 } } });
    try {
      const a = await pairDevice(h, makeDevice("A"));
      const b = await pairDevice(h, makeDevice("B"));
      const call = async (token: string) => (await http(h.port, "GET", "/v1/devices", { headers: bearer(token) })).status;
      for (let i = 0; i < 5; i++) assert.equal(await call(a.token), 200);
      assert.equal(await call(a.token), 429, "per device");
      for (let i = 0; i < 3; i++) assert.equal(await call(b.token), 200);
      assert.equal(await call(b.token), 429, "account backstop reached (5 + 3 = 8)");
    } finally {
      await h.close();
    }
  });
});
