import { copyToClipboard } from './clipboard.ts';
/* Connect to PandaOS (docs/pandaos.md, docs/ipc.md): a card on Settings → Connections → PandaOS and the dialog that
 * switches this computer from PandaCode Connect (GitHub) to a PandaOS server's own relay, reached at an https address
 * or through an SSH tunnel (the default). The native side opens the server's approval page in the browser and returns the
 * fingerprint of this computer's key, which the dialog shows so the user approves only a page that shows the same one.
 * What the page needs follows the start reply's `codeless`: a codeless request (SSH with the server's connect secret) needs
 * no code, only the confirmation this dialog shows; its page grants nothing on the server's own host (Control there takes
 * root: `sudo panda-connect approve <request id> --grant control`, which the dialog shows); any other request (https, or
 * SSH without the secret) needs the code from `sudo panda-connect approve <request id>`, which binds to that request. `remote_relay_connect_finish` returns once the switch is done, with the
 * server's host (`serverHost`), which the Done step offers to choose under Run on. The card is always on: a server that does not run its own relay
 * (`services.pandacode-host.relay = "self"`) fails the start with an error that says so. When ssh stops at an unknown host key, the dialog shows the key's fingerprint and adds it only
 * after the user trusts it (pandaos-host-key.ts); a changed key is replaced only after the user types the end of its
 * fingerprint as the server prints it. Cancel while waiting asks the native side whether it ended anything: when the
 * switch had already committed (`cancelled: false`), finish's own outcome (Done) shows, never "cancelled".
 * Markup, field checks and error wording live in pandaos-connect-relay-markup.ts. */
import './pandaos-connect-relay.css';
import { icon } from './dom';
import { errorText } from './error-text';
import type { RemoteHost, RemoteStatus } from './remote-types';
import { boxLogin, type PandaOsTarget } from './pandaos-core';
import {
  approvalText, classifyFailure, confirmHtml, doneHtml, emptyForm, endpointOf, errorHtml, formErrors, formHtml, relayCardHtml, waitingHtml, waitingTitle,
  addressOf, type RelayErrors, type RelayFinish, type RelayStart, type RelayFailure, type RelayFieldKey, type RelayForm, type RelayPhase, type RelayServer,
  type RelayVia,
} from './pandaos-connect-relay-markup';
import {
  HOST_KEY_FOCUS, hostKeyAnnouncement, hostKeyHtml, hostKeyNext, hostKeyStart, splitKind, type HostKeyEvent, type HostKeyScan, type HostKeyState,
} from './pandaos-host-key';
import { createServerSetup } from './pandaos-server-setup';

export type { RelayServer } from './pandaos-connect-relay-markup';
export interface RelayConnectHost extends RemoteHost { openSection(section: 'remote'): void }
export interface PandaOsRelayCard { sync(status: RemoteStatus | undefined): void; dispose(): void }

const TITLE = 'Connect to PandaOS';
const DESCRIPTION = 'Use your PandaOS server’s own relay instead of PandaCode Connect. You approve this computer in the browser.';
/** What the live region says when a phase is drawn (waiting depends on how the relay is reached). */
const announcement = (phase: RelayPhase, pairing: RelayStart | undefined, hostKey: HostKeyState | undefined): string | undefined =>
  phase === 'starting' ? 'Checking the relay…' : phase === 'waiting' ? `${waitingTitle(pairing)}. ${approvalText(pairing)}`
    : phase === 'hostkey' && hostKey ? hostKeyAnnouncement(hostKey) : undefined;
/** Where focus lands when a phase is drawn (the host-key phase: per step, HOST_KEY_FOCUS). */
const FOCUS: Record<Exclude<RelayPhase, 'hostkey'>, string> = {
  form: 'input[name="pandaos-relay-via"]:checked', setup: '#pandaos-relay-setup-title', confirm: '#pandaos-relay-confirm-title', starting: '[data-relay-act="cancel"]',
  waiting: '[data-relay-act="cancel"]', error: '[data-relay-act="retry"]', done: '[data-relay-act="devices"]',
};
/** The saved setups an SSH connect can be filled from, with the installed box's login (a remote install's saved SSH
 * fields are the rescue system's root login: the box itself takes panda on port 22, `boxLogin`). */
export const relayServers = (targets: readonly PandaOsTarget[]): RelayServer[] => targets
  .map(target => ({ id: target.id, name: target.label || target.deviceName, host: target.sshHost, ...boxLogin(target) }));

/** How long a copy button says "Copied". */
const COPIED_MS = 1600;

/** A fresh id for one Connect attempt (1-64 of A-Z a-z 0-9 _ -, as the native side checks). */
const newAttemptId = (): string => `pandaos-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;

/** `targets` are the saved PandaOS setups: they fill the SSH fields. */
export function mountPandaOsRelayCard(el: HTMLElement, host: RelayConnectHost, targets: () => readonly PandaOsTarget[]): PandaOsRelayCard {
  let status: RemoteStatus | undefined, drawn = '', disposed = false;
  let closeDialog: (() => void) | undefined;
  const servers = () => relayServers(targets());
  const paint = () => {
    const markup = relayCardHtml(status, icon);
    if (markup === drawn || disposed) return;
    const focused = document.activeElement instanceof HTMLElement && el.contains(document.activeElement) ? document.activeElement.dataset.relayAct : undefined;
    el.innerHTML = markup; drawn = markup;
    if (focused) el.querySelector<HTMLElement>(`[data-relay-act="${focused}"]`)?.focus();
  };
  const onClick = (event: MouseEvent) => {
    // The docs link opens in the browser, never in the app.
    const link = event.target instanceof Element ? event.target.closest<HTMLAnchorElement>('a[data-relay-act="builds"]') : null;
    if (link) { event.preventDefault(); void host.openUrl(link.href).catch(() => undefined); return; }
    const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('button[data-relay-act]') : null;
    if (!button || button.disabled) return;
    if (button.dataset.relayAct === 'manage') host.openSection('remote');
    else if (button.dataset.relayAct === 'open') closeDialog = openRelayDialog(host, { status: () => status, servers, trigger: () => el.querySelector<HTMLElement>('[data-relay-act="open"]') });
  };
  el.addEventListener('click', onClick);
  paint();
  return {
    sync(next) { status = next; paint(); },
    dispose() { disposed = true; el.removeEventListener('click', onClick); closeDialog?.(); el.replaceChildren(); },
  };
}

/** `remote_relay_connect_cancel`'s reply: `remote_status` plus whether the cancel ended the attempt (older builds leave it out). */
type CancelReply = RemoteStatus & { cancelled?: boolean };

interface DialogContext { status(): RemoteStatus | undefined; servers(): RelayServer[]; trigger(): HTMLElement | null }

/** The app's shared `#dialog` (plate and motion from installDialogMotion); a page without one gets its own. */
function dialogElement(): HTMLDialogElement | undefined {
  const shared = document.querySelector<HTMLDialogElement>('#dialog');
  if (shared) return shared.open ? undefined : shared;
  const own = document.createElement('dialog');
  own.dataset.relayOwn = '';
  document.body.append(own);
  return own;
}

/** Opens the dialog; returns a function that closes it (cancelling a pairing in progress). */
export function openRelayDialog(host: RelayConnectHost, ctx: DialogContext): (() => void) | undefined {
  const dialog = dialogElement();
  if (!dialog) return undefined;
  const events = new AbortController(), on = { signal: events.signal };
  let phase: RelayPhase = 'form', form: RelayForm = emptyForm(), errors: RelayErrors = {}, attempt = 0;
  /** Names the native attempt (start/finish/cancel), so a stale call never touches a newer one. */
  let attemptId: string | undefined;
  let pairing: RelayStart | undefined, expiresAt = 0, failure: RelayFailure | undefined, connected: RelayFinish | undefined;
  /** The host-key confirmation (phase 'hostkey'); `keyRun` drops replies from a flow the user left. `trustedFor` is the
   * address whose key was trusted in this dialog: a second host-key stop there is an error, never a loop. */
  let hostKey: HostKeyState | undefined, keyRun = 0, trustedFor: string | undefined;
  /** Where the host-key flow goes once the key is trusted: connecting, or Set up this server (pandaos-server-setup.ts). */
  let afterHostKey: 'connect' | 'setup' = 'connect';
  /** Set while Cancel waits for the native side: finish's error is then held (`heldError`) for the cancel's reply. */
  let cancelling = false, heldError: { error: unknown } | undefined;
  const list = ctx.servers();
  dialog.className = 'pandaos-relay-dialog';
  dialog.removeAttribute('aria-label');
  dialog.setAttribute('aria-labelledby', 'pandaos-relay-title');
  dialog.setAttribute('aria-describedby', 'pandaos-relay-description');
  dialog.innerHTML = `<div class="dialog-heading"><div class="dialog-title"><h2 id="pandaos-relay-title">${TITLE}</h2></div><button type="button" class="icon-button" data-relay-act="close" title="Close dialog" aria-label="Close dialog">${icon('close')}</button></div>
    <p class="dialog-description" id="pandaos-relay-description">${DESCRIPTION}</p>
    <div class="pandaos-relay-body"></div>
    <p class="sr-only" role="status" aria-live="polite" data-relay-live></p>`;
  const body = dialog.querySelector<HTMLElement>('.pandaos-relay-body')!, live = dialog.querySelector<HTMLElement>('[data-relay-live]')!;
  const announce = (text: string) => { live.textContent = ''; window.setTimeout(() => { if (dialog.open) live.textContent = text; }, 30); };
  /** Set up this server and Grant Control: the password lives only in this controller until the dialog closes. */
  const setup = createServerSetup({
    host, body, endpoint: () => endpointOf(form), announce,
    redraw: target => {
      if (phase !== 'setup' && phase !== 'done') return;
      render(false);
      if (target) body.querySelector<HTMLElement>(target)?.focus();
    },
    hostKey: state => {
      if (trustedFor === addressOf(form)) return false;
      afterHostKey = 'setup'; startHostKey(state); return true;
    },
  });
  /** An SSH approval that granted nothing: the Done step offers Grant (Control or Full) over the same SSH login. */
  const grantPanel = () => form.via === 'ssh' && connected && !connected.serverHost?.granted
    ? setup.grantHtml(connected.serverHost?.name || connected.relay?.name || pairing?.name || 'your PandaOS server', connected.device?.id, icon) : '';
  /** Failures that may only mean the server is not set up yet: the error step offers Set up this server. */
  const offersSetup = () => form.via === 'ssh' && (failure?.kind === 'login' || failure?.kind === 'not-relay' || failure?.kind === 'permission');

  /** `focus` moves focus to the phase's control; without it, focus that was in the replaced body lands there too. */
  function render(focus = true): void {
    const hadFocus = body.contains(document.activeElement);
    body.innerHTML = phase === 'form' ? formHtml(form, errors, list)
      : phase === 'setup' ? setup.html(addressOf(form), form.user.trim() || 'your user', icon)
      : phase === 'confirm' ? confirmHtml(form, ctx.status())
      : phase === 'starting' || phase === 'waiting' ? waitingHtml(phase, pairing, expiresAt, icon, ctx.status()?.device)
      : phase === 'hostkey' && hostKey ? hostKeyHtml(hostKey, icon, afterHostKey)
      : phase === 'error' && failure ? errorHtml(failure, icon, offersSetup())
      : doneHtml(connected, pairing, icon, Boolean(host.runOn), grantPanel(), setup.granted());
    const text = announcement(phase, pairing, hostKey) ?? (phase === 'done' ? body.querySelector('h3')?.textContent ?? '' : '');
    if (text) announce(text);
    const target = phase === 'hostkey' ? (hostKey ? HOST_KEY_FOCUS[hostKey.step] : '') : FOCUS[phase];
    if ((focus || hadFocus) && target) body.querySelector<HTMLElement>(target)?.focus();
  }
  const go = (next: RelayPhase, focus = true) => {
    // Leaving the host-key phase drops its pending scan or trust reply.
    if (phase === 'hostkey' && next !== 'hostkey') keyRun++;
    phase = next; render(focus);
  };

  /* ---------- Host key ---------- */
  function startHostKey(state: HostKeyState): void {
    hostKey = state;
    const run = ++keyRun;
    phase = 'hostkey'; render();
    advanceHostKey(run);
  }
  /** Applies `event` if this flow is still the one on screen, then runs what the new step needs. */
  function hostKeyEvent(run: number, event: HostKeyEvent): void {
    if (run !== keyRun || phase !== 'hostkey' || !hostKey) return;
    const next = hostKeyNext(hostKey, event);
    if (next === hostKey) return;
    hostKey = next; render();
    advanceHostKey(run);
  }
  function advanceHostKey(run: number): void {
    if (!hostKey) return;
    if (hostKey.step === 'scanning') void scanHostKey(run);
    else if (hostKey.step === 'trusting' && hostKey.scan.scanId) void trustHostKey(run, hostKey.scan.scanId);
    else if (hostKey.step === 'replacing' && hostKey.scan.scanId) void replaceHostKey(run, hostKey.scan.scanId, hostKey.typed);
    else if (hostKey.step === 'trusted') {
      trustedFor = addressOf(form);
      if (afterHostKey === 'setup') { afterHostKey = 'connect'; phase = 'setup'; render(); void setup.resume(); } else void connect();
    }
  }
  async function scanHostKey(run: number): Promise<void> {
    try {
      const scan = await host.call<HostKeyScan>('remote_relay_host_key_scan', { endpoint: endpointOf(form) });
      hostKeyEvent(run, { type: 'scanned', scan });
    } catch (error) {
      hostKeyEvent(run, { type: 'scan-failed', message: splitKind(errorText(error, 'Fetching the server’s SSH key failed.'))[1] });
    }
  }
  async function trustHostKey(run: number, scanId: string): Promise<void> {
    try {
      await host.call('remote_relay_host_key_trust', { scanId });
      hostKeyEvent(run, { type: 'trusted' });
    } catch (error) {
      hostKeyEvent(run, { type: 'trust-failed', message: errorText(error, 'Saving the server’s SSH key failed.') });
    }
  }

  /** Sends what the user typed (the end of the fingerprint the server prints) with the scan id: the native side replaces
   * the key only when it is the end of the scanned key's fingerprint. */
  async function replaceHostKey(run: number, scanId: string, typed: string): Promise<void> {
    try {
      await host.call('remote_relay_host_key_replace', { scanId, typed });
      hostKeyEvent(run, { type: 'replaced' });
    } catch (error) {
      hostKeyEvent(run, { type: 'replace-failed', message: errorText(error, 'Replacing the server’s SSH key failed.') });
    }
  }

  /** Shows (or clears) one field's error in place, so typing never redraws the form. */
  function showError(key: RelayFieldKey): void {
    const input = body.querySelector<HTMLInputElement>(`#pandaos-relay-${key}`), slot = body.querySelector<HTMLElement>(`#pandaos-relay-${key}-error`);
    if (input) input.setAttribute('aria-invalid', String(Boolean(errors[key])));
    if (slot) slot.textContent = errors[key] ?? '';
  }
  /** Checks the form, then goes on to `next`: confirming the switch, or Set up this server (SSH only). */
  function submit(next: 'confirm' | 'setup' = 'confirm'): void {
    errors = formErrors(form);
    const keys: RelayFieldKey[] = form.via === 'url' ? ['url'] : ['host', 'user', 'port', 'socket'];
    keys.forEach(showError);
    const first = keys.find(key => errors[key]);
    if (first) {
      // The socket sits in the folded Advanced section: unfold it so the field can take focus.
      if (first === 'socket') { const advanced = body.querySelector<HTMLDetailsElement>('.pandaos-relay-advanced'); if (advanced) advanced.open = true; }
      body.querySelector<HTMLElement>(`#pandaos-relay-${first}`)?.focus(); announce(errors[first]!); return;
    }
    if (next === 'setup') { setup.reset(); afterHostKey = 'connect'; }
    go(next);
  }

  async function connect(): Promise<void> {
    const mine = ++attempt, id = newAttemptId();
    attemptId = id;
    pairing = undefined; failure = undefined;
    go('starting');
    try {
      const started = await host.call<RelayStart>('remote_relay_connect_start', { endpoint: endpointOf(form), attemptId: id });
      if (mine !== attempt) { void host.call('remote_relay_connect_cancel', { attemptId: id }).catch(() => undefined); return; }
      pairing = started; expiresAt = Date.now() + started.expiresIn * 1000;
      // Starting → waiting keeps focus on Cancel (both phases' control), or wherever the user moved it, such as Close.
      go('waiting', false);
      const next = await host.call<RelayFinish>('remote_relay_connect_finish', { attemptId: id });
      if (mine !== attempt) return;
      // The switch committed, even if Cancel was pressed meanwhile: that is the outcome.
      cancelling = false;
      connected = next;
      go('done');
    } catch (error) {
      if (mine !== attempt) return;
      if (cancelling) { heldError = { error }; return; }
      failed(error);
    }
  }
  /** Shows why connecting failed: the host-key flow when ssh stopped at the key, else the error step. */
  function failed(error: unknown): void {
    const text = errorText(error, 'Connecting to PandaOS failed.');
    const keyStop = form.via === 'ssh' ? hostKeyStart(text) : undefined;
    if (keyStop && trustedFor !== addressOf(form)) { startHostKey(keyStop); return; }
    failure = keyStop
      ? { kind: 'other', title: 'SSH still doesn’t accept the server’s key', detail: splitKind(text)[1],
        hint: 'Your SSH settings may keep host keys in another file or under another name for this server. Check them, then try again.' }
      : classifyFailure(text, form.via, pairing ? !pairing.codeless : form.via !== 'ssh');
    go('error');
  }
  /** Stops a pairing in progress (its finish call rejects and is ignored). */
  /** Idempotent: the native attempt is cancelled once, however many of close, cancel and Escape call it. */
  function stop(): void {
    const busy = phase === 'starting' || phase === 'waiting', id = attemptId;
    attempt++; keyRun++; attemptId = undefined; cancelling = false; heldError = undefined;
    if (busy && id) void host.call('remote_relay_connect_cancel', { attemptId: id }).catch(() => undefined);
  }
  /** The Cancel button: asks the native side to end the attempt and waits for its answer. `cancelled: false` means
   * there was nothing left to end (the switch already committed): finish's reply, Done, is the outcome then. */
  async function cancelAttempt(): Promise<void> {
    const busy = phase === 'starting' || phase === 'waiting', id = attemptId, mine = attempt;
    if (cancelling) return;
    if (!busy || !id) { stop(); go('form'); return; }
    cancelling = true; heldError = undefined;
    const reply = await host.call<CancelReply>('remote_relay_connect_cancel', { attemptId: id }).catch(() => undefined);
    // Finish already showed Done (or the user left this attempt) while the cancel was out.
    if (mine !== attempt || !cancelling) return;
    cancelling = false;
    // Set by finish while the cancel was out (TypeScript cannot see that across the await).
    const held = heldError as { error: unknown } | undefined;
    heldError = undefined;
    if (reply?.cancelled === false) {
      // Nothing was left to cancel: finish's outcome stands (Done once it answers, or the error it already gave).
      if (held) failed(held.error);
      else announce('Already connected: finishing…');
      return;
    }
    attempt++; keyRun++; attemptId = undefined;
    go('form'); announce('Connecting to PandaOS was cancelled.');
  }
  let copyTimer = 0;
  /** A copy button (markup `copyButtonHtml`): copies its command, says "Copied" on the button and in its name for a
   * moment, and announces the outcome in the dialog's live region (a failure says to select the command instead). */
  async function copyCommand(button: HTMLElement): Promise<void> {
    const text = button.dataset.relayCopy ?? '';
    const name = button.dataset.relayCopyName ?? button.getAttribute('aria-label') ?? 'Copy';
    try { await copyToClipboard(text); }
    catch (error) { announce(`Couldn’t copy. ${error instanceof Error ? error.message : String(error)}`); return; }
    announce(`Copied: ${text}`);
    if (!button.isConnected) return;
    const label = button.querySelector('span');
    button.dataset.relayCopyName = name;
    button.setAttribute('aria-label', name.replace(/^Copy/, 'Copied'));
    if (label) label.textContent = 'Copied';
    window.clearTimeout(copyTimer);
    copyTimer = window.setTimeout(() => {
      button.setAttribute('aria-label', name);
      delete button.dataset.relayCopyName;
      if (label) label.textContent = 'Copy';
    }, COPIED_MS);
  }
  let closed = false;
  /** Never touches the shared dialog once another opener has it. */
  function close(): void { if (closed) return; stop(); setup.forget(); if (dialog!.open) dialog!.close(); }
  function onAct(act: string): void {
    switch (act) {
      case 'close': close(); break;
      case 'back': case 'edit': trustedFor = undefined; afterHostKey = 'connect'; setup.reset(); go('form'); break;
      case 'setup': if (phase === 'form') submit('setup'); else { setup.reset(); afterHostKey = 'connect'; go('setup'); } break;
      case 'setup-run': void setup.run(); break;
      case 'setup-skip': case 'setup-continue': go('confirm'); break;
      case 'grant-access': if (connected?.device?.id) void setup.grant(connected.device.id, connected.serverHost?.id || undefined); break;
      case 'hostkey-trust': hostKeyEvent(keyRun, { type: 'trust' }); break;
      case 'hostkey-rescan': hostKeyEvent(keyRun, { type: 'rescan' }); break;
      case 'hostkey-review-replace': hostKeyEvent(keyRun, { type: 'review-replace' }); break;
      case 'hostkey-back': hostKeyEvent(keyRun, { type: 'back' }); break;
      case 'hostkey-replace': hostKeyEvent(keyRun, { type: 'replace', typed: body.querySelector<HTMLInputElement>('#pandaos-relay-hk-typed')?.value ?? '' }); break;
      case 'switch': case 'retry': void connect(); break;
      case 'cancel': void cancelAttempt(); break;
      case 'devices': close(); host.openSection('remote'); break;
      case 'run-on': {
        const server = connected?.serverHost;
        if (server && host.runOn) { close(); host.runOn(server.id, server.name || pairing?.name || 'your PandaOS server'); }
        break;
      }
      case 'open-url': if (pairing) void host.openUrl(pairing.url).catch(() => announce('Couldn’t open the browser; copy the address instead.')); break;
      case 'setup-learn': {
        const href = body.querySelector<HTMLElement>('[data-relay-act="setup-learn"]')?.dataset.href;
        if (href) void host.openUrl(href).catch(() => announce('Couldn’t open the browser.'));
        break;
      }
      case 'learn': if (failure?.learnMore) void host.openUrl(failure.learnMore.href).catch(() => announce('Couldn’t open the browser.')); break;
    }
  }
  function pickSaved(id: string): void {
    const server = list.find(item => item.id === id);
    if (!server) return;
    form = { ...form, host: server.host, user: server.user, port: String(server.port) };
    for (const key of ['host', 'user', 'port'] as const) {
      const input = body.querySelector<HTMLInputElement>(`#pandaos-relay-${key}`);
      if (input) input.value = form[key];
      if (errors[key]) { errors = { ...errors, [key]: undefined }; showError(key); }
    }
  }
  /** The first field of the chosen method: the saved-server list or Host over SSH, the address over https. */
  function focusFirstField(): void {
    const first = body.querySelector<HTMLElement>(`[data-relay-group="${form.via}"] :is(select, input)`);
    (first ?? body.querySelector<HTMLElement>(FOCUS.form))?.focus();
  }
  dialog.addEventListener('click', event => {
    const target = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-relay-act]') : null;
    if (!target || !dialog.contains(target)) return;
    if (target instanceof HTMLAnchorElement) event.preventDefault();
    if (target.dataset.relayAct === 'copy') { void copyCommand(target); return; }
    onAct(target.dataset.relayAct!);
  }, on);
  dialog.addEventListener('submit', event => { event.preventDefault(); submit(); }, on);
  dialog.addEventListener('input', event => {
    const input = event.target instanceof HTMLInputElement ? event.target : null, key = input?.dataset.relayField as RelayFieldKey | undefined;
    if (!input || !key) return;
    form = { ...form, [key]: input.value };
    // An error already showing updates as the user fixes it; a new one waits for Continue.
    if (errors[key]) { errors = { ...errors, [key]: formErrors(form)[key] }; showError(key); }
  }, on);
  dialog.addEventListener('change', event => {
    const target = event.target;
    if (target instanceof HTMLInputElement && target.name === 'pandaos-relay-via') {
      form = { ...form, via: target.value as RelayVia };
      for (const group of body.querySelectorAll<HTMLElement>('[data-relay-group]')) group.hidden = group.dataset.relayGroup !== form.via;
    } else if (target instanceof HTMLInputElement && target.name === 'pandaos-relay-grant-level') setup.chooseLevel(target.value);
    else if (target instanceof HTMLSelectElement && target.id === 'pandaos-relay-saved') pickSaved(target.value);
  }, on);
  // Escape closes natively: a pairing in progress is cancelled first.
  dialog.addEventListener('cancel', () => stop(), on);
  // However the shared dialog closes (Escape, a backdrop click's closeModal, another opener), the pairing ends with it.
  dialog.addEventListener('close', () => {
    stop();
    setup.forget();
    closed = true;
    window.clearTimeout(copyTimer);
    events.abort();
    if ('relayOwn' in dialog.dataset) dialog.remove();
    ctx.trigger()?.focus();
  }, on);
  render(false);
  dialog.showModal();
  focusFirstField();
  return close;
}
