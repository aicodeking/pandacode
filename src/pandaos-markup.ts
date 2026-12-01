/* PandaOS view markup (Settings → Connections → PandaOS): the shared builders, the step rail, the status hero, sign-in
 * and the fleet. The wizard's steps live in pandaos-wizard-markup.ts, which imports from here (never the reverse).
 * Pure HTML builders: no DOM access and no state. The view (pandaos-settings.ts) passes plain view objects and dom.ts
 * `icon` in, so this module stays testable and DOM-free. */
import type { RemoteDevice } from './remote-types';
import { NAME_MAX, STEPS, modeInfo, plural, profileInfo, targetSubtitle, targetTitle } from './pandaos-core';
import type { PandaOsBoatProbe, PandaOsSshProbe, PandaOsTarget, PandaOsTargetInput, Probe } from './pandaos-core';
import {
  boatConnected, boatHostOf, boatMatchesTarget, checklistProgress, discardQuestion, linuxDevices, liveContext, matchedDevice,
  signInActive, signInPlace, type PandaOsViewState,
} from './pandaos-selectors';
import { buildChecklist } from './pandaos-walkthrough';

export type IconFn = (name: string) => string;
/** `tall`: a field whose errors wrap to two lines on narrow panes, so both lines stay reserved there. */
export type FieldOptions = { placeholder?: string; type?: string; hint?: string; inputmode?: string; tall?: boolean };
export const fieldClass = (tall?: boolean) => `pandaos-field${tall ? ' pandaos-field--tall-err' : ''}`;

/** HTML-escapes text (the same rules as dom.ts `escape`, without its DOM imports). */
export const esc = (value: unknown) => String(value ?? '')
  .replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]!));
/** Attributes only an active overlay layer carries (ids, roles, ARIA references, actions, focus keys): the inactive
 * layer is rendered without them, so it has no duplicate ids, announces nothing and is no click target. */
export const live = (on: boolean, attrs: string) => on ? attrs : '';
/** Busy async buttons stay focusable (aria-disabled, never `disabled`) so Enter never drops focus to <body>. */
export const busyAttrs = (key: string, busy: boolean, off = false, on = true) =>
  `${live(on, `data-focus-key="${key}" `)}${busy ? 'aria-disabled="true" aria-busy="true"' : off ? 'disabled' : ''}`;
export const mini = (action: string, key: string, body: string, extra = '', on = true) =>
  `<button type="button" class="secondary-button pandaos-mini${extra}"${live(on, ` data-action="${action}" data-focus-key="${esc(key)}"`)}>`
  + `${body}</button>`;

export function meter(done: number, total: number, on = true): string {
  const [d, t] = [Number(done), Number(total)], value = t ? Math.round(d / t * 100) : 0;
  const aria = live(on, ` role="progressbar" aria-valuemin="0" aria-valuemax="${t}" aria-valuenow="${d}" aria-label="${d} of ${t} steps done"`);
  return `<span class="ds-meter pandaos-progress-track"${aria}><span style="--ds-value:${value}%"></span></span><small>${d}/${t} steps</small>`;
}

/** A fragment painted with innerHTML is never a live region (a repaint would re-announce it): `data-notice` holds the
 * text pandaos-settings.ts announces once, through its single live region, when the notice first appears. */
export const notice = (text: string) => ` data-notice="${esc(text)}"`;
/** The rail's hidden "locked" suffix; pandaos-settings.ts adds and removes it in place as validity changes. */
export const LOCKED_STEP_HTML = '<span class="sr-only pandaos-step-locked">, locked</span>';
export const REMOVE_NOTE = 'Only this saved entry is removed; the box and keys stay.';
/** One layer of a `.pandaos-overlay`: every layer shares one grid cell (`grid-area: 1 / 1`), so switching between
 * the normal row and an inline confirmation never changes the height of anything around it (0px layout shift).
 * Callers build an inactive layer's `html` with `live(false, …)` attributes; `attrs` (a group role and its labels)
 * only apply while the layer is active, and an inactive one is `inert` and `aria-hidden`. */
export function overlayLayer(cls: string, html: string, active: boolean, attrs = ''): string {
  return `<div class="pandaos-layer ${cls}"${active ? attrs : ' aria-hidden="true" inert'}>${html}</div>`;
}
/** A confirmation question that can wrap around long names. */
export const questionHtml = (id: string, text: string, on = true) =>
  `<small class="pandaos-confirm-q"${live(on, ` id="${esc(id)}"`)} title="${esc(text)}">${esc(text)}</small>`;
export const confirmButtons = (buttons: string) => `<span class="pandaos-confirm-buttons">${buttons}</span>`;
export const groupAttrs = (labelId: string, describedBy = '') =>
  ` role="group" aria-labelledby="${esc(labelId)}"${describedBy ? ` aria-describedby="${esc(describedBy)}"` : ''}`;

export function probePill(probe: Probe<PandaOsSshProbe | PandaOsBoatProbe>, kind: 'ssh' | 'boat'): string {
  const pill = (tone: string, dot: string, text: string) =>
    `<span class="pandaos-pill"${tone ? ` data-tone="${tone}"` : ''}><span class="ds-dot ${dot}"></span>${esc(text)}</span>`;
  if (probe.running) return '<span class="pandaos-pill"><span class="ds-dot pandaos-pulse"></span>Checking…</span>';
  if (probe.error) return pill('danger', 'ds-danger', probe.error);
  const result = probe.result;
  if (!result) return '';
  if (!result.reachable) return pill('danger', 'ds-danger', result.error || 'Not reachable');
  const latency = result.latencyMs != null ? `${result.latencyMs} ms` : '';
  // Reachable with an error: the port answered but not as expected (for SSH, no SSH greeting). Never green.
  if (result.error) return pill('warn', 'ds-warn', [result.error, latency].filter(Boolean).join(' · '));
  const extra = kind === 'ssh' ? (result as PandaOsSshProbe).banner ?? ''
    : (result as PandaOsBoatProbe).statusCode ? `HTTP ${(result as PandaOsBoatProbe).statusCode}` : '';
  return pill('success', 'ds-success', ['Reachable', latency, extra].filter(Boolean).join(' · '));
}

/** A labelled text field with a hint and a one-line error slot; `error` is '' while the field shows none. */
export function fieldHtml(id: string, key: string, label: string, value: string | number, options: FieldOptions, error: string): string {
  const [i, k] = [esc(id), esc(key)];
  const mode = options.inputmode ? ` inputmode="${esc(options.inputmode)}"` : '';
  return `<div class="${fieldClass(options.tall)}"><label for="${i}">${esc(label)}</label>`
    + `<input id="${i}" type="${esc(options.type ?? 'text')}" data-field="${k}" value="${esc(String(value))}" `
    + `placeholder="${esc(options.placeholder ?? '')}"${mode} autocomplete="off" autocapitalize="off" spellcheck="false" `
    + `aria-invalid="${Boolean(error)}" aria-describedby="${i}-hint ${i}-error">`
    + `<small class="pandaos-field-hint" id="${i}-hint">${esc(options.hint ?? '')}</small>`
    + `<small class="pandaos-field-error" id="${i}-error" data-error-for="${k}">${esc(error)}</small></div>`;
}
export function segHtml(label: string, key: string, options: { id: string; label: string }[], value: string): string {
  const k = esc(key);
  const buttons = options.map(option => `<button type="button" data-seg="${k}" data-value="${esc(option.id)}" `
    + `aria-pressed="${option.id === value}" data-focus-key="seg-${k}-${esc(option.id)}">${esc(option.label)}</button>`).join('');
  return `<div class="pandaos-seg-row"><span class="pandaos-seg-label" id="pandaos-seg-${k}">${esc(label)}</span>`
    + `<div class="ds-seg pandaos-seg" role="group" aria-labelledby="pandaos-seg-${k}">${buttons}</div></div>`;
}

export interface CodeBlockSpec {
  label: string; preLabel: string; code: string; copyId: string; focusKey: string; copyLabel: string; buttonText: string;
}
/** Bordered code inset: a slim header (label, Wrap, Copy) above the scrollable <pre>, so buttons never cover code. */
export function codeBlockHtml(spec: CodeBlockSpec, wrapped: boolean, icon: IconFn): string {
  const id = esc(spec.copyId);
  return `<div class="pandaos-code" ${wrapped ? 'data-wrapped' : ''}><div class="pandaos-code-head">`
    + `<span class="pandaos-code-label">${esc(spec.label)}</span><span class="pandaos-code-tools">`
    + `<button type="button" class="secondary-button pandaos-mini pandaos-code-btn" data-wrap="${id}" aria-pressed="${wrapped}" `
    + `data-focus-key="wrap-${id}" aria-label="Wrap long lines: ${esc(spec.preLabel)}">Wrap</button>`
    + `<button type="button" class="secondary-button pandaos-mini pandaos-copy pandaos-code-btn" data-copy="${id}" `
    + `data-focus-key="${esc(spec.focusKey)}" aria-label="${esc(spec.copyLabel)}">${icon('copy')}<span>${esc(spec.buttonText)}</span>`
    + `</button></span></div><pre data-scroll-key="${id}" data-focus-key="code-${id}" data-pre-label="${esc(spec.preLabel)}"><code>${esc(spec.code)}</code></pre></div>`;
}
/* ---------- Step rail ---------- */

export interface RailItem { open: boolean; complete: boolean; status: string; badge?: string }
/** Every step is a plain tab stop in a <nav> (arrow keys are only an enhancement); the current one has
 * aria-current="step". `badge` is a visible "1/21" for a walkthrough that was visited but is not finished. */
export function stepRailHtml(step: number, items: RailItem[], icon: IconFn): string {
  return STEPS.map((item, index) => {
    const { open, complete, status, badge } = items[index];
    const current = index === step ? ' aria-current="step"' : '', locked = open ? '' : ' aria-disabled="true"';
    const mark = complete ? icon('check') : String(index + 1);
    const badgeHtml = badge ? `<span class="pandaos-step-badge" aria-hidden="true">${esc(badge)}</span>` : '';
    return `<li><button type="button" class="pandaos-step" data-step="${index}"${current} tabindex="0"${locked} `
      + `data-focus-key="step-${index}"><span class="pandaos-step-mark" aria-hidden="true">${mark}</span>`
      + `<span class="pandaos-step-label">${esc(item.label)}</span>${badgeHtml}${status ? `<span class="sr-only">${esc(status)}</span>` : ''}`
      + `${open ? '' : LOCKED_STEP_HTML}</button></li>`;
  }).join('');
}

/* ---------- Hero ---------- */

export interface HeroView {
  target: PandaOsTargetInput; modeChosen: boolean; live: boolean; onlineCount: number; signingIn: boolean;
  remote?: { configured: boolean; signedIn: boolean; account?: { login?: string } | null };
  /** The boat host PandaCode is connected to, or null. */
  boatHost: string | null;
  /** A "Discard unsaved changes … and start a new setup?" question, or null. */
  discardQuestion: string | null;
  signInCard: string;
  /** False while the untouched wizard already waits at step 0 right below and nothing is saved yet. */
  showCta: boolean;
  /** The wizard step (0 Choose … 3 Launch): past Choose, that step's own CTA is the page's one primary button. */
  step: number;
}
/** A hero badge's status dot and label, kept together so the dot never wraps onto a line of its own. */
const badgeLead = (on: boolean, text: string) =>
  `<span class="pandaos-badge-lead"><span class="ds-dot ${on ? 'ds-success' : ''}" aria-hidden="true"></span>`
  + `<span class="pandaos-badge-text">${text}</span></span>`;
/** A badge `<li>`: one with a trailing button keeps its tight right inset; a button-less one is balanced. */
const badgeItem = (body: string, button = '') =>
  `<li class="pandaos-badge${button ? '' : ' pandaos-badge--plain'}">${body}${button}</li>`;
function heroConnectBadge(view: HeroView, icon: IconFn): string {
  const { remote } = view, on = Boolean(remote?.signedIn);
  if (!remote) return badgeItem(badgeLead(on, 'Checking PandaCode Connect…'));
  if (!remote.configured) return badgeItem(badgeLead(on, 'PandaCode Connect isn’t available in this build'));
  if (remote.signedIn) {
    const who = `Signed in as <strong>@${esc(remote.account?.login ?? 'you')}</strong>`;
    return badgeItem(badgeLead(on, `${who} · ${plural(view.onlineCount, 'online Linux device')}`),
      mini('manage-remote', 'manage-remote', 'Manage Remote access'));
  }
  return badgeItem(badgeLead(on, 'PandaCode Connect is off'), '<button type="button" class="secondary-button pandaos-mini" '
    + `data-action="sign-in" ${busyAttrs('hero-sign-in', view.signingIn)}>${icon('github')}Sign in with GitHub</button>`);
}
function heroActions(view: HeroView, icon: IconFn): string {
  const editing = Boolean(view.target.id), asking = view.discardQuestion !== null;
  const question = view.discardQuestion ?? 'Discard unsaved changes and start a new setup?';
  const fresh = editing ? `<button type="button" class="secondary-button"${live(!asking, ' data-action="new-wizard"')} data-fresh `
    + `${live(!asking, 'data-focus-key="new-wizard-fresh"')}>Start a new setup</button>` : '';
  // Once a mode is chosen, the wizard's Continue or Launch is the sole primary.
  const tone = view.step > 0 || view.modeChosen ? 'secondary-button' : 'primary-button';
  const cta = `<button type="button" class="${tone}"${live(!asking, ' data-action="new-wizard" data-focus-key="new-wizard"')}>`
    + `${icon(editing ? 'edit' : 'plus')}${editing ? 'Edit configuration' : 'New setup wizard'}</button>${fresh}`;
  const confirm = questionHtml('pandaos-discard-question', question, asking)
    + confirmButtons(mini('discard-cancel', 'discard-cancel', 'Keep editing', '', asking)
    + mini('discard-confirm', 'discard-confirm', 'Start fresh', ' pandaos-danger', asking));
  // The CTA row and the Discard question share one grid cell: opening it never moves the hero or the page below.
  return overlayLayer('pandaos-hero-cta', cta, !asking) + overlayLayer('pandaos-confirm pandaos-hero-confirm', confirm, asking,
    `${groupAttrs('pandaos-discard-question')} data-region-confirm="discard"`);
}
const TOPOLOGY_SVG = '<svg viewBox="0 0 120 8" preserveAspectRatio="none"><line x1="0" y1="4" x2="120" y2="4"/>'
  + '<circle cx="30" cy="4" r="2.4"/><circle cx="60" cy="4" r="2.4"/><circle cx="90" cy="4" r="2.4"/></svg>';
/** The status hero: topology (this computer → box or boat server), Connect and boat badges, and the wizard CTA. */
export function heroMarkup(view: HeroView, icon: IconFn): string {
  const { target, remote } = view, boat = target.mode === 'boat-server';
  const state = view.live ? 'live' : !boat && target.pandaConnect && remote?.signedIn ? 'waiting' : 'idle';
  const pill = state === 'live' ? 'Live' : state === 'waiting' ? 'Waiting for a box' : 'Not connected';
  const ssh = target.mode === 'install-remote', t3 = target.t3Direct || target.t3Connect;
  const via = boat ? 'HTTPS API'
    : ssh && target.installMethod === 'iso' ? (target.pandaConnect ? 'Provider console ISO, then encrypted relay' : 'Provider console ISO')
    : target.pandaConnect && t3 ? (ssh ? 'SSH, then relay + T3' : 'Encrypted relay + T3')
    : target.pandaConnect ? (ssh ? 'SSH, then encrypted relay' : 'Encrypted relay')
    : target.t3Direct ? (ssh ? 'SSH, then direct T3' : 'Direct T3')
    : target.t3Connect ? (ssh ? 'SSH, then T3 Code Connect' : 'T3 Code Connect')
    : ssh ? 'SSH' : '';
  // The same name the fleet and prompts use (`targetTitle`): the saved name first, then the host.
  const farName = view.modeChosen || boat ? targetTitle(target) : 'PandaOS box';
  const farIcon = !boat && target.profile === 'desktop' ? 'monitor' : 'server';
  const boatText = view.boatHost !== null ? `Connected to <strong>${esc(view.boatHost)}</strong>` : 'Not configured';
  const label = `This computer to ${esc(farName)}${via ? ' over ' + esc(via) : ''}: ${esc(pill)}`;
  const actions = view.showCta || view.discardQuestion ? `<div class="pandaos-hero-actions pandaos-overlay">${heroActions(view, icon)}</div>` : '';
  return `<div class="pandaos-topology" role="img" aria-label="${label}" data-state="${state}">
        <div class="pandaos-node">${icon('monitor')}<span>This computer</span></div>
        <div class="pandaos-link" aria-hidden="true"><span class="pandaos-link-pill" data-state="${state}"><span class="ds-dot"></span>`
    + `${esc(pill)}</span>${TOPOLOGY_SVG}<small>${esc(via || 'No connector selected')}</small></div>
        <div class="pandaos-node">${icon(farIcon)}<span>${esc(farName)}</span></div>
      </div>
      <div class="pandaos-hero-body">
        <div class="pandaos-hero-copy"><h2 class="ds-title">PandaOS</h2>`
    + `<p>Agent-ready NixOS boxes and self-hosted microVM servers, set up step by step and connected to PandaCode.</p></div>
        <ul class="pandaos-badges" role="list">
          ${heroConnectBadge(view, icon)}
          ${badgeItem(badgeLead(view.boatHost !== null, `boat server · ${boatText}`))}
        </ul>
        ${view.signInCard}
        ${actions}
      </div>`;
}

/* ---------- Sign-in ---------- */

/** The GitHub device sign-in. Only the `owner` place (hero or the walkthrough's Connect step) shows the device code,
 * statuses and errors, so the same notice is never mounted twice. */
export interface SignInView {
  remote?: { configured: boolean }; signIn?: { verificationUri: string; userCode: string };
  signingIn: boolean; error: string; openUrlFailed: boolean; owner: boolean;
}
function deviceCodeHtml(view: SignInView, icon: IconFn): string {
  const url = view.signIn!.verificationUri, shown = url.replace(/^https?:\/\//, '').replace(/\/$/, '');
  const blocked = view.openUrlFailed ? '<p class="pandaos-note" data-tone="warn">Couldn’t open the browser '
    + `automatically — open ${esc(url)} and enter the code.</p>` : '';
  const buttons = '<button type="button" class="secondary-button pandaos-mini pandaos-copy" data-action="copy-code" '
    + `data-focus-key="copy-code" aria-label="Copy code">${icon('copy')}<span>Copy code</span></button>`
    + mini('open-device-url', 'open-url', `${icon('globe')}Open ${esc(shown)}`) + mini('cancel-sign-in', 'cancel-sign-in', 'Cancel');
  const waiting = 'Waiting for approval in your browser…';
  return `<div class="pandaos-signin" data-signin-card><p>Enter this code at <strong>${esc(url)}</strong>:</p>`
    + `<div class="pandaos-signin-row"><output class="pandaos-user-code" aria-label="Device code">${esc(view.signIn!.userCode)}</output>`
    + `${buttons}</div>${blocked}<small${notice(waiting)}>${waiting}</small></div>`;
}
export function signInCardMarkup(where: 'hero' | 'guide', view: SignInView, icon: IconFn): string {
  if (!view.remote) return '';
  if (!view.remote.configured) return where === 'guide' ? '<p class="pandaos-note">PandaCode Connect isn’t available in this build.</p>' : '';
  if (view.signIn && view.owner) return deviceCodeHtml(view, icon);
  const button = where === 'guide' ? '<button type="button" class="secondary-button pandaos-mini" data-action="sign-in" '
    + `${busyAttrs('guide-sign-in', view.signingIn)}>${icon('github')}Sign in with GitHub</button>` : '';
  if (!view.owner) {
    const elsewhere = view.signIn || view.signingIn ? '<small>Signing in from the PandaOS status panel above.</small>' : '';
    return `<div class="pandaos-signin">${button}${elsewhere}</div>`;
  }
  const status = view.signingIn ? `<small${notice('Starting GitHub sign-in…')}>Starting GitHub sign-in…</small>` : '';
  const error = view.error ? `<small class="pandaos-field-error"${notice(view.error)}>${esc(view.error)}</small>` : '';
  return `<div class="pandaos-signin">${button}${status}${error}</div>`;
}
/** The hero's compact stand-in while the walkthrough owns the device-code card. */
export const signInBadgeHtml = () => '<span class="pandaos-pill pandaos-signin-badge"><span class="ds-dot pandaos-pulse" '
  + 'aria-hidden="true"></span>Signing in…</span>';
export const signInCardFor = (s: PandaOsViewState, where: 'hero' | 'guide', owner: boolean, icon: IconFn) => signInCardMarkup(where, {
  remote: s.remote, signIn: s.signIn, signingIn: s.signingIn, error: s.signInError, openUrlFailed: s.openUrlFailed, owner,
}, icon);

/* ---------- Fleet ---------- */

export interface TargetCardView {
  online?: boolean; done: number; total: number; confirmRemove: boolean; removeError?: string;
  /** Which Discard question is asking (or null) and its real text. */
  discard: { asking: 'open' | 'launch' | null; question: string };
}
const DISCARD_LABELS = { open: 'Discard & open', launch: 'Discard & launch' } as const;
/** The card's details: setup and profile chips, where it points, and checklist progress. */
function targetDetails(target: PandaOsTarget, view: TargetCardView, on: boolean): string {
  const profile = target.mode === 'boat-server' ? '' : `<span class="ds-chip">${esc(profileInfo(target.profile).title)}</span>`;
  return `<div class="pandaos-chips"><span class="ds-chip">${esc(modeInfo(target.mode).short)}</span>${profile}</div>`
    + `<div class="pandaos-target-body"><small class="pandaos-target-where">${esc(targetSubtitle(target))}</small>`
    + `<div class="pandaos-progress">${meter(view.done, view.total, on)}</div></div>`;
}
/** The removal group's description is its usual reassurance or the error from the current attempt. */
function removeConfirm(target: PandaOsTarget, name: string, removeError?: string): string {
  const removeId = `pandaos-remove-question-${target.id}`, noteId = `pandaos-remove-note-${target.id}`;
  const note = removeError
    ? `<p class="pandaos-target-note pandaos-error pandaos-remove-error" id="${esc(noteId)}" tabindex="0"${notice(removeError)}>${esc(removeError)}</p>`
    : `<p class="pandaos-target-note pandaos-target-note--muted" id="${esc(noteId)}">${esc(REMOVE_NOTE)}</p>`;
  const body = questionHtml(removeId, `Remove ${name}?`) + note
    + `<div class="pandaos-card-confirm-row">${confirmButtons(mini('remove-cancel', `remove-cancel-${target.id}`, 'Cancel')
      + mini('remove-confirm', `remove-confirm-${target.id}`, 'Remove setup', ' pandaos-danger'))}</div>`;
  return overlayLayer('pandaos-card-confirm', body, true, groupAttrs(removeId, noteId));
}
/** The full Discard question is the group's only text (its label), in Remove's bold question style. */
function discardConfirm(kind: 'open' | 'launch', question: string): string {
  const body = `<p class="pandaos-target-note pandaos-confirm-q" id="pandaos-discard-question">${esc(question)}</p>`
    + `<div class="pandaos-card-confirm-row">${confirmButtons(mini('discard-cancel', 'discard-cancel', 'Keep editing')
      + mini('discard-confirm', 'discard-confirm', DISCARD_LABELS[kind], ' pandaos-danger'))}</div>`;
  return overlayLayer('pandaos-card-confirm pandaos-card-discard', body, true, groupAttrs('pandaos-discard-question'));
}
/** Below the head, the card's details and actions (`main`) size the stage; it never reads the draft and never leaves
 * the flow (it is just hidden while confirming). The confirmation shares that cell. Narrow cards with long
 * titles reserve space for the wrapped question based on the saved title, so edits cannot change the reservation. */
function targetStage(target: PandaOsTarget, view: TargetCardView, name: string): string {
  const asking = view.confirmRemove ? 'remove' : view.discard.asking ?? 'normal', on = asking === 'normal';
  const id = esc(target.id), n = esc(name);
  const button = (action: string, key: string, label: string, text: string) => '<button type="button" class="secondary-button '
    + `pandaos-mini"${live(on, ` data-action="${action}" data-focus-key="${key}-${id}" aria-label="${label}"`)}>${text}</button>`;
  const actions = button('open-target', 'open-target', `Open in wizard: ${n}`, 'Open in wizard')
    + button('launch-target', 'launch-target', `Launch agent: ${n}`, 'Launch agent') + button('remove', 'remove', `Remove ${n}`, 'Remove');
  const main = `${targetDetails(target, view, on)}<div class="pandaos-card-footer">${actions}</div>`;
  const confirm = asking === 'remove' ? removeConfirm(target, name, view.removeError)
    : asking === 'normal' ? '' : discardConfirm(asking, view.discard.question);
  const sizing = name.length >= NAME_MAX
    ? ' data-discard-sizing="' + esc('Discard unsaved changes to ' + 'W'.repeat(NAME_MAX) + ' and launch ' + name + '?') + '"' : '';
  return `<div class="pandaos-target-stage pandaos-overlay"${sizing}>${overlayLayer('pandaos-target-main', main, on)}${confirm}</div>`;
}
/** A saved setup's fleet card. Its confirmations share one grid cell with its details and actions. */
export function targetCardHtml(target: PandaOsTarget, view: TargetCardView, icon: IconFn): string {
  const name = targetTitle(target), { online } = view;
  const status = online === undefined ? '' : `<span class="ds-chip pandaos-status" ${online ? 'data-online' : ''}>`
    + `<span class="ds-dot ${online ? 'ds-success' : ''}" aria-hidden="true"></span>${online ? 'Online' : 'Offline'}</span>`;
  const confirming = view.confirmRemove ? ' data-confirming="remove"' : view.discard.asking ? ' data-confirming="discard"' : '';
  return `<li class="pandaos-target" data-target="${esc(target.id)}"${confirming}>
      <div class="pandaos-target-head"><span class="pandaos-target-icon">${icon(modeInfo(target.mode).icon)}</span>`
    + `<strong>${esc(name)}</strong>${status}</div>
      ${targetStage(target, view, name)}
    </li>`;
}

export interface FleetView {
  signedIn: boolean; devices: RemoteDevice[]; loaded: boolean; targetCount: number; cards: string[];
  loadError: string; loading: boolean; fleetError: string;
}
function deviceRowHtml(device: RemoteDevice): string {
  const state = device.online ? 'Online' : 'Offline', name = esc(device.name);
  return `<div class="pandaos-device" data-device="${esc(device.id)}"><span class="ds-dot ${device.online ? 'ds-success' : ''}" `
    + `${device.online ? 'data-online' : ''} role="img" aria-label="${state}"></span><span class="pandaos-device-main">`
    + `<strong>${name}</strong><small>${esc(device.platform)} · key <code>${esc(device.fingerprint.slice(0, 8))}</code> · `
    + `${state.toLowerCase()}</small></span><button type="button" class="secondary-button pandaos-mini" data-action="manage-remote" `
    + `data-focus-key="device-open-${esc(device.id)}" aria-label="Manage in Remote access: ${name}">Manage in Remote access</button></div>`;
}
const emptyHtml = (glyph: string, text: string, cls = '') => `<div class="pandaos-empty${cls}">${glyph}<span>${text}</span></div>`;
export function fleetMarkup(view: FleetView, icon: IconFn): string {
  const error = view.fleetError ? `<p class="pandaos-error"${notice(view.fleetError)}>${esc(view.fleetError)}</p>` : '';
  const deviceRows = !view.signedIn ? emptyHtml(icon('globe'), 'Sign in to PandaCode Connect to see your PandaOS boxes live.')
    : view.devices.length ? view.devices.map(deviceRowHtml).join('')
      : emptyHtml(icon('server'), 'No Linux or PandaOS computers on your account yet. Finish a setup and the box appears here.');
  if (view.loaded && !view.loadError && !view.targetCount && !view.devices.length) {
    const hint = view.signedIn ? 'No PandaOS boxes or saved setups yet. The wizard below sets one up; finished boxes appear here live.'
      : 'No PandaOS boxes or saved setups yet. Start the wizard below, and sign in to PandaCode Connect to see your boxes live.';
    return emptyHtml(icon('server'), hint, ' pandaos-empty-compact') + error;
  }
  // Retry stays mounted (and keeps focus) while it runs, reading "Retrying…".
  const loadText = `Couldn’t load saved setups: ${view.loadError}`;
  const saved = view.loadError ? `<p class="pandaos-error"${notice(loadText)}>${esc(loadText)} `
    + `<button type="button" class="secondary-button pandaos-mini" data-action="reload" ${busyAttrs('reload', view.loading)}>`
    + `${view.loading ? 'Retrying…' : 'Retry'}</button></p>`
    : !view.loaded ? '<p class="dialog-loading">Loading saved setups…</p>'
      : view.targetCount ? `<ul class="pandaos-targets" role="list">${view.cards.join('')}</ul>`
        : emptyHtml(icon('plus'), 'No saved setups yet. The wizard below saves one for you.');
  return `<div class="pandaos-fleet-group"><h4>Connected computers</h4>${deviceRows}</div>
      <div class="pandaos-fleet-group"><h4>Saved setups</h4>${saved}${error}</div>`;
}

/* ---------- Regions: the hero and fleet for one view state ---------- */

export function heroRegion(s: PandaOsViewState, icon: IconFn): string {
  const { draft } = s, onlineCount = linuxDevices(s).filter(device => device.online).length;
  // Only the connection that matches the draft counts: another box or boat host never lights this up.
  const live = draft.mode === 'boat-server' ? boatMatchesTarget(s, draft)
    : draft.pandaConnect && (s.modeChosen ? Boolean(matchedDevice(s, draft)?.online) : onlineCount > 0);
  const showSignIn = s.remote?.configured && !s.remote.signedIn && signInActive(s);
  const card = !showSignIn ? '' : signInPlace(s) === 'hero' ? signInCardFor(s, 'hero', true, icon)
    : s.signIn || s.signingIn ? signInBadgeHtml() : '';
  const discard = s.pendingDiscard?.kind === 'fresh' ? discardQuestion(s, s.pendingDiscard) : null;
  return heroMarkup({
    target: draft, modeChosen: s.modeChosen, live, onlineCount, remote: s.remote, signingIn: s.signingIn,
    boatHost: boatConnected(s) ? boatHostOf(s) : null, discardQuestion: discard, signInCard: card,
    showCta: Boolean(draft.id) || s.step !== 0 || !s.snapshot || s.snapshot.targets.length > 0, step: s.step,
  }, icon);
}
export function fleetRegion(s: PandaOsViewState, icon: IconFn): string {
  const targets = s.snapshot?.targets ?? [], pending = s.pendingDiscard;
  const hasRemovalError = s.removeErrors.has(s.confirmRemove) && targets.some(target => target.id === s.confirmRemove);
  const cards = targets.map(target => {
    const device = target.mode !== 'boat-server' ? matchedDevice(s, target) : undefined;
    const asking = pending && pending.kind !== 'fresh' && pending.id === target.id ? pending.kind : null;
    const question = asking ? discardQuestion(s, { kind: asking, id: target.id, back: '' }) : '';
    const progress = checklistProgress(buildChecklist(target, liveContext(s, target)));
    const view = {
      online: device?.online, confirmRemove: s.confirmRemove === target.id, removeError: s.removeErrors.get(target.id),
      discard: { asking, question }, ...progress,
    };
    return targetCardHtml(target, view, icon);
  });
  return fleetMarkup({
    signedIn: Boolean(s.remote?.signedIn), devices: linuxDevices(s), loaded: Boolean(s.snapshot), targetCount: targets.length, cards,
    loadError: hasRemovalError ? '' : s.loadError, loading: s.loading, fleetError: hasRemovalError ? '' : s.fleetError,
  }, icon);
}
