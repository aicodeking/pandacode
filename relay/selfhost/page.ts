import { createHash } from "node:crypto";

/** The browser pairing page: plain HTML forms, no JavaScript. */

const STYLE = `body{font:16px/1.5 system-ui,sans-serif;max-width:32rem;margin:3rem auto;padding:0 1rem;color:#1d1d1f;background:#fafafa}
main{background:#fff;border:1px solid #ddd;border-radius:12px;padding:1.5rem 2rem}
h1{font-size:1.3rem;margin-top:0}dl{display:grid;grid-template-columns:auto 1fr;gap:.25rem 1rem}dt{color:#666}dd{margin:0;word-break:break-word}
code,.fp{font-family:ui-monospace,monospace}input[type=text]{font:1.2rem ui-monospace,monospace;letter-spacing:.1em;padding:.4rem;width:100%;box-sizing:border-box;text-transform:uppercase}
.row{display:flex;gap:.75rem;margin-top:1rem}button{font:inherit;padding:.5rem 1rem;border-radius:8px;border:1px solid #888;background:#fff}
button.primary{background:#1d1d1f;color:#fff;border-color:#1d1d1f}.error{color:#b00020}.muted{color:#666;font-size:.9rem}`;

const STYLE_HASH = `sha256-${createHash("sha256").update(STYLE).digest("base64")}`;

/** default-src 'none' blocks every fetch, script and frame; the one inline stylesheet is allowed by hash. */
export const PAGE_CSP = `default-src 'none'; style-src '${STYLE_HASH}'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'`;

export function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c] ?? c);
}

/** Escapes `s`, then shows each `command` in backticks as <code>command</code>. */
export function prose(s: string): string {
  return escapeHtml(s).replace(/`([^`]+)`/g, "<code>$1</code>");
}

function layout(relayName: string, title: string, body: string): string {
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="same-origin"><title>${escapeHtml(title)} · ${escapeHtml(relayName)}</title><style>${STYLE}</style></head>
<body><main>${body}</main></body></html>`;
}

export interface ApprovalView {
  relayName: string;
  /**
   * A label of this relay's public id (GET /v1/relay `fingerprint`), so the user can tell relays apart.
   * It identifies, it does not authenticate: only TLS or the SSH host key does.
   */
  relayFingerprint: string;
  requestId: string;
  csrf: string;
  deviceName: string;
  /** The device id, for the root command that grants it access on the server's host (`grantCommand`). */
  deviceId: string;
  platform: string;
  fingerprint: string;
  /** Where the pairing request came from: "SSH tunnel" or a client address. */
  from: string;
  /**
   * Started and opened on the SSH tunnel socket with the connect secret: approving needs no pairing code, but
   * the confirmation PandaCode's dialog shows (`PairRequest.confirmation`).
   */
  codeless: boolean;
  /**
   * Codeless only: the server's own host is enrolled here (admin `sign-in-host`), so the page names the root command
   * that approves and grants Control in one step. The page itself never grants (pair-routes.ts header comment).
   */
  grantable: boolean;
  /** This page also takes unbound codes from `panda-connect pair` (off the SSH tunnel only). */
  unboundCodes: boolean;
  error?: string;
}

/**
 * The grant the command this page prints applies (`--grant control`): named, never left to the command's default, so
 * the page says exactly what the server will give the device. `--grant full` (to start tasks) or `--no-grant` pick otherwise.
 */
export const APPROVE_GRANT = "control";
/**
 * The root command that approves this request (PandaOS panda-connect.sh `approve`; `approve-code` is its alias and the
 * relay admin's own name for the code it mints), with the grant it applies on the server's host.
 */
export const approveCommand = (requestId: string): string => `sudo panda-connect approve ${requestId} --grant ${APPROVE_GRANT}`;
/** The root command that gives a signed-in device access on the server's host (PandaOS panda-connect.sh `grant`). */
export const grantCommand = (deviceId: string, level = APPROVE_GRANT): string => `sudo panda-connect grant ${deviceId} ${level}`;

/**
 * The code field. The bound command comes first: its code approves only this request, and the server
 * shows the device name and key fingerprint it is bound to. Off the tunnel an unbound `pair` code
 * still works, for compatibility; it approves whichever request it is typed into.
 */
function codeField(requestId: string, unboundCodes: boolean): string {
  const unbound = unboundCodes
    ? ` A code from <code>sudo panda-connect pair</code> also works here, but it is not tied to this request: it approves whichever request it is typed into.`
    : ` Over SSH only a code made for this request works.`;
  return `<label for="code">Pairing code</label>
<input type="text" id="code" name="code" autocomplete="off" autocapitalize="characters" spellcheck="false" maxlength="32" placeholder="XXXXX-XXXXX" autofocus>
<p class="muted">On the server, run <code>${escapeHtml(approveCommand(requestId))}</code>. It shows the device and key fingerprint it is for, and prints a code that approves only this request. Codes expire after 10 minutes and work once. Approve and Deny both need a code.${unbound}</p>
<p class="muted">With <code>--grant ${APPROVE_GRANT}</code> it gives the device Control on this server's PandaCode host once the device reaches it: it can follow and steer existing tasks and answer their approvals, but not start new ones. To let it start tasks, run it with <code>--grant full</code> instead.</p>`;
}

/**
 * Codeless approval. The connect secret stands in for the pairing code, and the confirmation stands in for a
 * person: `POST /v1/pair/start` returned it to PandaCode only, which shows it in its dialog. A process that
 * learns only this request's id (the page URL) cannot approve it. Whoever can read the secret over SSH, a
 * person or a script running as them, can still start a request of their own and knows its confirmation; the
 * page says so instead of implying more, and so it grants nothing on the server's host.
 */
const TUNNEL_NOTE = `<p class="muted">This request was started over SSH with this server's connect secret, so it needs no pairing code. Anyone who can read that secret over SSH, including a script running as that user, can start requests of their own: approve only if you just chose Connect to PandaOS in PandaCode, and the confirmation, device name and key fingerprint match what PandaCode shows.</p>`;

/** The confirmation field of the codeless page: the short string only PandaCode's Connect to PandaOS dialog shows. */
const CONFIRM_FIELD = `<label for="confirmation">Confirmation from PandaCode</label>
<input type="text" id="confirmation" name="confirmation" autocomplete="off" autocapitalize="characters" spellcheck="false" maxlength="16" placeholder="XXX-XXX" required>
<p class="muted">Type the confirmation shown in PandaCode's Connect to PandaOS dialog. Only that dialog shows it. Approve and Deny both need it.</p>`;

/**
 * The codeless page's buttons: Approve and Deny. Approving here signs the device in with no access on the server's
 * host; with a host here, the page names the root command that approves and grants Control instead (`approveCommand`).
 */
function codelessButtons(v: Pick<ApprovalView, "grantable" | "requestId" | "deviceId">): string {
  const buttons = `<div class="row"><button class="primary" type="submit" name="action" value="approve">Approve</button>
<button type="submit" name="action" value="deny">Deny</button></div>`;
  if (!v.grantable) return buttons;
  return `${buttons}
<p class="muted">Approving here signs this device in without any access on this server's PandaCode host. To also give it Control (follow and steer the server's tasks and answer their approvals; starting new tasks needs Full), run as root on the server instead: <code>${escapeHtml(approveCommand(v.requestId))}</code>. Already approved here? Grant it with <code>${escapeHtml(grantCommand(v.deviceId))}</code> once it has opened the server.</p>`;
}

export function approvalPage(v: ApprovalView): string {
  const error = v.error ? `<p class="error" role="alert">${prose(v.error)}</p>` : "";
  return layout(v.relayName, "Connect a device", `<h1>Connect a device to ${escapeHtml(v.relayName)}</h1>
<p>A PandaCode app asked to pair with this server. Approve only if this is your device and its key fingerprint matches the one PandaCode shows.</p>
<dl><dt>Device</dt><dd>${escapeHtml(v.deviceName)}</dd><dt>Platform</dt><dd>${escapeHtml(v.platform)}</dd>
<dt>Key fingerprint</dt><dd class="fp">${escapeHtml(v.fingerprint)}</dd>
<dt>Requested from</dt><dd>${escapeHtml(v.from)}</dd>
<dt>Relay ID</dt><dd class="fp">${escapeHtml(v.relayFingerprint)}</dd></dl>
<p class="muted">The relay ID only names this relay; anyone can read it. What proves you reached your server is its https certificate or, over SSH, its host key.</p>
${error}
<form method="post" action="/connect">
<input type="hidden" name="request" value="${escapeHtml(v.requestId)}">
<input type="hidden" name="csrf" value="${escapeHtml(v.csrf)}">
${v.codeless ? `${CONFIRM_FIELD}\n${TUNNEL_NOTE}\n${codelessButtons(v)}` : `${codeField(v.requestId, v.unboundCodes)}
<div class="row"><button class="primary" type="submit" name="action" value="approve">Approve</button>
<button type="submit" name="action" value="deny">Deny</button></div>`}
</form>`);
}

export function messagePage(relayName: string, title: string, message: string): string {
  return layout(relayName, title, `<h1>${escapeHtml(title)}</h1><p>${prose(message)}</p>`);
}

/**
 * How a request was approved, which decides the one next step the approved page names. `approve-code`: a code bound
 * to the request, which only root's `sudo panda-connect approve` (alias `approve-code`) mints; that command then grants
 * the device on the server's host itself once the device reaches it. `granted`: root approved it on the admin socket
 * with `--grant control`, which offers the server's own host that grant once the device signs in. `codeless`: approved
 * on the SSH page with PandaCode's confirmation; no grant follows, but PandaCode's Connect to PandaOS dialog offers Grant
 * (Control or Full) on its Done step, which runs the root grant over the same SSH login. `grant`: no grant follows (an
 * unbound `sudo panda-connect pair` code). `unknown`: the page reloaded after an approval, when how is no longer known.
 */
export type ApprovedVia = "approve-code" | "granted" | "codeless" | "grant" | "unknown";
/** Where the request is: `approved` (PandaCode has not finished signing in yet) or `claimed` (it has). */
export type ApprovedState = "approved" | "claimed";

const RETURN = "Return to PandaCode: it finishes signing in on its own, and you can close this page.";

/** The one next step for an approved request, by how it was approved and whether PandaCode has signed in yet. */
export function approvedMessage(via: ApprovedVia, deviceId: string, state: ApprovedState = "approved"): string {
  if (state === "approved") {
    switch (via) {
      case "approve-code":
        return `${RETURN} The \`sudo panda-connect approve\` still waiting in the server's terminal then grants it access here.`;
      case "granted":
        return `${RETURN} It then gets Control on this server's PandaCode host, with nothing more to run.`;
      case "codeless":
        return `${RETURN} It has no access on this server's PandaCode host yet: in PandaCode, choose Grant on the Connect to PandaOS dialog's Done step (Control, or Full to also start new tasks), and PandaCode grants it over SSH for you. Or, once the device has opened the server, run \`${grantCommand(deviceId)}\` as root on the server.`;
      case "grant":
        return `${RETURN} It has no access on this server's PandaCode host yet: once it has opened the server, run \`${grantCommand(deviceId)}\` as root on the server.`;
      case "unknown":
        return RETURN;
    }
  }
  return via === "granted"
    ? `This device is signed in and gets Control on this server's PandaCode host. Next, to let it start new tasks: run \`${grantCommand(deviceId, "full")}\` on the server.`
    : `This device is signed in. Next: if PandaCode shows it as waiting for approval, run \`${grantCommand(deviceId)}\` on the server.`;
}

export const approvedPage = (relayName: string, via: ApprovedVia, deviceId: string, state: ApprovedState = "approved") =>
  messagePage(relayName, "Device approved", approvedMessage(via, deviceId, state));
export const deniedPage = (relayName: string) =>
  messagePage(relayName, "Request denied", "The device was not connected. Return to PandaCode.");
export const goneRequestPage = (relayName: string) =>
  messagePage(relayName, "Request expired", "This pairing request is no longer valid. Return to PandaCode and choose Connect to PandaOS again.");
export const cancelledPage = (relayName: string) =>
  messagePage(relayName, "Request cancelled", "PandaCode cancelled this pairing request, so nothing was approved. To connect, choose Connect to PandaOS in PandaCode again.");
/** A codeless page session that used up its wrong answers (config.ts MAX_SESSIONS_PER_REQUEST): the request itself stays open. */
export const lockedPage = (relayName: string) =>
  messagePage(relayName, "Too many wrong answers", "This page was stopped after too many wrong confirmations. The request is still open: reload the page and type the confirmation exactly as PandaCode's Connect to PandaOS dialog shows it.");
export const failedPage = (relayName: string) =>
  messagePage(relayName, "Too many wrong codes", "This pairing request was stopped after too many wrong codes. Return to PandaCode and choose Connect to PandaOS again.");
