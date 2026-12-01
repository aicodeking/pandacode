import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";
import { adminRequest } from "../admin.ts";
import { GRANT_OFFER_TTL_MS, MAX_CODE_FAILURES } from "../config.ts";
import { printAdmin } from "../print-admin.ts";
import { parseState } from "../store.ts";
import {
  type Harness, bearer, connectWs, http, makeDevice, mintBoundCode, openPage, presenceOf, startHarness, startOnTunnel, startPair, submit, tunnel,
} from "./helpers.ts";

/**
 * Host grants take root (pair-routes.ts header comment, admin.ts `approve`, hub.ts `offerHostGrant`): no approval page
 * binds one, since any connect user can read the connect secret, start a codeless request and confirm it. Also the
 * confirmation only PandaCode's dialog shows, and sanitised admin output (print-admin.ts).
 */

/** Signs the server's own host in over the admin socket, as PandaOS does at boot; returns its token and id. */
async function enrollHost(h: Harness, name = "pandaos-box") {
  const device = makeDevice(name, "linux");
  const reply = await adminRequest(h.adminPath, { cmd: "sign-in-host", device });
  assert.equal(reply.ok, true, JSON.stringify(reply));
  return { device, token: String(reply.token) };
}

/** Starts a codeless request over the tunnel, approves it on the page with `action`, and polls once. */
async function approveOnTunnel(h: Harness, action: string, name = "Laptop") {
  const device = makeDevice(name);
  const started = await startOnTunnel(h, device);
  const t = tunnel(h);
  const page = await t.page(started.requestId);
  const approved = await t.submit({ request: started.requestId, csrf: page.csrf, confirmation: started.confirmation, action }, { cookie: page.cookie });
  const polled = await t.post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier });
  return { device, started, page, approved, polled };
}

/** Starts a codeless request over the tunnel, has root approve it on the admin socket with `grant`, and polls once. */
async function approveAsRoot(h: Harness, grant: "control" | "none", name = "Laptop") {
  const device = makeDevice(name);
  const started = await startOnTunnel(h, device);
  const approved = await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant });
  const polled = await tunnel(h).post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier });
  return { device, started, approved, polled };
}

describe("SSH approval with a host enrolled: a host grant takes root", () => {
  let h: Harness;
  let host: Awaited<ReturnType<typeof enrollHost>>;
  before(async () => {
    h = await startHarness({ tunnel: true });
    host = await enrollHost(h);
  });
  after(() => h.close());

  test("the page offers only Approve and Deny, and prints the root command that grants Control", async () => {
    const device = makeDevice("Offer page");
    const { requestId } = await startOnTunnel(h, device);
    const page = await tunnel(h).page(requestId);
    const buttons = [...page.reply.text.matchAll(/<button[^>]*value="([a-z-]+)"[^>]*>([^<]+)</g)].map((m) => [m[1], m[2]]);
    assert.deepEqual(buttons, [["approve", "Approve"], ["deny", "Deny"]]);
    assert.doesNotMatch(page.reply.text, /approve-grant|Approve and grant Control|approve-code/);
    assert.match(page.reply.text, new RegExp(`run as root on the server instead: <code>sudo panda-connect approve ${requestId} --grant control</code>`));
    assert.match(page.reply.text, new RegExp(`<code>sudo panda-connect grant ${device.id} control</code>`));
    assert.match(page.reply.text, /starting new tasks needs Full/);
  });

  test("a connect user's own request confirmed on the page with approve-grant gets no host grant", async () => {
    // Any process of a connect user can read the secret, start a request for its own key and type its confirmation.
    const { device, approved, polled } = await approveOnTunnel(h, "approve-grant", "Self-approved");
    assert.equal(approved.status, 200, approved.text);
    assert.doesNotMatch(approved.text, /gets Control/);
    assert.match(approved.text, new RegExp(`<code>sudo panda-connect grant ${device.id} control</code>`));
    // PandaCode's own Grant button first; the root command only as the alternative on the server, never "here".
    assert.match(approved.text, /choose Grant on the Connect to PandaOS dialog(&#39;|')s Done step \(Control, or Full to also start new tasks\)/);
    assert.match(approved.text, new RegExp(`Or, once the device has opened the server, run <code>sudo panda-connect grant ${device.id} control</code> as root on the server\\.`));
    assert.ok(approved.text.indexOf("choose Grant") < approved.text.indexOf("sudo panda-connect grant"), "the Grant button comes first");
    assert.doesNotMatch(approved.text, /<\/code> here\./);
    assert.equal(polled.status, 200, polled.text);
    assert.equal(polled.json.hostGrant, null);
    assert.equal(polled.json.host.id, host.device.id, "the reply still names the server's host");
    assert.equal(h.relay.hub.row(device.id)?.hostGrant, undefined);
    const listed = await http(h.port, "GET", "/v1/devices", { headers: bearer(host.token) });
    assert.equal(listed.json.devices.find((d: any) => d.id === device.id).hostGrant, undefined);
  });

  test("root's approve --grant control binds a Control offer; the host sees it in presence and the device list", async () => {
    const ws = await connectWs(h.port, host.token, "?host=1");
    try {
      await ws.next((m) => m.kind === "presence");
      const { device, started, approved, polled } = await approveAsRoot(h, "control", "Granted laptop");
      assert.equal(approved.ok, true, JSON.stringify(approved));
      assert.equal(approved.granted, true);
      assert.equal((approved.request as any).id, device.id);
      assert.equal(polled.status, 200, polled.text);
      assert.equal(polled.json.hostGrant, "control");
      assert.deepEqual(polled.json.host, { id: host.device.id, name: "pandaos-box" });

      const frame = await ws.next((m) => m.kind === "presence" && presenceOf(m, device.id)?.hostGrant);
      const offer = presenceOf(frame, device.id).hostGrant;
      assert.equal(offer.scope, "control");
      assert.match(offer.id, /^[A-Za-z0-9_-]{22}$/);
      const listed = await http(h.port, "GET", "/v1/devices", { headers: bearer(host.token) });
      assert.deepEqual(listed.json.devices.find((d: any) => d.id === device.id).hostGrant, offer);
      assert.equal(listed.json.devices.find((d: any) => d.id === host.device.id).hostGrant, undefined, "the host is never offered itself");

      // Its page, reloaded once PandaCode signed in, names the one next step: Full.
      const reloaded = await tunnel(h).page(started.requestId);
      assert.match(reloaded.reply.text, new RegExp(`gets Control on this server(&#39;|')s PandaCode host\\. Next, to let it start new tasks: run <code>sudo panda-connect grant ${device.id} full</code>`));

      // The offer lapses: a host that was away that long leaves the device waiting for a grant as usual.
      h.clock.advance(GRANT_OFFER_TTL_MS + 1);
      const later = await http(h.port, "GET", "/v1/devices", { headers: bearer(host.token) });
      assert.equal(later.json.devices.find((d: any) => d.id === device.id).hostGrant, undefined);
    } finally {
      ws.ws.close();
    }
  });

  test("root's approve without a grant signs in without an offer", async () => {
    const { device, approved, polled } = await approveAsRoot(h, "none", "Approve only");
    assert.equal(approved.granted, false);
    assert.equal(polled.json.hostGrant, null);
    assert.equal(polled.json.host.id, host.device.id);
    assert.equal(h.relay.hub.row(device.id)?.hostGrant, undefined);
  });

  test("admin approve: only a pending request, and only control or none", async () => {
    const started = await startOnTunnel(h, makeDevice("Twice"));
    assert.equal((await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant: "control" })).ok, true);
    const again = await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant: "control" });
    assert.equal(again.ok, false);
    assert.match(String(again.error), /no pending pairing request/);
    const full = await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant: "full" } as never);
    assert.equal(full.ok, false);
    assert.match(String(full.error), /grant must be control or none/);
  });

  test("a code-page approval never binds the grant, whatever the action says", async () => {
    const device = makeDevice("Code page");
    const { requestId, verifier } = await startPair(h, device);
    const code = await mintBoundCode(h, requestId);
    const page = await openPage(h, requestId);
    assert.doesNotMatch(page.reply.text, /approve-grant/);
    assert.equal((await submit(h, { request: requestId, csrf: page.csrf, code, action: "approve-grant" }, { cookie: page.cookie })).status, 200);
    const polled = await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } });
    assert.equal(polled.json.hostGrant, null);
    assert.equal(h.relay.hub.row(device.id)?.hostGrant, undefined);
  });

  test("the confirmation: another request's does not work, and wrong ones from other page sessions never end the request", async () => {
    const t = tunnel(h);
    const target = await startOnTunnel(h, makeDevice("Target"));
    const other = await startOnTunnel(h, makeDevice("Other"));
    assert.notEqual(target.confirmation, other.confirmation);
    for (let i = 0; i < MAX_CODE_FAILURES * 2; i++) {
      const page = await t.page(target.requestId);
      const wrong = await t.submit({ request: target.requestId, csrf: page.csrf, confirmation: i % 2 ? "" : other.confirmation, action: "approve" }, { cookie: page.cookie });
      assert.equal(wrong.status, 403);
      assert.match(wrong.text, /confirmation does not match/);
    }
    assert.equal(h.relay.pairing.get(target.requestId)?.status, "pending", "someone who knows only the id cannot end it");
    assert.equal((await t.post("/v1/auth/pair", { requestId: target.requestId, verifier: target.verifier })).status, 428);
    const page = await t.page(target.requestId);
    assert.equal((await t.submit({ request: target.requestId, csrf: page.csrf, confirmation: target.confirmation, action: "approve" }, { cookie: page.cookie })).status, 200);
    assert.equal((await t.post("/v1/auth/pair", { requestId: target.requestId, verifier: target.verifier })).status, 200);
    // Deny needs the confirmation too.
    const otherPage = await t.page(other.requestId);
    assert.equal((await t.submit({ request: other.requestId, csrf: otherPage.csrf, confirmation: other.confirmation, action: "deny" }, { cookie: otherPage.cookie })).status, 200);
  });

  test("a revoked device loses its offer with its row", async () => {
    const { device } = await approveAsRoot(h, "control", "Revoked");
    assert.ok(h.relay.hub.row(device.id)?.hostGrant);
    assert.equal(h.relay.hub.revoke(device.id), "ok");
    assert.equal(h.relay.hub.row(device.id), undefined);
  });

  test("rotate-connect-secret withdraws live offers of signed-in devices; the host's presence drops them", async () => {
    const { device, polled } = await approveAsRoot(h, "control", "Rotated");
    assert.equal(polled.json.hostGrant, "control");
    assert.ok(h.relay.hub.row(device.id)?.hostGrant);
    const ws = await connectWs(h.port, host.token, "?host=1");
    try {
      await ws.next((m) => m.kind === "presence" && presenceOf(m, device.id)?.hostGrant);
      const reply = await adminRequest(h.adminPath, { cmd: "rotate-connect-secret" });
      assert.equal(reply.ok, true);
      assert.equal(reply.clearedOffers, 1);
      assert.equal(h.relay.hub.row(device.id)?.hostGrant, undefined);
      const frame = await ws.next((m) => m.kind === "presence" && presenceOf(m, device.id) && !presenceOf(m, device.id).hostGrant);
      assert.equal(presenceOf(frame, device.id).hostGrant, undefined);
      const listed = await http(h.port, "GET", "/v1/devices", { headers: bearer(host.token) });
      assert.ok(listed.json.devices.every((d: any) => d.hostGrant === undefined), "no offer survives the rotation");
      assert.ok(h.relay.hub.row(device.id), "the device itself stays signed in");
      const lines: string[] = [];
      printAdmin({ json: false, command: "rotate-connect-secret" }, reply, (line) => lines.push(line));
      assert.match(lines.join("\n"), /1 Control grant offer was withdrawn\./);
    } finally {
      ws.ws.close();
    }
  });
});

describe("admin deny, revoke and rotate withdraw approvals PandaCode has not collected", () => {
  let h: Harness;
  before(async () => {
    h = await startHarness({ tunnel: true });
    await enrollHost(h);
  });
  after(() => h.close());

  const printed = (command: "deny" | "revoke", reply: Record<string, unknown>) => {
    const out: string[] = [];
    printAdmin({ json: false, command }, reply, (line) => out.push(line));
    return out.join("\n");
  };

  test("approve --grant control, then deny by request id: the poll is refused, no device, no offer", async () => {
    const device = makeDevice("Granted then denied");
    const started = await startOnTunnel(h, device);
    const approved = await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant: "control" });
    assert.equal(approved.granted, true, JSON.stringify(approved));
    const denied = await adminRequest(h.adminPath, { cmd: "deny", id: started.requestId });
    assert.deepEqual(denied, { ok: true, denied: 0, withdrawn: 1 });
    assert.match(printed("deny", denied), /^Denied 0 pairing requests\. Withdrew 1 approved request waiting for collection: it will not sign in\.$/);
    const polled = await tunnel(h).post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier });
    assert.equal(polled.status, 410, polled.text);
    assert.match(String(polled.json.error), /denied/);
    assert.equal(h.relay.hub.row(device.id), undefined, "never registered");
    assert.equal(h.relay.pairing.get(started.requestId)?.hostGrant, false, "the grant goes with it");
  });

  test("a request approved with a code is withdrawn by device id too", async () => {
    const device = makeDevice("Code approved then denied");
    const coded = await startPair(h, device);
    const code = await mintBoundCode(h, coded.requestId);
    const page = await openPage(h, coded.requestId);
    assert.equal((await submit(h, { request: coded.requestId, csrf: page.csrf, code, action: "approve" }, { cookie: page.cookie })).status, 200);
    assert.deepEqual(await adminRequest(h.adminPath, { cmd: "deny", id: device.id.toUpperCase() }), { ok: true, denied: 0, withdrawn: 1 });
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: coded.requestId, verifier: coded.verifier } })).status, 410);
  });

  test("a collected approval is not withdrawn: deny then finds nothing", async () => {
    const { device, polled } = await approveAsRoot(h, "none", "Collected");
    assert.equal(polled.status, 200);
    const reply = await adminRequest(h.adminPath, { cmd: "deny", id: device.id });
    assert.equal(reply.ok, false);
    assert.match(String(reply.error), /no pending or approved-but-uncollected pairing request/);
  });

  test("revoke <device id> of a device approved but not signed in yet withdraws the approval", async () => {
    const device = makeDevice("Approved then revoked");
    const started = await startOnTunnel(h, device);
    assert.equal((await adminRequest(h.adminPath, { cmd: "approve", id: started.requestId, grant: "control" })).ok, true);
    const revoked = await adminRequest(h.adminPath, { cmd: "revoke", id: device.id });
    assert.deepEqual(revoked, { ok: true, revoked: false, withdrawn: 1 });
    assert.match(printed("revoke", revoked), /^No device with that id was signed in\. Withdrew 1 approved request waiting for collection: it will not sign in\.$/);
    assert.equal((await tunnel(h).post("/v1/auth/pair", { requestId: started.requestId, verifier: started.verifier })).status, 410);
    assert.equal(h.relay.hub.row(device.id), undefined);
    // A signed-in device with nothing waiting: revoked as before.
    const { device: signedIn } = await approveAsRoot(h, "none", "Signed in, then revoked");
    assert.deepEqual(await adminRequest(h.adminPath, { cmd: "revoke", id: signedIn.id }), { ok: true, revoked: true, withdrawn: 0 });
    assert.equal(printed("revoke", { ok: true, revoked: true, withdrawn: 0 }), "Revoked.");
    assert.equal((await adminRequest(h.adminPath, { cmd: "revoke", id: signedIn.id })).ok, false, "nothing left to revoke");
  });

  test("rotate-connect-secret withdraws a code-needing request root approved with a host grant", async () => {
    const coded = await startPair(h, makeDevice("Code-needing, granted by root"));
    const approved = await adminRequest(h.adminPath, { cmd: "approve", id: coded.requestId, grant: "control" });
    assert.equal(approved.granted, true);
    const plain = await startPair(h, makeDevice("Code-needing, approved without a grant"));
    assert.equal((await adminRequest(h.adminPath, { cmd: "approve", id: plain.requestId, grant: "none" })).granted, false);
    const reply = await adminRequest(h.adminPath, { cmd: "rotate-connect-secret" });
    assert.equal(reply.droppedApproved, 1, JSON.stringify(reply));
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: coded.requestId, verifier: coded.verifier } })).status, 410);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId: plain.requestId, verifier: plain.verifier } })).status, 200, "no grant, no code made codeless: it stays");
  });
});

describe("SSH approval without a host enrolled", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true }); });
  after(() => h.close());

  test("only Approve and Deny are offered, no root command, and nothing binds a grant", async () => {
    const { requestId } = await startOnTunnel(h, makeDevice("No host page"));
    const page = await tunnel(h).page(requestId);
    assert.doesNotMatch(page.reply.text, /approve-grant|--grant control/);
    assert.match(page.reply.text, /value="approve">Approve</);
    const { device, approved, polled } = await approveOnTunnel(h, "approve-grant", "No host");
    assert.equal(approved.status, 200);
    assert.match(approved.text, /sudo panda-connect grant/);
    assert.equal(polled.json.hostGrant, null);
    assert.equal(polled.json.host, undefined);
    assert.equal(h.relay.hub.row(device.id)?.hostGrant, undefined);
    const root = await approveAsRoot(h, "control", "No host, root");
    assert.equal(root.approved.granted, false, "no host to offer it on");
    assert.equal(root.polled.json.hostGrant, null);
  });
});

describe("stored offers", () => {
  const base = { version: 1, relayId: "a".repeat(32), sessionSecret: "s".repeat(64), connectSecret: "c".repeat(43), push: [] };
  const row = { id: "0b5c0000-0000-4000-8000-000000000001", name: "Laptop", platform: "macos", publicKey: "k", host: false, lastSeen: 1, registeredAt: 1, gen: 1 };

  test("a valid offer survives a restart; an unreadable one is dropped, not fatal", () => {
    const offer = { id: "A".repeat(22), scope: "control", until: 5 };
    assert.deepEqual(parseState(JSON.stringify({ ...base, devices: [{ ...row, hostGrant: offer }] }), "state.json").devices[0].hostGrant, offer);
    for (const bad of [{ ...offer, scope: "full" }, { ...offer, id: "short" }, { ...offer, until: "soon" }, "control"]) {
      const parsed = parseState(JSON.stringify({ ...base, devices: [{ ...row, hostGrant: bad }] }), "state.json").devices[0];
      assert.equal(parsed.hostGrant, undefined, JSON.stringify(bad));
      assert.equal(parsed.id, row.id);
    }
  });
});

describe("admin output shows controls in device names visibly", () => {
  const print = (command: Parameters<typeof printAdmin>[0]["command"], reply: Record<string, unknown>, json = false) => {
    const out: string[] = [];
    printAdmin({ json, command }, reply, (line) => out.push(line));
    return out;
  };
  const evil = { name: "evil\u202Eyppah\u0085\u2066", platform: "mac\u200Fos\u001b[31m", id: "0b5c0000-0000-4000-8000-000000000001", from: "SSH tunnel", fingerprint: "AB12 CD34" };
  const UNSAFE = /[\u0000-\u001f\u007f-\u009f\u061C\u200E\u200F\u202A-\u202E\u2066-\u2069]/;

  test("pending, approve-code, approve and devices", () => {
    const pending = print("pending", { ok: true, requests: [{ requestId: "r".repeat(43), ...evil, codeless: true, expiresIn: 30 }] });
    const approve = print("approve-code", { ok: true, code: "ABCDE-FGHJK", expiresIn: 600, request: evil });
    const devices = print("devices", { ok: true, devices: [{ ...evil, online: true, host: false }] });
    const approved = print("approve", { ok: true, request: evil, granted: true });
    for (const out of [pending, approve, devices, approved]) {
      for (const line of out) assert.doesNotMatch(line, UNSAFE, line);
      const text = out.join("\n");
      assert.match(text, /evil\\u\{202E\}yppah\\u\{0085\}\\u\{2066\}/);
      assert.match(text, /mac\\u\{200F\}os\\u\{001B\}\[31m/);
    }
    assert.match(approve[0], /^Pairing code for "evil\\u\{202E\}/);
  });

  test("a refusal's error text is sanitised too; --json prints the stored value as JSON", () => {
    assert.throws(() => print("pending", { ok: false, error: "bad\u202Ename" }), /bad\\u\{202E\}name/);
    const json = print("pending", { ok: true, requests: [{ name: "a\u202Eb" }] }, true);
    assert.equal(JSON.parse(json.join("\n")).requests[0].name, "a\u202Eb");
  });
});
