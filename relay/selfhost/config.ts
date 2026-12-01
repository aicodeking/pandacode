/** Constants for the self-hosted relay. Wire limits shared with the Worker live in ../src/limits.ts. */

import { MAX_FRAME_BYTES } from "../src/limits.ts";

export const SELFHOST_VERSION = "1.0.0";
export const RELAY_KIND = "pandaos-relay";

export const DEFAULT_LISTEN_HOST = "127.0.0.1";
export const DEFAULT_PORT = 8790;
export const STATE_FILE = "state.json";
export const ADMIN_SOCKET_FILE = "admin.sock";
/** Tunnel and proxy sockets: owner + group read/write. The id and secret files: owner write, group read. */
export const SHARED_SOCKET_MODE = 0o660;
export const ID_FILE_MODE = 0o640;
export const SECRET_FILE_MODE = 0o640;

/** Pairing requests and one-time codes live this long. */
export const PAIR_TTL_MS = 10 * 60_000;
/**
 * A claimed request (`POST /v1/auth/pair` signed its device in) stays this long past its expiry, so a retry
 * whose 200 was lost just before the request expired still gets the same reply (pairing.ts `exchange`) instead
 * of 410 with the device registered. PandaCode polls that long past `expiresIn` too (src-tauri auth.rs `PAIR_CLAIM_GRACE`).
 */
export const PAIR_CLAIM_GRACE_MS = 2 * 60_000;
/**
 * Pending pairing requests per pool and per client key within a listener (`clientKey`: listener +
 * address, IPv6 by /64). tcp, tunnel and proxy each have their own pool, so nobody on one listener can
 * fill another's; tunnel requests started with the connect secret get a pool of their own, since any
 * local user of the client machine can reach the tunnel's TCP forward. The tunnel has no per-client
 * cap (every tunnel client is the same peer). Denied and failed requests free their slot at once.
 */
export const MAX_PENDING_PER_LISTENER = 20;
export const MAX_PENDING_PER_CLIENT = 3;
/**
 * Codeless requests (tunnel + connect secret) waiting per device key. Every tunnel peer shares one address, so
 * the codeless pool counts its starters by the device key they ask to pair instead: one secret holder cannot
 * fill the pool with a single key, and when the pool is full a start evicts the oldest request of the key
 * holding the most (more than the starter's), so a flood of keys never locks a fresh one out (pairing.ts `start`).
 */
export const MAX_CODELESS_PER_KEY = 1;
/**
 * Pending requests per network within a listener: an IPv6 /48 or an IPv4 /24 (`subnetKey`). One site
 * usually holds a whole /48 (65,536 /64 client keys), and a few neighbouring IPv4 addresses are cheap, so
 * the per-client cap alone would let one network fill a pool. When a pool is full anyway (many networks),
 * a start from a network holding fewer requests evicts the oldest pending request of the network holding
 * the most (`pairing.ts` `evictionVictim`), so a flood can never lock a fresh client out for PAIR_TTL_MS.
 */
export const MAX_PENDING_PER_SUBNET = 6;
/**
 * Wrong codes allowed per pairing request (then that request is dead) and per client address on
 * `POST /v1/auth/code` (then that address is refused for CODE_FAILURE_WINDOW_MS). Codes themselves are never burned by misses.
 */
export const MAX_CODE_FAILURES = 5;
export const CODE_FAILURE_WINDOW_MS = PAIR_TTL_MS;
/**
 * On a codeless (SSH) request, wrong answers count per approval-page session (its CSRF cookie nonce), not per
 * request: someone who learns the request id (it is in the page URL) can lock only their own page sessions, never
 * end the request for the person approving it. MAX_CODE_FAILURES wrong answers lock a session; a new one takes a
 * page load, which spends the `tunnel-page` lane's auth budget (pair-routes.ts), so guesses stay bounded by that
 * budget: at the defaults 10 sessions a minute, 5 answers each, 500 per 10-minute request against 2^30 confirmations.
 * At most MAX_SESSIONS_PER_REQUEST sessions are remembered per request (the oldest go first).
 */
export const MAX_SESSIONS_PER_REQUEST = 256;
/** Outstanding codes per kind; minting more drops the oldest. */
export const MAX_LIVE_CODES = 20;
/** Crockford base32 (no I, L, O, U): 5 bits per character, 10 characters = 50 bits. */
export const CODE_ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
export const CODE_CHARS = 10;
export const CODE_GROUP = 5;
/**
 * The confirmation a codeless (SSH) request's page asks for: CONFIRM_CHARS characters of CODE_ALPHABET (30 bits),
 * shown as `ABC-DEF`. `POST /v1/pair/start` returns it to the starter only, so only the PandaCode dialog shows it;
 * MAX_CODE_FAILURES wrong ones lock that page session (MAX_SESSIONS_PER_REQUEST), never the request.
 */
export const CONFIRM_CHARS = 6;
export const CONFIRM_GROUP = 3;
/**
 * How long the server's own host may still apply the Control grant an SSH approval bound to a device
 * (`hostGrant` in GET /v1/devices and presence). The host applies an offer once, and only to a device it has
 * not approved yet under that key; after this the device waits for a grant on the server as usual.
 */
export const GRANT_OFFER_TTL_MS = 60 * 60_000;

/**
 * Per-recipient backpressure cap (hub.ts `hasRoom`): a forwarded frame is not queued on a socket that already holds
 * this many unsent bytes; the sender gets `undeliverable` with reason "rate" instead. 16 full-size frames
 * (MAX_FRAME_BYTES, 256 KiB), so with MAX_DEVICES sockets the relay buffers at most ~40 MiB of forwards.
 */
export const MAX_RECIPIENT_BUFFERED_BYTES = 16 * MAX_FRAME_BYTES;

/**
 * Per-client-key and global windows. Every listener (and connect-secret tunnel traffic) has its own
 * global bucket. `poll` covers `POST /v1/auth/pair`, which PandaCode calls every ~2 s.
 */
export interface RateLimitSpec { perIp: number; global: number; windowMs: number }
/**
 * `account` budgets authenticated calls (HTTP routes and WebSocket upgrades). Every device of the one
 * self-hosted account shares it, so it is spent per device; `perAccount` is only a much larger backstop,
 * so one busy device (or an agent task using the host token) never 429s the others.
 */
export interface RateLimits {
  auth: RateLimitSpec;
  poll: RateLimitSpec;
  account: { perDevice: number; perAccount: number; windowMs: number };
}
export const DEFAULT_RATE_LIMITS: RateLimits = {
  auth: { perIp: 10, global: 300, windowMs: 60_000 },
  poll: { perIp: 90, global: 900, windowMs: 60_000 },
  account: { perDevice: 120, perAccount: 1_200, windowMs: 60_000 },
};
/** A /48 (IPv6) gets this many times the per-client-key budget, shared by all its /64s. */
export const SUBNET_48_FACTOR = 4;
/** Distinct keys a limiter tracks before it refuses new ones (memory bound). */
export const MAX_LIMITER_KEYS = 10_000;

/** Request bodies for the pairing and auth routes (bytes). */
export const MAX_AUTH_BODY_BYTES = 16 * 1024;
export const MAX_FORM_BODY_BYTES = 4 * 1024;
/** How often stale sockets are swept, besides the lazy checks the Worker also does. */
export const REAP_INTERVAL_MS = 15_000;
/** Suggested poll interval returned as Retry-After on 428. */
export const POLL_RETRY_SECONDS = 2;
/** The ws library's own cap; frames over MAX_FRAME_BYTES still get the Worker's "frame too large" error. */
export const MAX_WS_PAYLOAD_BYTES = 1024 * 1024;
export const HTTP_REQUEST_TIMEOUT_MS = 30_000;
