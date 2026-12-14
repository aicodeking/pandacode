import { escape, icon, isImeKey, morph } from './dom';
import { reducedMotion, springKeyframes, trackSegment } from './motion';
import { hidePopover, showPopover } from './popover-motion';
import { teamActive, type DesignModeConfig, type DesignModeStage, type TeamSnapshot } from './architect-types';
import {
  DESIGN_ROUNDS,
  DESIGN_VARIATIONS,
  designModeDefaults,
  designModeForNewThreads,
  designModeNotice,
  designModeProgress,
  designModeStateText,
  designModeSummary,
  designPhaseLabel,
  designSteps,
  saveDesignModeDefaults,
  setDesignModeForNewThreads,
  type DesignModeProgress,
  type DesignSeatWorker,
} from './design-mode';

/* Design mode in the composer: the tray's settings button and glass popover, plus a compact
 * progress strip inside the prompt box (phase state, model/board counts, phase history, worker drawer,
 * and escape-hatch actions). */

export type DesignModeHost = {
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  currentSession(): string;
  team(sessionId: string): TeamSnapshot | null;
  loaded(sessionId: string): boolean;
  startTeam(sessionId: string): Promise<boolean>;
  updated(team: TeamSnapshot): void;
  classicSetup(): boolean;
  openClassicSetup(anchor: HTMLElement, designMode?: DesignModeConfig): void;
  openStudio(): void;
  openDesignDoc(): void;
  announce(text: string): void;
};

type NumericField = 'variations' | 'rounds';
const NUMERIC_FIELDS: readonly { key: NumericField; label: string; options: readonly number[] }[] = [
  { key: 'variations', label: 'Variations', options: DESIGN_VARIATIONS },
  { key: 'rounds', label: 'Philosophy rounds', options: DESIGN_ROUNDS },
];

const PANEL_WIDTH = 312;
const BUTTON = '.composer-design-mode-button';
/** Drafting artboard frame with crop ticks and a subtle sparkle: monochrome, 1.65 stroke. */
const DESIGN_MODE_ICON =
  '<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 7v11a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-4"/><path d="M3 7h9M7 3v4"/><path d="M17.5 3.5 18.6 6.4 21.5 7.5 18.6 8.6 17.5 11.5 16.4 8.6 13.5 7.5 16.4 6.4Z"/></svg>';
const ABOUT =
  'Creates DESIGN.md & tokens first, explores multi-model variations, refines a shared philosophy, then implements.';
const notChanged = (reason: string): string => `Design mode was not changed: ${reason}`;
const settled = (stage: DesignModeStage): boolean => stage === 'complete' || stage === 'accepted';
const cycleKey = (team: TeamSnapshot): string => `${team.sessionId}:${team.designSince ?? 0}`;

/** Per-thread strip action state, expanded drawer set, and dismissed settled cycles. */
const actions = new Map<string, { busy: boolean; error: string; action: 'advance' | 'accept'; retry?: boolean }>();
const expanded = new Set<string>();
const dismissed = new Set<string>();
const setupOpen = new Set<string>();

function stripNotice(team: TeamSnapshot, progress: DesignModeProgress): string | null {
  const notice = designModeNotice(team);
  if (notice || !teamActive(team) || settled(progress.stage)) return notice;
  const waiting = progress.workers.workers.find(worker => worker.status === 'waiting');
  return waiting ? `${waiting.design.label?.trim() || waiting.name} needs attention` : null;
}

function face(
  team: TeamSnapshot | null,
  optimistic: DesignModeConfig | null | undefined,
): { label: string; on: boolean; cue: '' | 'notice' | 'settled' } {
  const effective =
    optimistic !== undefined
      ? optimistic
        ? team
          ? { ...team, config: { ...team.config, designMode: optimistic } }
          : null
        : null
      : team;
  const progress = effective ? designModeProgress(effective) : null;
  if (!progress) {
    if (optimistic) return { label: `Design mode: on (${designModeSummary(optimistic)})`, on: true, cue: '' };
    return { label: 'Design mode: off', on: false, cue: '' };
  }
  const notice = stripNotice(effective!, progress);
  const cue: '' | 'notice' | 'settled' = notice ? 'notice' : progress.stage === 'complete' ? 'settled' : '';
  const label =
    progress.stage === 'waiting'
      ? `Design mode: on (${designModeSummary(progress.config)})`
      : `Design mode: ${designModeStateText(progress, effective!)}`;
  return { label, on: true, cue };
}

export function createDesignMode(host: DesignModeHost) {
  let panel: HTMLElement | undefined;
  let panelSession = '';
  let cleanup: (() => void) | undefined;
  let panelCount = 0;
  let opener: HTMLElement | undefined;
  let placeNow: (() => void) | undefined;

  /** Per thread: serialized requests in flight with newest requested config shown optimistically. */
  const pending = new Map<string, { tail: Promise<void>; count: number; asked: DesignModeConfig | null }>();
  const failures = new Map<string, string>();
  const optedOut = new Set<string>();

  const shownConfig = (sessionId: string): DesignModeConfig | null =>
    pending.has(sessionId) ? pending.get(sessionId)!.asked : host.team(sessionId)?.config.designMode ?? null;

  const shownTeam = (sessionId: string): TeamSnapshot | null => {
    const team = host.team(sessionId);
    if (!team) return null;
    if (!pending.has(sessionId)) return team;
    return { ...team, config: { ...team.config, designMode: pending.get(sessionId)!.asked } };
  };

  /** Announces stage transitions once while the thread is visible; switching threads resets the baseline. */
  let heard: { sessionId: string; text: string; notice: string } | undefined;
  function observe(sessionId: string): void {
    const team = shownTeam(sessionId);
    const progress = team && designModeProgress(team);
    const text = progress ? designModeStateText(progress, team!) : '';
    const notice = team && progress ? stripNotice(team, progress) ?? '' : '';
    const before = heard?.sessionId === sessionId && heard.text ? heard : undefined;
    heard = { sessionId, text, notice };
    if (!before || !progress) return;
    const updates: string[] = [];
    if (text !== before.text) {
      if (!actions.get(sessionId)?.busy) actions.delete(sessionId);
      updates.push(`Design mode: ${text}`);
    }
    if (notice && notice !== before.notice) updates.push(notice);
    if (updates.length) host.announce(updates.join('. '));
  }

  function button(sessionId: string): string {
    threadShown(sessionId);
    if (panel && panelSession !== sessionId) close();
    if (host.loaded(sessionId)) loaded(sessionId);
    observe(sessionId);
    const optimistic = pending.has(sessionId) ? pending.get(sessionId)!.asked : undefined;
    const { label, on, cue } = face(host.team(sessionId), optimistic);
    faceSoon(sessionId);
    return `<button type="button" class="composer-design-mode-button" data-action="design-mode" data-session-id="${escape(sessionId)}" aria-haspopup="dialog" aria-expanded="${Boolean(panel) && panelSession === sessionId}" aria-busy="${pending.has(sessionId)}"${on ? ' data-on' : ''} aria-label="${escape(label)}" data-tip="${escape(label)}"><span class="design-mode-glyph" data-cue="${cue}" aria-hidden="true">${DESIGN_MODE_ICON}</span><span class="sr-only">Design mode</span></button>`;
  }

  function strip(sessionId: string): string {
    const team = shownTeam(sessionId);
    return `<div class="design-mode-strip-slot" data-session-id="${escape(sessionId)}">${team ? stripHtml(team) : ''}</div>`;
  }

  function paint(sessionId: string): void {
    if (!panel || panelSession !== sessionId) return;
    const shown = shownConfig(sessionId);
    const values = shown ?? designModeDefaults();
    const team = host.team(sessionId);
    const progress = team && shown ? designModeProgress({ ...team, config: { ...team.config, designMode: shown } }) : null;

    const sw = panel.querySelector<HTMLInputElement>('.design-mode-switch')!;
    sw.checked = Boolean(shown);
    const starting = pending.has(sessionId) && !team;
    if (sw.getAttribute('aria-busy') !== String(starting)) sw.setAttribute('aria-busy', String(starting));

    const idle = Boolean(shown && (!team || (!teamActive(team) && progress?.stage === 'waiting')));
    const idleLine = panel.querySelector<HTMLElement>('.design-mode-idle')!;
    if (idleLine.hidden === idle) idleLine.hidden = !idle;

    const optionsWrap = panel.querySelector<HTMLElement>('.design-mode-options')!;
    optionsWrap.dataset.inactive = String(!shown);
    const defaultsHint = panel.querySelector<HTMLElement>('.design-mode-defaults-hint')!;
    defaultsHint.hidden = Boolean(shown);

    const hadFocus = document.activeElement?.closest<HTMLElement>('.design-mode-panel [data-field]') ?? null;
    const activeIn = (buttons: readonly HTMLElement[]): HTMLElement | null => {
      const active = document.activeElement;
      return active instanceof HTMLElement && panel?.contains(active) && buttons.includes(active) ? active : null;
    };

    for (const { key, options } of NUMERIC_FIELDS) {
      const group = panel.querySelector<HTMLElement>(`[data-field="${key}"]`)!;
      let extra = group.querySelector<HTMLElement>('[data-extra]');
      if (options.includes(values[key])) extra?.remove();
      else {
        if (!extra) {
          extra = document.createElement('button');
          extra.setAttribute('type', 'button');
          extra.dataset.extra = '';
        }
        extra.dataset.value = String(values[key]);
        extra.textContent = String(values[key]);
        const after =
          [...group.querySelectorAll<HTMLElement>(':scope > button:not([data-extra])')].find(
            option => Number(option.dataset.value) > values[key],
          ) ?? null;
        if (extra.nextElementSibling !== after || extra.parentElement !== group) group.insertBefore(extra, after);
      }
      motion(
        sessionId,
        `panel${panelCount}:extra:${key}`,
        extra?.isConnected ? extra.dataset.value! : '',
        extra?.isConnected ? extra : null,
        element => fade(element),
      );
      let selected: HTMLElement | null = null;
      const buttons = [...group.querySelectorAll<HTMLElement>(':scope > button')];
      for (const option of buttons) {
        const on = Number(option.dataset.value) === values[key];
        option.setAttribute('aria-pressed', String(on));
        if (on) selected = option;
      }
      const stop = activeIn(buttons) ?? selected ?? buttons[0];
      for (const option of buttons) option.tabIndex = option === stop ? 0 : -1;
      if ((!document.activeElement || document.activeElement === document.body) && hadFocus === group) {
        stop?.focus({ preventScroll: true });
      }
      trackSegment(group, selected);
    }

    const implementGroup = panel.querySelector<HTMLElement>('[data-field="implement"]')!;
    const implementButtons = [...implementGroup.querySelectorAll<HTMLElement>(':scope > button')];
    let implementSelected: HTMLElement | null = null;
    for (const option of implementButtons) {
      const on = (option.dataset.value === 'true') === values.implement;
      option.setAttribute('aria-pressed', String(on));
      if (on) implementSelected = option;
    }
    const implementStop = activeIn(implementButtons) ?? implementSelected ?? implementButtons[0];
    for (const option of implementButtons) option.tabIndex = option === implementStop ? 0 : -1;
    if ((!document.activeElement || document.activeElement === document.body) && hadFocus === implementGroup) {
      implementStop?.focus({ preventScroll: true });
    }
    trackSegment(implementGroup, implementSelected);

    const linksRow = panel.querySelector<HTMLElement>('.design-mode-panel-links')!;
    const docLink = panel.querySelector<HTMLElement>('[data-panel-action="open-doc"]')!;
    const showLinks = Boolean(shown);
    linksRow.hidden = !showLinks;
    docLink.hidden = !progress?.status.hasDesignDoc;

    const failure = failures.get(sessionId) ?? '';
    const errorEl = panel.querySelector<HTMLElement>('.design-mode-error')!;
    const failedText = failure ? notChanged(failure) : '';
    if (errorEl.textContent !== failedText) errorEl.textContent = failedText;
    errorEl.hidden = !failure;

    const classic = host.classicSetup();
    const newThreads = panel.querySelector<HTMLInputElement>('.design-mode-new-threads')!;
    const newThreadsLabel = panel.querySelector<HTMLElement>('.design-mode-new')!;
    const newThreadsNote = panel.querySelector<HTMLElement>('.design-mode-new-note')!;
    newThreads.checked = !classic && designModeForNewThreads();
    newThreads.disabled = classic;
    newThreadsLabel.dataset.disabled = String(classic);
    if (classic) newThreads.setAttribute('aria-describedby', 'design-mode-new-note');
    else newThreads.removeAttribute('aria-describedby');
    newThreadsNote.hidden = !classic;
    placeNow?.();
  }

  let faceFrame = 0;
  let faceThread = '';
  function faceSoon(sessionId: string): void {
    faceThread = sessionId;
    faceFrame ||= requestAnimationFrame(() => {
      faceFrame = 0;
      const live = document.querySelector<HTMLElement>(BUTTON);
      if (live?.dataset.sessionId !== faceThread) return;
      const optimistic = pending.has(faceThread) ? pending.get(faceThread)!.asked : undefined;
      const { cue } = face(host.team(faceThread), optimistic);
      motion(faceThread, 'face-cue', cue, live.querySelector<HTMLElement>('.design-mode-glyph'), element =>
        cue === 'notice' ? pop(element) : [],
      );
    });
  }

  function refresh(sessionId: string): void {
    const current = document.querySelector<HTMLElement>(BUTTON);
    if (current?.dataset.sessionId === sessionId) {
      observe(sessionId);
      const optimistic = pending.has(sessionId) ? pending.get(sessionId)!.asked : undefined;
      const { label, on, cue } = face(host.team(sessionId), optimistic);
      if (current.getAttribute('aria-label') !== label) {
        current.setAttribute('aria-label', label);
        current.dataset.tip = label;
        const bubble = document.querySelector<HTMLElement>('.tip-bubble.tip-visible');
        if (bubble && (current.matches(':hover') || current.contains(document.activeElement))) {
          bubble.textContent = label;
          document.dispatchEvent(new Event('scroll'));
        }
      }
      current.toggleAttribute('data-on', on);
      const glyph = current.querySelector<HTMLElement>('.design-mode-glyph');
      if (glyph) glyph.dataset.cue = cue;
      current.setAttribute('aria-busy', String(pending.has(sessionId)));
      faceSoon(sessionId);
    }
    const slot = document.querySelector<HTMLElement>(
      `#composer .design-mode-strip-slot[data-session-id="${CSS.escape(sessionId)}"]`,
    );
    if (slot) paintStrip(slot, shownTeam(sessionId));
    paint(sessionId);
  }

  function sync(sessionId: string): void {
    if (panel && panelSession !== sessionId) close();
    if (host.loaded(sessionId)) loaded(sessionId);
    refresh(sessionId);
  }

  function apply(sessionId: string, next: DesignModeConfig | null, remember = true): Promise<void> {
    if (next) optedOut.delete(sessionId);
    else optedOut.add(sessionId);
    const entry = pending.get(sessionId) ?? { tail: Promise.resolve(), count: 0, asked: next };
    entry.count++;
    entry.asked = next;
    pending.set(sessionId, entry);
    failures.delete(sessionId);
    refresh(sessionId);

    entry.tail = entry.tail.then(async () => {
      let reason = '';
      try {
        if (next && !host.team(sessionId) && !(await host.startTeam(sessionId))) {
          if (document.querySelector<HTMLElement>(BUTTON)?.dataset.sessionId !== sessionId) return;
          throw new Error('The team could not start. Try again.');
        }
        const was = host.team(sessionId);
        const team = await host.call<TeamSnapshot | null>('architect_set_design_mode', {
          sessionId,
          designMode: next,
        });
        if (team) host.updated(team);
        else if (next) throw new Error('This task has no team.');
        if (next && remember) saveDesignModeDefaults(next);
        if (next && !was?.config.designMode) host.announce(`Design mode is on. ${designModeSummary(next)}.`);
        else if (!next && was?.config.designMode) host.announce('Design mode is off.');
      } catch (cause) {
        reason = cause instanceof Error ? cause.message : String(cause);
      } finally {
        if (--entry.count) return;
        pending.delete(sessionId);
        if (reason) {
          failures.set(sessionId, reason);
          if (!panel || panelSession !== sessionId) host.announce(notChanged(reason));
        }
        refresh(sessionId);
      }
    });
    return entry.tail;
  }

  function close(focus = false): void {
    if (!panel) return;
    const closing = panel;
    failures.delete(panelSession);
    panel = undefined;
    panelSession = '';
    placeNow = undefined;
    cleanup?.();
    cleanup = undefined;
    hidePopover(closing);
    const current = document.querySelector<HTMLElement>(BUTTON);
    const back = opener?.isConnected ? opener : current;
    current?.setAttribute('aria-expanded', 'false');
    opener?.setAttribute('aria-expanded', 'false');
    opener = undefined;
    if (focus) back?.focus({ preventScroll: true });
  }

  function open(anchor: HTMLElement, sessionId: string): void {
    if (panel && panelSession === sessionId) {
      close();
      return;
    }
    close();
    panelSession = sessionId;
    opener = anchor;
    panelCount++;
    panel = document.createElement('div');
    panel.className = 'floating-menu design-mode-panel';
    panel.setAttribute('role', 'dialog');
    panel.setAttribute('aria-labelledby', 'design-mode-title');
    panel.innerHTML = `<div class="design-mode-panel-head"><label id="design-mode-title" for="design-mode-switch">Design mode</label><input id="design-mode-switch" class="ds-toggle design-mode-switch" type="checkbox" role="switch" tabindex="0" aria-describedby="design-mode-about"></div><p id="design-mode-about">${ABOUT}</p><p class="design-mode-idle" role="status" hidden>Send a prompt to start the design workflow.</p><div class="design-mode-options" data-inactive="true"><p class="design-mode-defaults-hint" hidden>Defaults for when Design mode is on — switch on above for this thread.</p>${NUMERIC_FIELDS.map(
      ({ key, label, options }) =>
        `<div class="design-mode-field" data-field-row="${key}"><span id="design-mode-${key}">${label}</span><div class="ds-seg" role="group" aria-labelledby="design-mode-${key}" data-field="${key}">${options.map(value => `<button type="button" data-value="${value}" aria-pressed="false">${value}</button>`).join('')}</div></div>`,
    ).join('')}<div class="design-mode-field" data-field-row="implement"><span id="design-mode-implement">After design</span><div class="ds-seg" role="group" aria-labelledby="design-mode-implement" data-field="implement"><button type="button" data-value="true" aria-pressed="false">Implement</button><button type="button" data-value="false" aria-pressed="false">Design only</button></div></div></div><div class="design-mode-panel-links" hidden><button type="button" class="ds-btn" data-panel-action="open-doc" hidden>Open DESIGN.md</button><button type="button" class="ds-btn" data-panel-action="open-studio">Open Studio</button></div><p class="design-mode-error" role="alert" hidden></p><div class="design-mode-foot"><label class="design-mode-new"><input type="checkbox" class="design-mode-new-threads" tabindex="0"><span>Turn on for new threads</span></label><p class="design-mode-new-note" id="design-mode-new-note" hidden>Not available with Classic team setup.</p></div>`;
    document.body.append(panel);

    const place = () => {
      const current = opener?.isConnected ? opener : document.querySelector<HTMLElement>(BUTTON);
      if (!panel || !current) return;
      const rect = current.getBoundingClientRect();
      const width = Math.min(Math.max(PANEL_WIDTH, 19 * parseFloat(getComputedStyle(panel).fontSize)), window.innerWidth - 24);
      panel.style.width = `${width}px`;
      panel.style.left = `${Math.max(12, Math.min(window.innerWidth - width - 12, rect.left + rect.width / 2 - width / 2))}px`;
      panel.style.maxHeight = '';
      const room = { above: rect.top - 22, below: window.innerHeight - rect.bottom - 22 };
      const natural = panel.offsetHeight;
      const above = natural <= room.above || room.above >= room.below;
      panel.style.maxHeight = `${Math.max(0, Math.min(natural, above ? room.above : room.below))}px`;
      panel.style.bottom = above ? `${window.innerHeight - rect.top + 10}px` : '';
      panel.style.top = above ? '' : `${rect.bottom + 10}px`;
      panel.dataset.placement = above ? 'above' : 'below';
    };

    paint(sessionId);
    place();
    placeNow = place;
    showPopover(panel, anchor);
    anchor.setAttribute('aria-expanded', 'true');
    panel.querySelector<HTMLElement>('.design-mode-switch')?.focus({ preventScroll: true });

    const onChange = (event: Event) => {
      const input = event.target as HTMLInputElement;
      if (input.classList.contains('design-mode-new-threads')) {
        if (host.classicSetup()) {
          input.checked = false;
          return;
        }
        setDesignModeForNewThreads(input.checked);
        return;
      }
      if (input.checked && !host.team(sessionId) && host.classicSetup()) {
        input.checked = false;
        close();
        host.openClassicSetup(document.querySelector<HTMLElement>(BUTTON) ?? anchor, designModeDefaults());
        return;
      }
      apply(sessionId, input.checked ? designModeDefaults() : null, true);
    };

    const onClick = (event: MouseEvent) => {
      const target = event.target as Element;
      const panelAction = target.closest<HTMLElement>('[data-panel-action]')?.dataset.panelAction;
      if (panelAction === 'open-doc') {
        close();
        host.openDesignDoc();
        return;
      }
      if (panelAction === 'open-studio') {
        close();
        host.openStudio();
        return;
      }
      const option = target.closest<HTMLElement>('[data-value]');
      if (!option) return;
      const field = option.closest<HTMLElement>('[data-field]')?.dataset.field as keyof DesignModeConfig | undefined;
      if (!field) return;
      const value = field === 'implement' ? option.dataset.value === 'true' : Number(option.dataset.value);
      const current = shownConfig(sessionId);
      if (current) apply(sessionId, { ...current, [field]: value }, true);
      else {
        saveDesignModeDefaults({ ...designModeDefaults(), [field]: value });
        paint(sessionId);
      }
    };

    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !isImeKey(event)) {
        event.preventDefault();
        event.stopPropagation();
        close(true);
        return;
      }
      const option = (event.target as Element | null)?.closest?.<HTMLElement>('.design-mode-panel .ds-seg > button');
      const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
      if (!isImeKey(event) && !event.altKey && !event.ctrlKey && !event.metaKey && option && (step || event.key === 'Home' || event.key === 'End')) {
        const row = [...option.parentElement!.querySelectorAll<HTMLElement>(':scope > button:not([hidden])')];
        const at = row.indexOf(option);
        const next =
          row[event.key === 'Home' ? 0 : event.key === 'End' ? row.length - 1 : (at + step! + row.length) % row.length];
        event.preventDefault();
        for (const btn of row) btn.tabIndex = btn === next ? 0 : -1;
        next.focus();
        return;
      }
      if (
        event.key !== 'Tab' ||
        isImeKey(event) ||
        event.altKey ||
        event.ctrlKey ||
        event.metaKey ||
        !panel?.contains(document.activeElement)
      ) {
        return;
      }
      const controls = [...panel.querySelectorAll<HTMLElement>('input:not(:disabled), button:not(:disabled)')].filter(
        control => control.tabIndex !== -1 && control.offsetParent !== null,
      );
      if (!controls.length) return;
      event.preventDefault();
      const at = controls.indexOf(document.activeElement as HTMLElement);
      const dir = event.shiftKey ? -1 : 1;
      controls[at < 0 ? 0 : (at + dir + controls.length) % controls.length].focus();
    };

    const onOutside = (event: PointerEvent) => {
      const target = event.target as Element;
      if (panel && !panel.contains(target) && !target.closest('[data-action="design-mode"]')) close();
    };

    panel.addEventListener('change', onChange);
    panel.addEventListener('click', onClick);
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('pointerdown', onOutside, true);
    window.addEventListener('resize', place);
    cleanup = () => {
      document.removeEventListener('keydown', onKey, true);
      document.removeEventListener('pointerdown', onOutside, true);
      window.removeEventListener('resize', place);
    };
  }

  /** Escape-hatch actions from the strip drawer: Skip to implement (`advance`) or Accept & finish (`accept`). */
  async function act(sessionId: string, action: 'advance' | 'accept', trigger?: HTMLElement): Promise<void> {
    if (actions.get(sessionId)?.busy) return;
    const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const startedAction =
      trigger?.dataset.action ?? active?.closest<HTMLElement>('[data-action]')?.dataset.action ?? '';
    const startedOnTrigger = Boolean(
      trigger
        ? active === trigger || trigger.contains(active)
        : startedAction && active?.closest(`[data-action="${CSS.escape(startedAction)}"]`),
    );
    actions.set(sessionId, { busy: true, error: '', action, retry: Boolean(actions.get(sessionId)?.error) });
    refresh(sessionId);
    let error = '';
    const label = action === 'advance' ? 'Skip to implement' : 'Accept & finish';
    const command = action === 'advance' ? 'architect_design_mode_advance' : 'architect_design_mode_accept';
    try {
      const beforeText = heard?.sessionId === sessionId ? heard.text : '';
      const team = await host.call<TeamSnapshot | null>(command, { sessionId });
      if (team) host.updated(team);
      const observedChange = heard?.sessionId === sessionId && heard.text !== beforeText;
      if (!observedChange && host.currentSession() === sessionId) {
        host.announce(action === 'advance' ? 'Design mode advancing to implementation.' : 'Design accepted.');
      }
    } catch (cause) {
      error = `${label} did not go through: ${cause instanceof Error ? cause.message : String(cause)}`;
    }
    actions.set(sessionId, { busy: false, error, action });
    refresh(sessionId);
    if (error && host.currentSession() === sessionId && !document.querySelector(`#composer .design-mode-strip-slot[data-session-id="${CSS.escape(sessionId)}"] .design-mode-strip-error`)) {
      host.announce(error);
    }
    await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    if (host.currentSession() !== sessionId) return;
    const focused = document.activeElement;
    const focusLost = !focused || focused === document.body;
    const stillOnTrigger =
      focused === trigger ||
      (focused instanceof HTMLElement &&
        Boolean(startedAction) &&
        (focused.dataset.action === startedAction ||
          Boolean(focused.closest(`[data-action="${CSS.escape(startedAction)}"]`))));
    if (!startedOnTrigger || (!focusLost && !stillOnTrigger)) return;
    const again =
      trigger?.isConnected
        ? trigger
        : startedAction
          ? document.querySelector<HTMLElement>(`#composer .design-mode-strip [data-action="${CSS.escape(startedAction)}"]`)
          : null;
    (error
      ? again
      : document.querySelector<HTMLElement>('#composer .design-mode-strip-toggle') ??
        document.querySelector<HTMLElement>('#prompt')
    )?.focus({ preventScroll: true });
  }

  // The composer replaces the strip during redraws. Keep the fold with its cycle.
  document.addEventListener('click', event => {
    const button = (event.target as Element).closest<HTMLElement>('#composer .design-mode-setup-toggle');
    if (!button) return;
    const key = button.dataset.cycle!;
    if (setupOpen.has(key)) setupOpen.delete(key);
    else setupOpen.add(key);
    button.setAttribute('aria-expanded', String(setupOpen.has(key)));
  });

  function toggle(sessionId: string): void {
    if (expanded.has(sessionId)) expanded.delete(sessionId);
    else expanded.add(sessionId);
    refresh(sessionId);
  }

  function dismiss(sessionId: string): void {
    const team = host.team(sessionId);
    if (team) dismissed.add(cycleKey(team));
    refresh(sessionId);
    document.querySelector<HTMLElement>('#prompt')?.focus({ preventScroll: true });
  }

  /** Turns Design Mode on with saved defaults for a new thread when "Turn on for new threads" is enabled. */
  const enableForNewThread = async (sessionId: string): Promise<string | null> => {
    if (optedOut.has(sessionId)) return null;
    const inflight = pending.get(sessionId);
    if (inflight) {
      await inflight.tail;
      return failures.get(sessionId) ?? '';
    }
    if (
      !designModeForNewThreads() ||
      host.classicSetup() ||
      host.team(sessionId)?.config.designMode
    ) {
      return '';
    }
    await apply(sessionId, designModeDefaults(), false);
    return failures.get(sessionId) ?? '';
  };

  return {
    button,
    strip,
    open,
    close,
    sync,
    act,
    toggle,
    dismiss,
    enableForNewThread,
    waitForConfiguration: (sessionId: string) => pending.get(sessionId)?.tail,
    openStudio: () => host.openStudio(),
    openDesignDoc: () => host.openDesignDoc(),
  };
}

const MARK_PULSE = '<span class="design-mode-pulse" aria-hidden="true"></span>';
const MARK_RING = '<span class="design-mode-ring" aria-hidden="true"></span>';
const MARK_DOT = '<span class="design-mode-dot" aria-hidden="true"></span>';
const MARK_SKIP = '<span class="design-mode-skip" aria-hidden="true"></span>';
const STEP_LABEL = { done: 'Done', active: 'Current', pending: 'Pending', skipped: 'Skipped' } as const;
const STEP_STATUS = { done: 'done', active: 'in progress', pending: 'pending', skipped: 'skipped' } as const;

function workerStatusView(
  worker: DesignSeatWorker,
  active: boolean,
): { word: string; mark: string; tone: string } {
  switch (worker.status) {
    case 'completed':
      return { word: 'Done', mark: icon('check'), tone: 'success' };
    case 'failed':
      return { word: 'Failed', mark: icon('close'), tone: 'danger' };
    case 'stopped':
      return { word: 'Stopped', mark: icon('stop'), tone: '' };
    case 'running':
      return active
        ? { word: 'Running', mark: MARK_PULSE, tone: 'team' }
        : { word: 'Paused', mark: icon('clock'), tone: '' };
    case 'waiting':
      return active
        ? { word: 'Needs attention', mark: icon('alert'), tone: 'full' }
        : { word: 'Paused', mark: icon('clock'), tone: '' };
    case 'parked':
      return { word: 'Waiting', mark: icon('clock'), tone: '' };
    case 'queued':
      return { word: active ? 'Queued' : 'Paused', mark: icon('clock'), tone: '' };
  }
}

function headerMark(progress: DesignModeProgress, team: TeamSnapshot, hasNotice: boolean): { mark: string; tone: string } {
  const { stage } = progress;
  if (hasNotice) return { mark: icon('alert'), tone: 'full' };
  if (stage === 'complete') return { mark: icon('check'), tone: 'success' };
  if (stage === 'accepted') return { mark: icon('check'), tone: '' };
  if (team.status === 'failed') return { mark: icon('alert'), tone: 'danger' };
  if (teamActive(team) && stage !== 'waiting') return { mark: MARK_PULSE, tone: 'team' };
  return { mark: DESIGN_MODE_ICON, tone: '' };
}

function stepsHtml(progress: DesignModeProgress, active: boolean): string {
  const steps = designSteps(progress);
  return `<ol class="design-mode-steps" aria-label="Design mode steps">${steps
    .map(step => {
      const mark =
        step.state === 'done'
          ? icon('check')
          : step.state === 'active'
            ? active
              ? MARK_PULSE
              : MARK_DOT
            : step.state === 'skipped'
              ? MARK_SKIP
              : MARK_RING;
      const tone = step.state === 'done' ? 'success' : step.state === 'active' ? 'team' : '';
      const current = step.state === 'active' ? ' aria-current="step"' : '';
      const word = STEP_LABEL[step.state];
      const [count, models] = step.detail?.split(' · ') ?? [];
      const detail = count
        ? `<span class="design-mode-step-detail">${escape(count)}${models ? `<span class="design-mode-step-models"> · ${escape(models)}</span>` : ''}</span>`
        : '';
      const description = step.state === 'active' && !active ? 'current' : STEP_STATUS[step.state];
      return `<li class="design-mode-step" data-step="${step.key}" data-step-state="${step.state}"${current}><span class="design-mode-step-mark"${tone ? ` data-state-tone="${tone}"` : ''} aria-hidden="true">${mark}</span><span class="design-mode-step-label">${escape(step.label)}</span><span class="sr-only">, ${description}</span><span aria-hidden="true">${word}</span>${detail}</li>`;
    })
    .join('')}</ol>`;
}

function escapeHatchActionsHtml(progress: DesignModeProgress, sessionId: string, className: string): string {
  const { status } = progress;
  if (status.stage === 'waiting' || status.stage === 'complete' || status.stage === 'accepted') return '';
  const canAdvance = status.implementRequired && !status.implemented && status.stage !== 'implementing';
  const state = actions.get(sessionId);
  const button = (action: 'advance' | 'accept', label: string) => {
    const off = state?.busy ? ' aria-disabled="true" aria-busy="true"' : '';
    const reason = state?.error && state.action === action ? ` aria-describedby="design-mode-error-${escape(sessionId)}"` : '';
    return `<button type="button" class="ds-btn" data-action="design-mode-${action}"${off}${reason}>${label}</button>`;
  };
  const skip = canAdvance ? button('advance', 'Skip to implement') : '';
  return `<div class="${className}" role="group" aria-label="Design mode actions">${skip}${button('accept', 'Accept &amp; finish')}</div>`;
}

function drawerHtml(progress: DesignModeProgress, team: TeamSnapshot, includeActions: boolean): string {
  const { workers, config } = progress;
  const active = teamActive(team) && !settled(progress.stage);
  const groups = workers.groups.map(group => {
    const title = group.round > 0 ? `Round ${group.round} · ${designPhaseLabel(group.phase)}` : designPhaseLabel(group.phase);
    const rows = group.workers
      .map(worker => {
        const label = worker.design.label?.trim() || worker.name;
        const view = workerStatusView(worker, active);
        const model = worker.model?.trim() || worker.provider;
        const modelTitle = [worker.provider, worker.model?.trim()].filter(Boolean).join(' · ');
        const aria = `${label}${model ? `, ${model}` : ''}: ${view.word}. Open worker`;
        return `<button type="button" class="design-mode-worker" data-id="${escape(worker.id)}" data-action="open-team-worker" data-worker-id="${escape(worker.id)}" aria-label="${escape(aria)}"><span class="design-mode-worker-mark"${view.tone ? ` data-state-tone="${view.tone}"` : ''}>${view.mark}</span><span class="design-mode-worker-label" title="${escape(label)}">${escape(label)}</span>${model ? `<span class="design-mode-worker-model" title="${escape(modelTitle)}">${escape(model)}</span>` : ''}<span class="design-mode-worker-status">${escape(view.word)}</span></button>`;
      })
      .join('');
    return `<div class="design-mode-group" role="group" aria-label="${escape(title)}" data-id="${escape(group.phase)}-${group.round}"><div class="design-mode-group-title">${escape(title)}</div><div class="design-mode-group-rows">${rows}</div></div>`;
  });
  const setupCount = workers.groups.findIndex(group => group.round !== 0 || !['philosophy', 'system'].includes(group.phase));
  const setup = workers.groups.slice(0, Math.max(0, setupCount)).flatMap(group => group.workers);
  if (setup.length && setup.every(worker => worker.status === 'completed')) {
    const key = cycleKey(team);
    const id = `design-setup-${escape(team.sessionId)}`;
    const body = groups.splice(0, setupCount).join('');
    groups.unshift(`<button type="button" class="design-mode-setup-toggle" data-cycle="${escape(key)}" data-action="design-mode-setup" aria-controls="${id}" aria-expanded="${setupOpen.has(key)}">${icon('chevron')}Completed setup<span>${setup.length} ${setup.length === 1 ? 'worker' : 'workers'}</span></button><div class="design-mode-setup" id="${id}">${body}</div>`);
  }
  const groupsMarkup = groups.join('') || `<p class="design-mode-empty">No design agents yet · ${escape(designModeSummary(config))}</p>`;

  const actionButtons = includeActions ? escapeHatchActionsHtml(progress, team.sessionId, 'design-mode-drawer-actions') : '';

  return `<div class="design-mode-groups" tabindex="0" role="region" aria-label="Design history">${stepsHtml(progress, active && !designModeNotice(team))}${groupsMarkup}</div>${actionButtons}`;
}

function stripHtml(team: TeamSnapshot): string {
  const progress = designModeProgress(team);
  if (!progress) return '';
  const ended = settled(progress.stage);
  if (ended && dismissed.has(cycleKey(team))) return '';

  const id = team.sessionId;
  const open = expanded.has(id);
  const { retry, error = '' } = actions.get(id) ?? {};
  const notice = stripNotice(team, progress);
  const stateText = designModeStateText(progress, team);
  const active = teamActive(team);
  // A waiting seat is a cue to open that worker, not a pipeline refusal.
  const showInlineActions = Boolean(designModeNotice(team) || error || retry) || (!active && !ended && progress.stage !== 'waiting');
  const inlineActions = showInlineActions ? escapeHatchActionsHtml(progress, team.sessionId, 'design-mode-strip-recovery') : '';
  const headMark = headerMark(progress, team, Boolean(notice));
  const cue = notice && !designModeNotice(team);
  const { round, roundsTarget, variationsCompleted, variationsTarget } = progress.status;
  const firstRound = round === 1 && variationsCompleted <= variationsTarget && variationsTarget > 0;
  const compact = cue && progress.stage === 'exploring' && round > 0 && round <= roundsTarget
    ? `R${round}/${roundsTarget} · Explore ${firstRound ? `${variationsCompleted}/${variationsTarget}` : variationsCompleted}`
    : '';
  const chips: string[] = [];
  if (progress.distinctModels > 0) {
    chips.push(
      `<span class="design-mode-chip">${progress.distinctModels} ${progress.distinctModels === 1 ? 'model' : 'models'}</span>`,
    );
  }
  if (progress.status.artboardCount > 0) {
    chips.push(
      `<span class="design-mode-chip">${progress.status.artboardCount} ${progress.status.artboardCount === 1 ? 'board' : 'boards'}</span>`,
    );
  }

  const quickActions = [
    progress.status.hasDesignDoc
      ? `<button type="button" class="design-mode-quick-btn" data-action="design-mode-open-doc" aria-label="Open DESIGN.md" data-tip="Open DESIGN.md">${icon('file')}<span>DESIGN.md</span></button>`
      : '',
    `<button type="button" class="design-mode-quick-btn" data-action="design-mode-open-studio" aria-label="Open Studio" data-tip="Open Studio">${DESIGN_MODE_ICON}<span>Studio</span></button>`,
    ended
      ? `<button type="button" class="icon-button design-mode-strip-dismiss" data-action="design-mode-dismiss" aria-label="Dismiss Design mode status" data-tip="Dismiss">${icon('close')}</button>`
      : '',
  ]
    .filter(Boolean)
    .join('');

  const detailsId = `design-mode-details-${escape(id)}`;
  const mark = `<span class="design-mode-status-mark"${headMark.tone ? ` data-state-tone="${headMark.tone}"` : ''} aria-hidden="true">${headMark.mark}</span>`;
  const label = `<span class="design-mode-strip-state" title="${escape(stateText)}">${escape(stateText)}</span>`;
  const short = compact ? `<span class="design-mode-compact" aria-hidden="true">${compact}</span>` : '';
  const counts = chips.length ? `<span class="design-mode-strip-chips">${chips.join('<span aria-hidden="true">·</span>')}</span>` : '';
  const lead = `<span class="design-mode-strip-lead">${mark}${label}${short}${icon('chevron')}</span>`;
  const toggle = `<button type="button" class="design-mode-strip-toggle" data-action="design-mode-strip-toggle" aria-expanded="${open}" aria-controls="${detailsId}">${lead}${counts}</button>`;
  const reason = notice ? `<p class="design-mode-strip-notice"${cue ? ' data-worker-cue' : ''}>${escape(notice)}</p>` : '';
  const alert = error ? `<p class="design-mode-strip-error" id="design-mode-error-${escape(id)}" role="alert">${escape(error)}</p>` : '';
  const history = open ? drawerHtml(progress, team, !showInlineActions) : stepsHtml(progress, active && !ended && !designModeNotice(team));
  const details = `<div class="design-mode-details" id="${detailsId}"${open ? '' : ' hidden'}>${history}</div>`;
  return `<section class="design-mode-strip" data-session-id="${escape(id)}" data-stage="${progress.stage}" aria-label="Design mode"><div class="design-mode-strip-head">${toggle}<span class="design-mode-strip-end">${quickActions}</span></div>${reason}${inlineActions}${alert}${details}</section>`;
}

const STRIP_EXIT_MS = 120;
function paintStrip(slot: HTMLElement, team: TeamSnapshot | null): void {
  const html = team ? stripHtml(team) : '';
  const id = slot.dataset.sessionId!;
  const shown = slot.querySelector<HTMLElement>(':scope > .design-mode-strip');
  if (!html && shown) {
    if (shown.dataset.leaving) return;
    const out = motion(id, 'strip', '', shown, element => [
      element.animate(
        [
          { opacity: 1, transform: 'none' },
          { opacity: 0, transform: 'translateY(4px)' },
        ],
        { duration: STRIP_EXIT_MS, easing: 'ease-in', fill: 'forwards' },
      ),
    ]);
    if (!out.length) {
      slot.replaceChildren();
      return;
    }
    shown.dataset.leaving = 'true';
    shown.inert = true;
    setTimeout(() => {
      if (shown.dataset.leaving && shown.parentElement === slot) slot.replaceChildren();
    }, STRIP_EXIT_MS);
    return;
  }
  if (shown?.dataset.leaving) slot.replaceChildren();
  // The same worker can move when an earlier round arrives or setup finishes.
  const focused = document.activeElement?.closest<HTMLElement>('[data-action]');
  const previous = focused && slot.contains(focused) ? focused : null;
  const workerId = previous?.dataset.workerId;
  const action = previous?.dataset.action;
  morph(slot, html, 10);
  if (action) {
    const target = slot.querySelector<HTMLElement>(workerId
      ? `[data-worker-id="${CSS.escape(workerId)}"]`
      : `[data-action="${CSS.escape(action)}"]`) ?? slot.querySelector<HTMLElement>('.design-mode-strip-toggle');
    const fold = target?.closest('.design-mode-setup')?.previousElementSibling;
    if (fold instanceof HTMLElement && fold.offsetWidth && fold.dataset.cycle) {
      setupOpen.add(fold.dataset.cycle);
      fold.setAttribute('aria-expanded', 'true');
    }
    if (target && target !== document.activeElement) target.focus();
  }
  const stripEl = slot.querySelector<HTMLElement>(':scope > .design-mode-strip');
  if (!stripEl) return;
  loaded(id);
  const entered = motion(
    id,
    'strip',
    'shown',
    stripEl,
    element => [
      element.animate(
        [
          { opacity: 0, transform: 'translateY(4px)' },
          { opacity: 1, transform: 'none' },
        ],
        { duration: 180, easing: 'ease-out' },
      ),
    ],
    { fromNothing: true },
  );
  if (entered.length) return;
  const state = stripEl.querySelector<HTMLElement>('.design-mode-strip-state');
  motion(id, 'strip-state', state?.textContent ?? '', state, element => fade(element, 180, 0.4));
}

/* Motion gate: plays subtle WAAPI motion only for live state changes on the visible thread
 * after the quiet startup/switch window, respecting reduced motion and rebuilt DOM nodes. */
let shownThread = '';
let shownAt = 0;
const loadedAt = new Map<string, number>();
function threadShown(sessionId: string): void {
  if (sessionId !== shownThread) {
    shownThread = sessionId;
    shownAt = performance.now();
    loadedAt.clear();
  }
}
function loaded(sessionId: string): void {
  if (!loadedAt.has(sessionId)) loadedAt.set(sessionId, performance.now());
}
const QUIET_MS = 500;
const lastSeen = new Map<string, string>();
const played = new Map<string, { at: number; end: number; prev: string | undefined; on: WeakSet<Element> }>();
type Play = (element: HTMLElement, prev: string | undefined) => Animation[];
const moving = (): boolean => document.documentElement.hasAttribute('data-ready') && !document.hidden && !reducedMotion();
const onScreen = (element: Element): boolean => {
  const rect = element.getBoundingClientRect();
  return element.isConnected && rect.width > 0 && rect.bottom > 0 && rect.top < innerHeight;
};
const endOf = (animation: Animation): number => Number(animation.effect?.getComputedTiming().endTime) || 0;

function motion(
  sessionId: string,
  subject: string,
  value: string,
  element: HTMLElement | null | undefined,
  play: Play,
  { fromNothing = false } = {},
): Animation[] {
  const slot = `${sessionId}\n${subject}`;
  const key = `${slot}\n${value}`;
  const prev = lastSeen.get(slot);
  const now = performance.now();
  lastSeen.set(slot, value);
  if (!element) return [];
  if (prev !== value && (prev !== undefined || fromNothing)) {
    played.delete(key);
    if (
      sessionId !== shownThread ||
      now - Math.max(shownAt, loadedAt.get(sessionId) ?? Infinity) < QUIET_MS ||
      !moving() ||
      !onScreen(element)
    ) {
      return [];
    }
    const animations = play(element, prev);
    for (const [old, change] of played) if (change.end < now) played.delete(old);
    if (animations.length) {
      played.set(key, {
        at: now,
        end: now + Math.max(...animations.map(endOf)),
        prev,
        on: new WeakSet([element]),
      });
    }
    return animations;
  }
  const change = played.get(key);
  if (!change || change.on.has(element) || now >= change.end || !moving()) return [];
  change.on.add(element);
  const animations = play(element, change.prev);
  for (const animation of animations) animation.currentTime = now - change.at;
  return animations;
}

function fade(element: Element | null | undefined, duration = 160, from = 0): Animation[] {
  return element ? [element.animate([{ opacity: from }, { opacity: 1 }], { duration, easing: 'ease-out' })] : [];
}

function pop(element: Element): Animation[] {
  const { keyframes, duration } = springKeyframes({ response: 0.22, damping: 0.72 }, progress => ({
    scale: String(0.9 + 0.1 * progress),
  }));
  return [element.animate(keyframes, { duration, easing: 'linear' })];
}
