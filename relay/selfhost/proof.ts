import { createPrivateKey, createPublicKey, diffieHellman, hkdfSync, type KeyObject, timingSafeEqual } from "node:crypto";
import type { DeviceInput } from "../src/validate.ts";

/**
 * Proof that a sign-in comes from the holder of a device's X25519 private key, so a device id that is
 * already registered (its id and public key are public via GET /v1/devices) cannot be signed in again by
 * anyone else through the code or pairing routes.
 *
 * The relay has a static X25519 key derived from its session secret; GET /v1/relay publishes the public
 * half as `proofKey`. The client computes the shared secret DH(device private key, proofKey) and sends
 *
 *   proof = base64url(HKDF-SHA256(ikm = shared, salt = none, info = "<PROOF_CONTEXT>|<relayId>|<deviceId>|<binding>", 32 bytes))
 *
 * where `binding` ties the proof to one request: `pair:<challenge>` for `POST /v1/pair/start` (the PKCE
 * challenge, fresh per request), `code:<code>` for `POST /v1/auth/code` (the code as sent) and `sign-in-host`
 * for the admin socket's `sign-in-host` of an already-registered id other than the recorded host. The relay
 * computes DH(its private key, device public key) and compares. Only the device key's holder (or the
 * relay) can compute it; a proof made for another relay's key is useless here.
 */

export const PROOF_CONTEXT = "pandaos-relay device-proof v1";
const KEY_INFO = "pandaos-relay device-proof key v1";
const PROOF = /^[A-Za-z0-9_-]{43}$/;
/** DER prefixes that wrap a raw 32-byte X25519 key (RFC 8410). */
const PKCS8_PREFIX = Buffer.from("302e020100300506032b656e04220420", "hex");
const SPKI_PREFIX = Buffer.from("302a300506032b656e032100", "hex");

export const proofBindingPair = (challenge: string): string => `pair:${challenge}`;
export const proofBindingCode = (code: string): string => `code:${code}`;
/**
 * The admin socket's `sign-in-host` (`proof` in its device JSON): only root or the relay's user reach that
 * socket, so there is no per-request challenge; the proof still shows the key's holder asked for it.
 */
export const PROOF_BINDING_SIGN_IN_HOST = "sign-in-host";

export interface ProofKey {
  /** The relay's X25519 public key, standard base64 (GET /v1/relay `proofKey`). */
  readonly publicKey: string;
  /** Whether `proof` shows `device`'s private key signed off on `binding` here. */
  verify(device: DeviceInput, binding: string, proof: unknown): boolean;
  /**
   * The relay's side of the same computation, for `device` (its id and public key) and `binding`: what the
   * host socket's `POST /v1/relay/attest` answers (host-attest.ts). Null for an unusable device key.
   */
  answer(device: Pick<DeviceInput, "id" | "publicKey">, binding: string): string | null;
}

export const x25519PublicKey = (raw: Buffer): KeyObject =>
  createPublicKey({ key: Buffer.concat([SPKI_PREFIX, raw]), format: "der", type: "spki" });
export const x25519PrivateKey = (raw: Buffer): KeyObject =>
  createPrivateKey({ key: Buffer.concat([PKCS8_PREFIX, raw]), format: "der", type: "pkcs8" });

/** The proof a device computes (exported for tests and for documentation of the wire format). */
export function computeProof(privateKey: KeyObject, peerPublicKey: KeyObject, relayId: string, deviceId: string, binding: string): string | null {
  const shared = diffieHellman({ privateKey, publicKey: peerPublicKey });
  // An all-zero shared secret means a small-order public key: no proof can rest on it.
  if (shared.every((b) => b === 0)) return null;
  const info = `${PROOF_CONTEXT}|${relayId}|${deviceId}|${binding}`;
  return Buffer.from(hkdfSync("sha256", shared, Buffer.alloc(0), info, 32)).toString("base64url");
}

export function createProofKey(sessionSecret: string, relayId: string): ProofKey {
  const raw = Buffer.from(hkdfSync("sha256", Buffer.from(sessionSecret, "utf8"), Buffer.alloc(0), KEY_INFO, 32));
  const privateKey = x25519PrivateKey(raw);
  const der = createPublicKey(privateKey).export({ format: "der", type: "spki" });
  const publicKey = Buffer.from(der.subarray(der.length - 32)).toString("base64");
  const answer = (device: Pick<DeviceInput, "id" | "publicKey">, binding: string): string | null => {
    try {
      return computeProof(privateKey, x25519PublicKey(Buffer.from(device.publicKey, "base64")), relayId, device.id, binding);
    } catch {
      return null;
    }
  };
  return {
    publicKey,
    verify(device, binding, proof) {
      if (typeof proof !== "string" || !PROOF.test(proof)) return false;
      const expected = answer(device, binding);
      if (expected === null) return false;
      return timingSafeEqual(Buffer.from(expected), Buffer.from(proof));
    },
    answer,
  };
}
