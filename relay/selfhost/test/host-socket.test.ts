import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { adminRequest } from "../admin.ts";
import { ATTEST_PATH, attestBinding } from "../host-attest.ts";
import { parseOptions } from "../options.ts";
import { computeProof, x25519PublicKey } from "../proof.ts";
import { bearer, http, type KeyedDevice, makeDevice, makeKeyedDevice, pairDevice, startHarness } from "./helpers.ts";

/**
 * The host socket (`--host-socket`): the server's own PandaCode host reaches its relay there, never over the
 * TCP port a local user could take while the relay is down, and checks the relay holds the proofKey it
 * recorded at enrollment (`POST /v1/relay/attest`, host-attest.ts) before applying any grant offer.
 */

const mode = (path: string) => statSync(path).mode & 0o777;
const HOST = "127.0.0.1";
const nonce = () => randomBytes(32).toString("base64url");

/** What PandaCode computes to check an attestation: DH(its private key, the recorded proofKey). */
function expected(keyed: KeyedDevice, proofKey: string, relayId: string, n: string): string | null {
  return computeProof(keyed.privateKey, x25519PublicKey(Buffer.from(proofKey, "base64")), relayId, keyed.device.id, attestBinding(n));
}

describe("host socket", () => {
  test("mode 0660; relay info, attestation and device routes there, no pairing", async () => {
    const h = await startHarness({ hostSocket: true });
    try {
      const socketPath = h.hostPath!;
      assert.equal(mode(socketPath), 0o660);
      const keyed = makeKeyedDevice("PandaOS host", "linux");
      const signed = await adminRequest(h.adminPath, { cmd: "sign-in-host", device: keyed.device });
      assert.equal(signed.ok, true, JSON.stringify(signed));
      // sign-in-host names the relay the host records: its id and proofKey.
      assert.deepEqual(signed.relay, { id: h.relay.relayId, proofKey: h.relay.proof.publicKey });
      const token = signed.token as string;
      const viaHost = (method: string, path: string, opts: { body?: object; headers?: Record<string, string>; host?: string } = {}) =>
        http(h.port, method, path, { socketPath, host: opts.host ?? HOST, ...opts });

      const info = await viaHost("GET", "/v1/relay");
      assert.equal(info.json.proofKey, h.relay.proof.publicKey);
      assert.equal((await viaHost("GET", "/v1/devices", { headers: bearer(token) })).status, 200);

      const n = nonce();
      const attested = await viaHost("POST", ATTEST_PATH, { headers: bearer(token), body: { nonce: n } });
      assert.equal(attested.status, 200, attested.text);
      assert.equal(attested.json.proof, expected(keyed, info.json.proofKey, h.relay.relayId, n), "the host can check it with the recorded key");
      const other = makeKeyedDevice("impostor key");
      assert.notEqual(attested.json.proof, expected(keyed, other.device.publicKey, h.relay.relayId, n), "another key gives another answer");

      assert.equal((await viaHost("POST", ATTEST_PATH, { body: { nonce: n } })).status, 401, "needs the host's token");
      assert.equal((await viaHost("POST", ATTEST_PATH, { headers: bearer(token), body: { nonce: "short" } })).status, 400);
      assert.equal((await viaHost("GET", ATTEST_PATH, { headers: bearer(token) })).status, 405);
      assert.equal((await viaHost("GET", "/v1/relay", { host: "box.example" })).status, 403, "loopback names only");
      for (const path of ["/v1/pair/start", "/v1/pair/nonce", "/v1/auth/code", "/v1/auth/pair", "/connect"]) {
        assert.equal((await viaHost("POST", path, { body: {} })).status, 404, `${path} is not served on the host socket`);
      }
      // Attestation is served on the host socket only.
      assert.equal((await http(h.port, "POST", ATTEST_PATH, { headers: bearer(token), body: { nonce: nonce() } })).status, 404);
    } finally {
      await h.close();
    }
  });

  test("any registered device may attest itself there; a revoked one may not", async () => {
    const h = await startHarness({ hostSocket: true });
    try {
      const laptop = makeDevice("Laptop");
      const { token } = await pairDevice(h, laptop);
      const ok = await http(h.port, "POST", ATTEST_PATH, { socketPath: h.hostPath, host: HOST, headers: bearer(token), body: { nonce: nonce() } });
      assert.equal(ok.status, 200, ok.text);
      assert.match(ok.json.proof, /^[A-Za-z0-9_-]{43}$/);
      await adminRequest(h.adminPath, { cmd: "revoke", id: laptop.id });
      const revoked = await http(h.port, "POST", ATTEST_PATH, { socketPath: h.hostPath, host: HOST, headers: bearer(token), body: { nonce: nonce() } });
      assert.equal(revoked.status, 401);
    } finally {
      await h.close();
    }
  });

  test("options: --host-socket/--host-group and their environment variables", () => {
    const o = parseOptions(["--host-socket", "/run/panda-relay/host.sock", "--host-group", "pandacode"], {});
    assert.equal(o.mode, "serve");
    if (o.mode !== "serve") return;
    assert.equal(o.hostSocket, "/run/panda-relay/host.sock");
    assert.equal(o.hostGroup, "pandacode");
    const env = parseOptions([], { PANDAOS_RELAY_HOST_SOCKET: "/run/x/host.sock", PANDAOS_RELAY_HOST_GROUP: "1234" });
    assert.ok(env.mode === "serve" && env.hostSocket === "/run/x/host.sock" && env.hostGroup === "1234");
    assert.throws(() => parseOptions(["--host-group", "x"], {}), /--host-group needs --host-socket/);
    assert.throws(() => parseOptions(["--host-socket", "rel.sock"], {}), /absolute/);
    assert.throws(() => parseOptions(["--host-socket", "/a.sock", "--tunnel-socket", "/a.sock"], {}), /must differ/);
    assert.throws(() => parseOptions(["--host-socket", "/a.sock", "--host-group", "bad:group"], {}), /invalid group/);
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

test("smoke: the built bundle prints --help and serves on the host socket", async () => {
  const help = await runBundle(["--help"]);
  assert.equal(help.code, 0, help.err);
  assert.match(help.out, /--host-socket <path>/);
  assert.match(help.out, /--host-group <group>/);

  const dir = mkdtempSync("/tmp/pdr-");
  const gid = String(process.getgid?.() ?? 0);
  const paths = { state: join(dir, "state"), host: join(dir, "host.sock") };
  const server = spawn(process.execPath, [BUNDLE, "--state-dir", paths.state, "--listen", "127.0.0.1:0", "--name", "smoke-box", "--host-socket", paths.host, "--host-group", gid]);
  try {
    const port = await new Promise<number>((resolve, reject) => {
      let out = "";
      server.stdout.on("data", (c) => {
        out += c;
        const m = /listening on http:\/\/127\.0\.0\.1:(\d+)/.exec(out);
        if (m && /host socket /.test(out)) resolve(Number(m[1]));
      });
      server.on("exit", (code) => reject(new Error(`server exited ${code}`)));
    });
    assert.equal(mode(paths.host), 0o660);
    assert.equal(String(statSync(paths.host).gid), gid);
    const viaTcp = await http(port, "GET", "/v1/relay");
    const viaHost = await http(port, "GET", "/v1/relay", { socketPath: paths.host, host: HOST });
    assert.equal(viaHost.status, 200, viaHost.text);
    assert.equal(viaHost.json.kind, "pandaos-relay");
    assert.equal(viaHost.json.id, viaTcp.json.id);
    assert.match(viaHost.json.proofKey, /^[A-Za-z0-9+/]{43}=$/);

    // The bundle's sign-in-host prints the relay's identity; the host attests it over the socket.
    const keyed = makeKeyedDevice("Smoke host", "linux");
    const signed = await runBundle(["sign-in-host", JSON.stringify(keyed.device), "--state-dir", paths.state]);
    assert.equal(signed.code, 0, signed.err);
    const reply = JSON.parse(signed.out);
    assert.deepEqual(reply.relay, { id: viaHost.json.id, proofKey: viaHost.json.proofKey });
    const n = nonce();
    const attested = await http(port, "POST", ATTEST_PATH, { socketPath: paths.host, host: HOST, headers: bearer(reply.token), body: { nonce: n } });
    assert.equal(attested.status, 200, attested.text);
    assert.equal(attested.json.proof, expected(keyed, reply.relay.proofKey, reply.relay.id, n));
  } finally {
    const exited = new Promise((resolve) => server.on("exit", resolve));
    server.kill("SIGTERM");
    await exited;
    assert.throws(() => statSync(paths.host), "host socket removed on shutdown");
    rmSync(dir, { recursive: true, force: true });
  }
});
