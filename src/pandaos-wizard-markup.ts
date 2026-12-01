/* PandaOS wizard markup: Choose, Configure (with the boat API form), Walkthrough and Launch, and the wizard region
 * for one view state. Shared builders come from pandaos-markup.ts (this module imports it; it never imports this).
 * Pure HTML builders: no DOM access and no state. */
import { approvalModes } from './approval-modes';
import { providerLogo } from './provider-logos';
import type { Provider } from './types';
import {
  ACCESS, AGENT_CLIS, AUDIENCE_LABELS, BOAT_URL_HINT, DISCONNECT_QUESTION, HARNESS_PREVIEW, LAUNCH_MODES, LOCKED_HINT,
  MODES, MODE_PREVIEW, NO_SAFE_MODE, OS_INSTALL_HARNESS_REQUIRED, OS_INSTALL_MODE_DISABLED, OWN_RELAY_MIN_PANDAOS, PROFILES, REMOTE_DEVICE_ID_CMD, STEPS, consoleFirstIso, hostOf, isOsInstall, isPromptingStandardHarness, launchSummaryRows, modeInfo, needsDomain, needsSsh,
  ownRelayGateNote, ownRelayReady, replaceQuestion, requiresSsh, validateTarget,
} from './pandaos-core';
import type { LaunchMode, PandaOsBoatProbe, PandaOsCommandBlock, PandaOsHostOs, PandaOsSshProbe, PandaOsTargetInput, Probe } from './pandaos-core';
import {
  boatConnected, boatEndpointLabel, boatEndpointOf, boatHostOf, boatMatchesTarget, candidateDevices, checklistProgress, connectUrl, defaultBoatUrl, fieldError, harnessesOf,
  launchConfirmQuestion, launchModeNote, launchSafety, launchState, liveContext, matchedDevice, phaseSections, signInActive, signInPlace,
  unlocked, type PandaOsViewState,
} from './pandaos-selectors';
import { buildChecklist, buildSetupCommands } from './pandaos-walkthrough';
import { buildInstallAgentPrompt } from './pandaos-prompt';
import {
  busyAttrs, codeBlockHtml, confirmButtons, esc, fieldClass, fieldHtml, groupAttrs, live, meter, mini, notice, overlayLayer, probePill,
  questionHtml, segHtml, signInCardFor, stepRailHtml, type IconFn,
} from './pandaos-markup';

const chipsHtml = (chips: string[]) =>
  `<span class="pandaos-chips">${chips.map(chip => `<span class="ds-chip">${esc(chip)}</span>`).join('')}</span>`;
const checkMark = (on: boolean, icon: IconFn) => on ? `<span class="pandaos-mode-check" aria-hidden="true">${icon('check')}</span>` : '';
const wizardErrorHtml = (error: string, floating: boolean, retry = '') =>
  `<p class="pandaos-error${floating ? ' pandaos-walkthrough-error' : ''}" data-wizard-error tabindex="${floating ? 0 : -1}">`
    + `<span${floating ? ' role="alert"' : notice(error)}>${esc(error)}</span>${retry}</p>`;
const inlineWizardErrorHtml = (error: string, icon: IconFn) => error
  ? `<div class="pandaos-error pandaos-wizard-error" data-wizard-error data-focus-key="wizard-error" data-scroll-key="wizard-error" tabindex="0"><span role="alert">${esc(error)}</span>`
    + `<button type="button" class="secondary-button pandaos-mini" data-action="dismiss-wizard-error" aria-label="Dismiss error">${icon('close')}</button></div>`
  : '';
const backButton = (icon: IconFn) => `<button type="button" class="secondary-button" data-action="back">${icon('back')}Back</button>`;

/* ---------- Choose ---------- */

const STEP1_HINT_ID = 'pandaos-step1-hint';
/** Step 1's disabled Continue describes itself: hidden text until it is activated, then the visible warning. */
const step1Hint = (shown: boolean) => shown
  ? `<p class="pandaos-note" data-tone="warn" id="${STEP1_HINT_ID}">${LOCKED_HINT}</p>`
  : `<p class="sr-only" id="${STEP1_HINT_ID}">${LOCKED_HINT}</p>`;

export function chooseMarkup(view: { target: PandaOsTargetInput; modeChosen: boolean; lockedHint: boolean }, icon: IconFn): string {
  const { target, modeChosen } = view;
  const cards = MODES.map(mode => {
    const on = modeChosen && target.mode === mode.id, tab = on || (!modeChosen && mode.id === 'connect') ? 0 : -1;
    return `<button type="button" role="radio" class="pandaos-mode" data-mode="${esc(mode.id)}" aria-checked="${on}" tabindex="${tab}" `
      + `data-focus-key="mode-${esc(mode.id)}"><span class="pandaos-mode-icon">${icon(mode.icon)}</span><strong>${esc(mode.title)}</strong>`
      + `<small>${esc(mode.description)}</small>${chipsHtml(mode.chips)}${checkMark(on, icon)}</button>`;
  }).join('');
  const lines = MODE_PREVIEW[target.mode].map(line => `<li>${icon('check')}<span>${esc(line)}</span></li>`).join('');
  const preview = modeChosen ? `<div class="pandaos-preview"><strong>What gets set up</strong><ul>${lines}</ul></div>` : '';
  return `<p class="pandaos-lead">Where is your PandaOS going? Pick one; you can change it later.</p>
      <div class="pandaos-mode-grid" role="radiogroup" aria-label="Setup type">${cards}</div>${preview}
      ${modeChosen ? '' : step1Hint(view.lockedHint)}
      <div class="pandaos-actions"><button type="button" class="primary-button" data-action="next" data-focus-key="next" `
    + `${modeChosen ? '' : `aria-disabled="true" aria-describedby="${STEP1_HINT_ID}"`}>Continue${icon('forward')}</button></div>`;
}

/* ---------- Configure ---------- */

/** Configure, for boxes: profile cards, access switches (one inline error, tied to each switch) and agent CLI chips.
 * The own-relay switch stays off and disabled, with the reason, while the pinned PandaOS predates `ownRelayMin`. */
export function boxChoicesHtml(target: PandaOsTargetInput, accessError: string, icon: IconFn, ownRelayMin: string | null = OWN_RELAY_MIN_PANDAOS): string {
  const profiles = PROFILES.map(profile => {
    const on = target.profile === profile.id;
    return `<button type="button" role="radio" class="pandaos-profile" data-profile="${esc(profile.id)}" aria-checked="${on}" `
      + `tabindex="${on ? 0 : -1}" data-focus-key="profile-${esc(profile.id)}"><strong>${esc(profile.title)}</strong>`
      + `<small>${esc(profile.description)}</small>${chipsHtml(profile.badges)}${checkMark(on, icon)}</button>`;
  }).join('');
  const describedBy = accessError ? ' aria-describedby="pandaos-access-error"' : '';
  const access = ACCESS.map(item => {
    const gated = item.key === 'ownRelay' && !ownRelayReady(target, ownRelayMin);
    const note = gated ? ownRelayGateNote(target) : item.note, noteId = `pandaos-${item.key}-note`;
    // A disabled switch is not part of the access error, but its note says why it is off.
    const described = gated ? ` aria-describedby="${esc(noteId)}"` : describedBy;
    const state = gated ? ' disabled' : `${accessError ? ' aria-invalid="true"' : ''} ${target[item.key] ? 'checked' : ''}`;
    return `<label class="pandaos-toggle-card${gated ? ' is-gated' : ''}" for="pandaos-${esc(item.key)}">`
      + `<span class="pandaos-toggle-icon">${icon(item.icon)}</span><span class="pandaos-toggle-copy"><strong>${esc(item.title)}</strong>`
      + `<small id="${esc(noteId)}">${esc(note)}</small></span><input type="checkbox" role="switch" class="ds-toggle" id="pandaos-${esc(item.key)}" `
      + `data-toggle="${esc(item.key)}"${described}${state}></label>`;
  }).join('');
  const clis = AGENT_CLIS.map(cli => {
    const on = target.agentClis.includes(cli.id);
    return `<button type="button" class="pandaos-cli" data-cli="${esc(cli.id)}" aria-pressed="${on}" data-focus-key="cli-${esc(cli.id)}">`
      + `${icon(on ? 'check' : 'plus')}${esc(cli.label)}</button>`;
  }).join('');
  // Always mounted, out of flow in the gap under the switches, so the last switch turning off never shifts the form.
  const error = `<p class="pandaos-field-error pandaos-access-error" id="pandaos-access-error" data-error-for="access">${esc(accessError)}</p>`;
  return '<fieldset class="pandaos-fieldset"><legend id="pandaos-legend-profile">Profile</legend>'
    + `<div class="pandaos-profile-grid" role="radiogroup" aria-labelledby="pandaos-legend-profile">${profiles}</div></fieldset>`
    + `<fieldset class="pandaos-fieldset pandaos-access" ${accessError ? 'data-invalid' : ''}${describedBy}>`
    + `<legend>Access &amp; connectors</legend><div class="pandaos-toggle-grid">${access}</div>${error}</fieldset>`
    + `<fieldset class="pandaos-fieldset"><legend>Agent CLIs on the box</legend><div class="pandaos-cli-chips">${clis}</div></fieldset>`;
}

export interface ConfigureView {
  target: PandaOsTargetInput; errorFor: (key: string) => string; sshPortRaw: string; sshProbe: Probe<PandaOsSshProbe>;
  sshMissing: boolean; saving: boolean; continueOff: boolean; boatForm: string; boatError: string;
  error: string;
}
/** USB installs with Direct T3 Code: the box has no address until PandaOS first boots, so the host can wait. The hint
 * is the field's own (aria-describedby), never a detached paragraph. */
const OPTIONAL_HOST_HINT = 'Optional until first boot: enter the box’s IP once PandaOS is running, or fill it in now.';
function sshFieldset(view: ConfigureView, icon: IconFn): string {
  const { target, errorFor } = view, remote = target.mode === 'install-remote', optional = !requiresSsh(target);
  const blocked = view.sshMissing ? '<small class="pandaos-field-hint">No ssh client was found on this computer; the '
    + 'reachability test still checks the port.</small>' : '';
  const method = remote ? segHtml('Install method', 'installMethod',
    [{ id: 'kexec', label: 'SSH + kexec' }, { id: 'iso', label: 'Virtual ISO' }], target.installMethod) : '';
  const hint = remote && target.installMethod === 'iso'
    ? 'Optional if booting the virtual ISO from your provider’s console; enter the live ISO’s IP once booted or fill in an existing SSH host now.'
    : optional ? OPTIONAL_HOST_HINT : undefined;
  const fields = fieldHtml('pandaos-ssh-host', 'sshHost', optional ? 'Host or IP (optional)' : 'Host or IP', target.sshHost,
    { placeholder: 'e.g. 203.0.113.10', hint }, errorFor('sshHost'))
    + fieldHtml('pandaos-ssh-user', 'sshUser', 'SSH user', target.sshUser, { placeholder: remote ? 'root' : 'panda' }, errorFor('sshUser'))
    + fieldHtml('pandaos-ssh-port', 'sshPort', 'Port', view.sshPortRaw, { inputmode: 'numeric', placeholder: '22' }, errorFor('sshPort'));
  return `<fieldset class="pandaos-fieldset"><legend>${remote ? 'Server connection' : 'SSH for the T3 Code tunnel'}</legend>`
    + `<div class="pandaos-form-grid pandaos-ssh-grid">${fields}</div>${method}<div class="pandaos-probe"><button type="button" `
    + `class="secondary-button" data-action="probe-ssh" ${busyAttrs('probe-ssh', view.sshProbe.running)}>${icon('activity')}`
    + `Test SSH reachability</button><span class="pandaos-probe-slot">${probePill(view.sshProbe, 'ssh')}</span></div>${blocked}</fieldset>`;
}
function domainFieldset(view: ConfigureView): string {
  const { target } = view;
  const fields = fieldHtml('pandaos-domain', 'domain', 'Base domain', target.domain, {
    placeholder: 'e.g. boat.example.com', hint: 'The API lives at api.<domain>; you create the DNS records in the walkthrough.',
  }, view.errorFor('domain')) + fieldHtml('pandaos-email', 'acmeEmail', 'TLS email (optional)', target.acmeEmail, {
    type: 'email', placeholder: 'e.g. ops@example.com', hint: 'For TLS certificate notices.',
  }, view.errorFor('acmeEmail'));
  const trust = segHtml('Who runs VMs', 'trustMode',
    [{ id: 'trusted', label: 'Trusted single-owner' }, { id: 'multi-tenant', label: 'Multi-tenant' }], target.trustMode);
  const warn = target.trustMode === 'multi-tenant' ? '<p class="pandaos-note" data-tone="warn">Multi-tenant hosts need '
    + 'separate tenant domains, DNS-01 TLS, the operator checklist and an external penetration test before you hand out keys.</p>' : '';
  return `<fieldset class="pandaos-fieldset"><legend>Boat server</legend><div class="pandaos-form-grid">${fields}</div>${trust}${warn}</fieldset>`;
}
function nameField(view: ConfigureView, boat: boolean): string {
  const { target } = view;
  return boat
    ? fieldHtml('pandaos-label', 'label', 'Name (optional)', target.label,
      { placeholder: 'e.g. Home boat server', hint: 'How this server is listed under Saved setups.', tall: true }, view.errorFor('label'))
    : fieldHtml('pandaos-device', 'deviceName', 'Device name', target.deviceName, {
      placeholder: 'e.g. panda-01', tall: true,
      hint: 'The name the box signs in with. It names the saved setup and appears under Remote access.',
    }, view.errorFor('deviceName'));
}
export function configureMarkup(view: ConfigureView, icon: IconFn): string {
  const { target } = view, boat = target.mode === 'boat-server';
  const parts = [
    `<div class="pandaos-form-grid">${nameField(view, boat)}</div>`,
    boat ? '' : boxChoicesHtml(target, view.errorFor('access'), icon),
    needsSsh(target) ? sshFieldset(view, icon) : '',
    needsDomain(target) ? domainFieldset(view) : '',
    boat ? `<fieldset class="pandaos-fieldset"><legend>Boat API</legend>${view.boatForm}</fieldset>` : '',
  ].join('');
  const secret = boat ? '; the API key goes to PandaCode’s secret store' : '';
  return `<p class="pandaos-lead">${esc(modeInfo(target.mode).title)}. Everything here stays on this computer${secret}.</p>${parts}
      <div class="pandaos-wizard-footer pandaos-configure-footer"><div class="pandaos-actions">${backButton(icon)}`
    + `<span class="pandaos-spacer"></span><button type="button" class="secondary-button" data-action="save" ${busyAttrs('save', view.saving)}>`
    + `${view.saving ? 'Saving…' : 'Save configuration'}</button><button type="button" class="primary-button" data-action="next" `
    + `${busyAttrs('next', view.saving)}${!view.saving && view.continueOff ? 'aria-disabled="true"' : ''}>`
    + `${view.saving ? 'Saving…' : 'Continue'}${icon('forward')}</button></div></div>` + inlineWizardErrorHtml(view.error, icon) + boatErrorHtml(view.boatError);
}

/* ---------- boat API form ---------- */

export interface BoatFormView {
  /** The Configure form of a boat-server setup; otherwise the compact form inside the walkthrough's boat-connect step. */
  full: boolean; boatMode: boolean; url: string; draftUrl: string;
  /** Errors tied to the URL and key inputs; `error` is a network or RPC failure shown below the form. */
  urlError: string; keyError: string; error: string;
  matched: boolean; differentEndpoint: string; otherHost: string | null; detail: string; busy: boolean; probe: Probe<PandaOsBoatProbe>;
  confirmDisconnect: boolean; replaceWith: string | null;
}
export const connectButtonHtml = (busy: boolean, icon: IconFn, on = true) => `<button type="button" class="secondary-button"`
  + `${live(on, ' data-action="boat-connect"')} ${busyAttrs('boat-connect', busy, false, on)}>`
  + `${icon('lock')}${busy ? 'Connecting…' : 'Connect boat server'}</button>`;
/** A danger mini button that can show busy (Replace connection, Disconnect). */
const dangerButton = (action: string, busy: boolean, text: string, on: boolean) => '<button type="button" '
  + `class="secondary-button pandaos-mini pandaos-danger"${live(on, ` data-action="${action}"`)} `
  + `${busyAttrs(action, busy, false, on)}>${text}</button>`;
/** Connect, or (while PandaCode is connected to another boat host) Connect and its "Replace connection?" question in
 * one grid cell, so the question never moves the form. The inactive question never depends on the typed URL. */
export function boatReplaceSwapHtml(busy: boolean, otherHost: string | null, replaceWith: string | null, icon: IconFn): string {
  if (otherHost === null && replaceWith === null) return connectButtonHtml(busy, icon);
  const asking = replaceWith !== null, id = 'pandaos-boat-replace-question';
  const confirm = replaceWith === null ? '' : overlayLayer('pandaos-replace-confirm',
    questionHtml(id, replaceQuestion(otherHost, replaceWith), true)
    + confirmButtons(mini('boat-replace-cancel', 'boat-replace-cancel', 'Cancel')
    + dangerButton('boat-replace-confirm', busy, 'Replace connection', true)), true, groupAttrs(id));
  return `<div class="pandaos-overlay pandaos-replace-swap" data-replace-swap>`
    + `${overlayLayer('pandaos-replace-main', connectButtonHtml(busy, icon, !asking), !asking)}`
    + `${confirm}</div>`;
}
function boatUrlField(view: BoatFormView): string {
  const id = view.full ? 'pandaos-boat-url' : 'pandaos-boat-url-inline';
  const options = { type: 'url', placeholder: 'e.g. https://api.boat.example.com/api/v1', hint: BOAT_URL_HINT, tall: true };
  if (view.full || view.boatMode) return fieldHtml(id, 'boatApiUrl', 'API URL', view.draftUrl, options, view.urlError);
  return `<div class="${fieldClass(true)}"><label for="${id}">API URL</label><input id="${id}" type="url" data-boat-url `
    + `value="${esc(view.url)}" placeholder="${esc(options.placeholder)}" autocomplete="off" autocapitalize="off" spellcheck="false" `
    + `aria-invalid="${Boolean(view.urlError)}" aria-describedby="${id}-hint ${id}-error">`
    + `<small class="pandaos-field-hint" id="${id}-hint">${esc(BOAT_URL_HINT)}</small>`
    + `<small class="pandaos-field-error" id="${id}-error" data-boat-error="url">${esc(view.urlError)}</small></div>`;
}
function boatKeyRow(view: BoatFormView, icon: IconFn): string {
  const other = view.otherHost ? `<p class="pandaos-note" data-tone="warn" data-boat-other-host="${esc(view.otherHost)}">PandaCode is currently connected to ${esc(view.otherHost)}. `
    + 'Connecting this server replaces that boat connection.</p>' : '';
  const replace = boatReplaceSwapHtml(view.busy, view.otherHost, view.replaceWith, icon);
  return `${other}<div class="pandaos-key-row"><div class="pandaos-field"><label for="pandaos-boat-key">API key</label>`
    + '<input id="pandaos-boat-key" type="password" autocomplete="off" spellcheck="false" placeholder="Paste your boat API key" '
    + `aria-invalid="${Boolean(view.keyError)}" aria-describedby="pandaos-boat-key-hint pandaos-boat-key-error">`
    + '<small class="pandaos-field-hint" id="pandaos-boat-key-hint">Saved to PandaCode’s secret store only. Never written to '
    + 'pandaos.json or shown to agents.</small><small class="pandaos-field-error" id="pandaos-boat-key-error" data-boat-error="key">'
    + `${esc(view.keyError)}</small></div>${replace}</div>`;
}
/** The info row and the Disconnect question share one grid cell, so the row never changes height and Back/Continue
 * below it never move. */
function boatConnectedHtml(view: BoatFormView): string {
  const asking = view.confirmDisconnect, id = 'pandaos-boat-disconnect-question';
  const normal = `<span class="pandaos-connected-info"><strong>${view.differentEndpoint ? 'Connected to a different endpoint' : 'boat is connected'}</strong>`
    + `<small>${esc(view.differentEndpoint || view.detail || 'Key saved in PandaCode’s secret store')}</small></span><button type="button" `
    + `class="secondary-button pandaos-mini"${live(!asking, ' data-action="boat-disconnect"')} `
    + `${busyAttrs('boat-disconnect', view.busy, false, !asking)}>Disconnect</button>`;
  const confirm = questionHtml(id, DISCONNECT_QUESTION, asking)
    + confirmButtons(mini('boat-disconnect-cancel', 'boat-disconnect-cancel', 'Cancel', '', asking)
    + dangerButton('boat-disconnect-confirm', view.busy, 'Disconnect', asking));
  return `<div class="pandaos-connected"${view.matched ? ' data-boat-matched' : ''}${asking ? ' data-confirming' : ''}><span class="ds-dot ds-success" aria-hidden="true"></span>`
    + `<div class="pandaos-overlay pandaos-connected-swap">${overlayLayer('pandaos-connected-main', normal, !asking)}`
    + `${overlayLayer('pandaos-connected-confirm', confirm, asking, groupAttrs(id))}</div></div>`;
}
export function boatFormMarkup(view: BoatFormView, icon: IconFn): string {
  const probe = view.full ? `<div class="pandaos-probe"><button type="button" class="secondary-button" data-action="probe-boat" `
    + `${busyAttrs('probe-boat', view.probe.running)}>${icon('activity')}Check /healthz</button>`
    + `<span class="pandaos-probe-slot">${probePill(view.probe, 'boat')}</span></div>` : '';
  return `<div class="pandaos-boat-form">${view.matched && !view.full ? '' : boatUrlField(view)}${probe}`
    + `<div class="pandaos-boat-state" data-boat-state>${boatStateMarkup(view, icon)}</div></div>`;
}
export function boatStateMarkup(view: BoatFormView, icon: IconFn): string {
  const state = (view.matched || view.differentEndpoint ? boatConnectedHtml(view) : '')
    + (view.matched ? '' : boatKeyRow(view, icon));
  return state + (view.full ? '' : boatErrorHtml(view.error));
}

const boatErrorHtml = (error: string) => error
  ? `<p class="pandaos-error pandaos-boat-error">${esc(error)}</p>` : '';

/* ---------- Walkthrough ---------- */

type GuideState = { done: boolean; detected: boolean; wrapped: boolean };
/** One walkthrough step: number or check, title and audience, detail, command and `extra` (trusted view markup). */
export function guideCardHtml(block: PandaOsCommandBlock, index: number, state: GuideState, extra: string, icon: IconFn): string {
  const box = `pandaos-check-${esc(block.id)}`, { done, detected } = state;
  const command = block.command ? codeBlockHtml({
    label: block.audience === 'dns' ? 'DNS' : block.language, preLabel: `${block.title} command`, code: block.command,
    copyId: block.id, focusKey: `copy-${block.id}`, copyLabel: `Copy ${block.title} command`, buttonText: 'Copy',
  }, state.wrapped, icon) : '';
  const chip = detected ? `<span class="ds-chip pandaos-detected">${icon('check')}Detected</span>` : '';
  return `<li class="pandaos-guide-step" data-step-id="${esc(block.id)}" ${done ? 'data-done' : ''}>
      <span class="pandaos-guide-mark" aria-hidden="true">${done ? icon('check') : index + 1}</span>
      <div class="pandaos-guide-main">
        <div class="pandaos-guide-title"><strong id="${box}-title">${esc(block.title)}</strong>`
    + `<span class="ds-chip" data-audience="${esc(block.audience)}">${esc(AUDIENCE_LABELS[block.audience])}</span>${chip}`
    + `<label class="pandaos-done-toggle" title="${detected ? 'Detected by PandaCode' : 'Mark done'}">`
    + `<input type="checkbox" class="pandaos-check" id="${box}" data-check="${esc(block.id)}" aria-labelledby="${box}-title ${box}-done" `
    + `${done ? 'checked' : ''} ${detected ? 'disabled' : ''}><span id="${box}-done">${detected ? 'Detected' : 'Done'}</span></label></div>
        <small>${esc(block.detail)}</small>${command}${extra}
      </div>
    </li>`;
}
/** Sticky-bar buttons that jump to each walkthrough phase heading (`#pandaos-phase-<index>`); the active one is marked. */
export function phaseNavHtml(phases: string[], active = -1): string {
  const buttons = phases.map((phase, index) => `<button type="button" class="secondary-button pandaos-mini" data-action="jump-phase" `
    + `data-phase="${index}" data-focus-key="jump-phase-${index}"${index === active ? ' aria-current="true"' : ''}>${esc(phase)}</button>`);
  return `<nav class="pandaos-phase-jumps" aria-label="Jump to phase">${buttons.join('')}</nav>`;
}
/** Below 520px the pills hide; this compact select keeps every phase reachable without a taller sticky bar. */
export function phaseSelectHtml(phases: string[], active = -1): string {
  const options = phases.map((phase, index) =>
    `<option value="${index}"${index === active ? ' selected' : ''}>${esc(phase)}</option>`).join('');
  return `<select class="pandaos-phase-select" aria-label="Jump to phase" data-phase-select data-focus-key="phase-select">${options}</select>`;
}
export interface WalkthroughView {
  os: PandaOsHostOs; osSwitch: boolean; done: number; total: number; activePhase: number;
  sections: { phase: string; start: number; items: string[] }[];
}
export function walkthroughMarkup(view: WalkthroughView, icon: IconFn): string {
  const titled = view.sections.length > 1;
  const osSwitch = view.osSwitch ? segHtml('This computer', 'os',
    [{ id: 'macos', label: 'macOS' }, { id: 'linux', label: 'Linux' }, { id: 'windows', label: 'Windows' }], view.os) : '';
  const phases = view.sections.map(section => section.phase);
  // The select gets the first row on narrow panes. Wide panes hide it and show the phase pills below Continue.
  const [select, jumps] = titled ? [phaseSelectHtml(phases, view.activePhase), phaseNavHtml(phases, view.activePhase)] : ['', ''];
  const sections = view.sections.map((section, index) => {
    const heading = titled ? `<h5 class="pandaos-phase" id="pandaos-phase-${index}" tabindex="-1">${esc(section.phase)}</h5>` : '';
    return `${heading}<ol class="pandaos-guide" role="list" start="${section.start}">${section.items.join('')}</ol>`;
  }).join('');
  // The sticky-bar Continue stays secondary even once every step is ticked: "Continue to Launch agent" at the bottom is
  // the page's one primary button.
  return `<p class="pandaos-lead">Work down the list. PandaCode ticks steps it can see for itself.</p>${osSwitch}
      <div class="pandaos-guide-bar">${select}<div class="pandaos-progress">${meter(view.done, view.total)}</div>`
    + `<button type="button" class="secondary-button pandaos-mini" data-action="next" data-focus-key="next-top" `
    + `aria-label="Continue to step 4: Launch agent">Continue${icon('forward')}</button>${jumps}</div>
      ${sections}
      <div class="pandaos-actions">${backButton(icon)}<span class="pandaos-spacer"></span>`
    + '<button type="button" class="primary-button" data-action="next" data-focus-key="next">'
    + `Continue to Launch agent${icon('forward')}</button></div>`;
}

/* ---------- Launch ---------- */

export function summaryHtml(rows: [string, string][]): string {
  const items = rows.map(([key, value]) => `<div><dt>${esc(key)}</dt><dd>${esc(value)}</dd></div>`).join('');
  return `<div class="pandaos-summary"><dl>${items}</dl></div>`;
}
/** Launch: the Ask first / Auto / Full access segment and the chosen harness's own policy for the selected mode. */
export function approvalsHtml(
  mode: LaunchMode, available: (id: LaunchMode) => boolean, chosen: Pick<Provider, 'id' | 'name'> | undefined, osInstall: boolean,
): string {
  const noteFor = (id: LaunchMode) => {
    if (osInstall && id !== 'ask') return { text: OS_INSTALL_MODE_DISABLED, warn: true };
    if (osInstall && chosen && !isPromptingStandardHarness(chosen.id)) return { text: OS_INSTALL_HARNESS_REQUIRED, warn: true };
    if (chosen && !available(id)) return { text: id === mode ? NO_SAFE_MODE : `Not available for ${chosen.name}.`, warn: true };
    return launchModeNote(id, chosen, chosen ? approvalModes(chosen.id).find(item => item.id === id)?.description : undefined);
  };
  const note = noteFor(mode);
  // Each option keeps its own description. The OS-install restriction is visible even when another mode is selected.
  const buttons = LAUNCH_MODES.map(item => `<button type="button" data-launch-mode="${esc(item.id)}" aria-pressed="${item.id === mode}" `
    + `${available(item.id) ? '' : 'disabled'} data-focus-key="launch-mode-${esc(item.id)}" aria-describedby="pandaos-approval-desc-${esc(item.id)}">`
    + `${esc(item.label)}</button>`).join('');
  const descriptions = LAUNCH_MODES.map(item => {
    const id = `pandaos-approval-desc-${esc(item.id)}`, text = esc(noteFor(item.id).text);
    return item.id === 'full' && osInstall ? `<small id="${id}">Auto and Full access. ${text}</small>`
      : `<span class="sr-only" id="${id}">${text}</span>`;
  }).join('');
  return `<fieldset class="pandaos-fieldset"><legend id="pandaos-legend-approvals">Approvals</legend><div class="ds-seg pandaos-seg" `
    + `role="group" aria-labelledby="pandaos-legend-approvals">${buttons}</div><p class="pandaos-note" id="pandaos-approval-note" `
    + `${note.warn ? 'data-tone="warn"' : ''}>${esc(note.text)}</p>${descriptions}</fieldset>`;
}
export interface LaunchView {
  rows: [string, string][]; mode: LaunchMode; available: (id: LaunchMode) => boolean; chosen?: Provider;
  shown: Provider[]; total: number; collapsedLimit: number; showAll: boolean; blocked: boolean; launching: boolean;
  onServer: boolean; consoleFirst: boolean; osInstall: boolean; error: string; title: string; prompt: string; promptOpen: boolean; promptWrapped: boolean;
  /** The "start anyway?" question (always laid out so the footer keeps one height) and whether it is open. */
  confirmQuestion: string; confirming: boolean;
}
function harnessPicker(view: LaunchView): string {
  if (!view.total) {
    return '<p class="pandaos-note" data-tone="warn">No agent harness is installed yet. <button type="button" '
      + 'class="pandaos-link-button" data-action="open-harnesses">Open Settings → Agents → Harnesses</button></p>';
  }
  const cards = view.shown.map(provider => {
    const on = provider.id === view.chosen?.id;
    return `<button type="button" role="radio" class="pandaos-harness" data-harness="${esc(provider.id)}" aria-checked="${on}" `
      + `tabindex="${on ? 0 : -1}" data-focus-key="harness-${esc(provider.id)}" title="${esc(provider.name)}">`
      + `${providerLogo(provider.id)}<span>${esc(provider.name)}</span></button>`;
  }).join('');
  const more = view.total > view.collapsedLimit ? '<button type="button" class="pandaos-link-button pandaos-more" '
    + `data-action="toggle-harnesses" data-focus-key="toggle-harnesses" aria-expanded="${view.showAll}">`
    + `${view.showAll ? 'Show fewer' : `Show all ${view.total} harnesses`}</button>` : '';
  return `<div class="pandaos-harness-grid" role="radiogroup" aria-labelledby="pandaos-legend-harness">${cards}</div>${more}`;
}
/** The normal footer (safety chip, Back, Review in chat, Launch); inert while the "start anyway?" check is open. */
function launchMainHtml(view: LaunchView, icon: IconFn, on: boolean): string {
  const safety = launchSafety(view.mode, view.chosen);
  const launchLabel = view.consoleFirst ? 'Launch ISO install agent' : view.onServer ? 'Launch agent on server' : 'Launch setup agent';
  const labels = `<span class="pandaos-overlay pandaos-launch-labels"><span aria-hidden="${view.launching}">${launchLabel}</span>`
    + `<span aria-hidden="${!view.launching}">Starting…</span></span>`;
  const buttons = `<button type="button" class="secondary-button"${live(on, ' data-action="review-in-chat"')} `
    + `${busyAttrs('review', view.launching, view.blocked, on)}>${icon('chat')}Review in chat</button>`
    + `<button type="button" class="primary-button"${live(on, ' data-action="launch"')} ${busyAttrs('launch', view.launching, view.blocked, on)} `
    + `data-title="${esc(view.title)}">${icon('bot')}${labels}</button>`;
  return `<span class="pandaos-safety" data-tone="${esc(safety.tone)}">${icon(safety.icon)}${esc(safety.text)}</span>`
    + `<div class="pandaos-actions"><button type="button" class="secondary-button"${live(on, ' data-action="back"')}>${icon('back')}Back</button>`
    + `<span class="pandaos-spacer"></span>${buttons}</div>`;
}
/** The risky auto-send check: Cancel (focused first), Review in chat (recommended) and Start anyway (armed after 500ms). */
function launchConfirmHtml(question: string, active: boolean, icon: IconFn): string {
  const buttons = mini('launch-confirm-cancel', 'launch-confirm-cancel', 'Cancel', '', active)
    + `<button type="button" class="primary-button pandaos-mini"${live(active, ' data-action="review-in-chat" data-focus-key="launch-confirm-review"')}>`
    + `${icon('chat')}Review in chat</button>` + mini('launch-confirm', 'launch-confirm', 'Start anyway', ' pandaos-danger', active);
  const body = `<p class="pandaos-confirm-question"${live(active, ' id="pandaos-launch-confirm-q"')}>${esc(question)}</p>`
    + `<div class="pandaos-confirm-buttons">${buttons}</div>`;
  return overlayLayer('pandaos-confirm pandaos-confirm--danger', body, active, groupAttrs('pandaos-launch-confirm-q'));
}
export function launchMarkup(view: LaunchView, icon: IconFn): string {
  const code = codeBlockHtml({
    label: 'Agent prompt', preLabel: 'Agent instructions', code: view.prompt, copyId: '__prompt', focusKey: 'copy-prompt',
    copyLabel: 'Copy prompt: agent instructions', buttonText: 'Copy prompt',
  }, view.promptWrapped, icon);
  // The normal footer and the confirmation share one grid cell, the inactive layer kept as an inert spacer: opening
  // the question never moves anything (0px layout shift) and keeps it where the Launch button was.
  return `${summaryHtml(view.rows)}
      <fieldset class="pandaos-fieldset"><legend id="pandaos-legend-harness">Agent harness</legend>${harnessPicker(view)}</fieldset>
      ${approvalsHtml(view.mode, view.available, view.chosen, view.osInstall)}
      <details class="pandaos-prompt" ${view.promptOpen ? 'open' : ''}><summary data-focus-key="launch-prompt-summary">${icon('chevron')}Preview exact agent instructions</summary>`
    + `${code}</details>
      <div class="pandaos-wizard-footer pandaos-launch-footer pandaos-overlay"${view.confirming ? ' data-confirming' : ''}>`
    + `${overlayLayer('pandaos-launch-main', launchMainHtml(view, icon, !view.confirming), !view.confirming)}`
    + `${launchConfirmHtml(view.confirmQuestion, view.confirming, icon)}</div>` + inlineWizardErrorHtml(view.error, icon);
}

/* ---------- Region: the wizard for one view state ---------- */

/** The boat API URL (with /healthz check) and key. `full` is the Configure form of a boat-server setup; the compact
 * form sits inside the walkthrough's "Connect boat in PandaCode" step so that step never dead-ends. */
export function boatFormView(s: PandaOsViewState, full: boolean): BoatFormView {
  const { draft } = s, url = connectUrl(s), matched = boatMatchesTarget(s, draft), boatMode = draft.mode === 'boat-server';
  const expected = defaultBoatUrl(draft);
  const differentEndpoint = !matched && !boatMode && s.boat?.connected
    ? `(${s.boat.apiUrl || boatHostOf(s)}) — this setup expects ${expected}` : '';
  return {
    full, boatMode, url, differentEndpoint, draftUrl: s.draft.boatApiUrl, urlError: full || boatMode ? fieldError(s, 'boatApiUrl') : s.boatUrlErr,
    keyError: s.boatKeyErr, error: s.boatError, matched,
    // Same host, another path (two teams on one server): both sides name their path, never "X with X".
    otherHost: boatConnected(s) && !matched ? boatEndpointOf(s, s.confirmBoatReplaceUrl ?? url) : null,
    detail: s.boat?.detail ?? '', busy: s.boatBusy, probe: s.boatProbe, confirmDisconnect: s.confirmBoatDisconnect,
    replaceWith: s.confirmBoatReplaceUrl === null ? null
      : boatEndpointLabel(s.confirmBoatReplaceUrl, s.boat?.apiUrl) || hostOf(s.confirmBoatReplaceUrl),
  };
}
function boatFormFor(s: PandaOsViewState, full: boolean, icon: IconFn): string {
  return boatFormMarkup(boatFormView(s, full), icon);
}
function deviceChooser(s: PandaOsViewState): string {
  if (!s.remote?.signedIn || matchedDevice(s, s.draft)) return '';
  const candidates = candidateDevices(s, s.draft);
  if (!candidates.length) return '';
  const rows = candidates.map(({ id, name, online, fingerprint }) => {
    return `<li class="pandaos-device"><span class="pandaos-device-main"><strong>${esc(name)}</strong>`
      + `<small>${online ? 'Online' : 'Offline'} · Device ID <code class="pandaos-device-id">${esc(id)}</code></small>`
      + (fingerprint ? `<small>Fingerprint <code>${esc(fingerprint)}</code></small>` : '') + '</span>'
      + `<button type="button" class="secondary-button pandaos-mini" data-action="bind-device" data-device-id="${esc(id)}" `
      + `${busyAttrs(`bind-device-${esc(id)}`, s.saving)} aria-label="Confirm this box, ${esc(name)}, device ${esc(id)}">`
      + 'Confirm this box</button></li>';
  }).join('');
  return '<small>Run this on the box to compare the full device ID before confirming.</small>'
    + `<small><code class="pandaos-device-id">${esc(REMOTE_DEVICE_ID_CMD)}</code></small>`
    + `<ul class="pandaos-device-chooser" role="list" aria-label="Matching boxes">${rows}</ul>`;
}
function walkthroughFor(s: PandaOsViewState, icon: IconFn): string {
  const { draft } = s, blocks = buildSetupCommands(draft, s.os);
  const items = buildChecklist(draft, liveContext(s, draft)), { done, total } = checklistProgress(items);
  const state = new Map(items.map(item => [item.id, item]));
  // "This computer" only shows when some step differs between macOS, Linux and Windows.
  const osSwitch = new Set((['macos', 'linux', 'windows'] as const).map(os => JSON.stringify(buildSetupCommands(draft, os)))).size > 1;
  const gotoLaunch = '<button type="button" class="secondary-button pandaos-mini" data-action="goto-launch">'
    + `${icon('bot')}Go to Launch agent</button>`;
  const extraFor = (block: PandaOsCommandBlock) => block.id === 'local-connect' && !s.remote?.signedIn
    ? signInCardFor(s, 'guide', signInPlace(s) === 'guide' || !signInActive(s), icon)
    : block.id === 'boat-connect' ? boatFormFor(s, false, icon)
    : block.id === 'panda-connect-verify' ? deviceChooser(s) : block.id === 'launch-agent' ? gotoLaunch : '';
  const sections = phaseSections(blocks, (block, index) => {
    const item = state.get(block.id), wrapped = s.wrappedCode.has(block.id);
    return guideCardHtml(block, index, { done: item?.done ?? false, detected: item?.detected ?? false, wrapped }, extraFor(block), icon);
  });
  return walkthroughMarkup({ os: s.os, osSwitch, done, total, sections, activePhase: Math.min(s.activePhase, sections.length - 1) }, icon);
}
function launchFor(s: PandaOsViewState, icon: IconFn): string {
  const { draft } = s, { title, prompt } = buildInstallAgentPrompt(draft);
  const list = harnessesOf(s), { chosen, available, mode, blocked } = launchState(s);
  const keyText = boatMatchesTarget(s, draft) ? 'Saved in the secret store'
    : boatConnected(s) ? `Not connected (PandaCode uses ${boatHostOf(s)})` : 'Not connected yet';
  // Many harnesses: the top few (always the chosen and default one) plus "Show all", so Launch stays in view.
  const collapsed = list.length > HARNESS_PREVIEW && !s.showAllHarnesses;
  const order = [chosen, s.defaultProvider, ...list.map(item => item.id)].filter(id => list.some(item => item.id === id));
  const keep = new Set(collapsed ? [...new Set(order)].slice(0, HARNESS_PREVIEW) : list.map(item => item.id));
  return launchMarkup({
    rows: launchSummaryRows(draft, keyText), mode, available, chosen: list.find(item => item.id === chosen),
    shown: list.filter(item => keep.has(item.id)), total: list.length, collapsedLimit: HARNESS_PREVIEW, showAll: s.showAllHarnesses,
    blocked, launching: s.launching, onServer: draft.mode === 'install-remote', consoleFirst: consoleFirstIso(draft),
    osInstall: isOsInstall(draft.mode),
    error: s.wizardError, title, prompt, promptOpen: s.promptOpen,
    promptWrapped: s.wrappedCode.has('__prompt'), confirmQuestion: launchConfirmQuestion(s), confirming: s.confirmLaunch,
  }, icon);
}
function stageFor(s: PandaOsViewState, icon: IconFn): string {
  const { draft } = s;
  if (s.step === 0) return chooseMarkup({ target: draft, modeChosen: s.modeChosen, lockedHint: s.lockedHint }, icon);
  if (s.step === 2) return walkthroughFor(s, icon);
  if (s.step === 3) return launchFor(s, icon);
  return configureMarkup({
    target: draft, errorFor: key => fieldError(s, key), sshPortRaw: s.sshPortRaw, sshProbe: s.sshProbe,
    sshMissing: Boolean(s.snapshot && !s.snapshot.sshInstalled), saving: s.saving,
    continueOff: s.showErrors && !validateTarget(draft).valid, boatForm: draft.mode === 'boat-server' ? boatFormFor(s, true, icon) : '',
    error: s.wizardError, boatError: draft.mode === 'boat-server' ? s.boatError : '',
  }, icon);
}
export function wizardRegion(s: PandaOsViewState, icon: IconFn): string {
  // Visited is not done: Walkthrough only counts as done once every step is ticked.
  const { done, total } = checklistProgress(buildChecklist(s.draft, liveContext(s, s.draft)));
  const visited = s.walkthroughVisited || s.step > 2, valid = validateTarget(s.draft).valid;
  const rail = stepRailHtml(s.step, STEPS.map((_, index) => {
    const complete = index === 0 ? index < s.step && s.modeChosen : index === 1 ? index < s.step && valid
      : index === 2 && total > 0 && done === total;
    const progress = index === 2 && visited && !complete;
    const status = complete ? ', done' : progress ? `, ${done} of ${total} steps done` : '';
    return { open: unlocked(s, index), complete, status, badge: progress && total ? `${done}/${total}` : undefined };
  }), icon);
  const error = s.wizardError, walkthrough = s.step === 2;
  const retry = walkthrough ? ` <button type="button" class="secondary-button pandaos-mini" data-action="save" ${busyAttrs('retry-save', s.saving)}>`
    + `${s.saving ? 'Saving…' : 'Retry save'}</button>` : '';
  const floating = walkthrough && error.startsWith('Couldn’t save progress:');
  const banner = error && (s.step === 0 || walkthrough) ? wizardErrorHtml(error, floating, retry) : '';
  const stage = STEPS[s.step];
  return `<nav class="pandaos-steps-nav" aria-label="Setup steps"><ol class="pandaos-steps" role="list">${rail}</ol></nav>
      <div class="pandaos-stage" data-step-body="${stage.id}">`
    + `<h4 class="pandaos-stage-title" tabindex="-1" id="pandaos-stage-title">${esc(stage.label)}</h4>`
    + `${walkthrough && !floating ? banner : ''}${stageFor(s, icon)}</div>${!walkthrough || floating ? banner : ''}`;
}
