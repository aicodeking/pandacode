import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { DEFAULT_RATE_LIMITS, PAIR_CLAIM_GRACE_MS } from "../config.ts";
import {
  type Harness, LOOSE_LIMITS, bearer, formState, http, makeDevice, mintBoundCode, mintCode, openPage, pairDevice, pkce, startHarness, startPair, submit,
} from "./helpers.ts";

const TEN_MIN = 10 * 60_000;

describe("pairing contract", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ publicHosts: ["relay.example.com"] }); });
  after(() => h.close());

  test("GET /v1/relay identifies the relay", async () => {
    const r = await http(h.port, "GET", "/v1/relay");
    assert.equal(r.status, 200);
    assert.deepEqual(r.json, { kind: "pandaos-relay", name: "pandaos-test", version: "1.0.0", id: h.relay.relayId, fingerprint: h.relay.fingerprint, proofKey: h.relay.proof.publicKey });
    assert.match(r.json.proofKey, /^[A-Za-z0-9+/]{43}=$/, "a base64 32-byte X25519 key");
    assert.equal(h.relay.accountId, `local:${r.json.id}`);
    assert.equal((await http(h.port, "POST", "/v1/relay")).status, 405);
  });

  test("full browser pairing returns a token and the local account", async () => {
    const device = makeDevice("Laptop");
    const { token, account } = await pairDevice(h, device);
    assert.equal(typeof token, "string");
    assert.deepEqual(account, { id: h.relay.accountId, login: "pandaos-test", avatarUrl: "" });
    assert.match(account.id, /^local:[0-9a-f]{32}$/);
    const devices = await http(h.port, "GET", "/v1/devices", { headers: bearer(token) });
    assert.equal(devices.status, 200);
    assert.equal(devices.json.devices[0].id, device.id);
  });

  test("pair/start validates input and returns requestId + expiresIn", async () => {
    const p = pkce();
    const ok = await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("A"), challenge: p.challenge } });
    assert.equal(ok.status, 200);
    assert.match(ok.json.requestId, /^[A-Za-z0-9_-]{43}$/);
    assert.equal(ok.json.expiresIn, 600);
    assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("A"), challenge: "short" } })).status, 400);
    assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: { device: { id: "x" }, challenge: p.challenge } })).status, 400);
    assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: "not json", headers: { "content-type": "application/json" } })).status, 400);
    assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("A"), challenge: p.challenge, pad: "x".repeat(20_000) } })).status, 413);
  });

  test("auth/pair: 428 while pending, 403 for a wrong verifier, then 200 with the same token on every retry until the grace after expiry", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Phone", "ios"));
    const poll = (v: string) => http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier: v } });
    const pending = await poll(verifier);
    assert.equal(pending.status, 428);
    assert.equal(pending.headers["retry-after"], "2");
    assert.equal((await poll(pkce().verifier)).status, 403);
    const page = await openPage(h, requestId);
    const ok = await submit(h, { request: requestId, csrf: page.csrf, code: await mintCode(h), action: "approve" }, { cookie: page.cookie });
    assert.equal(ok.status, 200);
    assert.match(ok.text, /Return to PandaCode/);
    assert.equal((await poll(pkce().verifier)).status, 403, "approved request still needs the right verifier");
    const signedIn = await poll(verifier);
    assert.equal(signedIn.status, 200);
    const retry = await poll(verifier);
    assert.equal(retry.status, 200, "a retry (its first reply lost) is answered again");
    assert.equal(retry.json.token, signedIn.json.token, "with the same token: the device signed in once");
    assert.equal((await poll(pkce().verifier)).status, 403, "still only for the verifier's holder");
    // A claimed request outlives its expiry by the claim grace, so a reply lost just before it is still replayed.
    h.clock.advance(TEN_MIN);
    const late = await poll(verifier);
    assert.equal(late.status, 200, "a retry just past the expiry still gets the reply");
    assert.equal(late.json.token, signedIn.json.token);
    h.clock.advance(PAIR_CLAIM_GRACE_MS - 1);
    assert.equal((await poll(verifier)).status, 200, "up to the end of the grace");
    h.clock.advance(1);
    assert.equal((await poll(verifier)).status, 410, "gone once the grace ends too");
  });

  test("deny makes polling answer 410", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Stranger"));
    const page = await openPage(h, requestId);
    const r = await submit(h, { request: requestId, csrf: page.csrf, code: await mintBoundCode(h, requestId), action: "deny" }, { cookie: page.cookie });
    assert.equal(r.status, 200);
    assert.match(r.text, /denied/i);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 410);
    assert.equal((await http(h.port, "GET", `/connect?request=${requestId}`)).status, 410);
  });

  test("requests expire after 10 minutes", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Slow"));
    h.clock.advance(TEN_MIN);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 410);
    assert.equal((await http(h.port, "GET", `/connect?request=${requestId}`)).status, 410);
  });

  test("codes expire after 10 minutes", async () => {
    const code = await mintCode(h);
    h.clock.advance(TEN_MIN);
    const { requestId } = await startPair(h, makeDevice("Late"));
    const page = await openPage(h, requestId);
    const r = await submit(h, { request: requestId, csrf: page.csrf, code, action: "approve" }, { cookie: page.cookie });
    assert.equal(r.status, 403);
  });

  test("codes are single use", async () => {
    const code = await mintCode(h);
    const a = await startPair(h, makeDevice("One"));
    const b = await startPair(h, makeDevice("Two"));
    const pa = await openPage(h, a.requestId);
    assert.equal((await submit(h, { request: a.requestId, csrf: pa.csrf, code, action: "approve" }, { cookie: pa.cookie })).status, 200);
    const pb = await openPage(h, b.requestId);
    assert.equal((await submit(h, { request: b.requestId, csrf: pb.csrf, code, action: "approve" }, { cookie: pb.cookie })).status, 403);
  });

  test("codes display grouped and accept lower case / separators", async () => {
    const code = await mintCode(h);
    assert.match(code, /^[0-9A-HJKMNP-TV-Z]{5}-[0-9A-HJKMNP-TV-Z]{5}$/);
    const { requestId } = await startPair(h, makeDevice("Typist"));
    const page = await openPage(h, requestId);
    const typed = ` ${code.toLowerCase().replace("-", " ")} `;
    assert.equal((await submit(h, { request: requestId, csrf: page.csrf, code: typed, action: "approve" }, { cookie: page.cookie })).status, 200);
  });

  test("5 wrong codes end that pairing request only; the code still works elsewhere", async () => {
    const code = await mintCode(h);
    const target = await startPair(h, makeDevice("Target"));
    const bystander = await startPair(h, makeDevice("Bystander"));
    let state = await openPage(h, target.requestId);
    for (let i = 0; i < 4; i++) {
      const r = await submit(h, { request: target.requestId, csrf: state.csrf, code: "00000-00000", action: "approve" }, { cookie: state.cookie });
      assert.equal(r.status, 403);
      assert.match(r.text, /not valid/);
      state = { ...state, ...formState(r) };
    }
    const fifth = await submit(h, { request: target.requestId, csrf: state.csrf, code: "00000-00000", action: "approve" }, { cookie: state.cookie });
    assert.equal(fifth.status, 410);
    assert.match(fifth.text, /Too many wrong codes/);
    const late = await submit(h, { request: target.requestId, csrf: state.csrf, code, action: "approve" }, { cookie: state.cookie });
    assert.equal(late.status, 410, "a dead request cannot be approved even with the right code");
    assert.equal((await http(h.port, "GET", `/connect?request=${target.requestId}`)).status, 410);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: target.requestId, verifier: target.verifier } })).status, 410);
    // The live code was never burned by those misses: another request approves with it.
    const page = await openPage(h, bystander.requestId);
    assert.equal((await submit(h, { request: bystander.requestId, csrf: page.csrf, code, action: "approve" }, { cookie: page.cookie })).status, 200);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: bystander.requestId, verifier: bystander.verifier } })).status, 200);
  });

  test("wrong codes on one request do not count against another", async () => {
    const code = await mintCode(h);
    const a = await startPair(h, makeDevice("A1"));
    const b = await startPair(h, makeDevice("B1"));
    let pa = await openPage(h, a.requestId);
    for (let i = 0; i < 4; i++) {
      const r = await submit(h, { request: a.requestId, csrf: pa.csrf, code: "11111-11111", action: "approve" }, { cookie: pa.cookie });
      pa = { ...pa, ...formState(r) };
    }
    let pb = await openPage(h, b.requestId);
    const miss = await submit(h, { request: b.requestId, csrf: pb.csrf, code: "22222-22222", action: "approve" }, { cookie: pb.cookie });
    assert.equal(miss.status, 403, "B has its own count (1 of 5), not A's 4");
    pb = { ...pb, ...formState(miss) };
    assert.equal((await submit(h, { request: b.requestId, csrf: pb.csrf, code, action: "approve" }, { cookie: pb.cookie })).status, 200);
  });

  test("approval page: no JavaScript, strict CSP, no-store, SameSite=Strict cookie, fingerprint", async () => {
    const device = makeDevice("Fingerprinted <b>");
    const { requestId } = await startPair(h, device);
    const { reply } = await openPage(h, requestId);
    assert.equal(reply.status, 200);
    assert.doesNotMatch(reply.text, /<script/i);
    assert.match(reply.text, /Fingerprinted &lt;b&gt;/);
    assert.match(reply.text, /macos/);
    assert.match(reply.text, /([0-9A-F]{4} ){7}[0-9A-F]{4}/);
    assert.match(reply.text, /sudo panda-connect pair/);
    const csp = String(reply.headers["content-security-policy"]);
    for (const part of ["default-src 'none'", "form-action 'self'", "frame-ancestors 'none'"]) assert.ok(csp.includes(part), csp);
    assert.equal(reply.headers["cache-control"], "no-store");
    // same-origin, not no-referrer: with no-referrer browsers send `Origin: null` on the form POST.
    assert.equal(reply.headers["referrer-policy"], "same-origin");
    assert.match(reply.text, /<meta name="referrer" content="same-origin">/);
    const cookie = String(reply.headers["set-cookie"]);
    assert.match(cookie, /SameSite=Strict/);
    assert.match(cookie, /HttpOnly/);
  });

  test("cross-origin and CSRF-less POSTs are refused", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Victim"));
    const page = await openPage(h, requestId);
    const fields = { request: requestId, csrf: page.csrf, code: await mintCode(h), action: "approve" };
    assert.equal((await submit(h, fields, { cookie: page.cookie, origin: "http://evil.example" })).status, 403);
    assert.equal((await submit(h, fields, { cookie: page.cookie, origin: `https://127.0.0.1:${h.port}` })).status, 403);
    assert.equal((await submit(h, fields, { cookie: page.cookie, "sec-fetch-site": "cross-site" })).status, 403);
    assert.equal((await http(h.port, "POST", "/connect", {
      body: new URLSearchParams(fields).toString(), headers: { "content-type": "application/x-www-form-urlencoded", cookie: page.cookie },
    })).status, 403, "missing Origin");
    assert.equal((await submit(h, fields)).status, 403, "missing CSRF cookie");
    assert.equal((await submit(h, { ...fields, csrf: "x".repeat(43) }, { cookie: page.cookie })).status, 403, "wrong CSRF token");
    const other = await startPair(h, makeDevice("Other"));
    const otherPage = await openPage(h, other.requestId);
    assert.equal((await submit(h, fields, { cookie: otherPage.cookie })).status, 403, "token is bound to its own request");
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 428, "still pending");
    // The code was not spent by any refused POST.
    assert.equal((await submit(h, fields, { cookie: page.cookie })).status, 200);
  });

  test("oversized or non-form approval bodies are refused", async () => {
    assert.equal((await submit(h, { request: "a".repeat(43), pad: "x".repeat(5000) })).status, 413);
    assert.equal((await http(h.port, "POST", "/connect", { body: "{}", headers: { "content-type": "application/json", origin: `http://127.0.0.1:${h.port}` } })).status, 415);
  });

  test("foreign Host headers are refused (DNS rebinding); configured public hosts work", async () => {
    assert.equal((await http(h.port, "GET", "/v1/relay", { host: "evil.example" })).status, 403);
    assert.equal((await http(h.port, "GET", "/v1/relay", { host: `evil.example:${h.port}` })).status, 403);
    const { requestId } = await startPair(h, makeDevice("Rebind"));
    assert.equal((await http(h.port, "GET", `/connect?request=${requestId}`, { host: "attacker.test" })).status, 403);
    assert.equal((await http(h.port, "GET", "/v1/relay", { host: "relay.example.com" })).status, 200);
    assert.equal((await http(h.port, "GET", "/v1/relay", { host: "localhost:9999" })).status, 200, "SSH tunnel on another local port");
  });

  test("a device key may never change", async () => {
    const device = makeDevice("Keyed");
    await pairDevice(h, device);
    const swapped = { ...device, publicKey: makeDevice("x").publicKey };
    assert.equal((await http(h.port, "POST", "/v1/pair/start", { body: { device: swapped, challenge: pkce().challenge } })).status, 409);
    const code = await mintCode(h, "enroll-host");
    assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code, device: swapped } })).status, 409);
    // Same key again needs a proof of the private key (the id and key are public); the refusal leaves the code unused.
    const again = await http(h.port, "POST", "/v1/auth/code", { body: { code, device } });
    assert.equal(again.status, 409);
    assert.match(again.json.error, /^device is already registered; .*sudo panda-connect revoke /);
    assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code, device: makeDevice("Fresh host") } })).status, 200, "the code was not used up");
  });
});

describe("headless host enrollment", () => {
  let h: Harness;
  before(async () => { h = await startHarness(); });
  after(() => h.close());

  test("enroll code signs a host in once; pair codes do not work there", async () => {
    const device = makeDevice("Headless", "linux");
    const pairCode = await mintCode(h, "pair");
    assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code: pairCode, device } })).status, 403);
    const code = await mintCode(h, "enroll-host");
    const r = await http(h.port, "POST", "/v1/auth/code", { body: { code, device } });
    assert.equal(r.status, 200);
    assert.deepEqual(r.json.account, { id: h.relay.accountId, login: "pandaos-test", avatarUrl: "" });
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(r.json.token) })).status, 200);
    assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code, device: makeDevice("Again") } })).status, 403, "single use");
  });

  test("enroll codes expire", async () => {
    const fresh = await mintCode(h, "enroll-host");
    h.clock.advance(TEN_MIN);
    assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code: fresh, device: makeDevice("Expired") } })).status, 403);
  });

  test("bad bodies get 400", async () => {
    assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { device: makeDevice("x") } })).status, 400);
    assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code: "x", device: {} } })).status, 400);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: "x", verifier: "y" } })).status, 400);
    assert.equal((await http(h.port, "GET", "/v1/auth/code")).status, 405);
    assert.equal((await http(h.port, "POST", "/v1/auth/github", { body: {} })).status, 404, "no GitHub sign-in here");
  });
});

describe("rate limits", () => {
  test("per-IP then global on /v1/pair/*, /v1/auth/* and the approval POST (client IPs from the proxy socket)", async () => {
    const h = await startHarness({ proxy: true, rateLimits: { ...LOOSE_LIMITS, auth: { perIp: 3, global: 5, windowMs: 60_000 }, poll: { perIp: 2, global: 100, windowMs: 60_000 } } });
    try {
      const via = { socketPath: h.proxyPath, host: "127.0.0.1" };
      const start = (ip: string) => http(h.port, "POST", "/v1/pair/start", { ...via, body: { device: makeDevice("R"), challenge: pkce().challenge }, headers: { "x-forwarded-for": ip } });
      for (let i = 0; i < 3; i++) assert.equal((await start("203.0.113.1")).status, 200);
      assert.equal((await start("203.0.113.1")).status, 429, "per IP");
      assert.equal((await http(h.port, "POST", "/v1/auth/code", { ...via, body: { code: "x", device: makeDevice("R") }, headers: { "x-forwarded-for": "203.0.113.1" } })).status, 429);
      assert.equal((await http(h.port, "POST", "/connect", {
        ...via, body: "request=x", headers: { "content-type": "application/x-www-form-urlencoded", origin: "http://127.0.0.1", "x-forwarded-for": "203.0.113.1" },
      })).status, 429);
      assert.equal((await start("203.0.113.2")).status, 200);
      assert.equal((await start("203.0.113.3")).status, 200);
      assert.equal((await start("203.0.113.4")).status, 429, "global");
      const poll = () => http(h.port, "POST", "/v1/auth/pair", { ...via, body: { requestId: "a".repeat(43), verifier: "b".repeat(43) }, headers: { "x-forwarded-for": "198.51.100.7" } });
      assert.equal((await poll()).status, 410);
      assert.equal((await poll()).status, 410);
      assert.equal((await poll()).status, 429);
      h.clock.advance(60_000);
      assert.equal((await start("203.0.113.1")).status, 200, "window resets");
    } finally {
      await h.close();
    }
  });

  test("at most 20 pending requests per listener", async () => {
    const h = await startHarness({ pendingLimits: { perListener: 20, perClient: 1000, perSubnet: 1000 } });
    try {
      for (let i = 0; i < 20; i++) await startPair(h, makeDevice(`P${i}`));
      const r = await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("P20"), challenge: pkce().challenge } });
      assert.equal(r.status, 429);
      h.clock.advance(10 * 60_000);
      await startPair(h, makeDevice("After expiry"));
    } finally {
      await h.close();
    }
  });

  test("default limits are the documented ones", () => {
    assert.deepEqual(DEFAULT_RATE_LIMITS.auth, { perIp: 10, global: 300, windowMs: 60_000 });
  });
});
