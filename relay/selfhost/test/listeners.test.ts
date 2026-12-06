import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import WebSocket from "ws";
import { writeIdFile } from "../identity.ts";
import { parseOptions } from "../options.ts";
import { relayFingerprint } from "../pairing.ts";
import { resolveGroupId } from "../unix-socket.ts";
import {
  FORM, type Harness, LOOSE_LIMITS, type Reply, formState, http, makeDevice, mintBoundCode, mintCode, openPage, pkce, startHarness, startOnTunnel, startPair, submit, tunnel, tunnelProof,
  secretProof,
} from "./helpers.ts";

const mode = (p: string) => statSync(p).mode & 0o777;

const proxied = (h: Harness, ip: string | null, path: string, body?: object, host = "relay.example.com") =>
  http(h.port, body ? "POST" : "GET", path, { socketPath: h.proxyPath, host, body, headers: ip ? { "x-forwarded-for": ip } : {} });

describe("SSH tunnel socket: codeless approval with the connect secret", () => {
  let h: Harness;
  before(async () => { h = await startHarness({ tunnel: true, publicHosts: ["relay.example.com"] }); });
  after(() => h.close());

  test("the tunnel socket is created 0660", () => {
    assert.ok(statSync(h.tunnelPath ?? "").isSocket());
    assert.equal(mode(h.tunnelPath ?? ""), 0o660);
  });

  test("the confirmation PandaCode shows approves without a pairing code; the app then signs in over the tunnel", async () => {
    const t = tunnel(h);
    const p = pkce();
    const device = makeDevice("Tunnel laptop");
    const started = await t.post("/v1/pair/start", { device, challenge: p.challenge, secretProof: await tunnelProof(h, p.challenge) });
    assert.equal(started.status, 200);
    assert.equal(started.json.codeless, true);
    const { requestId } = started.json;
    const page = await t.page(requestId);
    assert.equal(page.reply.status, 200);
    assert.doesNotMatch(page.reply.text, /name="code"/, "no code field");
    assert.doesNotMatch(page.reply.text, /<script/i);
    assert.match(page.reply.text, /needs no pairing code/);
    assert.match(page.reply.text, /SSH tunnel/, "shows where the request came from");
    assert.ok(page.reply.text.includes(h.relay.fingerprint), "shows the relay fingerprint");
    assert.doesNotMatch(String(page.reply.headers["set-cookie"]), /Secure/, "plain http on the tunnel");
    // Without the confirmation (all a process that only saw the page URL could send), nothing is approved.
    const blind = await t.submit({ request: requestId, csrf: page.csrf, action: "approve" }, { cookie: page.cookie });
    assert.equal(blind.status, 403);
    assert.match(blind.text, /confirmation does not match/);
    assert.equal((await t.post("/v1/auth/pair", { requestId, verifier: p.verifier })).status, 428, "not approved");
    const retry = await t.page(requestId);
    const typed = String(started.json.confirmation).toLowerCase().replace("-", " ");
    const approved = await t.submit({ request: requestId, csrf: retry.csrf, confirmation: typed, action: "approve" }, { cookie: retry.cookie });
    assert.equal(approved.status, 200, approved.text);
    assert.match(approved.text, /Return to PandaCode/);
    const signed = await t.post("/v1/auth/pair", { requestId, verifier: p.verifier });
    assert.equal(signed.status, 200);
    assert.equal(typeof signed.json.token, "string");
    const devices = await t.get("/v1/devices", { authorization: `Bearer ${signed.json.token}` });
    assert.equal(devices.json.devices[0].id, device.id);
    // The relay WebSocket works through the tunnel too (loopback Host only).
    const ws = new WebSocket(`ws+unix://${h.tunnelPath}:/v1/connect`, { headers: { host: t.host, authorization: `Bearer ${signed.json.token}` } });
    const presence = await new Promise<any>((resolve, reject) => {
      ws.once("message", (data) => resolve(JSON.parse(data.toString())));
      ws.once("unexpected-response", (_req, res) => reject(new Error(`upgrade refused: ${res.statusCode}`)));
      ws.once("error", reject);
    });
    assert.equal(presence.kind, "presence");
    ws.close();
  });

  test("any local port and localhost work for a tunnel-started request", async () => {
    const { requestId, verifier, confirmation } = await startOnTunnel(h, makeDevice("Other port"));
    const t = tunnel(h, 61000, "localhost");
    const page = await t.page(requestId);
    assert.equal(page.reply.status, 200);
    assert.equal((await t.submit({ request: requestId, csrf: page.csrf, confirmation, action: "approve" }, { cookie: page.cookie })).status, 200);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 200);
  });

  test("a request started elsewhere (TCP/HTTPS) needs the code even on the tunnel page", async () => {
    const { requestId, verifier } = await startPair(h, makeDevice("Started on TCP"));
    const t = tunnel(h, 61000, "localhost");
    const page = await t.page(requestId);
    assert.equal(page.reply.status, 200);
    assert.match(page.reply.text, /name="code"/, "code field on the tunnel page");
    assert.doesNotMatch(page.reply.text, /needs no pairing code/);
    assert.equal((await t.submit({ request: requestId, csrf: page.csrf, action: "approve" }, { cookie: page.cookie })).status, 403);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 428, "not approved");
    // Over the tunnel an unbound `pair` code is refused (not used up, not counted); only a code bound to this request works.
    const unbound = await mintCode(h);
    const again = await t.page(requestId);
    const refused = await t.submit({ request: requestId, csrf: again.csrf, code: unbound, action: "approve" }, { cookie: again.cookie });
    assert.equal(refused.status, 403);
    assert.match(refused.text, /needs a code made for this request/);
    assert.equal(h.relay.pairing.get(requestId)?.failures, 1, "only the empty submit counted");
    assert.equal(h.relay.pairing.liveCodes("pair"), 1, "the unbound code is still live");
    const bound = await mintBoundCode(h, requestId);
    const third = await t.page(requestId);
    const approved = await t.submit({ request: requestId, csrf: third.csrf, code: bound, action: "approve" }, { cookie: third.cookie });
    assert.equal(approved.status, 200, "with a bound code it works there");
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 200);
  });

  test("CSRF, Origin, Host and form checks still apply on the tunnel", async () => {
    const t = tunnel(h);
    const { requestId, verifier, confirmation } = await startOnTunnel(h, makeDevice("Victim"));
    const page = await t.page(requestId);
    const fields = { request: requestId, csrf: page.csrf, confirmation, action: "approve" };
    assert.equal((await t.submit(fields, { cookie: page.cookie, origin: "http://evil.example" })).status, 403, "cross origin");
    assert.equal((await t.submit(fields, { cookie: page.cookie, origin: "http://127.0.0.1:1" })).status, 403, "another local port is another origin");
    assert.equal((await t.submit(fields, { cookie: page.cookie, origin: `https://${t.host}`, "x-forwarded-proto": "https" })).status, 403, "X-Forwarded-Proto ignored");
    assert.equal((await t.submit(fields, { cookie: page.cookie, "sec-fetch-site": "cross-site" })).status, 403);
    assert.equal((await http(h.port, "POST", "/connect", {
      socketPath: h.tunnelPath, host: t.host, body: new URLSearchParams(fields).toString(), headers: { "content-type": FORM, cookie: page.cookie },
    })).status, 403, "missing Origin");
    assert.equal((await t.submit(fields)).status, 403, "missing CSRF cookie");
    assert.equal((await t.submit({ ...fields, csrf: "x".repeat(43) }, { cookie: page.cookie })).status, 403, "wrong CSRF token");
    assert.equal((await t.submit({ request: requestId, confirmation, action: "approve" }, { cookie: page.cookie })).status, 403, "no CSRF field");
    const other = await startOnTunnel(h, makeDevice("Other"));
    const otherPage = await t.page(other.requestId);
    assert.equal((await t.submit(fields, { cookie: otherPage.cookie })).status, 403, "token bound to its own request");
    // A token from the TCP (code) page cannot drive the codeless tunnel form.
    const tcpPage = await openPage(h, requestId);
    assert.equal((await t.submit({ ...fields, csrf: tcpPage.csrf }, { cookie: tcpPage.cookie })).status, 403, "token bound to the listener");
    assert.equal((await http(h.port, "POST", "/connect", {
      socketPath: h.tunnelPath, host: t.host, body: "{}", headers: { "content-type": "application/json", origin: t.origin, cookie: page.cookie },
    })).status, 415);
    // Host allowlist: loopback names only, even the configured public host is refused on the tunnel.
    assert.equal((await http(h.port, "GET", `/connect?request=${requestId}`, { socketPath: h.tunnelPath, host: "evil.example:54321" })).status, 403);
    assert.equal((await http(h.port, "GET", "/v1/relay", { socketPath: h.tunnelPath, host: "relay.example.com" })).status, 403);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 428, "nothing above approved it");
    assert.equal((await t.submit(fields, { cookie: page.cookie })).status, 200);
  });

  test("deny works over the tunnel", async () => {
    const t = tunnel(h);
    const { requestId, verifier } = await startPair(h, makeDevice("Unwanted"));
    const page = await t.page(requestId);
    assert.equal((await t.submit({ request: requestId, csrf: page.csrf, code: await mintBoundCode(h, requestId), action: "deny" }, { cookie: page.cookie })).status, 200);
    assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 410);
  });

  test("the TCP listener still requires a code", async () => {
    const { requestId } = await startPair(h, makeDevice("Needs code"));
    const page = await openPage(h, requestId);
    assert.match(page.reply.text, /name="code"/);
    const r = await submit(h, { request: requestId, csrf: page.csrf, action: "approve" }, { cookie: page.cookie });
    assert.equal(r.status, 403);
  });
});

describe("client address: X-Forwarded-For only on the proxy socket", () => {
  const limits = { ...LOOSE_LIMITS, auth: { perIp: 2, global: 100, windowMs: 60_000 } };
  const startBody = () => ({ device: makeDevice("X"), challenge: pkce().challenge });

  test("TCP ignores X-Forwarded-For", async () => {
    const h = await startHarness({ rateLimits: limits });
    try {
      const start = (ip: string) => http(h.port, "POST", "/v1/pair/start", { body: startBody(), headers: { "x-forwarded-for": ip } });
      assert.equal((await start("203.0.113.1")).status, 200);
      assert.equal((await start("203.0.113.2")).status, 200);
      assert.equal((await start("203.0.113.3")).status, 429, "all three are the same loopback peer");
    } finally {
      await h.close();
    }
  });

  test("the tunnel ignores X-Forwarded-For", async () => {
    const h = await startHarness({ tunnel: true, rateLimits: limits });
    try {
      const t = tunnel(h);
      const start = (ip: string) => t.post("/v1/pair/start", startBody(), { "x-forwarded-for": ip });
      assert.equal((await start("203.0.113.1")).status, 200);
      assert.equal((await start("203.0.113.2")).status, 200);
      assert.equal((await start("203.0.113.3")).status, 429, "every tunnel client is the same peer");
    } finally {
      await h.close();
    }
  });

  test("the proxy socket trusts the rightmost X-Forwarded-For; global limits still apply", async () => {
    const h = await startHarness({ proxy: true, publicHosts: ["relay.example.com"], rateLimits: { ...LOOSE_LIMITS, auth: { perIp: 2, global: 4, windowMs: 60_000 } } });
    try {
      assert.equal(mode(h.proxyPath ?? ""), 0o660);
      const start = (ip: string) => proxied(h, ip, "/v1/pair/start", startBody());
      assert.equal((await start("203.0.113.1")).status, 200);
      assert.equal((await start("203.0.113.1")).status, 200);
      assert.equal((await start("203.0.113.1")).status, 429, "per client IP");
      assert.equal((await start("10.9.9.9, 203.0.113.2")).status, 200, "rightmost entry counts");
      assert.equal((await start("10.9.9.9, 203.0.113.3")).status, 200);
      assert.equal((await start("203.0.113.4")).status, 429, "global");
      // The proxied request recorded the forwarded address for the approval page.
      const fresh = await startHarness({ proxy: true, publicHosts: ["relay.example.com"] });
      try {
        const p = pkce();
        const r = await proxied(fresh, "198.51.100.23", "/v1/pair/start", { device: makeDevice("Remote"), challenge: p.challenge });
        assert.equal(fresh.relay.pairing.get(r.json.requestId)?.from, "198.51.100.23");
      } finally {
        await fresh.close();
      }
    } finally {
      await h.close();
    }
  });

  test("the proxy socket trusts X-Forwarded-Proto for the Origin check", async () => {
    const h = await startHarness({ proxy: true, publicHosts: ["relay.example.com"] });
    try {
      const { requestId, verifier } = await startPair(h, makeDevice("Over HTTPS"));
      const headers = { "x-forwarded-for": "198.51.100.4", "x-forwarded-proto": "https" };
      const page = await http(h.port, "GET", `/connect?request=${requestId}`, { socketPath: h.proxyPath, host: "relay.example.com", headers });
      assert.match(String(page.headers["set-cookie"]), /Secure/);
      const { csrf, cookie } = formState(page);
      const r = await http(h.port, "POST", "/connect", {
        socketPath: h.proxyPath, host: "relay.example.com",
        body: new URLSearchParams({ request: requestId, csrf, code: await mintCode(h), action: "approve" }).toString(),
        headers: { ...headers, "content-type": FORM, origin: "https://relay.example.com", cookie },
      });
      assert.equal(r.status, 200, r.text);
      assert.match(page.text, /name="code"/, "the proxy socket is not codeless");
      assert.equal((await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } })).status, 200);
    } finally {
      await h.close();
    }
  });
});

describe("wrong codes cannot burn codes the client does not hold", () => {
  test("POST /v1/auth/code: misses block that address, not the enrollment code", async () => {
    const h = await startHarness({ proxy: true, publicHosts: ["relay.example.com"] });
    try {
      const bootCode = await mintCode(h, "enroll-host");
      const guess = (ip: string, code = "ZZZZZ-ZZZZZ") => proxied(h, ip, "/v1/auth/code", { code, device: makeDevice("Guess", "linux") });
      // Many attackers, many misses: far more than the old "5 global misses burn every code".
      for (const ip of ["203.0.113.10", "203.0.113.11", "203.0.113.12"]) {
        for (let i = 0; i < 5; i++) assert.equal((await guess(ip)).status, 403);
        const blocked = await guess(ip);
        assert.equal(blocked.status, 429, "that address is blocked after 5 misses");
        assert.equal(blocked.headers["retry-after"], "600");
      }
      // Even the right code is refused from a blocked address, and that refusal does not consume it.
      assert.equal((await guess("203.0.113.10", bootCode)).status, 429);
      // The local host (TCP, its own address) still enrolls with the boot code.
      const host = makeDevice("Headless", "linux");
      const r = await http(h.port, "POST", "/v1/auth/code", { body: { code: bootCode, device: host } });
      assert.equal(r.status, 200, r.text);
      // Blocks expire.
      h.clock.advance(10 * 60_000);
      assert.equal((await guess("203.0.113.10")).status, 403);
    } finally {
      await h.close();
    }
  });

  test("misses from the TCP loopback peer never touch proxied clients' budget, and vice versa", async () => {
    const h = await startHarness({ proxy: true, publicHosts: ["relay.example.com"] });
    try {
      for (let i = 0; i < 5; i++) assert.equal((await proxied(h, "127.0.0.1", "/v1/auth/code", { code: "ZZZZZ-ZZZZZ", device: makeDevice("G") })).status, 403);
      assert.equal((await proxied(h, "127.0.0.1", "/v1/auth/code", { code: "ZZZZZ-ZZZZZ", device: makeDevice("G") })).status, 429);
      const code = await mintCode(h, "enroll-host");
      assert.equal((await http(h.port, "POST", "/v1/auth/code", { body: { code, device: makeDevice("Local host", "linux") } })).status, 200,
        "a forwarded 127.0.0.1 is a different client from the real loopback peer");
    } finally {
      await h.close();
    }
  });
});

describe("relay identity", () => {
  test("GET /v1/relay returns a stable id and the id label the page shows, on every listener", async () => {
    const dir = mkdtempSync("/tmp/pdr-");
    try {
      const h = await startHarness({ dir, tunnel: true, proxy: true });
      const tcp = await http(h.port, "GET", "/v1/relay");
      assert.match(tcp.json.id, /^[0-9a-f]{32}$/);
      const digest = createHash("sha256").update(tcp.json.id).digest("hex").slice(0, 32).toUpperCase();
      assert.equal(tcp.json.fingerprint, digest.match(/.{4}/g)?.join(" "));
      assert.equal(tcp.json.fingerprint, relayFingerprint(tcp.json.id));
      const viaTunnel = await http(h.port, "GET", "/v1/relay", { socketPath: h.tunnelPath, host: "localhost:5000" });
      const viaProxy = await http(h.port, "GET", "/v1/relay", { socketPath: h.proxyPath, host: "127.0.0.1" });
      assert.deepEqual(viaTunnel.json, tcp.json);
      assert.deepEqual(viaProxy.json, tcp.json);
      const { requestId } = await startPair(h, makeDevice("Shows fp"));
      assert.ok((await openPage(h, requestId)).reply.text.includes(tcp.json.fingerprint));
      await h.close();
      const again = await startHarness({ dir });
      try {
        assert.deepEqual((await http(again.port, "GET", "/v1/relay")).json, tcp.json, "stable across restarts");
      } finally {
        await again.close();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("writeIdFile writes the id with mode 0640 and the given group", () => {
    const dir = mkdtempSync("/tmp/pdr-");
    try {
      const file = join(dir, "relay-id");
      const id = "0123456789abcdef0123456789abcdef";
      const gid = process.getgid?.() ?? 0;
      writeIdFile(file, id, gid);
      assert.equal(readFileSync(file, "utf8"), `${id}\n`);
      assert.equal(mode(file), 0o640);
      assert.equal(statSync(file).gid, gid);
      writeIdFile(file, id.replace(/0/g, "f"));
      assert.equal(readFileSync(file, "utf8").trim(), id.replace(/0/g, "f"), "rewritten on the next start");
      assert.throws(() => writeIdFile(join(dir, "missing", "relay-id"), id), /cannot write the id file/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("options and groups", () => {
  test("new flags and their environment variables", () => {
    const o = parseOptions(["--tunnel-socket", "/run/t.sock", "--tunnel-group", "pandaos", "--proxy-socket", "/run/p.sock", "--proxy-group", "caddy", "--id-file", "/run/id", "--secret-file", "/run/secret"], {});
    assert.equal(o.mode, "serve");
    if (o.mode !== "serve") return;
    assert.deepEqual([o.tunnelSocket, o.tunnelGroup, o.proxySocket, o.proxyGroup, o.idFile, o.secretFile], ["/run/t.sock", "pandaos", "/run/p.sock", "caddy", "/run/id", "/run/secret"]);
    const e = parseOptions([], { PANDAOS_RELAY_TUNNEL_SOCKET: "/t", PANDAOS_RELAY_TUNNEL_GROUP: "1001", PANDAOS_RELAY_PROXY_SOCKET: "/p", PANDAOS_RELAY_ID_FILE: "/i", PANDAOS_RELAY_SECRET_FILE: "/s" });
    assert.ok(e.mode === "serve" && e.tunnelSocket === "/t" && e.tunnelGroup === "1001" && e.proxySocket === "/p" && e.idFile === "/i" && e.secretFile === "/s" && e.proxyGroup === undefined);
    const none = parseOptions([], {});
    assert.ok(none.mode === "serve" && none.tunnelSocket === undefined && none.proxySocket === undefined && none.idFile === undefined && none.secretFile === undefined);
    assert.throws(() => parseOptions(["--secret-file", "/s"], {}), /needs --tunnel-socket/);
    assert.throws(() => parseOptions(["--tunnel-socket", "/t", "--secret-file", "/x", "--id-file", "/x"], {}), /must differ/);
    assert.throws(() => parseOptions(["--tunnel-group", "x"], {}), /needs --tunnel-socket/);
    assert.throws(() => parseOptions(["--proxy-group", "x"], {}), /needs --proxy-socket/);
    assert.throws(() => parseOptions(["--tunnel-socket", "/s", "--tunnel-group", "bad group"], {}), /invalid group/);
    assert.throws(() => parseOptions(["--tunnel-socket", "/s", "--proxy-socket", "/s"], {}), /must differ/);
  });

  test("resolveGroupId: numbers, names from the group file, unknown names", () => {
    const dir = mkdtempSync("/tmp/pdr-");
    try {
      const file = join(dir, "group");
      writeFileSync(file, "root:x:0:\npandaos:x:1234:alice,bob\n# junk\ncaddy:x:998:\n");
      assert.equal(resolveGroupId("42", file), 42);
      assert.equal(resolveGroupId("pandaos", file), 1234);
      assert.equal(resolveGroupId("caddy", file), 998);
      assert.throws(() => resolveGroupId("no-such-group-pdr", file), /unknown group/);
      assert.throws(() => resolveGroupId("bad:name", file), /invalid group/);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

const BUNDLE = join(dirname(fileURLToPath(import.meta.url)), "..", "dist", "pandaos-relay.mjs");

function runBundle(args: string[]): Promise<{ code: number | null; out: string; err: string }> {
  return new Promise((resolve) => {
    const p = spawn(process.execPath, [BUNDLE, ...args]);
    let out = "";
    let err = "";
    p.stdout.on("data", (c) => { out += c; });
    p.stderr.on("data", (c) => { err += c; });
    p.on("close", (code) => resolve({ code, out, err }));
  });
}

test("the bundle: --tunnel-socket/--tunnel-group, --proxy-socket, --id-file, --secret-file", async () => {
  const dir = mkdtempSync("/tmp/pdr-");
  const gid = String(process.getgid?.() ?? 0);
  const paths = { state: join(dir, "state"), tunnel: join(dir, "t.sock"), proxy: join(dir, "p.sock"), id: join(dir, "relay-id"), secret: join(dir, "relay-secret") };
  const server = spawn(process.execPath, [
    BUNDLE, "--state-dir", paths.state, "--listen", "127.0.0.1:0", "--name", "bundle-box",
    "--tunnel-socket", paths.tunnel, "--tunnel-group", gid, "--proxy-socket", paths.proxy, "--id-file", paths.id, "--secret-file", paths.secret,
  ]);
  let log = "";
  try {
    const port = await new Promise<number>((resolve, reject) => {
      let out = "";
      server.stdout.on("data", (c) => {
        out += c;
        log += c;
        const m = /listening on http:\/\/127\.0\.0\.1:(\d+)/.exec(out);
        if (m) resolve(Number(m[1]));
      });
      server.on("exit", (code) => reject(new Error(`server exited ${code}`)));
    });
    assert.equal(mode(paths.tunnel), 0o660);
    assert.equal(String(statSync(paths.tunnel).gid), gid);
    assert.equal(mode(paths.proxy), 0o660);
    assert.equal(mode(paths.id), 0o640);
    const id = readFileSync(paths.id, "utf8").trim();
    const viaTcp: Reply = await http(port, "GET", "/v1/relay");
    assert.equal(viaTcp.json.id, id);
    const viaTunnel = await http(port, "GET", "/v1/relay", { socketPath: paths.tunnel, host: "127.0.0.1:40000" });
    assert.equal(viaTunnel.json.id, id);
    assert.equal(viaTunnel.json.fingerprint, viaTcp.json.fingerprint);
    // The connect secret: 0640, the tunnel group, never logged; it makes a tunnel request codeless.
    assert.equal(mode(paths.secret), 0o640);
    assert.equal(String(statSync(paths.secret).gid), gid);
    const secret = readFileSync(paths.secret, "utf8").trim();
    assert.match(secret, /^[A-Za-z0-9_-]{43}$/);
    assert.ok(!log.includes(secret), "the secret is never printed");
    assert.ok(!JSON.stringify(viaTcp.json).includes(secret));
    const device = makeDevice("Bundle tunnel");
    const host = "127.0.0.1:40000";
    const viaBundle = (path: string, body: object) => http(port, "POST", path, { socketPath: paths.tunnel, host, body });
    // Challenge-response: the bundle hands out a nonce and takes an HMAC of it; the secret itself is never sent.
    const startWith = async (name: string, key: string) => {
      const challenge = pkce().challenge;
      return viaBundle("/v1/pair/start", { device: makeDevice(name), challenge, secretProof: await secretProof(viaBundle, challenge, key) });
    };
    const challenge = pkce().challenge;
    const started = await viaBundle("/v1/pair/start", { device, challenge, secretProof: await secretProof(viaBundle, challenge, secret) });
    assert.equal(started.json.codeless, true, started.text);
    assert.equal((await viaBundle("/v1/pair/start", { device: makeDevice("plain"), challenge: pkce().challenge, secret })).status, 400, "the secret itself is refused");
    assert.equal((await startWith("x", "x".repeat(43))).status, 403);
    // rotate-connect-secret rewrites the file (same mode and group); the old secret stops working.
    const rotated = await runBundle(["rotate-connect-secret", "--state-dir", paths.state]);
    assert.equal(rotated.code, 0, rotated.err);
    assert.match(rotated.out, /secret file rewritten/);
    assert.match(rotated.out, /Devices stay signed in\. 1 waiting SSH pairing request was denied\./);
    const fresh = readFileSync(paths.secret, "utf8").trim();
    assert.match(fresh, /^[A-Za-z0-9_-]{43}$/);
    assert.notEqual(fresh, secret);
    assert.equal(mode(paths.secret), 0o640);
    assert.equal(String(statSync(paths.secret).gid), gid);
    const stale = await startWith("y", secret);
    assert.equal(stale.status, 403, "the old secret is refused");
    const renewed = await startWith("z", fresh);
    assert.equal(renewed.json.codeless, true, renewed.text);
    const listed = await runBundle(["pending", "--state-dir", paths.state]);
    assert.match(listed.out, /z \(macos, device [0-9a-f-]{36}\) from SSH tunnel, no code needed/);
    const cleared = await runBundle(["clear", "--state-dir", paths.state]);
    assert.match(cleared.out, /Denied 1 pairing request\./);
    assert.ok(!log.includes(fresh), "the new secret is never printed");
  } finally {
    const exited = new Promise((resolve) => server.on("exit", resolve));
    server.kill("SIGTERM");
    await exited;
    assert.throws(() => statSync(paths.tunnel), "tunnel socket removed on shutdown");
    rmSync(dir, { recursive: true, force: true });
  }
});
