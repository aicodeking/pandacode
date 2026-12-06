import assert from "node:assert/strict";
import { request } from "node:http";
import { after, before, describe, test } from "node:test";
import { adminRequest } from "../admin.ts";
import type { AuditEvent, AuditFields } from "../audit.ts";
import { PAIR_CLAIM_GRACE_MS, PAIR_TTL_MS } from "../config.ts";
import {
  type Harness, bearer, http, makeDevice, mintCode, openPage, pkce, startHarness, startOnTunnel, startPair, submit, tunnel,
} from "./helpers.ts";

/**
 * `POST /v1/auth/pair` is idempotent for the verifier's holder (pairing.ts `exchange`, pair-routes.ts `authPair`):
 * when the 200 never reaches PandaCode (the SSH tunnel restarting, a proxy timing out), its retry gets the same
 * reply, same token and grant, instead of 410 with the device registered at the relay and unknown to PandaCode.
 */

/**
 * Sends `POST /v1/auth/pair` over the tunnel socket and drops the reply as soon as its status line arrives: the body,
 * and the token in it, never reach the caller. Resolves with that status.
 */
function pollDroppingReply(h: Harness, body: object): Promise<number> {
  const text = JSON.stringify(body);
  return new Promise((resolve, reject) => {
    const req = request({
      socketPath: h.tunnelPath, method: "POST", path: "/v1/auth/pair", agent: false,
      headers: { host: tunnel(h).host, "content-type": "application/json", "content-length": String(Buffer.byteLength(text)) },
    }, (res) => {
      const status = res.statusCode ?? 0;
      res.destroy();
      req.destroy();
      resolve(status);
    });
    req.on("error", reject);
    req.end(text);
  });
}

describe("a lost pairing reply", () => {
  let h: Harness;
  let events: { event: AuditEvent; fields: AuditFields }[] = [];
  let host: { id: string };
  before(async () => {
    h = await startHarness({ tunnel: true, audit: (event, fields) => events.push({ event, fields }) });
    const device = makeDevice("pandaos-box", "linux");
    const signed = await adminRequest(h.adminPath, { cmd: "sign-in-host", device });
    assert.equal(signed.ok, true, JSON.stringify(signed));
    host = device;
  });
  after(() => h.close());

  test("the retry after a dropped 200 gets the same token and grant; the device signs in and is offered Control once", async () => {
    events = [];
    const device = makeDevice("Retry laptop");
    const started = await startOnTunnel(h, device);
    const t = tunnel(h);
    // Root approves with a Control grant (admin.ts `approve`): the only way an approval binds one.
    const approved = await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant: "control" });
    assert.equal(approved.granted, true, JSON.stringify(approved));

    const body = { requestId: started.requestId, verifier: started.verifier };
    assert.equal(await pollDroppingReply(h, body), 200, "the first exchange succeeded at the relay, but its reply is lost");
    assert.ok(h.relay.hub.row(device.id), "the device is registered");
    const offer = h.relay.hub.row(device.id)?.hostGrant;
    assert.ok(offer, "and offered to the host");

    const retry = await t.post("/v1/auth/pair", body);
    assert.equal(retry.status, 200, retry.text);
    assert.equal(retry.json.hostGrant, "control");
    assert.deepEqual(retry.json.host, { id: host.id, name: "pandaos-box" });
    const again = await t.post("/v1/auth/pair", body);
    assert.equal(again.status, 200);
    assert.equal(again.json.token, retry.json.token, "every retry gets the very same token");
    const devices = await http(h.port, "GET", "/v1/devices", { headers: bearer(retry.json.token) });
    assert.equal(devices.status, 200, "and it works");

    assert.equal(events.filter((e) => e.event === "device.registered" || e.event === "device.re-registered").length, 1, "signed in once");
    assert.deepEqual(h.relay.hub.row(device.id)?.hostGrant, offer, "the offer is made once, not renewed by a retry");

    // Only the verifier's holder gets it: another or no verifier is refused, as before the claim.
    assert.equal((await t.post("/v1/auth/pair", { requestId: started.requestId, verifier: pkce().verifier })).status, 403);
    assert.equal((await t.post("/v1/auth/pair", { requestId: started.requestId })).status, 400);
    // The approval page still says approved; nothing can approve or deny it again.
    assert.match((await t.page(started.requestId)).reply.text, /Device approved/);
    // Kept past the request's own expiry for the claim grace (a reply lost just before it), then gone.
    h.clock.advance(PAIR_TTL_MS);
    const late = await t.post("/v1/auth/pair", body);
    assert.equal(late.status, 200, "replayed within the grace after expiry");
    assert.equal(late.json.token, retry.json.token);
    h.clock.advance(PAIR_CLAIM_GRACE_MS);
    assert.equal((await t.post("/v1/auth/pair", body)).status, 410);
  });

  test("a reply lost just before expiry: the retry within the grace still gets it; a pending request gets no grace", async () => {
    const device = makeDevice("Late claim");
    const started = await startOnTunnel(h, device);
    const unclaimed = await startOnTunnel(h, makeDevice("Never claimed"));
    const t = tunnel(h);
    assert.equal((await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant: "none" })).ok, true);
    assert.equal((await adminRequest(h.adminPath, { cmd: "approve", id: unclaimed.requestId, grant: "none" })).ok, true);
    h.clock.advance(PAIR_TTL_MS - 1_000);
    const body = { requestId: started.requestId, verifier: started.verifier };
    assert.equal(await pollDroppingReply(h, body), 200, "claimed one second before expiry, its reply lost");
    h.clock.advance(PAIR_CLAIM_GRACE_MS);
    const retry = await t.post("/v1/auth/pair", body);
    assert.equal(retry.status, 200, retry.text);
    assert.equal(typeof retry.json.token, "string");
    // An approved request nobody claimed expires on time: the grace is for replies, not for signing in late.
    assert.equal((await t.post("/v1/auth/pair", { requestId: unclaimed.requestId, verifier: unclaimed.verifier })).status, 410);
    h.clock.advance(1_000);
    assert.equal((await t.post("/v1/auth/pair", body)).status, 410, "gone at expiry plus grace");
  });

  test("on the code page too: a retry of an exchanged request gets the same reply", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Code retry"));
    const page = await openPage(h, requestId);
    assert.equal((await submit(h, { request: requestId, csrf: page.csrf, code: await mintCode(h), action: "approve" }, { cookie: page.cookie })).status, 200);
    const first = await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } });
    const second = await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } });
    assert.equal(first.status, 200);
    assert.deepEqual(second.json, first.json);
  });

  test("a claimed request frees its pool slot and survives a flood of closed requests", async () => {
    const small = await startHarness({ tunnel: true, pendingLimits: { perListener: 3, perClient: 1000, perSubnet: 1000 } });
    try {
      await keptClaim(small);
    } finally {
      await small.close();
    }
  });
});

/** One claimed request in a pool that keeps only three closed records. */
async function keptClaim(h: Harness): Promise<void> {
  const started = await startOnTunnel(h, makeDevice("Kept claim"));
  const t = tunnel(h);
  const page = await t.page(started.requestId);
  await t.submit({ request: started.requestId, csrf: page.csrf, confirmation: started.confirmation, action: "approve" }, { cookie: page.cookie });
  const body = { requestId: started.requestId, verifier: started.verifier };
  const first = await t.post("/v1/auth/pair", body);
  assert.equal(first.status, 200);
  assert.equal(h.relay.pairing.get(started.requestId)?.status, "claimed");
  assert.ok(!h.relay.pairing.pending().some((r) => r.id === started.requestId));
  // More cancelled requests than the pool keeps closed records for push out older ones, never the claim.
  for (let i = 0; i < 10; i++) {
    const other = await startOnTunnel(h, makeDevice(`Cancelled ${i}`));
    assert.equal((await t.post("/v1/pair/cancel", { requestId: other.requestId, verifier: other.verifier })).status, 200);
  }
  assert.equal((await t.post("/v1/auth/pair", body)).json.token, first.json.token);
}

describe("a sign-in that throws after registering the device", () => {
  test("the retry of the same request signs it in (not 409); another unproven request for that id still gets 409", async () => {
    let failNext = true;
    // The audit line is written after the device is registered and before the token is minted: failing it once is a
    // sign-in that registered the device, then threw.
    const h = await startHarness({
      tunnel: true,
      audit: (event) => {
        if (event === "device.registered" && failNext) {
          failNext = false;
          throw new Error("disk full");
        }
      },
    });
    try {
      const device = makeDevice("Thrown");
      const started = await startOnTunnel(h, device);
      const t = tunnel(h);
      assert.equal((await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant: "none" })).ok, true);
      const body = { requestId: started.requestId, verifier: started.verifier };
      const failed = await t.post("/v1/auth/pair", body);
      assert.equal(failed.status, 500, failed.text);
      assert.ok(h.relay.hub.row(device.id), "the device was registered before the throw");
      assert.equal(h.relay.pairing.get(started.requestId)?.status, "approved", "the claim was given back");

      const retry = await t.post("/v1/auth/pair", body);
      assert.equal(retry.status, 200, retry.text);
      assert.equal(typeof retry.json.token, "string");
      const devices = await http(h.port, "GET", "/v1/devices", { headers: bearer(retry.json.token) });
      assert.equal(devices.status, 200, "the token works");
      const again = await t.post("/v1/auth/pair", body);
      assert.equal(again.json.token, retry.json.token, "and is replayed like any other claim");

      // Only that request: a fresh, unproven request for the now registered id is still refused.
      const other = await http(h.port, "POST", "/v1/pair/start", { body: { device: { ...makeDevice("Copycat"), id: device.id, publicKey: device.publicKey }, challenge: pkce().challenge } });
      assert.equal(other.status, 409, other.text);
    } finally {
      await h.close();
    }
  });
});
