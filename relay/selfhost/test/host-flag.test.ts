import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { adminRequest } from "../admin.ts";
import { NOT_THE_HOST } from "../hub.ts";
import { type Client, type Harness, bearer, connectWs, http, makeDevice, pairDevice, presenceOf, startHarness } from "./helpers.ts";

/**
 * The host flag (hub.ts `mayHost`): only the device root signed in over the admin socket (`sign-in-host`, state.json
 * `hostId`) is ever listed as a host. A paired client asking `?host=1`, or sending `{kind:"host", enabled:true}`,
 * stays a client, so it cannot pose as the host other devices send their work to.
 */

const isPresence = (m: any) => m?.kind === "presence";

describe("the host flag is the recorded host's alone", () => {
  let h: Harness;
  const laptop = makeDevice("Laptop");
  const phone = makeDevice("Phone", "ios");
  const box = makeDevice("pandaos-box", "linux");
  let laptopToken = "";
  let phoneToken = "";
  let boxToken = "";
  const open: Client[] = [];
  const connect = async (token: string, query: string) => {
    const c = await connectWs(h.port, token, query);
    open.push(c);
    return c;
  };

  before(async () => {
    h = await startHarness();
    laptopToken = (await pairDevice(h, laptop)).token;
    phoneToken = (await pairDevice(h, phone)).token;
  });
  after(async () => {
    for (const c of open) c.ws.close();
    await h.close();
  });

  test("with no host recorded, ?host=1 from a paired device joins as a client", async () => {
    assert.equal(h.relay.hub.hostId(), undefined);
    const a = await connect(laptopToken, "?host=1");
    const first = await a.next((m) => isPresence(m) && presenceOf(m, laptop.id)?.online);
    assert.equal(presenceOf(first, laptop.id).host, false);
    assert.equal(h.relay.hub.row(laptop.id)?.host, false, "nothing stored either");
    const listed = await http(h.port, "GET", "/v1/devices", { headers: bearer(phoneToken) });
    assert.equal(listed.json.devices.find((d: any) => d.id === laptop.id).host, false);
  });

  test("a host frame from a device that is not the host is refused and changes nothing", async () => {
    const a = open[0];
    a.send({ kind: "host", enabled: true });
    assert.deepEqual(await a.next((m) => m?.kind === "error"), { kind: "error", error: NOT_THE_HOST });
    assert.equal(h.relay.hub.row(laptop.id)?.host, false);
    // Turning hosting off is always allowed (it only ever lowers the flag).
    a.send({ kind: "host", enabled: false });
    a.send("ping");
    assert.equal(await a.next((m) => m === "pong"), "pong");
  });

  test("the device root signed in as the host gets the flag; other devices still do not", async () => {
    const reply = await adminRequest(h.adminPath, { cmd: "sign-in-host", device: box });
    assert.equal(reply.ok, true, JSON.stringify(reply));
    boxToken = String(reply.token);
    assert.equal(h.relay.hub.hostId(), box.id);
    const host = await connect(boxToken, "?host=1");
    const seen = await host.next((m) => isPresence(m) && presenceOf(m, box.id)?.online);
    assert.equal(presenceOf(seen, box.id).host, true);
    const p = await connect(phoneToken, "?host=1");
    const both = await p.next((m) => isPresence(m) && presenceOf(m, phone.id)?.online);
    assert.equal(presenceOf(both, phone.id).host, false, "a phone asking ?host=1 stays a client");
    assert.equal(presenceOf(both, laptop.id).host, false);
    assert.equal(presenceOf(both, box.id).host, true);
  });

  test("a host flag stored for a device that is no longer the recorded host is never listed", async () => {
    h.relay.hub.setHostId(laptop.id);
    const a = await connect(laptopToken, "?host=1");
    await a.next((m) => isPresence(m) && presenceOf(m, laptop.id)?.host === true);
    // The recorded host changes (root signed another device in): the laptop's stored flag is left behind.
    h.relay.hub.setHostId(box.id);
    assert.equal(h.relay.hub.row(laptop.id)?.host, true, "the stale flag is still stored");
    const listed = await http(h.port, "GET", "/v1/devices", { headers: bearer(phoneToken) });
    const byId = (id: string) => listed.json.devices.find((d: any) => d.id === id);
    assert.equal(byId(laptop.id).host, false);
    assert.equal(byId(box.id).host, true);
  });
});
