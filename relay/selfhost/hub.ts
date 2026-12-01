import { randomBytes } from "node:crypto";
import WebSocket from "ws";
import { type Bucket, fullBucket, take } from "../src/bucket.ts";
import { type DeviceView, errorFrame, forwardFrame, parseClientFrame, presenceFrame, scanSendTarget, undeliverableFrame } from "../src/frames.ts";
import { MAX_DEVICES, MAX_PUSH_TOKENS_PER_DEVICE, RATE_LIMITED_PARSE_CHARS } from "../src/limits.ts";
import { hostChanged, isStale, keyChanged } from "../src/policy.ts";
import { deliverPush, parsePushRegistration, shouldNotify, type NotifyBody } from "../src/push.ts";
import { type DeviceInput, isUuid } from "../src/validate.ts";
import { GRANT_OFFER_TTL_MS, MAX_RECIPIENT_BUFFERED_BYTES } from "./config.ts";
import type { DeviceRecord, State, Store } from "./store.ts";

/**
 * The single account's live state: the Node port of the Worker's `Account` Durable Object (src/account.ts).
 * Device rows live in the store; sockets, rate buckets and ping times live here.
 */

interface Conn {
  readonly ws: WebSocket;
  readonly device: string;
  readonly joinedAt: number;
  lastPing?: number;
}

export type PushEnv = Parameters<typeof deliverPush>[0];

export type RegisterResult = { ok: true; gen: number } | { ok: false; status: number; error: string };

export interface Hub {
  row(id: string): DeviceRecord | undefined;
  register(d: DeviceInput): RegisterResult;
  /** Checks a device can still register with this key (no write). */
  canRegister(d: DeviceInput): RegisterResult;
  /** Whether a device with this id is registered (the code and pairing routes then need a key proof). */
  isRegistered(id: string): boolean;
  /** The device id the admin socket's `sign-in-host` last signed in (state.json `hostId`), if any. */
  hostId(): string | undefined;
  /** Records `id` as the server's own host (after a successful `sign-in-host`). */
  setHostId(id: string): void;
  /**
   * Binds a Control grant to registered device `id` for the server's own host (root's admin `approve --grant
   * control`): listed as `hostGrant` for GRANT_OFFER_TTL_MS, with a fresh offer id. False when no host
   * is recorded, `id` is not registered or is the host itself.
   */
  offerHostGrant(id: string): boolean;
  /** Withdraws every live `hostGrant` offer (admin `rotate-connect-secret`); returns how many there were. */
  clearHostGrants(): number;
  devices(): DeviceView[];
  /** GET /v1/devices: reaps first, like the Worker. */
  listDevices(): DeviceView[];
  /**
   * Joins `device`'s socket. `host` is the `?host=` it asked for (null: keep the stored flag), honoured only
   * for the server's own recorded host (`hostId`, set by root's `sign-in-host`); any other device joins with
   * host=false, so a paired client cannot pose as the host other devices drive (see `mayHost`).
   */
  join(ws: WebSocket, device: string, host: boolean | null): void;
  revoke(rawId: string): "ok" | "bad-id" | "not-found";
  deleteAccount(): void;
  pushRegister(device: string, body: unknown): string | null;
  /** Periodic sweep: closes stale sockets (4002) and broadcasts presence when something changed. */
  sweep(): void;
  closeAll(code: number, reason: string): void;
}

/** `s` without its recorded host id (when it is `id`, or always without one): a revoked host must enroll afresh. */
function withoutHostId(s: State, id?: string): State {
  if (s.hostId === undefined || (id !== undefined && s.hostId !== id)) return s;
  const { hostId: _dropped, ...rest } = s;
  return rest;
}

/** The error frame for a `{kind:"host", enabled:true}` from a device that is not the server's own host. */
export const NOT_THE_HOST = "only this server's own host may host; other devices stay clients";

const ASCII_ORDER = (a: DeviceRecord, b: DeviceRecord) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);

export function createHub(store: Store, now: () => number, pushEnv: PushEnv = {}): Hub {
  const conns = new Set<Conn>();
  const departed = new WeakSet<WebSocket>();
  let buckets = new Map<string, Bucket>();
  let lastNotify: { kind: NotifyBody["kind"] | ""; at: number } | undefined;

  const row = (id: string) => store.get().devices.find((d) => d.id === id);
  const rows = () => [...store.get().devices].sort(ASCII_ORDER);
  const updateDevice = (id: string, patch: (d: DeviceRecord) => DeviceRecord) =>
    store.update((s): State => (s.devices.some((d) => d.id === id) ? { ...s, devices: s.devices.map((d) => (d.id === id ? patch(d) : d)) } : s));
  /**
   * Whether `id` may carry the host flag: only the server's own host that root signed in over the admin socket
   * (`sign-in-host`, state.json `hostId`). A paired client asking `?host=1` or sending `{kind:"host"}` stays a
   * client, so it can never be listed as a host other devices would send work to.
   */
  const mayHost = (id: string) => store.get().hostId === id;
  const socketsOf = (device?: string) => [...conns].filter((c) => device === undefined || c.device === device);

  const send = (ws: WebSocket, data: string) => {
    try { ws.send(data); } catch { /* peer is gone; its close handler runs separately */ }
  };

  /**
   * Backpressure: a recipient whose socket already holds more than MAX_RECIPIENT_BUFFERED_BYTES unsent (it is not
   * reading, or its link is slower than the sender) is not handed another forwarded frame, so one slow reader
   * cannot grow the relay's memory without bound. The sender is told `undeliverable` (reason "rate": slow down).
   */
  const hasRoom = (ws: WebSocket, data: string) => ws.bufferedAmount + Buffer.byteLength(data) <= MAX_RECIPIENT_BUFFERED_BYTES;

  /** Close once; later close/error events for this socket are ignored. */
  const close = (c: Conn, code: number, reason: string) => {
    departed.add(c.ws);
    if (c.ws.readyState !== WebSocket.OPEN) return;
    try { c.ws.close(code, reason); } catch { /* already closed */ }
  };

  const live = (c: Conn, t: number) =>
    c.ws.readyState === WebSocket.OPEN && !departed.has(c.ws) && !isStale(c.lastPing ?? c.joinedAt, t);

  const online = (id: string) => {
    const t = now();
    return socketsOf(id).some((c) => live(c, t));
  };

  const markGone = (device: string) => {
    if (!online(device)) updateDevice(device, (d) => ({ ...d, host: false, lastSeen: now() }));
  };

  /** Close sockets that stopped answering pings. True when presence changed. */
  const reap = (device?: string): boolean => {
    const t = now();
    const gone = new Set<string>();
    for (const c of socketsOf(device)) {
      if (c.ws.readyState !== WebSocket.OPEN || departed.has(c.ws) || live(c, t)) continue;
      close(c, 4002, "no ping");
      gone.add(c.device);
    }
    for (const d of gone) markGone(d);
    return gone.size > 0;
  };

  const devices = (): DeviceView[] => {
    const t = now();
    return rows().map((r) => {
      const isOnline = online(r.id);
      // `mayHost` again here: a host flag stored before the host changed (or by an older build) is never listed.
      const view: DeviceView = { id: r.id, name: r.name, platform: r.platform, publicKey: r.publicKey, host: isOnline && r.host && mayHost(r.id), online: isOnline, lastSeen: r.lastSeen };
      return r.hostGrant && r.hostGrant.until > t ? { ...view, hostGrant: { id: r.hostGrant.id, scope: r.hostGrant.scope } } : view;
    });
  };

  const broadcastPresence = () => {
    reap();
    const frame = presenceFrame(devices());
    const t = now();
    for (const c of conns) if (live(c, t)) send(c.ws, frame);
  };

  const left = (c: Conn) => {
    markGone(c.device);
    broadcastPresence();
  };

  const notify = (frame: { kind: "notify"; body: NotifyBody }, c: Conn) => {
    const r = row(c.device);
    if (!r || !r.host) return send(c.ws, errorFrame("only hosts notify"));
    if (!shouldNotify(now(), lastNotify, frame.body)) return;
    lastNotify = { kind: frame.body.kind, at: now() };
    const tokens = store.get().push;
    if (tokens.length === 0) return;
    void Promise.allSettled(tokens.map((t) => deliverPush(pushEnv, { platform: t.platform, token: t.token }, frame.body))).then((results) => {
      const failed = results.filter((r) => r.status === "rejected").length;
      if (failed > 0) console.error(`push: ${failed}/${tokens.length} deliveries failed`);
    });
  };

  const onMessage = (c: Conn, data: WebSocket.RawData, isBinary: boolean) => {
    const message: string | ArrayBuffer = isBinary ? new ArrayBuffer(0) : data.toString();
    const t = now();
    // The Worker answers "ping" in the runtime without waking the object: no bucket, no parsing.
    if (message === "ping") {
      c.lastPing = t;
      return send(c.ws, "pong");
    }
    const spent = take(buckets.get(c.device) ?? fullBucket(t), t);
    buckets = new Map(buckets).set(c.device, spent.bucket);
    if (!spent.ok && typeof message !== "string") return send(c.ws, errorFrame("rate limit exceeded"));
    if (!spent.ok && (message as string).length > RATE_LIMITED_PARSE_CHARS) {
      const target = scanSendTarget(message as string);
      return send(c.ws, target ? undeliverableFrame(target.to, "rate", target.ref) : errorFrame("rate limit exceeded"));
    }
    const frame = parseClientFrame(message);
    if (!spent.ok) return send(c.ws, frame.kind === "send" ? undeliverableFrame(frame.to, "rate", frame.ref) : errorFrame("rate limit exceeded"));
    if (frame.kind === "invalid") return send(c.ws, errorFrame(frame.error));
    if (frame.kind === "host") {
      if (frame.enabled && !mayHost(c.device)) return send(c.ws, errorFrame(NOT_THE_HOST));
      if (!hostChanged(row(c.device)?.host ? 1 : 0, frame.enabled)) return;
      updateDevice(c.device, (d) => ({ ...d, host: frame.enabled }));
      return broadcastPresence();
    }
    if (frame.kind === "notify") return notify(frame, c);
    if (reap(frame.to)) broadcastPresence();
    const targets = socketsOf(frame.to).filter((s) => live(s, t));
    if (targets.length === 0) return send(c.ws, undeliverableFrame(frame.to, "offline", frame.ref));
    const out = forwardFrame(c.device, frame.to, frame.body);
    const ready = targets.filter((s) => hasRoom(s.ws, out));
    if (ready.length === 0) return send(c.ws, undeliverableFrame(frame.to, "rate", frame.ref));
    for (const s of ready) send(s.ws, out);
  };

  const canRegister = (d: DeviceInput): RegisterResult => {
    const existing = row(d.id);
    if (keyChanged(existing?.publicKey, d.publicKey)) return { ok: false, status: 409, error: "device key changed" };
    if (!existing && store.get().devices.length >= MAX_DEVICES) return { ok: false, status: 403, error: `device limit reached (${MAX_DEVICES})` };
    return { ok: true, gen: existing?.gen ?? 0 };
  };

  return {
    row,
    canRegister,
    isRegistered: (id) => row(id.toLowerCase()) !== undefined,
    hostId: () => store.get().hostId,
    setHostId(rawId) {
      const id = rawId.toLowerCase();
      store.update((s) => (s.hostId === id ? s : { ...s, hostId: id }));
    },
    offerHostGrant(rawId) {
      const id = rawId.toLowerCase();
      const host = store.get().hostId;
      if (!host || host === id || !row(id)) return false;
      const offer = { id: randomBytes(16).toString("base64url"), scope: "control" as const, until: now() + GRANT_OFFER_TTL_MS };
      updateDevice(id, (d) => ({ ...d, hostGrant: offer }));
      broadcastPresence();
      return true;
    },
    clearHostGrants() {
      const t = now();
      const offered = store.get().devices.filter((d) => d.hostGrant !== undefined);
      if (offered.length === 0) return 0;
      store.update((s) => ({ ...s, devices: s.devices.map(({ hostGrant: _offer, ...d }) => d) }));
      broadcastPresence();
      return offered.filter((d) => (d.hostGrant?.until ?? 0) > t).length;
    },
    register(d) {
      const check = canRegister(d);
      if (!check.ok) return check;
      const existing = row(d.id);
      if (existing) {
        // A re-sign-in keeps gen, so the device's other tokens stay valid (same device, same key), and
        // keeps the row as approved: the name and platform an admin saw are never replaced by a later sign-in.
        return { ok: true, gen: existing.gen };
      }
      const t = now();
      const gen = randomBytes(4).readUInt32BE(0);
      const record: DeviceRecord = { id: d.id, name: d.name, platform: d.platform, publicKey: d.publicKey, host: false, lastSeen: t, registeredAt: Math.floor(t / 1000), gen };
      store.update((s) => ({ ...s, devices: [...s.devices, record] }));
      return { ok: true, gen };
    },
    devices,
    listDevices() {
      if (reap()) broadcastPresence();
      return devices();
    },
    join(ws, device, host) {
      const t = now();
      for (const old of socketsOf(device)) close(old, 4000, "replaced by a newer connection");
      const c: Conn = { ws, device, joinedAt: t };
      conns.add(c);
      ws.on("message", (data, isBinary) => onMessage(c, data, isBinary));
      ws.on("error", () => { /* the close event follows */ });
      ws.on("close", () => {
        conns.delete(c);
        if (departed.has(ws)) return;
        departed.add(ws);
        left(c);
      });
      updateDevice(device, (d) => ({ ...d, lastSeen: t, host: mayHost(device) && (host ?? d.host) }));
      broadcastPresence();
    },
    revoke(rawId) {
      const id = rawId.toLowerCase();
      if (!isUuid(id)) return "bad-id";
      if (!row(id)) return "not-found";
      store.update((s) => withoutHostId({ ...s, devices: s.devices.filter((d) => d.id !== id), push: s.push.filter((p) => p.deviceId !== id) }, id));
      buckets = new Map([...buckets].filter(([k]) => k !== id));
      for (const c of socketsOf(id)) close(c, 4001, "revoked");
      broadcastPresence();
      return "ok";
    },
    deleteAccount() {
      for (const c of socketsOf()) close(c, 4001, "signed out");
      store.update((s) => withoutHostId({ ...s, devices: [], push: [] }));
      buckets = new Map();
    },
    pushRegister(device, body) {
      const registration = parsePushRegistration(body);
      if (typeof registration === "string") return registration;
      const t = now();
      store.update((s) => {
        const others = s.push.filter((p) => !(p.deviceId === device && p.token === registration.token));
        const mine = others.filter((p) => p.deviceId === device && p.platform === registration.platform).sort((a, b) => b.createdAt - a.createdAt);
        const keep = new Set(mine.slice(0, MAX_PUSH_TOKENS_PER_DEVICE - 1));
        const pruned = others.filter((p) => !(p.deviceId === device && p.platform === registration.platform) || keep.has(p));
        return { ...s, push: [...pruned, { deviceId: device, platform: registration.platform, token: registration.token, createdAt: t }] };
      });
      return null;
    },
    sweep() {
      if (reap()) broadcastPresence();
    },
    closeAll(code, reason) {
      for (const c of socketsOf()) close(c, code, reason);
    },
  };
}
