/** Browser preview for Connect to PandaOS (`remote_relay_*`, src-tauri/src/remote/relay_connect.rs): an in-memory
 * relay switch, no network. Tests steer it through window hooks:
 * - `__relayStartError`: `remote_relay_connect_start` rejects with this text (once).
 * - `__relayStartHold = true`: each start's reply waits until its resolver in `__relayStartReleases` (in call order)
 *   is called, so a test can let an older start answer after a newer one.
 * - Like relay_connect.rs, finish and cancel name the attempt (`attemptId`): a stale one never touches the current attempt.
 *   Cancel's reply carries `cancelled` (whether it ended the attempt). `__relayCommitBeforeCancel = true`: the approval
 *   lands and the switch commits just before the cancel, which then ends nothing (`cancelled: false`) and finish succeeds.
 * - `__relayOpened = false`: the browser did not open, so the dialog shows the approval link.
 * - `__relayManual`: `remote_relay_connect_finish` waits for `__relayApprove()` or `__relayFail(text)`;
 *   otherwise it approves after `__relayDelay` ms (default 400), or rejects with `__relayFinishError`.
 * - `__relayFingerprint`: the relay ID label the start reply carries (default `PREVIEW_RELAY_FINGERPRINT`).
 * - `__relayNoDeviceFingerprint = true`: the start reply leaves out `deviceFingerprint` (the dialog then uses remote_status's).
 * - `__relayNoSecret = true`: an SSH start is not codeless (the connect secret could not be read), so its page needs a code.
 * - The finish reply names the server's host (`serverHost`, the preview's Home NAS), granted Control after a codeless
 *   approval; `__relayGranted = false` makes it ungranted (approved on the page, which grants nothing), `__relayServerHost = null`
 *   leaves it out.
 * - `__relayHostKey = 'unknown' | 'changed'`: an SSH start fails at the host key (`host_key_unknown:` or
 *   `host_key_changed:`) until the key is trusted; `remote_relay_host_key_scan` answers with that status
 *   (`__relayHostKeyScanError` fails the scan once, `__relayHostKeyHold = true` holds it until `__relayHostKeyRelease()`),
 *   and `remote_relay_host_key_trust` clears an unknown key (`__relayHostKeyTrustError` fails it once).
 *   A changed key is replaceable (`remote_relay_host_key_replace` with the scan id and the shown fingerprint clears it)
 *   unless `__relayHostKeyBlocker` names why not (a system-wide file, say); `__relayHostKeyReplaceError` fails one replace.
 *   The replace takes what the user typed (`typed`): at least the last 8 characters of the fingerprint, else
 *   `host_key_mismatch:` as host_key.rs `typed_matches` answers.
 * - Set up this server (`remote_relay_setup_*`) is answered by preview-relay-setup.ts, with its own hooks.
 * Every call is recorded in `__relayCalls` as `{ command, args }`.
 * The commands it answers are `PREVIEW_RELAY_COMMANDS`; tests/pandaos-relay-commands.test.mjs checks that list against
 * the Tauri invoke handler in src-tauri/src/lib.rs, both ways. */
import type { RelayEndpoint, RelayServerHost, RelayStart } from './pandaos-connect-relay-markup';
import type { HostKeyScan } from './pandaos-host-key';
import type { RemoteRelay } from './remote-types';

interface Relay { name: string; via: RemoteRelay['via']; address: string }
export interface PreviewRelayHost {
  emit(name: string, payload: unknown): void;
  /** Makes the preview account signed in (on a PandaOS relay) or signed out (back on PandaCode Connect). */
  switchTo(signedIn: boolean): void;
  status(): unknown;
}

/** Every `remote_relay_*` command this preview implements (and so the native side must register). */
export const PREVIEW_RELAY_COMMANDS = [
  'remote_relay_connect_start', 'remote_relay_connect_finish', 'remote_relay_connect_cancel', 'remote_relay_reset',
  'remote_relay_host_key_scan', 'remote_relay_host_key_trust', 'remote_relay_host_key_replace',
  // preview-relay-setup.ts PREVIEW_SETUP_COMMANDS (loaded on first use, so this module imports nothing at run time).
  'remote_relay_setup_key', 'remote_relay_setup_install', 'remote_relay_setup_relay', 'remote_relay_setup_grant',
] as const;
/** The SSH host key fingerprint the preview server presents. */
export const PREVIEW_HOST_KEY_FINGERPRINT = 'SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU';
const HOST_KEY_SCAN_ID = 'previewscan0123456789abcdef';
/** auth.rs `relay_fingerprint` format: 16 bytes of SHA-256(relay id), upper-case hex in groups of four. */
export const PREVIEW_RELAY_FINGERPRINT = '3F2A 91C0 7B44 E5D8 0A6C 1F93 B27E 4D05';
const PREVIEW_RELAY_ID = '0123456789abcdef0123456789abcdef';
const CONNECT: RemoteRelay = { kind: 'connect', name: 'PandaCode Connect', via: 'https', address: null };
const EXPIRES_IN = 600;
/** relay_connect.rs `deviceFingerprint`: this computer's key fingerprint, upper-case hex in groups of four. */
const keyFingerprint = (hex: string | undefined) => (hex ?? '').toUpperCase().match(/.{1,4}/g)?.join(' ') ?? '';
/** The confirmation a codeless preview request asks for. */
export const PREVIEW_CONFIRMATION = 'K7Q-4XM';
/** The server's own host the preview relay names (a device the preview account lists, so Run on can choose it). */
export const PREVIEW_SERVER_HOST = { id: 'dev-nas', name: 'Home NAS' } as const;
let active: Relay | undefined, pending: Relay | undefined, pendingCodeless = false, waiting: { reject(error: Error): void } | undefined;
/** The current attempt (relay_connect.rs `relay_attempt`): the latest start's `attemptId`, until it ends. */
let currentAttempt: string | undefined;
const CANCELLED = 'Connecting to PandaOS was cancelled.';
/** A call naming an attempt that is no longer current (no id: the preview's own older callers, always current). */
const stale = (args: Record<string, any>) => typeof args.attemptId === 'string' && args.attemptId !== currentAttempt;

/** `serverHost` of the finish reply (relay_connect.rs `finish_reply`), steered by the window hooks above. */
function serverHost(codeless: boolean): RelayServerHost | null {
  const w = window as any;
  if (w.__relayServerHost === null) return null;
  return { ...PREVIEW_SERVER_HOST, granted: codeless && w.__relayGranted !== false };
}

export const previewRelayView = (): RemoteRelay => active ? { kind: 'pandaos', ...active } : CONNECT;
export const previewRelayConnecting = () => Boolean(pending);
export const previewOnPandaOs = () => Boolean(active);

function relayOf(endpoint: RelayEndpoint | undefined): Relay {
  if (endpoint?.kind === 'url' && typeof endpoint.url === 'string' && endpoint.url.trim()) {
    const url = endpoint.url.includes('://') ? endpoint.url.trim() : `https://${endpoint.url.trim()}`;
    const parsed = new URL(url);
    return { name: parsed.host, via: parsed.protocol === 'http:' ? 'http' : 'https', address: parsed.origin };
  }
  if (endpoint?.kind === 'ssh' && endpoint.host) {
    return { name: endpoint.host, via: 'ssh', address: `${endpoint.user ? `${endpoint.user}@` : ''}${endpoint.host}:${endpoint.port}` };
  }
  throw new Error('Enter the PandaOS relay’s https:// address, or an SSH host, user and port.');
}

function finish(host: PreviewRelayHost): Promise<unknown> {
  const w = window as any, relay = pending, codeless = pendingCodeless;
  if (!relay) return Promise.reject(new Error('Start connecting to PandaOS first.'));
  return new Promise((resolve, reject) => {
    let timer = 0;
    const settle = (error?: string) => {
      window.clearTimeout(timer);
      waiting = undefined; w.__relayApprove = undefined; w.__relayFail = undefined;
      if (pending === relay) pending = undefined;
      if (error) { host.emit('remote://status', host.status()); reject(new Error(error)); return; }
      active = relay;
      host.switchTo(true);
      resolve({ ...(host.status() as object), serverHost: serverHost(codeless) });
    };
    waiting = { reject: error => { window.clearTimeout(timer); waiting = undefined; reject(error); } };
    w.__relayApprove = () => settle();
    w.__relayFail = (error: string) => settle(error);
    if (w.__relayManual) return;
    const failure = w.__relayFinishError as string | undefined;
    timer = window.setTimeout(() => settle(failure), w.__relayDelay ?? 400);
  });
}

function cancel(): void {
  pending = undefined; currentAttempt = undefined;
  waiting?.reject(new Error(CANCELLED));
  const w = window as any;
  w.__relayApprove = undefined; w.__relayFail = undefined;
}

/** `remote_relay_host_key_scan` (host_key.rs `reply`) for the `__relayHostKey` status. */
async function scanHostKey(endpoint: RelayEndpoint | undefined): Promise<HostKeyScan> {
  const w = window as any;
  if (endpoint?.kind !== 'ssh' || !endpoint.host) throw new Error('Enter the server’s SSH host, user and port.');
  if (w.__relayHostKeyHold) await new Promise<void>(resolve => { w.__relayHostKeyRelease = resolve; });
  const error = w.__relayHostKeyScanError as string | undefined;
  if (error) { w.__relayHostKeyScanError = undefined; throw new Error(error); }
  const name = endpoint.port === 22 ? endpoint.host : `[${endpoint.host}]:${endpoint.port}`;
  const status = w.__relayHostKey === 'changed' ? 'changed' : w.__relayHostKey === 'unknown' ? 'unknown' : 'known';
  const blocker = (w.__relayHostKeyBlocker as string | undefined) ?? null;
  const replaceable = status === 'changed' && !blocker;
  return {
    status, scanId: status === 'unknown' || replaceable ? HOST_KEY_SCAN_ID : null, host: name, keyType: 'ED25519', algorithm: 'ssh-ed25519',
    fingerprint: PREVIEW_HOST_KEY_FINGERPRINT, knownHostsFile: '~/.ssh/known_hosts', conflicts: status === 'changed' ? ['~/.ssh/known_hosts:3'] : [],
    removeCommand: `ssh-keygen -R "${name}"`, replaceable, replaceBlocker: status === 'changed' ? blocker : null,
  };
}
/** `remote_relay_host_key_replace`: only a replaceable changed key, and only with the fingerprint the scan showed. */
function replaceHostKey(scanId: unknown, typed: unknown): unknown {
  const w = window as any;
  const error = w.__relayHostKeyReplaceError as string | undefined;
  if (error) { w.__relayHostKeyReplaceError = undefined; throw new Error(error); }
  if (scanId !== HOST_KEY_SCAN_ID || w.__relayHostKey !== 'changed' || w.__relayHostKeyBlocker) throw new Error('That host key check expired. Check the server’s key again.');
  // host_key.rs `typed_matches`: spaces and a `SHA256:` prefix dropped, then at least 8 characters ending the fingerprint.
  const end = typeof typed === 'string' ? typed.replace(/\s+/g, '').replace(/^sha256:/i, '') : '';
  if (end.length < 8) throw new Error('host_key_mismatch: Type at least the last 8 characters of the fingerprint panda-connect info prints on the server.');
  if (!PREVIEW_HOST_KEY_FINGERPRINT.slice('SHA256:'.length).endsWith(end)) {
    throw new Error('host_key_mismatch: That is not the end of the key the server sent. Check what panda-connect info prints on the server’s own console; if it really differs, someone may be intercepting the connection, so don’t replace the key.');
  }
  w.__relayHostKey = undefined;
  return { host: 'replaced', keyType: 'ED25519', fingerprint: PREVIEW_HOST_KEY_FINGERPRINT, knownHostsFile: '~/.ssh/known_hosts', removed: ['~/.ssh/known_hosts:3'] };
}
function trustHostKey(scanId: unknown): unknown {
  const w = window as any;
  const error = w.__relayHostKeyTrustError as string | undefined;
  if (error) { w.__relayHostKeyTrustError = undefined; throw new Error(error); }
  if (scanId !== HOST_KEY_SCAN_ID || w.__relayHostKey !== 'unknown') throw new Error('That host key check expired. Check the server’s key again.');
  w.__relayHostKey = undefined;
  return { host: 'trusted', keyType: 'ED25519', fingerprint: PREVIEW_HOST_KEY_FINGERPRINT, knownHostsFile: '~/.ssh/known_hosts' };
}

export function previewRelay(command: string, args: Record<string, any>, host: PreviewRelayHost): unknown {
  const w = window as any;
  (w.__relayCalls ??= []).push({ command, args: structuredClone(args) });
  switch (command) {
    case 'remote_relay_connect_start': {
      cancel();
      const error = w.__relayStartError as string | undefined;
      if (error) { w.__relayStartError = undefined; throw new Error(error); }
      if (args.endpoint?.kind === 'ssh' && w.__relayHostKey === 'unknown') throw new Error('host_key_unknown: This computer has not seen the server’s SSH host key yet, so SSH stopped before signing in.');
      if (args.endpoint?.kind === 'ssh' && w.__relayHostKey === 'changed') throw new Error('host_key_changed: The server’s SSH host key is not the one this computer saved, so SSH stopped before signing in.');
      const relay = relayOf(args.endpoint);
      const requestId = 'pr'.padEnd(43, 'Q');
      const base = relay.via === 'ssh' ? 'http://127.0.0.1:47123' : relay.address;
      pending = relay;
      currentAttempt = typeof args.attemptId === 'string' ? args.attemptId : undefined;
      pendingCodeless = relay.via === 'ssh' && !w.__relayNoSecret;
      host.emit('remote://status', host.status());
      const reply = {
        requestId, url: `${base}/connect?request=${requestId}`, expiresIn: EXPIRES_IN, name: relay.name, via: relay.via, opened: w.__relayOpened ?? true,
        codeless: pendingCodeless, confirmation: pendingCodeless ? PREVIEW_CONFIRMATION : null,
        relayId: PREVIEW_RELAY_ID, fingerprint: (w.__relayFingerprint as string | undefined) ?? PREVIEW_RELAY_FINGERPRINT,
        ...(w.__relayNoDeviceFingerprint ? {} : { deviceFingerprint: keyFingerprint((host.status() as { device?: { fingerprint?: string } }).device?.fingerprint) }),
        deviceName: (host.status() as { device?: { name?: string } }).device?.name,
      } satisfies RelayStart;
      if (!w.__relayStartHold) return reply;
      return new Promise(resolve => { (w.__relayStartReleases ??= []).push(() => resolve(reply)); });
    }
    case 'remote_relay_connect_finish': return stale(args) ? Promise.reject(new Error(CANCELLED)) : finish(host);
    case 'remote_relay_host_key_scan': return scanHostKey(args.endpoint);
    case 'remote_relay_host_key_trust': return trustHostKey(args.scanId);
    case 'remote_relay_host_key_replace': return replaceHostKey(args.scanId, args.typed);
    case 'remote_relay_setup_key': case 'remote_relay_setup_install': case 'remote_relay_setup_relay': case 'remote_relay_setup_grant':
      return import('./preview-relay-setup').then(setup => setup.previewRelaySetup(command, args, host.emit));
    case 'remote_relay_connect_cancel': {
      const reply = (cancelled: boolean) => ({ ...(host.status() as object), cancelled });
      if (stale(args)) return reply(false);
      if (w.__relayCommitBeforeCancel && w.__relayApprove) {
        // The switch committed first (relay_connect.rs ended the attempt): this cancel ends nothing.
        w.__relayApprove(); currentAttempt = undefined;
        return reply(false);
      }
      cancel(); host.emit('remote://status', host.status()); return reply(true);
    }
    case 'remote_relay_reset':
      cancel();
      if (active) { active = undefined; host.switchTo(false); }
      return host.status();
    default: throw new Error(`Unknown preview command: ${command}`);
  }
}
