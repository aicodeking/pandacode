import { createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import type { IncomingMessage, ServerResponse } from "node:http";
import { parseDevice } from "../src/validate.ts";
import { CODE_FAILURE_WINDOW_MS, MAX_AUTH_BODY_BYTES, MAX_FORM_BODY_BYTES, PAIR_TTL_MS, POLL_RETRY_SECONDS } from "./config.ts";
import type { Hub } from "./hub.ts";
import {
  clientIp, clientKey, isJsonContentType, isLoopback, type ListenerKind, parseCookies, readJson, readText, requestProto, sendError, sendHtml, sendJson,
} from "./http.ts";
import type { ClientBudgets } from "./limiter.ts";
import { type ApprovedVia, PAGE_CSP, approvalPage, approveCommand, approvedPage, cancelledPage, deniedPage, failedPage, goneRequestPage, lockedPage, messagePage } from "./page.ts";
import { type AuditFields, type AuditLog, requestLabel } from "./audit.ts";
import { type ExchangeResult, type GoneReason, type PairReply, type PairRequest, type Pairing, challengeOf, isChallenge, isRequestId, isVerifier, keyFingerprint } from "./pairing.ts";
import { type ConnectNonces } from "./connect-proof.ts";
import { type ProofKey, proofBindingCode, proofBindingPair } from "./proof.ts";

/**
 * Routes that sign a device in without a relay token: browser pairing, polling, headless host codes.
 * Each takes the listener the request came in on (`via`). A request is approved without a pairing code
 * only when it was started on the SSH tunnel socket with a proof of the relay's connect secret (`--secret-file`,
 * readable only by the connect group over SSH; connect-proof.ts) and is approved on the tunnel page. Reaching the tunnel
 * socket alone is not enough: a client keeps a local TCP forward to it while the browser approves, and
 * any local user of that machine can reach that port.
 *
 * Rate limits run per `Lane`: each listener has its own budgets (global bucket and key tables). On the tunnel,
 * only requests that prove they come from the connect-secret holder get the `tunnel-secret` lane: a `pair/start`
 * with the secret, a poll or cancel naming a live codeless request together with its PKCE verifier, or an
 * approval form carrying that request's confirmation. Knowing a request id is not such a proof (it is in the
 * page URL), so traffic that only names one (the approval page, a form with a wrong confirmation) spends the
 * `tunnel-page` lane instead: it can neither starve PandaCode's polls nor be starved by secretless traffic.
 * Every tunnel peer shares one address, so the `tunnel-page` lane counts per request id (`laneKey`): one local
 * user reloading their own request's page cannot 429 another request's page.
 *
 * No approval page grants anything on the server's own host: whoever can read the connect secret (any process of a
 * connect user) can start a codeless request and knows its confirmation, so a host grant takes root on the server
 * (admin.ts `approve --grant control`, or `panda-connect grant`). The codeless page prints that command.
 */

/** Whose budgets a request spends. */
export type Lane = ListenerKind | "tunnel-secret" | "tunnel-page";
export const LANES: readonly Lane[] = ["tcp", "tunnel", "proxy", "tunnel-secret", "tunnel-page"];

export interface PairContext {
  readonly hub: Hub;
  readonly pairing: Pairing;
  readonly name: string;
  readonly secret: string;
  readonly tls: boolean;
  /** GET /v1/relay `fingerprint`: a label of the public relay id, shown on the approval page. Authenticates nothing. */
  readonly relayFingerprint: string;
  /**
   * The connect secret (`--secret-file`) a tunnel `POST /v1/pair/start` proves it holds to be codeless. Read on
   * every request: `rotate-connect-secret` replaces it while the relay runs.
   */
  readonly connectSecret: () => string;
  /** Issues and checks the nonces of that proof (connect-proof.ts): the secret itself never crosses the tunnel. */
  readonly connectNonces: ConnectNonces;
  /** Per-client-key + global limiters and wrong-code counters, one set per lane. */
  readonly budgets: Readonly<Record<Lane, ClientBudgets>>;
  /** Checks proofs of a device's private key (proof.ts): what lets an already registered id sign in again here. */
  readonly proof: ProofKey;
  /** Registers the device and returns the `{ token, account }` reply, or an error; `context` goes into its audit line. */
  readonly signIn: (device: Parameters<Hub["register"]>[0], context?: AuditFields) => Promise<{ status: number; body: unknown }>;
  /** The audit log (audit.ts): one line per pairing event, never a secret. */
  readonly audit: AuditLog;
}

/** What every audit line about pairing request `r` says (never the request id itself). */
const aboutRequest = (r: PairRequest): AuditFields => ({
  device: r.device.id, fingerprint: keyFingerprint(r.device.publicKey), codeless: r.codeless, request: requestLabel(r.id),
});

const CSRF_COOKIE = "pandaos_pair";
const PAGE_HEADERS = {
  "content-security-policy": PAGE_CSP,
  "x-frame-options": "DENY",
  "referrer-policy": "same-origin",
  "cross-origin-opener-policy": "same-origin",
  "cross-origin-resource-policy": "same-origin",
};

type Body = Record<string, unknown>;

async function jsonBody(req: IncomingMessage, res: ServerResponse): Promise<Body | null> {
  if (!isJsonContentType(req)) {
    req.resume();
    sendError(res, 415, "Content-Type must be application/json");
    return null;
  }
  const read = await readJson(req, MAX_AUTH_BODY_BYTES);
  if (read === "too-large") {
    sendError(res, 413, "request too large", { connection: "close" });
    return null;
  }
  const v = read === "invalid" ? null : read.value;
  if (typeof v !== "object" || v === null || Array.isArray(v)) {
    sendError(res, 400, "body must be a JSON object");
    return null;
  }
  return v as Body;
}

/**
 * The 409 for a code or pairing sign-in of a device id that is already registered, without a proof of
 * its private key: the id and public key are public (GET /v1/devices), so they prove nothing. PandaCode
 * (auth.rs) matches the `device is already registered` prefix.
 */
export const alreadyRegisteredError = (id: string): string =>
  `device is already registered; to connect it again, revoke it first on the server: sudo panda-connect revoke ${id}`;

/** Whether `device` may sign in here: a new id always may, a registered one only with `keyProven`. */
const reRegisterAllowed = (ctx: PairContext, device: { id: string }, keyProven: boolean): boolean =>
  keyProven || !ctx.hub.isRegistered(device.id);

/** A live codeless request started on the tunnel: only the connect-secret holder knows its id. */
function codelessRequest(ctx: PairContext, requestId: unknown) {
  const r = isRequestId(requestId) ? ctx.pairing.get(requestId) : undefined;
  return r && r.codeless && r.via === "tunnel" ? r : undefined;
}

/** The tunnel-secret lane for tunnel traffic that proves the connect-secret holder; the listener's own lane otherwise. */
const laneFor = (via: ListenerKind, proven: boolean): Lane => (via === "tunnel" && proven ? "tunnel-secret" : via);

/** The approval page's lane: `tunnel-page` for a live codeless request's page on the tunnel (the id alone proves nothing). */
const pageLane = (ctx: PairContext, via: ListenerKind, requestId: unknown): Lane =>
  via === "tunnel" && codelessRequest(ctx, requestId) !== undefined ? "tunnel-page" : via;

/**
 * The budget key of `lane`: the client key, except on `tunnel-page`, where every caller is the same tunnel peer: there
 * it is that key plus the request id, so each codeless request's page has its own budget (server.ts sizes the lane's
 * global bucket for a full codeless pool of them).
 */
export const laneKey = (lane: Lane, client: string, requestId: string): string => (lane === "tunnel-page" ? `${client}#${requestId}` : client);

/**
 * POST /v1/pair/nonce -> {nonce, expiresIn}: a single-use nonce for the connect-secret proof (connect-proof.ts).
 * Only on the SSH tunnel, the one place a proof means anything. Stateless and cheap, so not rate limited (like
 * GET /v1/relay): a flood can neither fill memory nor push PandaCode's nonce out.
 */
export function pairNonce(ctx: PairContext, via: ListenerKind, req: IncomingMessage, res: ServerResponse): void {
  req.resume();
  if (via !== "tunnel") return sendError(res, 404, "connect nonces are only issued on the SSH tunnel");
  sendJson(res, 200, ctx.connectNonces.issue(), { "cache-control": "no-store" });
}

/** The 400 for a tunnel `pair/start` that still sends the connect secret itself (PandaCode before challenge-response). */
export const PLAIN_SECRET_ERROR = "the relay connect secret is never sent as-is: send secretProof (POST /v1/pair/nonce first); update PandaCode";
/** The 403s of a tunnel `pair/start` whose `secretProof` does not hold. PandaCode (auth.rs) retries a stale one once. */
export const SECRET_MISMATCH_ERROR = "the relay connect secret does not match";
export const STALE_NONCE_ERROR = "the connect nonce expired or was already used; ask for a new one";

/**
 * POST /v1/pair/start {device, challenge, secretProof?: {nonce, mac}} -> {requestId, expiresIn, codeless}.
 * `secretProof` shows the connect secret without sending it (connect-proof.ts): on the tunnel socket a valid one
 * makes the request codeless, a wrong or stale one is refused (403); elsewhere it is ignored and the request needs a code.
 */
export async function pairStart(ctx: PairContext, via: ListenerKind, req: IncomingMessage, res: ServerResponse): Promise<void> {
  const client = clientKey(req, via);
  const tooMany = () => sendError(res, 429, "too many pairing attempts");
  // Off the tunnel the lane is known up front; on it, the (capped) body decides it.
  if (via !== "tunnel" && !ctx.budgets[via].auth(client)) return tooMany();
  const body = await jsonBody(req, res);
  if (!body) return;
  const presented = body.secretProof !== undefined && body.secretProof !== null;
  const proof = via === "tunnel" && presented && isChallenge(body.challenge)
    ? ctx.connectNonces.verify(ctx.connectSecret(), body.challenge, body.secretProof)
    : "mismatch";
  const codeless = via === "tunnel" && presented && proof === "ok";
  if (via === "tunnel" && !ctx.budgets[laneFor(via, codeless)].auth(client)) return tooMany();
  if (via === "tunnel" && body.secret !== undefined && body.secret !== null) return sendError(res, 400, PLAIN_SECRET_ERROR);
  const device = parseDevice(body.device);
  if (typeof device === "string") return sendError(res, 400, device);
  if (!isChallenge(body.challenge)) return sendError(res, 400, "challenge must be base64url(SHA-256(verifier))");
  if (via === "tunnel" && presented && !codeless) return sendError(res, 403, proof === "stale" ? STALE_NONCE_ERROR : SECRET_MISMATCH_ERROR);
  const check = ctx.hub.canRegister(device);
  if (!check.ok) return sendError(res, check.status, check.error);
  const keyProven = body.proof !== undefined && ctx.proof.verify(device, proofBindingPair(body.challenge), body.proof);
  if (!reRegisterAllowed(ctx, device, keyProven)) return sendError(res, 409, alreadyRegisteredError(device.id));
  const from = via === "tunnel" ? "SSH tunnel" : clientIp(req, via);
  const started = ctx.pairing.start(device, body.challenge, { from, via, client, codeless, keyProven });
  if (started === "full") return sendError(res, 429, "too many pending pairing requests");
  if (started === "client-full") {
    return sendError(res, 429, codeless ? "a pairing request for this device key is already waiting" : "too many pending pairing requests from this address");
  }
  if (started === "subnet-full") return sendError(res, 429, "too many pending pairing requests from this network");
  ctx.audit("pair.started", {
    device: device.id, fingerprint: keyFingerprint(device.publicKey), listener: via, codeless, request: requestLabel(started.requestId),
  });
  sendJson(res, 200, { ...started, codeless, connectPath: `/connect?request=${started.requestId}` });
}

/**
 * POST /v1/pair/cancel {requestId, verifier}: PandaCode withdraws its own pending request (the verifier
 * proves it started it), so the approval page then says it was cancelled instead of approving it.
 * 200 cancelled, 410 unknown/expired/no longer pending, 403 bad verifier. Same budgets as polling.
 */
export async function pairCancel(ctx: PairContext, via: ListenerKind, req: IncomingMessage, res: ServerResponse): Promise<void> {
  const key = clientKey(req, via);
  const tooMany = () => sendError(res, 429, "too many requests");
  if (via !== "tunnel" && !ctx.budgets[via].poll(key)) return tooMany();
  const body = await jsonBody(req, res);
  if (!body) return;
  if (via === "tunnel" && !ctx.budgets[laneFor(via, ownsCodeless(ctx, body))].poll(key)) return tooMany();
  if (!isRequestId(body.requestId) || !isVerifier(body.verifier)) return sendError(res, 400, "requestId and verifier are required");
  const out = ctx.pairing.cancel(body.requestId, body.verifier);
  if (out === "bad-verifier") return sendError(res, 403, "verifier does not match");
  if (out === "gone") return sendError(res, 410, "pairing request expired or is no longer pending");
  const r = ctx.pairing.get(body.requestId);
  if (r) ctx.audit("pair.cancelled", { ...aboutRequest(r), listener: via, by: "app" });
  sendJson(res, 200, { ok: true });
}

/** Whether a tunnel body names a live codeless request together with the verifier that started it. */
function ownsCodeless(ctx: PairContext, body: Body): boolean {
  const r = codelessRequest(ctx, body.requestId);
  return r !== undefined && isVerifier(body.verifier) && challengeOf(body.verifier) === r.challenge;
}

/** The 410 `error` of `POST /v1/auth/pair`, per reason. PandaCode (auth.rs `pair_poll`) matches the denied one exactly. */
const GONE_ERRORS: Readonly<Record<GoneReason, string>> = {
  expired: "pairing request expired",
  denied: "pairing request was denied",
  failed: "pairing request was stopped after too many wrong codes",
  cancelled: "pairing request was cancelled",
};

/**
 * POST /v1/auth/pair {requestId, verifier}: 428 pending, 410 expired/denied/failed/cancelled (GONE_ERRORS), 403 bad
 * verifier, 200 signed in: `{token, account}`, plus `host: {id, name}` (the server's own PandaCode host, when one is
 * enrolled here) and `hostGrant`: `"control"` when root's approval bound a Control grant on it (admin.ts `approve`,
 * `Hub.offerHostGrant`), else null.
 * Idempotent for the verifier's holder: a retry after the reply was lost gets the same reply (same token) until the
 * request expires (pairing.ts `exchange`); the device is signed in, and any grant offered, only once.
 */
export async function authPair(ctx: PairContext, via: ListenerKind, req: IncomingMessage, res: ServerResponse): Promise<void> {
  const key = clientKey(req, via);
  const tooMany = () => sendError(res, 429, "too many requests", { "retry-after": String(POLL_RETRY_SECONDS * 5) });
  if (via !== "tunnel" && !ctx.budgets[via].poll(key)) return tooMany();
  const body = await jsonBody(req, res);
  if (!body) return;
  if (via === "tunnel" && !ctx.budgets[laneFor(via, ownsCodeless(ctx, body))].poll(key)) return tooMany();
  if (!isRequestId(body.requestId) || !isVerifier(body.verifier)) return sendError(res, 400, "requestId and verifier are required");
  const result = ctx.pairing.exchange(body.requestId, body.verifier);
  if (result.kind === "gone") return sendError(res, 410, GONE_ERRORS[result.reason]);
  if (result.kind === "bad-verifier") return sendError(res, 403, "verifier does not match");
  if (result.kind === "pending") return sendError(res, 428, "waiting for approval", { "retry-after": String(POLL_RETRY_SECONDS) });
  // A retry of a claimed request (its first reply was lost on the way back): the very same reply, same token.
  if (result.kind === "replay") return sendJson(res, result.reply.status, result.reply.body);
  let reply: PairReply;
  const wasRegistered = ctx.hub.isRegistered(result.device.id);
  try {
    reply = await claimReply(ctx, via, result);
  } catch (error) {
    // Nothing was answered: the request is approved again, so the next poll signs in afresh. When the throw came after
    // the device was registered (it was not before), that retry signs the same device in again instead of 409.
    ctx.pairing.release(body.requestId, { registered: !wasRegistered && ctx.hub.isRegistered(result.device.id) });
    throw error;
  }
  ctx.pairing.settle(body.requestId, reply);
  sendJson(res, reply.status, reply.body);
}

/** Signs in the device of a request `exchange` just claimed: the `POST /v1/auth/pair` reply, kept for a retry. */
async function claimReply(ctx: PairContext, via: ListenerKind, result: Extract<ExchangeResult, { kind: "ok" }>): Promise<PairReply> {
  // The id may have been registered (another request, `sign-in-host`) after this request was started; or by this very
  // request's earlier sign-in that threw afterwards (`registeredHere`): that retry signs the same device in again.
  if (!reRegisterAllowed(ctx, result.device, result.keyProven || result.registeredHere)) {
    return { status: 409, body: { error: alreadyRegisteredError(result.device.id) } };
  }
  const out = await ctx.signIn(result.device, {
    listener: via, codeless: result.codeless, grant: result.hostGrant ? "control" : "none", by: "pairing",
  });
  if (out.status !== 200 || typeof out.body !== "object" || out.body === null) return out;
  // Signed in: only now is the device registered, so only now can the host be offered its grant.
  const granted = result.hostGrant && ctx.hub.offerHostGrant(result.device.id);
  return { status: 200, body: { ...out.body, ...serverHost(ctx, granted) } };
}

/** The server's own host as the `POST /v1/auth/pair` reply names it (see `authPair`); nothing when none is enrolled. */
function serverHost(ctx: PairContext, granted: boolean): Body {
  const id = ctx.hub.hostId();
  const row = id === undefined ? undefined : ctx.hub.row(id);
  return row ? { host: { id: row.id, name: row.name }, hostGrant: granted ? "control" : null } : { hostGrant: null };
}

/**
 * Whether a blocked client key may still use a valid code. Local keys (the tunnel, a loopback TCP peer)
 * are shared by every user of a machine, so one user's misses must not lock the admin's freshly minted
 * enrollment code out for everyone there; guessing stays bounded by the auth rate limit and 50-bit codes.
 * Addresses behind the proxy or a public TCP listener are real per-client keys: those stay fully blocked.
 */
const sharedLocalKey = (req: IncomingMessage, via: ListenerKind): boolean =>
  via === "tunnel" || (via === "tcp" && isLoopback(req.socket.remoteAddress));

/**
 * POST /v1/auth/code {code, device}: headless host enrollment with a code the admin `enroll-host` command
 * mints. Wrong codes count against the client address (5 per 10 minutes, then 429), never against the codes.
 * On a loopback TCP peer this shares the listener's auth budget with every local user; the server's own
 * host enrolls over the root-only admin socket instead (admin.ts `sign-in-host`), which no budget limits.
 */
export async function authCode(ctx: PairContext, via: ListenerKind, req: IncomingMessage, res: ServerResponse): Promise<void> {
  const key = clientKey(req, via);
  const tooMany = () => sendError(res, 429, "too many wrong codes; wait 10 minutes", { "retry-after": String(Math.floor(CODE_FAILURE_WINDOW_MS / 1000)) });
  const budgets = ctx.budgets[via];
  if (!budgets.auth(key)) return sendError(res, 429, "too many sign-in attempts");
  const blocked = budgets.codeFailures.blocked(key);
  if (blocked && !sharedLocalKey(req, via)) return tooMany();
  const body = await jsonBody(req, res);
  if (!body) return;
  if (typeof body.code !== "string" || body.code.length > 64) return sendError(res, 400, "code is required");
  const device = parseDevice(body.device);
  if (typeof device === "string") return sendError(res, 400, device);
  const check = ctx.hub.canRegister(device);
  if (!check.ok) return sendError(res, check.status, check.error);
  // Before the code is used: a refused re-sign-in leaves the admin's code valid.
  const keyProven = body.proof !== undefined && ctx.proof.verify(device, proofBindingCode(body.code), body.proof);
  if (!reRegisterAllowed(ctx, device, keyProven)) return sendError(res, 409, alreadyRegisteredError(device.id));
  if (ctx.pairing.useCode("enroll", body.code) !== "ok") {
    budgets.codeFailures.fail(key);
    return blocked ? tooMany() : sendError(res, 403, "invalid or expired code");
  }
  const out = await ctx.signIn(device, { listener: via, by: "enroll-code", codeless: false, grant: "none" });
  sendJson(res, out.status, out.body);
}


/** Bound to the listener too, so a token from the code page can never drive the codeless tunnel page. */
const csrfFor = (secret: string, via: ListenerKind, requestId: string, nonce: string) =>
  createHmac("sha256", secret).update(`csrf:${via}:${requestId}:${nonce}`).digest("base64url");

/**
 * The page session a form came from: its cookie nonce, when the CSRF field matches it for this listener and
 * request; null otherwise. Wrong answers on a codeless request count per session (`Pairing.failSession`).
 */
function csrfSession(secret: string, via: ListenerKind, requestId: string, cookieHeader: string | undefined, field: string): string | null {
  const nonce = parseCookies(cookieHeader).get(CSRF_COOKIE);
  if (!nonce || !/^[A-Za-z0-9_-]{43}$/.test(nonce)) return null;
  const expected = Buffer.from(csrfFor(secret, via, requestId, nonce));
  const got = Buffer.from(field);
  return got.length === expected.length && timingSafeEqual(got, expected) ? nonce : null;
}

/**
 * Renders the approval form with a per-request CSRF token bound to a SameSite=Strict cookie: a fresh session
 * on a page load, the same `session` when a form is shown again after a wrong answer (so its count sticks).
 */
function renderApproval(ctx: PairContext, via: ListenerKind, req: IncomingMessage, res: ServerResponse, requestId: string, status: number, error?: string, session?: string): void {
  const r = ctx.pairing.get(requestId);
  if (!r) return sendHtml(res, 410, goneRequestPage(ctx.name), PAGE_HEADERS);
  const nonce = session ?? randomBytes(32).toString("base64url");
  const secure = requestProto(req, via, ctx.tls) === "https" ? "; Secure" : "";
  const cookie = `${CSRF_COOKIE}=${nonce}; Path=/connect; HttpOnly; SameSite=Strict; Max-Age=${Math.floor(PAIR_TTL_MS / 1000)}${secure}`;
  const html = approvalPage({
    relayName: ctx.name,
    relayFingerprint: ctx.relayFingerprint,
    requestId,
    csrf: csrfFor(ctx.secret, via, requestId, nonce),
    deviceName: r.device.name,
    deviceId: r.device.id,
    platform: r.device.platform,
    fingerprint: keyFingerprint(r.device.publicKey),
    from: r.from,
    codeless: codelessHere(via, r),
    grantable: codelessHere(via, r) && ctx.hub.hostId() !== undefined,
    unboundCodes: via !== "tunnel",
    error,
  });
  sendHtml(res, status, html, { ...PAGE_HEADERS, "set-cookie": cookie });
}

/** Codeless only for a request started on the tunnel with the connect secret, and only on the tunnel page. */
const codelessHere = (via: ListenerKind, r: { codeless: boolean; via: ListenerKind }): boolean => via === "tunnel" && r.codeless && r.via === "tunnel";

/** GET /connect?request=<id> */
export function connectPage(ctx: PairContext, via: ListenerKind, req: IncomingMessage, res: ServerResponse, url: URL): void {
  const id = url.searchParams.get("request") ?? "";
  // A codeless page load opens a new session (fresh wrong-answer count): it spends the tunnel-page lane's auth
  // budget, which bounds how many guesses anyone who learnt the id can make (config.ts MAX_SESSIONS_PER_REQUEST).
  const lane = pageLane(ctx, via, id);
  const budget = lane === "tunnel-page" ? ctx.budgets[lane].auth : ctx.budgets[lane].poll;
  if (!budget(laneKey(lane, clientKey(req, via), id))) {
    return sendHtml(res, 429, messagePage(ctx.name, "Slow down", "Too many requests. Wait a minute and reload."), PAGE_HEADERS);
  }
  const r = isRequestId(id) ? ctx.pairing.get(id) : undefined;
  if (!r || r.status !== "pending") return closedPage(ctx, res, r);
  renderApproval(ctx, via, req, res, id, 200);
}

/** The page for a request that can no longer be approved: what happened to it, or "expired" when unknown. */
function closedPage(ctx: PairContext, res: ServerResponse, r: PairRequest | undefined): void {
  const page = (status: number, html: string) => sendHtml(res, status, html, PAGE_HEADERS);
  switch (r?.status) {
    case "approved":
    case "claimed": return page(200, approvedPage(ctx.name, r.hostGrant ? "granted" : "unknown", r.device.id, r.status));
    case "denied": return page(410, deniedPage(ctx.name));
    case "failed": return page(410, failedPage(ctx.name));
    case "cancelled": return page(410, cancelledPage(ctx.name));
    default: return page(410, goneRequestPage(ctx.name));
  }
}

/**
 * The form POST must come from this very origin. The page sends `Referrer-Policy: same-origin`, so a
 * browser names the page's origin in `Origin`; some still send `Origin: null` for a form on a page with a
 * stricter policy, which counts only when `Sec-Fetch-Site: same-origin` vouches for it. A cross-site
 * `Sec-Fetch-Site` always fails. The CSRF token and its SameSite=Strict cookie are checked as well.
 */
export function sameOrigin(ctx: Pick<PairContext, "tls">, via: ListenerKind, req: IncomingMessage): boolean {
  const origin = req.headers.origin;
  const host = req.headers.host;
  if (typeof origin !== "string" || !host) return false;
  const fetchSite = req.headers["sec-fetch-site"];
  if (fetchSite !== undefined && fetchSite !== "same-origin") return false;
  if (origin === "null") return fetchSite === "same-origin";
  return origin.toLowerCase() === `${requestProto(req, via, ctx.tls)}://${host.toLowerCase()}`;
}

/** What the codeless page says when the typed confirmation is not this request's. */
export const CONFIRMATION_MISMATCH = "That confirmation does not match this request. Type the one PandaCode shows in its Connect to PandaOS dialog.";

/**
 * POST /connect: approve or deny. Both need the same proof of the person at the page: off the codeless page a
 * pairing code, on it the confirmation PandaCode shows. The CSRF token alone is not enough, since anyone who can
 * load the page (it only takes the request id) gets one. No form binds a host grant: an `action=approve-grant` from
 * an older page approves only (a grant takes root, see the header comment). Wrong codes and wrong
 * confirmations count alike, for approve and deny: five end a request that needs a code; on a codeless request
 * they count per page session (five lock that session only), so whoever learns the id cannot end it for the user.
 */
export async function connectSubmit(ctx: PairContext, via: ListenerKind, req: IncomingMessage, res: ServerResponse): Promise<void> {
  const page = (status: number, title: string, message: string) => sendHtml(res, status, messagePage(ctx.name, title, message), PAGE_HEADERS);
  const tooMany = () => page(429, "Slow down", "Too many attempts. Wait a minute and try again.");
  const key = clientKey(req, via);
  // Off the tunnel the lane is known up front; on it, the request id in the (4 KiB) form decides it.
  if (via !== "tunnel" && !ctx.budgets[via].auth(key)) return tooMany();
  if (!sameOrigin(ctx, via, req)) return page(403, "Forbidden", "This form must be submitted from the page this server showed.");
  if (!/^application\/x-www-form-urlencoded\b/i.test(req.headers["content-type"] ?? "")) return page(415, "Unsupported", "Unsupported form encoding.");
  const raw = await readText(req, MAX_FORM_BODY_BYTES);
  if (raw === "too-large") return sendHtml(res, 413, messagePage(ctx.name, "Too large", "The form was too large."), { ...PAGE_HEADERS, connection: "close" });
  const form = new URLSearchParams(raw);
  const requestId = form.get("request") ?? "";
  const session = isRequestId(requestId) ? csrfSession(ctx.secret, via, requestId, req.headers.cookie, form.get("csrf") ?? "") : null;
  if (via === "tunnel") {
    const lane = submitLane(ctx, form, requestId, session);
    if (!ctx.budgets[lane].auth(laneKey(lane, key, requestId))) {
      // The right confirmation would have taken the secret lane: a refused wrong one still counts against its session.
      if (lane === "tunnel-page" && session !== null && (form.get("confirmation") ?? "").trim() !== "") ctx.pairing.failSession(requestId, session);
      return tooMany();
    }
  }
  if (!isRequestId(requestId)) return sendHtml(res, 410, goneRequestPage(ctx.name), PAGE_HEADERS);
  if (session === null) return page(403, "Page expired", "This page is out of date. Reload it and try again.");
  const r = ctx.pairing.get(requestId);
  // Approved or denied in another tab, cancelled by PandaCode, or expired: say which rather than approving.
  if (!r || r.status !== "pending") return closedPage(ctx, res, r);
  // A codeless request counts wrong answers per page session: a locked session answers nothing more.
  if (r.codeless && ctx.pairing.sessionLocked(requestId, session)) return sendHtml(res, 403, lockedPage(ctx.name), PAGE_HEADERS);
  const deny = form.get("action") === "deny";
  // Approving checks the device first, so a code is not used up on a device that cannot connect. Denying needs no such check.
  if (!deny) {
    const check = ctx.hub.canRegister(r.device);
    if (!check.ok) return page(check.status, "Cannot connect this device", check.status === 409
      ? `A device with this id is already connected with a different key. Revoke it first with \`sudo panda-connect revoke ${r.device.id}\`.`
      : check.error);
    if (!reRegisterAllowed(ctx, r.device, r.keyProven)) {
      return page(409, "Cannot connect this device", `A device with this id is already connected to this server. To connect it again, revoke it first with \`sudo panda-connect revoke ${r.device.id}\`.`);
    }
  }
  const proven = codelessHere(via, r) ? confirmationProof(ctx, form, requestId, deny) : codeProof(ctx, via, form, requestId, deny);
  if (!proven.ok) {
    if (proven.counted) {
      const miss = countMiss(ctx, r, session);
      ctx.audit(miss === "failed" ? "pair.failed" : "pair.wrong-answer", {
        ...aboutRequest(r), listener: via, by: "page", reason: miss === "failed" ? "too-many-wrong" : miss === "locked" ? "session-locked" : proven.reason,
      });
      if (miss === "failed") return sendHtml(res, 410, failedPage(ctx.name), PAGE_HEADERS);
      if (miss === "locked") return sendHtml(res, 403, lockedPage(ctx.name), PAGE_HEADERS);
      if (miss === "gone") return closedPage(ctx, res, ctx.pairing.get(requestId));
    }
    return renderApproval(ctx, via, req, res, requestId, 403, proven.error, session);
  }
  if (deny) {
    ctx.pairing.setStatus(requestId, "denied");
    ctx.audit("pair.denied", { ...aboutRequest(r), listener: via, by: "page" });
    return sendHtml(res, 200, deniedPage(ctx.name), PAGE_HEADERS);
  }
  // Never a host grant from a page, whatever `action` says (`approve-grant` from an older page approves only).
  ctx.pairing.setStatus(requestId, "approved");
  ctx.audit("pair.approved", {
    ...aboutRequest(r), listener: via, by: proven.via === "approve-code" ? "bound-code" : codelessHere(via, r) ? "confirmation" : "code", grant: "none",
  });
  sendHtml(res, 200, approvedPage(ctx.name, proven.via, r.device.id, "approved"), PAGE_HEADERS);
}

/**
 * The approval form's lane on the tunnel: `tunnel-secret` only when it carries the confirmation of the live codeless
 * request it names (from a session that is not locked), `tunnel-page` for any other form naming such a request,
 * `tunnel` otherwise. Guessing stays bounded: every wrong answer counts against its session whatever lane it spent.
 */
function submitLane(ctx: PairContext, form: URLSearchParams, requestId: string, session: string | null): Lane {
  if (codelessRequest(ctx, requestId) === undefined) return "tunnel";
  const answered = session !== null && !ctx.pairing.sessionLocked(requestId, session)
    && ctx.pairing.confirmationMatches(requestId, (form.get("confirmation") ?? "").trim());
  return answered ? "tunnel-secret" : "tunnel-page";
}

/**
 * Counts one wrong answer: per page session on a codeless request (`locked` after five, the request stays open for
 * everyone else), against the request otherwise (`failed` after five).
 */
function countMiss(ctx: PairContext, r: PairRequest, session: string): "retry" | "locked" | "failed" | "gone" {
  return r.codeless ? ctx.pairing.failSession(r.id, session) : ctx.pairing.fail(r.id);
}

/**
 * Whether the person at the page showed this request's confirmation or code. `counted`: a miss counts (per session
 * on a codeless request, else against the request); `reason` names it in the audit log.
 */
type Proven = { ok: true; via: ApprovedVia } | { ok: false; counted: boolean; error: string; reason?: string };

/** What the codeless page says when Deny is pressed without the confirmation. */
export const DENY_NEEDS_CONFIRMATION = "To deny this request, type the confirmation PandaCode shows, then choose Deny.";
/** What the code page says when Deny is pressed without a code. */
export const denyNeedsCode = (requestId: string): string =>
  `To deny this request, type a code for it, then choose Deny. On the server, run \`${approveCommand(requestId)}\`, or deny it there with \`sudo panda-connect deny ${requestId}\`.`;

/** The codeless page: the confirmation only PandaCode's dialog shows. An empty field on Deny is a prompt, not a miss. */
function confirmationProof(ctx: PairContext, form: URLSearchParams, requestId: string, deny: boolean): Proven {
  const typed = (form.get("confirmation") ?? "").trim();
  if (deny && typed === "") return { ok: false, counted: false, error: DENY_NEEDS_CONFIRMATION };
  if (!ctx.pairing.confirmationMatches(requestId, typed)) return { ok: false, counted: true, error: CONFIRMATION_MISMATCH, reason: "wrong-confirmation" };
  return { ok: true, via: "codeless" };
}

/**
 * The code page: a code bound to this request (admin `approve-code`, `panda-connect approve`), or off the tunnel an unbound one (admin `pair`).
 * Unbound codes only off the tunnel: there any local user of the client machine can start a request through the
 * tunnel's TCP forward, so only a code bound to this request approves (or denies) it. Deny uses the code up too.
 */
function codeProof(ctx: PairContext, via: ListenerKind, form: URLSearchParams, requestId: string, deny: boolean): Proven {
  const typed = (form.get("code") ?? "").trim();
  if (deny && typed === "") return { ok: false, counted: false, error: denyNeedsCode(requestId) };
  const used = ctx.pairing.useCode("pair", typed, { request: requestId, allowUnbound: via !== "tunnel" });
  if (used === "unbound") {
    return { ok: false, counted: false, error: `Over SSH this page needs a code made for this request. On the server, run \`${approveCommand(requestId)}\` and type the code it prints.` };
  }
  if (used !== "ok" && used !== "ok-unbound") {
    // Counted against this request only: five misses end it, other requests and every code stay as they were.
    return { ok: false, counted: true, reason: "wrong-code", error: `That code is not valid for this request. Check it, or run \`${approveCommand(requestId)}\` for a new one.` };
  }
  // Only `approve-code` mints a code bound to the request; `panda-connect approve` then grants the device itself, as root.
  return { ok: true, via: used === "ok" ? "approve-code" : "grant" };
}
