import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { adminRequest } from "../admin.ts";
import { STALE_MS } from "../../src/limits.ts";
import { type Client, type Harness, bearer, connectWs, http, makeDevice, pairDevice, presenceOf, startHarness, upgradeStatus } from "./helpers.ts";

const isPresence = (m: any) => m?.kind === "presence";

describe("relay contract (same as the Worker)", () => {
  let h: Harness;
  const mac = makeDevice("Mac");
  const phone = makeDevice("Phone", "ios");
  const offline = makeDevice("Offline");
  let macToken = "";
  let phoneToken = "";
  let a: Client;
  let b: Client;

  before(async () => {
    h = await startHarness();
    macToken = (await pairDevice(h, mac)).token;
    phoneToken = (await pairDevice(h, phone)).token;
    await pairDevice(h, offline);
    // What root's `sign-in-host` records: only this server's own host may carry the host flag (hub.ts `mayHost`).
    h.relay.hub.setHostId(mac.id);
  });
  after(() => h.close());

  test("the recorded host connecting with ?host=1 sets the host flag and broadcasts presence", async () => {
    a = await connectWs(h.port, macToken, "?host=1");
    const first = await a.next(isPresence);
    assert.deepEqual(presenceOf(first, mac.id), { ...presenceOf(first, mac.id), online: true, host: true });
    b = await connectWs(h.port, phoneToken, "?host=0");
    const seenByA = await a.next((m) => isPresence(m) && presenceOf(m, phone.id)?.online);
    assert.equal(presenceOf(seenByA, mac.id).host, true);
    assert.equal(presenceOf(seenByA, offline.id).online, false);
    const list = await http(h.port, "GET", "/v1/devices", { headers: bearer(phoneToken) });
    assert.deepEqual(list.json.devices.map((d: any) => d.name), ["Mac", "Offline", "Phone"]);
    assert.deepEqual(Object.keys(list.json.devices[0]).sort(), ["host", "id", "lastSeen", "name", "online", "platform", "publicKey"]);
  });

  test("ping is answered with pong", async () => {
    a.send("ping");
    assert.equal(await a.next((m) => m === "pong"), "pong");
  });

  test("frames are forwarded with the sender's id as from", async () => {
    a.send({ to: phone.id, body: "sealed", ref: "r1", from: "spoofed" });
    assert.deepEqual(await b.next((m) => m?.body === "sealed"), { from: mac.id, to: phone.id, body: "sealed" });
  });

  test("an offline target gets undeliverable with ref echoed", async () => {
    a.send({ to: offline.id, body: "x", ref: "req-7" });
    assert.deepEqual(await a.next((m) => m?.kind === "undeliverable"), { kind: "undeliverable", to: offline.id, ref: "req-7", reason: "offline" });
  });

  test("malformed and binary frames get an error frame", async () => {
    a.send("not json");
    assert.deepEqual(await a.next((m) => m?.kind === "error"), { kind: "error", error: "frame is not JSON" });
    a.ws.send(Buffer.from([1, 2, 3]), { binary: true });
    assert.deepEqual(await a.next((m) => m?.kind === "error"), { kind: "error", error: "frames must be text" });
  });

  test("a host frame repeating the stored value broadcasts nothing; a change does", async () => {
    a.send({ kind: "host", enabled: true });
    a.send({ kind: "host", enabled: false });
    const off = await b.next((m) => isPresence(m) && presenceOf(m, mac.id).host === false);
    assert.equal(presenceOf(off, mac.id).online, true);
    a.send({ kind: "host", enabled: true });
    const on = await b.next((m) => isPresence(m) && presenceOf(m, mac.id).host === true);
    assert.equal(presenceOf(on, mac.id).host, true);
  });

  test("POST /v1/token returns a fresh working token; other methods 405", async () => {
    h.clock.advance(5_000);
    const r = await http(h.port, "POST", "/v1/token", { headers: bearer(macToken) });
    assert.equal(r.status, 200);
    assert.notEqual(r.json.token, macToken);
    const claims = JSON.parse(Buffer.from(r.json.token.split(".")[0], "base64url").toString());
    assert.equal(claims.acct, h.relay.accountId);
    assert.equal(claims.dev, mac.id);
    assert.equal(claims.iat, Math.floor(h.clock.now() / 1000));
    assert.equal(typeof claims.gen, "number");
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(r.json.token) })).status, 200);
    assert.equal((await http(h.port, "GET", "/v1/token", { headers: bearer(macToken) })).status, 405);
  });

  test("bad tokens get 401; unknown routes 404; plain GET /v1/connect 426", async () => {
    assert.equal((await http(h.port, "GET", "/v1/devices")).status, 401);
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer("x.y") })).status, 401);
    assert.equal((await http(h.port, "GET", "/v1/nope", { headers: bearer(macToken) })).status, 404);
    assert.equal((await http(h.port, "GET", "/v1/connect", { headers: bearer(macToken) })).status, 426);
    assert.equal(await upgradeStatus(h.port, "garbage"), 401);
    assert.equal(await upgradeStatus(h.port, macToken, { host: "evil.example" }), 403);
  });

  test("push registration is stored", async () => {
    const r = await http(h.port, "POST", "/v1/push/devices", { headers: bearer(phoneToken), body: { platform: "ios", token: "apns-token" } });
    assert.equal(r.status, 200);
    assert.equal((await http(h.port, "POST", "/v1/push/devices", { headers: bearer(phoneToken), body: { platform: "pager", token: "x" } })).status, 400);
  });

  test("a reconnect replaces the old socket with 4000", async () => {
    const again = await connectWs(h.port, phoneToken);
    assert.equal((await b.closed).code, 4000);
    b = again;
    await b.next(isPresence);
  });

  test("revoke closes the device's socket with 4001 and kills its tokens", async () => {
    // A device token removes only its own device; other devices are revoked by the admin.
    const other = await http(h.port, "DELETE", `/v1/devices/${phone.id}`, { headers: bearer(macToken) });
    assert.equal(other.status, 403);
    assert.match(other.json.error, new RegExp(`sudo panda-connect revoke ${phone.id}`));
    const r = await http(h.port, "DELETE", `/v1/devices/${phone.id.toUpperCase()}`, { headers: bearer(phoneToken) });
    assert.equal(r.status, 200);
    assert.deepEqual(await b.closed, { code: 4001, reason: "revoked" });
    const p = await a.next((m) => isPresence(m) && !presenceOf(m, phone.id));
    assert.equal(p.devices.length, 2);
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(phoneToken) })).status, 401);
    assert.equal((await http(h.port, "POST", "/v1/token", { headers: bearer(phoneToken) })).status, 401);
    assert.equal(await upgradeStatus(h.port, phoneToken), 401);
    assert.equal((await http(h.port, "DELETE", `/v1/devices/${phone.id}`, { headers: bearer(macToken) })).status, 403, "still not the mac's to remove");
    assert.equal((await http(h.port, "DELETE", "/v1/devices/%E0%A4%A", { headers: bearer(macToken) })).status, 400, "a malformed escape is a bad id");
    assert.equal((await http(h.port, "DELETE", "/v1/devices/not-a-uuid", { headers: bearer(macToken) })).status, 400);
  });

  test("re-pairing a revoked device issues a new gen; old tokens stay dead", async () => {
    const fresh = await pairDevice(h, phone);
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(fresh.token) })).status, 200);
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(phoneToken) })).status, 401);
    phoneToken = fresh.token;
  });
});

describe("stale sockets (fake clock)", () => {
  test(`a socket silent for ${STALE_MS / 1000}s is reaped with 4002 and presence is broadcast`, async () => {
    const h = await startHarness();
    try {
      const x = makeDevice("Pinger");
      const y = makeDevice("Silent");
      const a = await connectWs(h.port, (await pairDevice(h, x)).token);
      const yToken = (await pairDevice(h, y)).token;
      const b = await connectWs(h.port, yToken);
      await a.next((m) => isPresence(m) && presenceOf(m, y.id)?.online);
      h.clock.advance(60_000);
      a.send("ping");
      await a.next((m) => m === "pong");
      h.clock.advance(STALE_MS - 60_000 - 1);
      let list = await http(h.port, "GET", "/v1/devices", { headers: bearer(yToken) });
      assert.equal(list.json.devices.find((d: any) => d.id === y.id).online, true, "not stale one ms before 75 s");
      h.clock.advance(1);
      list = await http(h.port, "GET", "/v1/devices", { headers: bearer(yToken) });
      assert.equal(list.json.devices.find((d: any) => d.id === y.id).online, false);
      assert.equal(list.json.devices.find((d: any) => d.id === x.id).online, true);
      assert.deepEqual(await b.closed, { code: 4002, reason: "no ping" });
      await a.next((m) => isPresence(m) && !presenceOf(m, y.id)?.online);
      a.send({ to: y.id, body: "late", ref: "z" });
      assert.equal((await a.next((m) => m?.kind === "undeliverable")).reason, "offline");
    } finally {
      await h.close();
    }
  });

  test("the periodic sweep reaps without any request", async () => {
    const h = await startHarness({ reapIntervalMs: 20 });
    try {
      const x = makeDevice("Watcher");
      const y = makeDevice("Ghost");
      const a = await connectWs(h.port, (await pairDevice(h, x)).token);
      const b = await connectWs(h.port, (await pairDevice(h, y)).token);
      await a.next((m) => isPresence(m) && presenceOf(m, y.id)?.online);
      h.clock.advance(STALE_MS);
      assert.equal((await b.closed).code, 4002);
      assert.equal((await a.closed).code, 4002, "the watcher never pinged either");
    } finally {
      await h.close();
    }
  });
});

describe("account deletion", () => {
  test("DELETE /v1/account is refused to device tokens; admin delete-account closes every socket with 4001 and removes all devices", async () => {
    const h = await startHarness();
    try {
      const { token } = await pairDevice(h, makeDevice("Owner"));
      const other = await pairDevice(h, makeDevice("Other"));
      const ws = await connectWs(h.port, other.token);
      const refused = await http(h.port, "DELETE", "/v1/account", { headers: bearer(token) });
      assert.equal(refused.status, 403);
      assert.match(refused.json.error, /sudo panda-connect delete-account --yes/);
      assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(token) })).json.devices.length, 2, "nothing was deleted");
      assert.deepEqual(await adminRequest(h.adminPath, { cmd: "delete-account" }), { ok: true });
      assert.equal((await ws.closed).code, 4001);
      assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(token) })).status, 401);
    } finally {
      await h.close();
    }
  });
});
