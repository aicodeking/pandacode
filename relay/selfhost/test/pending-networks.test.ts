import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { adminRequest, parseAdminCommand } from "../admin.ts";
import { DEFAULT_RATE_LIMITS, MAX_PENDING_PER_CLIENT, MAX_PENDING_PER_LISTENER, MAX_PENDING_PER_SUBNET } from "../config.ts";
import { subnetKey } from "../limiter.ts";
import { DEFAULT_PENDING_LIMITS } from "../pairing.ts";
import {
  bearer, http, LOOSE_LIMITS, makeDevice, mintCode, openPage, pkce, startHarness, startOnTunnel, startPair, submit, tunnel, type Harness,
} from "./helpers.ts";

/**
 * Review round (relay): pending caps per network (IPv6 /48, IPv4 /24) with eviction from the heaviest
 * network when a pool is full, pool-aware replacement of a device's earlier request, the admin socket's
 * host-enrollment lane, and the duplicate-device message naming the device id.
 */

const PROXY_HOST = "relay.example.com";
const proxiedStart = (h: Harness, ip: string, device = makeDevice("D")) => {
  const p = pkce();
  return http(h.port, "POST", "/v1/pair/start", {
    socketPath: h.proxyPath, host: PROXY_HOST, body: { device, challenge: p.challenge }, headers: { "x-forwarded-for": ip },
  }).then((reply) => ({ reply, verifier: p.verifier }));
};
const proxiedPoll = (h: Harness, ip: string, requestId: string, verifier: string) =>
  http(h.port, "POST", "/v1/auth/pair", { socketPath: h.proxyPath, host: PROXY_HOST, body: { requestId, verifier }, headers: { "x-forwarded-for": ip } });

/** Starts as many requests as the attacker's addresses are allowed, several rounds, keeping every reply. */
async function flood(h: Harness, ips: readonly string[], rounds: number) {
  const statuses: number[] = [];
  for (let round = 0; round < rounds; round++) {
    for (const ip of ips) statuses.push((await proxiedStart(h, ip)).reply.status);
  }
  return statuses;
}

/** A fresh client starts a request, then the attacker keeps flooding; the fresh request must stay pending. */
async function assertFreshClientNotLockedOut(h: Harness, attackers: readonly string[], fresh: string) {
  const started = await proxiedStart(h, fresh, makeDevice("Fresh client"));
  assert.equal(started.reply.status, 200, `a fresh client is not locked out: ${started.reply.text}`);
  await flood(h, attackers, 3);
  const poll = await proxiedPoll(h, fresh, started.reply.json.requestId, started.verifier);
  assert.equal(poll.status, 428, "the attacker cannot push the fresh client's request out again");
}

describe("subnetKey", () => {
  test("IPv4 by /24, IPv6 /64 keys by /48, placeholders as is", () => {
    assert.equal(subnetKey("proxy:203.0.113.7"), "proxy:203.0.113.0/24");
    assert.equal(subnetKey("tcp:2001:db8:1:2::/64"), "tcp:2001:db8:1::/48");
    assert.equal(subnetKey("tunnel:ssh-tunnel"), "tunnel:ssh-tunnel");
    assert.equal(subnetKey("proxy:proxy"), "proxy:proxy");
  });

  test("the defaults", () => {
    assert.deepEqual(DEFAULT_PENDING_LIMITS, { perListener: 20, perClient: 3, perSubnet: 6 });
    assert.equal(MAX_PENDING_PER_SUBNET, 6);
  });
});

describe("pending requests are capped per network", () => {
  test(`one IPv6 /48 holds at most ${MAX_PENDING_PER_SUBNET} pending requests, whatever its /64s`, async () => {
    const h = await startHarness({ proxy: true, publicHosts: [PROXY_HOST], pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const sixtyFours = Array.from({ length: 7 }, (_, i) => `2001:db8:aa:${i + 1}::1`);
      const statuses = await flood(h, sixtyFours, MAX_PENDING_PER_CLIENT);
      assert.equal(statuses.filter((s) => s === 200).length, MAX_PENDING_PER_SUBNET);
      const over = await proxiedStart(h, "2001:db8:aa:99::1");
      assert.equal(over.reply.status, 429);
      assert.match(over.reply.json.error, /from this network/);
      assert.equal((await proxiedStart(h, "2001:db8:bb:1::1")).reply.status, 200, "another /48 is unaffected");
    } finally {
      await h.close();
    }
  });

  test(`one IPv4 /24 holds at most ${MAX_PENDING_PER_SUBNET} pending requests, whatever its addresses`, async () => {
    const h = await startHarness({ proxy: true, publicHosts: [PROXY_HOST], pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const statuses = await flood(h, Array.from({ length: 7 }, (_, i) => `198.51.100.${i + 1}`), MAX_PENDING_PER_CLIENT);
      assert.equal(statuses.filter((s) => s === 200).length, MAX_PENDING_PER_SUBNET);
      assert.equal((await proxiedStart(h, "198.51.101.1")).reply.status, 200, "the next /24 is another network");
    } finally {
      await h.close();
    }
  });
});

describe("a full pool makes room for a fresh client", () => {
  test("seven IPv6 /64s (one per /48) cannot lock out a fresh client", async () => {
    const h = await startHarness({ proxy: true, publicHosts: [PROXY_HOST], pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const attackers = Array.from({ length: 7 }, (_, i) => `2001:db8:${(i + 1).toString(16)}:1::1`);
      await flood(h, attackers, MAX_PENDING_PER_CLIENT);
      assert.equal(h.relay.pairing.pending().length, MAX_PENDING_PER_LISTENER, "the attacker filled the pool");
      await assertFreshClientNotLockedOut(h, attackers, "2001:db8:ffff:1::1");
    } finally {
      await h.close();
    }
  });

  test("seven /64s inside one /48 cannot lock out a fresh client", async () => {
    const h = await startHarness({ proxy: true, publicHosts: [PROXY_HOST], pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const attackers = Array.from({ length: 7 }, (_, i) => `2001:db8:aa:${i + 1}::1`);
      await flood(h, attackers, MAX_PENDING_PER_CLIENT);
      await assertFreshClientNotLockedOut(h, attackers, "2001:db8:ffff:1::1");
    } finally {
      await h.close();
    }
  });

  test("seven IPv4 addresses (in seven /24s) cannot lock out a fresh client", async () => {
    const h = await startHarness({ proxy: true, publicHosts: [PROXY_HOST], pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const attackers = Array.from({ length: 7 }, (_, i) => `203.0.${i + 1}.9`);
      const statuses = await flood(h, attackers, MAX_PENDING_PER_CLIENT);
      assert.ok(statuses.every((s) => s === 200 || s === 429));
      assert.equal(h.relay.pairing.pending().length, MAX_PENDING_PER_LISTENER, "the attacker filled the pool");
      await assertFreshClientNotLockedOut(h, attackers, "192.0.2.50");
    } finally {
      await h.close();
    }
  });

  test("the oldest pending request of the heaviest network goes; codeless requests are never evicted", async () => {
    const h = await startHarness({ tunnel: true, proxy: true, publicHosts: [PROXY_HOST], pendingLimits: { perListener: 4, perClient: 1000, perSubnet: 1000 } });
    try {
      const heavy = [];
      for (let i = 0; i < 3; i++) {
        heavy.push((await proxiedStart(h, "203.0.113.1")).reply.json.requestId as string);
        h.clock.advance(1000);
      }
      const light = (await proxiedStart(h, "198.51.100.1")).reply.json.requestId as string;
      assert.equal((await proxiedStart(h, "203.0.113.1")).reply.status, 429, "the heaviest network cannot evict to grow");
      assert.equal((await proxiedStart(h, "192.0.2.1")).reply.status, 200);
      assert.equal(h.relay.pairing.get(heavy[0]), undefined, "the heavy network's oldest request was evicted");
      assert.equal(h.relay.pairing.get(heavy[1])?.status, "pending");
      assert.equal(h.relay.pairing.get(light)?.status, "pending");
      // The codeless pool: PandaCode's requests are never evicted by anyone.
      const codeless = await startOnTunnel(h, makeDevice("PandaCode"));
      assert.equal(h.relay.pairing.get(codeless.requestId)?.codeless, true);
    } finally {
      await h.close();
    }
  });

  test("the secretless tunnel pool stays full rather than evicting (one shared peer)", async () => {
    const h = await startHarness({ tunnel: true, pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const t = tunnel(h);
      for (let i = 0; i < MAX_PENDING_PER_LISTENER; i++) {
        assert.equal((await t.post("/v1/pair/start", { device: makeDevice(`T${i}`), challenge: pkce().challenge })).status, 200);
      }
      assert.equal((await t.post("/v1/pair/start", { device: makeDevice("Tx"), challenge: pkce().challenge })).status, 429);
    } finally {
      await h.close();
    }
  });
});

describe("a device's earlier request is replaced only within the same pool", () => {
  test("a secretless tunnel start for the same device id does not delete PandaCode's codeless request", async () => {
    const h = await startHarness({ tunnel: true });
    try {
      const device = makeDevice("PandaCode");
      const codeless = await startOnTunnel(h, device);
      const t = tunnel(h);
      const intruder = await t.post("/v1/pair/start", { device: { ...device, name: "Intruder" }, challenge: pkce().challenge });
      assert.equal(intruder.status, 200);
      assert.equal(intruder.json.codeless, false);
      assert.equal((await t.post("/v1/auth/pair", codeless)).status, 428, "PandaCode's poll still waits (was 410)");
      assert.equal(h.relay.pairing.get(codeless.requestId)?.status, "pending");
      // A retry in the same pool still replaces: PandaCode restarting with the secret.
      const again = await startOnTunnel(h, device);
      assert.equal(h.relay.pairing.get(codeless.requestId), undefined, "replaced by PandaCode's own retry");
      assert.equal(h.relay.pairing.get(again.requestId)?.status, "pending");
      assert.equal(h.relay.pairing.get(intruder.json.requestId)?.status, "pending", "the secretless one stays in its own pool");
    } finally {
      await h.close();
    }
  });
});

describe("host enrollment over the admin socket", () => {
  test("sign-in-host signs the host in while local users have spent the loopback auth budget", async () => {
    const h = await startHarness({ rateLimits: { ...LOOSE_LIMITS, auth: DEFAULT_RATE_LIMITS.auth } });
    try {
      // Another local user spends 127.0.0.1's whole auth budget on POST /v1/auth/code.
      for (let i = 0; i < DEFAULT_RATE_LIMITS.auth.perIp; i++) {
        await http(h.port, "POST", "/v1/auth/code", { body: { code: "ZZZZZ-ZZZZZ", device: makeDevice("Junk", "linux") } });
      }
      const code = await mintCode(h, "enroll-host");
      const host = makeDevice("PandaOS host", "linux");
      assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code, device: host } })).status, 429, "the HTTP route is starved");

      const reply = await adminRequest(h.adminPath, { cmd: "sign-in-host", device: host });
      assert.equal(reply.ok, true, JSON.stringify(reply));
      assert.equal(typeof reply.token, "string");
      assert.equal((reply.account as { login: string }).login, "pandaos-test");
      const devices = await http(h.port, "GET", "/v1/devices", { headers: bearer(reply.token as string) });
      assert.equal(devices.status, 200);
      assert.ok(devices.json.devices.some((d: { id: string }) => d.id === host.id));
      // Same key again is a plain re-sign-in; another key for that id is refused like the HTTP route does.
      assert.equal((await adminRequest(h.adminPath, { cmd: "sign-in-host", device: host })).ok, true);
      const swapped = await adminRequest(h.adminPath, { cmd: "sign-in-host", device: { ...host, publicKey: makeDevice("x").publicKey } });
      assert.deepEqual({ ok: swapped.ok, status: swapped.status }, { ok: false, status: 409 });
    } finally {
      await h.close();
    }
  });

  test("the HTTP route keeps working with an enroll-host code", async () => {
    const h = await startHarness();
    try {
      const code = await mintCode(h, "enroll-host");
      assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code, device: makeDevice("Other host", "linux") } })).status, 200);
    } finally {
      await h.close();
    }
  });

  test("sign-in-host validates the device", () => {
    assert.match(String(parseAdminCommand({ cmd: "sign-in-host" })), /^sign-in-host: device is required/);
    assert.match(String(parseAdminCommand({ cmd: "sign-in-host", device: { ...makeDevice("x"), id: "nope" } })), /UUID/);
    const device = makeDevice("Host", "linux");
    assert.deepEqual(parseAdminCommand({ cmd: "sign-in-host", device }), { cmd: "sign-in-host", device });
  });
});

test("the duplicate-device page names the device id to revoke", async () => {
  const h = await startHarness();
  try {
    const device = makeDevice("Laptop");
    const { requestId } = await startPair(h, device);
    // The id gets registered under another key while the request waits.
    assert.equal((await adminRequest(h.adminPath, { cmd: "sign-in-host", device: { ...device, publicKey: makeDevice("x").publicKey } })).ok, true);
    const page = await openPage(h, requestId);
    const reply = await submit(h, { request: requestId, csrf: page.csrf, code: await mintCode(h), action: "approve" }, { cookie: page.cookie });
    assert.equal(reply.status, 409);
    assert.ok(reply.text.includes(`sudo panda-connect revoke ${device.id}`), reply.text);
    assert.ok(!reply.text.includes("revoke &lt;id&gt;"));
  } finally {
    await h.close();
  }
});
