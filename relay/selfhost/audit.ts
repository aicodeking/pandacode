import { createHash } from "node:crypto";

/**
 * The relay's audit log: one structured line per security-relevant event, on stdout (the journal under
 * systemd), so an admin can see who paired, approved, granted Control, signed in, was revoked or rotated
 * the connect secret. A line is `audit {"event":…,…}` (JSON, so a device name can never break it apart).
 *
 * Never logged: tokens, the session or connect secret, pairing codes, confirmations, PKCE verifiers or
 * challenges, CSRF tokens, and pairing request ids (the id is what the approval page URL carries): a
 * request is named by `request`, a short SHA-256 label of its id that matches across its events only.
 */
export type AuditEvent =
  | "pair.started"
  | "pair.approved"
  | "pair.approved-grant-control"
  | "pair.denied"
  | "pair.withdrawn"
  | "pair.failed"
  | "pair.wrong-answer"
  | "pair.cancelled"
  | "device.registered"
  | "device.re-registered"
  | "device.revoked"
  | "account.deleted"
  | "host.signed-in"
  | "connect-secret.rotated";

/** What an event may say. Every field is public: ids, key fingerprints, listener names, counts. */
export interface AuditFields {
  /** The device id (a UUID; public, GET /v1/devices lists it). */
  readonly device?: string;
  /** `keyFingerprint` of the device's public key (`AB12 CD34 …`). */
  readonly fingerprint?: string;
  /** The listener the event came in on: tcp, tunnel, proxy, host, or admin (the admin socket). */
  readonly listener?: string;
  /** Whether the pairing request was codeless (started on the tunnel with the connect secret). */
  readonly codeless?: boolean;
  /** The grant the event binds: "control" (root's admin `approve --grant control`; the page never grants) or "none". */
  readonly grant?: "control" | "none";
  /** `requestLabel` of the pairing request. */
  readonly request?: string;
  /** Who acted, when not the listener's peer: admin, device (sign-out), page, app. */
  readonly by?: string;
  /** A short reason: "wrong-confirmation", "wrong-code", "too-many-wrong", "session-locked", … */
  readonly reason?: string;
  /** Counts (rotation: requests denied and approvals dropped). */
  readonly deniedRequests?: number;
  readonly droppedApproved?: number;
  readonly clearedOffers?: number;
}

export type AuditLog = (event: AuditEvent, fields: AuditFields) => void;

/** A label of a pairing request id for the log: the first 12 hex characters of SHA-256(id). Reveals nothing about the id. */
export const requestLabel = (requestId: string): string => createHash("sha256").update(`request:${requestId}`).digest("hex").slice(0, 12);

/** The line `consoleAudit` writes. */
export const auditLine = (event: AuditEvent, fields: AuditFields): string => `audit ${JSON.stringify({ event, ...fields })}`;

/** The default sink: stdout, which systemd keeps in the journal. */
export const consoleAudit: AuditLog = (event, fields) => console.log(auditLine(event, fields));
