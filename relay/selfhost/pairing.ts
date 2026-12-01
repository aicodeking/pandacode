import { createHash, createHmac, randomBytes, randomInt, timingSafeEqual } from "node:crypto";
import type { DeviceInput } from "../src/validate.ts";
import {
  CODE_ALPHABET, CODE_CHARS, CODE_GROUP, CONFIRM_CHARS, CONFIRM_GROUP, MAX_CODE_FAILURES, MAX_CODELESS_PER_KEY, MAX_LIVE_CODES, MAX_PENDING_PER_CLIENT,
  MAX_PENDING_PER_LISTENER, MAX_PENDING_PER_SUBNET, MAX_SESSIONS_PER_REQUEST, PAIR_CLAIM_GRACE_MS, PAIR_TTL_MS,
} from "./config.ts";
import type { ListenerKind } from "./http.ts";
import { subnetKey } from "./limiter.ts";

/** `pair` codes approve a browser pairing request; `enroll` codes sign in a headless host (`POST /v1/auth/code`). */
export type CodeKind = "pair" | "enroll";

interface CodeEntry {
  readonly kind: CodeKind;
  /** HMAC of the normalized code; the code itself is never stored. */
  readonly hash: Buffer;
  readonly expiresAt: number;
  /**
   * A bound `pair` code (admin `approve-code`) approves only the pairing request with this id. An
   * unbound one (admin `pair`) approves whichever request it is typed into, and only where the caller
   * allows it (the code page off the SSH tunnel, see pair-routes.ts `connectSubmit`).
   */
  readonly request?: string;
}

/**
 * `ok`: a live code matched and was used. `unbound`: the input is a live unbound code but this page
 * needs a bound one; nothing was used. `miss`: no usable code matched.
 */
/** `ok-unbound`: an unbound code was used on a call naming a `request` (one not tied to that request). */
export type CodeUse = "ok" | "ok-unbound" | "unbound" | "miss";

/**
 * `failed`: too many wrong codes were typed for this request; it can no longer be approved.
 * `cancelled`: PandaCode withdrew it (`POST /v1/pair/cancel` with the verifier).
 * `claimed`: approved, and `POST /v1/auth/pair` with the verifier already signed the device in (or is doing
 * so). The request stays until it expires, plus PAIR_CLAIM_GRACE_MS (`liveUntil`), so a retry whose first reply
 * was lost gets that same reply (`PairRequest.reply`) instead of 410 with the device registered.
 */
export type PairStatus = "pending" | "approved" | "claimed" | "denied" | "failed" | "cancelled";

/** What `POST /v1/auth/pair` answered a claimed request (`settle`): status and JSON body, replayed to a retry. */
export interface PairReply {
  readonly status: number;
  readonly body: unknown;
}

export interface PairRequest {
  readonly id: string;
  readonly device: DeviceInput;
  /** base64url(SHA-256(verifier)), 43 characters. */
  readonly challenge: string;
  readonly expiresAt: number;
  readonly status: PairStatus;
  /** Where `POST /v1/pair/start` came from, shown on the approval page ("SSH tunnel" or an address). */
  readonly from: string;
  /** The listener `POST /v1/pair/start` came in on; each listener has its own pool of pending requests (`poolOf`). */
  readonly via: ListenerKind;
  /** `clientKey` of the starter, for the per-client cap. */
  readonly client: string;
  /**
   * Started on the tunnel socket with the relay's connect secret (`--secret-file`): only such a request
   * may be approved without a code, and only on the tunnel page. Every other request needs a code everywhere.
   */
  readonly codeless: boolean;
  /** Wrong codes typed on this request's approval page (a request that needs a code: five end it). */
  readonly failures: number;
  /**
   * A codeless request's wrong answers per approval-page session (CSRF cookie nonce): five lock that session,
   * never the request (config.ts MAX_SESSIONS_PER_REQUEST). Insertion order: the oldest session goes first.
   */
  readonly sessionFailures: ReadonlyMap<string, number>;
  /**
   * `POST /v1/pair/start` carried a valid proof of the device's private key (proof.ts). Only such a
   * request may sign in a device id that is already registered; others get 409 (revoke it first).
   */
  readonly keyProven: boolean;
  /**
   * A codeless request's confirmation (normalized, see `normalizeConfirmation`): `POST /v1/pair/start` returned it
   * to the starter only, PandaCode's dialog shows it, and the tunnel page approves only with it typed in. Someone
   * who learns just the request id (it is in the page URL) cannot approve. Absent on requests that need a code.
   */
  readonly confirmation?: string;
  /**
   * Approved by root on the admin socket with `--grant control` (admin.ts `approve`): the server's own host is offered
   * Control for this device once it signs in. Never set by an approval page: whoever can read the connect secret can
   * start and confirm a codeless request of their own, so a host grant always takes root.
   */
  readonly hostGrant: boolean;
  /**
   * A sign-in of this request threw after it may have registered the device (`release` with `registered`): the
   * retry may sign that same device id and key in again although its key was never proven (`ExchangeResult` `ok`).
   */
  readonly registeredHere?: boolean;
  /** A `claimed` request's sign-in reply, once it is settled; absent while the sign-in is still running. */
  readonly reply?: PairReply;
}

/** Why a request can no longer sign in: `expired` also covers an unknown or already used request. */
export type GoneReason = "expired" | "denied" | "failed" | "cancelled";

export type ExchangeResult =
  | { kind: "gone"; reason: GoneReason }
  | { kind: "bad-verifier" }
  | { kind: "pending" }
  /** The request was already claimed with this verifier: the reply that claim settled, sent again. */
  | { kind: "replay"; reply: PairReply }
  | { kind: "ok"; device: DeviceInput; keyProven: boolean; hostGrant: boolean; codeless: boolean; via: ListenerKind; registeredHere: boolean };

const CHALLENGE = /^[A-Za-z0-9_-]{43}$/;
const VERIFIER = /^[A-Za-z0-9._~-]{43,128}$/;
const REQUEST_ID = /^[A-Za-z0-9_-]{43}$/;

export const isChallenge = (v: unknown): v is string => typeof v === "string" && CHALLENGE.test(v);
export const isVerifier = (v: unknown): v is string => typeof v === "string" && VERIFIER.test(v);
export const isRequestId = (v: unknown): v is string => typeof v === "string" && REQUEST_ID.test(v);

export const challengeOf = (verifier: string): string => createHash("sha256").update(verifier).digest("base64url");

/** Upper-cases and strips separators; maps the look-alikes Crockford base32 folds (O→0, I/L→1). Null if not a code. */
export function normalizeCode(input: string): string | null {
  const s = input.toUpperCase().replace(/[\s-]/g, "").replace(/O/g, "0").replace(/[IL]/g, "1");
  if (s.length !== CODE_CHARS) return null;
  return [...s].every((c) => CODE_ALPHABET.includes(c)) ? s : null;
}

/** A typed confirmation, normalized like a code (case, separators, look-alikes); null if it cannot be one. */
export function normalizeConfirmation(input: string): string | null {
  const s = input.toUpperCase().replace(/[\s-]/g, "").replace(/O/g, "0").replace(/[IL]/g, "1");
  return s.length === CONFIRM_CHARS && [...s].every((c) => CODE_ALPHABET.includes(c)) ? s : null;
}

/** `ABCDE-FGHJK`: groups of `group` characters (CODE_GROUP by default). */
export const groupCode = (code: string, group = CODE_GROUP): string => code.match(new RegExp(`.{1,${group}}`, "g"))?.join("-") ?? code;
/** A confirmation as PandaCode shows it: `ABC-DEF`. */
export const groupConfirmation = (confirmation: string): string => groupCode(confirmation, CONFIRM_GROUP);

function newCode(chars = CODE_CHARS): string {
  let s = "";
  for (let i = 0; i < chars; i++) s += CODE_ALPHABET[randomInt(CODE_ALPHABET.length)];
  return s;
}

export interface Pairing {
  /**
   * Mints a one-time code; returns its display form. With `request`, a `pair` code bound to that pairing
   * request: it approves that request only (admin `approve-code`).
   */
  mintCode(kind: CodeKind, request?: string): { code: string; expiresIn: number };
  /**
   * Consumes a matching live code: a bound one only on its own `request`, an unbound one only when
   * `allowUnbound`. A miss changes nothing here: wrong guesses are counted per pairing request (`fail`)
   * or per client address by the caller, so nobody can burn codes they do not hold.
   */
  useCode(kind: CodeKind, input: string, opts?: { request?: string; allowUnbound?: boolean }): CodeUse;
  liveCodes(kind: CodeKind): number;
  /**
   * `client-full`: this client already has MAX_PENDING_PER_CLIENT requests waiting; `subnet-full`: its
   * network (IPv6 /48, IPv4 /24) has MAX_PENDING_PER_SUBNET; `full`: this listener's pool is full and no
   * network holds more requests than the starter's (otherwise the oldest pending request of the network
   * holding the most is evicted to make room). A new start for a device id this client already has waiting
   * in the same pool replaces that request; a request in another pool (e.g. a codeless one) is left alone.
   * In the codeless pool every starter is the same tunnel peer, so it counts device keys instead (`starterOf`):
   * `client-full` when that key already has MAX_CODELESS_PER_KEY requests there, and eviction by key.
   */
  start(device: DeviceInput, challenge: string, origin: PairOrigin): StartResult;
  get(id: string): PairRequest | undefined;
  /** Counts one wrong code against a pending request; at MAX_CODE_FAILURES it becomes `failed`. */
  fail(id: string): "retry" | "failed" | "gone";
  /**
   * Counts one wrong answer against one page session of a pending request; at MAX_CODE_FAILURES that session
   * is `locked` (the request stays pending for every other session).
   */
  failSession(id: string, session: string): "retry" | "locked" | "gone";
  /** Whether `session` already used up its wrong answers on request `id`. */
  sessionLocked(id: string, session: string): boolean;
  /** `hostGrant` (approvals only, admin socket only): root approved with `--grant control` (see `PairRequest.hostGrant`). */
  setStatus(id: string, status: "approved" | "denied", opts?: { hostGrant?: boolean }): boolean;
  /** Whether `input` is the confirmation of codeless request `id` (constant time). False for any other request. */
  confirmationMatches(id: string, input: string): boolean;
  /**
   * `POST /v1/auth/pair`. The first call on an approved request with its verifier claims it (`ok`): the caller
   * signs the device in and records the reply with `settle` (or gives the claim back with `release` if signing in
   * threw). Later calls with the same verifier get that reply again (`replay`), or `pending` while it is not
   * settled yet; a wrong or missing verifier is still `bad-verifier`. So a retry whose first 200 was lost (the
   * SSH tunnel restarting, a proxy timing out) gets the same token instead of 410 with the device registered.
   */
  exchange(id: string, verifier: string): ExchangeResult;
  /** Records the sign-in reply of claimed request `id`, for `exchange` to replay. */
  settle(id: string, reply: PairReply): void;
  /**
   * Gives back the claim on request `id` (the sign-in threw before any reply): it is `approved` again. `registered`:
   * the device id is registered now and was not before this claim, so the throw came after registering it; the
   * retry then signs that same device in again instead of 409 (`PairRequest.registeredHere`).
   */
  release(id: string, opts?: { registered?: boolean }): void;
  /**
   * PandaCode withdraws its own pending request: the verifier proves it started it. `bad-verifier` when it
   * does not match; `gone` when the request is unknown, expired or no longer pending.
   */
  cancel(id: string, verifier: string): "ok" | "bad-verifier" | "gone";
  pending(): PairRequest[];
  /** Admin: denies every pending request `match` selects; returns how many. */
  denyWhere(match: (r: PairRequest) => boolean): number;
  /**
   * Denies every approved request `match` selects that has not signed in yet (no token handed out), so its
   * poll gets 410 "denied" instead of a token; returns how many. `rotate-connect-secret` uses it for codeless ones.
   */
  dropApprovedWhere(match: (r: PairRequest) => boolean): number;
}

/** Until when request `r` is kept: its expiry, and PAIR_CLAIM_GRACE_MS more once claimed (see `PairStatus`). */
export const liveUntil = (r: Pick<PairRequest, "status" | "expiresAt">): number =>
  r.status === "claimed" ? r.expiresAt + PAIR_CLAIM_GRACE_MS : r.expiresAt;

/** Who started a pairing request: shown on the page, and what decides its pool and whether it can be codeless. */
export interface PairOrigin {
  readonly from: string;
  readonly via: ListenerKind;
  readonly client: string;
  readonly codeless: boolean;
  readonly keyProven: boolean;
}

/** `confirmation` (display form, `ABC-DEF`): only for a codeless request; see `PairRequest.confirmation`. */
export type StartResult = { requestId: string; expiresIn: number; confirmation?: string } | "full" | "client-full" | "subnet-full";

/** Pending-request caps (config.ts defaults); tests that start many requests from one address raise them. */
export interface PendingLimits { readonly perListener: number; readonly perClient: number; readonly perSubnet: number }
export const DEFAULT_PENDING_LIMITS: PendingLimits = {
  perListener: MAX_PENDING_PER_LISTENER, perClient: MAX_PENDING_PER_CLIENT, perSubnet: MAX_PENDING_PER_SUBNET,
};

/**
 * The pool a request counts against: its listener, except that tunnel requests started with the connect
 * secret have their own, so local users reaching the tunnel's TCP forward cannot fill PandaCode's.
 */
export const poolOf = (r: { readonly via: ListenerKind; readonly codeless: boolean }): string => (r.codeless ? `${r.via}+secret` : r.via);

/** Pending and approved requests hold a pool slot; claimed, denied, failed and cancelled ones free it at once. */
const holdsSlot = (r: PairRequest): boolean => r.status === "pending" || r.status === "approved";

/**
 * Who a request counts against for the caps and eviction: its network (`subnetKey`) for a code-needing request;
 * for a codeless one the device key it asks to pair, since every tunnel peer shares one address (config.ts
 * MAX_CODELESS_PER_KEY): one local user of the connect secret cannot hold the codeless pool with one key.
 */
export const starterOf = (r: { readonly codeless: boolean; readonly client: string; readonly device: { readonly publicKey: string } }): string =>
  r.codeless ? `key:${r.device.publicKey}` : subnetKey(r.client);

/**
 * Which request a start into a full pool may evict: the oldest pending request of the starter group (`starterOf`:
 * a network, or a codeless request's device key) holding the most of them, and only when that group holds more
 * than the starter's own. A flood from a few networks (or keys) therefore makes room for a fresh client instead of
 * locking it out, while a flooding group can only push out its own requests (or another group's equal share).
 * Approved requests are never evicted, and a pool never evicts into another (codeless and code-needing pools are apart).
 */
export function evictionVictim(pool: readonly PairRequest[], starter: string): PairRequest | undefined {
  const evictable = pool.filter((r) => r.status === "pending");
  const byNet = new Map<string, PairRequest[]>();
  for (const r of evictable) byNet.set(starterOf(r), [...(byNet.get(starterOf(r)) ?? []), r]);
  const own = byNet.get(starter)?.length ?? 0;
  const oldest = (rs: readonly PairRequest[]) => rs.reduce((a, b) => (b.expiresAt < a.expiresAt ? b : a));
  const heaviest = [...byNet.values()]
    .filter((rs) => rs.length > own)
    .sort((a, b) => b.length - a.length || oldest(a).expiresAt - oldest(b).expiresAt)[0];
  return heaviest ? oldest(heaviest) : undefined;
}

export function createPairing(secret: string, now: () => number, limits: PendingLimits = DEFAULT_PENDING_LIMITS): Pairing {
  let codes: readonly CodeEntry[] = [];
  let requests = new Map<string, PairRequest>();

  const hashCode = (kind: CodeKind, normalized: string) => createHmac("sha256", secret).update(`code:${kind}:${normalized}`).digest();
  const prune = () => {
    const t = now();
    codes = codes.filter((c) => c.expiresAt > t);
    if ([...requests.values()].some((r) => liveUntil(r) <= t)) {
      requests = new Map([...requests].filter(([, r]) => liveUntil(r) > t));
    }
  };

  /**
   * Stores `next`. A request that stopped holding a slot stays readable (its page and polls answer
   * "denied"/"failed") until it expires, but at most `perListener` such records per pool: the oldest go first.
   * Claimed requests are not among them: each is a device that signed in, whose retry must still get its reply.
   */
  const store = (next: PairRequest): Map<string, PairRequest> => {
    const updated = new Map(requests).set(next.id, next);
    if (holdsSlot(next) || next.status === "claimed") return updated;
    const closed = [...updated.values()]
      .filter((r) => !holdsSlot(r) && r.status !== "claimed" && poolOf(r) === poolOf(next))
      .sort((a, b) => a.expiresAt - b.expiresAt);
    const excess = new Set(closed.slice(0, Math.max(0, closed.length - limits.perListener)).map((r) => r.id));
    return excess.size === 0 ? updated : new Map([...updated].filter(([k]) => !excess.has(k)));
  };

  return {
    mintCode(kind, request) {
      prune();
      const code = newCode();
      const entry: CodeEntry = { kind, hash: hashCode(kind, code), expiresAt: now() + PAIR_TTL_MS, ...(request === undefined ? {} : { request }) };
      const sameKind = codes.filter((c) => c.kind === kind);
      const dropped = sameKind.length >= MAX_LIVE_CODES ? new Set(sameKind.slice(0, sameKind.length - MAX_LIVE_CODES + 1)) : new Set();
      codes = [...codes.filter((c) => !dropped.has(c)), entry];
      return { code: groupCode(code), expiresIn: Math.floor(PAIR_TTL_MS / 1000) };
    },

    useCode(kind, input, opts = {}) {
      prune();
      const normalized = normalizeCode(input);
      const candidate = hashCode(kind, normalized ?? "");
      const allowUnbound = opts.allowUnbound ?? true;
      // Compare against every live code without stopping early, so timing does not reveal which (if any) matched.
      let match: CodeEntry | undefined;
      let unboundHeld = false;
      for (const c of codes) {
        const equal = timingSafeEqual(c.hash, candidate) && c.kind === kind && normalized !== null;
        const usable = c.request === undefined ? allowUnbound : c.request === opts.request;
        if (equal && usable && match === undefined) match = c;
        if (equal && !usable && c.request === undefined) unboundHeld = true;
      }
      if (!match) return unboundHeld ? "unbound" : "miss";
      codes = codes.filter((c) => c !== match);
      return match.request === undefined && opts.request !== undefined ? "ok-unbound" : "ok";
    },

    liveCodes(kind) {
      prune();
      return codes.filter((c) => c.kind === kind).length;
    },

    start(device, challenge, origin) {
      prune();
      const pool = poolOf(origin);
      // A retry from the same client for the same device replaces its own earlier request, but only in the
      // same pool: every tunnel peer shares one client key, so a secretless tunnel start must never replace
      // PandaCode's codeless request for the same device (its poll would then get 410).
      const replaced = (r: PairRequest) => r.client === origin.client && r.device.id === device.id && poolOf(r) === pool;
      const kept = [...requests].filter(([, r]) => !replaced(r));
      // Only requests still holding a slot count: denied and failed ones free theirs at once, expired ones are pruned.
      const live = kept.map(([, r]) => r).filter(holdsSlot);
      // The tunnel has no per-client or per-network cap: every tunnel client is the same peer.
      if (origin.via !== "tunnel") {
        if (live.filter((r) => r.client === origin.client).length >= limits.perClient) return "client-full";
        const net = subnetKey(origin.client);
        if (live.filter((r) => subnetKey(r.client) === net).length >= limits.perSubnet) return "subnet-full";
      }
      const inPool = live.filter((r) => poolOf(r) === pool);
      const starter = starterOf({ ...origin, device });
      // Codeless: at most MAX_CODELESS_PER_KEY waiting per device key (the same PandaCode starting again for the same
      // device id replaced its own request above). Refused rather than replaced: keys are public once registered.
      if (origin.codeless && inPool.filter((r) => starterOf(r) === starter).length >= MAX_CODELESS_PER_KEY) return "client-full";
      const victim = inPool.length >= limits.perListener ? evictionVictim(inPool, starter) : undefined;
      if (inPool.length >= limits.perListener && !victim) return "full";
      const id = randomBytes(32).toString("base64url");
      const confirmation = origin.codeless ? newCode(CONFIRM_CHARS) : undefined;
      const request: PairRequest = {
        id, device, challenge, expiresAt: now() + PAIR_TTL_MS, status: "pending", failures: 0, sessionFailures: new Map(), hostGrant: false, ...origin,
        ...(confirmation === undefined ? {} : { confirmation }),
      };
      // An evicted request is simply gone: its page and polls answer "expired".
      requests = new Map([...kept.filter(([k]) => k !== victim?.id), [id, request]]);
      const expiresIn = Math.floor(PAIR_TTL_MS / 1000);
      return confirmation === undefined ? { requestId: id, expiresIn } : { requestId: id, expiresIn, confirmation: groupConfirmation(confirmation) };
    },

    get(id) {
      prune();
      return requests.get(id);
    },

    fail(id) {
      prune();
      const r = requests.get(id);
      if (!r || r.status !== "pending") return "gone";
      const failures = r.failures + 1;
      const status: PairStatus = failures >= MAX_CODE_FAILURES ? "failed" : "pending";
      requests = store({ ...r, failures, status });
      return status === "failed" ? "failed" : "retry";
    },

    failSession(id, session) {
      prune();
      const r = requests.get(id);
      if (!r || r.status !== "pending") return "gone";
      const count = (r.sessionFailures.get(session) ?? 0) + 1;
      const others = [...r.sessionFailures].filter(([k]) => k !== session);
      const kept = others.slice(Math.max(0, others.length - MAX_SESSIONS_PER_REQUEST + 1));
      requests = store({ ...r, sessionFailures: new Map([...kept, [session, count]]) });
      return count >= MAX_CODE_FAILURES ? "locked" : "retry";
    },

    sessionLocked(id, session) {
      prune();
      return (requests.get(id)?.sessionFailures.get(session) ?? 0) >= MAX_CODE_FAILURES;
    },

    setStatus(id, status, opts = {}) {
      prune();
      const r = requests.get(id);
      if (!r || r.status !== "pending") return false;
      requests = store({ ...r, status, hostGrant: status === "approved" && opts.hostGrant === true });
      return true;
    },

    confirmationMatches(id, input) {
      prune();
      const expected = requests.get(id)?.confirmation;
      const typed = normalizeConfirmation(input);
      const digest = (s: string) => createHmac("sha256", secret).update(`confirm:${s}`).digest();
      // Always one comparison, so timing says nothing about how close the input was.
      const equal = timingSafeEqual(digest(expected ?? "\0"), digest(typed ?? "\u0001"));
      return equal && expected !== undefined && typed !== null;
    },

    exchange(id, verifier) {
      prune();
      const r = requests.get(id);
      if (!r) return { kind: "gone", reason: "expired" };
      if (!verifierMatches(r, verifier)) return { kind: "bad-verifier" };
      // Only the verifier's holder learns why: PandaCode tells a deliberate deny from a timeout.
      if (r.status === "denied" || r.status === "failed" || r.status === "cancelled") return { kind: "gone", reason: r.status };
      if (r.status === "pending") return { kind: "pending" };
      // Claimed by an earlier call with this verifier: its reply again (still signing in: ask again shortly).
      if (r.status === "claimed") return r.reply ? { kind: "replay", reply: r.reply } : { kind: "pending" };
      // Claimed once: only this call signs the device in; a retry (its reply lost) gets the settled reply.
      requests = store({ ...r, status: "claimed" });
      return { kind: "ok", device: r.device, keyProven: r.keyProven, hostGrant: r.hostGrant, codeless: r.codeless, via: r.via, registeredHere: r.registeredHere === true };
    },

    settle(id, reply) {
      const r = requests.get(id);
      if (r?.status === "claimed" && r.reply === undefined) requests = store({ ...r, reply });
    },

    release(id, opts = {}) {
      const r = requests.get(id);
      if (r?.status !== "claimed" || r.reply !== undefined) return;
      // Past its own expiry (claimed in the grace window's reach) an approved request would be pruned at once:
      // the retry then gets 410, as it would for any request that ran out.
      requests = store({ ...r, status: "approved", ...(opts.registered || r.registeredHere ? { registeredHere: true } : {}) });
    },

    cancel(id, verifier) {
      prune();
      const r = requests.get(id);
      if (!r) return "gone";
      if (!verifierMatches(r, verifier)) return "bad-verifier";
      if (r.status !== "pending") return "gone";
      requests = store({ ...r, status: "cancelled" });
      return "ok";
    },

    pending() {
      prune();
      return [...requests.values()].filter((r) => r.status === "pending");
    },

    denyWhere(match) {
      prune();
      const ids = [...requests.values()].filter((r) => r.status === "pending" && match(r)).map((r) => r.id);
      for (const id of ids) {
        const r = requests.get(id);
        if (r) requests = store({ ...r, status: "denied" });
      }
      return ids.length;
    },

    dropApprovedWhere(match) {
      prune();
      const ids = [...requests.values()].filter((r) => r.status === "approved" && match(r)).map((r) => r.id);
      for (const id of ids) {
        const r = requests.get(id);
        if (r) requests = store({ ...r, status: "denied", hostGrant: false });
      }
      return ids.length;
    },
  };
}

/** Constant-time check that `verifier` is the one whose SHA-256 started `r`. */
function verifierMatches(r: PairRequest, verifier: string): boolean {
  const expected = Buffer.from(r.challenge);
  const got = Buffer.from(challengeOf(verifier));
  return got.length === expected.length && timingSafeEqual(got, expected);
}

/** Formats a digest as upper-case hex, first 16 bytes, groups of 4 (`AB12 CD34 …`). */
function formatFingerprint(digest: Buffer): string {
  const hex = digest.toString("hex").slice(0, 32).toUpperCase();
  return hex.match(/.{4}/g)?.join(" ") ?? hex;
}

/**
 * A short label of the relay id (GET /v1/relay `fingerprint`, kept under that name for compatibility):
 * SHA-256 of the id, formatted like a key fingerprint. The id is public, so this identifies the relay
 * but authenticates nothing: only TLS (https) or the SSH host key proves which server answers.
 */
export const relayFingerprint = (relayId: string): string => formatFingerprint(createHash("sha256").update(relayId, "utf8").digest());

/** SHA-256 of the raw 32-byte public key, first 16 bytes, upper-case hex in groups of 4 (`AB12 CD34 …`). */
export const keyFingerprint = (publicKeyBase64: string): string =>
  formatFingerprint(createHash("sha256").update(Buffer.from(publicKeyBase64, "base64")).digest());
