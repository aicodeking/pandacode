/* Connect to PandaOS over SSH: confirming the server's SSH host key in the dialog (docs/pandaos.md "Trusting the
 * server's SSH host key"). The tunnel's ssh never accepts a new key by itself (BatchMode), so a fresh or reinstalled
 * server stops with `host_key_unknown:` or `host_key_changed:` (src-tauri/src/remote/tunnel.rs). The dialog then asks
 * the native side to fetch the key (`remote_relay_host_key_scan`), shows its SHA256 fingerprint to compare with what
 * `panda-connect info` prints on the server, and only the user's Trust click adds it (`remote_relay_host_key_trust`, by scan id) before
 * connecting again. A changed key is replaced only after a second, explicit confirmation: the user types (or pastes) at
 * least the last MIN_TYPED_FINGERPRINT characters of the new fingerprint as `panda-connect info` prints it on the server
 * (`remote_relay_host_key_replace`, by scan id and what was typed); the native side checks them against the scanned key
 * (`host_key_mismatch:` when they differ) and removes the stale entry itself.
 * Where it can't (an entry in a system-wide file or a wildcard entry), the dialog says why and shows manual steps.
 * Pure state machine and markup; nothing reads the DOM. */
import { escape } from './dom';

type IconFn = (name: string, cls?: string) => string;
export type HostKeyReported = 'unknown' | 'changed';
/** `remote_relay_host_key_scan`'s reply (src-tauri/src/remote/host_key.rs `reply`). */
export interface HostKeyScan {
  status: 'unknown' | 'known' | 'changed' | 'revoked';
  /** For `unknown`: what `remote_relay_host_key_trust` takes; for a replaceable `changed`: what `remote_relay_host_key_replace` takes. */
  scanId: string | null;
  /** The name known_hosts stores (`host`, `[host]:port`, or a HostKeyAlias). */
  host: string;
  keyType: string;
  algorithm: string;
  fingerprint: string;
  knownHostsFile: string;
  /** For `changed`/`revoked`: the `file:line` entries that hold another key. */
  conflicts: string[];
  removeCommand: string;
  /** `changed` only: PandaCode can remove the saved entries itself once the user confirms the new key. */
  replaceable?: boolean;
  /** `changed` only, when not replaceable: why not (a system-wide file, a wildcard entry). */
  replaceBlocker?: string | null;
}
/** The flow, from the failed connect to a retry:
 * scanning → confirm → trusting → trusted (connect again), or scanning → trusted when the key is already trusted;
 * a changed key: scanning → changed → replace-confirm → replacing → trusted, only when the scan says it is replaceable.
 * `changed` and `failed` offer Check again. `reported` is what ssh said, and it sticks: once ssh reported a changed key,
 * no later scan can offer Trust (adding a key beside the old one); only Replace, after the second confirmation. */
export type HostKeyState =
  | { step: 'scanning'; reported: HostKeyReported }
  | { step: 'confirm'; reported: 'unknown'; scan: HostKeyScan }
  | { step: 'trusting'; reported: 'unknown'; scan: HostKeyScan }
  | { step: 'trusted'; reported: HostKeyReported; scan: HostKeyScan }
  | { step: 'changed'; reported: HostKeyReported; scan?: HostKeyScan }
  | { step: 'replace-confirm'; reported: HostKeyReported; scan: HostKeyScan; typed?: string; error?: string }
  | { step: 'replacing'; reported: HostKeyReported; scan: HostKeyScan; typed: string }
  | { step: 'failed'; reported: HostKeyReported; message: string };
export type HostKeyEvent =
  | { type: 'scanned'; scan: HostKeyScan }
  | { type: 'scan-failed'; message: string }
  | { type: 'trust' }
  | { type: 'trusted' }
  | { type: 'trust-failed'; message: string }
  | { type: 'rescan' }
  | { type: 'review-replace' }
  | { type: 'back' }
  | { type: 'replace'; typed: string }
  | { type: 'replaced' }
  | { type: 'replace-failed'; message: string };

/** Whether the changed key on screen may be replaced from the app (the native side offered a scan id for it). */
export const canReplace = (scan: HostKeyScan | undefined): boolean =>
  !!scan && scan.status === 'changed' && scan.replaceable === true && !!scan.scanId;

export const HOST_KEY_UNKNOWN = 'host_key_unknown';
export const HOST_KEY_CHANGED = 'host_key_changed';
/** A replace refused because the typed characters are too few or not the end of the scanned key (host_key.rs). */
export const HOST_KEY_MISMATCH = 'host_key_mismatch';
/** The fewest characters of the new fingerprint the user types before a saved key is replaced (host_key.rs MIN_TYPED_FINGERPRINT). */
export const MIN_TYPED_FINGERPRINT = 8;
/** What the user typed, as the native side reads it: spaces dropped, an optional `SHA256:` prefix too. */
export const typedFingerprint = (typed: string): string => typed.replace(/\s+/g, '').replace(/^sha256:/i, '');
const TOO_SHORT = `Type at least the last ${MIN_TYPED_FINGERPRINT} characters of the fingerprint panda-connect info prints on the server.`;
/** The kind prefix of a native error, without it: `relay_permission: …` → ['relay_permission', '…']. */
export function splitKind(text: string): [string | undefined, string] {
  const match = /^([a-z][a-z_]*):\s+([\s\S]*)$/.exec(text);
  return match ? [match[1], match[2]] : [undefined, text];
}
/** The host-key flow a failed connect starts, if ssh stopped at the host key. */
export function hostKeyStart(text: string): HostKeyState | undefined {
  const [kind] = splitKind(text);
  return kind === HOST_KEY_UNKNOWN ? { step: 'scanning', reported: 'unknown' }
    : kind === HOST_KEY_CHANGED ? { step: 'scanning', reported: 'changed' } : undefined;
}

export function hostKeyNext(state: HostKeyState, event: HostKeyEvent): HostKeyState {
  const { reported } = state;
  switch (event.type) {
    case 'scanned': {
      if (state.step !== 'scanning') return state;
      const { scan } = event;
      if (reported === 'changed' || scan.status === 'changed' || scan.status === 'revoked') return { step: 'changed', reported, scan };
      if (scan.status === 'known') return { step: 'trusted', reported, scan };
      return scan.scanId ? { step: 'confirm', reported: 'unknown', scan } : { step: 'failed', reported, message: 'The server’s SSH key could not be checked.' };
    }
    case 'scan-failed': return state.step === 'scanning' ? { step: 'failed', reported, message: event.message } : state;
    // Only a key the user is looking at can be trusted; a changed key never.
    case 'trust': return state.step === 'confirm' ? { step: 'trusting', reported: 'unknown', scan: state.scan } : state;
    case 'trusted': return state.step === 'trusting' ? { step: 'trusted', reported, scan: state.scan } : state;
    case 'trust-failed': {
      if (state.step !== 'trusting') return state;
      return splitKind(event.message)[0] === HOST_KEY_CHANGED ? { step: 'changed', reported, scan: { ...state.scan, status: 'changed' } }
        : { step: 'failed', reported, message: splitKind(event.message)[1] };
    }
    case 'rescan': return state.step === 'changed' || state.step === 'failed' || state.step === 'confirm' || state.step === 'replace-confirm' ? { step: 'scanning', reported } : state;
    // Replacing takes two clicks on a key the user is looking at: Replace… shows the fingerprint again, then the confirm.
    case 'review-replace': return state.step === 'changed' && state.scan && canReplace(state.scan) ? { step: 'replace-confirm', reported, scan: state.scan } : state;
    case 'back': return state.step === 'replace-confirm' ? { step: 'changed', reported, scan: state.scan } : state;
    // The typed end of the fingerprint goes to the native side, which compares it with the scanned key.
    case 'replace': {
      if (state.step !== 'replace-confirm') return state;
      return typedFingerprint(event.typed).length < MIN_TYPED_FINGERPRINT
        ? { step: 'replace-confirm', reported, scan: state.scan, typed: event.typed, error: TOO_SHORT }
        : { step: 'replacing', reported, scan: state.scan, typed: event.typed };
    }
    case 'replaced': return state.step === 'replacing' ? { step: 'trusted', reported, scan: state.scan } : state;
    case 'replace-failed': {
      if (state.step !== 'replacing') return state;
      const [kind, text] = splitKind(event.message);
      // The typed characters are not the end of the scanned key: type them again (the scan is still valid).
      if (kind === HOST_KEY_MISMATCH) return { step: 'replace-confirm', reported, scan: state.scan, typed: state.typed, error: text };
      // Refused by the native side (revoked, or the saved entry can't be edited after all): the warning, without Replace.
      return kind === HOST_KEY_CHANGED ? { step: 'changed', reported, scan: { ...state.scan, replaceable: false, scanId: null, replaceBlocker: text } }
        : { step: 'failed', reported, message: text };
    }
  }
}

/** What prints the server's SSH host key fingerprints on PandaOS (with the relay's details). */
export const INFO_COMMAND = 'panda-connect info';
/** The PandaOS desktop menu entry that shows the same fingerprints (components/desktop/bin/panda-menu `connect`): named
 * first, since it needs no terminal. An older PandaOS has neither it nor `panda-connect info`: then `ssh-keygen -lf`. */
export const HOST_KEY_MENU = 'PandaCode Connect › SSH host key fingerprint';
/** The server-side public key file whose fingerprint `ssh-keygen -lf` shows for this key type. */
export const serverKeyFile = (keyType: string) =>
  `/etc/ssh/ssh_host_${keyType === 'RSA' ? 'rsa' : keyType === 'ECDSA' ? 'ecdsa' : 'ed25519'}_key.pub`;
/** What the live region says for a step. */
export function hostKeyAnnouncement(state: HostKeyState): string {
  switch (state.step) {
    case 'scanning': return 'Checking the server’s SSH key…';
    case 'confirm': return `Compare the ${state.scan.keyType} key fingerprint with the one your server shows (its desktop menu ${HOST_KEY_MENU}, or panda-connect info) before you trust it.`;
    case 'trusting': return 'Saving the server’s SSH key…';
    case 'trusted': return 'The server’s SSH key is trusted. Connecting again…';
    case 'changed': return canReplace(state.scan)
      ? 'Warning: the server’s SSH key has changed. Compare the new fingerprint with the server before you replace the saved key.'
      : 'Warning: the server’s SSH key has changed. PandaCode can’t replace the saved key itself.';
    case 'replace-confirm': return state.error
      ?? `To replace the saved key, type the last ${MIN_TYPED_FINGERPRINT} or more characters of the ${state.scan.keyType} fingerprint panda-connect info prints on your server.`;
    case 'replacing': return 'Replacing the saved SSH key…';
    case 'failed': return `Couldn’t check the server’s SSH key. ${state.message}`;
  }
}
/** Where focus lands for each step. */
export const HOST_KEY_FOCUS: Record<HostKeyState['step'], string> = {
  scanning: '[data-relay-act="edit"]', confirm: '#pandaos-relay-hostkey-title', trusting: '[data-relay-act="edit"]',
  trusted: '[data-relay-act="edit"]', changed: '#pandaos-relay-hostkey-title', failed: '[data-relay-act="hostkey-rescan"]',
  'replace-confirm': '#pandaos-relay-hk-typed', replacing: '[data-relay-act="edit"]',
};

function fingerprintBox(scan: HostKeyScan, label: string): string {
  return `<div class="pandaos-relay-fingerprint" role="group" aria-labelledby="pandaos-relay-hk-label">
          <p id="pandaos-relay-hk-label">${escape(label)}</p><code class="pandaos-relay-fp" data-hostkey-fingerprint>${escape(scan.fingerprint)}</code></div>`;
}
const footer = (buttons: string) => `<div class="dialog-footer">${buttons}</div>`;
const editButton = (text = 'Cancel') => `<button type="button" class="secondary-button" data-relay-act="edit">${text}</button>`;
const busy = (title: string, text: string) => `<section class="pandaos-relay-panel pandaos-relay-wait" aria-labelledby="pandaos-relay-hostkey-title" aria-busy="true">
      <div class="pandaos-relay-wait-head"><span class="pandaos-relay-spinner" aria-hidden="true"></span><h3 id="pandaos-relay-hostkey-title" tabindex="-1">${title}</h3></div>
      <p>${text}</p>${footer(editButton())}</section>`;

/** What trusting the key leads to: connecting, or going on with Set up this server (the dialog's setup step asked). */
export type HostKeyPurpose = 'connect' | 'setup';
const AFTER_TRUST: Record<HostKeyPurpose, { button: string; then: string; trusted: string }> = {
  connect: { button: 'Trust and connect', then: 'connects', trusted: 'Connecting again…' },
  setup: { button: 'Trust and continue', then: 'continues setting up the server', trusted: 'Continuing the setup…' },
};

function confirmStep(scan: HostKeyScan, trusting: boolean, purpose: HostKeyPurpose): string {
  const after = AFTER_TRUST[purpose];
  return `<section class="pandaos-relay-panel pandaos-relay-hostkey" aria-labelledby="pandaos-relay-hostkey-title" aria-describedby="pandaos-relay-hostkey-why"${trusting ? ' aria-busy="true"' : ''}>
      <h3 id="pandaos-relay-hostkey-title" tabindex="-1">Check the server’s SSH key</h3>
      <p id="pandaos-relay-hostkey-why">This computer hasn’t connected to <strong>${escape(scan.host)}</strong> over SSH before. Make sure it is really your server:
        on the server, open its desktop menu <strong>${HOST_KEY_MENU}</strong> (or run <code>${INFO_COMMAND}</code>) and compare the SSH host key fingerprint it shows with this one.</p>
      ${fingerprintBox(scan, `${scan.keyType} key fingerprint`)}
      <p class="pandaos-relay-note" data-hostkey-fallback>On an older PandaOS without that menu entry or <code>${INFO_COMMAND}</code>, run <code>ssh-keygen -lf ${escape(serverKeyFile(scan.keyType))}</code> on the server instead. Trust the key only if every character matches. PandaCode then adds it to <code>${escape(scan.knownHostsFile)}</code> and ${after.then}.</p>
      ${footer(`${editButton()}<button type="button" class="primary-button" data-relay-act="hostkey-trust"${trusting ? ' disabled' : ''}>${trusting ? 'Saving…' : after.button}</button>`)}
    </section>`;
}
function changedStep(state: Extract<HostKeyState, { step: 'changed' }>, icon: IconFn): string {
  const scan = state.scan, keyFile = serverKeyFile(scan?.keyType ?? 'ED25519');
  const entries = scan?.conflicts.length ? `<p>Saved key: <code>${scan.conflicts.map(escape).join('</code>, <code>')}</code>.</p>` : '';
  const replaceable = canReplace(scan);
  const why = replaceable
    ? 'That is expected after a reinstall, but it can also mean someone is intercepting the connection. PandaCode replaces the saved key only after you confirm the new one is your server’s.'
    : 'That is expected after a reinstall, but it can also mean someone is intercepting the connection.';
  const check = `On the server, open its desktop menu <strong>${HOST_KEY_MENU}</strong> or run <code>${INFO_COMMAND}</code> (on an older PandaOS without either, <code>ssh-keygen -lf ${escape(keyFile)}</code>) and check that it shows the fingerprint above.`;
  const steps = replaceable
    ? `<ol class="pandaos-relay-points pandaos-relay-steps">
        <li>${check}</li>
        <li>Only if it matches, choose Replace saved key. PandaCode removes the old entry (keeping a copy in <code>${escape(scan?.knownHostsFile ?? '~/.ssh/known_hosts')}.old</code>) and saves the new key.</li>
      </ol>`
    : `${scan?.replaceBlocker ? `<p data-hostkey-blocker>PandaCode can’t replace it here: ${escape(scan.replaceBlocker)}</p>` : ''}
      <ol class="pandaos-relay-points pandaos-relay-steps">
        <li>${check}</li>
        <li>Only if it matches, remove the old key on this computer in a terminal: <code>${escape(scan?.removeCommand ?? 'ssh-keygen -R <host>')}</code></li>
        <li>Choose Check again, then trust the new key.</li>
      </ol>`;
  const action = replaceable
    ? `<button type="button" class="secondary-button" data-relay-act="hostkey-rescan">Check again</button><button type="button" class="primary-button" data-relay-act="hostkey-review-replace">Replace saved key…</button>`
    : `<button type="button" class="primary-button" data-relay-act="hostkey-rescan">Check again</button>`;
  return `<section class="pandaos-relay-panel pandaos-relay-hostkey" aria-labelledby="pandaos-relay-hostkey-title">
      <div class="pandaos-relay-error" role="alert" data-kind="host-key-changed">${icon('alert')}<div>
        <h3 id="pandaos-relay-hostkey-title" tabindex="-1">The server’s SSH key has changed</h3>
        <p>This computer saved a different key for <strong>${escape(scan?.host ?? 'this server')}</strong>. ${why}</p>${entries}
      </div></div>
      ${scan ? fingerprintBox(scan, `Key the server sends now (${scan.keyType})`) : ''}
      ${steps}
      ${footer(`${editButton('Edit address')}${action}`)}
    </section>`;
}
/**
 * The second, explicit confirmation before a saved key is replaced: the user types the end of the fingerprint the
 * server's own console prints (it is not repeated here, so it is read there), and sees what will change.
 */
function replaceStep(scan: HostKeyScan, replacing: boolean, typed = '', error?: string): string {
  const saved = scan.conflicts.length ? ` (<code>${scan.conflicts.map(escape).join('</code>, <code>')}</code>)` : '';
  const describedBy = error ? 'pandaos-relay-hk-typed-help pandaos-relay-hk-typed-error' : 'pandaos-relay-hk-typed-help';
  return `<section class="pandaos-relay-panel pandaos-relay-hostkey" aria-labelledby="pandaos-relay-hostkey-title" aria-describedby="pandaos-relay-hostkey-why"${replacing ? ' aria-busy="true"' : ''}>
      <h3 id="pandaos-relay-hostkey-title" tabindex="-1">Replace the saved SSH key?</h3>
      <p id="pandaos-relay-hostkey-why">On the server’s own console, run <code>${INFO_COMMAND}</code> and find the ${escape(scan.keyType)} SSH host key fingerprint for <strong>${escape(scan.host)}</strong>. Type (or paste) its last ${MIN_TYPED_FINGERPRINT} or more characters below: PandaCode replaces the saved key only if they match the key the server sends now. If they don’t, someone may be intercepting the connection: go back and don’t replace it.</p>
      <div class="pandaos-relay-field">
        <label for="pandaos-relay-hk-typed">End of the ${escape(scan.keyType)} fingerprint from ${INFO_COMMAND}</label>
        <input type="text" id="pandaos-relay-hk-typed" autocomplete="off" autocapitalize="off" spellcheck="false" placeholder="e.g. the last ${MIN_TYPED_FINGERPRINT} characters, case matters" aria-describedby="${describedBy}"${error ? ' aria-invalid="true"' : ''} value="${escape(typed)}"${replacing ? ' disabled' : ''}>
        <p class="pandaos-relay-note" id="pandaos-relay-hk-typed-help">Letters are case-sensitive; spaces and a leading <code>SHA256:</code> are ignored.</p>
        <small class="pandaos-relay-field-error" id="pandaos-relay-hk-typed-error" data-hostkey-typed-error>${error ? escape(error) : ''}</small>
      </div>
      <p class="pandaos-relay-note">PandaCode removes the old key for this server${saved} from <code>${escape(scan.knownHostsFile)}</code>, keeps the previous file as <code>${escape(scan.knownHostsFile)}.old</code>, saves the new key and connects.</p>
      ${footer(`<button type="button" class="secondary-button" data-relay-act="hostkey-back"${replacing ? ' disabled' : ''}>Back</button><button type="button" class="primary-button" data-relay-act="hostkey-replace"${replacing ? ' disabled' : ''}>${replacing ? 'Replacing…' : 'Replace and connect'}</button>`)}
    </section>`;
}
function failedStep(message: string, icon: IconFn): string {
  return `<section class="pandaos-relay-panel" aria-labelledby="pandaos-relay-hostkey-title">
      <div class="pandaos-relay-error" role="alert" data-kind="host-key-failed">${icon('alert')}<div>
        <h3 id="pandaos-relay-hostkey-title" tabindex="-1">Couldn’t check the server’s SSH key</h3><p>${escape(message)}</p>
        <p>Check the host and port, and that the server is on, then try again.</p></div></div>
      ${footer(`${editButton('Edit address')}<button type="button" class="primary-button" data-relay-act="hostkey-rescan">Try again</button>`)}
    </section>`;
}
/** `purpose` 'setup': Set up this server stopped at the key, so trusting it continues the setup ('Trust and continue'). */
export function hostKeyHtml(state: HostKeyState, icon: IconFn, purpose: HostKeyPurpose = 'connect'): string {
  switch (state.step) {
    case 'scanning': return busy('Checking the server’s SSH key…', 'Fetching the key the server presents. Nothing is saved yet.');
    case 'confirm': return confirmStep(state.scan, false, purpose);
    case 'trusting': return confirmStep(state.scan, true, purpose);
    case 'trusted': return busy(AFTER_TRUST[purpose].trusted, `The ${escape(state.scan.keyType)} key of <strong>${escape(state.scan.host)}</strong> is trusted.`);
    case 'changed': return changedStep(state, icon);
    case 'replace-confirm': return replaceStep(state.scan, false, state.typed, state.error);
    case 'replacing': return replaceStep(state.scan, true, state.typed);
    case 'failed': return failedStep(state.message, icon);
  }
}
