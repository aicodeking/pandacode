/* Connect to PandaOS (pandaos-connect-relay.ts): pure markup, field checks and error wording for the card on
 * Settings → Connections → PandaOS and its dialog. Every value is escaped here; nothing reads the DOM. */
import { escape } from './dom';
import { DEFAULT_SSH_PORT, isValidHost, isValidSshUser, parsePortInput } from './pandaos-core';
import { splitKind } from './pandaos-host-key';
import type { RemoteRelay, RemoteRelayStart, RemoteStatus } from './remote-types';

type IconFn = (name: string, cls?: string) => string;
export type RelayVia = 'url' | 'ssh';
export type RelayPhase = 'form' | 'setup' | 'confirm' | 'starting' | 'waiting' | 'hostkey' | 'error' | 'done';
/** A saved PandaOS setup the SSH fields can be filled from. */
export interface RelayServer { id: string; name: string; host: string; user: string; port: number }
export interface RelayForm { via: RelayVia; url: string; host: string; user: string; port: string; socket: string }
export type RelayFieldKey = 'url' | 'host' | 'user' | 'port' | 'socket';
export type RelayErrors = Partial<Record<RelayFieldKey, string>>;
export type RelayFailureKind = 'expired' | 'denied' | 'too-many-codes' | 'cancelled' | 'registered' | 'not-relay' | 'permission' | 'ssh-missing' | 'login' | 'unreachable' | 'other';
/** `learnMore`: a docs link shown after the hint (opened in the browser, never in the app). */
export interface RelayFailure { kind: RelayFailureKind; title: string; detail: string; hint: string; learnMore?: { href: string; label: string } }

/** `remote_relay_connect_start({ endpoint })`, as relay_connect.rs `parse_endpoint` reads it: an https address (a bare
 * host means https), or an SSH tunnel whose optional `socket` is the server relay's `--tunnel-socket`. */
export type RelayEndpoint = { kind: 'url'; url: string } | { kind: 'ssh'; host: string; user: string; port: number; socket?: string };
/** The start reply (relay_connect.rs `start_reply`): `deviceFingerprint` is this computer's key fingerprint, the one the
 * approval page shows as "Key fingerprint" (the value to match); `fingerprint` is the relay ID label, which names the relay
 * and proves nothing (anyone can read it). `codeless`: the page approves without a pairing code (an SSH request that
 * carried the server's connect secret); it then asks for `confirmation` (`ABC-DEF`), which only this dialog shows.
 * Over SSH `codeless` is false when the connect secret could not be read: that page needs a code like https. */
export type RelayStart = RemoteRelayStart & {
  relayId?: string; fingerprint?: string; deviceFingerprint?: string; deviceName?: string; codeless?: boolean; confirmation?: string | null;
  /** Started from a browser tab: the host's desktop browser was not opened; this tab opens `url`. */
  openInTab?: boolean;
};
/** relay_connect.rs `finish_reply` `serverHost`: the server's own PandaCode host as the relay named it, and whether the
 * approval granted this computer Control there: only root's `sudo panda-connect approve <id> --grant control` does (relay
 * admin `approve`); no approval page grants anything. */
export interface RelayServerHost { id: string; name: string; granted: boolean }
/** The finish reply: remote_status plus `serverHost` (null or absent when the relay names none). */
export type RelayFinish = RemoteStatus & { serverHost?: RelayServerHost | null };

/** The code for one pairing request (PandaOS panda-connect.sh `approve`, the command the server's own `panda-connect`
 * help, `pending` and desktop menu print, and the relay's approval page prints too): it approves only that request.
 * The dialog names the exact command with the request id once the request exists (`approveCommand`). */
export const PAIR_COMMAND = 'sudo panda-connect approve';
export const approveCommand = (requestId: string | undefined) => requestId ? `${PAIR_COMMAND} ${requestId}` : `${PAIR_COMMAND} <request id>`;
/** Root's one step that approves a request and gives this computer Control on the server's own host. Only root can bind a
 * host grant (relay/selfhost/pair-routes.ts header comment): the codeless page approves without one. */
export const approveGrantCommand = (requestId: string | undefined) => `${approveCommand(requestId)} --grant control`;
/* Root commands PandaCode runs itself (`sudo -S` over SSH, src-tauri/src/remote/server_setup.rs): `own-relay on` from
 * Set up this server, and `grantCommand(<device-id>, 'control')` from the Done step's Grant Control (pandaos-server-setup.ts). */
/** The PandaOS desktop menu entry (components/desktop/bin/panda-menu `connect` → `own_relay`) that runs `approve` for a
 * waiting request: under PandaCode Connect, the own relay's submenu. */
export const APPROVE_MENU = 'PandaCode Connect › Own relay: connect a device › Approve a request';
/** Where an HTTPS request (or an SSH one without the connect secret) is approved: always on the server, once per new device. */
export const serverApproveText = (requestId: string | undefined) => `on the server run ${approveCommand(requestId)} or use its desktop menu ${APPROVE_MENU}, then type the code it prints on the approval page`;
/** PandaOS's one-step switch for the server's own relay (panda-connect.sh `own-relay on`: checks the PandaCode build,
 * edits extra.nix, rebuilds, and restores the earlier extra.nix when the rebuild fails), and the desktop menu entry
 * (components/desktop/bin/panda-menu `connect`) that runs it. */
export const OWN_RELAY_ON = 'sudo panda-connect own-relay on';
export const OWN_RELAY_MENU = 'PandaCode Connect › Turn on own relay';
/** Where another device is removed from a PandaOS relay: only on the server, since the relay lets a device token remove
 * only its own device (relay/selfhost/server.ts answers 403 for any other). */
export const REVOKE_MENU = 'PandaCode Connect › Own relay: connect a device › Revoke device';
export const revokeCommand = (deviceId: string | undefined) => `sudo panda-connect revoke ${deviceId || '<device-id>'}`;
export const REVOKE_WHERE = `run ${revokeCommand(undefined)} there (ids: sudo panda-connect devices), or use its desktop menu ${REVOKE_MENU}`;
/** The git ref the dialog's docs links point at. docs/pandaos.md (and docs/pandaos-relay.md) are new in this change and
 * are not on main yet, so the links name this change's branch, where they exist. SWITCH TO 'main' WHEN THIS MERGES:
 * this one constant moves every PandaOS docs link (tests/pandaos-relay-card.test.mjs checks they all derive from it and
 * that every anchor exists in docs/pandaos.md). */
export const PANDAOS_DOCS_REF = 'pandacode/pandaos-connect';
/** Where docs/pandaos.md is published (see `PANDAOS_DOCS_REF`). */
export const PANDAOS_DOCS = `https://github.com/aicodeking/pandacode/blob/${PANDAOS_DOCS_REF}/docs/pandaos.md`;
/** docs/pandaos.md "Turning on the server's own relay": what the "not ready" error links to (it leads with the switch). */
export const SELF_RELAY_DOCS = `${PANDAOS_DOCS}#turning-on-the-servers-own-relay`;
/** Where the docs say which PandaOS revision and PandaCode builds the server's own relay needs, until a release has them. */
export const CUSTOM_BUILDS_DOCS = `${PANDAOS_DOCS}#custom-builds-today`;
/** docs/pandaos.md "Before you start" step 2 (`<a id="add-an-ssh-key">`): how to put this computer's SSH key on the
 * server; what the SSH sign-in error links to. */
export const SSH_KEY_DOCS = `${PANDAOS_DOCS}#add-an-ssh-key`;
/** The NixOS module a running PandaOS server's own settings go in (docs/pandaos.md); a rebuild applies it. */
export const EXTRA_NIX = '/etc/pandaos/extra.nix';
/** config.rs `DEFAULT_TUNNEL_SOCKET`: where PandaOS (`services.pandacode-host.relay = "self"`) runs the relay's tunnel socket. */
export const DEFAULT_TUNNEL_SOCKET = '/run/panda-relay/tunnel.sock';
/** The systemd unit PandaOS runs the relay as (components/pandacode-host/relay.nix). */
export const RELAY_SERVICE = 'panda-relay.service';
// SSH first: it needs no pairing code and publishes nothing.
// The SSH user defaults to PandaOS's own account, `panda` (in the panda-connect group by default).
export const emptyForm = (): RelayForm => ({ via: 'ssh', url: '', host: '', user: 'panda', port: String(DEFAULT_SSH_PORT), socket: '' });
const LOOPBACK = new Set(['127.0.0.1', '[::1]']);
const VIA_TEXT: Record<RemoteRelay['via'], string> = { https: 'HTTPS', http: 'local HTTP', ssh: 'an SSH tunnel' };
export const viaText = (via: RemoteRelay['via']) => VIA_TEXT[via] ?? via;

/** Mirrors `relay_connect::parse_endpoint`: https only (http on loopback), no credentials, path, query or fragment. */
export function urlError(raw: string): string | undefined {
  const text = raw.trim();
  if (!text) return 'Enter the relay’s https:// address.';
  let url: URL;
  try { url = new URL(text.includes('://') ? text : `https://${text}`); } catch { return 'That is not a web address.'; }
  if (url.protocol === 'http:' && !LOOPBACK.has(url.hostname)) return 'Use https:// (plain http only for 127.0.0.1 or [::1]).';
  if (url.protocol !== 'https:' && url.protocol !== 'http:') return 'Use an https:// address.';
  if (url.username || url.password) return 'Leave out the user name and password.';
  if ((url.pathname !== '/' && url.pathname !== '') || url.search || url.hash || /[?#]/.test(text.slice(text.indexOf('://') + 3))) return 'Use the address only, with no path.';
  return undefined;
}
/** config.rs `validate_socket_path` (after trimming; empty means the default): absolute, at most 104 bytes, only
 * `[A-Za-z0-9._/-]`, no empty, `.` or `..` segments. */
export const SOCKET_ERROR = 'The relay socket must be an absolute path like /run/panda-relay/tunnel.sock (letters, digits, . _ - and /).';
const SOCKET_MAX = 104;
export function socketError(raw: string): string | undefined {
  const path = raw.trim();
  if (!path) return undefined;
  const ok = path.startsWith('/') && path.length <= SOCKET_MAX && /^[A-Za-z0-9._/-]+$/.test(path)
    && path.slice(1).split('/').every(segment => segment !== '' && segment !== '.' && segment !== '..');
  return ok ? undefined : SOCKET_ERROR;
}
export function formErrors(form: RelayForm): RelayErrors {
  if (form.via === 'url') { const url = urlError(form.url); return url ? { url } : {}; }
  const errors: RelayErrors = {}, host = form.host.trim(), user = form.user.trim();
  if (!host) errors.host = 'Enter the server’s host name or address.';
  else if (host.startsWith('-') || !isValidHost(host)) errors.host = 'Use a host name or IP address.';
  if (!user) errors.user = 'Enter the SSH user.';
  else if (!isValidSshUser(user)) errors.user = 'Use letters, digits, “.”, “_” or “-”.';
  const port = parsePortInput(form.port);
  if (port.error) errors.port = port.error;
  const socket = socketError(form.socket);
  if (socket) errors.socket = socket;
  return errors;
}
export function endpointOf(form: RelayForm): RelayEndpoint {
  if (form.via === 'url') return { kind: 'url', url: form.url.trim() };
  const socket = form.socket.trim();
  return { kind: 'ssh', host: form.host.trim(), user: form.user.trim(), port: parsePortInput(form.port).port, ...(socket ? { socket } : {}) };
}
export const addressOf = (form: RelayForm) => form.via === 'url'
  ? (form.url.trim().includes('://') ? form.url.trim() : `https://${form.url.trim()}`)
  : `${form.user.trim()}@${form.host.trim()}:${parsePortInput(form.port).port}`;

/** What the server runs the relay as, for the hints that say where to look. */
const RELAY_CHECK = `systemctl status panda-relay and journalctl -u panda-relay`;
/** The PandaOS option that runs the server's own relay. */
export const SELF_RELAY = 'services.pandacode-host.relay = "self"';
/** What the server's own relay needs from the PandaCode package on the server (not this computer): the relay signs the
 * server's own host in with `pandacode serve --device-json` and `--relay-token-file` (host_enroll.rs), so that package
 * must support both. Named by capability: whether a given release has them is what matters, not its number. */
export const SELF_RELAY_PANDACODE_TEXT = 'a PandaCode package on the server whose <code>pandacode serve</code> supports <code>--device-json</code> and <code>--relay-token-file</code> (the relay signs the server’s own host in with them)';
/** Sorts the native error text (src-tauri/src/remote/auth.rs, relay_connect.rs, tunnel.rs) into what to do next. Errors
 * the native side tells apart start with a kind (`ssh_missing: …`, `relay_permission: …`); the kind is never shown.
 * Host-key stops (`host_key_*`) never get here: the dialog confirms the key instead (pandaos-host-key.ts). */
/** `needsCode`: the pairing request needed a code (an HTTPS request, or an SSH one started without the connect secret);
 * a codeless SSH request is approved with the confirmation this dialog shows. Unknown (no request yet): HTTPS needs one. */
export function classifyFailure(raw: string, via: RelayVia, needsCode = via !== 'ssh'): RelayFailure {
  const [kind, text] = splitKind(raw);
  if (kind === 'ssh_missing') return { kind: 'ssh-missing', title: 'The OpenSSH client isn’t installed', detail: text,
    hint: 'Install the OpenSSH client, then try again. On Windows: Settings → Optional features → add “OpenSSH Client”.' };
  if (kind === 'relay_permission') return { kind: 'permission', title: 'Your SSH user can’t use the server’s relay', detail: text,
    hint: `Sign in as the default user panda (it may use the relay). Or let this SSH user use it: add it to services.panda-relay.connectUsers in ${EXTRA_NIX} on the server and rebuild. If it still fails, check ${RELAY_CHECK} on the server.` };
  // A deliberate Deny (auth.rs PAIR_DENIED), told apart from a timeout: it may have been a mismatch, so no blind retry.
  if (/denied on the approval page/i.test(text)) return { kind: 'denied', title: 'The pairing request was denied', detail: text,
    hint: 'If you denied it because the device name or key fingerprint didn’t match, don’t retry; check you’re connecting to the right server. If you denied it by mistake, try again.' };
  // The page stopped the request after too many wrong codes (auth.rs PAIR_FAILED; the page's "Too many wrong codes"). Only
  // a request that needs a code ends this way (docs/pandaos.md "Too many wrong codes"), over HTTPS or SSH alike: wrong
  // confirmations on a codeless request lock only that page session. So the hint follows the request, not the transport.
  if (/too many wrong codes/i.test(text)) return { kind: 'too-many-codes', title: 'Too many wrong codes', detail: text,
    hint: needsCode
      ? `The server stopped this pairing request after too many wrong codes, so nothing was approved. Choose Try again for a new request, then ${serverApproveText(undefined)} (the page shows the exact command).`
      : 'The server stopped this pairing request, so nothing was approved. Choose Try again for a new request and type the confirmation this dialog shows on its page.' };
  // Withdrawn before approval (auth.rs PAIR_CANCELLED; the page's "Request cancelled").
  if (/request was cancelled/i.test(text)) return { kind: 'cancelled', title: 'The pairing request was cancelled', detail: text,
    hint: 'The request was withdrawn before anyone approved it, so nothing was connected. Choose Try again to start a new one.' };
  // A cancelled switch that could not save the previous sign-in back (relay_connect.rs ROLLBACK_UNSAVED): signed out.
  // Before the other checks: the file error it carries may read "Permission denied (…)", which is not an SSH sign-in.
  if (/previous sign-in could not be saved back/i.test(text)) return { kind: 'other', title: 'Cancelled, but this computer is signed out', detail: text,
    hint: 'Nothing was connected, but PandaCode couldn’t save the sign-in it had before, so this computer is signed out of that relay. Sign in again in Settings → Remote access, then try again if you want to switch.' };
  // This attempt was ended here (relay_connect.rs CANCELLED: Cancel, a newer start, or a reset while it ran). Nothing
  // reached the relay's approval, and a switch already under way was rolled back.
  if (/connecting to PandaOS was cancelled/i.test(text)) return { kind: 'cancelled', title: 'Connecting was cancelled', detail: text,
    hint: 'This attempt was stopped before it finished, so nothing was connected and this computer keeps the relay it had. Choose Try again to start a new one.' };
  // The relay already has this computer's id and it could not prove its key (auth.rs ALREADY_REGISTERED).
  if (/already registered at that relay/i.test(text)) return { kind: 'registered', title: 'This computer is already registered on the server', detail: text,
    hint: 'Remove this computer on the server with sudo panda-connect revoke and the id shown above, then try again.' };
  if (/as many devices as it allows/i.test(text)) return { kind: 'other', title: 'The server’s relay is full', detail: text,
    hint: `A PandaOS relay lets a device remove only itself, so remove one you no longer use on the server: ${REVOKE_WHERE}. Then try again.` };
  if (/expired|declined/i.test(text)) return { kind: 'expired', title: 'The pairing request expired or was declined', detail: text,
    hint: via === 'ssh' ? 'Try again, and approve this computer on the server’s page before the request expires.'
      : `Try again, then on your server run ${approveCommand(undefined)} for the new request (the approval page shows the exact command), or use its desktop menu ${APPROVE_MENU}. Over HTTPS every new device is approved on the server.` };
  const selfRelay = SELF_RELAY;
  if (/not a PandaOS relay/i.test(text)) return { kind: 'not-relay', title: 'That address is not a PandaOS relay', detail: text,
    hint: `Check the address, and that the server runs its own relay (${selfRelay}; ${RELAY_CHECK}).` };
  // A relay call that timed out (auth.rs TIMED_OUT, "The relay did not answer in time."), over HTTPS or SSH alike: a slow
  // network or relay, not a missing one. Checked before the SSH "no relay at the socket" case below, whose text
  // ("the PandaOS relay did not answer on <socket>") it would otherwise match.
  if (/did not answer in time/i.test(text)) return { kind: 'unreachable', title: 'The relay didn’t answer in time', detail: text,
    hint: via === 'ssh' ? `Check that the server is on and your network connection, then try again. If it keeps happening, check ${RELAY_CHECK} on the server.`
      : 'Check the address and your network connection, then try again.' };
  // SSH signed in, but no relay answered at the socket (not set up, not running, or another socket path).
  // Either the relay was never turned on (the usual case) or it is not running; never assume it stopped.
  if (/no PandaOS relay|relay did not answer on|relay id/i.test(text)) return { kind: 'not-relay', title: 'The server’s relay isn’t ready for SSH', detail: text,
    hint: `The server may not run its own relay yet: turn it on from its desktop menu ${OWN_RELAY_MENU}, or run ${OWN_RELAY_ON} there (or add ${selfRelay} to its configuration and rebuild). If it is on, ${RELAY_CHECK} show whether it is running and why not. If you changed its socket, set it under Advanced.`,
    learnMore: { href: SELF_RELAY_DOCS, label: 'Learn how to turn on the server’s relay' } };
  // SSH could not sign in: never "refused this pairing".
  if (/Permission denied \(|password prompt|Too many authentication failures/i.test(text)) return { kind: 'login', title: 'SSH couldn’t sign in to the server', detail: text,
    hint: 'PandaCode signs in with an SSH key. Choose Set up this server to add PandaCode’s own key with your password once (it is never saved), or check the user and that your key is in the server user’s authorized keys.',
    learnMore: { href: SSH_KEY_DOCS, label: 'Learn how to add an SSH key to the server' } };
  if (/could not reach|did not answer|unreachable|timed out|connection refused|could not resolve|no route to host|connect to host|tunnel closed|tunnel ended/i.test(text)) {
    return { kind: 'unreachable', title: 'Couldn’t reach the server', detail: text,
      hint: via === 'ssh' ? 'Check the host and port, that the server is on, and your network connection.' : 'Check the address and your network connection.' };
  }
  if (/refused this pairing/i.test(text)) return { kind: 'denied', title: 'The server refused this pairing', detail: text,
    hint: via === 'ssh' ? 'Try again and approve this computer on the server’s page.'
      : `Try again: over HTTPS each new device must be approved on the server, so ${serverApproveText(undefined)}.` };
  return { kind: 'other', title: 'Couldn’t connect to PandaOS', detail: text, hint: 'Check the details and try again.' };
}

/** Groups a key fingerprint as the relay's approval page shows it (relay/selfhost/pairing.ts `formatFingerprint`, the
 * same `AB12 CD34 …` format as auth.rs `relay_fingerprint`): upper-case hex in groups of four. remote_status carries
 * the device's as 32 lower-case hex digits; an already grouped value comes back unchanged. */
export function keyFingerprintText(raw: string | undefined): string {
  const hex = (raw ?? '').replace(/\s+/g, '').toUpperCase();
  return /^[0-9A-F]{8,64}$/.test(hex) ? (hex.match(/.{1,4}/g) ?? []).join(' ') : '';
}

/* ---------- Card on the PandaOS page ---------- */

/** The card is always usable: whether the server runs its own relay is only known once PandaCode asks it, and
 * `remote_relay_connect_start` refuses anything that is not a PandaOS relay with an error that says how to set it up.
 * It needs only the address typed in the dialog (relay_connect.rs `parse_endpoint`), never this build's PandaCode
 * Connect settings, so a build without them (`configured: false`) connects too. */
export function relayCardHtml(status: RemoteStatus | undefined, icon: IconFn): string {
  const relay = status?.relay, onPandaOs = relay?.kind === 'pandaos';
  // Signed out of PandaCode Connect, this computer uses no relay: the card says "off", as the page's header does.
  const state = !status ? 'Pair this computer with your PandaOS server’s own relay.'
    : !status.configured && !onPandaOs ? 'Pair this computer with your PandaOS server’s own relay. This build has no PandaCode Connect (GitHub) sign-in, and connecting to PandaOS doesn’t need it.'
    : onPandaOs ? `Using <strong>${escape(relay.name)}</strong> over ${escape(viaText(relay.via))}${status.signedIn ? '' : ' · not paired'}`
    : status.signedIn ? 'Using PandaCode Connect (GitHub sign-in)'
    : 'PandaCode Connect is off (not signed in). Pair this computer with your PandaOS server’s own relay.';
  const stateKind = onPandaOs ? 'pandaos' : status?.signedIn ? 'connect' : 'off';
  const manage = onPandaOs ? `<button type="button" class="secondary-button pandaos-mini" data-relay-act="manage">Remote access</button>` : '';
  const about = '<small>Use your PandaOS server’s own relay instead of PandaCode Connect (GitHub). Over SSH you approve in the browser, no code; over HTTPS each new device must first be approved on the server.</small>'
    // Until a published release supports the relay, say so plainly before the technical requirements.
    + `<small class="pandaos-relay-builds"><strong>No published release supports this yet:</strong> your server needs a PandaOS revision with relay support (released PandaOS fails the rebuild) and a PandaCode build with relay support. <a href="${CUSTOM_BUILDS_DOCS}" data-relay-act="builds" target="_blank" rel="noopener noreferrer">Which builds work</a></small>`
    + `<small class="pandaos-relay-requires">The server needs PandaOS with <code>${SELF_RELAY}</code> in its configuration and ${SELF_RELAY_PANDACODE_TEXT}.</small>`;
  return `<div class="pandaos-relay-card">
      <span class="pandaos-relay-mark" aria-hidden="true">${icon('server')}</span>
      <div class="pandaos-relay-copy">
        <p class="pandaos-relay-state" data-relay-state="${stateKind}">${state}</p>
        ${about}
      </div>
      <div class="pandaos-relay-actions">${manage}<button type="button" class="secondary-button" data-relay-act="open">${icon('globe')}<span>${onPandaOs ? 'Connect to another PandaOS' : 'Connect to PandaOS'}</span></button></div>
    </div>`;
}

/* ---------- Dialog ---------- */

/** A copy button for a command to run on the server (pandaos-connect-relay.ts `copy`): "Copy" on screen, what it copies
 * in its accessible name, which starts with the visible text (WCAG 2.5.3 Label in Name). The dialog's live region says
 * whether it copied. */
export const copyButtonHtml = (command: string, name: string) =>
  `<button type="button" class="secondary-button pandaos-relay-copy" data-relay-act="copy" data-relay-copy="${escape(command)}" aria-label="${escape(name)}"><span>Copy</span></button>`;
/** A command on its own line with its copy button. */
const commandRowHtml = (command: string, name: string, attrs = '') =>
  `<div class="pandaos-relay-cmd"><code class="pandaos-relay-command"${attrs}>${escape(command)}</code>${copyButtonHtml(command, name)}</div>`;

const errorSlot = (key: RelayFieldKey, errors: RelayErrors) => `<small class="pandaos-relay-field-error" id="pandaos-relay-${key}-error">${escape(errors[key] ?? '')}</small>`;
function field(key: RelayFieldKey, label: string, value: string, errors: RelayErrors, attrs: string, hint = ''): string {
  const described = [hint ? `pandaos-relay-${key}-hint` : '', `pandaos-relay-${key}-error`].filter(Boolean).join(' ');
  return `<div class="pandaos-relay-field"><label for="pandaos-relay-${key}">${label}</label>`
    + `<input id="pandaos-relay-${key}" data-relay-field="${key}" value="${escape(value)}" aria-invalid="${Boolean(errors[key])}" aria-describedby="${described}" autocomplete="off" autocapitalize="off" spellcheck="false" ${attrs}>`
    + `${hint ? `<small id="pandaos-relay-${key}-hint">${hint}</small>` : ''}${errorSlot(key, errors)}</div>`;
}
function viaOption(via: RelayVia, current: RelayVia, title: string, text: string): string {
  return `<label class="pandaos-relay-option"><input type="radio" name="pandaos-relay-via" value="${via}"${via === current ? ' checked' : ''}>`
    + `<span><strong>${title}</strong><small>${text}</small></span></label>`;
}
/** The optional server socket, folded away: PandaOS always uses the default. Open when it holds a value or an error. */
function advancedHtml(form: RelayForm, errors: RelayErrors): string {
  const open = form.socket.trim() || errors.socket ? ' open' : '';
  return `<details class="pandaos-relay-advanced"${open}><summary>Advanced</summary>
          ${field('socket', 'Relay socket on the server', form.socket, errors, `type="text" placeholder="${DEFAULT_TUNNEL_SOCKET}"`,
            `Optional. Leave empty for the PandaOS default, <code>${DEFAULT_TUNNEL_SOCKET}</code>.`)}
        </details>`;
}
export function formHtml(form: RelayForm, errors: RelayErrors, servers: RelayServer[]): string {
  const ssh = servers.filter(server => server.host);
  const saved = ssh.length ? `<div class="pandaos-relay-field"><label for="pandaos-relay-saved">Saved PandaOS server</label><select id="pandaos-relay-saved"><option value="">Choose a saved server…</option>`
    + ssh.map(server => `<option value="${escape(server.id)}">${escape(server.name || server.host)} · ${escape(`${server.user ? `${server.user}@` : ''}${server.host}:${server.port}`)}</option>`).join('') + '</select></div>' : '';
  return `<form class="pandaos-relay-form" novalidate>
      <fieldset class="pandaos-relay-via"><legend>How PandaCode reaches your server</legend>
        ${viaOption('ssh', form.via, 'SSH (recommended)', 'No code needed: PandaCode logs in with your SSH key, then you approve from the browser. Nothing is published.')}
        ${viaOption('url', form.via, 'HTTPS address', `Each new device must be approved on the server: run <code>${escape(approveCommand(undefined))}</code> there (the approval page shows the exact command) or use its desktop menu <strong>${APPROVE_MENU}</strong>, then type the code on the page.`)}
      </fieldset>
      <div class="pandaos-relay-group" data-relay-group="ssh"${form.via === 'ssh' ? '' : ' hidden'}>
        ${saved}
        <div class="pandaos-relay-ssh">
          ${field('host', 'Host', form.host, errors, 'type="text" placeholder="e.g. 203.0.113.10"')}
          ${field('user', 'User', form.user, errors, 'type="text" placeholder="e.g. panda"')}
          ${field('port', 'Port', form.port, errors, 'type="text" inputmode="numeric" maxlength="5"')}
        </div>
        <p class="pandaos-relay-note pandaos-relay-setup-offer">First time with this server? <button type="button" class="secondary-button pandaos-mini" data-relay-act="setup">Set up this server…</button> adds PandaCode’s own SSH key (with your password, once; never saved) and turns on the server’s relay, all from here.</p>
        <p class="pandaos-relay-note">Connecting itself signs in with an SSH key, never a password. Your user must be in the server’s <code>panda-connect</code> group (<code>panda</code> is by default). Anyone else needs the server’s HTTPS address and must be approved on the server each time a new device connects; HTTPS only works if the server set a public address.</p>
        ${advancedHtml(form, errors)}
      </div>
      <div class="pandaos-relay-group" data-relay-group="url"${form.via === 'url' ? '' : ' hidden'}>
        ${field('url', 'Relay address', form.url, errors, `type="url" inputmode="url" placeholder="e.g. https://relay.example.com"`, 'The address only, such as https://relay.example.com.')}
      </div>
      <div class="dialog-footer"><button type="button" class="secondary-button" data-relay-act="close">Cancel</button><button type="submit" class="primary-button">Continue</button></div>
    </form>`;
}
export function confirmHtml(form: RelayForm, status: RemoteStatus | undefined): string {
  const relay = status?.relay, onPandaOs = relay?.kind === 'pandaos';
  const custom = form.via === 'ssh' ? form.socket.trim() : '';
  const socket = custom ? ` (socket <code>${escape(custom)}</code>)` : '';
  const leaving = onPandaOs
    ? `<li>This computer leaves <strong>${escape(relay.name)}</strong>${status?.signedIn ? ' and is removed from its device list' : ''}.</li>`
    : status?.signedIn ? `<li>This computer is signed out of PandaCode Connect${status.account?.login ? ` (GitHub <strong>@${escape(status.account.login)}</strong>)` : ''} and removed from that device list. Your computers there stop seeing it.</li>`
      : '<li>This computer stops using PandaCode Connect (GitHub sign-in).</li>';
  return `<section class="pandaos-relay-panel" aria-labelledby="pandaos-relay-confirm-title">
      <h3 id="pandaos-relay-confirm-title" tabindex="-1">${onPandaOs ? 'Switch to another PandaOS relay?' : 'Switch away from PandaCode Connect?'}</h3>
      <ul class="pandaos-relay-points">
        <li>PandaCode connects through your server’s relay at <strong class="pandaos-relay-address">${escape(addressOf(form))}</strong>${form.via === 'ssh' ? ' over SSH' : ''}${socket}.</li>
        ${leaving}
        <li>${form.via === 'ssh' ? 'Your browser opens the server’s approval page through the tunnel. No code is needed: type the confirmation PandaCode shows, check the key fingerprint and approve.'
          : `Your browser opens the server’s approval page. This new device must be approved on the server: run <code>${PAIR_COMMAND}</code> with the request id the page shows (or use the desktop menu <strong>${APPROVE_MENU}</strong>), enter its code there, check the key fingerprint and approve.`}</li>
        <li>You can switch back any time in Settings → Connections → Remote access.</li>
      </ul>
      <div class="dialog-footer"><button type="button" class="secondary-button" data-relay-act="back">Back</button><button type="button" class="primary-button" data-relay-act="switch">Switch and open browser</button></div>
    </section>`;
}
/** Why an SSH request needs a code after all: PandaCode could not read the server's connect secret over SSH. */
export const SSH_NEEDS_CODE = 'PandaCode couldn’t read the server’s connect secret over SSH, so this request needs a code.';
/** What to do on the approval page, by the start reply's `codeless` (never by how the relay is reached): a codeless
 * page takes the confirmation this dialog shows; any other page needs the code from `approve` first. */
export function approvalText(pairing: Pick<RelayStart, 'codeless' | 'confirmation' | 'requestId' | 'via'> | undefined): string {
  const match = 'approve only if the page shows this computer’s device name and key fingerprint.';
  if (pairing?.codeless) return pairing.confirmation ? `No code is needed: type the confirmation ${pairing.confirmation} on the page, then ${match}` : `No code is needed: ${match}`;
  return `${pairing?.via === 'ssh' ? `${SSH_NEEDS_CODE} ` : ''}Enter the code from ${approveCommand(pairing?.requestId)} on your server, then ${match}`;
}
/** The waiting step's heading (and what the live region says first): the browser opened, or the user opens the page. */
export const waitingTitle = (pairing: RelayStart | undefined) => pairing && !pairing.opened ? 'Open the approval page' : 'Approve in your browser';
/** This computer as the approval page lists it, "Device" (its name) and "Key fingerprint": approve only if both match.
 * Nothing when the key is unknown (never a blank value to match). The relay ID is shown for information only (it names
 * the relay; anyone can read it). */
function fingerprintHtml(fingerprint: string, deviceName: string, relayId: string | undefined): string {
  const name = deviceName ? `<dt>Device</dt><dd data-relay-device-name>${escape(deviceName)}</dd>` : '';
  const what = deviceName ? 'this device name and key fingerprint. If either differs' : 'this key fingerprint. If it differs';
  const key = fingerprint ? `<div class="pandaos-relay-fingerprint" role="group" aria-labelledby="pandaos-relay-fp-label">
          <p id="pandaos-relay-fp-label">This computer</p>
          <dl class="pandaos-relay-device">${name}<dt>Key fingerprint</dt><dd><code class="pandaos-relay-fp" data-relay-key-fingerprint>${escape(fingerprint)}</code></dd></dl>
          <p>Approve only if the page shows ${what}, choose Cancel.</p></div>` : '';
  const relay = relayId ? `<p class="pandaos-relay-id"><span>Relay ID (for information)</span> <code data-relay-id>${escape(relayId)}</code></p>` : '';
  return key + relay;
}
/** A codeless page: type the confirmation shown here (only this dialog has it), then approve. The page grants nothing on the
 * server's own host: Control there right away takes root's `approveGrantCommand` instead of approving on the page. */
function codelessHowHtml(pairing: RelayStart): string {
  const confirmation = pairing.confirmation ? `<div class="pandaos-relay-confirmation" role="group" aria-labelledby="pandaos-relay-confirm-label">
          <p id="pandaos-relay-confirm-label">Confirmation for the page</p>
          <output class="pandaos-relay-confirm-code" data-relay-confirmation aria-describedby="pandaos-relay-confirm-label">${escape(pairing.confirmation)}</output>
          <p>Only this dialog shows it: type it on the page so only you can approve this request.</p></div>` : '';
  const command = approveGrantCommand(pairing.requestId);
  const grant = `<p>Approving on the page gives this computer no access to the server’s tasks yet. To give it Control right away (follow and steer the server’s tasks; starting new ones needs Full), run <code class="pandaos-relay-command">${escape(command)}</code> on the server as root instead of approving on the page.</p>
          <p class="pandaos-relay-copy-row">${copyButtonHtml(command, 'Copy the approve with Control command')}</p>`;
  return pairing.confirmation
    ? `<p>On <strong>${escape(pairing.name)}</strong>’s page, type the confirmation below, then approve this computer. No code is needed over SSH.</p>${confirmation}${grant}`
    : `<p>On <strong>${escape(pairing.name)}</strong>’s page, approve this computer. No code is needed over SSH.</p>`;
}
/** `device` is this computer (remote_status `device`): its fingerprint and name stand in when the start reply has none. */
export function waitingHtml(phase: 'starting' | 'waiting', pairing: RelayStart | undefined, expiresAt: number, icon: IconFn,
  device: { fingerprint?: string; name?: string } = {}): string {
  const starting = phase === 'starting' || !pairing;
  const time = expiresAt ? new Date(expiresAt).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) : '';
  const manual = !starting && !pairing.opened ? `<div class="pandaos-relay-link"><p>${pairing.openInTab ? 'Open the approval page in this browser:' : 'Your browser didn’t open. Open the approval page yourself:'}</p><a href="${escape(pairing.url)}" data-relay-act="open-url" class="pandaos-relay-url">${escape(pairing.url)}</a></div>` : '';
  const copyApprove = !starting && pairing.requestId ? `<p class="pandaos-relay-copy-row">${copyButtonHtml(approveCommand(pairing.requestId), 'Copy the approve command')}</p>` : '';
  const how = starting ? '' : pairing.codeless ? codelessHowHtml(pairing)
    : `<p>${pairing.via === 'ssh' ? `${escape(SSH_NEEDS_CODE)} ` : ''}On <strong>${escape(pairing.name)}</strong>’s page, enter the code from <code class="pandaos-relay-command">${escape(approveCommand(pairing.requestId))}</code> on your server, or from its desktop menu <strong>${APPROVE_MENU}</strong> (it approves only this request), then approve this computer.</p>${copyApprove}`;
  return `<section class="pandaos-relay-panel pandaos-relay-wait" aria-labelledby="pandaos-relay-wait-title" aria-busy="true">
      <div class="pandaos-relay-wait-head"><span class="pandaos-relay-spinner" aria-hidden="true"></span><h3 id="pandaos-relay-wait-title" tabindex="-1">${starting ? 'Checking the relay…' : escape(waitingTitle(pairing))}</h3></div>
      ${starting ? '<p>Making sure the address answers as a PandaOS relay.</p>'
        : `${how}${fingerprintHtml(keyFingerprintText(pairing.deviceFingerprint || device.fingerprint), (pairing.deviceName || device.name || '').trim(), pairing.fingerprint)}${manual}<p class="pandaos-relay-meta">${icon('clock')}<span>Waiting for approval. The request expires at ${escape(time)}.</span></p>`}
      <div class="dialog-footer"><button type="button" class="secondary-button" data-relay-act="cancel">Cancel</button></div>
    </section>`;
}
/** `setup`: the failure may mean the server is not set up yet (an SSH sign-in, a relay not turned on), so the footer
 * offers Set up this server (pandaos-server-setup.ts). */
export function errorHtml(failure: RelayFailure, icon: IconFn, setup = false): string {
  // The native text often says the title again ("The pairing request expired or was declined. Start again.").
  const detail = failure.detail.toLowerCase().startsWith(failure.title.toLowerCase()) ? '' : `<p>${escape(failure.detail)}</p>`;
  const learnMore = failure.learnMore ? `<p><a href="${escape(failure.learnMore.href)}" data-relay-act="learn" class="pandaos-relay-learn" target="_blank" rel="noopener noreferrer">${escape(failure.learnMore.label)}</a></p>` : '';
  return `<section class="pandaos-relay-panel" aria-labelledby="pandaos-relay-error-title">
      <div class="pandaos-relay-error" role="alert" data-kind="${failure.kind}">${icon('alert')}<div>
        <h3 id="pandaos-relay-error-title">${escape(failure.title)}</h3>${detail}<p>${escape(failure.hint)}</p>${learnMore}</div></div>
      <div class="dialog-footer"><button type="button" class="secondary-button" data-relay-act="edit">Edit address</button>${setup ? '<button type="button" class="secondary-button" data-relay-act="setup">Set up this server</button>' : ''}<button type="button" class="primary-button" data-relay-act="retry">Try again</button></div>
    </section>`;
}
/** What Control and Full mean on the server's host (grants.rs: `task.start` needs Full). */
export const CONTROL_MEANS = 'Control lets this computer follow and steer the server’s existing tasks and answer their approvals; starting new tasks there needs Full.';
/** The PandaOS desktop menu entry that changes a device's access on the server (named before the command). */
export const ACCESS_MENU = 'PandaCode Connect › Change device access';
/** The command that grants this computer access on the PandaOS server (its host serves nothing to an ungranted device).
 * Full by default: Control cannot start tasks, and starting tasks is what the Done step leads to. */
export const grantCommand = (deviceId: string | undefined, level: 'control' | 'full' = 'full') => `sudo panda-connect grant ${deviceId || '<device-id>'} ${level}`;
/** How to give this computer Full on the server: the desktop menu first, then the command with its copy button. */
const fullRoute = (deviceId: string | undefined) => ({
  text: `open its desktop menu <strong>${ACCESS_MENU}</strong>, pick this computer and choose <strong>Full</strong>, or run`,
  command: commandRowHtml(grantCommand(deviceId), 'Copy the grant Full command', ' data-relay-grant-command'),
});
/** How long `sudo panda-connect approve` keeps waiting in the server's terminal to grant the device it approved: the
 * code's 10 minutes plus panda-connect.sh's GRANT_EXTRA_SECONDS (300). Stopped (Ctrl-C) or past that, nothing is granted. */
const APPROVE_WAITS = 'about 15 minutes';
/** How Full is given at approval instead: `approve <request id> --grant full` (the next device, or a fresh request). */
const APPROVE_FULL_COMMAND = `${approveCommand(undefined)} --grant full`;
/** The server named under **Run on** (the computer menu of a new task); `button` chooses it there ('' when this app can't). */
function runOnParts(server: string, host: RelayServerHost | null | undefined, canRunOn: boolean): { text: string; button: string } {
  const button = host && canRunOn ? `<button type="button" class="secondary-button pandaos-relay-run-on" data-relay-act="run-on">Choose ${escape(server)} under Run on</button>` : '';
  return { text: `choose <strong>${escape(server)}</strong> under <strong>Run on</strong> (the computer menu of a new task)`, button };
}
/** The steps after pairing, by what the approval did. Each says plainly that Control follows and steers existing tasks
 * and that starting new ones needs Full (grants.rs), with the desktop menu first and then `grant <id> full`. After a
 * Control grant, Run on (where new tasks start) is named only for once this computer has Full. `granted`:
 * root's `approve <id> --grant control` already gave this computer Control on the server's own host (relay grant
 * offer, grants/offers.rs). Otherwise a codeless approval on the page granted nothing yet, and the server can grant
 * only a device it has seen with its key (grants/admin.rs refuses one it never saw or with no key on record; the desktop
 * menu hides it). With the Grant Control panel (`grant`, an SSH connect), the steps put it first: it reaches the server's
 * host over the relay itself before it grants (server_setup.rs `introduce`), then Full, then Run on. Without it, first
 * open the server from here, then grant. A code from `approve` grants Control once this computer first uses the
 * server, but only while that command still waits in the server's terminal and only at the level chosen there; an
 * unbound `pair` code grants nothing. `server` is the host's name (the relay names it) or the relay's. */
function grantNextHtml(deviceId: string | undefined, pairing: RelayStart | undefined, host: RelayServerHost | null | undefined, server: string, canRunOn: boolean, grant = '', panelGranted?: 'control' | 'full'): string {
  const id = deviceId ? `<p>This computer’s device ID: <code data-relay-device-id>${escape(deviceId)}</code></p>` : '';
  const runOn = runOnParts(server, host, canRunOn), full = fullRoute(deviceId);
  const button = runOn.button ? `<p>${runOn.button}</p>` : '';
  // The Grant panel already gave Full: nothing is left to grant anywhere, so the steps lead straight to Run on.
  if (grant && panelGranted === 'full') {
    return `<div class="pandaos-relay-next" data-relay-next>
        <h4>Next: start a task on ${escape(server)}</h4>${grant}
        <p data-relay-run-on>To start a task there, ${runOn.text}.</p>${button}${id}
      </div>`;
  }
  const steps = host?.granted
    ? `<h4>Next: follow and steer ${escape(server)}’s tasks</h4>
        <p><strong>${escape(server)}</strong> gave this computer Control when it was approved on the server: it can follow and steer the server’s existing tasks and answer their approvals, but it can’t start new tasks there.</p>
        <p data-relay-full>To start new tasks there, give this computer <strong>Full</strong>: on the server, ${full.text}</p>${full.command}
        <p data-relay-run-on>Once it has Full, ${runOn.text} to start a task there.</p>${button}`
    : pairing?.codeless && grant
      ? `<h4>Next: grant this computer access on the server</h4>
        <p data-relay-grant-first>First grant this computer access below: Control, or Full to also start new tasks there. ${CONTROL_MEANS}</p>${grant}
        <p data-relay-full>To start new tasks there, give this computer <strong>Full</strong>: on the server, ${full.text}</p>${full.command}
        <p data-relay-run-on>Once it has Full, ${runOn.text} to start a task there.</p>${button}`
    : pairing?.codeless
      ? `<h4>Next: open the server, then grant this computer there</h4>
        <ol><li>First ${runOn.text}. The server then lists this computer as waiting for approval: it can grant only a device that has opened it.${button}</li>
        <li>Then, on the server, grant this computer access. ${CONTROL_MEANS} For Full, ${full.text}${full.command}The server runs tasks for this computer only after that.</li></ol>`
      : `<h4>Next: check this computer’s access on the server</h4>
        <p>If you approved with <code>${PAIR_COMMAND}</code> (or the desktop menu’s Approve a request) and Control (<code>--grant control</code>), it grants this computer Control when it first reaches the server, but only while that command is still waiting in the server’s terminal (${APPROVE_WAITS}). ${CONTROL_MEANS}</p>
        <p data-relay-full>To start new tasks there, or if the server still shows this computer as waiting for approval (you chose no access, the command stopped waiting, or you used a code from <code>sudo panda-connect pair</code>, which grants nothing), ${full.text}</p>${full.command}
        <p>Approving with <code>${escape(APPROVE_FULL_COMMAND)}</code> instead gives Full right away.</p>
        <p data-relay-run-on>Once it has Full, ${runOn.text} to start a task there.</p>${button}`;
  // The panel sits inside the codeless steps; after an approval with a code it follows them.
  const after = pairing?.codeless && !host?.granted ? '' : grant;
  return `<div class="pandaos-relay-next" data-relay-next>
        ${steps}${id}
      </div>${after}`;
}
/** `canRunOn`: the app can choose a computer under Run on from here (the host passes `runOn`). `grant`: the Grant panel
 * (pandaos-server-setup-markup.ts `grantPanelHtml`), shown after an SSH approval that granted nothing. `panelGranted`: what
 * that panel already gave (Full: the steps no longer send the user elsewhere to grant Full). */
export function doneHtml(status: RelayFinish | undefined, pairing: RelayStart | undefined, icon: IconFn, canRunOn = false, grant = '', panelGranted?: 'control' | 'full'): string {
  const name = status?.relay?.name ?? pairing?.name ?? 'your PandaOS server', via = status?.relay?.via ?? pairing?.via ?? 'https';
  const host = status?.serverHost, server = host?.name || name;
  return `<section class="pandaos-relay-panel pandaos-relay-done" aria-labelledby="pandaos-relay-done-title">
      <div class="pandaos-relay-done-head">${icon('check')}<h3 id="pandaos-relay-done-title" tabindex="-1">Connected to ${escape(name)}</h3></div>
      <p>This computer now uses your PandaOS server’s relay over ${escape(viaText(via))}. Its devices are listed in Remote access.</p>
      ${grantNextHtml(status?.device?.id, pairing, host, server, canRunOn, grant, panelGranted)}
      <div class="dialog-footer"><button type="button" class="secondary-button" data-relay-act="close">Done</button><button type="button" class="primary-button" data-relay-act="devices">Show devices</button></div>
    </section>`;
}
