import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { DEFAULT_RATE_LIMITS, MAX_PENDING_PER_CLIENT, MAX_PENDING_PER_LISTENER } from "../config.ts";
import { addressKey } from "../http.ts";
import { DEFAULT_PENDING_LIMITS } from "../pairing.ts";
import {
  FORM, formState, http, LOOSE_LIMITS, makeDevice, mintBoundCode, mintCode, openPage, pkce, startHarness, startOnTunnel, startPair, submit, tunnel, tunnelProof, type Harness,
} from "./helpers.ts";

/**
 * Council round 5 (relay): per-listener rate budgets, IPv6 /64 client keys, denied/failed requests
 * freeing pool slots, and a separate lane for connect-secret tunnel traffic.
 */

const PROXY_HOST = "relay.example.com";
const proxied = (h: Harness, ip: string, method: string, path: string, opts: { body?: string | object; headers?: Record<string, string> } = {}) =>
  http(h.port, method, path, { socketPath: h.proxyPath, host: PROXY_HOST, body: opts.body, headers: { "x-forwarded-for": ip, ...opts.headers } });
const startBody = (name = "D") => ({ device: makeDevice(name), challenge: pkce().challenge });

describe("each listener has its own global budgets", () => {
  test("a proxy flood (IPv4 and one IPv6 /64) leaves tunnel pairing with the secret and host enrollment working", async () => {
    const h = await startHarness({ tunnel: true, proxy: true, publicHosts: [PROXY_HOST], rateLimits: DEFAULT_RATE_LIMITS, pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const { perIp, global } = DEFAULT_RATE_LIMITS.auth;
      // Junk POSTs: rate-limited before the body is read, then refused (400).
      const junk = (ip: string) => proxied(h, ip, "POST", "/v1/pair/start", { body: {} });
      // One IPv6 /64, a different address every time: one client key.
      for (let i = 1; i <= perIp; i++) assert.equal((await junk(`2001:db8:1:2::${i.toString(16)}`)).status, 400);
      assert.equal((await junk("2001:db8:1:2:ffff:ffff:ffff:ffff")).status, 429, "the whole /64 shares one budget");
      assert.equal((await junk("2001:db8:1:3::1")).status, 400, "the next /64 is another client");
      let spent = perIp + 1;
      for (let a = 1; spent < global; a++) {
        for (let i = 0; i < perIp && spent < global; i++, spent++) assert.equal((await junk(`198.51.100.${a}`)).status, 400);
      }
      assert.equal((await junk("203.0.113.250")).status, 429, "the proxy's global auth budget is spent");
      assert.equal((await proxied(h, "203.0.113.251", "POST", "/v1/auth/code", { body: { code: "ZZZZZ-ZZZZZ", device: makeDevice("Remote host", "linux") } })).status, 429);

      // The tunnel's codeless pairing (correct secret) still runs end to end.
      const { requestId, verifier, confirmation } = await startOnTunnel(h, makeDevice("SSH user"));
      const t = tunnel(h);
      const page = await t.page(requestId);
      assert.equal((await t.submit({ request: requestId, csrf: page.csrf, confirmation, action: "approve" }, { cookie: page.cookie })).status, 200);
      assert.equal((await t.post("/v1/auth/pair", { requestId, verifier })).status, 200);
      // Host enrollment still works on the tunnel and on TCP.
      assert.equal((await t.post("/v1/auth/code", { code: await mintCode(h, "enroll-host"), device: makeDevice("Tunnel host", "linux") })).status, 200);
      assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code: await mintCode(h, "enroll-host"), device: makeDevice("TCP host", "linux") } })).status, 200);
    } finally {
      await h.close();
    }
  });

  test("a TCP flood does not spend the proxy's budget", async () => {
    const h = await startHarness({ proxy: true, publicHosts: [PROXY_HOST], rateLimits: { ...LOOSE_LIMITS, auth: { perIp: 1000, global: 5, windowMs: 60_000 } } });
    try {
      for (let i = 0; i < 5; i++) assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: startBody() })).status, 200);
      assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: startBody() })).status, 429);
      assert.equal((await proxied(h, "203.0.113.1", "POST", "/v1/pair/start", { body: startBody() })).status, 200);
    } finally {
      await h.close();
    }
  });
});

describe("IPv6 clients are keyed by /64", () => {
  test("addressKey", () => {
    assert.equal(addressKey("2001:db8::1"), "2001:db8:0:0::/64");
    assert.equal(addressKey("2001:DB8:0:0:ffff:1:2:3"), "2001:db8:0:0::/64");
    assert.equal(addressKey("2001:db8:0:1::1"), "2001:db8:0:1::/64");
    assert.equal(addressKey("fe80::1%eth0"), "fe80:0:0:0::/64");
    assert.equal(addressKey("::1"), "0:0:0:0::/64");
    assert.equal(addressKey("::"), "0:0:0:0::/64");
    assert.equal(addressKey("2001:db8:1:2:3:4:192.0.2.1"), "2001:db8:1:2::/64");
    assert.equal(addressKey("::ffff:203.0.113.5"), "203.0.113.5", "IPv4-mapped is the IPv4 client");
    assert.equal(addressKey("0:0:0:0:0:ffff:cb00:7105"), "203.0.113.5");
    assert.equal(addressKey("203.0.113.5"), "203.0.113.5");
    for (const other of ["proxy", "ssh-tunnel", "unknown"]) assert.equal(addressKey(other), other);
  });

  test(`at most ${MAX_PENDING_PER_CLIENT} pending requests per /64 behind the proxy`, async () => {
    const h = await startHarness({ proxy: true, publicHosts: [PROXY_HOST], pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      for (let i = 1; i <= MAX_PENDING_PER_CLIENT; i++) assert.equal((await proxied(h, `2001:db8:a:b::${i}`, "POST", "/v1/pair/start", { body: startBody() })).status, 200);
      const over = await proxied(h, "2001:db8:a:b:1234::99", "POST", "/v1/pair/start", { body: startBody() });
      assert.equal(over.status, 429);
      assert.match(over.json.error, /from this address/);
      assert.equal((await proxied(h, "2001:db8:a:c::1", "POST", "/v1/pair/start", { body: startBody() })).status, 200, "another /64");
      // The page still shows the full address the request came from.
      const r = await proxied(h, "2001:db8:a:d::42", "POST", "/v1/pair/start", { body: startBody() });
      assert.equal(h.relay.pairing.get(r.json.requestId)?.from, "2001:db8:a:d::42");
    } finally {
      await h.close();
    }
  });
});

describe("denied and failed requests free their pool slot", () => {
  test("the listener pool: deny and five wrong codes each free a slot; the closed request still answers 410", async () => {
    const h = await startHarness({ pendingLimits: { perListener: MAX_PENDING_PER_LISTENER, perClient: 1000, perSubnet: 1000 } });
    try {
      const started = [];
      for (let i = 0; i < MAX_PENDING_PER_LISTENER; i++) started.push(await startPair(h, makeDevice(`P${i}`)));
      const extra = () => http(h.port, "POST", "/v1/pair/start", { body: startBody("Extra") });
      assert.equal((await extra()).status, 429);

      const denied = started[0];
      const page = await openPage(h, denied.requestId);
      assert.equal((await submit(h, { request: denied.requestId, csrf: page.csrf, code: await mintBoundCode(h, denied.requestId), action: "deny" }, { cookie: page.cookie })).status, 200);
      assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: denied.requestId, verifier: denied.verifier } })).status, 410);
      assert.match((await http(h.port, "GET", `/connect?request=${denied.requestId}`)).text, /denied/i, "still shown as denied");
      assert.equal((await extra()).status, 200, "the denied request's slot is free");
      assert.equal((await extra()).status, 429);

      const failing = started[1];
      for (let i = 0; i < 5; i++) {
        const p = await openPage(h, failing.requestId);
        await submit(h, { request: failing.requestId, csrf: p.csrf, code: "ZZZZZ-ZZZZZ", action: "approve" }, { cookie: p.cookie });
      }
      assert.equal(h.relay.pairing.get(failing.requestId)?.status, "failed");
      assert.equal((await extra()).status, 200, "the failed request's slot is free");
    } finally {
      await h.close();
    }
  });

  test("the per-client cap behind the proxy", async () => {
    const h = await startHarness({ proxy: true, publicHosts: [PROXY_HOST], pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const ip = "203.0.113.7";
      const ids: string[] = [];
      for (let i = 0; i < MAX_PENDING_PER_CLIENT; i++) ids.push((await proxied(h, ip, "POST", "/v1/pair/start", { body: startBody() })).json.requestId);
      assert.equal((await proxied(h, ip, "POST", "/v1/pair/start", { body: startBody() })).status, 429);
      const page = await proxied(h, ip, "GET", `/connect?request=${ids[0]}`);
      const { csrf, cookie } = formState(page);
      const deny = await proxied(h, ip, "POST", "/connect", {
        body: new URLSearchParams({ request: ids[0], csrf, code: await mintBoundCode(h, ids[0]), action: "deny" }).toString(),
        headers: { "content-type": FORM, origin: `http://${PROXY_HOST}`, cookie },
      });
      assert.equal(deny.status, 200, deny.text);
      assert.equal((await proxied(h, ip, "POST", "/v1/pair/start", { body: startBody() })).status, 200);
    } finally {
      await h.close();
    }
  });

  test("closed records are bounded per pool", async () => {
    const h = await startHarness({ pendingLimits: { perListener: 2, perClient: 1000, perSubnet: 1000 } });
    try {
      const ids = [];
      for (let i = 0; i < 4; i++) {
        const { requestId } = await startPair(h, makeDevice(`C${i}`));
        assert.ok(h.relay.pairing.setStatus(requestId, "denied"));
        ids.push(requestId);
        h.clock.advance(1000);
      }
      assert.equal(h.relay.pairing.get(ids[0]), undefined, "the oldest closed record went first");
      assert.equal(h.relay.pairing.get(ids[1]), undefined);
      assert.equal(h.relay.pairing.get(ids[3])?.status, "denied");
    } finally {
      await h.close();
    }
  });
});

describe("connect-secret tunnel traffic has its own lane", () => {
  test("secretless tunnel requests that spend the tunnel's auth and poll budgets do not block PandaCode", async () => {
    const limits = { ...LOOSE_LIMITS, auth: { perIp: 3, global: 300, windowMs: 60_000 }, poll: { perIp: 3, global: 900, windowMs: 60_000 } };
    const h = await startHarness({ tunnel: true, rateLimits: limits });
    try {
      const t = tunnel(h);
      for (let i = 0; i < 3; i++) assert.equal((await t.post("/v1/pair/start", startBody("Local junk"))).status, 200);
      assert.equal((await t.post("/v1/pair/start", startBody("Local junk"))).status, 429, "the secretless budget is spent");
      const guess = startBody("Guess");
      const wrongProof = await tunnelProof(h, guess.challenge, "A".repeat(43));
      assert.equal((await t.post("/v1/pair/start", { ...guess, secretProof: wrongProof })).status, 429, "a wrong secret is secretless traffic");
      for (let i = 0; i < 3; i++) await t.post("/v1/auth/pair", { requestId: "a".repeat(43), verifier: "b".repeat(43) });
      assert.equal((await t.post("/v1/auth/pair", { requestId: "a".repeat(43), verifier: "b".repeat(43) })).status, 429);
      assert.equal((await t.get(`/connect?request=${"a".repeat(43)}`)).status, 429, "pages of unknown requests spend the secretless budget");

      const { requestId, verifier, confirmation } = await startOnTunnel(h, makeDevice("SSH user"));
      const page = await t.page(requestId);
      assert.equal(page.reply.status, 200);
      assert.equal((await t.post("/v1/auth/pair", { requestId, verifier })).status, 428, "PandaCode's polls are not refused");
      assert.equal((await t.post("/v1/auth/pair", { requestId, verifier: pkce().verifier })).status, 429, "a codeless id without its verifier stays secretless");
      assert.equal((await t.submit({ request: requestId, csrf: page.csrf, confirmation, action: "approve" }, { cookie: page.cookie })).status, 200);
      assert.equal((await t.post("/v1/auth/pair", { requestId, verifier })).status, 200);
    } finally {
      await h.close();
    }
  });

  test("secretless tunnel requests that fill the tunnel pool do not block a start with the secret", async () => {
    const h = await startHarness({ tunnel: true, pendingLimits: DEFAULT_PENDING_LIMITS });
    try {
      const t = tunnel(h);
      for (let i = 0; i < MAX_PENDING_PER_LISTENER; i++) assert.equal((await t.post("/v1/pair/start", startBody(`T${i}`))).status, 200);
      assert.equal((await t.post("/v1/pair/start", startBody("Tx"))).status, 429, "the secretless tunnel pool is full");
      await startOnTunnel(h, makeDevice("SSH user"));
    } finally {
      await h.close();
    }
  });
});
