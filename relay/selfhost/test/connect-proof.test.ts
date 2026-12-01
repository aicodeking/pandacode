import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { CONNECT_PROOF_CONTEXT, MAX_SPENT_NONCES, NONCE_TTL_MS, connectProofMac, createConnectNonces } from "../connect-proof.ts";
import { PLAIN_SECRET_ERROR, SECRET_MISMATCH_ERROR, STALE_NONCE_ERROR, denyNeedsCode, DENY_NEEDS_CONFIRMATION, CONFIRMATION_MISMATCH } from "../pair-routes.ts";
import { prose } from "../page.ts";
import {
  type Harness, makeClock, formState, makeDevice, mintBoundCode, openPage, pkce, startHarness, startOnTunnel, startPair, submit, tunnel, tunnelProof,
} from "./helpers.ts";

const SECRET = "A".repeat(21) + "b".repeat(22);
const CHALLENGE = "c".repeat(43);

describe("connect-secret challenge-response (connect-proof.ts)", () => {
  test("the MAC is HMAC-SHA256(secret, context|nonce|challenge), base64url: the vector auth.rs checks too", () => {
    assert.equal(CONNECT_PROOF_CONTEXT, "pandaos-relay connect-secret v1");
    assert.equal(connectProofMac(SECRET, "n".repeat(54), CHALLENGE), "KRO5zp6r_8h6zozCLrYcw3H5GZSDW65cipMYq6pEdAY");
  });

  test("a nonce works once, for its challenge and secret only, and only while it is fresh", () => {
    const clock = makeClock();
    const nonces = createConnectNonces("session-secret", clock.now);
    const { nonce, expiresIn } = nonces.issue();
    assert.match(nonce, /^[A-Za-z0-9_-]{54}$/);
    assert.equal(expiresIn, NONCE_TTL_MS / 1000);
    const mac = connectProofMac(SECRET, nonce, CHALLENGE);
    assert.equal(nonces.verify(SECRET, CHALLENGE, { nonce, mac: connectProofMac("x".repeat(43), nonce, CHALLENGE) }), "mismatch", "another secret");
    assert.equal(nonces.verify(SECRET, "d".repeat(43), { nonce, mac }), "mismatch", "bound to the challenge");
    assert.equal(nonces.verify(SECRET, CHALLENGE, { nonce, mac }), "ok");
    assert.equal(nonces.verify(SECRET, CHALLENGE, { nonce, mac }), "stale", "a replay is refused");

    const late = nonces.issue().nonce;
    clock.advance(NONCE_TTL_MS);
    assert.equal(nonces.verify(SECRET, CHALLENGE, { nonce: late, mac: connectProofMac(SECRET, late, CHALLENGE) }), "stale", "expired");
  });

  test("only this relay's nonces count: forged, tampered, future or another relay's nonces are stale", () => {
    const clock = makeClock();
    const nonces = createConnectNonces("session-secret", clock.now);
    const other = createConnectNonces("another-relay", clock.now).issue().nonce;
    const proofOf = (nonce: string) => ({ nonce, mac: connectProofMac(SECRET, nonce, CHALLENGE) });
    assert.equal(nonces.verify(SECRET, CHALLENGE, proofOf(other)), "stale");
    assert.equal(nonces.verify(SECRET, CHALLENGE, proofOf("n".repeat(54))), "stale");
    const real = nonces.issue().nonce;
    const tampered = `${real.slice(0, 20)}${real[20] === "A" ? "B" : "A"}${real.slice(21)}`;
    assert.equal(nonces.verify(SECRET, CHALLENGE, proofOf(tampered)), "stale");
    const future = createConnectNonces("session-secret", () => clock.now() + 5_000).issue().nonce;
    assert.equal(nonces.verify(SECRET, CHALLENGE, proofOf(future)), "stale", "a nonce from the future (clock stepped back)");
  });

  test("malformed proofs and an empty secret never pass", () => {
    const nonces = createConnectNonces("session-secret", Date.now);
    const { nonce } = nonces.issue();
    for (const bad of [null, 42, "x", [], {}, { nonce }, { mac: "m".repeat(43) }, { nonce: 1, mac: "m".repeat(43) }, { nonce, mac: "short" }, { nonce: "bad nonce", mac: "m".repeat(43) }]) {
      assert.equal(nonces.verify(SECRET, CHALLENGE, bad), "malformed", JSON.stringify(bad));
    }
    assert.equal(nonces.verify("", CHALLENGE, { nonce, mac: connectProofMac("", nonce, CHALLENGE) }), "mismatch");
  });

  test("spent nonces are bounded: past MAX_SPENT_NONCES live ones, a valid proof is refused until some expire", () => {
    const clock = makeClock();
    const nonces = createConnectNonces("session-secret", clock.now);
    const spend = () => {
      const { nonce } = nonces.issue();
      return nonces.verify(SECRET, CHALLENGE, { nonce, mac: connectProofMac(SECRET, nonce, CHALLENGE) });
    };
    for (let i = 0; i < MAX_SPENT_NONCES; i++) assert.equal(spend(), "ok");
    assert.equal(spend(), "stale", "fails closed");
    clock.advance(NONCE_TTL_MS);
    assert.equal(spend(), "ok", "expired ones are forgotten");
  });
});

describe("pair/start over the tunnel: challenge-response on the wire", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true }); });
  after(async () => { await h.close(); });

  test("a nonce reply is not cached; a valid proof is codeless; replaying the same proof is refused as stale", async () => {
    const t = tunnel(h);
    const nonce = await t.post("/v1/pair/nonce", {});
    assert.equal(nonce.status, 200);
    assert.equal(nonce.headers["cache-control"], "no-store");
    assert.ok(!nonce.text.includes(h.relay.connectSecret));
    const p = pkce();
    const secretProof = await tunnelProof(h, p.challenge);
    const first = await t.post("/v1/pair/start", { device: makeDevice("First"), challenge: p.challenge, secretProof });
    assert.equal(first.status, 200, first.text);
    assert.equal(first.json.codeless, true);
    const replay = await t.post("/v1/pair/start", { device: makeDevice("Replay"), challenge: p.challenge, secretProof });
    assert.equal(replay.status, 403);
    assert.deepEqual(replay.json, { error: STALE_NONCE_ERROR });
    assert.equal((await t.get("/v1/pair/nonce")).status, 405);
  });

  test("a proof for another request's challenge is refused", async () => {
    const t = tunnel(h);
    const mine = pkce();
    const proof = await tunnelProof(h, pkce().challenge);
    const r = await t.post("/v1/pair/start", { device: makeDevice("Moved proof"), challenge: mine.challenge, secretProof: proof });
    assert.equal(r.status, 403);
    assert.deepEqual(r.json, { error: SECRET_MISMATCH_ERROR });
  });

  test("the secret itself is refused on the tunnel, even when it is right", async () => {
    const r = await tunnel(h).post("/v1/pair/start", { device: makeDevice("Plain"), challenge: pkce().challenge, secret: h.relay.connectSecret });
    assert.equal(r.status, 400);
    assert.deepEqual(r.json, { error: PLAIN_SECRET_ERROR });
    assert.equal(h.relay.pairing.pending().filter((x) => x.device.name === "Plain").length, 0);
  });
});

describe("Deny needs the same confirmation or code as Approve", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true }); });
  after(async () => { await h.close(); });

  test("codeless page: the CSRF token alone cannot deny; a wrong confirmation counts; the right one denies", async () => {
    const t = tunnel(h);
    const started = await startOnTunnel(h, makeDevice("Deny codeless"));
    const page = await t.page(started.requestId);
    assert.doesNotMatch(page.reply.text, /formnovalidate/, "the browser asks for the confirmation on Deny too");
    assert.match(page.reply.text, /Approve and Deny both need it/);
    const bare = await t.submit({ request: started.requestId, csrf: page.csrf, action: "deny" }, { cookie: page.cookie });
    assert.equal(bare.status, 403);
    assert.ok(bare.text.includes(prose(DENY_NEEDS_CONFIRMATION)));
    assert.equal(h.relay.pairing.get(started.requestId)?.status, "pending");
    assert.equal(h.relay.pairing.get(started.requestId)?.failures, 0, "an empty field is a prompt, not a miss");

    const again = await t.page(started.requestId);
    const wrong = await t.submit({ request: started.requestId, csrf: again.csrf, confirmation: "ZZZ-ZZZ", action: "deny" }, { cookie: again.cookie });
    assert.equal(wrong.status, 403);
    assert.ok(wrong.text.includes(prose(CONFIRMATION_MISMATCH)));
    const session = again.cookie.split("=")[1];
    assert.equal(h.relay.pairing.get(started.requestId)?.sessionFailures.get(session), 1, "a wrong confirmation on Deny counts like one on Approve, against its page session");
    assert.equal(h.relay.pairing.get(started.requestId)?.failures, 0, "never against the request itself");

    const last = await t.page(started.requestId);
    const denied = await t.submit({ request: started.requestId, csrf: last.csrf, confirmation: started.confirmation.toLowerCase(), action: "deny" }, { cookie: last.cookie });
    assert.equal(denied.status, 200);
    assert.match(denied.text, /Request denied/);
    const poll = await t.post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier });
    assert.deepEqual([poll.status, poll.json], [410, { error: "pairing request was denied" }]);
  });

  test("code page: Deny without a code leaves the request pending; a wrong code counts; a bound code denies and is used up", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Deny with code"));
    const page = await openPage(h, requestId);
    assert.match(page.reply.text, /Approve and Deny both need a code/);
    const bare = await submit(h, { request: requestId, csrf: page.csrf, action: "deny" }, { cookie: page.cookie });
    assert.equal(bare.status, 403);
    assert.ok(bare.text.includes(prose(denyNeedsCode(requestId))));
    assert.equal(h.relay.pairing.get(requestId)?.status, "pending");

    const wrongPage = await openPage(h, requestId);
    const wrong = await submit(h, { request: requestId, csrf: wrongPage.csrf, code: "00000-00000", action: "deny" }, { cookie: wrongPage.cookie });
    assert.equal(wrong.status, 403);
    assert.equal(h.relay.pairing.get(requestId)?.failures, 1);

    const code = await mintBoundCode(h, requestId);
    const okPage = await openPage(h, requestId);
    assert.equal((await submit(h, { request: requestId, csrf: okPage.csrf, code, action: "deny" }, { cookie: okPage.cookie })).status, 200);
    assert.equal(h.relay.pairing.get(requestId)?.status, "denied");
    assert.equal((await submit(h, { request: requestId, csrf: okPage.csrf, code, action: "approve" }, { cookie: okPage.cookie })).status, 410, "denied stays denied");
    assert.equal(h.relay.pairing.liveCodes("pair"), 0, "the code was used up");
    const poll = await tunnel(h).post("/v1/auth/pair", { requestId, verifier });
    assert.equal(poll.status, 410);
  });

  test("five wrong confirmations on Deny lock that page session, like Approve; the request stays open", async () => {
    const t = tunnel(h);
    const started = await startOnTunnel(h, makeDevice("Deny misses"));
    const page = await t.page(started.requestId);
    for (let i = 0; i < 5; i++) {
      const r = await t.submit({ request: started.requestId, csrf: page.csrf, confirmation: "ZZZ-ZZZ", action: "deny" }, { cookie: page.cookie });
      assert.equal(r.status, 403);
      assert.match(r.text, i < 4 ? /confirmation does not match/ : /Too many wrong answers/);
      if (i < 4) assert.deepEqual(formState(r), { csrf: page.csrf, cookie: page.cookie }, "the form shown again keeps its session");
    }
    const locked = await t.submit({ request: started.requestId, csrf: page.csrf, confirmation: started.confirmation, action: "deny" }, { cookie: page.cookie });
    assert.equal(locked.status, 403, "a locked session answers nothing more, not even the right confirmation");
    assert.match(locked.text, /Too many wrong answers/);
    assert.equal(h.relay.pairing.get(started.requestId)?.status, "pending");
    const fresh = await t.page(started.requestId);
    const denied = await t.submit({ request: started.requestId, csrf: fresh.csrf, confirmation: started.confirmation, action: "deny" }, { cookie: fresh.cookie });
    assert.equal(denied.status, 200);
    assert.equal(h.relay.pairing.get(started.requestId)?.status, "denied");
  });
});
