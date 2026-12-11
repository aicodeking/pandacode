import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { adminRequest } from "../admin.ts";
import { openStore } from "../store.ts";
import { bearer, http, makeDevice, mintCode, pairDevice, startHarness } from "./helpers.ts";

const mode = (p: string) => statSync(p).mode & 0o777;

test("state dir 0700, state file 0600, admin socket 0600; secret generated once and kept", async () => {
  const dir = mkdtempSync("/tmp/pdr-");
  try {
    const h = await startHarness({ dir });
    const stateDir = join(dir, "state");
    assert.equal(mode(stateDir), 0o700);
    assert.equal(mode(join(stateDir, "state.json")), 0o600);
    assert.equal(mode(h.adminPath), 0o600);
    assert.ok(statSync(h.adminPath).isSocket());
    const code = await mintCode(h);
    const device = makeDevice("Persisted");
    const { token } = await pairDevice(h, device);
    assert.equal(mode(join(stateDir, "state.json")), 0o600, "still 0600 after atomic rewrites");
    const raw = readFileSync(join(stateDir, "state.json"), "utf8");
    assert.ok(!raw.includes(code) && !raw.includes(code.replace("-", "")), "codes are never written to disk");
    const state = JSON.parse(raw);
    assert.ok(state.sessionSecret.length >= 32);
    await h.close();

    // Restart on the same dir: same secret and account, the token still works.
    const again = await startHarness({ dir });
    try {
      assert.equal(again.relay.accountId, `local:${state.relayId}`);
      assert.equal((await http(again.port, "GET", "/v1/devices", { headers: bearer(token) })).status, 200);
    } finally {
      await again.close();
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("an existing state dir/file with loose permissions is tightened", () => {
  const dir = mkdtempSync("/tmp/pdr-");
  try {
    const stateDir = join(dir, "loose");
    mkdirSync(stateDir, { mode: 0o755 });
    chmodSync(stateDir, 0o755);
    openStore(stateDir);
    chmodSync(join(stateDir, "state.json"), 0o644);
    openStore(stateDir);
    assert.equal(mode(stateDir), 0o700);
    assert.equal(mode(join(stateDir, "state.json")), 0o600);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a corrupt state file stops startup instead of being overwritten", () => {
  const dir = mkdtempSync("/tmp/pdr-");
  try {
    mkdirSync(join(dir, "s"), { mode: 0o700 });
    const file = join(dir, "s", "state.json");
    writeFileSync(file, "{oops", { mode: 0o600 });
    assert.throws(() => openStore(join(dir, "s")), /not valid JSON/);
    assert.equal(readFileSync(file, "utf8"), "{oops");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("admin commands: devices, pending, revoke, bad input", async () => {
  const h = await startHarness();
  try {
    const device = makeDevice("Listed");
    const { token } = await pairDevice(h, device);
    const devices = await adminRequest(h.adminPath, { cmd: "devices" });
    assert.equal(devices.ok, true);
    const [d] = devices.devices as any[];
    assert.equal(d.id, device.id);
    assert.match(d.fingerprint, /^([0-9A-F]{4} ){7}[0-9A-F]{4}$/);
    await http(h.port, "POST", "/v1/pair/start", { body: { device: makeDevice("Waiting"), challenge: "a".repeat(43) } });
    const pending = await adminRequest(h.adminPath, { cmd: "pending" });
    assert.deepEqual((pending.requests as any[]).map((r) => r.name), ["Waiting"]);
    assert.deepEqual(await adminRequest(h.adminPath, { cmd: "revoke", id: device.id }), { ok: true, revoked: true, withdrawn: 0 });
    assert.equal((await http(h.port, "GET", "/v1/devices", { headers: bearer(token) })).status, 401);
    assert.equal((await adminRequest(h.adminPath, { cmd: "revoke", id: device.id })).ok, false);
    assert.equal((await adminRequest(h.adminPath, { cmd: "nope" } as any)).ok, false);
  } finally {
    await h.close();
  }
});

const BUNDLE = join(dirname(fileURLToPath(import.meta.url)), "..", "dist", "pandaos-relay.mjs");

function runCli(args: string[]): Promise<{ code: number | null; out: string; err: string }> {
  return new Promise((resolve) => {
    const p = spawn(process.execPath, [BUNDLE, ...args]);
    let out = "";
    let err = "";
    p.stdout.on("data", (c) => { out += c; });
    p.stderr.on("data", (c) => { err += c; });
    p.on("close", (code) => resolve({ code, out, err }));
  });
}

test("the bundled .mjs serves, answers admin commands and stops on SIGTERM", async () => {
  const dir = mkdtempSync("/tmp/pdr-");
  const stateDir = join(dir, "state");
  const server = spawn(process.execPath, [BUNDLE, "--state-dir", stateDir, "--listen", "127.0.0.1:0", "--name", "bundle-box", "--public-host", "box.example"]);
  try {
    const port = await new Promise<number>((resolve, reject) => {
      let out = "";
      server.stdout.on("data", (c) => {
        out += c;
        const m = /listening on http:\/\/127\.0\.0\.1:(\d+)/.exec(out);
        if (m) resolve(Number(m[1]));
      });
      server.on("exit", (code) => reject(new Error(`server exited ${code}`)));
    });
    const relay = await http(port, "GET", "/v1/relay", { host: "box.example" });
    const stateId = JSON.parse(readFileSync(join(stateDir, "state.json"), "utf8")).relayId;
    assert.deepEqual(relay.json, { kind: "pandaos-relay", name: "bundle-box", version: "1.0.0", id: stateId, fingerprint: relay.json.fingerprint, proofKey: relay.json.proofKey });
    assert.match(relay.json.proofKey, /^[A-Za-z0-9+/]{43}=$/);
    assert.match(relay.json.fingerprint, /^([0-9A-F]{4} ){7}[0-9A-F]{4}$/);
    assert.equal(mode(join(stateDir, "state.json")), 0o600);
    assert.equal(mode(join(stateDir, "admin.sock")), 0o600);
    const pair = await runCli(["pair", "--state-dir", stateDir]);
    assert.equal(pair.code, 0, pair.err);
    const code = /Pairing code: (\S+)/.exec(pair.out)?.[1] ?? "";
    assert.match(code, /^[0-9A-Z]{5}-[0-9A-Z]{5}$/);
    const enroll = await runCli(["enroll-host", "--state-dir", stateDir, "--json"]);
    const enrollCode = JSON.parse(enroll.out).code as string;
    const device = makeDevice("Bundled host", "linux");
    const signed = await http(port, "POST", "/v1/auth/code", { body: { code: enrollCode, device } });
    assert.equal(signed.status, 200);
    const list = await runCli(["devices", "--state-dir", stateDir]);
    assert.match(list.out, new RegExp(device.id));
    const missing = await runCli(["pair", "--admin-socket", join(dir, "nope.sock")]);
    assert.equal(missing.code, 1);
    assert.match(missing.err, /not running/);
  } finally {
    const exited = new Promise((resolve) => server.on("exit", resolve));
    server.kill("SIGTERM");
    await exited;
    rmSync(dir, { recursive: true, force: true });
  }
});
