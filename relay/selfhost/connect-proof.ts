import { createHmac, randomBytes, timingSafeEqual } from "node:crypto";

/**
 * Challenge-response for the connect secret (`--secret-file`): the secret itself never crosses the tunnel.
 *
 *   1. The client asks for a nonce: `POST /v1/pair/nonce` (SSH tunnel only) -> `{nonce, expiresIn}`.
 *   2. It sends `POST /v1/pair/start {device, challenge, secretProof: {nonce, mac}}` with
 *        mac = base64url(HMAC-SHA256(key = connect secret (UTF-8), msg = "<CONNECT_PROOF_CONTEXT>|<nonce>|<challenge>"))
 *      where `challenge` is the PKCE challenge of that same request.
 *   3. The relay recomputes the MAC and compares in constant time. Each nonce works once, within NONCE_TTL_MS.
 *
 * Nonces are stateless: base64url(issued-at (8 bytes, ms, big-endian) | 16 random bytes | 16-byte tag), the tag an
 * HMAC under the relay's session secret. Issuing one stores nothing, so nobody can flood the relay's memory or push
 * PandaCode's nonce out; only nonces spent by a valid proof are remembered (until they expire), to refuse a replay.
 * Something that answers on the tunnel's local port in the relay's place learns a MAC bound to a nonce and challenge
 * it chose, never the secret.
 */

export const CONNECT_PROOF_CONTEXT = "pandaos-relay connect-secret v1";
/** How long a nonce may be used after it was issued. */
export const NONCE_TTL_MS = 60_000;
/** Spent nonces remembered at once; past this a valid proof is refused until some expire (fails closed). */
export const MAX_SPENT_NONCES = 4096;

const NONCE = /^[A-Za-z0-9_-]{54}$/;
const MAC = /^[A-Za-z0-9_-]{43}$/;
const TAG_INFO = "pandaos-relay connect-nonce v1";

/** The MAC a client sends for `nonce` and `challenge` (exported for tests and as the reference of the wire format). */
export function connectProofMac(connectSecret: string, nonce: string, challenge: string): string {
  return createHmac("sha256", Buffer.from(connectSecret, "utf8")).update(`${CONNECT_PROOF_CONTEXT}|${nonce}|${challenge}`).digest("base64url");
}

/** Why a proof was refused: `malformed` (not a proof at all), `stale` (unknown, expired or spent nonce), `mismatch` (wrong MAC). */
export type ConnectProofResult = "ok" | "malformed" | "stale" | "mismatch";

export interface ConnectNonces {
  issue(): { nonce: string; expiresIn: number };
  /** Checks `proof` (`{nonce, mac}`) against `connectSecret` and `challenge`; on `ok` the nonce is spent. */
  verify(connectSecret: string, challenge: string, proof: unknown): ConnectProofResult;
}

export function createConnectNonces(sessionSecret: string, now: () => number): ConnectNonces {
  let spent = new Map<string, number>();
  const tagOf = (head: Buffer) => createHmac("sha256", sessionSecret).update(TAG_INFO).update(head).digest().subarray(0, 16);
  const prune = () => {
    const t = now();
    if ([...spent.values()].some((expiresAt) => expiresAt <= t)) spent = new Map([...spent].filter(([, expiresAt]) => expiresAt > t));
  };
  /** The nonce's expiry when it is one this relay issued and still live, else null. */
  const liveUntil = (nonce: string): number | null => {
    const raw = Buffer.from(nonce, "base64url");
    if (raw.length !== 40) return null;
    const head = raw.subarray(0, 24);
    if (!timingSafeEqual(tagOf(head), raw.subarray(24))) return null;
    const issuedAt = Number(raw.readBigUInt64BE(0));
    const t = now();
    // A nonce from the future (a clock step back) is refused too.
    return issuedAt <= t && t < issuedAt + NONCE_TTL_MS ? issuedAt + NONCE_TTL_MS : null;
  };
  return {
    issue() {
      const head = Buffer.alloc(24);
      head.writeBigUInt64BE(BigInt(Math.max(0, Math.floor(now()))), 0);
      randomBytes(16).copy(head, 8);
      return { nonce: Buffer.concat([head, tagOf(head)]).toString("base64url"), expiresIn: Math.floor(NONCE_TTL_MS / 1000) };
    },
    verify(connectSecret, challenge, proof) {
      if (typeof proof !== "object" || proof === null || Array.isArray(proof)) return "malformed";
      const { nonce, mac } = proof as { nonce?: unknown; mac?: unknown };
      if (typeof nonce !== "string" || !NONCE.test(nonce) || typeof mac !== "string" || !MAC.test(mac)) return "malformed";
      if (connectSecret.length === 0) return "mismatch";
      prune();
      const expiresAt = liveUntil(nonce);
      if (expiresAt === null || spent.has(nonce)) return "stale";
      const expected = Buffer.from(connectProofMac(connectSecret, nonce, challenge));
      if (!timingSafeEqual(expected, Buffer.from(mac))) return "mismatch";
      if (spent.size >= MAX_SPENT_NONCES) return "stale";
      spent = new Map(spent).set(nonce, expiresAt);
      return "ok";
    },
  };
}
