import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { DEFAULT_RATE_LIMITS, MAX_PENDING_PER_LISTENER } from "../config.ts";
import { adminRequest } from "../admin.ts";
import { laneKey } from "../pair-routes.ts";
import { DEFAULT_PENDING_LIMITS } from "../pairing.ts";
import { laneLimits } from "../server.ts";
import { makeDevice, pkce, startHarness, startOnTunnel, tunnel, tunnelProof } from "./helpers.ts";

/**
 * Every tunnel peer shares one address, so the tunnel's codeless traffic is kept apart per request id and per device
 * key: one local user of the connect secret can neither 429 another request's approval page (pair-routes.ts `laneKey`)
 * nor hold the codeless pool (pairing.ts `starterOf`, config.ts MAX_CODELESS_PER_KEY).
 */

describe("the tunnel-page budget counts per request id", () => {
  test("reloading one request's page until 429 leaves another request's page working", async () => {
    const h = await startHarness({ tunnel: true, rateLimits: DEFAULT_RATE_LIMITS });
    try {
      const t = tunnel(h);
      const mine = await startOnTunnel(h, makeDevice("Flooder"));
      const theirs = await startOnTunnel(h, makeDevice("Victim"));
      const { perIp } = DEFAULT_RATE_LIMITS.auth;
      for (let i = 0; i < perIp; i++) assert.equal((await t.page(mine.requestId)).reply.status, 200);
      assert.equal((await t.page(mine.requestId)).reply.status, 429, "the flooded page is limited");
      // Wrong answers on the flooded request's form spend that request's budget only, too.
      assert.equal((await t.submit({ request: mine.requestId, csrf: "x", confirmation: "ZZZ-ZZZ", action: "approve" })).status, 429);
      const page = await t.page(theirs.requestId);
      assert.equal(page.reply.status, 200, "another request's page has its own budget");
      const approved = await t.submit({ request: theirs.requestId, csrf: page.csrf, confirmation: theirs.confirmation, action: "approve" }, { cookie: page.cookie });
      assert.equal(approved.status, 200, approved.text);
      assert.equal((await t.post("/v1/auth/pair", { requestId: theirs.requestId, verifier: theirs.verifier })).status, 200);
    } finally {
      await h.close();
    }
  });

  test("lane keys and the lane's global bucket", () => {
    assert.equal(laneKey("tunnel-page", "tunnel:ssh-tunnel", "r1"), "tunnel:ssh-tunnel#r1");
    assert.equal(laneKey("tunnel-secret", "tunnel:ssh-tunnel", "r1"), "tunnel:ssh-tunnel");
    assert.equal(laneKey("tcp", "tcp:127.0.0.1", "r1"), "tcp:127.0.0.1");
    const small = { ...DEFAULT_RATE_LIMITS, auth: { perIp: 10, global: 50, windowMs: 60_000 } };
    assert.equal(laneLimits("tunnel-page", small).auth.global, 10 * MAX_PENDING_PER_LISTENER, "a full codeless pool of pages fits");
    assert.equal(laneLimits("tunnel-page", DEFAULT_RATE_LIMITS).auth.global, Math.max(DEFAULT_RATE_LIMITS.auth.global, 10 * MAX_PENDING_PER_LISTENER));
    assert.equal(laneLimits("tunnel", small), small, "other lanes keep their limits");
  });
});

describe("the codeless pool counts device keys", () => {
  /** A codeless start (connect-secret proof) for `device`; the raw reply. */
  async function codelessStart(h: Awaited<ReturnType<typeof startHarness>>, device: ReturnType<typeof makeDevice>) {
    const p = pkce();
    return tunnel(h).post("/v1/pair/start", { device, challenge: p.challenge, secretProof: await tunnelProof(h, p.challenge) });
  }

  test("one key holds one waiting request: another device id with that key is refused, the same one replaces it", async () => {
    const h = await startHarness({ tunnel: true, pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const device = makeDevice("Mine");
      const first = await codelessStart(h, device);
      assert.equal(first.status, 200, first.text);
      const sameKey = await codelessStart(h, { ...makeDevice("Copy"), publicKey: device.publicKey });
      assert.equal(sameKey.status, 429);
      assert.match(sameKey.text, /a pairing request for this device key is already waiting/);
      const again = await codelessStart(h, device);
      assert.equal(again.status, 200, "PandaCode starting again for its own device replaces its request");
      assert.equal(h.relay.pairing.get(first.json.requestId), undefined);
      assert.equal(h.relay.pairing.get(again.json.requestId)?.status, "pending");
    } finally {
      await h.close();
    }
  });

  test("a pool filled with many keys never locks a fresh key out: the oldest waiting request goes, approved ones stay", async () => {
    const h = await startHarness({ tunnel: true, pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const approved = await startOnTunnel(h, makeDevice("Approved first"));
      assert.equal((await adminRequest(h.adminPath, { cmd: "approve", id: approved.requestId, grant: "none" })).ok, true);
      const flood: string[] = [];
      for (let i = 1; i < MAX_PENDING_PER_LISTENER; i++) {
        h.clock.advance(1);
        const r = await codelessStart(h, makeDevice(`Flood ${i}`));
        assert.equal(r.status, 200, r.text);
        flood.push(r.json.requestId);
      }
      h.clock.advance(1);
      const fresh = await codelessStart(h, makeDevice("Fresh PandaCode"));
      assert.equal(fresh.status, 200, "a full codeless pool still takes a fresh key");
      assert.equal(h.relay.pairing.get(flood[0]), undefined, "the oldest waiting request made room");
      assert.equal(h.relay.pairing.get(flood[1])?.status, "pending");
      assert.equal(h.relay.pairing.get(approved.requestId)?.status, "approved", "an approved request is never evicted");
      assert.equal((await tunnel(h).post("/v1/auth/pair", { requestId: approved.requestId, verifier: approved.verifier })).status, 200);
    } finally {
      await h.close();
    }
  });
});
