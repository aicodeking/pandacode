import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { MAX_CODE_FAILURES } from "../config.ts";
import { LOOSE_LIMITS, makeDevice, startHarness, startOnTunnel, tunnel } from "./helpers.ts";

/**
 * Someone who learns a codeless request's id (it is in the approval page URL) can neither end that request with
 * wrong confirmations nor spend the connect-secret holder's rate lane: wrong answers count per page session (CSRF
 * cookie nonce), and only the PKCE verifier (polls, cancel) or the confirmation itself (the form) earns the
 * `tunnel-secret` lane (pair-routes.ts `submitLane`, `pageLane`).
 */

describe("a known request id cannot kill or starve a codeless request", () => {
  test("wrong confirmations from other page sessions lock those sessions only; the user's own session still approves", async () => {
    const h = await startHarness({ tunnel: true });
    try {
      const t = tunnel(h);
      const started = await startOnTunnel(h, makeDevice("Victim"));
      // The user opens the page first.
      const mine = await t.page(started.requestId);
      // Someone who saw the URL opens three sessions and spends each one's wrong answers.
      for (let s = 0; s < 3; s++) {
        const theirs = await t.page(started.requestId);
        for (let i = 0; i < MAX_CODE_FAILURES; i++) {
          const r = await t.submit({ request: started.requestId, csrf: theirs.csrf, confirmation: "ZZZ-ZZZ", action: "deny" }, { cookie: theirs.cookie });
          assert.equal(r.status, 403);
        }
        const locked = await t.submit({ request: started.requestId, csrf: theirs.csrf, confirmation: started.confirmation, action: "deny" }, { cookie: theirs.cookie });
        assert.match(locked.text, /Too many wrong answers/, "a locked session cannot go on guessing, even with the right answer");
      }
      const r = h.relay.pairing.get(started.requestId);
      assert.equal(r?.status, "pending", "the request is still open");
      assert.equal(r?.failures, 0);
      assert.equal(r?.sessionFailures.get(mine.cookie.split("=")[1]), undefined, "the user's session has no misses");
      // The user's own session: one typo, then the right confirmation.
      const typo = await t.submit({ request: started.requestId, csrf: mine.csrf, confirmation: "ZZZ-ZZY", action: "approve" }, { cookie: mine.cookie });
      assert.match(typo.text, /confirmation does not match/);
      const approved = await t.submit({ request: started.requestId, csrf: mine.csrf, confirmation: started.confirmation, action: "approve" }, { cookie: mine.cookie });
      assert.equal(approved.status, 200, approved.text);
      assert.equal((await t.post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier })).status, 200);
    } finally {
      await h.close();
    }
  });

  test("page loads and wrong answers naming a codeless id never spend the secret lane; the confirmation and the verifier do", async () => {
    const limits = { ...LOOSE_LIMITS, auth: { perIp: 3, global: 300, windowMs: 60_000 }, poll: { perIp: 3, global: 900, windowMs: 60_000 } };
    const h = await startHarness({ tunnel: true, rateLimits: limits });
    try {
      const t = tunnel(h);
      const started = await startOnTunnel(h, makeDevice("SSH user"));
      const mine = await t.page(started.requestId);
      assert.equal(mine.reply.status, 200);
      // Someone with the id loads the page until the page lane refuses: PandaCode's polls (secret lane) are untouched.
      const theirs = await t.page(started.requestId);
      assert.equal(theirs.reply.status, 200);
      let refused = 0;
      for (let i = 0; i < 6; i++) if ((await t.get(`/connect?request=${started.requestId}`)).status === 429) refused++;
      assert.ok(refused >= 5, `page loads were refused (${refused})`);
      for (let i = 0; i < 3; i++) assert.equal((await t.post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier })).status, 428, "PandaCode's polls go on");
      // Wrong answers on the exhausted page lane are refused and still count against that session.
      const before = h.relay.pairing.get(started.requestId)?.sessionFailures.get(theirs.cookie.split("=")[1]) ?? 0;
      const wrong = await t.submit({ request: started.requestId, csrf: theirs.csrf, confirmation: "ZZZ-ZZZ", action: "approve" }, { cookie: theirs.cookie });
      assert.equal(wrong.status, 429);
      assert.equal(h.relay.pairing.get(started.requestId)?.sessionFailures.get(theirs.cookie.split("=")[1]), before + 1, "a refused guess still counts");
      // The user's form carries the confirmation: the secret lane, so the flood does not block it.
      const approved = await t.submit({ request: started.requestId, csrf: mine.csrf, confirmation: started.confirmation, action: "approve" }, { cookie: mine.cookie });
      assert.equal(approved.status, 200, approved.text);
      // The poll budget of the secret lane (3) is spent by PandaCode's own polls above: that is all.
      assert.equal((await t.post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier })).status, 429);
    } finally {
      await h.close();
    }
  });
});
