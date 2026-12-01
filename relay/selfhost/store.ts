import { randomBytes } from "node:crypto";
import { chmodSync, closeSync, existsSync, fsyncSync, mkdirSync, openSync, readFileSync, renameSync, statSync, unlinkSync, writeSync } from "node:fs";
import { join } from "node:path";
import { MIN_SECRET_CHARS } from "../src/config.ts";
import { isUuid } from "../src/validate.ts";
import { STATE_FILE } from "./config.ts";

/** One registered device. Mirrors the Worker's `devices` row. */
export interface DeviceRecord {
  readonly id: string;
  readonly name: string;
  readonly platform: string;
  readonly publicKey: string;
  readonly host: boolean;
  readonly lastSeen: number;
  /** Seconds, like the Worker's `registered_at`. */
  readonly registeredAt: number;
  readonly gen: number;
  /**
   * Set when root's admin `approve --grant control` bound Control to this device (admin.ts; the approval page
   * never does): the server's own host may give it Control until `until` (ms), once per `id` (hub.ts lists it
   * as `hostGrant`). Self-hosted relay only.
   */
  readonly hostGrant?: HostGrantOffer;
}

/** A Control grant an approval bound to a device, for the server's own host to apply (see `DeviceRecord.hostGrant`). */
export interface HostGrantOffer {
  /** Random, base64url: the host applies each offer once. */
  readonly id: string;
  readonly scope: "control";
  readonly until: number;
}

export interface PushRecord {
  readonly deviceId: string;
  readonly platform: "ios" | "android";
  readonly token: string;
  readonly createdAt: number;
}

export interface State {
  readonly version: 1;
  /** Random id; the account id is `local:<relayId>`. */
  readonly relayId: string;
  /** HMAC key for relay tokens, CSRF tokens and code hashes. Generated at first start. */
  readonly sessionSecret: string;
  /**
   * The connect secret (`--secret-file`): 256 random bits, base64url. Independent of `sessionSecret`, so
   * `rotate-connect-secret` replaces it without signing any device out. Added to older state files on open.
   */
  readonly connectSecret: string;
  readonly devices: readonly DeviceRecord[];
  readonly push: readonly PushRecord[];
  /**
   * The device id the admin socket's `sign-in-host` last signed in: the server's own host. Only that id
   * may be signed in again there without a key proof (admin.ts `signInHost`). Absent until the first one;
   * cleared when that device is revoked or the account deleted.
   */
  readonly hostId?: string;
}

export interface Store {
  readonly path: string;
  get(): State;
  /** Applies `fn` to the current state, writes the result atomically, then makes it current. */
  update(fn: (s: State) => State): State;
}

const DIR_MODE = 0o700;
const FILE_MODE = 0o600;

/** A fresh connect secret: 32 random bytes, 43 base64url characters. */
export const newConnectSecret = (): string => randomBytes(32).toString("base64url");
const CONNECT_SECRET = /^[A-Za-z0-9_-]{43}$/;

const fresh = (): State => ({
  version: 1,
  relayId: randomBytes(16).toString("hex"),
  sessionSecret: randomBytes(48).toString("base64url"),
  connectSecret: newConnectSecret(),
  devices: [],
  push: [],
});

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function parseDeviceRecord(v: unknown): DeviceRecord | null {
  if (!isRecord(v)) return null;
  const { id, name, platform, publicKey, host, lastSeen, registeredAt, gen } = v;
  if (typeof id !== "string" || typeof name !== "string" || typeof platform !== "string" || typeof publicKey !== "string") return null;
  if (typeof host !== "boolean" || typeof lastSeen !== "number" || typeof registeredAt !== "number" || typeof gen !== "number") return null;
  const record: DeviceRecord = { id, name, platform, publicKey, host, lastSeen, registeredAt, gen };
  const offer = parseHostGrant(v.hostGrant);
  return offer ? { ...record, hostGrant: offer } : record;
}

/** A stored grant offer, or undefined (an unreadable one is dropped: the device then waits for a grant as usual). */
function parseHostGrant(v: unknown): HostGrantOffer | undefined {
  if (!isRecord(v)) return undefined;
  const { id, scope, until } = v;
  if (typeof id !== "string" || !/^[A-Za-z0-9_-]{22}$/.test(id) || scope !== "control" || typeof until !== "number") return undefined;
  return { id, scope, until };
}

function parsePushRecord(v: unknown): PushRecord | null {
  if (!isRecord(v)) return null;
  const { deviceId, platform, token, createdAt } = v;
  if (typeof deviceId !== "string" || (platform !== "ios" && platform !== "android") || typeof token !== "string" || typeof createdAt !== "number") return null;
  return { deviceId, platform, token, createdAt };
}

/** Validates a state file's contents; throws with a clear message rather than starting on bad data. */
export function parseState(raw: string, path: string): State {
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    throw new Error(`${path} is not valid JSON; fix or move it away`);
  }
  if (!isRecord(v) || v.version !== 1) throw new Error(`${path} has an unknown format`);
  if (typeof v.relayId !== "string" || !/^[0-9a-f]{32}$/.test(v.relayId)) throw new Error(`${path}: relayId is invalid`);
  if (typeof v.sessionSecret !== "string" || v.sessionSecret.length < MIN_SECRET_CHARS) throw new Error(`${path}: sessionSecret is invalid`);
  // Missing in state written before the connect secret was stored: `openStore` adds one.
  if (v.connectSecret !== undefined && (typeof v.connectSecret !== "string" || !CONNECT_SECRET.test(v.connectSecret))) throw new Error(`${path}: connectSecret is invalid`);
  if (!Array.isArray(v.devices) || !Array.isArray(v.push)) throw new Error(`${path}: devices/push must be arrays`);
  const devices = v.devices.map(parseDeviceRecord);
  const push = v.push.map(parsePushRecord);
  if (devices.some((d) => d === null) || push.some((p) => p === null)) throw new Error(`${path}: a device or push entry is invalid`);
  if (v.hostId !== undefined && !isUuid(v.hostId)) throw new Error(`${path}: hostId is invalid`);
  const connectSecret = typeof v.connectSecret === "string" ? v.connectSecret : "";
  const base: State = { version: 1, relayId: v.relayId, sessionSecret: v.sessionSecret, connectSecret, devices: devices as DeviceRecord[], push: push as PushRecord[] };
  return typeof v.hostId === "string" ? { ...base, hostId: v.hostId.toLowerCase() } : base;
}

/** Write-to-temp, fsync, rename, fsync the directory: a crash leaves the old or the new file, never half of one. */
export function writeAtomic(path: string, data: string): void {
  const tmp = `${path}.${process.pid}.${randomBytes(6).toString("hex")}.tmp`;
  const fd = openSync(tmp, "wx", FILE_MODE);
  try {
    writeSync(fd, data);
    fsyncSync(fd);
  } catch (err) {
    closeSync(fd);
    try { unlinkSync(tmp); } catch { /* best effort */ }
    throw err;
  }
  closeSync(fd);
  try {
    renameSync(tmp, path);
  } catch (err) {
    try { unlinkSync(tmp); } catch { /* best effort */ }
    throw err;
  }
  try {
    const dir = openSync(join(path, ".."), "r");
    try { fsyncSync(dir); } finally { closeSync(dir); }
  } catch { /* some filesystems refuse a directory fsync; the rename already happened */ }
}

/** Creates the state dir (0700) if needed and tightens it if it exists. */
export function ensurePrivateDir(dir: string): void {
  mkdirSync(dir, { recursive: true, mode: DIR_MODE });
  if ((statSync(dir).mode & 0o777) !== DIR_MODE) chmodSync(dir, DIR_MODE);
}

/** Opens (or creates) `<dir>/state.json`. The session secret is generated here on first start. */
export function openStore(dir: string): Store {
  ensurePrivateDir(dir);
  const path = join(dir, STATE_FILE);
  let state: State;
  if (existsSync(path)) {
    if ((statSync(path).mode & 0o777) !== FILE_MODE) chmodSync(path, FILE_MODE);
    state = parseState(readFileSync(path, "utf8"), path);
    if (!state.connectSecret) {
      state = { ...state, connectSecret: newConnectSecret() };
      writeAtomic(path, JSON.stringify(state, null, 2));
    }
  } else {
    state = fresh();
    writeAtomic(path, JSON.stringify(state, null, 2));
  }
  return {
    path,
    get: () => state,
    update(fn) {
      const next = fn(state);
      if (next === state) return state;
      writeAtomic(path, JSON.stringify(next, null, 2));
      state = next;
      return state;
    },
  };
}
