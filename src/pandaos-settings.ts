import { copyToClipboard } from './clipboard.ts';
/* Settings → Connections → PandaOS: a live status hero, the fleet (Connect devices and saved setups), and a
 * four-step wizard that configures a box or boat server, walks through the exact commands, and launches a setup
 * agent. This module owns the DOM container, painting, focus preservation, in-place field errors and events;
 * state and actions live in pandaos-actions.ts, selectors in pandaos-selectors.ts, commands in pandaos-walkthrough.ts
 * and HTML in pandaos-markup.ts (hero, fleet) and pandaos-wizard-markup.ts (the wizard's steps). Secrets (the boat API key) go straight to `cloud_connect`. */
import './pandaos-settings.css';
import { icon } from './dom';
import type { ProviderId } from './types';
import type { RemoteStatus } from './remote-types';
import { parsePortInput, sameName, type AccessKey, type LaunchMode, type PandaOsMode, type PandaOsTarget, type PandaOsTargetInput } from './pandaos-core';
import { fieldError, savedTargetOf } from './pandaos-selectors';
import { LOCKED_STEP_HTML, fleetRegion, heroRegion } from './pandaos-markup';
import { boatFormView, boatReplaceSwapHtml, boatStateMarkup, wizardRegion } from './pandaos-wizard-markup';
import { byKey, withKeys, createPandaOsActions, createPandaOsState, viewOf, type PandaOsHost, type PandaOsUi } from './pandaos-actions';
import { mountPandaOsRelayCard } from './pandaos-connect-relay';

export type { PandaOsHost, PandaOsLaunch } from './pandaos-actions';
/** `refresh` re-reads state that other Settings pages change (the boat connection), on returning to PandaOS. */
export interface PandaOsSettingsView { providersChanged(): void; refresh(): void; dispose(): void }

const PANE_EDGE = 12;
/** The nearest scrollable Settings pane above `el`; never `.workspace` (clipped, overflow hidden), body or html. */
function settingsPane(el: Element): HTMLElement | null {
  for (let up = el.parentElement; up && up !== document.body && up !== document.documentElement; up = up.parentElement) {
    if (up.classList.contains('workspace')) return null;
    if (/^(auto|scroll)$/.test(getComputedStyle(up).overflowY) && up.scrollHeight > up.clientHeight) return up;
  }
  return null;
}
/** Scroll the Settings pane only, so the shell and the Back button stay in view. */
function scrollInPane(el: Element | null, block: 'start' | 'nearest' = 'nearest'): void {
  const pane = el && settingsPane(el);
  if (!el || !pane) return;
  const box = el.getBoundingClientRect(), view = pane.getBoundingClientRect();
  const rail = el.closest('.pandaos-stage')?.querySelector<HTMLElement>('.pandaos-guide-bar');
  const margin = Math.max(parseFloat(getComputedStyle(el).scrollMarginTop) || PANE_EDGE, rail ? rail.offsetHeight + PANE_EDGE : 0);
  const above = box.top - view.top;
  if (block === 'start' || above < margin) pane.scrollTop = Math.max(0, pane.scrollTop + above - margin);
  // A tall element keeps its top in view while scrolling to its bottom.
  else if (box.bottom > view.bottom) pane.scrollTop += Math.max(0, Math.min(box.bottom - view.bottom + PANE_EDGE, above - margin));
}

const ARROW_KEYS = ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End'];
const ANNOUNCE_DELAY_MS = 30;
const COPIED_MS = 1600;
const isTextInput = (el: unknown): el is HTMLInputElement => el instanceof HTMLInputElement
  && ['text', 'email', 'url', 'password', 'search', 'tel', 'number'].includes(el.type);

export function mountPandaOsSettings(root: HTMLElement, host: PandaOsHost): PandaOsSettingsView {
  const s = createPandaOsState();
  root.innerHTML = `<div class="pandaos">
    <section class="pandaos-hero" data-region="hero" aria-label="PandaOS status"></section>
    <h3 class="settings-heading" id="pandaos-relay-heading">PandaOS relay</h3>
    <section class="pandaos-relay" data-region="relay" aria-labelledby="pandaos-relay-heading"></section>
    <h3 class="settings-heading">Your PandaOS fleet</h3>
    <section class="pandaos-fleet" data-region="fleet" aria-label="PandaOS fleet"></section>
    <h3 class="settings-heading" id="pandaos-wizard-heading">Setup wizard</h3>
    <section class="pandaos-wizard" data-region="wizard" aria-labelledby="pandaos-wizard-heading"></section>
    <p class="sr-only" role="status" aria-live="polite" data-region="live"></p>
  </div>`;
  const region = (name: string) => root.querySelector<HTMLElement>(`[data-region="${name}"]`)!;
  const heroEl = region('hero'), fleetEl = region('fleet'), wizardEl = region('wizard'), liveEl = region('live');
  const drawn = new Map<HTMLElement, string>();
  // Connect to PandaOS (pandaos-connect-relay.ts) paints its own card; it follows the remote status loaded here.
  // Its saved setups fill the SSH fields and decide whether the card is on (the server's PandaOS must run its own relay).
  const relayCard = mountPandaOsRelayCard(region('relay'), host, () => s.snapshot?.targets ?? []);
  /** A wizard repaint deferred while the user types (paint bookkeeping, not domain state). */
  let wizardDirty = false;
  /** Distinct messages arriving within the coalesce window are joined (' · '), never dropped or overwritten. */
  let pending: string[] = [], announceTimer = 0;
  const announce = (text: string) => {
    if (!text || pending.includes(text)) return;
    pending = [...pending, text];
    liveEl.textContent = '';
    window.clearTimeout(announceTimer);
    announceTimer = window.setTimeout(() => {
      const message = pending.join(' · ');
      pending = [];
      if (!s.disposed) liveEl.textContent = message;
    }, ANNOUNCE_DELAY_MS);
  };
  /** innerHTML fragments carry `data-notice` instead of a live role: each notice is announced once, when it appears. */
  let notices = new Set<string>();
  function syncNotices(): void {
    const now = new Set([...root.querySelectorAll<HTMLElement>('[data-notice]')].map(el => el.dataset.notice ?? ''));
    for (const text of now) if (text && !notices.has(text)) announce(text);
    notices = now;
  }
  const focusIn = (scope: ParentNode, selector: string) => {
    const el = scope.querySelector<HTMLElement>(selector);
    el?.focus();
    return el !== null && document.activeElement === el;
  };
  const typingInWizard = () => s.composing || (isTextInput(document.activeElement) && wizardEl.contains(document.activeElement));
  const view = () => viewOf(s, host);
  const errorFor = (key: string) => fieldError(view(), key);

  /* ---------- Painting ---------- */
  function paint(el: HTMLElement, markup: string, preserveScroll = true): void {
    if (drawn.get(el) === markup) return;
    const focused = document.activeElement;
    const active = focused instanceof HTMLElement && el.contains(focused) ? focused : undefined;
    const selector = !active ? '' : active.id ? `#${CSS.escape(active.id)}`
      : active.dataset.focusKey ? byKey(active.dataset.focusKey)
        : active.dataset.action ? `[data-action="${CSS.escape(active.dataset.action)}"]` : '';
    const keepsCaret = isTextInput(active) && active.type !== 'email' && active.type !== 'number';
    const caret = keepsCaret ? [active.selectionStart, active.selectionEnd] : null;
    const stepId = active?.closest<HTMLElement>('.pandaos-guide-step')?.dataset.stepId;
    // Long commands scroll sideways: keep each code block where the user left it.
    const scroll = new Map([...el.querySelectorAll<HTMLElement>('[data-scroll-key]')]
      .map(pre => [pre.dataset.scrollKey!, [pre.scrollLeft, pre.scrollTop]] as const));
    // WebKit resets the settings pane to the top when focused markup is replaced: keep every scrolled ancestor in place.
    const panes: [HTMLElement, number][] = [];
    for (let up = el.parentElement; up; up = up.parentElement) if (up.scrollTop) panes.push([up, up.scrollTop]);
    el.innerHTML = markup;
    drawn.set(el, markup);
    if (preserveScroll) for (const [pane, top] of panes) if (pane.scrollTop !== top) pane.scrollTop = top;
    for (const pre of el.querySelectorAll<HTMLElement>('[data-scroll-key]')) {
      const at = scroll.get(pre.dataset.scrollKey!);
      if (at) { pre.scrollLeft = at[0]; pre.scrollTop = at[1]; }
    }
    const keyInput = el.querySelector<HTMLInputElement>('#pandaos-boat-key');
    if (keyInput) keyInput.value = s.boatKey;
    if (el === wizardEl) syncCodeTabStops();
    if (!selector) return;
    const again = el.querySelector<HTMLElement>(selector);
    if (again && focusable(again)) {
      again.focus({ preventScroll: true });
      if (again instanceof HTMLInputElement && caret && caret[0] !== null) again.setSelectionRange(caret[0], caret[1]);
    } else if (stepId) restoreStepFocus(stepId);
  }
  const focusable = (node: HTMLElement) => node.tabIndex >= 0 && !node.matches(':disabled') && !node.closest('[inert]')
    && node.getClientRects().length > 0;
  /** The focused control of a walkthrough step went away or was disabled by the repaint (live detection ticked its
   * Done box): focus stays in that step, on its Copy button, else Wrap or the scrollable command, else its next control,
   * else the bar's Continue; never dropped to <body>. */
  function restoreStepFocus(stepId: string): void {
    const step = wizardEl.querySelector<HTMLElement>(`.pandaos-guide-step[data-step-id="${CSS.escape(stepId)}"]`);
    const candidates = step ? [
      step.querySelector<HTMLElement>('[data-copy]'), step.querySelector<HTMLElement>('[data-wrap]'),
      step.querySelector<HTMLElement>(byKey(`code-${stepId}`)),
      ...step.querySelectorAll<HTMLElement>('button, input, select, textarea, a[href], [tabindex]'),
    ] : [];
    const target = candidates.find((node): node is HTMLElement => Boolean(node && focusable(node)))
      ?? wizardEl.querySelector<HTMLElement>(byKey('next-top')) ?? wizardEl.querySelector<HTMLElement>('#pandaos-stage-title');
    target?.focus({ preventScroll: true });
    if (stepId === 'panda-connect-verify') scrollInPane(target);
  }
  /** Background updates (presence, status, probes, saves) never replace the wizard while the user types or composes
   * with an IME: the wizard is marked dirty and repainted once focus leaves the field or the next action runs. */
  function render(): void { renderNow(true, true); }
  /** User actions repaint the wizard even from a focused field (the field keeps focus and caret). A step change
   * passes `preserveScroll = false` so the pane is not snapped back before the wizard scrolls to its top. Read-only
   * on the domain state: live announcements happen in the actions (`syncLive`) when live data changes. */
  function renderNow(preserveScroll = true, deferWhileTyping = false): void {
    if (s.disposed) return;
    const state = view();
    paint(heroEl, heroRegion(state, icon), preserveScroll);
    paint(fleetEl, fleetRegion(state, icon), preserveScroll);
    wizardDirty = deferWhileTyping && typingInWizard();
    if (!wizardDirty) {
      paint(wizardEl, wizardRegion(state, icon), preserveScroll);
    }
    syncNotices();
    relayCard.sync(state.remote);
    // A fresh paint drops the in-place 500ms arming cue on Start anyway / Remove setup: re-apply it.
    actions.syncArming();
  }
  const paintHero = () => { paint(heroEl, heroRegion(view(), icon)); syncNotices(); };
  /** Only code that actually scrolls (sideways when unwrapped, or past its max height) is a tab stop, so the
   * walkthrough is not flooded with one stop per <pre>. Re-run after every paint, Wrap toggle and resize. Sideways
   * scrollers are marked `data-scrollable` for the CSS right-edge fade cue. */
  function syncCodeTabStops(): void {
    for (const pre of wizardEl.querySelectorAll<HTMLElement>('.pandaos-code pre')) {
      const block = pre.parentElement!;
      const sideways = !block.hasAttribute('data-wrapped') && pre.scrollWidth > pre.clientWidth + 1;
      if (sideways) {
        block.dataset.scrollable = 'true';
        syncScrollEnd(pre);
      } else {
        delete block.dataset.scrollable;
        delete block.dataset.scrollEnd;
      }
      if (sideways || pre.scrollHeight > pre.clientHeight + 1) {
        pre.tabIndex = 0; pre.setAttribute('role', 'group'); pre.setAttribute('aria-label', pre.dataset.preLabel ?? 'Command');
      } else for (const name of ['tabindex', 'role', 'aria-label']) pre.removeAttribute(name);
    }
  }
  /** Scrolled to the right end: the fade cue goes away, as there is nothing more to the right. */
  function syncScrollEnd(pre: HTMLElement): void {
    pre.parentElement!.dataset.scrollEnd = String(pre.scrollLeft + pre.clientWidth >= pre.scrollWidth - 1);
  }
  let resizeFrame = 0, phaseFrame = 0;
  const resizeObserver = new ResizeObserver(() => {
    cancelAnimationFrame(resizeFrame);
    resizeFrame = requestAnimationFrame(() => { if (!s.disposed) syncCodeTabStops(); });
  });
  resizeObserver.observe(wizardEl);

  /* ---------- Focus and phase pills ---------- */
  /** Phase pills: scrolling marks the phase in view (`aria-current`); a pill click goes through `jumpToPhase`. */
  function markPhase(index: number): void {
    s.activePhase = index;
    for (const button of wizardEl.querySelectorAll<HTMLElement>('[data-action="jump-phase"]')) {
      if (Number(button.dataset.phase) === index) button.setAttribute('aria-current', 'true');
      else button.removeAttribute('aria-current');
    }
    const select = wizardEl.querySelector<HTMLSelectElement>('.pandaos-phase-select');
    if (select && select.value !== String(index)) select.value = String(index);
  }
  /** A pill click pins its phase where its heading landed, so the scroll that jump fires cannot hand the mark to a
   * neighbour (a heading near the end may stop short of the top). Any later scroll that moves the heading unpins. */
  let jumpPin: { index: number; top: number } | undefined;
  const phaseHeading = (index: number) => wizardEl.querySelector<HTMLElement>(`#pandaos-phase-${index}`);
  function jumpMarkPhase(index: number): void {
    markPhase(index);
    jumpPin = { index, top: NaN };
    // jumpToPhase scrolls synchronously right after marking; record where the heading lands once it has.
    queueMicrotask(() => {
      const top = phaseHeading(index)?.getBoundingClientRect().top;
      if (jumpPin?.index === index && top !== undefined) jumpPin = { index, top };
    });
  }
  function scrollParent(el: HTMLElement): HTMLElement {
    for (let at = el.parentElement; at; at = at.parentElement) {
      if (/(auto|scroll)/.test(getComputedStyle(at).overflowY) && at.scrollHeight > at.clientHeight) return at;
    }
    return (document.scrollingElement as HTMLElement | null) ?? document.documentElement;
  }
  const PHASE_EDGE_SLACK = 16, BOTTOM_SLACK = 2;
  /** The phase in view: the last heading at or above where a jump lands it (scroll-margin-top below the scroller's top,
   * never above the sticky bar), or the last phase once the scroller hits bottom. */
  function phaseInView(bar: Element, headings: HTMLElement[]): number {
    const scroller = scrollParent(headings[0]);
    if (scroller.scrollTop > 0 && scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - BOTTOM_SLACK) {
      return headings.length - 1;
    }
    const scrollerTop = scroller === document.scrollingElement ? 0 : scroller.getBoundingClientRect().top;
    const margin = parseFloat(getComputedStyle(headings[0]).scrollMarginTop) || 0;
    const edge = Math.max(bar.getBoundingClientRect().bottom, scrollerTop + margin) + PHASE_EDGE_SLACK;
    return headings.reduce((found, heading, index) => heading.getBoundingClientRect().top <= edge ? index : found, 0);
  }
  function syncActivePhase(): void {
    const bar = wizardEl.querySelector('.pandaos-guide-bar'), headings = [...wizardEl.querySelectorAll<HTMLElement>('.pandaos-phase')];
    if (s.disposed || !bar || !headings.length) return;
    const pinned = jumpPin && phaseHeading(jumpPin.index)?.getBoundingClientRect().top;
    if (jumpPin && pinned !== undefined && (Number.isNaN(jumpPin.top) || Math.abs(pinned - jumpPin.top) <= BOTTOM_SLACK)) {
      if (jumpPin.index !== s.activePhase) markPhase(jumpPin.index);
      return;
    }
    jumpPin = undefined;
    const current = phaseInView(bar, headings);
    if (current !== s.activePhase) markPhase(current);
  }
  function canFocusSignIn(): boolean {
    const active = document.activeElement;
    return !active || active === document.body || active === root || (root.contains(active)
      && Boolean(active.closest('[data-signin-card], [data-action="sign-in"]')));
  }
  // Move focus on from the sign-in card, keeping it on any other control the user has reached.
  function focusAfterSignIn(fromFlow: boolean): void {
    const moveFocus = fromFlow && canFocusSignIn();
    const guide = s.signInOrigin === 'guide';
    render();
    if (!moveFocus || !s.remote?.signedIn) return;
    if (!guide || s.step !== 2) { focusIn(heroEl, byKey('manage-remote')); return; }
    const steps = [...wizardEl.querySelectorAll<HTMLElement>('.pandaos-guide-step')];
    const at = steps.findIndex(item => item.dataset.stepId === 'local-connect');
    const own = steps[at]?.querySelector<HTMLElement>('input.pandaos-check:not(:disabled)');
    const following = steps[at + 1]?.querySelector<HTMLElement>('[data-copy]')
      ?? steps[at + 1]?.querySelector<HTMLElement>('input.pandaos-check:not(:disabled)');
    (own ?? following ?? wizardEl.querySelector<HTMLElement>(byKey('next-top')))?.focus();
  }

  const copyTimers = new Map<string, number>();
  /** Copies with in-button "Copied" feedback, shared by code blocks and the sign-in code. */
  async function copyText(text: string, button: HTMLButtonElement, id: string, restore: string, done: string): Promise<void> {
    try { await copyToClipboard(text); }
    catch (error) { (host.notifyError ?? host.notify)(`Couldn’t copy; ${error instanceof Error ? error.message : String(error)}`); return; }
    const label = button.querySelector('span');
    const copied = restore.replace(/^Copy/, 'Copied');
    const name = button.getAttribute('aria-label')?.replace(/^Copied/, 'Copy');
    if (label) label.textContent = 'Copied';
    if (name?.startsWith(restore)) button.setAttribute('aria-label', copied + name.slice(restore.length));
    button.dataset.copied = '';
    window.clearTimeout(copyTimers.get(id));
    copyTimers.set(id, window.setTimeout(() => {
      if (!button.isConnected) return;
      delete button.dataset.copied;
      if (label) label.textContent = restore;
      if (name !== undefined) button.setAttribute('aria-label', name);
    }, COPIED_MS));
    announce(done);
  }

  const ui: PandaOsUi = {
    root, hero: heroEl, fleet: fleetEl, wizard: wizardEl, render, announce, focusIn, scrollInPane, markPhase: jumpMarkPhase, canFocusSignIn, focusAfterSignIn, copyText,
    renderNow: (preserveScroll = true) => renderNow(preserveScroll),
  };
  const actions = createPandaOsActions({ host, state: s, ui });

  /* ---------- In-place field state (no redraw while typing) ---------- */
  /** Updates one field's message and aria-invalid in place, without redrawing the field. */
  function showFieldError(input: HTMLInputElement, key: string, onlyClear = false): void {
    syncValidity();
    const error = errorFor(key), message = wizardEl.querySelector<HTMLElement>(`[data-error-for="${key}"]`);
    if (onlyClear && error && !message?.textContent) return;
    if (message && message.textContent !== error) message.textContent = error;
    const invalid = String(Boolean(error));
    if (input.getAttribute('aria-invalid') !== invalid) input.setAttribute('aria-invalid', invalid);
    if (!error && s.wizardError && actions.validation().valid) { s.wizardError = ''; wizardEl.querySelector('[data-wizard-error]')?.remove(); }
  }
  /** Continue and the Walkthrough/Launch rail steps follow validity as soon as a field changes, without a redraw. */
  function syncValidity(): void {
    const valid = actions.validation().valid, off = !s.modeChosen || !valid;
    const setOff = (el: Element | null, on: boolean) =>
      on ? el?.setAttribute('aria-disabled', 'true') : el?.removeAttribute('aria-disabled');
    setOff(wizardEl.querySelector('[data-action="next"]'), s.step === 0 ? !s.modeChosen : s.showErrors && !valid);
    for (const rail of wizardEl.querySelectorAll('[data-step="2"], [data-step="3"]')) {
      setOff(rail, off);
      const locked = rail.querySelector('.pandaos-step-locked');
      if (off && !locked) rail.insertAdjacentHTML('beforeend', LOCKED_STEP_HTML);
      else if (!off) locked?.remove();
    }
  }
  /** Sync the connection state without replacing the URL field or the probe in its Tab order. */
  function syncBoatUrl(input: HTMLInputElement): void {
    const inline = 'boatUrl' in input.dataset;
    if (!inline && input.dataset.field !== 'boatApiUrl') return;
    const previous = inline ? s.boatInlineUrl : s.draft.boatApiUrl;
    const changed = previous !== input.value;
    if (changed) {
      if (inline) {
        s.boatInlineUrl = input.value;
        if (s.boatUrlErr) clearBoatFieldError('url', input);
      } else {
        s.draft = { ...s.draft, boatApiUrl: input.value };
        s.boatUrlErr = '';
        actions.clearLaunchConfirm();
      }
      actions.clearBoatProbe();
      const probe = input.closest('.pandaos-boat-form')?.querySelector('[data-action="probe-boat"]');
      probe?.removeAttribute('aria-busy');
      probe?.removeAttribute('aria-disabled');
      probe?.parentElement?.querySelector('.pandaos-pill')?.remove();
      drawn.delete(wizardEl);
      s.confirmBoatReplaceUrl = null;
      s.boatError = '';
    }
    const state = input.closest('.pandaos-boat-form')?.querySelector<HTMLElement>('[data-boat-state]');
    if (!state) return;
    const form = boatFormView(view(), input.id === 'pandaos-boat-url');
    const matched = Boolean(state.querySelector('[data-boat-matched]'));
    const otherHost = state.querySelector<HTMLElement>('[data-boat-other-host]')?.dataset.boatOtherHost ?? null;
    if (matched !== form.matched || otherHost !== form.otherHost) {
      if (!form.matched && !form.differentEndpoint) s.confirmBoatDisconnect = false;
      state.innerHTML = boatStateMarkup(form, icon);
      const key = state.querySelector<HTMLInputElement>('#pandaos-boat-key');
      if (key) key.value = s.boatKey;
      drawn.delete(wizardEl);
    } else if (changed) {
      const swap = state.querySelector('[data-replace-swap]:has(.pandaos-replace-confirm)');
      if (swap) swap.outerHTML = boatReplaceSwapHtml(form.busy, form.otherHost, null, icon);
      state.querySelector(':scope > .pandaos-error')?.remove();
    }
  }
  /** A new SSH host or port: the reachability result clears in place (the field and its Tab order stay), and a check
   * still running is superseded (its reply is dropped), as a new boat URL does for /healthz. */
  function clearSshProbe(input: HTMLInputElement): void {
    actions.clearSshProbe();
    const probe = input.closest('.pandaos-fieldset')?.querySelector('[data-action="probe-ssh"]');
    probe?.removeAttribute('aria-busy');
    probe?.removeAttribute('aria-disabled');
    probe?.parentElement?.querySelector('.pandaos-pill')?.remove();
    drawn.delete(wizardEl);
  }
  /** Clears a boat field error in place as the user fixes it. */
  function clearBoatFieldError(kind: 'url' | 'key', input: HTMLInputElement): void {
    if (kind === 'url') s.boatUrlErr = ''; else s.boatKeyErr = '';
    const slot = input.closest('.pandaos-field')?.querySelector('[data-boat-error]');
    if (slot) slot.textContent = '';
    input.setAttribute('aria-invalid', 'false');
  }
  /** Shows a field's blur error (deferred or committed) and announces it once when it is new. */
  function commitField(input: HTMLInputElement, key: string, wasInvalid: boolean): void {
    showFieldError(input, key);
    const error = errorFor(key);
    if (error && !wasInvalid) announce(error);
  }

  /* ---------- Events ---------- */
  /** `clicks` is the click's `detail` (0 for keyboard activation): confirm buttons ignore a double-click's second click. */
  function onAction(action: string, target: HTMLElement, saved: PandaOsTarget | undefined, clicks: number): void {
    const button = target as HTMLButtonElement, focusKey = target.dataset.focusKey;
    switch (action) {
      case 'new-wizard': actions.newWizard('fresh' in target.dataset || !s.draft.id, focusKey ?? 'new-wizard'); break;
      case 'discard-cancel': actions.cancelDiscard(); break;
      case 'discard-confirm': if (s.pendingDiscard) actions.runDiscard(s.pendingDiscard); break;
      case 'toggle-harnesses': actions.toggleHarnesses(); break;
      case 'next': actions.next(); break;
      case 'back': actions.back(); break;
      case 'save': void actions.save(); break;
      case 'bind-device': void actions.bindDevice(target.dataset.deviceId ?? ''); break;
      case 'probe-ssh': void actions.probeSsh(); break;
      case 'probe-boat': void actions.probeBoat(); break;
      case 'boat-connect': void actions.connectBoat(); break;
      case 'boat-disconnect': actions.askBoatDisconnect(); break;
      case 'boat-disconnect-cancel': actions.cancelBoatDisconnect(); break;
      case 'boat-disconnect-confirm': void actions.disconnectBoat(); break;
      case 'boat-replace-cancel': actions.cancelBoatReplace(); break;
      case 'boat-replace-confirm': void actions.confirmBoatReplace(); break;
      case 'sign-in': void actions.startSignIn(focusKey === 'guide-sign-in' ? 'guide' : 'hero'); break;
      case 'cancel-sign-in': actions.cancelSignIn(); break;
      case 'copy-code': void actions.copyCode(button); break;
      case 'open-device-url': void actions.openDeviceUrl(); break;
      case 'jump-phase': actions.jumpToPhase(target.dataset.phase ?? '', true); break;
      case 'manage-remote': host.openSection('remote'); break;
      case 'open-harnesses': host.openSection('agents'); break;
      case 'goto-launch': void actions.advance(3); break;
      case 'review-in-chat': void actions.launch(false); break;
      case 'dismiss-wizard-error':
        s.wizardError = ''; renderNow();
        focusIn(wizardEl, '[data-action="launch"], [data-action="save"]') || focusIn(wizardEl, '[data-action="back"]');
        break;
      case 'launch': void actions.launch(true); break;
      case 'launch-confirm': actions.confirmLaunch(clicks); break;
      case 'launch-confirm-cancel': actions.cancelLaunch(); break;
      case 'reload': void actions.load(true); break;
      case 'open-target': if (saved) actions.openSaved('open', saved, focusKey ?? ''); break;
      case 'launch-target': if (saved) actions.openSaved('launch', saved, focusKey ?? ''); break;
      case 'remove': if (saved) actions.askRemove(saved); break;
      case 'remove-cancel': actions.cancelRemove(); break;
      case 'remove-confirm': if (saved) void actions.removeTarget(saved.id, clicks); break;
    }
  }
  const onClick = (event: MouseEvent) => {
    const target = event.target instanceof Element ? event.target.closest<HTMLElement>('button, [data-action]') : null;
    if (!target || !root.contains(target) || (target as HTMLButtonElement).disabled || target.getAttribute('aria-busy') === 'true') return;
    const data = target.dataset;
    if (data.mode) actions.pickMode(data.mode as PandaOsMode, event.detail);
    else if (data.profile) actions.setProfile(data.profile as PandaOsTargetInput['profile']);
    else if (data.cli) actions.toggleCli(data.cli as PandaOsTargetInput['agentClis'][number]);
    else if (data.seg) actions.setSegment(data.seg, data.value!);
    else if (data.harness) actions.pickHarness(data.harness as ProviderId);
    else if (data.launchMode) actions.setLaunchMode(data.launchMode as LaunchMode);
    else if (data.step) void actions.advance(Number(data.step));
    else if (data.copy) void actions.copy(data.copy, target as HTMLButtonElement);
    else if (data.wrap) actions.toggleWrap(data.wrap);
    else if (data.action) {
      const card = target.closest<HTMLElement>('[data-target]')?.dataset.target;
      onAction(data.action, target, card ? savedTargetOf(view(), card) : undefined, event.detail);
    }
  };
  const onInput = (event: Event) => {
    const input = event.target instanceof HTMLInputElement ? event.target : null;
    if (!input) return;
    if (input.id === 'pandaos-boat-key') { s.boatKey = input.value; if (s.boatKeyErr) clearBoatFieldError('key', input); return; }
    syncBoatUrl(input);
    const key = input.dataset.field;
    if (!key) return;
    if (key === 'sshHost' ? input.value !== s.draft.sshHost : key === 'sshPort' && input.value !== s.sshPortRaw) clearSshProbe(input);
    if (key === 'sshHost' && input.value.trim()) s.sshHostProbeMissing = false;
    let value: string | number = input.value;
    if (key === 'sshPort') {
      s.sshPortRaw = input.value;
      const parsed = parsePortInput(s.sshPortRaw);
      value = parsed.error ? 0 : parsed.port;
    }
    if (key !== 'boatApiUrl') {
      if (key === 'domain' && value !== s.draft.domain) {
        actions.clearBoatProbe();
        s.boatInlineUrl = undefined;
      }
      const renamed = key === 'deviceName' && !sameName(input.value, s.draft.deviceName);
      s.draft = { ...s.draft, [key]: value, remoteDeviceId: renamed ? '' : s.draft.remoteDeviceId };
      actions.clearLaunchConfirm();
    }
    // Typing never redraws the field (IME stays intact) and never raises a new error before the field is left;
    // an error already showing still clears (or updates) live as the user fixes it.
    showFieldError(input, key, true);
    paintHero();
  };
  const onChange = (event: Event) => {
    if (event.target instanceof HTMLSelectElement && 'phaseSelect' in event.target.dataset) {
      actions.jumpToPhase(event.target.value, false); return;
    }
    const input = event.target instanceof HTMLInputElement ? event.target : null;
    if (!input) return;
    // A committed field only updates its message in place: redrawing here would replace the button a click is
    // landing on (change fires on mousedown's blur) or the field Tab is leaving.
    syncBoatUrl(input);
    if (input.dataset.field) {
      const key = input.dataset.field, before = input.getAttribute('aria-invalid') === 'true';
      s.touched = withKeys(s.touched, key);
      if (s.pointerDown && !before) { s.deferredBlur = key; return; }
      commitField(input, key, before);
      paintHero();
      return;
    }
    if (input.dataset.toggle) { actions.toggleAccess(input.dataset.toggle as AccessKey, input.checked); return; }
    if (input.dataset.check) actions.toggleCheck(input.dataset.check, input.checked);
  };
  /** Leaving a field marks it touched (so its error shows) and flushes a wizard repaint deferred while typing. A
   * brand-new error waits while a pointer is down, so the button being clicked never moves under the pointer. */
  const onFocusout = (event: FocusEvent) => {
    const input = event.target instanceof HTMLInputElement ? event.target : null;
    if (input) syncBoatUrl(input);
    if (input?.dataset.field && wizardEl.contains(input)) {
      s.touched = withKeys(s.touched, input.dataset.field);
      if (s.pointerDown && input.getAttribute('aria-invalid') !== 'true') s.deferredBlur = input.dataset.field;
      else showFieldError(input, input.dataset.field);
    }
    if (!wizardDirty) return;
    window.setTimeout(() => { if (!s.disposed && wizardDirty && !s.pointerDown && !typingInWizard()) render(); }, 0);
  };
  /** After the click lands, pointerup shows the blur error deferred during it (announced like a committed field's error). */
  const onPointerUp = () => { s.pointerDown = false; if (s.deferredBlur) window.setTimeout(flushBlur, 0); };
  function flushBlur(): void {
    const key = s.deferredBlur;
    s.deferredBlur = '';
    const input = key && !s.disposed ? wizardEl.querySelector<HTMLInputElement>(`[data-field="${CSS.escape(key)}"]`) : null;
    if (!input || input.getAttribute('aria-invalid') === 'true') return;
    commitField(input, key, false);
  }
  /** Radio groups (mode cards, profiles, harnesses) move like native radios. Step buttons are plain tab stops; arrows,
   * Home and End only move focus between them as an enhancement. */
  const onKeydown = (event: KeyboardEvent) => {
    const target = event.target instanceof HTMLElement ? event.target : null;
    if (!target || !ARROW_KEYS.includes(event.key)) return;
    const group = target.closest<HTMLElement>('.pandaos-steps, [role="radiogroup"]');
    const rail = Boolean(group?.classList.contains('pandaos-steps'));
    const items = group ? [...group.querySelectorAll<HTMLElement>(rail ? '.pandaos-step' : '[role="radio"]')] : [];
    const index = items.indexOf(target);
    if (index < 0) return;
    event.preventDefault();
    const forward = event.key === 'ArrowRight' || event.key === 'ArrowDown';
    const last = items.length - 1, step = forward ? 1 : -1;
    const nextItem = items[event.key === 'Home' ? 0 : event.key === 'End' ? last : (index + step + items.length) % items.length];
    if (rail) { nextItem.focus(); return; }
    nextItem.click();
    focusIn(wizardEl, byKey(nextItem.dataset.focusKey ?? ''));
  };
  /** Escape with an inline question open answers "no" and keeps Settings open: caught on `document` in the capture
   * phase, before main.ts closes Settings on Escape. With none open, Settings closes and the draft is stashed. */
  const onEscape = (event: KeyboardEvent) => {
    if (event.key !== 'Escape' || event.isComposing || event.defaultPrevented || !root.isConnected) return;
    if (!root.getClientRects().length || document.querySelector('dialog[open]')) return;
    if (!actions.cancelOpenConfirm()) return;
    event.preventDefault(); event.stopPropagation();
  };
  /** `toggle` does not bubble, so it is caught on the way down; re-renders keep the prompt preview as the user left it. */
  const onToggle = (event: Event) => {
    if (event.target instanceof HTMLDetailsElement && event.target.classList.contains('pandaos-prompt')) {
      s.promptOpen = event.target.open; syncCodeTabStops();
    }
  };
  /** Scrolling anywhere (the settings pane scrolls, not the window) keeps the active phase pill current; a code block
   * scrolled sideways updates its fade cue. */
  const onScroll = (event: Event) => {
    if (event.target instanceof HTMLElement && event.target.matches('.pandaos-code[data-scrollable="true"] > pre')) { syncScrollEnd(event.target); return; }
    if (s.step !== 2) return;
    cancelAnimationFrame(phaseFrame);
    phaseFrame = requestAnimationFrame(syncActivePhase);
  };
  const listeners: [EventTarget, string, EventListener, boolean][] = [
    [root, 'click', ((event: MouseEvent) => { onClick(event); if (wizardDirty && !typingInWizard()) render(); }) as EventListener, false],
    [root, 'focusout', onFocusout as EventListener, false], [root, 'pointerdown', () => { s.pointerDown = true; }, false],
    [window, 'pointerup', onPointerUp, false], [window, 'pointercancel', onPointerUp, false],
    [wizardEl, 'compositionstart', () => { s.composing = true; }, false],
    [wizardEl, 'compositionend', () => { s.composing = false; }, false],
    [root, 'toggle', onToggle, true], [root, 'input', onInput, false], [root, 'change', onChange, false],
    [root, 'keydown', onKeydown as EventListener, false], [document, 'scroll', onScroll, true],
    [document, 'keydown', onEscape as EventListener, true],
  ];
  for (const [el, type, fn, capture] of listeners) el.addEventListener(type, fn, capture);

  const unlisten: Promise<() => void>[] = [
    host.listen('remote://status', (status: RemoteStatus) => actions.onRemoteStatus(status)),
    host.listen('remote://presence', (next: unknown) => actions.onPresence(next)),
  ];
  render(); void actions.load();

  return {
    // A refreshed harness list closes a "start anyway?" check whose harness or mode no longer applies.
    providersChanged: () => { if (!s.disposed && !actions.dropStaleLaunchConfirm()) render(); },
    refresh: () => { if (!s.disposed) void actions.refreshBoat(); },
    dispose: () => {
      if (s.disposed) return;
      actions.dispose(); relayCard.dispose(); window.clearTimeout(announceTimer); resizeObserver.disconnect(); cancelAnimationFrame(resizeFrame); cancelAnimationFrame(phaseFrame);
      copyTimers.forEach(timer => window.clearTimeout(timer));
      for (const [el, type, fn, capture] of listeners) el.removeEventListener(type, fn, capture);
      for (const stop of unlisten) void stop.then(fn => fn(), () => undefined);
      root.replaceChildren();
    },
  };
}
