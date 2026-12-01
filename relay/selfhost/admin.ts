import { unlinkSync } from "node:fs";
import { connect, createServer, type Server, type Socket } from "node:net";
import { type DeviceInput, parseDevice } from "../src/validate.ts";
import { requestLabel } from "./audit.ts";
import { isRequestId, keyFingerprint, type PairRequest } from "./pairing.ts";
import { PROOF_BINDING_SIGN_IN_HOST } from "./proof.ts";
import type { Relay } from "./server.ts";
import { listenUnix } from "./unix-socket.ts";

/**
 * The admin socket: a Unix socket (mode 0600, so only its owner or root can use it) that takes one
 * JSON line per connection and answers one JSON line. Commands: pair, approve, approve-code, enroll-host, sign-in-host,
 * devices, pending, deny, clear, revoke, delete-account, rotate-connect-secret.
 *
 * `approve` (`{"cmd":"approve","id":"<request-id|device-id>","grant":"control"|"none"}`) approves one pending request
 * outright: root at this socket is the human check, so no code or confirmation is needed. With `grant: "control"` (and
 * the server's own host enrolled here) the host is offered Control for the device once it signs in (`hostGrant`).
 * This socket is the only place a host grant is bound: an approval page never binds one, since any connect user (or a
 * process running as one) can read the connect secret, start a codeless request of its own and confirm it.
 *
 * `approve-code` (`{"cmd":"approve-code","id":"<request-id|device-id>"}`) mints a pairing code bound to one
 * pending request and answers it with that request's device, key fingerprint and origin, so the admin sees
 * what the code will approve. A bound code approves only that request, on any listener. `pair` mints an
 * unbound code, kept for compatibility: it approves whichever request it is typed into, and only on the
 * code page off the SSH tunnel (https, or the TCP/proxy listener behind a TLS proxy).
 *
 * `deny <id>` and `revoke <id>` also withdraw a matching request that was approved (codeless, with a code, or by root
 * with a host grant) but whose token PandaCode has not collected yet (`withdrawn`): its poll then gets 410 "denied".
 *
 * `delete-account` removes every device and push registration (sockets close with 4001): the only way to
 * delete the account here, since `DELETE /v1/account` is refused to device tokens.
 *
 * `sign-in-host` (`{"cmd":"sign-in-host","device":{id,name,platform,publicKey}}`) signs a host in directly
 * and answers `{ok:true, token, account}`, the body of a successful `POST /v1/auth/code`. It is the server's
 * own host-enrollment lane: `POST /v1/auth/code` from loopback shares the TCP listener's auth budget with
 * every local user, so any of them could make boot-time enrollment fail with 429; this socket has no budget
 * and only root (or the relay's user) can reach it.
 *
 * A device id that is already registered is signed in again only when it is the id `sign-in-host` itself
 * last signed in (state.json `hostId`), or when the device JSON carries `proof`: a key-possession proof
 * (proof.ts, binding `sign-in-host`). Otherwise it is refused with 409 like the HTTP routes: the id and
 * public key of every device are public, so a task able to choose the device JSON fed to host enrollment
 * (one running as the agent user, say) could otherwise plant another device's id and key and take a token
 * for it. A fresh id always may; a successful sign-in records it as the host.
 */

export type AdminCommand =
  | { cmd: "pair" }
  | { cmd: "approve-code"; id: string }
  | { cmd: "approve"; id: string; grant: "control" | "none" }
  | { cmd: "delete-account" }
  | { cmd: "enroll-host" }
  | { cmd: "devices" }
  | { cmd: "pending" }
  | { cmd: "deny"; id: string }
  | { cmd: "clear" }
  | { cmd: "rotate-connect-secret" }
  | { cmd: "revoke"; id: string }
  | { cmd: "sign-in-host"; device: DeviceInput; proof?: string };

/** Every command but `sign-in-host`, which signs a token and so answers asynchronously (`executeAdminCommand`). */
export type SyncAdminCommand = Exclude<AdminCommand, { cmd: "sign-in-host" }>;

/** What the admin socket does besides calling the relay: `serve` rewrites `--secret-file` after a rotation. */
export interface AdminHooks {
  /** Called with the new connect secret; throws if it could not be saved where PandaCode reads it. */
  readonly connectSecretRotated?: (secret: string) => void;
}

const MAX_LINE_BYTES = 4096;
const SOCKET_MODE = 0o600;
const CLIENT_TIMEOUT_MS = 10_000;

export function parseAdminCommand(v: unknown): AdminCommand | string {
  if (typeof v !== "object" || v === null) return "command must be an object";
  const c = v as Record<string, unknown>;
  const simple = ["pair", "enroll-host", "devices", "pending", "clear", "rotate-connect-secret", "delete-account"] as const;
  if ((simple as readonly unknown[]).includes(c.cmd)) return { cmd: c.cmd as (typeof simple)[number] };
  if (c.cmd === "revoke" || c.cmd === "deny" || c.cmd === "approve-code") {
    return typeof c.id === "string" && c.id.length > 0 && c.id.length <= 128 ? { cmd: c.cmd, id: c.id } : `${c.cmd} needs an id`;
  }
  if (c.cmd === "approve") {
    if (typeof c.id !== "string" || c.id.length === 0 || c.id.length > 128) return "approve needs an id";
    const grant = c.grant ?? "none";
    return grant === "control" || grant === "none" ? { cmd: "approve", id: c.id, grant } : "approve: grant must be control or none";
  }
  if (c.cmd === "sign-in-host") {
    const device = parseDevice(c.device);
    if (typeof device === "string") return `sign-in-host: ${device}`;
    const proof = (c.device as Record<string, unknown>).proof ?? c.proof;
    if (proof === undefined) return { cmd: "sign-in-host", device };
    return typeof proof === "string" ? { cmd: "sign-in-host", device, proof } : "sign-in-host: proof must be a string";
  }
  return "unknown command (pair, approve, approve-code, enroll-host, sign-in-host, devices, pending, deny, clear, revoke, delete-account, rotate-connect-secret)";
}

/** A pending request as `pending` lists it. `requestId` is what `deny` takes (the device id works too). */
const pendingView = (r: PairRequest, now: number) => ({
  requestId: r.id,
  name: r.device.name,
  platform: r.device.platform,
  id: r.device.id,
  fingerprint: keyFingerprint(r.device.publicKey),
  from: r.from,
  codeless: r.codeless,
  expiresIn: Math.max(0, Math.floor((r.expiresAt - now) / 1000)),
});

/** Whether request `r` is the one `id` names: its request id (case-sensitive), or its device id (stored lowercased). */
const namesRequest = (id: string) => (r: PairRequest): boolean => (isRequestId(id) && r.id === id) || r.device.id === id.toLowerCase();

/**
 * Denies the pending request with this request id, or every pending request for this device id, and withdraws any
 * such request already approved but not collected yet (PandaCode has not polled the token): codeless or approved
 * with a code alike, and with any host grant root bound to it. Its poll then gets 410 "denied", never a token.
 */
function denyRequest(relay: Relay, id: string): Record<string, unknown> {
  const denied = denyLogged(relay, namesRequest(id));
  const withdrawn = withdrawLogged(relay, namesRequest(id));
  return denied + withdrawn > 0
    ? { ok: true, denied, withdrawn }
    : { ok: false, error: "no pending or approved-but-uncollected pairing request with that request or device id" };
}

/** `denyWhere`, writing one `pair.denied` audit line per request it denies. */
function denyLogged(relay: Relay, match: (r: PairRequest) => boolean): number {
  let hits: readonly PairRequest[] = [];
  const denied = relay.pairing.denyWhere((r) => {
    const m = match(r);
    if (m) hits = [...hits, r];
    return m;
  });
  for (const r of hits) relay.audit("pair.denied", { ...requestAudit(r), by: "admin", listener: "admin" });
  return denied;
}

/** `dropApprovedWhere`, writing one `pair.withdrawn` audit line per approved, uncollected request it withdraws. */
function withdrawLogged(relay: Relay, match: (r: PairRequest) => boolean): number {
  let hits: readonly PairRequest[] = [];
  const withdrawn = relay.pairing.dropApprovedWhere((r) => {
    const m = match(r);
    if (m) hits = [...hits, r];
    return m;
  });
  for (const r of hits) relay.audit("pair.withdrawn", { ...requestAudit(r), by: "admin", listener: "admin", grant: r.hostGrant ? "control" : "none" });
  return withdrawn;
}

/**
 * `revoke`: removes a registered device (its sockets close with 4001) and withdraws any approved request for that id
 * PandaCode has not collected yet, so revoking a device just approved cannot be undone by its next poll. An id that
 * names no device but only such a request still succeeds (`revoked: false`, `withdrawn`).
 */
function revokeDevice(relay: Relay, id: string): Record<string, unknown> {
  const publicKey = relay.hub.row(id.toLowerCase())?.publicKey;
  const withdrawn = withdrawLogged(relay, namesRequest(id));
  const out = relay.hub.revoke(id);
  if (out === "ok") relay.audit("device.revoked", { device: id.toLowerCase(), ...(publicKey ? { fingerprint: keyFingerprint(publicKey) } : {}), by: "admin", listener: "admin" });
  if (out === "ok" || withdrawn > 0) return { ok: true, revoked: out === "ok", withdrawn };
  return { ok: false, error: out === "bad-id" ? "device id must be a UUID" : "device not found" };
}

/** What every audit line about a pairing request says: device, key fingerprint, codeless, request label. Never the id itself. */
export const requestAudit = (r: PairRequest) => ({
  device: r.device.id, fingerprint: keyFingerprint(r.device.publicKey), codeless: r.codeless, request: requestLabel(r.id),
});

/**
 * `approve-code`: a pairing code bound to the one pending request with this request id (or device id).
 * Several pending requests for one device id are ambiguous: the request id must then be given.
 */
function approveCode(relay: Relay, id: string): Record<string, unknown> {
  const r = onePending(relay, id);
  if (typeof r === "string") return { ok: false, error: r };
  return { ok: true, ...relay.pairing.mintCode("pair", r.id), request: pendingView(r, relay.now()) };
}

/** The one pending request with this request id (or device id), or the error `approve` / `approve-code` answer. */
function onePending(relay: Relay, id: string): PairRequest | string {
  const matches = relay.pairing.pending().filter(namesRequest(id));
  if (matches.length === 0) return "no pending pairing request with that request or device id (see `pending`)";
  if (matches.length > 1) return "several pending requests for that device; give the request id (see `pending`)";
  return matches[0];
}

/**
 * `approve`: root approves one pending request outright (see the header comment). `grant: "control"` binds a Control
 * offer on the server's own host to it (`granted: true`), applied when the device signs in; `granted: false` when no
 * host is enrolled here (then grant it with `panda-connect grant` once it has opened the server).
 */
function approveRequest(relay: Relay, id: string, grant: "control" | "none"): Record<string, unknown> {
  const r = onePending(relay, id);
  if (typeof r === "string") return { ok: false, error: r };
  const check = relay.hub.canRegister(r.device);
  if (!check.ok) return { ok: false, status: check.status, error: check.error };
  const hostGrant = grant === "control" && relay.hub.hostId() !== undefined;
  const view = pendingView(r, relay.now());
  if (!relay.pairing.setStatus(r.id, "approved", { hostGrant })) return { ok: false, error: "that pairing request is no longer pending" };
  relay.audit(hostGrant ? "pair.approved-grant-control" : "pair.approved", { ...requestAudit(r), by: "admin", listener: "admin", grant: hostGrant ? "control" : "none" });
  return { ok: true, request: view, granted: hostGrant };
}

function rotateConnectSecret(relay: Relay, hooks: AdminHooks): Record<string, unknown> {
  const { connectSecret, deniedRequests, droppedApproved, clearedOffers } = relay.rotateConnectSecret();
  try {
    hooks.connectSecretRotated?.(connectSecret);
  } catch (err) {
    console.error(`admin: rotate-connect-secret: ${err instanceof Error ? err.message : String(err)}`);
    return { ok: false, error: "the secret was rotated, but the secret file could not be rewritten; see the relay log" };
  }
  return { ok: true, deniedRequests, droppedApproved, clearedOffers, secretFile: hooks.connectSecretRotated !== undefined };
}

/** The 409 for a registered id that is not the recorded host and comes without a key proof. */
export const notTheHostError = (id: string): string =>
  `device is already registered and is not this server's host; to sign it in as the host, revoke it first: sudo panda-connect revoke ${id}`;

/**
 * `sign-in-host`: the same checks and reply as `POST /v1/auth/code`, without a code or a rate limit. A
 * registered id must be the recorded host or come with a key proof (see the header comment).
 */
export async function signInHost(relay: Relay, device: DeviceInput, proof?: string): Promise<Record<string, unknown>> {
  const check = relay.hub.canRegister(device);
  if (!check.ok) return { ok: false, status: check.status, error: check.error };
  const recordedHost = relay.hub.hostId() === device.id;
  const keyProven = proof !== undefined && relay.proof.verify(device, PROOF_BINDING_SIGN_IN_HOST, proof);
  if (relay.hub.isRegistered(device.id) && !recordedHost && !keyProven) return { ok: false, status: 409, error: notTheHostError(device.id) };
  const out = await relay.signIn(device, { listener: "admin", by: "admin" });
  const body = (typeof out.body === "object" && out.body !== null ? out.body : {}) as Record<string, unknown>;
  if (out.status !== 200) return { ok: false, status: out.status, error: String(body.error ?? "sign-in failed") };
  relay.hub.setHostId(device.id);
  relay.audit("host.signed-in", { device: device.id, fingerprint: keyFingerprint(device.publicKey), listener: "admin", reason: keyProven ? "key-proof" : recordedHost ? "recorded-host" : "new" });
  // The relay's identity for the host to record (its own relay, grants/offers.rs): it checks the
  // relay at the host socket answers for this proofKey before it applies any grant offer.
  return { ok: true, ...body, relay: { id: relay.relayId, proofKey: relay.proof.publicKey } };
}

/** Runs any admin command; what the socket does with each line. */
export async function executeAdminCommand(relay: Relay, command: AdminCommand, hooks: AdminHooks = {}): Promise<Record<string, unknown>> {
  return command.cmd === "sign-in-host" ? signInHost(relay, command.device, command.proof) : runAdminCommand(relay, command, hooks);
}

export function runAdminCommand(relay: Relay, command: SyncAdminCommand, hooks: AdminHooks = {}): Record<string, unknown> {
  switch (command.cmd) {
    case "pair":
      return { ok: true, ...relay.pairing.mintCode("pair") };
    case "approve-code":
      return approveCode(relay, command.id);
    case "approve":
      return approveRequest(relay, command.id, command.grant);
    case "delete-account":
      relay.hub.deleteAccount();
      relay.audit("account.deleted", { by: "admin", listener: "admin" });
      return { ok: true };
    case "enroll-host":
      return { ok: true, ...relay.pairing.mintCode("enroll") };
    case "devices":
      return { ok: true, devices: relay.hub.devices().map((d) => ({ ...d, fingerprint: keyFingerprint(d.publicKey) })) };
    case "pending": {
      const now = relay.now();
      return { ok: true, requests: relay.pairing.pending().map((r) => pendingView(r, now)) };
    }
    case "deny":
      return denyRequest(relay, command.id);
    case "clear":
      return { ok: true, denied: denyLogged(relay, () => true) };
    case "rotate-connect-secret":
      return rotateConnectSecret(relay, hooks);
    case "revoke":
      return revokeDevice(relay, command.id);
  }
}

function handleConnection(relay: Relay, socket: Socket, hooks: AdminHooks): void {
  let buf = "";
  const reply = (body: Record<string, unknown>) => socket.end(`${JSON.stringify(body)}\n`);
  socket.setEncoding("utf8");
  socket.setTimeout(CLIENT_TIMEOUT_MS, () => socket.destroy());
  socket.on("error", () => socket.destroy());
  socket.on("data", (chunk: string) => {
    buf += chunk;
    if (Buffer.byteLength(buf) > MAX_LINE_BYTES) return reply({ ok: false, error: "command too large" });
    const nl = buf.indexOf("\n");
    if (nl < 0) return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(buf.slice(0, nl));
    } catch {
      return reply({ ok: false, error: "command is not JSON" });
    }
    const command = parseAdminCommand(parsed);
    if (typeof command === "string") return reply({ ok: false, error: command });
    // Only the first line counts: stop reading so a second one cannot run the command again.
    socket.removeAllListeners("data");
    executeAdminCommand(relay, command, hooks).then(reply, (err: unknown) => {
      console.error(`admin: ${command.cmd} failed: ${err instanceof Error ? err.message : String(err)}`);
      reply({ ok: false, error: "command failed; see the relay log" });
    });
  });
}

export async function startAdminSocket(relay: Relay, path: string, hooks: AdminHooks = {}): Promise<Server> {
  const server = createServer((socket) => handleConnection(relay, socket, hooks));
  await listenUnix(server, path, SOCKET_MODE);
  return server;
}

export function closeAdminSocket(server: Server, path: string): Promise<void> {
  return new Promise((resolve) => {
    server.close(() => {
      try { unlinkSync(path); } catch { /* already gone */ }
      resolve();
    });
  });
}

/** Client side (`panda-connect pair` etc.): sends one command, returns the reply. */
export function adminRequest(path: string, command: AdminCommand): Promise<Record<string, unknown>> {
  return new Promise((resolve, reject) => {
    const socket = connect(path);
    let buf = "";
    socket.setEncoding("utf8");
    socket.setTimeout(CLIENT_TIMEOUT_MS, () => socket.destroy(new Error("admin socket timed out")));
    socket.on("connect", () => socket.write(`${JSON.stringify(command)}\n`));
    socket.on("data", (chunk: string) => { buf += chunk; });
    socket.on("error", reject);
    socket.on("end", () => {
      try {
        resolve(JSON.parse(buf.trim()) as Record<string, unknown>);
      } catch {
        reject(new Error("the relay sent an unreadable reply"));
      }
    });
  });
}
