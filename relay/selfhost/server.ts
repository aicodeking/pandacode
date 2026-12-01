import { createServer as createHttpServer, type IncomingMessage, type Server, type ServerResponse, STATUS_CODES } from "node:http";
import { createServer as createHttpsServer } from "node:https";
import type { AddressInfo } from "node:net";
import type { Duplex } from "node:stream";
import { WebSocketServer } from "ws";
import { tokenCurrent } from "../src/policy.ts";
import { isKnownRoute } from "../src/routes.ts";
import { signToken, verifyToken } from "../src/token.ts";
import { type DeviceInput, isUuid } from "../src/validate.ts";
import { unlinkSync } from "node:fs";
import {
  DEFAULT_RATE_LIMITS, HTTP_REQUEST_TIMEOUT_MS, MAX_AUTH_BODY_BYTES, MAX_PENDING_PER_LISTENER, MAX_WS_PAYLOAD_BYTES,
  REAP_INTERVAL_MS, RELAY_KIND, type RateLimitSpec, type RateLimits, SELFHOST_VERSION, SHARED_SOCKET_MODE,
} from "./config.ts";
import { createHub, type Hub, type PushEnv } from "./hub.ts";
import { hostAllowed, isJsonContentType, type ListenerKind, LOOPBACK_HOSTS, readJson, sendError, sendJson } from "./http.ts";
import { createClientBudgets, createLimiter } from "./limiter.ts";
import { createConnectNonces } from "./connect-proof.ts";
import { ATTEST_PATH, attest } from "./host-attest.ts";
import { authCode, authPair, connectPage, connectSubmit, type Lane, LANES, pairCancel, pairNonce, pairStart, type PairContext } from "./pair-routes.ts";
import { createPairing, keyFingerprint, type Pairing, type PendingLimits, relayFingerprint } from "./pairing.ts";
import { createProofKey, type ProofKey } from "./proof.ts";
import { type AuditFields, type AuditLog, consoleAudit } from "./audit.ts";
import { newConnectSecret, type Store } from "./store.ts";
import { listenUnix } from "./unix-socket.ts";

/**
 * The self-hosted relay: the Worker's HTTP + WebSocket contract (relay/README.md "Behaviour") for one
 * account, plus browser pairing. See relay/README.md "Self-hosted relay".
 *
 * Up to three listeners share the routes: the TCP `--listen` address, the SSH tunnel socket (codeless
 * approval for requests started there with the connect secret, loopback Host names only, nothing
 * forwarded trusted) and the reverse-proxy socket (the only
 * one where X-Forwarded-For counts). See `ListenerKind` in http.ts.
 *
 * A fourth, the host socket (`--host-socket`, `Via` "host"), is for the server's own PandaCode host only:
 * loopback Host names, no pairing routes, and the only place `POST /v1/relay/attest` (host-attest.ts) is
 * served. The host trusts `hostGrant` offers only on a connection made there whose attestation matched
 * the relay key it recorded at enrollment.
 */

/** Every listener: the pairing ones (`ListenerKind`) and the host socket. */
export type Via = ListenerKind | "host";

export interface RelayOptions {
  readonly store: Store;
  /** Shown on the pairing page and returned as the account login. */
  readonly name: string;
  /** Extra Host names (optionally host:port) besides localhost/127.0.0.1/[::1]. */
  readonly publicHosts?: readonly string[];
  /** Injectable clock (ms) for tests. */
  readonly now?: () => number;
  readonly rateLimits?: RateLimits;
  readonly pushEnv?: PushEnv;
  /** Serve HTTPS directly; otherwise put a TLS proxy (on loopback) or an SSH tunnel in front. */
  readonly tls?: { readonly cert: string | Buffer; readonly key: string | Buffer };
  readonly reapIntervalMs?: number;
  /** Pending pairing caps per listener and per client (config.ts defaults). */
  readonly pendingLimits?: PendingLimits;
  /** Where audit lines go (audit.ts); stdout (the journal) by default. Tests collect them. */
  readonly audit?: AuditLog;
}

export interface Relay {
  /** The TCP listener (HTTPS when `tls` is set). */
  readonly server: Server;
  readonly hub: Hub;
  readonly pairing: Pairing;
  /** Stable relay id (state.json `relayId`); GET /v1/relay `id`. */
  readonly relayId: string;
  /** GET /v1/relay `fingerprint`: a label of the public id, shown on the approval page. Authenticates nothing. */
  readonly fingerprint: string;
  /** GET /v1/relay `proofKey`: what a device proves its private key against (proof.ts). */
  readonly proof: ProofKey;
  /**
   * The connect secret (`--secret-file`): 256 bits, base64url, kept in state.json apart from the session
   * secret, so it is stable across restarts and rotating it signs nobody out. Never sent by the relay.
   */
  readonly connectSecret: string;
  /**
   * Replaces the connect secret (admin `rotate-connect-secret`): the old one stops working at once, pending
   * requests it made codeless are denied (`deniedRequests`), and requests already approved but not yet
   * signed in are dropped (`droppedApproved`) when they are codeless (whoever held the old secret could have
   * started and confirmed one) or carry a host grant root bound (`approve --grant control`, with a code or not:
   * the rotation withdraws every Control offer, so it must not leave one waiting to be collected either). Live host-grant offers to signed-in devices are withdrawn too (`clearedOffers`): the
   * server's host applies none of them after this. Devices, tokens and other requests stay as they were.
   */
  rotateConnectSecret(): { connectSecret: string; deniedRequests: number; droppedApproved: number; clearedOffers: number };
  /**
   * Registers a device and mints its token, as a successful `POST /v1/auth/code` does: `{ token, account }`
   * with status 200, or `{ error }` (409 when the id is known under another key, 403 at the device limit).
   * The admin socket's `sign-in-host` uses it, so the server's own host enrolls without any HTTP budget.
   */
  signIn(device: DeviceInput, context?: AuditFields): Promise<{ status: number; body: unknown }>;
  /** The audit log (audit.ts): the admin socket writes its events here too. */
  readonly audit: AuditLog;
  readonly accountId: string;
  readonly name: string;
  /** The relay's clock (ms). */
  now(): number;
  listen(port: number, host: string): Promise<AddressInfo>;
  /** SSH tunnel socket, mode 0660, group `gid` when given. */
  listenTunnel(path: string, gid?: number): Promise<void>;
  /** Reverse-proxy socket, mode 0660, group `gid` when given. */
  listenProxy(path: string, gid?: number): Promise<void>;
  /** The server's own PandaCode host's socket (host-attest.ts), mode 0660, group `gid` when given. */
  listenHost(path: string, gid?: number): Promise<void>;
  close(): Promise<void>;
}

/**
 * The `tunnel-page` lane counts per request id (pair-routes.ts `laneKey`), so its global bucket is sized for a full
 * codeless pool of pages each at its own budget: one request's page can never spend another's share.
 */
export function laneLimits(lane: Lane, limits: RateLimits): RateLimits {
  if (lane !== "tunnel-page") return limits;
  const pool = (spec: RateLimitSpec): RateLimitSpec => ({ ...spec, global: Math.max(spec.global, spec.perIp * MAX_PENDING_PER_LISTENER) });
  return { ...limits, auth: pool(limits.auth), poll: pool(limits.poll) };
}

type Authed = { ok: true; device: string } | { ok: false; status: number; error: string };

export function createRelay(opts: RelayOptions): Relay {
  const now = opts.now ?? Date.now;
  const limits = opts.rateLimits ?? DEFAULT_RATE_LIMITS;
  const store = opts.store;
  const secret = store.get().sessionSecret;
  const relayId = store.get().relayId;
  const fingerprint = relayFingerprint(relayId);
  const proof = createProofKey(secret, relayId);
  const connectSecret = () => store.get().connectSecret;
  const accountId = `local:${relayId}`;
  const publicAllowlist = [...LOOPBACK_HOSTS, ...(opts.publicHosts ?? [])];
  // The tunnel always lands on a local port of the user's machine; a public name there is a rebinding attempt.
  // The host socket is reached only from this server: loopback names there too.
  const allowlistFor = (via: Via) => (via === "tunnel" || via === "host" ? LOOPBACK_HOSTS : publicAllowlist);
  const hub = createHub(store, now, opts.pushEnv ?? {});
  const pairing = createPairing(secret, now, opts.pendingLimits);
  // Per device first, then the account-wide backstop: one device's burst never spends another's budget.
  const deviceLimiter = createLimiter(limits.account.perDevice, limits.account.windowMs, now);
  const accountLimiter = createLimiter(limits.account.perAccount, limits.account.windowMs, now);
  const nowSeconds = () => Math.floor(now() / 1000);
  const account = { id: accountId, login: opts.name, avatarUrl: "" };

  const audit = opts.audit ?? consoleAudit;
  /** Registers `device` and mints its token; `context` (listener, codeless, grant…) goes into the audit line. */
  const signIn = async (device: DeviceInput, context: AuditFields = {}): Promise<{ status: number; body: unknown }> => {
    const again = hub.isRegistered(device.id);
    const reg = hub.register(device);
    if (!reg.ok) return { status: reg.status, body: { error: reg.error } };
    audit(again ? "device.re-registered" : "device.registered", { device: device.id, fingerprint: keyFingerprint(device.publicKey), ...context });
    return { status: 200, body: { token: await signToken(secret, accountId, device.id, nowSeconds(), reg.gen), account } };
  };

  const pairCtx: PairContext = {
    hub, pairing, name: opts.name, secret, tls: !!opts.tls, signIn, audit, relayFingerprint: fingerprint, connectSecret, proof,
    connectNonces: createConnectNonces(secret, now),
    // One set per listener (plus connect-secret tunnel traffic): a flood on one never spends another's.
    budgets: Object.fromEntries(LANES.map((lane) => [lane, createClientBudgets(laneLimits(lane, limits), now)])) as PairContext["budgets"],
  };
  const relayInfo = { kind: RELAY_KIND, name: opts.name, version: SELFHOST_VERSION, id: relayId, fingerprint, proofKey: proof.publicKey };

  /** Same checks as the Worker + Durable Object: signature/expiry, device and account limiters, device registered, token current. */
  const authenticate = async (req: IncomingMessage): Promise<Authed> => {
    const bearer = /^Bearer (\S+)$/.exec(req.headers.authorization ?? "")?.[1];
    const claims = bearer ? await verifyToken(secret, bearer, nowSeconds()) : null;
    if (!claims || claims.acct !== accountId) return { ok: false, status: 401, error: "invalid or expired token" };
    if (!deviceLimiter.hit(claims.dev) || !accountLimiter.hit(claims.acct)) return { ok: false, status: 429, error: "too many requests" };
    const row = hub.row(claims.dev);
    if (!row) return { ok: false, status: 401, error: "device is not registered" };
    if (!tokenCurrent({ iat: claims.iat, gen: claims.gen }, { gen: row.gen, registered_at: row.registeredAt })) {
      return { ok: false, status: 401, error: "token was issued before the device registered" };
    }
    return { ok: true, device: claims.dev };
  };

  const authedRoute = async (req: IncomingMessage, res: ServerResponse, path: string): Promise<void> => {
    const auth = await authenticate(req);
    if (!auth.ok) return sendError(res, auth.status, auth.error);
    const method = req.method ?? "GET";
    if (path === "/v1/account") {
      if (method !== "DELETE") return sendError(res, 405, "method not allowed");
      // One account per server: no device token may wipe it. The admin socket's `delete-account` does.
      return sendError(res, 403, "on a PandaOS relay the account is deleted on the server: sudo panda-connect delete-account --yes");
    }
    if (path === "/v1/connect") return sendError(res, 426, "WebSocket upgrade required");
    if (path === "/v1/token") {
      if (method !== "POST") return sendError(res, 405, "method not allowed");
      const gen = hub.row(auth.device)?.gen;
      return sendJson(res, 200, { token: await signToken(secret, accountId, auth.device, nowSeconds(), gen) });
    }
    if (path === "/v1/push/devices") {
      if (method !== "POST") return sendError(res, 405, "method not allowed");
      if (!isJsonContentType(req)) return sendError(res, 415, "Content-Type must be application/json");
      const read = await readJson(req, MAX_AUTH_BODY_BYTES);
      if (read === "too-large") return sendError(res, 413, "request too large", { connection: "close" });
      const body = read === "invalid" ? null : read.value;
      if (typeof body !== "object" || body === null) return sendError(res, 400, "body must be an object");
      const error = hub.pushRegister(auth.device, body);
      return error ? sendError(res, 400, error) : sendJson(res, 200, { ok: true });
    }
    if (path === "/v1/devices" && method === "GET") return sendJson(res, 200, { devices: hub.listDevices() });
    const id = /^\/v1\/devices\/([^/]+)$/.exec(path)?.[1];
    if (id && method === "DELETE") {
      let target = "";
      try { target = decodeURIComponent(id).toLowerCase(); } catch { /* malformed escape: not a UUID */ }
      if (!isUuid(target)) return sendError(res, 400, "device id must be a UUID");
      // A device token removes only its own device (sign-out); other devices are revoked by the admin.
      if (target !== auth.device) return sendError(res, 403, `a device can only remove itself here; remove other devices on the server: sudo panda-connect revoke ${target}`);
      const publicKey = hub.row(target)?.publicKey;
      const out = hub.revoke(target);
      if (out === "bad-id") return sendError(res, 400, "device id must be a UUID");
      if (out === "not-found") return sendError(res, 404, "device not found");
      audit("device.revoked", { device: target, ...(publicKey ? { fingerprint: keyFingerprint(publicKey) } : {}), by: "device" });
      return sendJson(res, 200, { ok: true });
    }
    const known = id || path === "/v1/devices";
    return sendError(res, known ? 405 : 404, known ? "method not allowed" : "not found");
  };

  const attestCtx = { proof, publicKeyOf: (device: string) => hub.row(device)?.publicKey };
  /** The host socket: relay info, the attestation and the authenticated routes; never pairing. */
  const hostRoute = async (req: IncomingMessage, res: ServerResponse, path: string): Promise<void> => {
    const method = req.method ?? "GET";
    if (path === "/v1/relay") return method === "GET" ? sendJson(res, 200, relayInfo) : sendError(res, 405, "method not allowed");
    if (path === ATTEST_PATH) {
      if (method !== "POST") return sendError(res, 405, "method not allowed");
      const auth = await authenticate(req);
      if (!auth.ok) return sendError(res, auth.status, auth.error);
      return attest(attestCtx, auth.device, req, res);
    }
    if (path === "/connect" || path.startsWith("/v1/pair/") || path.startsWith("/v1/auth/")) {
      return sendError(res, 404, "pairing is not served on the host socket");
    }
    if (!isKnownRoute(path)) return sendError(res, 404, "not found");
    return authedRoute(req, res, path);
  };

  const route = async (via: Via, req: IncomingMessage, res: ServerResponse): Promise<void> => {
    if (!hostAllowed(req.headers.host, allowlistFor(via))) return sendError(res, 403, "host not allowed");
    const url = new URL(req.url ?? "/", "http://relay.invalid");
    const path = url.pathname;
    if (via === "host") return hostRoute(req, res, path);
    const method = req.method ?? "GET";
    const only = (m: string, handler: () => unknown) => (method === m ? handler() : sendError(res, 405, "method not allowed"));
    if (path === "/v1/relay") return void only("GET", () => sendJson(res, 200, relayInfo));
    if (path === "/v1/pair/nonce") return void only("POST", () => pairNonce(pairCtx, via, req, res));
    if (path === "/v1/pair/start") return void (await only("POST", () => pairStart(pairCtx, via, req, res)));
    if (path === "/v1/pair/cancel") return void (await only("POST", () => pairCancel(pairCtx, via, req, res)));
    if (path === "/v1/auth/pair") return void (await only("POST", () => authPair(pairCtx, via, req, res)));
    if (path === "/v1/auth/code") return void (await only("POST", () => authCode(pairCtx, via, req, res)));
    if (path === "/connect") {
      if (method === "GET") return connectPage(pairCtx, via, req, res, url);
      if (method === "POST") return connectSubmit(pairCtx, via, req, res);
      return sendError(res, 405, "method not allowed");
    }
    if (!isKnownRoute(path)) return sendError(res, 404, "not found");
    return authedRoute(req, res, path);
  };

  const wss = new WebSocketServer({ noServer: true, maxPayload: MAX_WS_PAYLOAD_BYTES });

  const refuseUpgrade = (socket: Duplex, status: number, error: string) => {
    const body = JSON.stringify({ error });
    socket.end(`HTTP/1.1 ${status} ${STATUS_CODES[status] ?? ""}\r\ncontent-type: application/json\r\ncontent-length: ${Buffer.byteLength(body)}\r\nconnection: close\r\n\r\n${body}`);
  };

  const upgrade = async (via: Via, req: IncomingMessage, socket: Duplex, head: Buffer): Promise<void> => {
    socket.on("error", () => socket.destroy());
    if (!hostAllowed(req.headers.host, allowlistFor(via))) return refuseUpgrade(socket, 403, "host not allowed");
    const url = new URL(req.url ?? "/", "http://relay.invalid");
    if (url.pathname !== "/v1/connect") return refuseUpgrade(socket, 404, "not found");
    const auth = await authenticate(req);
    if (!auth.ok) return refuseUpgrade(socket, auth.status, auth.error);
    if (req.headers.upgrade?.toLowerCase() !== "websocket") return refuseUpgrade(socket, 426, "WebSocket upgrade required");
    const hostParam = url.searchParams.get("host");
    const host = hostParam === "1" ? true : hostParam === "0" ? false : null;
    wss.handleUpgrade(req, socket, head, (ws) => {
      // The device may have been revoked while the handshake was in flight.
      if (!hub.row(auth.device)) return ws.close(4001, "revoked");
      hub.join(ws, auth.device, host);
    });
  };

  const onError = (res: ServerResponse) => (err: unknown) => {
    console.error(`relay: request failed: ${err instanceof Error ? err.stack ?? err.message : String(err)}`);
    if (!res.headersSent) sendError(res, 500, "server error");
    else res.destroy();
  };
  /** One HTTP(S) server per listener; `via` tells the routes which trust rules apply. */
  const makeServer = (via: Via): Server => {
    const handler = (req: IncomingMessage, res: ServerResponse) => {
      route(via, req, res).catch(onError(res));
    };
    const tls = via === "tcp" ? opts.tls : undefined;
    const srv = tls ? createHttpsServer({ cert: tls.cert, key: tls.key }, handler) : createHttpServer(handler);
    srv.requestTimeout = HTTP_REQUEST_TIMEOUT_MS;
    srv.headersTimeout = HTTP_REQUEST_TIMEOUT_MS;
    srv.on("upgrade", (req: IncomingMessage, socket: Duplex, head: Buffer) => {
      upgrade(via, req, socket, head).catch((err: unknown) => {
        console.error(`relay: upgrade failed: ${err instanceof Error ? err.message : String(err)}`);
        socket.destroy();
      });
    });
    srv.on("clientError", (_err, socket) => {
      if (socket.writable) socket.end("HTTP/1.1 400 Bad Request\r\nconnection: close\r\n\r\n");
      else socket.destroy();
    });
    return srv;
  };
  const server = makeServer("tcp");
  let unixServers: ReadonlyArray<{ server: Server; path: string }> = [];
  const listenSocket = async (via: "tunnel" | "proxy" | "host", path: string, gid?: number): Promise<void> => {
    if (unixServers.some((u) => u.path === path)) throw new Error(`already listening on ${path}`);
    const srv = makeServer(via);
    await listenUnix(srv, path, SHARED_SOCKET_MODE, gid);
    unixServers = [...unixServers, { server: srv, path }];
  };
  const closeServer = (srv: Server) =>
    new Promise<void>((resolve) => {
      if (!srv.listening) return resolve();
      srv.close(() => resolve());
      srv.closeAllConnections();
    });

  const sweep = setInterval(() => hub.sweep(), opts.reapIntervalMs ?? REAP_INTERVAL_MS);
  sweep.unref();

  return {
    server,
    hub,
    pairing,
    relayId,
    fingerprint,
    proof,
    get connectSecret() { return connectSecret(); },
    rotateConnectSecret() {
      store.update((s) => ({ ...s, connectSecret: newConnectSecret() }));
      const deniedRequests = pairing.denyWhere((r) => r.codeless);
      const droppedApproved = pairing.dropApprovedWhere((r) => r.codeless || r.hostGrant);
      const clearedOffers = hub.clearHostGrants();
      audit("connect-secret.rotated", { by: "admin", deniedRequests, droppedApproved, clearedOffers });
      return { connectSecret: connectSecret(), deniedRequests, droppedApproved, clearedOffers };
    },
    signIn,
    audit,
    accountId,
    name: opts.name,
    now,
    listen: (port, host) =>
      new Promise((resolve, reject) => {
        server.once("error", reject);
        server.listen(port, host, () => {
          server.off("error", reject);
          resolve(server.address() as AddressInfo);
        });
      }),
    listenTunnel: (path, gid) => listenSocket("tunnel", path, gid),
    listenProxy: (path, gid) => listenSocket("proxy", path, gid),
    listenHost: (path, gid) => listenSocket("host", path, gid),
    close: async () => {
      clearInterval(sweep);
      hub.closeAll(1001, "relay shutting down");
      for (const ws of wss.clients) ws.terminate();
      wss.close();
      await Promise.all([server, ...unixServers.map((u) => u.server)].map(closeServer));
      for (const u of unixServers) {
        try { unlinkSync(u.path); } catch { /* already gone */ }
      }
    },
  };
}

