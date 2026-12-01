import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { adminRequest } from "../admin.ts";
import { type AuditEvent, type AuditFields, auditLine, requestLabel } from "../audit.ts";
import { keyFingerprint } from "../pairing.ts";
import {
  type Harness, bearer, http, makeDevice, mintBoundCode, mintCode, openPage, startHarness, startOnTunnel, startPair, submit, tunnel,
} from "./helpers.ts";

/**
 * The relay's audit log (audit.ts): one structured line per pairing, approval, grant, sign-in, revoke and secret
 * rotation, naming the device id, key fingerprint, listener, codeless and grant, and never a secret.
 */

interface Entry { event: AuditEvent; fields: AuditFields; line: string }

describe("audit log", () => {
  let h: Harness;
  let entries: Entry[] = [];
  /** Every secret the flows below handle: none may appear in any audit line. */
  const secrets: string[] = [];
  const events = (event: AuditEvent) => entries.filter((e) => e.event === event);
  const last = (event: AuditEvent) => {
    const found = events(event).at(-1);
    assert.ok(found, `no ${event} line in ${entries.map((e) => e.event).join(", ")}`);
    return found.fields;
  };

  before(async () => {
    h = await startHarness({ tunnel: true, audit: (event, fields) => { entries = [...entries, { event, fields, line: auditLine(event, fields) }]; } });
    secrets.push(h.relay.connectSecret);
  });
  after(async () => { await h.close(); });

  test("the server's host sign-in, a codeless approve-and-grant, its sign-in and a re-registration", async () => {
    const host = makeDevice("pandaos-box", "linux");
    const enrolled = await adminRequest(h.adminPath, { cmd: "sign-in-host", device: host });
    assert.equal(enrolled.ok, true);
    secrets.push(String(enrolled.token));
    assert.deepEqual(last("host.signed-in"), { device: host.id, fingerprint: keyFingerprint(host.publicKey), listener: "admin", reason: "new" });
    assert.deepEqual(last("device.registered"), { device: host.id, fingerprint: keyFingerprint(host.publicKey), listener: "admin", by: "admin" });

    const device = makeDevice("Laptop");
    const started = await startOnTunnel(h, device);
    secrets.push(started.requestId, started.verifier, started.challenge, started.confirmation, started.confirmation.replace("-", ""));
    const about = { device: device.id, fingerprint: keyFingerprint(device.publicKey), codeless: true, request: requestLabel(started.requestId) };
    assert.deepEqual(last("pair.started"), { ...about, listener: "tunnel" });

    const t = tunnel(h);
    const page = await t.page(started.requestId);
    secrets.push(page.csrf, page.cookie.split("=")[1]);
    const wrong = await t.submit({ request: started.requestId, csrf: page.csrf, confirmation: "ZZZ-ZZZ", action: "approve" }, { cookie: page.cookie });
    assert.equal(wrong.status, 403);
    assert.deepEqual(last("pair.wrong-answer"), { ...about, listener: "tunnel", by: "page", reason: "wrong-confirmation" });

    // An older page's approve-grant approves only: no page binds a host grant.
    const ok = await t.submit({ request: started.requestId, csrf: page.csrf, confirmation: started.confirmation, action: "approve-grant" }, { cookie: page.cookie });
    assert.equal(ok.status, 200, ok.text);
    assert.deepEqual(last("pair.approved"), { ...about, listener: "tunnel", by: "confirmation", grant: "none" });

    const polled = await t.post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier });
    assert.equal(polled.status, 200, polled.text);
    secrets.push(String(polled.json.token));
    assert.deepEqual(last("device.registered"), {
      device: device.id, fingerprint: keyFingerprint(device.publicKey), listener: "tunnel", codeless: true, grant: "none", by: "pairing",
    });

    // Root's approve with --grant control: the only grant, audited as the admin's.
    const granted = makeDevice("Granted");
    const g = await startOnTunnel(h, granted);
    secrets.push(g.requestId, g.verifier, g.challenge, g.confirmation, g.confirmation.replace("-", ""));
    assert.equal((await adminRequest(h.adminPath, { cmd: "approve", id: g.requestId, grant: "control" })).ok, true);
    assert.deepEqual(last("pair.approved-grant-control"), {
      device: granted.id, fingerprint: keyFingerprint(granted.publicKey), codeless: true, request: requestLabel(g.requestId), by: "admin", listener: "admin", grant: "control",
    });
    const gPolled = await t.post("/v1/auth/pair", { requestId: g.requestId, verifier: g.verifier });
    assert.equal(gPolled.status, 200, gPolled.text);
    secrets.push(String(gPolled.json.token));
    assert.equal(last("device.registered").grant, "control");
  });

  test("code approvals, deny, failure, cancel, admin deny and clear", async () => {
    const device = makeDevice("Code laptop");
    const { requestId, verifier, challenge } = await startPair(h, device);
    secrets.push(requestId, verifier, challenge);
    const about = { device: device.id, fingerprint: keyFingerprint(device.publicKey), codeless: false, request: requestLabel(requestId) };
    assert.deepEqual(last("pair.started"), { ...about, listener: "tcp" });
    const code = await mintBoundCode(h, requestId);
    secrets.push(code, code.replace("-", ""));
    const page = await openPage(h, requestId);
    assert.equal((await submit(h, { request: requestId, csrf: page.csrf, code, action: "approve" }, { cookie: page.cookie })).status, 200);
    assert.deepEqual(last("pair.approved"), { ...about, listener: "tcp", by: "bound-code", grant: "none" });

    // A code page that sees five wrong codes ends the request.
    const failing = makeDevice("Failing");
    const f = await startPair(h, failing);
    secrets.push(f.requestId, f.verifier);
    for (let i = 0; i < 5; i++) {
      const p = await openPage(h, f.requestId);
      await submit(h, { request: f.requestId, csrf: p.csrf, code: "00000-00000", action: "approve" }, { cookie: p.cookie });
    }
    assert.equal(last("pair.failed").reason, "too-many-wrong");
    assert.equal(last("pair.failed").device, failing.id);
    assert.equal(events("pair.wrong-answer").filter((e) => e.fields.device === failing.id).length, 4);

    // Deny on the page.
    const denied = makeDevice("Denied");
    const d = await startPair(h, denied);
    const dCode = await mintBoundCode(h, d.requestId);
    secrets.push(d.requestId, d.verifier, dCode);
    const dPage = await openPage(h, d.requestId);
    assert.equal((await submit(h, { request: d.requestId, csrf: dPage.csrf, code: dCode, action: "deny" }, { cookie: dPage.cookie })).status, 200);
    assert.deepEqual(last("pair.denied"), { device: denied.id, fingerprint: keyFingerprint(denied.publicKey), codeless: false, request: requestLabel(d.requestId), listener: "tcp", by: "page" });

    // PandaCode withdraws its own request.
    const cancelled = makeDevice("Cancelled");
    const c = await startPair(h, cancelled);
    secrets.push(c.requestId, c.verifier);
    assert.equal((await http(h.port, "POST", "/v1/pair/cancel", { body: { requestId: c.requestId, verifier: c.verifier } })).status, 200);
    assert.equal(last("pair.cancelled").device, cancelled.id);
    assert.equal(last("pair.cancelled").by, "app");

    // The admin denies one by device id, then clears the rest.
    const adminDenied = makeDevice("Admin denied");
    const a = await startPair(h, adminDenied);
    secrets.push(a.requestId, a.verifier);
    assert.equal((await adminRequest(h.adminPath, { cmd: "deny", id: adminDenied.id })).ok, true);
    assert.deepEqual(last("pair.denied"), { device: adminDenied.id, fingerprint: keyFingerprint(adminDenied.publicKey), codeless: false, request: requestLabel(a.requestId), by: "admin", listener: "admin" });
    const cleared = makeDevice("Cleared");
    const cl = await startPair(h, cleared);
    secrets.push(cl.requestId, cl.verifier);
    assert.equal((await adminRequest(h.adminPath, { cmd: "clear" })).ok, true);
    assert.equal(last("pair.denied").device, cleared.id);
  });

  test("an enrollment-code sign-in, a sign-out, an admin revoke and a secret rotation", async () => {
    const server = makeDevice("Headless", "linux");
    const code = await mintCode(h, "enroll-host");
    secrets.push(code, code.replace("-", ""));
    const enrolled = await http(h.port, "POST", "/v1/auth/code", { body: { code, device: server } });
    assert.equal(enrolled.status, 200, enrolled.text);
    secrets.push(String(enrolled.json.token));
    assert.deepEqual(last("device.registered"), {
      device: server.id, fingerprint: keyFingerprint(server.publicKey), listener: "tcp", by: "enroll-code", codeless: false, grant: "none",
    });
    // The device signs itself out.
    assert.equal((await http(h.port, "DELETE", `/v1/devices/${server.id}`, { headers: bearer(String(enrolled.json.token)) })).status, 200);
    assert.deepEqual(last("device.revoked"), { device: server.id, fingerprint: keyFingerprint(server.publicKey), by: "device" });

    const laptop = makeDevice("Revoked laptop");
    const enroll = await mintCode(h, "enroll-host");
    secrets.push(enroll);
    const signed = await http(h.port, "POST", "/v1/auth/code", { body: { code: enroll, device: laptop } });
    secrets.push(String(signed.json.token));
    assert.equal((await adminRequest(h.adminPath, { cmd: "revoke", id: laptop.id })).ok, true);
    assert.deepEqual(last("device.revoked"), { device: laptop.id, fingerprint: keyFingerprint(laptop.publicKey), by: "admin", listener: "admin" });

    const pending = await startOnTunnel(h, makeDevice("Pending at rotation"));
    secrets.push(pending.requestId, pending.verifier, pending.confirmation);
    const rotated = await adminRequest(h.adminPath, { cmd: "rotate-connect-secret" });
    assert.equal(rotated.ok, true);
    secrets.push(h.relay.connectSecret);
    // The Control offer root bound earlier in this log is withdrawn with the rotation.
    assert.deepEqual(last("connect-secret.rotated"), { by: "admin", deniedRequests: 1, droppedApproved: 0, clearedOffers: 1 });
  });

  test("no line carries a token, secret, code, confirmation, verifier, CSRF token or request id", () => {
    assert.ok(entries.length > 15, `only ${entries.length} lines`);
    for (const { line } of entries) {
      assert.match(line, /^audit \{"event":"[a-z.-]+"/);
      assert.doesNotMatch(line, /\n/);
      for (const secret of secrets.filter((s) => s.length >= 6)) assert.ok(!line.includes(secret), `${line} contains a secret`);
      assert.doesNotMatch(line, /token|verifier|challenge|csrf|secret"/i, line);
    }
  });
});
