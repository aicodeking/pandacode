import { copyToClipboard } from './clipboard.ts';
import { t } from './i18n.ts';
/* Settings → Remote access: sign in with GitHub, allow this computer to be driven, and
 * manage the account's devices and what each may do (scoped pairing, remote/grants.rs).
 * Nothing reaches the network until the user signs in. */
import './remote-settings.css';
import { escape, icon } from './dom';
import { errorText } from './error-text';
import { infoMark } from './tooltip';
import { mountOrchestrationSettings } from './machine-orchestration';
import { mountRemoteAgentLogin } from './remote-agent-login';

const SIGNED_OUT_AGENT_NOTE = '<h3 class="settings-heading" id="agent-sign-in" tabindex="-1">Agent sign-in</h3><p class="remote-note">Sign in to PandaCode Connect above, then sign Claude Code and Codex in on your other computers from here.</p>';
import { APPROVE_SCOPES, SCOPE_HELP, SCOPE_LABELS, groupFingerprint, type DeviceGrant, type GrantScope, type PairCode } from './remote-pairing-prompt';
import type { RemoteDevice, RemoteHost, RemoteSignIn, RemoteStatus } from './remote-types';

const FULL_TIP = t('When off, your other computers cannot start or switch a task here to Full access (no approvals); a remote task without a mode starts in Ask.');
const ALLOW_TIP = `${t('Your other signed-in computers can see and drive tasks here.')} ${t('Remote prompts follow this computer’s approval settings; they get no more power than prompts typed here.')}`;
const NOTIFY_TIP = `${t('Pushes a generic notice when a hosted task needs approval or finishes. The relay never sees task content.')} ${t('The relay sends the phone a push that says only how many tasks need attention; approving still happens in the app over the end-to-end encrypted channel.')}`;
const KEY_TIP = t('Another computer shows this key when it asks you to approve this one. Approve only if the keys match.');
const CODE_TIP = t('A one-time code skips the approval prompt for one new device. It works once, for 10 minutes, and gives the access you pick. Enter it on the other computer under Pair with a code.');
const RELAY_VIA = { https: 'HTTPS', http: 'local HTTP', ssh: 'an SSH tunnel' } as const;
const RESET_QUESTION = 'Switch back to PandaCode Connect?';
/** A PandaOS relay lets a device remove only itself (relay/selfhost/server.ts answers 403 for another), so there the
 * other devices are removed on the server. Kept here, not imported from pandaos-connect-relay-markup (REVOKE_MENU),
 * so Remote access does not load the lazily loaded Connect to PandaOS dialog; a test pins that both say the same. */
export const PANDAOS_REVOKE_MENU = 'PandaCode Connect › Own relay: connect a device › Revoke device';
export const pandaOsRevokeTip = (id: string) => `A PandaOS relay lets a device remove only itself. Remove this one on the server: run sudo panda-connect revoke ${id}, or use the server desktop menu ${PANDAOS_REVOKE_MENU}.`;
const PANDAOS_REVOKE_NOTE = `To remove another device from this PandaOS relay, use the server: sudo panda-connect revoke DEVICE-ID (ids: sudo panda-connect devices), or its desktop menu ${PANDAOS_REVOKE_MENU}.`;
const PAIR_TIP = t('Enter the 6-digit code that the other computer shows under Pairing code. It gives this computer the access that computer chose.');

const scopeOptions = (selected: GrantScope, waiting: string) => [...(selected === 'pending' ? [{ id: 'pending', label: waiting }] : []), ...APPROVE_SCOPES, { id: 'blocked', label: t('Blocked') }]
  .map(scope => `<option value="${scope.id}"${scope.id === selected ? ' selected' : ''}>${scope.label}</option>`).join('');
const pickOptions = (selected: string) => APPROVE_SCOPES.map(scope => `<option value="${scope.id}"${scope.id === selected ? ' selected' : ''}>${scope.label}</option>`).join('');
const groupCode = (code: string) => code.length > 3 ? `${code.slice(0, 3)} ${code.slice(3)}` : code;

export function mountRemoteSettings(root: HTMLElement, host: RemoteHost): () => void {
  let status: RemoteStatus | undefined, devices: RemoteDevice[] = [], grants: DeviceGrant[] = [], error = '', statusError = '', devicesError = '', grantsError = '', errorTarget = '', devicesLoaded = false, loading = true, code: RemoteSignIn | undefined, expires = 0, signingIn = false, disposed = false, attempt = 0;
  let pairCode: PairCode | undefined, codeScope: GrantScope = 'control', pairTarget = '', pairInput = '', pairing = false, expiry: number | undefined;
  /** Switch back to PandaCode Connect: the inline question is open / the reset is running. */
  let confirmReset = false, resetting = false;
  const picks: Record<string, string> = {};
  const message = (e: unknown) => errorText(e);
  /** The control whose action failed (a selector): the banner is drawn under its row and Dismiss returns focus to it. */
  const fail = (e: unknown, target = '') => { error = message(e); errorTarget = target; render(); };
  const attr = (name: string, value: string) => `[${name}="${value.replace(/["\\]/g, '\\$&')}"]`;
  const failure = (title: string, detail: string) => `<div class="remote-load-error" role="alert">${icon('alert')}<span><strong>${escape(title)}</strong><small>${escape(detail)}</small></span><button type="button" class="secondary-button" data-retry>Retry</button></div>`;
  const grantOf = (id: string) => grants.find(grant => grant.deviceId === id);

  function deviceRow(device: RemoteDevice): string {
    const grant = device.current ? undefined : grantOf(device.id);
    const waiting = grant?.scope === 'pending' && grant.requested;
    const revoke = device.current ? '' : status?.relay?.kind === 'pandaos'
      ? `<span class="remote-revoke-server" data-revoke-on-server="${escape(device.id)}">${infoMark(pandaOsRevokeTip(device.id), `How to remove ${device.name}`)}</span>`
      : `<button type="button" class="secondary-button" data-revoke="${escape(device.id)}" aria-label="${t`Revoke ${escape(device.name)}`}">${t('Revoke')}</button>`;
    const access = !grant ? '' : waiting
      ? `<select data-pick="${escape(device.id)}" aria-label="${t`Approve ${escape(device.name)} as`}">${pickOptions(picks[device.id] ?? 'control')}</select><button type="button" class="primary-button" data-approve="${escape(device.id)}" aria-label="${t`Approve ${escape(device.name)}`}">${t('Approve')}</button><button type="button" class="secondary-button" data-block="${escape(device.id)}" aria-label="${t`Block ${escape(device.name)}`}">${t('Block')}</button>`
      : `<select data-grant="${escape(device.id)}" aria-label="${t`Access for ${escape(device.name)}`}">${scopeOptions(grant.scope, t('Not approved'))}</select>`;
    const detail = waiting ? `${escape(device.platform)} · ${t('asks for access')} · ${t('key')} <code>${escape(groupFingerprint(device.fingerprint))}</code>` : `${escape(device.platform)} · ${device.host ? t('remote control on') : t('remote control off')} · ${t('key')} <code>${escape(device.fingerprint)}</code>`;
    return `<div class="setting-row remote-device${waiting ? ' remote-pending' : ''}" data-device="${escape(device.id)}"><div><strong><span class="remote-dot" data-online="${device.online}" role="img" aria-label="${device.online ? t('Online') : t('Offline')}"></span>${escape(device.name)}${device.current ? ` <span class="remote-badge">${t('This computer')}</span>` : ''}</strong><small>${detail}</small></div><span class="remote-device-actions">${access}${revoke}</span></div>`;
  }
  function deviceList(): string {
    if (devicesError) return failure(t('Couldn’t load devices.'), devicesError);
    if (!devicesLoaded) return `<p class="dialog-loading" role="status">${t('Loading devices…')}</p>`;
    if (!devices.length) return `<p class="remote-note">${t('No devices yet.')}</p>`;
    const waiting = (device: RemoteDevice) => { const grant = grantOf(device.id); return !device.current && grant?.scope === 'pending' && grant.requested; };
    return [...devices.filter(waiting), ...devices.filter(device => !waiting(device))].map(deviceRow).join('');
  }
  function hosts(): RemoteDevice[] { return devices.filter(device => !device.current && device.host); }
  function pairRow(): string {
    const list = hosts();
    if (!pairTarget || !list.some(device => device.id === pairTarget)) pairTarget = list.find(device => device.online)?.id ?? list[0]?.id ?? '';
    const select = `<select id="remote-pair-host" aria-label="${t('Computer to pair with')}" ${list.length ? '' : 'disabled'}>${list.length ? list.map(device => `<option value="${escape(device.id)}"${device.id === pairTarget ? ' selected' : ''}>${escape(device.name)}</option>`).join('') : `<option>${t('No computers with remote control on')}</option>`}</select>`;
    return `<div class="setting-row"><div><strong>${t('Pair with a code')} <span class="sr-only">${PAIR_TIP}</span></strong></div><span class="remote-device-actions">${select}<input type="text" id="remote-pair-input" class="remote-pair-input" inputmode="numeric" autocomplete="off" maxlength="7" placeholder="000 000" aria-label="${t('Pairing code from the other computer')}" value="${escape(groupCode(pairInput))}"><button type="button" class="secondary-button" data-pair ${pairing || !list.length ? 'disabled' : ''}>${t('Pair')}</button></span>${infoMark(PAIR_TIP, t('About pairing with a code'))}</div>`;
  }
  function codeRow(): string {
    const shown = pairCode ? `<div class="remote-code"><div class="remote-code-row"><output class="remote-user-code" aria-label="${t('Pairing code')}">${escape(groupCode(pairCode.code))}</output><button type="button" class="secondary-button" data-code-cancel>${t('Cancel')}</button></div><p class="remote-note" role="status">${t`Gives ${SCOPE_LABELS[pairCode.scope].toLowerCase()} once. Expires at ${new Date(pairCode.expiresAt).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}.`}</p></div>` : '';
    return `<div class="setting-row"><div><strong>${t('Pairing code')} <span class="sr-only">${CODE_TIP}</span></strong></div><span class="remote-device-actions"><select id="remote-code-scope" aria-label="${t('Access the pairing code gives')}">${pickOptions(codeScope)}</select><button type="button" class="secondary-button" data-code-new>${t('Show pairing code')}</button></span>${infoMark(CODE_TIP, t('About pairing codes'))}</div>${shown}`;
  }
  /** Which relay is in use (Connect to PandaOS, docs/remote-access.md); on a PandaOS relay, the way back. */
  function relayRow(): string {
    const relay = status?.relay;
    if (!relay) return '';
    if (relay.kind !== 'pandaos') return '<div class="setting-row remote-relay" data-relay="connect"><div><strong>Relay</strong><small>PandaCode Connect · GitHub sign-in</small></div></div>';
    const where = `${escape(relay.name)} over ${RELAY_VIA[relay.via] ?? escape(relay.via)}${relay.address ? ` · <code>${escape(relay.address)}</code>` : ''}`;
    // The question opens under the row (like a pairing code), so a long relay name never squeezes the row.
    const question = confirmReset ? `<div class="remote-code remote-relay-confirm" role="group" aria-label="${RESET_QUESTION}"><p class="remote-relay-question">Leave ${escape(relay.name)}? This computer is removed from it, and you sign in with GitHub again.</p><span class="remote-device-actions"><button type="button" class="secondary-button" data-relay-keep>Keep PandaOS</button><button type="button" class="primary-button" data-relay-reset-confirm ${resetting ? 'disabled' : ''}>Switch back</button></span></div>` : '';
    return `<div class="setting-row remote-relay" data-relay="pandaos"><div><strong>Relay: PandaOS</strong><small>${where}</small></div><button type="button" class="secondary-button" data-relay-reset aria-expanded="${confirmReset}">Switch back to PandaCode Connect</button></div>${question}`;
  }
  function body(): string {
    if (!status) {
      if (statusError) return failure(t('Couldn’t load remote access.'), statusError);
      if (loading) return `<p class="dialog-loading" role="status">${t('Loading…')}</p>`;
    }
    if (!status) return failure(t('Couldn’t load remote access.'), t('Try again.'));
    if (!status.configured) return `<p class="remote-note" role="status">${t('Remote access is not configured in this build.')}</p>`;
    const onPandaOs = status.relay?.kind === 'pandaos';
    if (!status.signedIn && onPandaOs) {
      const again = host.connectPandaOs ? `<button type="button" class="secondary-button" data-relay-connect>Connect to PandaOS again</button>` : '';
      return `${relayRow()}<div class="setting-row remote-relay-again"><p class="remote-note" role="status">Not paired with this PandaOS relay. Connect to PandaOS again, or switch back to PandaCode Connect.</p>${again}</div>`;
    }
    if (!status.signedIn) {
      const flow = code ? `<div class="remote-code"><p>${t('Enter this code at')} <strong>${escape(code.verificationUri)}</strong>:</p><div class="remote-code-row"><output class="remote-user-code" aria-label="${t('Device code')}">${escape(code.userCode)}</output><button type="button" class="secondary-button" data-copy>${icon('copy')}${t('Copy code')}</button></div><p class="remote-note" role="status">${t`Waiting for you to approve in the browser… The code expires at ${new Date(expires).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}.`}</p><button type="button" class="secondary-button" data-cancel>${t('Cancel')}</button></div>` : '';
      return `<div class="setting-row"><div><strong>${t('PandaCode Connect')} ${infoMark(t('Sign in with GitHub to reach your other computers. Task content is end-to-end encrypted; the relay sees only ciphertext.'), 'About PandaCode Connect')}<span class="sr-only">${t('Sign in with GitHub to reach your other computers. Task content is end-to-end encrypted; the relay sees only ciphertext.')}</span></strong></div><button type="button" class="secondary-button" data-sign-in ${signingIn ? 'disabled' : ''}>${icon('github')}${t('Sign in with GitHub')}</button></div>${flow}`;
    }
    return `<div class="setting-row"><div><strong>${escape(status.account?.login ?? t('Signed in'))}</strong><small>${onPandaOs ? 'Paired with your PandaOS relay' : t('Signed in with GitHub')} · <span class="${status.connected ? 'ds-success' : 'ds-warn'}">${status.connected ? t('connected') : t('connecting…')}</span></small></div><button type="button" class="secondary-button" data-sign-out>${t('Sign out')}</button></div>
      ${relayRow()}
      <div class="setting-row"><div><strong>${t('Allow remote control of this computer')} <span class="sr-only">${ALLOW_TIP}</span></strong></div><input type="checkbox" class="settings-switch" id="remote-host" aria-label="${t('Allow remote control of this computer')}" ${status.hostEnabled ? 'checked' : ''}>${infoMark(ALLOW_TIP, t('About remote control'))}</div>
      <div class="setting-row"><div><strong>${t('Notify my phone')} <span class="sr-only">${NOTIFY_TIP}</span></strong></div><input type="checkbox" class="settings-switch" id="remote-notify" aria-label="${t('Notify my phone')}" ${status.notifyEnabled ? 'checked' : ''}>${infoMark(NOTIFY_TIP, t('About phone notifications'))}</div>
      <div class="setting-row"><div><strong>${t('Full access for remote tasks')} <span class="sr-only">${FULL_TIP}</span></strong></div><input type="checkbox" class="settings-switch" id="remote-full-access" aria-label="${t('Full access for remote tasks')}" ${status.remoteFullAccess ? 'checked' : ''}>${infoMark(FULL_TIP, t('About full access for remote tasks'))}</div>
      <div class="setting-row"><div><strong>${t('This computer’s key')} ${infoMark(KEY_TIP, t('About this computer’s key'))}<span class="sr-only">${KEY_TIP}</span></strong><small><code class="remote-key">${escape(groupFingerprint(status.device.fingerprint))}</code></small></div></div>
      ${status.hostEnabled ? codeRow() : ''}${pairRow()}
      <h3 class="settings-heading">${t('Devices')} ${infoMark(SCOPE_HELP, t('About device access'))}</h3>${onPandaOs ? `<p class="remote-note" data-pandaos-revoke-note>${escape(PANDAOS_REVOKE_NOTE)}</p>` : ''}${grantsError ? `<p class="remote-note" role="status">${t`Access levels could not be loaded: ${escape(grantsError)}`}</p>` : ''}<div class="settings-group remote-devices">${deviceList()}</div>`;
  }
  function render(): void {
    if (disposed) return;
    const active = document.activeElement instanceof HTMLElement && root.contains(document.activeElement) ? document.activeElement : undefined;
    const keep = active?.id, caret = active instanceof HTMLInputElement ? active.selectionStart : null;
    main.innerHTML = `<div class="settings-group remote-settings">${body()}</div>`;
    if (error) {
      const holder = document.createElement('div');
      holder.innerHTML = `<div class="message-error error-row remote-error-row"><div class="error-row-head"><span class="error-row-icon" data-state-tone="danger" aria-hidden="true">${icon('alert')}</span><span class="error-row-summary remote-error" role="alert">${escape(error)}</span><button type="button" class="error-row-button error-row-dismiss" data-dismiss-error aria-label="Dismiss error">${icon('close')}</button></div></div>`;
      const anchor = errorTarget ? main.querySelector(errorTarget)?.closest('.setting-row') : null;
      if (anchor) anchor.after(holder.firstElementChild!); else main.append(holder.firstElementChild!);
    }
    if (keep) { const again = main.querySelector<HTMLElement>(`#${CSS.escape(keep)}`); again?.focus(); if (again instanceof HTMLInputElement && caret !== null) again.setSelectionRange(caret, caret); }
    if (status?.signedIn && !unmountOrchestration) unmountOrchestration = mountOrchestrationSettings(orchestration, host);
    else if (!status?.signedIn && unmountOrchestration) { unmountOrchestration(); unmountOrchestration = undefined; orchestration.innerHTML = ''; }
    if (status?.signedIn && !agentSignIn) agentSignIn = mountRemoteAgentLogin(agentLogin, host);
    else if (!status?.signedIn) {
      if (agentSignIn) { agentSignIn.dispose(); agentSignIn = undefined; }
      // Where the provider cards' Agent sign-in shortcut lands before Connect is signed in.
      const note = status ? SIGNED_OUT_AGENT_NOTE : '';
      if (agentLogin.innerHTML !== note) agentLogin.innerHTML = note;
    }
    if (devicesLoaded) agentSignIn?.update(devices);
  }
  const apply = (next: RemoteStatus) => { status = next; if (next.signedIn) { code = undefined; signingIn = false; } else { pairCode = undefined; grants = []; } };
  async function loadGrants(): Promise<void> {
    grantsError = '';
    if (!status?.signedIn) { grants = []; return; }
    try { grants = await host.call<DeviceGrant[]>('remote_device_grants'); }
    catch (e) { grants = []; grantsError = message(e); }
  }
  async function loadDevices(): Promise<void> {
    devicesLoaded = false; devicesError = '';
    if (!status?.signedIn) { devices = []; devicesLoaded = true; return; }
    try { devices = await host.call<RemoteDevice[]>('remote_devices'); devicesLoaded = true; }
    catch (e) { devicesError = message(e); }
    await loadGrants();
  }
  async function load(): Promise<void> {
    loading = true; statusError = ''; devicesError = ''; error = ''; render();
    try { apply(await host.call<RemoteStatus>('remote_status')); }
    catch (e) { status = undefined; statusError = message(e); }
    if (status) await loadDevices();
    loading = false; render();
  }
  async function signIn(): Promise<void> {
    if (signingIn) return;
    error = ''; devicesError = ''; signingIn = true;
    const mine = ++attempt;
    try {
      code = await host.call<RemoteSignIn>('remote_sign_in_start'); expires = Date.now() + code.expiresIn * 1000; render();
      void host.openUrl(code.verificationUri).catch(() => undefined);
      apply(await host.call<RemoteStatus>('remote_sign_in_finish'));
      await loadDevices();
    } catch (e) {
      if (mine !== attempt) return;
      code = undefined; signingIn = false; error = message(e); errorTarget = '[data-sign-in]';
    }
    render();
  }
  async function switchBack(): Promise<void> {
    resetting = true; error = ''; render();
    try {
      apply(await host.call<RemoteStatus>('remote_relay_reset'));
      devices = []; devicesLoaded = true; devicesError = '';
      confirmReset = false; resetting = false; render();
      host.notify('Switched back to PandaCode Connect');
      main.querySelector<HTMLElement>('[data-sign-in]')?.focus();
    } catch (e) {
      confirmReset = false; resetting = false; fail(e, '[data-relay-reset]');
      main.querySelector<HTMLElement>('[data-relay-reset]')?.focus();
    }
  }
  function cancelSignIn(): void {
    attempt++; code = undefined; signingIn = false; error = ''; render();
    void host.call('remote_sign_in_cancel').catch(e => fail(e, '[data-sign-in]'));
  }
  function setGrant(deviceId: string, scope: string): void {
    error = '';
    void host.call('remote_set_device_grant', { deviceId, scope }).then(() => loadGrants()).then(() => render(), e => { error = message(e); errorTarget = `${attr('data-device', deviceId)} select, ${attr('data-device', deviceId)} button`; void loadGrants().then(render); });
  }
  function showCode(next: PairCode | undefined): void {
    pairCode = next; window.clearTimeout(expiry);
    if (next) expiry = window.setTimeout(() => { if (pairCode === next) { pairCode = undefined; render(); } }, Math.max(0, next.expiresAt - Date.now()));
    render();
  }
  root.addEventListener('click', event => {
    const target = (event.target as HTMLElement).closest<HTMLElement>('button');
    if (!target) return;
    const row = target.closest<HTMLElement>('.remote-device');
    if (target.hasAttribute('data-dismiss-error')) {
      const back = errorTarget; error = ''; errorTarget = ''; render();
      ((back ? main.querySelector<HTMLElement>(back) : null) ?? main.querySelector<HTMLElement>('button:not([disabled]),input'))?.focus();
    }
    else if (target.hasAttribute('data-retry')) void load();
    else if (target.hasAttribute('data-sign-in')) void signIn();
    else if (target.hasAttribute('data-relay-connect')) host.connectPandaOs?.(target);
    else if (target.hasAttribute('data-relay-reset')) { confirmReset = true; error = ''; render(); main.querySelector<HTMLElement>('[data-relay-keep]')?.focus(); }
    else if (target.hasAttribute('data-relay-keep')) { confirmReset = false; render(); main.querySelector<HTMLElement>('[data-relay-reset]')?.focus(); }
    else if (target.hasAttribute('data-relay-reset-confirm') && !resetting) void switchBack();
    else if (target.hasAttribute('data-cancel')) cancelSignIn();
    else if (target.hasAttribute('data-copy') && code) void copyToClipboard(code.userCode).then(() => host.notify('Code copied'), error => (host.notifyError ?? host.notify)(`Couldn’t copy; ${error instanceof Error ? error.message : String(error)}`));
    else if (target.hasAttribute('data-sign-out')) void host.call<RemoteStatus>('remote_sign_out').then(next => { apply(next); devices = []; devicesLoaded = true; devicesError = ''; error = ''; render(); }, e => fail(e, '[data-sign-out]'));
    else if (target.dataset.revoke) void host.call('remote_revoke_device', { deviceId: target.dataset.revoke }).then(() => { devices = devices.filter(d => d.id !== target.dataset.revoke); render(); }, e => fail(e, attr('data-revoke', target.dataset.revoke!)));
    else if (target.dataset.approve) setGrant(target.dataset.approve, row?.querySelector<HTMLSelectElement>('select[data-pick]')?.value ?? 'control');
    else if (target.dataset.block) setGrant(target.dataset.block, 'blocked');
    else if (target.hasAttribute('data-code-new')) void host.call<PairCode>('remote_pair_code', { scope: codeScope }).then(showCode, e => fail(e, '[data-code-new]'));
    else if (target.hasAttribute('data-code-cancel')) { showCode(undefined); void host.call('remote_pair_code_cancel').catch(e => fail(e, '[data-code-new]')); }
    else if (target.hasAttribute('data-pair') && !pairing) {
      const name = devices.find(device => device.id === pairTarget)?.name ?? 'that computer';
      error = ''; pairing = true; render();
      void host.call<{ scope: GrantScope }>('remote_pair_redeem', { deviceId: pairTarget, code: pairInput }).then(result => { pairInput = ''; host.notify(`Paired with ${name}: ${(SCOPE_LABELS[result.scope] ?? result.scope).toLowerCase()}`); }, e => { error = message(e); errorTarget = '[data-pair]'; }).finally(() => { pairing = false; render(); });
    }
  });
  root.addEventListener('input', event => {
    const input = event.target as HTMLInputElement;
    if (input.id !== 'remote-pair-input') return;
    const digits = input.value.replace(/\D/g, '').slice(0, 6);
    pairInput = digits; input.value = groupCode(digits);
  });
  root.addEventListener('change', event => {
    const input = event.target as HTMLInputElement | HTMLSelectElement;
    if (input.id === 'remote-pair-host') { pairTarget = input.value; return; }
    if (input.id === 'remote-code-scope') { codeScope = input.value as GrantScope; return; }
    if (input instanceof HTMLSelectElement && input.dataset.pick) { picks[input.dataset.pick] = input.value; return; }
    if (input instanceof HTMLSelectElement && input.dataset.grant) { setGrant(input.dataset.grant, input.value); return; }
    const args = input.id === 'remote-host' ? { enabled: (input as HTMLInputElement).checked } : input.id === 'remote-full-access' ? { fullAccess: (input as HTMLInputElement).checked } : undefined;
    if (args) void host.call<RemoteStatus>('remote_set_host_enabled', args).then(next => { apply(next); render(); }, e => { (input as HTMLInputElement).checked = !(input as HTMLInputElement).checked; fail(e, `#${input.id}`); });
    if (input.id === 'remote-notify') void host.call<RemoteStatus>('remote_set_notify_enabled', { enabled: (input as HTMLInputElement).checked }).then(next => { apply(next); render(); }, e => { (input as HTMLInputElement).checked = !(input as HTMLInputElement).checked; fail(e, `#${input.id}`); });
  });
  const unlisten: Promise<() => void>[] = [
    host.listen('remote://status', next => { if (!signingIn || next.signedIn) { apply(next); render(); } }),
    host.listen('remote://presence', next => { if (Array.isArray(next)) { devices = next; devicesLoaded = true; devicesError = ''; void loadGrants().then(render); } }),
    host.listen('remote://device-grants', next => { if (Array.isArray(next)) { grants = next; grantsError = ''; render(); } }),
    host.listen('remote://pair-code-used', () => { if (pairCode) { host.notify('Pairing code used'); showCode(undefined); } }),
  ];
  // The orchestration section keeps its own state, so it lives beside the redrawn body.
  root.innerHTML = `<div class="remote-main"></div><div class="remote-agent-login-section"></div><div class="remote-orchestration"></div><details class="settings-fold remote-diagnostics-section" hidden><summary><h3>Diagnostics</h3>${icon('chevron')}</summary><div class="remote-diagnostics-body"></div></details>`;
  const main = root.querySelector<HTMLElement>('.remote-main')!, orchestration = root.querySelector<HTMLElement>('.remote-orchestration')!, agentLogin = root.querySelector<HTMLElement>('.remote-agent-login-section')!;
  let unmountOrchestration: (() => void) | undefined, agentSignIn: ReturnType<typeof mountRemoteAgentLogin> | undefined;
  const section = root.querySelector<HTMLElement>('.remote-diagnostics-section')!;
  void import('./remote-diagnostics').then(module => {
    const mount = (module as { mountRemoteDiagnostics?: (container: HTMLElement) => void }).mountRemoteDiagnostics;
    if (disposed || typeof mount !== 'function') return;
    mount(section.querySelector<HTMLElement>('.remote-diagnostics-body')!);
    // Its actions read as one card row: a title on the left, the buttons trailing.
    section.querySelector('.diag-actions')?.insertAdjacentHTML('afterbegin', '<span class="diag-actions-text"><strong>Relay connection</strong><small>Check, reconnect or copy a report</small></span>');
    section.hidden = false;
  }).catch(() => undefined);
  void load();
  return () => { disposed = true; window.clearTimeout(expiry); unmountOrchestration?.(); agentSignIn?.dispose(); for (const u of unlisten) void u.then(fn => fn(), () => undefined); };
}
