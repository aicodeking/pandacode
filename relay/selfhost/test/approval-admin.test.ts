import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { adminRequest, runAdminCommand } from "../admin.ts";
import { createIpLimiter, subnet48Key } from "../limiter.ts";
import { printAdmin } from "../print-admin.ts";
import { openStore } from "../store.ts";
import {
  type Harness, FORM, bearer, http, makeClock, makeDevice, mintBoundCode, mintCode, openPage, pairDevice, pkce, startHarness, startOnTunnel, startPair, submit, tunnel, tunnelProof,
} from "./helpers.ts";

/** Review fixes: Origin null, PandaCode's cancel, page wording, admin deny/clear/rotate, /48 limiter bound, state migration. */

describe("the approval form's Origin check", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true }); });
  after(() => h.close());

  test("Origin: null counts only with Sec-Fetch-Site: same-origin", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Null origin"));
    const page = await openPage(h, requestId);
    const fields = { request: requestId, csrf: page.csrf, code: await mintCode(h), action: "approve" };
    const post = (headers: Record<string, string>) =>
      http(h.port, "POST", "/connect", { body: new URLSearchParams(fields).toString(), headers: { "content-type": FORM, cookie: page.cookie, ...headers } });
    assert.equal((await post({ origin: "null" })).status, 403, "null without Sec-Fetch-Site");
    assert.equal((await post({ origin: "null", "sec-fetch-site": "cross-site" })).status, 403, "null from another site");
    assert.equal((await post({ origin: "null", "sec-fetch-site": "same-site" })).status, 403, "null from a sibling origin");
    assert.equal((await post({ origin: "null", "sec-fetch-site": "none" })).status, 403);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 428, "nothing approved yet");
    const ok = await post({ origin: "null", "sec-fetch-site": "same-origin" });
    assert.equal(ok.status, 200, ok.text);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 200);
  });

  test("Origin: null with Sec-Fetch-Site: same-origin still needs the CSRF cookie and token", async () => {
    const t = tunnel(h);
    const { requestId, confirmation } = await startOnTunnel(h, makeDevice("Null tunnel"));
    const page = await t.page(requestId);
    const nullOrigin = { origin: "null", "sec-fetch-site": "same-origin" };
    assert.equal((await t.submit({ request: requestId, csrf: page.csrf, confirmation, action: "approve" }, nullOrigin)).status, 403, "no cookie");
    assert.equal((await t.submit({ request: requestId, csrf: "x".repeat(43), confirmation, action: "approve" }, { ...nullOrigin, cookie: page.cookie })).status, 403, "wrong token");
    assert.equal((await t.submit({ request: requestId, csrf: page.csrf, confirmation, action: "approve" }, { ...nullOrigin, cookie: page.cookie })).status, 200);
  });
});

describe("POST /v1/pair/cancel", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true }); });
  after(() => h.close());

  test("PandaCode cancels with its verifier; the page then says cancelled and approving does nothing", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Cancelled"));
    const page = await openPage(h, requestId);
    assert.equal((await http(h.port, "POST", "/v1/pair/cancel", { body: { requestId, verifier: pkce().verifier } })).status, 403, "another verifier");
    assert.equal((await http(h.port, "POST", "/v1/pair/cancel", { body: { requestId } })).status, 400);
    assert.equal((await http(h.port, "GET", "/v1/pair/cancel")).status, 405);
    const cancelled = await http(h.port, "POST", "/v1/pair/cancel", { body: { requestId, verifier } });
    assert.equal(cancelled.status, 200);
    assert.deepEqual(cancelled.json, { ok: true });
    assert.equal((await http(h.port, "POST", "/v1/pair/cancel", { body: { requestId, verifier } })).status, 410, "only once");
    const shown = await openPage(h, requestId);
    assert.equal(shown.reply.status, 410);
    assert.match(shown.reply.text, /Request cancelled/);
    const approve = await submit(h, { request: requestId, csrf: page.csrf, code: await mintCode(h), action: "approve" }, { cookie: page.cookie });
    assert.equal(approve.status, 410);
    assert.match(approve.text, /Request cancelled/);
    assert.doesNotMatch(approve.text, /Device approved/);
    const gone = await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } });
    assert.equal(gone.status, 410);
    assert.deepEqual(gone.json, { error: "pairing request was cancelled" });
  });

  test("an approved or denied request cannot be cancelled", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Approved first"));
    const page = await openPage(h, requestId);
    assert.equal((await submit(h, { request: requestId, csrf: page.csrf, code: await mintBoundCode(h, requestId), action: "deny" }, { cookie: page.cookie })).status, 200);
    assert.equal((await http(h.port, "POST", "/v1/pair/cancel", { body: { requestId, verifier } })).status, 410);
    assert.match((await openPage(h, requestId)).reply.text, /Request denied/);
    // Polling says why, exactly as PandaCode matches it: a deliberate deny is not a timeout.
    assert.deepEqual((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).json, { error: "pairing request was denied" });
    assert.deepEqual((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: "u".repeat(43), verifier } })).json, { error: "pairing request expired" });
  });

  test("cancel works over the tunnel for a codeless request", async () => {
    const t = tunnel(h);
    const { requestId, verifier } = await startOnTunnel(h, makeDevice("Tunnel cancel"));
    assert.equal((await t.post("/v1/pair/cancel", { requestId, verifier })).status, 200);
    assert.match((await t.page(requestId)).reply.text, /Request cancelled/);
  });
});

describe("approval page wording", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true }); });
  after(() => h.close());

  test("commands in messages render as <code>, never literal backticks", async () => {
    const { requestId } = await startPair(h, makeDevice("Wrong code"));
    const page = await openPage(h, requestId);
    const wrong = await submit(h, { request: requestId, csrf: page.csrf, code: "ZZZZZ-ZZZZZ", action: "approve" }, { cookie: page.cookie });
    assert.equal(wrong.status, 403);
    assert.match(wrong.text, new RegExp(`<code>sudo panda-connect approve ${requestId} --grant control</code>`));
    assert.doesNotMatch(wrong.text, /approve-code/, "the page prints `approve`, never its alias");
    assert.doesNotMatch(wrong.text, /`/);
  });

  test("the approved page names only the next step for the request's state", async () => {
    // A code bound to the request (root's `approve`, which then grants itself): return to PandaCode; the command grants.
    const boundDevice = makeDevice("Bound code");
    const bound = await startPair(h, boundDevice);
    const minted = await adminRequest(h.adminPath, { cmd: "approve-code", id: bound.requestId });
    const boundPage = await openPage(h, bound.requestId);
    const boundOk = await submit(h, { request: bound.requestId, csrf: boundPage.csrf, code: String(minted.code), action: "approve" }, { cookie: boundPage.cookie });
    assert.equal(boundOk.status, 200);
    assert.match(boundOk.text, /Device approved/);
    assert.match(boundOk.text, /<p>Return to PandaCode: it finishes signing in on its own, and you can close this page\. The <code>sudo panda-connect approve<\/code> still waiting in the server(&#39;|')s terminal then grants it access here\.<\/p>/);
    assert.doesNotMatch(boundOk.text, /approve-code|Run on|panda-connect grant/, "one step, not every fallback");

    // An unbound `pair` code grants nothing: the one next step is the root grant command.
    const unboundDevice = makeDevice("Unbound code");
    const unbound = await startPair(h, unboundDevice);
    const unboundPage = await openPage(h, unbound.requestId);
    const unboundOk = await submit(h, { request: unbound.requestId, csrf: unboundPage.csrf, code: await mintCode(h), action: "approve" }, { cookie: unboundPage.cookie });
    assert.equal(unboundOk.status, 200);
    assert.match(unboundOk.text, new RegExp(`once it has opened the server, run <code>sudo panda-connect grant ${unboundDevice.id} control</code> as root on the server\\.`));

    // The SSH page's Approve grants nothing either.
    const tunnelDevice = makeDevice("Tunnel grant");
    const codeless = await startOnTunnel(h, tunnelDevice);
    const t = tunnel(h);
    const tunnelPage = await t.page(codeless.requestId);
    const tunnelOk = await t.submit({ request: codeless.requestId, csrf: tunnelPage.csrf, confirmation: codeless.confirmation, action: "approve" }, { cookie: tunnelPage.cookie });
    assert.equal(tunnelOk.status, 200);
    assert.match(tunnelOk.text, new RegExp(`<code>sudo panda-connect grant ${tunnelDevice.id} control</code>`));

    // Reloaded before PandaCode signed in: only "return to PandaCode".
    const reloaded = await t.page(codeless.requestId);
    assert.match(reloaded.reply.text, /Device approved/);
    assert.match(reloaded.reply.text, /<p>Return to PandaCode: it finishes signing in on its own, and you can close this page\.<\/p>/);
    // Reloaded after it signed in: the grant, if PandaCode still waits for one.
    const polled = await t.post("/v1/auth/pair", { requestId: codeless.requestId, verifier: codeless.verifier });
    assert.equal(polled.status, 200);
    const signedIn = await t.page(codeless.requestId);
    assert.match(signedIn.reply.text, new RegExp(`This device is signed in\\. Next: if PandaCode shows it as waiting for approval, run <code>sudo panda-connect grant ${tunnelDevice.id} control</code> on the server\\.`));
  });

  test("the codeless page does not autofocus Approve", async () => {
    const { requestId } = await startOnTunnel(h, makeDevice("Codeless page"));
    const page = await tunnel(h).page(requestId);
    assert.match(page.reply.text, /needs no pairing code/);
    // A script holding the connect secret can approve too: the page must not present the click as a human check.
    assert.match(page.reply.text, /including a script running as that user/);
    // It asks for the confirmation only PandaCode's dialog shows.
    assert.match(page.reply.text, /<input type="text" id="confirmation" name="confirmation"/);
    assert.match(page.reply.text, /Only that dialog shows it/);
    assert.doesNotMatch(page.reply.text, /\bautofocus\b/);
  });
});

describe("admin: pending, deny, clear, rotate-connect-secret", () => {
  test("pending lists request ids; deny by request or device id frees the slot; clear denies the rest", async () => {
    const h = await startHarness({ tunnel: true });
    try {
      const a = await startPair(h, makeDevice("A"));
      const bDevice = makeDevice("B");
      const b = await startPair(h, bDevice);
      const c = await startOnTunnel(h, makeDevice("C"));
      const pending = await adminRequest(h.adminPath, { cmd: "pending" });
      const rows = pending.requests as any[];
      assert.deepEqual(rows.map((r) => r.name).sort(), ["A", "B", "C"]);
      const rowC = rows.find((r) => r.name === "C");
      assert.equal(rowC.requestId, c.requestId);
      assert.equal(rowC.codeless, true);
      assert.equal(rowC.from, "SSH tunnel");
      assert.equal(rowC.expiresIn, 600);
      assert.deepEqual(await adminRequest(h.adminPath, { cmd: "deny", id: a.requestId }), { ok: true, denied: 1, withdrawn: 0 });
      assert.deepEqual(await adminRequest(h.adminPath, { cmd: "deny", id: bDevice.id }), { ok: true, denied: 1, withdrawn: 0 });
      assert.equal((await adminRequest(h.adminPath, { cmd: "deny", id: a.requestId })).ok, false, "already denied");
      assert.equal((await adminRequest(h.adminPath, { cmd: "deny" } as any)).ok, false);
      assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: a.requestId, verifier: a.verifier } })).status, 410);
      assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: b.requestId, verifier: b.verifier } })).status, 410);
      assert.deepEqual(await adminRequest(h.adminPath, { cmd: "clear" }), { ok: true, denied: 1 });
      assert.deepEqual((await adminRequest(h.adminPath, { cmd: "pending" })).requests, []);
      assert.match((await tunnel(h).page(c.requestId)).reply.text, /Request denied/);
    } finally {
      await h.close();
    }
  });

  test("deny matches a device id case-insensitively, as approve-code does", async () => {
    const h = await startHarness();
    try {
      const device = makeDevice("Upper");
      const { requestId, verifier } = await startPair(h, device);
      assert.deepEqual(await adminRequest(h.adminPath, { cmd: "deny", id: device.id.toUpperCase() }), { ok: true, denied: 1, withdrawn: 0 });
      assert.deepEqual((await adminRequest(h.adminPath, { cmd: "pending" })).requests, []);
      assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 410);
      // Request ids are case-sensitive base64url: a case-swapped request id matches nothing.
      const other = await startPair(h, makeDevice("Other"));
      const swapped = other.requestId.replace(/[a-z]/i, (c) => (c === c.toLowerCase() ? c.toUpperCase() : c.toLowerCase()));
      if (swapped !== other.requestId) assert.equal((await adminRequest(h.adminPath, { cmd: "deny", id: swapped })).ok, false);
    } finally {
      await h.close();
    }
  });

  test("rotate-connect-secret: the old secret stops working, devices stay signed in, codeless requests end", async () => {
    const h = await startHarness({ tunnel: true });
    try {
      const t = tunnel(h);
      const { token } = await pairDevice(h, makeDevice("Signed in"));
      const old = h.relay.connectSecret;
      const waiting = await startOnTunnel(h, makeDevice("Waiting codeless"));
      const coded = await startPair(h, makeDevice("Waiting with a code"));
      let rewritten = "";
      const reply = runAdminCommand(h.relay, { cmd: "rotate-connect-secret" }, { connectSecretRotated: (s) => { rewritten = s; } });
      assert.deepEqual(reply, { ok: true, deniedRequests: 1, droppedApproved: 0, clearedOffers: 0, secretFile: true });
      assert.notEqual(h.relay.connectSecret, old);
      assert.equal(rewritten, h.relay.connectSecret);
      assert.match(rewritten, /^[A-Za-z0-9_-]{43}$/);
      const oldChallenge = pkce().challenge;
      const stale = await t.post("/v1/pair/start", { device: makeDevice("Old secret"), challenge: oldChallenge, secretProof: await tunnelProof(h, oldChallenge, old) });
      assert.equal(stale.status, 403, "the old secret is refused");
      await startOnTunnel(h, makeDevice("New secret"));
      assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(token) })).status, 200, "nobody is signed out");
      assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: waiting.requestId, verifier: waiting.verifier } })).status, 410);
      assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: coded.requestId, verifier: coded.verifier } })).status, 428, "requests needing a code stay");
      const state = JSON.parse(readFileSync(join(h.dir, "state", "state.json"), "utf8"));
      assert.equal(state.connectSecret, h.relay.connectSecret, "persisted");
      // Over the socket, without a secret file to rewrite: the request started with the new secret ends too.
      const viaSocket = await adminRequest(h.adminPath, { cmd: "rotate-connect-secret" });
      assert.deepEqual(viaSocket, { ok: true, deniedRequests: 1, droppedApproved: 0, clearedOffers: 0, secretFile: false });
    } finally {
      await h.close();
    }
  });

  test("rotate-connect-secret also drops codeless requests approved but not yet signed in, and says how many", async () => {
    const h = await startHarness({ tunnel: true });
    try {
      const t = tunnel(h);
      // Started and confirmed with the old secret: approved on the tunnel page, but PandaCode has not polled yet.
      const approved = await startOnTunnel(h, makeDevice("Approved, not signed in"));
      const page = await t.page(approved.requestId);
      const ok = await t.submit({ request: approved.requestId, csrf: page.csrf, confirmation: approved.confirmation, action: "approve" }, { cookie: page.cookie });
      assert.equal(ok.status, 200, ok.text);
      assert.equal(h.relay.pairing.get(approved.requestId)?.status, "approved");
      const waiting = await startOnTunnel(h, makeDevice("Still waiting"));
      // An approved request that needed a code was not made codeless by the secret: it stays.
      const coded = await startPair(h, makeDevice("Approved with a code"));
      const code = await mintBoundCode(h, coded.requestId);
      const codedPage = await openPage(h, coded.requestId);
      const codedOk = await submit(h, { request: coded.requestId, csrf: codedPage.csrf, code, action: "approve" }, { cookie: codedPage.cookie });
      assert.equal(codedOk.status, 200, codedOk.text);
      assert.equal(h.relay.pairing.get(coded.requestId)?.status, "approved");

      const reply = runAdminCommand(h.relay, { cmd: "rotate-connect-secret" }, {});
      assert.deepEqual(reply, { ok: true, deniedRequests: 1, droppedApproved: 1, clearedOffers: 0, secretFile: false });
      const polled = await t.post("/v1/auth/pair", { requestId: approved.requestId, verifier: approved.verifier });
      assert.equal(polled.status, 410, "no token for a request the old secret approved");
      assert.match(String(polled.json.error), /denied/);
      assert.equal(h.relay.pairing.get(approved.requestId)?.status, "denied");
      assert.equal((await t.post("/v1/auth/pair", { requestId: waiting.requestId, verifier: waiting.verifier })).status, 410);
      const codedPoll = await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: coded.requestId, verifier: coded.verifier } });
      assert.equal(codedPoll.status, 200, "an approved request that needed a code still signs in");
      assert.equal(typeof codedPoll.json.token, "string");

      const out: string[] = [];
      printAdmin({ json: false, command: "rotate-connect-secret" }, reply, (line) => out.push(line));
      assert.match(out.join("\n"), /1 waiting SSH pairing request was denied\. Withdrew 1 approved request waiting for collection \(codeless, or carrying a Control grant\): it will not sign in\./);
      const plural: string[] = [];
      printAdmin({ json: false, command: "rotate-connect-secret" }, { ok: true, deniedRequests: 0, droppedApproved: 2, secretFile: true }, (line) => plural.push(line));
      assert.match(plural.join("\n"), /Devices stay signed in\. Withdrew 2 approved requests waiting for collection \(codeless, or carrying a Control grant\): they will not sign in\./);
    } finally {
      await h.close();
    }
  });

  test("a secret file that cannot be rewritten is reported", async () => {
    const h = await startHarness({ tunnel: true });
    try {
      const reply = runAdminCommand(h.relay, { cmd: "rotate-connect-secret" }, { connectSecretRotated: () => { throw new Error("EACCES"); } });
      assert.equal(reply.ok, false);
      assert.match(String(reply.error), /could not be rewritten/);
    } finally {
      await h.close();
    }
  });
});

describe("state: the connect secret is stored apart from the session secret", () => {
  test("older state without one gets a random one, kept across restarts", () => {
    const dir = mkdtempSync("/tmp/pdr-");
    try {
      const stateDir = join(dir, "s");
      mkdirSync(stateDir, { mode: 0o700 });
      const legacy = { version: 1, relayId: "0".repeat(32), sessionSecret: "s".repeat(64), devices: [], push: [] };
      writeFileSync(join(stateDir, "state.json"), JSON.stringify(legacy), { mode: 0o600 });
      const first = openStore(stateDir).get().connectSecret;
      assert.match(first, /^[A-Za-z0-9_-]{43}$/);
      assert.equal(openStore(stateDir).get().connectSecret, first, "written on first open");
      assert.equal(openStore(stateDir).get().sessionSecret, legacy.sessionSecret);
      writeFileSync(join(stateDir, "state.json"), JSON.stringify({ ...legacy, connectSecret: "short" }), { mode: 0o600 });
      assert.throws(() => openStore(stateDir), /connectSecret is invalid/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("rate limits: one IPv6 /48 cannot fill the key table", () => {
  test("subnet48Key groups IPv6 /64 keys by /48 and leaves everything else alone", () => {
    assert.equal(subnet48Key("proxy:2001:db8:1:2::/64"), "proxy:2001:db8:1::/48");
    assert.equal(subnet48Key("tcp:203.0.113.9"), null);
    assert.equal(subnet48Key("tunnel:ssh-tunnel"), null);
  });

  test("fresh /64s of one /48 share a budget; another /48 keeps its own", () => {
    const clock = makeClock();
    const hit = createIpLimiter({ perIp: 2, global: 1000, windowMs: 60_000 }, clock.now);
    let allowed = 0;
    for (let i = 0; i < 100; i++) if (hit(`proxy:2001:db8:1:${i.toString(16)}::/64`)) allowed++;
    assert.equal(allowed, 8, "4 times the per-key budget for the whole /48");
    assert.ok(hit("proxy:2001:db8:2:0::/64"), "another /48");
    assert.ok(hit("proxy:203.0.113.1"), "IPv4 is unaffected");
    clock.advance(60_000);
    assert.ok(hit("proxy:2001:db8:1:ffff::/64"), "the window resets");
  });
});
