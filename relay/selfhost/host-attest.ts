import type { IncomingMessage, ServerResponse } from "node:http";
import { MAX_AUTH_BODY_BYTES } from "./config.ts";
import { isJsonContentType, readJson, sendError, sendJson } from "./http.ts";
import type { ProofKey } from "./proof.ts";

/**
 * The server's own PandaCode host checks it is talking to this relay before it applies any `hostGrant`
 * offer (src-tauri/src/remote/grants/offers.rs). It connects over the host socket (`--host-socket`,
 * PandaOS: /run/panda-relay/host.sock, mode 0660, the host's group) and asks:
 *
 *   POST /v1/relay/attest  (Bearer: the host's device token)  {"nonce": "<43 base64url chars: 32 fresh random bytes>"}
 *   -> 200 {"proof": "<43 base64url chars>"}
 *
 * where proof = base64url(HKDF-SHA256(ikm = DH(relay proof key, device public key), salt = none,
 * info = "<PROOF_CONTEXT>|<relayId>|<deviceId>|host-attest:<nonce>", 32 bytes)): proof.ts's device proof with the
 * roles swapped. The host computes the same from its own private key and the `proofKey` it recorded at
 * enrollment; only the holder of the relay's private key (derived from the session secret in state.json) can
 * answer, so something that took the relay's TCP port while it was down cannot pass as it.
 *
 * Served on the host socket only (404 elsewhere): it is the only listener whose answer the host trusts.
 */

export const ATTEST_PATH = "/v1/relay/attest";
export const attestBinding = (nonce: string): string => `host-attest:${nonce}`;
const NONCE = /^[A-Za-z0-9_-]{43}$/;

export interface AttestContext {
  readonly proof: ProofKey;
  /** The registered device's public key, or undefined once it is gone. */
  publicKeyOf(device: string): string | undefined;
}

/** Answers an authenticated attest request from `device`. */
export async function attest(ctx: AttestContext, device: string, req: IncomingMessage, res: ServerResponse): Promise<void> {
  if (!isJsonContentType(req)) return sendError(res, 415, "Content-Type must be application/json");
  const read = await readJson(req, MAX_AUTH_BODY_BYTES);
  if (read === "too-large") return sendError(res, 413, "request too large", { connection: "close" });
  const body = read === "invalid" ? null : read.value;
  const nonce = typeof body === "object" && body !== null ? (body as { nonce?: unknown }).nonce : undefined;
  if (typeof nonce !== "string" || !NONCE.test(nonce)) return sendError(res, 400, "nonce must be 32 random bytes, base64url");
  const publicKey = ctx.publicKeyOf(device);
  if (publicKey === undefined) return sendError(res, 401, "device is not registered");
  const proof = ctx.proof.answer({ id: device, publicKey }, attestBinding(nonce));
  if (proof === null) return sendError(res, 400, "this device's key cannot be attested");
  return sendJson(res, 200, { proof });
}
