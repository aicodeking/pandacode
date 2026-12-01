import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { MAX_PENDING_PER_CLIENT, MAX_PENDING_PER_LISTENER } from "../config.ts";
import { writeSecretFile } from "../identity.ts";
import { SECRET_MISMATCH_ERROR } from "../pair-routes.ts";
import { DEFAULT_PENDING_LIMITS } from "../pairing.ts";
import { FORM, formState, http, makeDevice, mintCode, pkce, startHarness, startOnTunnel, tunnel, tunnelProof } from "./helpers.ts";

/**
 * Reproductions of the review findings on the self-hosted relay's pairing (each test failed before the fix):
 * codeless approval bound to the connect secret, per-listener and per-client pending caps, local
 * enrollment lockouts, X-Forwarded-Proto on TCP, and JSON Content-Type.
 */

const REAL_LIMITS = DEFAULT_PENDING_LIMITS;
const proxied = (h: { port: number; proxyPath?: string }, ip: string, path: string, body: object) =>
  http(h.port, "POST", path, { socketPath: h.proxyPath, host: "relay.example.com", body, headers: { "x-forwarded-for": ip } });

describe("finding 1: codeless approval needs the connect secret", () => {
  test("a local process on the tunnel's TCP forward cannot pair without a code (no secret)", async () => {
    const h = await startHarness({ tunnel: true });
    try {
      // The attack: pair/start through the forward, GET /connect, POST /connect with the forged Origin.
      const t = tunnel(h);
      const p = pkce();
      const started = await t.post("/v1/pair/start", { device: makeDevice("Intruder"), challenge: p.challenge });
      assert.equal(started.status, 200);
      assert.equal(started.json.codeless, false);
      const page = await t.page(started.json.requestId);
      assert.match(page.reply.text, /name="code"/, "the page asks for a code");
      const r = await t.submit({ request: started.json.requestId, csrf: page.csrf, action: "approve" }, { cookie: page.cookie });
      assert.equal(r.status, 403, "no code, no approval");
      const poll = await t.post("/v1/auth/pair", { requestId: started.json.requestId, verifier: p.verifier });
      assert.equal(poll.status, 428, "no token was issued");
      assert.equal(h.relay.hub.devices().length, 0);
    } finally {
      await h.close();
    }
  });

  test("a wrong secret is refused; the secret counts only on the tunnel socket", async () => {
    const h = await startHarness({ tunnel: true, proxy: true, publicHosts: ["relay.example.com"] });
    try {
      const guess = pkce().challenge;
      const wrong = await tunnel(h).post("/v1/pair/start", { device: makeDevice("Guess"), challenge: guess, secretProof: await tunnelProof(h, guess, "A".repeat(43)) });
      assert.equal(wrong.status, 403);
      assert.deepEqual(wrong.json, { error: SECRET_MISMATCH_ERROR });
      assert.equal((await tunnel(h).post("/v1/pair/start", { device: makeDevice("Bad type"), challenge: pkce().challenge, secretProof: 42 })).status, 403);
      // A valid proof over TCP or the proxy is ignored: those requests always need a code (and they get no nonce).
      const tcpChallenge = pkce().challenge;
      const tcp = await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("TCP"), challenge: tcpChallenge, secretProof: await tunnelProof(h, tcpChallenge) } });
      assert.equal(tcp.json.codeless, false);
      const proxyChallenge = pkce().challenge;
      const viaProxy = await proxied(h, "203.0.113.9", "/v1/pair/start", { device: makeDevice("Proxy"), challenge: proxyChallenge, secretProof: await tunnelProof(h, proxyChallenge) });
      assert.equal(viaProxy.json.codeless, false);
      assert.equal((await http(h.port, "POST", "/v1/pair/nonce", { body: {} })).status, 404, "nonces only on the tunnel");
      assert.equal((await proxied(h, "203.0.113.9", "/v1/pair/nonce", {})).status, 404);
      // Even opened on the tunnel page, a TCP-started request still needs a code.
      const page = await tunnel(h).page(tcp.json.requestId);
      assert.match(page.reply.text, /name="code"/);
    } finally {
      await h.close();
    }
  });

  test("the secret file is 0640, one line, stable across restarts and independent of the session secret", async () => {
    const dir = mkdtempSync("/tmp/pdr-");
    try {
      const h = await startHarness({ dir, tunnel: true });
      const secret = h.relay.connectSecret;
      assert.match(secret, /^[A-Za-z0-9_-]{43}$/, "256 bits, base64url");
      const file = join(dir, "relay-secret");
      const gid = process.getgid?.() ?? 0;
      writeSecretFile(file, secret, gid);
      assert.equal(readFileSync(file, "utf8"), `${secret}\n`);
      assert.equal(statSync(file).mode & 0o777, 0o640);
      assert.equal(statSync(file).gid, gid);
      // Stored on its own in state.json (0600), so rotating it never touches the session secret, and vice versa.
      const state = JSON.parse(readFileSync(join(dir, "state", "state.json"), "utf8"));
      assert.equal(state.connectSecret, secret);
      assert.notEqual(state.sessionSecret, secret);
      assert.ok(!state.sessionSecret.includes(secret) && !secret.includes(state.sessionSecret));
      assert.ok(!(await http(h.port, "GET", "/v1/relay")).text.includes(secret), "never served");
      await h.close();
      const again = await startHarness({ dir, tunnel: true });
      try {
        assert.equal(again.relay.connectSecret, secret, "stable across restarts");
        await startOnTunnel(again);
      } finally {
        await again.close();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

});

describe("finding 2: pending caps per listener and per client", () => {
  test("a proxy flood cannot block SSH pairing", async () => {
    const h = await startHarness({ tunnel: true, proxy: true, publicHosts: ["relay.example.com"], pendingLimits: REAL_LIMITS });
    try {
      // Two requests each from ten /24s: every network holds as many as any other, so nothing is evicted.
      for (let i = 0; i < MAX_PENDING_PER_LISTENER; i++) {
        const r = await proxied(h, `203.0.${(i % 10) + 1}.7`, "/v1/pair/start", { device: makeDevice(`Flood ${i}`), challenge: pkce().challenge });
        assert.equal(r.status, 200, r.text);
      }
      const full = await proxied(h, "203.0.1.7", "/v1/pair/start", { device: makeDevice("One more"), challenge: pkce().challenge });
      assert.equal(full.status, 429, "the proxy pool is full");
      // The tunnel (and the local TCP port) still pair.
      const { requestId, verifier, confirmation } = await startOnTunnel(h, makeDevice("SSH user"));
      const t = tunnel(h);
      const page = await t.page(requestId);
      assert.equal((await t.submit({ request: requestId, csrf: page.csrf, confirmation, action: "approve" }, { cookie: page.cookie })).status, 200);
      assert.equal((await t.post("/v1/auth/pair", { requestId, verifier })).status, 200);
      assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("Local"), challenge: pkce().challenge } })).status, 200);
    } finally {
      await h.close();
    }
  });

  test("a local TCP flood cannot block SSH pairing either", async () => {
    const h = await startHarness({ tunnel: true, pendingLimits: { perListener: MAX_PENDING_PER_LISTENER, perClient: 1000, perSubnet: 1000 } });
    try {
      for (let i = 0; i < MAX_PENDING_PER_LISTENER; i++) {
        assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice(`L${i}`), challenge: pkce().challenge } })).status, 200);
      }
      assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("Lx"), challenge: pkce().challenge } })).status, 429);
      await startOnTunnel(h);
    } finally {
      await h.close();
    }
  });

  test(`at most ${MAX_PENDING_PER_CLIENT} pending requests per client address; a retry for the same device replaces its own`, async () => {
    const h = await startHarness({ proxy: true, publicHosts: ["relay.example.com"], pendingLimits: REAL_LIMITS });
    try {
      const start = (ip: string, device = makeDevice("D")) => proxied(h, ip, "/v1/pair/start", { device, challenge: pkce().challenge });
      const same = makeDevice("Retrying app");
      assert.equal((await start("203.0.113.1", same)).status, 200);
      assert.equal((await start("203.0.113.1", same)).status, 200, "replaces, does not count twice");
      for (let i = 1; i < MAX_PENDING_PER_CLIENT; i++) assert.equal((await start("203.0.113.1")).status, 200);
      const over = await start("203.0.113.1");
      assert.equal(over.status, 429);
      assert.match(over.json.error, /from this address/);
      assert.equal((await start("203.0.113.2")).status, 200, "another address is unaffected");
      assert.equal(h.relay.pairing.pending().filter((r) => r.device.id === same.id).length, 1);
      h.clock.advance(10 * 60_000);
      assert.equal((await start("203.0.113.1")).status, 200, "expired requests free the slots");
    } finally {
      await h.close();
    }
  });
});

describe("finding 5: local lockouts never block admin-minted enrollment codes", () => {
  test("misses from the shared loopback TCP key do not lock out a valid enroll-host code", async () => {
    const h = await startHarness({ tunnel: true });
    try {
      const guess = (code = "ZZZZZ-ZZZZZ") => http(h.port, "POST", "/v1/auth/code", { body: { code, device: makeDevice("Host", "linux") } });
      for (let i = 0; i < 5; i++) assert.equal((await guess()).status, 403);
      assert.equal((await guess()).status, 429, "wrong codes from that key are still answered 429");
      const code = await mintCode(h, "enroll-host");
      assert.equal((await guess(code)).status, 200, "the admin's code still works from this machine");
      // The same over the tunnel.
      const t = tunnel(h);
      const viaTunnel = (c: string) => t.post("/v1/auth/code", { code: c, device: makeDevice("Tunnel host", "linux") });
      for (let i = 0; i < 6; i++) await viaTunnel("ZZZZZ-ZZZZZ");
      assert.equal((await viaTunnel(await mintCode(h, "enroll-host"))).status, 200);
    } finally {
      await h.close();
    }
  });
});

describe("finding 6: X-Forwarded-Proto and Content-Type", () => {
  test("X-Forwarded-Proto is ignored on TCP, even from loopback", async () => {
    const h = await startHarness();
    try {
      const p = pkce();
      const started = await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("XFP"), challenge: p.challenge } });
      const page = await http(h.port, "GET", `/connect?request=${started.json.requestId}`, { headers: { "x-forwarded-proto": "https" } });
      assert.doesNotMatch(String(page.headers["set-cookie"]), /Secure/, "plain http cookie");
      const { csrf, cookie } = formState(page);
      const body = new URLSearchParams({ request: started.json.requestId, csrf, code: await mintCode(h), action: "approve" }).toString();
      const forged = await http(h.port, "POST", "/connect", { body, headers: { "content-type": FORM, origin: `https://127.0.0.1:${h.port}`, "x-forwarded-proto": "https", cookie } });
      assert.equal(forged.status, 403, "an https Origin does not match plain TCP");
      const real = await http(h.port, "POST", "/connect", { body, headers: { "content-type": FORM, origin: `http://127.0.0.1:${h.port}`, "x-forwarded-proto": "https", cookie } });
      assert.equal(real.status, 200, real.text);
    } finally {
      await h.close();
    }
  });

  test("JSON routes answer 415 to text/plain (and to no Content-Type)", async () => {
    const h = await startHarness();
    try {
      const json = JSON.stringify({ device: makeDevice("Plain"), challenge: pkce().challenge });
      for (const path of ["/v1/pair/start", "/v1/auth/pair", "/v1/auth/code"]) {
        const plain = await http(h.port, "POST", path, { body: json, headers: { "content-type": "text/plain" } });
        assert.equal(plain.status, 415, path);
        assert.equal((await http(h.port, "POST", path, { body: json })).status, 415, `${path} without a type`);
      }
      assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: json, headers: { "content-type": "application/json; charset=utf-8" } })).status, 200);
      assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: json, headers: { "content-type": "application/jsonx" } })).status, 415);
      assert.equal(h.relay.pairing.pending().length, 1, "only the JSON one started");
    } finally {
      await h.close();
    }
  });
});
