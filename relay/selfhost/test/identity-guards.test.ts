import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { adminRequest } from "../admin.ts";
import { proofBindingCode, proofBindingPair } from "../proof.ts";
import {
  type Harness, bearer, connectWs, http, makeDevice, makeKeyedDevice, mintBoundCode, mintCode, openPage, pairDevice, pkce, proofFor, startHarness,
  startOnTunnel, startPair, submit, tunnel, tunnelProof,
} from "./helpers.ts";

/**
 * Review fixes: a registered device id signs in again through the code and pairing routes only with a
 * proof of its private key (and keeps its name); device tokens cannot delete the account or other
 * devices; `approve-code` codes approve only their own request.
 */

const devicesOf = async (h: Harness, token: string) => (await http(h.port, "GET", "/v1/devices", { headers: bearer(token) })).json.devices as any[];

describe("re-registering a known device id", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true }); });
  after(() => h.close());

  test("pair/start for a registered id needs a key proof: id and public key alone get 409", async () => {
    const keyed = makeKeyedDevice("Laptop");
    const { token } = await pairDevice(h, keyed.device);
    // What anyone can read from GET /v1/devices: id, name, platform, public key.
    const listed = (await devicesOf(h, token)).find((d) => d.id === keyed.device.id);
    const copy = { id: listed.id, name: "Laptop (attacker)", platform: listed.platform, publicKey: listed.publicKey };
    const p = pkce();
    const refused = await http(h.port, "POST", "/v1/pair/start", { body: { device: copy, challenge: p.challenge } });
    assert.equal(refused.status, 409);
    assert.equal(refused.json.error, `device is already registered; to connect it again, revoke it first on the server: sudo panda-connect revoke ${keyed.device.id}`);
    // A proof made for another challenge, another id or with another key does not count.
    const other = makeKeyedDevice("Other");
    const forged = [
      proofFor(h, keyed, proofBindingPair(pkce().challenge), copy),
      proofFor(h, other, proofBindingPair(p.challenge), copy),
      "A".repeat(43),
      "not a proof",
    ];
    for (const proof of forged) {
      assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: { device: copy, challenge: p.challenge, proof } })).status, 409, proof);
    }
    // Over the tunnel with the connect secret it is refused just the same: the secret is not the device key.
    const t = tunnel(h);
    assert.equal((await t.post("/v1/pair/start", { device: copy, challenge: p.challenge, secretProof: await tunnelProof(h, p.challenge) })).status, 409);
    assert.equal(((await adminRequest(h.adminPath, { cmd: "pending" })).requests as any[]).length, 0, "nothing was started");
  });

  test("the key's holder re-pairs with a proof; gen and the approved name stay", async () => {
    const keyed = makeKeyedDevice("Desk Mac");
    const first = await pairDevice(h, keyed.device);
    const renamed = { ...keyed.device, name: "Renamed on re-pair" };
    const p = pkce();
    const started = await http(h.port, "POST", "/v1/pair/start", { body: { device: renamed, challenge: p.challenge, proof: proofFor(h, keyed, proofBindingPair(p.challenge)) } });
    assert.equal(started.status, 200, started.text);
    const requestId = started.json.requestId as string;
    const page = await openPage(h, requestId);
    const approved = await submit(h, { request: requestId, csrf: page.csrf, code: await mintBoundCode(h, requestId), action: "approve" }, { cookie: page.cookie });
    assert.equal(approved.status, 200, approved.text);
    const signed = await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier: p.verifier } });
    assert.equal(signed.status, 200, signed.text);
    const row = (await devicesOf(h, signed.json.token)).find((d) => d.id === keyed.device.id);
    assert.equal(row.name, "Desk Mac", "a re-sign-in never replaces the stored name");
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(first.token) })).status, 200, "same gen: the old token still works");
  });

  test("auth/code: a registered id needs a proof bound to the code; refusals leave the code unused", async () => {
    const keyed = makeKeyedDevice("Rack host", "linux");
    const reply = await adminRequest(h.adminPath, { cmd: "sign-in-host", device: keyed.device });
    assert.equal(reply.ok, true);
    const code = await mintCode(h, "enroll-host");
    const renamed = { ...keyed.device, name: "Hijacked host" };
    const plain = await http(h.port, "POST", "/v1/auth/code", { body: { code, device: renamed } });
    assert.equal(plain.status, 409);
    assert.match(plain.json.error, /sudo panda-connect revoke /);
    const wrongBinding = proofFor(h, keyed, proofBindingCode("ABCDE-FGHJK"));
    assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code, device: renamed, proof: wrongBinding } })).status, 409);
    const ok = await http(h.port, "POST", "/v1/auth/code", { body: { code, device: renamed, proof: proofFor(h, keyed, proofBindingCode(code)) } });
    assert.equal(ok.status, 200, ok.text);
    assert.equal((await devicesOf(h, ok.json.token)).find((d) => d.id === keyed.device.id).name, "Rack host");
  });

  test("sign-in-host (admin) re-signs a host in without a proof, and keeps its name", async () => {
    const host = makeDevice("PandaOS host", "linux");
    assert.equal((await adminRequest(h.adminPath, { cmd: "sign-in-host", device: host })).ok, true);
    const again = await adminRequest(h.adminPath, { cmd: "sign-in-host", device: { ...host, name: "New name" } });
    assert.equal(again.ok, true);
    assert.equal((await devicesOf(h, again.token as string)).find((d) => d.id === host.id).name, "PandaOS host");
  });

  test("an id registered after the request started: approving (connectSubmit) refuses with 409", async () => {
    const device = makeDevice("Late twin");
    const { requestId } = await startPair(h, device);
    assert.equal((await adminRequest(h.adminPath, { cmd: "sign-in-host", device })).ok, true);
    const page = await openPage(h, requestId);
    const r = await submit(h, { request: requestId, csrf: page.csrf, code: await mintBoundCode(h, requestId), action: "approve" }, { cookie: page.cookie });
    assert.equal(r.status, 409);
    assert.match(r.text, /already connected to this server/);
    assert.match(r.text, new RegExp(`<code>sudo panda-connect revoke ${device.id}</code>`));
    assert.equal(h.relay.pairing.get(requestId)?.status, "pending", "not approved");
  });

  test("an id registered after approval: polling (authPair) refuses with 409", async () => {
    const device = makeDevice("Approved twin");
    const { requestId, verifier, confirmation } = await startOnTunnel(h, device);
    const t = tunnel(h);
    const page = await t.page(requestId);
    assert.equal((await t.submit({ request: requestId, csrf: page.csrf, confirmation, action: "approve" }, { cookie: page.cookie })).status, 200);
    assert.equal((await adminRequest(h.adminPath, { cmd: "sign-in-host", device })).ok, true);
    const polled = await t.post("/v1/auth/pair", { requestId, verifier });
    assert.equal(polled.status, 409);
    assert.match(polled.json.error, /^device is already registered; /);
  });
});

describe("device tokens and the account", () => {
  let h: Harness;
  before(async () => { h = await startHarness(); });
  after(() => h.close());

  test("DELETE /v1/devices/:id: only the device itself; DELETE /v1/account: never", async () => {
    const a = await pairDevice(h, makeDevice("A"));
    const bDevice = makeDevice("B");
    const b = await pairDevice(h, bDevice);
    const bSocket = await connectWs(h.port, b.token);
    assert.equal((await http(h.port, "DELETE", `/v1/devices/${bDevice.id}`, { headers: bearer(a.token) })).status, 403);
    assert.equal((await http(h.port, "DELETE", "/v1/account", { headers: bearer(a.token) })).status, 403);
    assert.equal((await devicesOf(h, a.token)).length, 2);
    assert.equal((await http(h.port, "DELETE", `/v1/devices/${bDevice.id}`, { headers: bearer(b.token) })).status, 200, "a device signs itself out");
    assert.equal((await bSocket.closed).code, 4001);
    assert.equal((await devicesOf(h, a.token)).length, 1);
    assert.deepEqual(await adminRequest(h.adminPath, { cmd: "delete-account" }), { ok: true });
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(a.token) })).status, 401);
  });
});

describe("bound pairing codes (admin approve-code)", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true }); });
  after(() => h.close());

  test("a bound code approves only its own request", async () => {
    const mine = await startPair(h, makeDevice("Mine"));
    const theirs = await startPair(h, makeDevice("Theirs"));
    const code = await mintBoundCode(h, mine.requestId);
    const theirPage = await openPage(h, theirs.requestId);
    const wrong = await submit(h, { request: theirs.requestId, csrf: theirPage.csrf, code, action: "approve" }, { cookie: theirPage.cookie });
    assert.equal(wrong.status, 403);
    assert.match(wrong.text, /not valid for this request/);
    assert.equal(h.relay.pairing.get(theirs.requestId)?.status, "pending");
    const myPage = await openPage(h, mine.requestId);
    const ok = await submit(h, { request: mine.requestId, csrf: myPage.csrf, code, action: "approve" }, { cookie: myPage.cookie });
    assert.equal(ok.status, 200, ok.text);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: mine.requestId, verifier: mine.verifier } })).status, 200);
  });

  test("approve-code answers with what it binds to; by device id too; unknown ids are refused", async () => {
    const device = makeDevice("Bound by device id");
    const { requestId } = await startPair(h, device);
    const reply = await adminRequest(h.adminPath, { cmd: "approve-code", id: device.id.toUpperCase() });
    assert.equal(reply.ok, true, JSON.stringify(reply));
    assert.match(String(reply.code), /^[0-9A-Z]{5}-[0-9A-Z]{5}$/);
    const request = reply.request as Record<string, unknown>;
    assert.equal(request.requestId, requestId);
    assert.equal(request.name, "Bound by device id");
    assert.match(String(request.fingerprint), /^([0-9A-F]{4} ){7}[0-9A-F]{4}$/);
    assert.equal((await adminRequest(h.adminPath, { cmd: "approve-code", id: makeDevice("x").id })).ok, false);
    assert.equal((await adminRequest(h.adminPath, { cmd: "approve-code" } as never)).ok, false, "needs an id");
  });

  test("approve-code refuses a device id with several pending requests", async () => {
    const device = makeDevice("Twice");
    await startPair(h, device);
    await startOnTunnel(h, device);
    const reply = await adminRequest(h.adminPath, { cmd: "approve-code", id: device.id });
    assert.equal(reply.ok, false);
    assert.match(String(reply.error), /give the request id/);
  });

  test("unbound pair codes still work on the code page off the tunnel (compatibility)", async () => {
    const { requestId } = await startPair(h, makeDevice("Legacy code"));
    const page = await openPage(h, requestId);
    const ok = await submit(h, { request: requestId, csrf: page.csrf, code: await mintCode(h), action: "approve" }, { cookie: page.cookie });
    assert.equal(ok.status, 200);
    assert.match(page.reply.text, new RegExp(`sudo panda-connect approve ${requestId} --grant control`), "the page names the bound command");
    assert.match(page.reply.text, /not tied to this request/);
  });
});
