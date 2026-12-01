import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { adminRequest, parseAdminCommand } from "../admin.ts";
import { STATE_FILE } from "../config.ts";
import { PROOF_BINDING_SIGN_IN_HOST } from "../proof.ts";
import { bearer, http, makeDevice, makeKeyedDevice, pairDevice, proofFor, startHarness } from "./helpers.ts";

/**
 * The admin socket's `sign-in-host` signs a registered device id in again only when it is the host that
 * `sign-in-host` itself recorded, or with a key proof: an agent-user task that chooses the device JSON fed
 * to host enrollment must not get a token for the owner's paired laptop by planting its (public) id and key.
 */

const signInHost = (adminPath: string, device: object) => adminRequest(adminPath, { cmd: "sign-in-host", device } as never);

describe("sign-in-host and registered device ids", () => {
  test("a registered id that is not the recorded host is refused, and its token stays unissued", async () => {
    const h = await startHarness();
    try {
      const laptop = makeDevice("Owner laptop");
      await pairDevice(h, laptop);
      const reply = await signInHost(h.adminPath, laptop);
      assert.equal(reply.ok, false, JSON.stringify(reply));
      assert.equal(reply.status, 409);
      assert.match(String(reply.error), /^device is already registered/);
      assert.ok(String(reply.error).includes(`sudo panda-connect revoke ${laptop.id}`));
      assert.equal(reply.token, undefined);
      // The laptop did not become the recorded host either.
      assert.equal(h.relay.hub.hostId(), undefined);
    } finally {
      await h.close();
    }
  });

  test("a fresh id is signed in and recorded as the host; the same host re-enrolls", async () => {
    const h = await startHarness();
    try {
      const host = makeDevice("PandaOS host", "linux");
      const first = await signInHost(h.adminPath, host);
      assert.equal(first.ok, true, JSON.stringify(first));
      assert.equal(h.relay.hub.hostId(), host.id);
      const again = await signInHost(h.adminPath, host);
      assert.equal(again.ok, true, JSON.stringify(again));
      assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(again.token as string) })).status, 200);
    } finally {
      await h.close();
    }
  });

  test("the recorded host survives a restart", async () => {
    const dir = mkdtempSync("/tmp/pdr-");
    const host = makeDevice("PandaOS host", "linux");
    const h1 = await startHarness({ dir });
    try {
      assert.equal((await signInHost(h1.adminPath, host)).ok, true);
    } finally {
      await h1.close();
    }
    const saved = JSON.parse(readFileSync(join(dir, "state", STATE_FILE), "utf8"));
    assert.equal(saved.hostId, host.id);
    const h2 = await startHarness({ dir });
    try {
      assert.equal((await signInHost(h2.adminPath, host)).ok, true);
    } finally {
      await h2.close();
    }
  });

  test("a new host id moves the record: the old host id is then refused like any other device", async () => {
    const h = await startHarness();
    try {
      const oldHost = makeDevice("Old host", "linux");
      const newHost = makeDevice("New host", "linux");
      assert.equal((await signInHost(h.adminPath, oldHost)).ok, true);
      assert.equal((await signInHost(h.adminPath, newHost)).ok, true);
      assert.equal(h.relay.hub.hostId(), newHost.id);
      assert.equal((await signInHost(h.adminPath, oldHost)).status, 409);
    } finally {
      await h.close();
    }
  });

  test("a registered id with a valid key proof is signed in; a wrong or foreign proof is refused", async () => {
    const h = await startHarness();
    try {
      const keyed = makeKeyedDevice("Owner laptop");
      await pairDevice(h, keyed.device);
      const other = makeKeyedDevice("Other");
      const foreign = proofFor(h, other, PROOF_BINDING_SIGN_IN_HOST, keyed.device);
      assert.equal((await signInHost(h.adminPath, { ...keyed.device, proof: foreign })).status, 409);
      const wrongBinding = proofFor(h, keyed, "pair:x");
      assert.equal((await signInHost(h.adminPath, { ...keyed.device, proof: wrongBinding })).status, 409);
      const proof = proofFor(h, keyed, PROOF_BINDING_SIGN_IN_HOST);
      const reply = await signInHost(h.adminPath, { ...keyed.device, proof });
      assert.equal(reply.ok, true, JSON.stringify(reply));
    } finally {
      await h.close();
    }
  });

  test("revoking the recorded host clears the record; the same id then enrolls as a fresh device", async () => {
    const h = await startHarness();
    try {
      const host = makeDevice("PandaOS host", "linux");
      assert.equal((await signInHost(h.adminPath, host)).ok, true);
      assert.equal((await adminRequest(h.adminPath, { cmd: "revoke", id: host.id })).ok, true);
      assert.equal(h.relay.hub.hostId(), undefined);
      assert.equal((await signInHost(h.adminPath, host)).ok, true);
      assert.equal((await adminRequest(h.adminPath, { cmd: "delete-account" })).ok, true);
      assert.equal(h.relay.hub.hostId(), undefined);
    } finally {
      await h.close();
    }
  });

  test("parseAdminCommand takes the proof from the device JSON or the command", () => {
    const device = makeDevice("Host", "linux");
    const proof = "A".repeat(43);
    assert.deepEqual(parseAdminCommand({ cmd: "sign-in-host", device: { ...device, proof } }), { cmd: "sign-in-host", device, proof });
    assert.deepEqual(parseAdminCommand({ cmd: "sign-in-host", device, proof }), { cmd: "sign-in-host", device, proof });
    assert.match(String(parseAdminCommand({ cmd: "sign-in-host", device: { ...device, proof: 7 } })), /proof must be a string/);
  });
});
