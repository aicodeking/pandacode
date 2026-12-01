import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, type KeyObject, randomBytes, randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { request } from "node:http";
import type { Server } from "node:net";
import { join } from "node:path";
import WebSocket from "ws";
import { adminRequest, closeAdminSocket, startAdminSocket } from "../admin.ts";
import type { AuditLog } from "../audit.ts";
import { DEFAULT_RATE_LIMITS, type RateLimits } from "../config.ts";
import type { PendingLimits } from "../pairing.ts";
import { connectProofMac } from "../connect-proof.ts";
import { computeProof, x25519PublicKey } from "../proof.ts";
import { createRelay, type Relay } from "../server.ts";
import { openStore } from "../store.ts";

export interface Device { id: string; name: string; platform: string; publicKey: string }

export const makeDevice = (name: string, platform = "macos"): Device => ({
  id: randomUUID(),
  name,
  platform,
  publicKey: randomBytes(32).toString("base64"),
});

export interface Clock { now: () => number; advance(ms: number): void }
export function makeClock(start = 1_800_000_000_000): Clock {
  let t = start;
  return { now: () => t, advance: (ms) => { t += ms; } };
}

/** Generous limits so only the rate-limit tests hit 429. */
export const LOOSE_LIMITS: RateLimits = {
  auth: { perIp: 10_000, global: 10_000, windowMs: 60_000 },
  poll: { perIp: 10_000, global: 10_000, windowMs: 60_000 },
  account: { perDevice: 10_000, perAccount: 10_000, windowMs: 60_000 },
};

export interface Harness {
  relay: Relay;
  port: number;
  dir: string;
  adminPath: string;
  /** Set when started with `tunnel: true` / `proxy: true`. */
  tunnelPath?: string;
  proxyPath?: string;
  /** Set when started with `hostSocket: true`. */
  hostPath?: string;
  clock: Clock;
  close(): Promise<void>;
}

/** Most tests start many requests from one loopback address; the cap tests pass the real limits. */
export const LOOSE_PENDING: PendingLimits = { perListener: 1000, perClient: 1000, perSubnet: 1000 };

export async function startHarness(opts: {
  rateLimits?: RateLimits; publicHosts?: string[]; reapIntervalMs?: number; dir?: string; tunnel?: boolean; proxy?: boolean; hostSocket?: boolean; pendingLimits?: PendingLimits;
  /** Where the relay's audit lines go; dropped by default so test output stays readable (audit.test.ts collects them). */
  audit?: AuditLog;
} = {}): Promise<Harness> {
  const dir = opts.dir ?? mkdtempSync("/tmp/pdr-");
  const clock = makeClock();
  const store = openStore(join(dir, "state"));
  const relay = createRelay({
    store,
    name: "pandaos-test",
    publicHosts: opts.publicHosts,
    now: clock.now,
    rateLimits: opts.rateLimits ?? LOOSE_LIMITS,
    reapIntervalMs: opts.reapIntervalMs,
    pendingLimits: opts.pendingLimits ?? LOOSE_PENDING,
    audit: opts.audit ?? (() => {}),
  });
  const adminPath = join(dir, "state", "admin.sock");
  const admin: Server = await startAdminSocket(relay, adminPath);
  const { port } = await relay.listen(0, "127.0.0.1");
  const tunnelPath = opts.tunnel ? join(dir, "tunnel.sock") : undefined;
  const proxyPath = opts.proxy ? join(dir, "proxy.sock") : undefined;
  if (tunnelPath) await relay.listenTunnel(tunnelPath);
  if (proxyPath) await relay.listenProxy(proxyPath);
  const hostPath = opts.hostSocket ? join(dir, "host.sock") : undefined;
  if (hostPath) await relay.listenHost(hostPath);
  return {
    relay, port, dir, adminPath, tunnelPath, proxyPath, hostPath, clock,
    async close() {
      await Promise.all([relay.close(), closeAdminSocket(admin, adminPath)]);
      if (!opts.dir) rmSync(dir, { recursive: true, force: true });
    },
  };
}

export interface Reply { status: number; headers: Record<string, string | string[] | undefined>; text: string; json: any }

/** One HTTP request. `socketPath` sends it over a Unix socket (tunnel/proxy) instead of TCP `port`. */
export function http(port: number, method: string, path: string, opts: { headers?: Record<string, string>; body?: string | object; host?: string; socketPath?: string } = {}): Promise<Reply> {
  const body = opts.body === undefined ? undefined : typeof opts.body === "string" ? opts.body : JSON.stringify(opts.body);
  const headers: Record<string, string> = { host: opts.host ?? `127.0.0.1:${port}`, ...(typeof opts.body === "object" ? { "content-type": "application/json" } : {}), ...opts.headers };
  if (body !== undefined) headers["content-length"] = String(Buffer.byteLength(body));
  return new Promise((resolve, reject) => {
    const target = opts.socketPath ? { socketPath: opts.socketPath } : { host: "127.0.0.1", port };
    const req = request({ ...target, method, path, headers, agent: false }, (res) => {
      const chunks: Buffer[] = [];
      res.on("data", (c: Buffer) => chunks.push(c));
      res.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8");
        let json: unknown = null;
        try { json = JSON.parse(text); } catch { /* html */ }
        resolve({ status: res.statusCode ?? 0, headers: res.headers, text, json });
      });
    });
    req.on("error", reject);
    if (body !== undefined) req.write(body);
    req.end();
  });
}

export const pkce = () => {
  const verifier = randomBytes(32).toString("base64url");
  return { verifier, challenge: createHash("sha256").update(verifier).digest("base64url") };
};

/** A pairing code bound to one pending request (admin `approve-code`). */
export const mintBoundCode = async (h: Harness, id: string): Promise<string> => {
  const reply = await adminRequest(h.adminPath, { cmd: "approve-code", id });
  if (reply.ok !== true || typeof reply.code !== "string") throw new Error(`admin approve-code failed: ${JSON.stringify(reply)}`);
  return reply.code;
};

/** A device with a real X25519 key pair, so it can prove its private key (proof.ts). */
export interface KeyedDevice { device: Device; privateKey: KeyObject }
export function makeKeyedDevice(name: string, platform = "macos"): KeyedDevice {
  const { publicKey, privateKey } = generateKeyPairSync("x25519");
  const der = publicKey.export({ format: "der", type: "spki" });
  return { device: { id: randomUUID(), name, platform, publicKey: Buffer.from(der.subarray(der.length - 32)).toString("base64") }, privateKey };
}

/** What PandaCode sends as `proof`: DH with the relay's `proofKey`, bound to `binding` (proof.ts). */
export function proofFor(h: Harness, keyed: KeyedDevice, binding: string, device: Device = keyed.device): string {
  const proof = computeProof(keyed.privateKey, x25519PublicKey(Buffer.from(h.relay.proof.publicKey, "base64")), h.relay.relayId, device.id, binding);
  if (proof === null) throw new Error("no proof");
  return proof;
}

export const mintCode = async (h: Harness, cmd: "pair" | "enroll-host" = "pair"): Promise<string> => {
  const reply = await adminRequest(h.adminPath, { cmd });
  if (reply.ok !== true || typeof reply.code !== "string") throw new Error(`admin ${cmd} failed: ${JSON.stringify(reply)}`);
  return reply.code;
};

/** GET the approval page; returns the CSRF field and the cookie to send back. */
export async function openPage(h: Harness, requestId: string): Promise<{ reply: Reply; csrf: string; cookie: string }> {
  const reply = await http(h.port, "GET", `/connect?request=${requestId}`);
  return { reply, ...formState(reply) };
}

export function formState(reply: Reply): { csrf: string; cookie: string } {
  const csrf = /name="csrf" value="([^"]+)"/.exec(reply.text)?.[1] ?? "";
  const set = reply.headers["set-cookie"];
  const cookie = (Array.isArray(set) ? set[0] : set ?? "").split(";")[0];
  return { csrf, cookie };
}

/**
 * What a browser sends with the approval form posted from the page itself: the page's origin (its
 * `Referrer-Policy: same-origin` lets the browser name it) and `Sec-Fetch-Site: same-origin`. The real
 * browsers' own headers are checked end to end by tests/pandaos-relay-approval.spec.ts.
 */
export const browserForm = (origin: string): Record<string, string> => ({ "content-type": FORM, origin, "sec-fetch-site": "same-origin" });

export function submit(h: Harness, fields: Record<string, string>, headers: Record<string, string> = {}): Promise<Reply> {
  return http(h.port, "POST", "/connect", {
    body: new URLSearchParams(fields).toString(),
    headers: { ...browserForm(`http://127.0.0.1:${h.port}`), ...headers },
  });
}

export async function startPair(h: Harness, device: Device) {
  const p = pkce();
  const r = await http(h.port, "POST", "/v1/pair/start", { body: { device, challenge: p.challenge } });
  if (r.status !== 200) throw new Error(`pair/start ${r.status} ${r.text}`);
  return { requestId: r.json.requestId as string, ...p };
}

/** The whole browser flow: start, open the page, approve with a fresh code, poll for the token. */
export async function pairDevice(h: Harness, device: Device): Promise<{ token: string; account: any }> {
  const { requestId, verifier } = await startPair(h, device);
  const page = await openPage(h, requestId);
  const approved = await submit(h, { request: requestId, csrf: page.csrf, code: await mintCode(h), action: "approve" }, { cookie: page.cookie });
  if (approved.status !== 200) throw new Error(`approve ${approved.status} ${approved.text}`);
  const r = await http(h.port, "POST", "/v1/auth/pair", { body: { requestId, verifier } });
  if (r.status !== 200) throw new Error(`auth/pair ${r.status} ${r.text}`);
  return r.json;
}

export const bearer = (token: string) => ({ authorization: `Bearer ${token}` });

/** A WebSocket client that queues every text message for `next()`. */
export interface Client {
  ws: WebSocket;
  messages: string[];
  next(pred?: (m: any) => boolean, timeoutMs?: number): Promise<any>;
  closed: Promise<{ code: number; reason: string }>;
  send(v: unknown): void;
}

export function connectWs(port: number, token: string, query = "", headers: Record<string, string> = {}): Promise<Client> {
  const ws = new WebSocket(`ws://127.0.0.1:${port}/v1/connect${query}`, { headers: { ...bearer(token), ...headers } });
  const messages: string[] = [];
  let waiters: Array<() => void> = [];
  ws.on("message", (data, isBinary) => {
    messages.push(isBinary ? "<binary>" : data.toString());
    const w = waiters;
    waiters = [];
    for (const fn of w) fn();
  });
  const closed = new Promise<{ code: number; reason: string }>((resolve) => ws.on("close", (code, reason) => resolve({ code, reason: reason.toString() })));
  const client: Client = {
    ws,
    messages,
    closed,
    send: (v) => ws.send(typeof v === "string" ? v : JSON.stringify(v)),
    next(pred = () => true, timeoutMs = 2000) {
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`no matching message; got ${JSON.stringify(messages)}`)), timeoutMs);
        const check = () => {
          for (let i = 0; i < messages.length; i++) {
            let v: unknown = messages[i];
            try { v = JSON.parse(messages[i]); } catch { /* plain text, e.g. pong */ }
            if (pred(v)) {
              messages.splice(0, i + 1);
              clearTimeout(timer);
              return resolve(v);
            }
          }
          waiters.push(check);
        };
        check();
      });
    },
  };
  return new Promise((resolve, reject) => {
    ws.once("open", () => resolve(client));
    ws.once("unexpected-response", (_req, res) => reject(new Error(`upgrade refused: ${res.statusCode}`)));
    ws.once("error", reject);
  });
}

/** Upgrade attempt that must fail; resolves with the HTTP status. */
export function upgradeStatus(port: number, token: string, headers: Record<string, string> = {}, path = "/v1/connect"): Promise<number> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(`ws://127.0.0.1:${port}${path}`, { headers: { ...bearer(token), ...headers } });
    ws.once("unexpected-response", (_req, res) => { resolve(res.statusCode ?? 0); res.resume(); ws.terminate(); });
    ws.once("open", () => { ws.close(); reject(new Error("upgrade unexpectedly succeeded")); });
    ws.once("error", () => { /* unexpected-response already handled */ });
  });
}

export const presenceOf = (frame: any, id: string) => (frame.devices as any[]).find((d) => d.id === id);

export const FORM = "application/x-www-form-urlencoded";

/** The browser's view of an SSH tunnel: `ssh -L <port>:<tunnel.sock>` makes the page http://127.0.0.1:<port>. */
export function tunnel(h: Harness, localPort = 54321, hostname = "127.0.0.1") {
  const host = `${hostname}:${localPort}`;
  const origin = `http://${host}`;
  const socketPath = h.tunnelPath;
  return {
    host,
    origin,
    get: (path: string, headers: Record<string, string> = {}) => http(h.port, "GET", path, { socketPath, host, headers }),
    post: (path: string, body: string | object, headers: Record<string, string> = {}) => http(h.port, "POST", path, { socketPath, host, body, headers }),
    async page(requestId: string) {
      const reply = await http(h.port, "GET", `/connect?request=${requestId}`, { socketPath, host });
      return { reply, ...formState(reply) };
    },
    submit: (fields: Record<string, string>, headers: Record<string, string> = {}) =>
      http(h.port, "POST", "/connect", { socketPath, host, body: new URLSearchParams(fields).toString(), headers: { ...browserForm(origin), ...headers } }),
  };
}

/**
 * The connect-secret proof PandaCode sends (connect-proof.ts): a nonce from `POST /v1/pair/nonce` through `post`,
 * and the HMAC of it and `challenge` keyed by `secret`. The secret itself never goes out.
 */
export async function secretProof(post: (path: string, body: object) => Promise<Reply>, challenge: string, secret: string): Promise<{ nonce: string; mac: string }> {
  const reply = await post("/v1/pair/nonce", {});
  if (reply.status !== 200) throw new Error(`pair/nonce ${reply.status} ${reply.text}`);
  const nonce = reply.json.nonce as string;
  return { nonce, mac: connectProofMac(secret, nonce, challenge) };
}

/** `secretProof` over the harness's tunnel, with the relay's current connect secret unless `secret` is given. */
export const tunnelProof = (h: Harness, challenge: string, secret = h.relay.connectSecret) =>
  secretProof((path, body) => tunnel(h).post(path, body), challenge, secret);

/** What PandaCode does over the tunnel: pair/start with a proof of the connect secret read over SSH from --secret-file. */
export async function startOnTunnel(h: Harness, device = makeDevice("Tunnel app")) {
  const p = pkce();
  const r = await tunnel(h).post("/v1/pair/start", { device, challenge: p.challenge, secretProof: await tunnelProof(h, p.challenge) });
  if (r.status !== 200) throw new Error(`tunnel pair/start ${r.status} ${r.text}`);
  assert.equal(r.json.codeless, true);
  assert.match(r.json.confirmation, /^[0-9A-Z]{3}-[0-9A-Z]{3}$/, "a codeless start returns the confirmation PandaCode shows");
  return { requestId: r.json.requestId as string, confirmation: r.json.confirmation as string, ...p };
}

