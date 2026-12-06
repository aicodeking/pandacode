/* PandaOS settings state, actions and async calls. pandaos-settings.ts owns the DOM and repaints. */
import { errorText } from './error-text';
import type { Mode, Provider, ProviderId } from './types';
import type { RemoteDevice, RemoteHost, RemoteSignIn, RemoteStatus } from './remote-types';
import type { SettingsSection } from './settings-sections';
import {
  AGENT_CLIS, DISCONNECT_QUESTION, LOCKED_HINT, NO_SAFE_MODE, OS_INSTALL_HARNESS_REQUIRED, STEPS, accessOnly, boatConnectError, defaultTarget, fromWire,
  fromWireSnapshot, hostOf, invalidMessageFor, isOsInstall, isPromptingStandardHarness, normalizeTarget, remoteDeviceIdError, replaceQuestion, sameName, targetTitle, toWire, trimRemoteDeviceId, validateTarget,
  type AccessKey, type LaunchMode, type PandaOsBoatProbe, type PandaOsHostOs, type PandaOsLiveContext, type PandaOsMode,
  type PandaOsSshProbe, type PandaOsTarget, type PandaOsTargetInput, type PandaOsWireSnapshot, type PandaOsWireTarget,
  type PendingDiscard, type Probe,
} from './pandaos-core';
import {
  boatConnected, boatEndpointLabel, boatEndpointOf, boatMatchesUrl, candidateDevices, connectUrl, discardQuestion, hasEdits, launchConfirmQuestion, launchState, liveContext, matchedDevice,
  riskyAutoSend, savedTargetOf, unlocked, unsaved, type BoatConnection, type PandaOsViewState,
} from './pandaos-selectors';
import { buildSetupCommands, liveAnnouncements } from './pandaos-walkthrough';
import { buildInstallAgentPrompt } from './pandaos-prompt';
export interface PandaOsLaunch {
  title: string; prompt: string; provider: ProviderId; model?: string; mode: Mode; autoSend: boolean;
  installGuard?: { host: string; operation: 'install-remote' | 'install-usb' };
}
export interface PandaOsHost extends RemoteHost {
  providers(): Provider[];
  defaultProvider(): ProviderId;
  defaultModel(): string;
  openSection(section: SettingsSection): void;
  /** Creates a task for the prompt, leaves Settings, and sends it (autoSend) or leaves it in the composer. */
  launchAgent(options: PandaOsLaunch): Promise<void>;
}

/** Everything the page shows plus the page-private bits (secret key, typing/IME flags, sign-in attempt counter). */
export interface PandaOsState extends Omit<PandaOsViewState, 'providers' | 'defaultProvider' | 'touched' | 'wrappedCode'> {
  touched: ReadonlySet<string>; wrappedCode: ReadonlySet<string>; removeErrors: Map<string, string>;
  disposed: boolean; boatKey: string; attempt: number; boatProbeSeq: number;
  /** Bumped when the SSH host or port changes: an older `pandaos_probe_ssh` reply is dropped (as `boatProbeSeq`). */
  sshProbeSeq: number;
  /** IME composition and focused text fields defer wizard repaints until typing stops (see pandaos-settings.ts). */
  composing: boolean; pointerDown: boolean; deferredBlur: string;
  /** The live context last announced (`syncLive`); updated only when live data or the draft is replaced. */
  prevLive?: PandaOsLiveContext;
  confirmRemoveAt: number; confirmLaunchAt: number;
  /** The harness and approval mode the open "start anyway?" check asked about; Start anyway launches only these. */
  confirmLaunchTarget: { provider: ProviderId; mode: LaunchMode } | null;
  /** The last mode-card click, used to recognize double-clicks across WebKit repaints. */
  lastModeClick: { mode: PandaOsMode; at: number } | null;
  stashable: boolean;
  /** Bumped whenever `openWizard` replaces the draft: a save that started on an older draft never stamps its id here. */
  draftVersion: number;
}
/** What actions need from the page: its regions, repaints (`render` defers while typing), focus and announcements. */
export interface PandaOsUi {
  root: HTMLElement; hero: HTMLElement; fleet: HTMLElement; wizard: HTMLElement;
  render(): void;
  renderNow(preserveScroll?: boolean): void;
  announce(text: string): void;
  focusIn(scope: ParentNode, selector: string): boolean;
  scrollInPane(el: Element | null, block?: 'start' | 'nearest'): void;
  /** Marks the walkthrough phase in view (`aria-current` on its pill) without a repaint. */
  markPhase(index: number): void;
  canFocusSignIn(): boolean;
  focusAfterSignIn(fromFlow: boolean): void;
  /** Copies with in-button "Copied" feedback (restored to `restore` after a moment), then announces `done`. */
  copyText(text: string, button: HTMLButtonElement, id: string, restore: string, done: string): Promise<void>;
}
export interface PandaOsActionsContext { host: PandaOsHost; state: PandaOsState; ui: PandaOsUi }
export type PandaOsActions = ReturnType<typeof createPandaOsActions>;
const KEY_MISSING = 'Paste the API key first.';
const T3_BOTH = 'a box uses either T3 Code Connect or Direct T3 Code, not both.';
const RELAY_BOTH = 'a box uses either PandaCode Connect or its own relay, not both.';
/** Each access switch's exclusive partner, its title and why both can't be on. */
const ACCESS_PARTNERS: Record<AccessKey, { key: AccessKey; title: string; why: string }> = {
  t3Connect: { key: 't3Direct', title: 'Direct T3 Code', why: T3_BOTH },
  t3Direct: { key: 't3Connect', title: 'T3 Code Connect', why: T3_BOTH },
  pandaConnect: { key: 'ownRelay', title: 'Server’s own relay', why: RELAY_BOTH },
  ownRelay: { key: 'pandaConnect', title: 'PandaCode Connect', why: RELAY_BOTH },
};
const STILL_CONNECTED = 'boat is still connected. Try Disconnect again.';
export const LAUNCH_TARGET_CHANGED = 'Harness or approval mode changed; review and click Launch again.';
type ChecklistWrite = { steps: string[]; pending: boolean; done?: Promise<void> };
const checklistWrites = new Map<string, ChecklistWrite>();
const DOUBLE_CLICK_MS = 500;
/** A confirm button is armed once its group has been open 500ms; keyboard activation (`clicks === 0`) always counts. */
const armed = (openedAt: number, clicks: number) => clicks === 0 || Date.now() - openedAt >= DOUBLE_CLICK_MS;
const ARMING_CLASS = 'is-arming';
const HOST_OSES = ['macos', 'linux', 'windows'] as const;
/** Only ticks for steps this setup has (on any host OS): switching modes or profiles never piles up stale step ids. */
function prunedSteps(target: PandaOsTargetInput, steps: readonly string[] = target.checkedSteps): string[] {
  const ids = new Set(HOST_OSES.flatMap(os => buildSetupCommands(target, os).map(block => block.id)));
  return [...new Set(steps)].filter(id => ids.has(id));
}
const hostOs = (): PandaOsHostOs => /Win/i.test(navigator.userAgent) ? 'windows' : /Mac/i.test(navigator.userAgent) ? 'macos' : 'linux';
export const byKey = (key: string) => `[data-focus-key="${CSS.escape(key)}"]`;
/** A new set with `keys` added: state sets are replaced, never mutated in place. */
export const withKeys = (set: ReadonlySet<string>, ...keys: string[]): ReadonlySet<string> => new Set([...set, ...keys]);
function wizardFailureText(error: unknown): string {
  const detail = error && typeof error === 'object' ? error as { message?: unknown; error?: unknown } : null;
  const message = [detail?.message, detail?.error, error].find(value => typeof value === 'string' && value.trim());
  return typeof message === 'string' ? message.trim() : errorText(error);
}
const focusDetached = (el = document.activeElement) => el === null || el === document.body;
/** Unsaved wizard work kept across Settings close and reopen (Escape or Back never silently drops typed edits). */
const STASH_KEYS = ['step', 'modeChosen', 'draft', 'touched', 'showErrors', 'os', 'harness', 'launchMode', 'sshPortRaw',
  'walkthroughVisited'] as const satisfies readonly (keyof PandaOsState)[];
type DraftStash = Pick<PandaOsState, typeof STASH_KEYS[number]>;
let draftStash: DraftStash | null = null;
/** Called on unmount: keeps the wizard's edits when there are any, else forgets an older stash. */
export function stashDraft(s: PandaOsState, view: PandaOsViewState): void {
  draftStash = s.stashable && hasEdits(view)
    ? { ...Object.fromEntries(STASH_KEYS.map(key => [key, s[key]])) as DraftStash, touched: new Set(s.touched), draft: { ...s.draft } }
    : null;
}
/** A fresh state, with the last unmounted wizard's unsaved edits restored once. */
export function createPandaOsState(): PandaOsState {
  const state = freshState(), stash = draftStash;
  draftStash = null;
  return stash ? { ...state, ...stash, touched: new Set(stash.touched), draft: { ...stash.draft } } : state;
}
function freshState(): PandaOsState {
  const draft = defaultTarget();
  return {
    disposed: false, boatProbeSeq: 0, sshProbeSeq: 0, loadError: '', loading: false, fleetError: '', removeErrors: new Map(), devices: [],
    draft, modeChosen: false, step: 0, showErrors: false, walkthroughVisited: false, touched: new Set(), activePhase: 0,
    sshProbe: { running: false }, sshHostProbeMissing: false, boatProbe: { running: false }, sshPortRaw: String(draft.sshPort),
    boatKey: '', boatBusy: false, boatError: '', boatUrlErr: '', boatKeyErr: '',
    os: hostOs(), harness: '', launchMode: 'ask', showAllHarnesses: false,
    saving: false, launching: false, wizardError: '', lockedHint: false, confirmRemove: '', pendingDiscard: null,
    signingIn: false, signInError: '', attempt: 0, openUrlFailed: false, signInOrigin: 'hero', promptOpen: false,
    composing: false, pointerDown: false, deferredBlur: '', confirmRemoveAt: 0, confirmLaunchAt: 0, confirmLaunch: false, confirmLaunchTarget: null,
    confirmBoatDisconnect: false, confirmBoatReplaceUrl: null, wrappedCode: new Set(), lastModeClick: null, stashable: true,
    draftVersion: 0,
  };
}
type StateViewKey = Exclude<keyof PandaOsViewState, 'providers' | 'defaultProvider'>;
/** Exactly the fields the view reads: the boat key, attempt counter, typing flags and timestamps never reach it. */
const VIEW_KEYS = Object.keys({
  draft: 1, modeChosen: 1, step: 1, showErrors: 1, walkthroughVisited: 1, touched: 1, snapshot: 1, loadError: 1, loading: 1,
  fleetError: 1, removeErrors: 1, remote: 1, devices: 1, boat: 1, sshProbe: 1, sshHostProbeMissing: 1, boatProbe: 1, sshPortRaw: 1, boatInlineUrl: 1, boatBusy: 1,
  boatError: 1, boatUrlErr: 1, boatKeyErr: 1, os: 1, harness: 1, launchMode: 1, showAllHarnesses: 1, saving: 1, launching: 1,
  wizardError: 1, lockedHint: 1, confirmRemove: 1, pendingDiscard: 1, activePhase: 1, signIn: 1, signingIn: 1, signInError: 1,
  openUrlFailed: 1, signInOrigin: 1, confirmBoatDisconnect: 1, confirmBoatReplaceUrl: 1, promptOpen: 1, wrappedCode: 1,
  confirmLaunch: 1,
} satisfies Record<StateViewKey, 1>) as StateViewKey[];
/** A read-only snapshot of the state for the selectors and region builders. */
export function viewOf(s: PandaOsState, host: PandaOsHost): PandaOsViewState {
  const picked = Object.fromEntries(VIEW_KEYS.map(key => [key, s[key]])) as Pick<PandaOsState, StateViewKey>;
  return { ...picked, providers: host.providers(), defaultProvider: host.defaultProvider() };
}
export function createPandaOsActions({ host, state: s, ui }: PandaOsActionsContext) {
  const { root, hero, fleet, wizard, render, renderNow, announce, focusIn, scrollInPane, markPhase, canFocusSignIn, focusAfterSignIn, copyText } = ui;
  const view = () => viewOf(s, host);
  // Compare against the saved configuration when the draft's exact checklist is already queued.
  const editView = () => {
    const current = view(), { id, checkedSteps } = current.draft;
    const queued = id ? checklistWrites.get(id)?.steps : undefined, saved = id ? savedTargetOf(current, id) : undefined;
    return saved && queued?.length === checkedSteps.length && queued.every((step, i) => step === checkedSteps[i])
      ? { ...current, draft: { ...current.draft, checkedSteps: saved.checkedSteps } } : current;
  };
  const validation = () => validateTarget(s.draft);
  let navSeq = 0;
  const focusFirstInvalid = () => focusIn(wizard, '[aria-invalid="true"]');
  const focusFirstMode = () => focusIn(wizard, '.pandaos-mode[tabindex="0"], .pandaos-mode');
  const focusStart = () => focusIn(hero, byKey('new-wizard')) || focusFirstMode();
  const busy = () => s.saving || s.launching;
  const focusStageTitle = () => wizard.querySelector<HTMLElement>('#pandaos-stage-title')?.focus({ preventScroll: true });
  function syncLive(): void {
    const before = s.prevLive, now = s.modeChosen ? liveContext(view(), s.draft) : undefined;
    const news = before && now ? liveAnnouncements(s.draft, before, now) : [];
    s.prevLive = now;
    if (news.length) announce(news.join('. '));
  }
  /** Inside the 500ms double-click guard a pointer click on Start anyway / Remove setup is ignored: the button says so
   * (`aria-disabled` and `is-arming`) until one timer re-arms it. Re-applied after every paint (pandaos-settings.ts). */
  let armTimer = 0;
  function syncArming(): void {
    const now = Date.now();
    const guards = [
      ['launch-confirm', s.confirmLaunch, s.confirmLaunchAt], ['remove-confirm', Boolean(s.confirmRemove), s.confirmRemoveAt],
    ] as const;
    for (const [action, open, at] of guards) {
      const arming = open && now - at < DOUBLE_CLICK_MS;
      for (const button of root.querySelectorAll<HTMLElement>(`[data-action="${action}"]`)) {
        if (arming) button.setAttribute('aria-disabled', 'true');
        else if (button.classList.contains(ARMING_CLASS)) button.removeAttribute('aria-disabled');
        button.classList.toggle(ARMING_CLASS, arming);
      }
    }
  }
  /** Starts (or restarts, on re-open) the one re-arm timer; cancel and dispose clear it. */
  function scheduleArming(): void {
    window.clearTimeout(armTimer);
    syncArming();
    armTimer = window.setTimeout(() => { armTimer = 0; if (!s.disposed) syncArming(); }, DOUBLE_CLICK_MS);
  }
  const stopArming = () => { window.clearTimeout(armTimer); armTimer = 0; syncArming(); };
  /** Any harness, approval or draft change drops a pending "start anyway?" launch check. */
  const clearLaunchConfirm = () => { s.confirmLaunch = false; s.confirmLaunchTarget = null; };
  function clearConfirmations(): void {
    clearLaunchConfirm();
    s.confirmRemove = ''; s.pendingDiscard = null;
    s.confirmBoatReplaceUrl = null; s.confirmBoatDisconnect = false;
  }
  function clearBoatProbe(): void {
    s.boatProbeSeq++;
    s.boatProbe = { running: false };
  }
  /** Connect or Disconnect bumps this, so a `refreshBoat` reply that started before them never lands. */
  let boatSeq = 0;
  function clearSshProbe(): void {
    s.sshProbeSeq++;
    s.sshProbe = { running: false };
  }
  /** True while the open "start anyway?" check still matches the harness and mode Launch would use now. */
  const launchConfirmCurrent = () => {
    const want = s.confirmLaunchTarget, { chosen, mode } = launchState(view());
    return Boolean(want && chosen && want.provider === chosen && want.mode === mode);
  };
  /** Closes a stale "start anyway?" check (the harness list changed under it) and says why; focus returns to Launch. */
  function dropStaleLaunchConfirm(): boolean {
    if (!s.confirmLaunch || launchConfirmCurrent()) return false;
    clearLaunchConfirm(); s.wizardError = LAUNCH_TARGET_CHANGED; renderNow();
    if (focusDetached()) focusIn(wizard, byKey('launch')); announce(LAUNCH_TARGET_CHANGED);
    return true;
  }
  function failValidation(saving = false): void {
    const { errors } = validation(), only = accessOnly(errors);
    if (s.step !== 1) navSeq++;
    s.showErrors = true; s.step = 1;
    s.wizardError = only ? '' : saving ? 'Fix the highlighted fields before saving.' : invalidMessageFor(errors);
    renderNow();
    if (only) announce(errors.access);
    focusFirstInvalid();
  }
  function goStep(index: number, focus = true, keepError = false): void {
    s.lastModeClick = null; clearLaunchConfirm();
    if (!unlocked(view(), index)) {
      if (s.modeChosen) { if (index > 1) failValidation(); return; }
      // Locked steps explain themselves instead of doing nothing.
      if (s.step !== 0) navSeq++;
      s.lockedHint = true; s.step = 0; renderNow(); announce(LOCKED_HINT);
      scrollInPane(wizard); focusFirstMode();
      return;
    }
    if (!keepError) s.wizardError = '';
    if (index === 2) s.walkthroughVisited = true;
    const moved = index !== s.step;
    if (moved) navSeq++;
    s.step = index; renderNow(!moved || !focus);
    if (focus) { focusStageTitle(); scrollInPane(wizard, moved ? 'start' : 'nearest'); }
  }
  function next(): void {
    if (s.saving) return;
    // Step 1's Continue stays focusable (aria-disabled) until a setup type is picked: it explains and moves to the cards.
    if (s.step === 0 && !s.modeChosen) { goStep(1); return; }
    if (s.step === 1 && !validation().valid) { failValidation(); return; }
    void advance(Math.min(s.step + 1, STEPS.length - 1));
  }
  const back = () => goStep(Math.max(0, s.step - 1));
  async function advance(index: number): Promise<void> {
    if (s.step <= 1 && index >= 2 && unlocked(view(), index) && unsaved(editView())) {
      if (s.saving) return;
      const seq = navSeq, draft = s.draft;
      const snapshot = { ...draft, agentClis: [...draft.agentClis], checkedSteps: [...draft.checkedSteps] };
      const saved = await save(true, snapshot);
      if (s.disposed || navSeq !== seq) return;
      if (saved && unsaved(editView())) { announce('Configuration changed while saving. Continue to save the latest changes.'); return; }
      if (!saved && s.draft !== draft) return;
      if (saved) announce(`Saved ${targetTitle(saved)}`);
      const active = document.activeElement;
      const focusStep = active === null || active === document.body || wizard.contains(active);
      goStep(index, focusStep, !saved);
      if (!focusStep) announce(`Step ${index + 1} of ${STEPS.length}. ${STEPS[index].label}`);
      return;
    }
    goStep(index);
  }
  function openWizard(target?: PandaOsTargetInput, at = 0): void {
    navSeq++;
    clearConfirmations(); clearBoatProbe(); clearSshProbe();
    if (!target || target.id !== s.draft.id) s.boatKey = '';
    const queued = target?.id ? checklistWrites.get(target.id) : undefined;
    s.draft = target ? normalizeTarget({ ...target, checkedSteps: queued?.steps ?? target.checkedSteps }) : defaultTarget();
    s.draftVersion++;
    s.touched = new Set();
    Object.assign(s, {
      modeChosen: Boolean(target), showErrors: false, wizardError: '', lastModeClick: null,
      sshProbe: { running: false }, sshHostProbeMissing: false, boatError: '', boatUrlErr: '', boatKeyErr: '',
      // Approvals never carry over to another target: every setup starts at Ask first.
      launchMode: 'ask', sshPortRaw: String(s.draft.sshPort), boatInlineUrl: undefined, walkthroughVisited: false, activePhase: 0,
      confirmBoatDisconnect: false, confirmBoatReplaceUrl: null, pendingDiscard: null, showAllHarnesses: false,
      lockedHint: false, deferredBlur: '', confirmLaunch: false, confirmLaunchTarget: null, stashable: true,
    } satisfies Partial<PandaOsState>);
    s.prevLive = target ? liveContext(view(), s.draft) : undefined; s.step = target ? at : 0; renderNow();
    scrollInPane(wizard, 'start');
    focusStageTitle();
  }
  function newWizard(fresh: boolean, backKey: string): void {
    if (busy()) return;
    if (!fresh) { openWizard(s.draft, 1); return; }
    if (hasEdits(editView())) { askDiscard({ kind: 'fresh', back: backKey }); return; }
    if (!s.draft.id && s.step === 0) { s.pendingDiscard = null; scrollInPane(wizard, 'start'); focusFirstMode(); return; }
    openWizard(); focusFirstMode();
  }
  function askDiscard(action: PendingDiscard): void {
    clearConfirmations(); s.pendingDiscard = action; renderNow();
    if (action.kind === 'fresh') scrollInPane(hero);
    focusIn(action.kind === 'fresh' ? hero : fleet, byKey('discard-cancel'));
    announce(discardQuestion(view(), action));
  }
  function runDiscard(action: PendingDiscard): void {
    if (busy()) return;
    s.pendingDiscard = null;
    const saved = action.kind === 'fresh' ? undefined : savedTargetOf(view(), action.id);
    if (action.kind === 'fresh') { openWizard(); focusFirstMode(); }
    else if (!saved) { s.fleetError = 'That saved setup no longer exists.'; renderNow(); }
    else if (action.kind === 'open') openWizard(saved, 1);
    else { openWizard(saved, 0); s.modeChosen = true; goStep(validation().valid ? 3 : 1); }
  }
  function cancelDiscard(): void {
    const backKey = s.pendingDiscard?.back || 'new-wizard';
    s.pendingDiscard = null; renderNow();
    focusIn(root, byKey(backKey));
  }
  function openSaved(kind: 'open' | 'launch', saved: PandaOsTarget, backKey: string): void {
    if (busy()) return;
    const pending: PendingDiscard = { kind, id: saved.id, back: backKey };
    if (hasEdits(editView())) askDiscard(pending); else runDiscard(pending);
  }
  function setMode(mode: PandaOsMode): void {
    const { draft } = s, fresh = defaultTarget(mode), wasBoat = draft.mode === 'boat-server';
    // A new setup type starts at Ask first again, and swaps the SSH user only while it is the old type's default.
    if (!s.modeChosen || draft.mode !== mode) {
      s.launchMode = 'ask';
      s.boatInlineUrl = undefined;
      clearBoatProbe(); clearSshProbe(); s.sshHostProbeMissing = false; clearConfirmations();
    }
    const sshUser = draft.sshUser === defaultTarget(draft.mode).sshUser ? fresh.sshUser : draft.sshUser;
    s.draft = {
      ...draft, mode, sshUser, profile: s.modeChosen && draft.mode === mode ? draft.profile : fresh.profile,
      pandaConnect: mode === 'boat-server' ? false : wasBoat ? true : draft.pandaConnect,
      agentClis: mode === 'boat-server' ? [] : wasBoat ? fresh.agentClis : draft.agentClis,
    };
    s.modeChosen = true; s.lockedHint = false; clearLaunchConfirm(); syncLive(); renderNow();
  }
  /** Double-clicking a mode card (`clicks` is the click event's `detail`) picks it and moves on to Configure. */
  function pickMode(mode: PandaOsMode, clicks: number): void {
    const now = Date.now(), last = s.lastModeClick;
    const repeat = clicks > 0 && last?.mode === mode && now - last.at < DOUBLE_CLICK_MS;
    s.lastModeClick = clicks > 0 ? { mode, at: now } : null;
    setMode(mode);
    if (s.step === 0 && (clicks >= 2 || repeat)) goStep(1);
  }
  /** Phase pills focus the heading. The narrow select keeps focus so users can arrow through options. */
  function jumpToPhase(phaseId: string | number, focusHeading = true): void {
    const index = Number(phaseId);
    const heading = Number.isInteger(index) ? wizard.querySelector<HTMLElement>(`#pandaos-phase-${index}`) : null;
    if (!heading) return;
    markPhase(index);
    scrollInPane(heading, 'start');
    if (focusHeading) heading.focus({ preventScroll: true });
  }
  /* ---------- Draft choices ---------- */
  const setProfile = (profile: PandaOsTargetInput['profile']) => { s.draft = { ...s.draft, profile }; clearLaunchConfirm(); render(); };
  function toggleCli(id: PandaOsTargetInput['agentClis'][number]): void {
    const { agentClis } = s.draft, on = !agentClis.includes(id);
    clearLaunchConfirm();
    s.draft = { ...s.draft, agentClis: AGENT_CLIS.map(cli => cli.id).filter(cli => cli === id ? on : agentClis.includes(cli)) };
    render();
  }
  const setSegment = (seg: string, value: string) => {
    if (seg === 'installMethod') s.sshHostProbeMissing = false;
    if (seg === 'os') s.os = value as PandaOsHostOs; else { s.draft = { ...s.draft, [seg]: value }; clearLaunchConfirm(); }
    render();
  };
  /** Picking a harness settles the approval mode it supports, so Launch never uses one it lacks. */
  const pickHarness = (id: ProviderId) => {
    s.harness = id; s.launchMode = launchState(view()).mode; clearLaunchConfirm(); render();
  };
  const setLaunchMode = (mode: LaunchMode) => { s.launchMode = mode; clearLaunchConfirm(); render(); };
  const toggleHarnesses = () => { s.showAllHarnesses = !s.showAllHarnesses; render(); };
  function toggleWrap(id: string): void {
    const on = !s.wrappedCode.has(id);
    s.wrappedCode = on ? withKeys(s.wrappedCode, id) : new Set([...s.wrappedCode].filter(item => item !== id));
    renderNow(); announce(on ? 'Long lines wrap' : 'Long lines scroll');
  }
  function toggleAccess(key: AccessKey, checked: boolean): void {
    const { draft } = s;
    // Pairs PandaOS runs one of: T3 Code Connect or Direct T3 Code, and PandaCode Connect (GitHub) or the server's own
    // relay (`relay = "self"`). Turning one on turns the other off.
    const partner = ACCESS_PARTNERS[key];
    const switchedOff = checked && draft[partner.key] ? partner : undefined;
    s.draft = { ...draft, [key]: checked, ...(checked ? { [partner.key]: false } : {}) }; s.touched = withKeys(s.touched, 'access'); clearLaunchConfirm();
    if (s.wizardError && validation().valid) s.wizardError = '';
    renderNow();
    if (switchedOff) announce(`${switchedOff.title} turned off: ${switchedOff.why}`);
  }

  async function save(quiet = false, snapshot: PandaOsTargetInput = s.draft): Promise<PandaOsTarget | undefined> {
    if (s.saving) return undefined;
    if (!validateTarget(snapshot).valid) { failValidation(true); return undefined; }
    const target = { ...snapshot, checkedSteps: prunedSteps(snapshot) };
    // A draft replaced while the save is in flight (another setup opened) never receives this save's id.
    const version = s.draftVersion, draft = s.draft, retryProgress = s.wizardError.startsWith('Couldn’t save progress:');
    s.saving = true;
    if (s.step !== 2) s.wizardError = '';
    renderNow();
    try {
      await Promise.all([...checklistWrites.values()].map(write => write.done));
      const result = await host.call<{ snapshot: PandaOsWireSnapshot; saved: PandaOsWireTarget }>(
        'pandaos_save_target', { target: toWire(target) });
      if (s.disposed) return undefined;
      const saved = fromWire(result.saved);
      s.snapshot = fromWireSnapshot(result.snapshot); s.loadError = '';
      if (s.draftVersion === version) {
        s.wizardError = '';
        const queued = checklistWrites.get(saved.id);
        s.draft = { ...s.draft, id: saved.id, checkedSteps: queued?.steps ?? (s.draft === draft ? saved.checkedSteps : s.draft.checkedSteps) };
      }
      if (!quiet) { host.notify(`Saved ${targetTitle(saved)}`); announce('Configuration saved'); }
      return saved;
    } catch (error) {
      if (!s.disposed && s.draftVersion === version) s.wizardError = `Couldn’t save${retryProgress ? ' progress' : ''}: ${wizardFailureText(error)}`;
      return undefined;
    } finally {
      const retryFocused = document.activeElement?.matches(byKey('retry-save'));
      s.saving = false;
      for (const [id, entry] of checklistWrites) flushChecks(id, entry);
      render();
      if (!s.disposed && retryFocused && !s.wizardError) focusStageTitle();
    }
  }
  async function bindDevice(id: string): Promise<void> {
    const current = view(), { draft } = current, version = s.draftVersion;
    if (busy() || s.step !== 2 || !draft.pandaConnect || !s.remote?.signedIn || matchedDevice(current, draft)) return;
    if (!id || id !== trimRemoteDeviceId(id) || remoteDeviceIdError(id) || !candidateDevices(current, draft).some(device => device.id === id)) return;
    const saved = await save(true, { ...draft, remoteDeviceId: id });
    if (!saved || s.draftVersion !== version || !sameName(s.draft.deviceName, draft.deviceName) || s.draft.mode !== draft.mode) return;
    s.draft = { ...s.draft, remoteDeviceId: saved.remoteDeviceId };
    syncLive(); render();
    if (s.step === 2 && focusDetached()) {
      const copy = wizard.querySelector<HTMLElement>(byKey('copy-panda-connect-verify'));
      copy?.focus({ preventScroll: true }); scrollInPane(copy);
    }
    announce(`Confirmed ${targetTitle(saved)}`);
  }
  function restoreLaunchFocus(autoSend: boolean): void {
    if (!s.disposed && focusDetached()) {
      focusIn(wizard, autoSend ? 'button[data-action="launch"]' : 'button[data-action="review-in-chat"]')
        || focusIn(wizard, '[data-action="dismiss-wizard-error"]');
    }
  }
  async function launch(autoSend: boolean, confirmed = false): Promise<void> {
    if (s.launching) return;
    if (confirmed && dropStaleLaunchConfirm()) return;
    const { chosen: provider, mode, blocked } = launchState(view());
    if (isOsInstall(s.draft.mode) && (mode !== 'ask' || !isPromptingStandardHarness(provider))) {
      clearLaunchConfirm(); s.wizardError = OS_INSTALL_HARNESS_REQUIRED; render(); restoreLaunchFocus(autoSend); return;
    }
    if (!provider) return;
    if (!validation().valid) { failValidation(); return; }
    if (blocked) { clearLaunchConfirm(); s.wizardError = NO_SAFE_MODE; render(); restoreLaunchFocus(autoSend); return; }
    if (autoSend && !confirmed && riskyAutoSend(view())) {
      clearConfirmations();
      s.confirmLaunch = true; s.confirmLaunchAt = Date.now(); s.confirmLaunchTarget = { provider, mode }; renderNow();
      scheduleArming();
      scrollInPane(wizard.querySelector('.pandaos-confirm--danger'));
      focusIn(wizard, byKey('launch-confirm-cancel')); announce(launchConfirmQuestion(view()));
      return;
    }
    const draft: PandaOsTargetInput = Object.freeze({
      ...s.draft, agentClis: [...s.draft.agentClis], checkedSteps: [...s.draft.checkedSteps],
    });
    clearLaunchConfirm(); s.launching = true; render();
    restoreLaunchFocus(autoSend);
    const saved = await save(true, draft);
    if (!saved || s.disposed) {
      s.launching = false; render();
      restoreLaunchFocus(autoSend);
      return;
    }
    const { title, prompt } = buildInstallAgentPrompt({ ...draft, id: saved.id });
    const model = provider === host.defaultProvider() ? host.defaultModel() : undefined;
    try {
      const installGuard = isOsInstall(draft.mode) ? { host: draft.sshHost.trim() || targetTitle(draft), operation: draft.mode } : undefined;
      await host.launchAgent({ title, prompt, provider, model, mode, autoSend, installGuard });
    } catch (error) {
      if (s.disposed) return;
      s.wizardError = `Couldn’t start the agent: ${wizardFailureText(error)}`;
    }
    if (!s.disposed) { s.launching = false; render(); restoreLaunchFocus(autoSend); }
  }
  function toggleCheck(id: string, on: boolean): void {
    const steps = new Set(s.draft.checkedSteps);
    if (on) steps.add(id); else steps.delete(id);
    const checkedSteps = prunedSteps(s.draft, [...steps]);
    s.draft = { ...s.draft, checkedSteps };
    render();
    const targetId = s.draft.id;
    if (!targetId) return;
    const entry = checklistWrites.get(targetId) ?? { steps: checkedSteps, pending: true };
    entry.steps = checkedSteps;
    entry.pending = true;
    checklistWrites.set(targetId, entry);
    flushChecks(targetId, entry);
  }
  function flushChecks(id: string, entry: ChecklistWrite): void {
    if (s.saving || entry.done || !entry.pending) return;
    entry.done = Promise.resolve().then(async () => {
      while (!s.saving && entry.pending) {
        entry.pending = false;
        const saved = savedTargetOf(view(), id);
        if (!saved || !validateTarget(saved).valid) break;
        try {
          const target = toWire({ ...saved, checkedSteps: prunedSteps(saved, entry.steps) });
          const result = await host.call<{ saved: PandaOsWireTarget }>('pandaos_save_target', { target });
          const updated = fromWire(result.saved);
          if (s.snapshot) s.snapshot.targets = s.snapshot.targets.map(row => row.id === id && row.updatedAt <= updated.updatedAt ? updated : row);
          if (!entry.pending && s.draft.id === id && s.wizardError.startsWith('Couldn’t save progress:')) s.wizardError = '';
        } catch (error) {
          if (!entry.pending && s.draft.id === id) s.wizardError = `Couldn’t save progress: ${errorText(error)}`;
        }
        if (!s.disposed) render();
      }
      entry.done = undefined;
      if (!entry.pending) checklistWrites.delete(id);
    });
  }
  function confirmLaunch(clicks: number): void {
    if (s.confirmLaunch && armed(s.confirmLaunchAt, clicks)) void launch(true, true);
  }
  const cancelLaunch = () => { clearLaunchConfirm(); renderNow(); stopArming(); focusIn(wizard, byKey('launch')); };
  function askRemove(saved: PandaOsTarget): void {
    clearConfirmations(); s.confirmRemove = saved.id; s.confirmRemoveAt = Date.now(); renderNow(); scheduleArming();
    focusIn(fleet, byKey(`remove-cancel-${saved.id}`)); announce(`Remove ${targetTitle(saved)}?`);
  }
  const cancelRemove = () => {
    const id = s.confirmRemove; s.confirmRemove = ''; render(); stopArming(); focusIn(fleet, byKey(`remove-${id}`));
  };
  async function removeTarget(id: string, clicks = 0): Promise<void> {
    if (s.confirmRemove !== id || !armed(s.confirmRemoveAt, clicks)) return;
    const selector = `[data-target="${CSS.escape(id)}"]`;
    const ownsFocus = () => focusDetached() || fleet.querySelector(selector)?.contains(document.activeElement);
    const at = s.snapshot?.targets.findIndex(item => item.id === id) ?? -1;
    let targets: PandaOsTarget[];
    try {
      s.snapshot = fromWireSnapshot(await host.call<PandaOsWireSnapshot>('pandaos_delete_target', { id }));
      targets = s.snapshot.targets;
      if (s.confirmRemove === id) s.confirmRemove = '';
      if (s.draft.id === id) { s.draft = { ...s.draft, id: undefined }; s.stashable = false; }
      announce('Setup removed');
    } catch (error) {
      if (s.disposed) return;
      const restoreFocus = ownsFocus();
      s.removeErrors.set(id, `Couldn’t remove: ${errorText(error)}`); render();
      if (restoreFocus && s.confirmRemove === id) focusIn(fleet, byKey(`remove-cancel-${id}`));
      return;
    }
    const restoreFocus = ownsFocus();
    s.removeErrors.delete(id);
    render();
    if (s.disposed || !restoreFocus) return;
    const neighbour = targets[at] ?? targets[at - 1];
    const opened = neighbour && focusIn(fleet, `[data-target="${CSS.escape(neighbour.id)}"] [data-action="open-target"]`);
    if (!opened) focusStart();
  }
  async function probe(kind: 'ssh' | 'boat'): Promise<void> {
    const keys = kind === 'ssh' ? ['sshHost', 'sshPort'] : ['boatApiUrl'];
    s.touched = withKeys(s.touched, ...keys);
    if (kind === 'ssh' && !s.draft.sshHost.trim()) {
      clearSshProbe(); s.sshHostProbeMissing = true; renderNow();
      const field = wizard.querySelector<HTMLElement>('#pandaos-ssh-host');
      field?.focus({ preventScroll: true }); scrollInPane(field); return;
    }
    const { errors } = validation();
    const bad = keys.find(key => errors[key]);
    if (bad) {
      renderNow();
      focusIn(wizard, bad === 'sshPort' ? '#pandaos-ssh-port' : bad === 'sshHost' ? '#pandaos-ssh-host' : '#pandaos-boat-url');
      return;
    }
    const seq = kind === 'boat' ? ++s.boatProbeSeq : ++s.sshProbeSeq;
    const current = () => seq === (kind === 'boat' ? s.boatProbeSeq : s.sshProbeSeq);
    let result: Probe<PandaOsSshProbe & PandaOsBoatProbe> = { running: true };
    const set = (next: typeof result) => { if (kind === 'ssh') s.sshProbe = next; else s.boatProbe = next; };
    set(result); render();
    try {
      const answer = kind === 'ssh'
        ? await host.call<PandaOsSshProbe & PandaOsBoatProbe>('pandaos_probe_ssh', { host: s.draft.sshHost.trim(), port: s.draft.sshPort })
        : await host.call<PandaOsSshProbe & PandaOsBoatProbe>('pandaos_probe_boat', { apiUrl: s.draft.boatApiUrl.trim() });
      result = { running: false, result: answer };
    } catch (error) { result = { running: false, error: errorText(error) }; }
    // A superseded reply (the host, port or URL changed while it ran) never lands.
    if (s.disposed || !current()) return;
    set(result);
    const [ok, warn, fail] = kind === 'ssh' ? ['SSH is reachable', 'SSH warning', 'SSH check failed']
      : ['boat server is healthy', 'boat health warning', 'boat health check failed'];
    const answer = result.result;
    announce(answer?.reachable ? (answer.error ? `${warn}: ${answer.error}` : ok) : `${fail}: ${answer?.error ?? result.error ?? ''}`);
    render();
  }
  /** Field problems go to the URL or key input they belong to (aria-invalid + describedby), announced once. */
  function boatFieldError(kind: 'url' | 'key', message: string, selector: string): void {
    if (kind === 'url') s.boatUrlErr = message; else s.boatKeyErr = message;
    s.boatError = ''; renderNow(); focusIn(wizard, selector); announce(message);
  }
  /** Only return focus to the form if the user is still on the same step and has not moved elsewhere. */
  function finishBoatAction(step: number, selector: string): void {
    const active = document.activeElement;
    const form = wizard.querySelector('.pandaos-boat-form');
    const busyButton = active?.matches('button[data-action^="boat-"][aria-busy="true"]');
    const restore = step === s.step && form && (active === document.body || (busyButton && form.contains(active)));
    s.boatBusy = false;
    if (restore) {
      renderNow();
      focusIn(wizard, `.pandaos-boat-form ${selector}`);
    } else render();
  }
  /** `confirmedUrl` is the exact URL the user agreed to replace the current connection with. */
  async function connectBoat(confirmedUrl: string | null = null): Promise<void> {
    const boatMode = s.draft.mode === 'boat-server';
    const urlId = wizard.querySelector('#pandaos-boat-url') ? '#pandaos-boat-url' : '#pandaos-boat-url-inline';
    if (boatMode) s.touched = withKeys(s.touched, 'boatApiUrl');
    s.boatKey = wizard.querySelector<HTMLInputElement>('#pandaos-boat-key')?.value.trim() ?? s.boatKey.trim();
    const url = (confirmedUrl ?? connectUrl(view())).trim(), modeError = boatMode ? validation().errors.boatApiUrl : undefined;
    if (modeError) { renderNow(); focusIn(wizard, urlId); announce(modeError); return; }
    const urlError = url ? boatConnectError(url) : 'Enter the boat API URL.';
    if (urlError) { boatFieldError('url', urlError, urlId); return; }
    if (!s.boatKey) { boatFieldError('key', KEY_MISSING, '#pandaos-boat-key'); return; }
    if (confirmedUrl === null && boatConnected(view()) && !boatMatchesUrl(view(), url)) {
      clearConfirmations();
      s.confirmBoatReplaceUrl = url; renderNow(); focusIn(wizard, byKey('boat-replace-cancel'));
      announce(replaceQuestion(boatEndpointOf(view(), url), boatEndpointLabel(url, s.boat?.apiUrl) || hostOf(url)));
      return;
    }
    const step = s.step;
    boatSeq++;
    Object.assign(s, { confirmBoatReplaceUrl: null, boatBusy: true, boatError: '', boatUrlErr: '', boatKeyErr: '' });
    renderNow();
    if (confirmedUrl !== null) focusIn(wizard, byKey('boat-connect'));
    try {
      const options = { provider: 'boat', key: s.boatKey, options: { apiUrl: url } };
      const connections = await host.call<BoatConnection[]>('cloud_connect', options);
      const found = connections.find(item => item.provider === 'boat');
      // Builds that do not report apiUrl yet: the URL just connected is the one in use.
      s.boat = found && found.connected && found.apiUrl == null ? { ...found, apiUrl: url } : found; s.boatKey = '';
      host.notify('boat server connected'); announce('boat server connected'); syncLive();
      finishBoatAction(step, 'button[data-action="boat-disconnect"]'); return;
    } catch (error) { s.boatError = errorText(error); announce(`Couldn’t connect boat: ${s.boatError}`); }
    s.boatBusy = false; render();
  }
  const confirmBoatReplace = () => connectBoat(s.confirmBoatReplaceUrl);
  const cancelBoatReplace = () => { s.confirmBoatReplaceUrl = null; renderNow(); focusIn(wizard, byKey('boat-connect')); };
  const cancelBoatDisconnect = () => { s.confirmBoatDisconnect = false; renderNow(); focusIn(wizard, byKey('boat-disconnect')); };
  function askBoatDisconnect(): void {
    clearConfirmations();
    s.confirmBoatDisconnect = true; renderNow(); focusIn(wizard, byKey('boat-disconnect-cancel')); announce(DISCONNECT_QUESTION);
  }
  async function disconnectBoat(): Promise<void> {
    const step = s.step;
    boatSeq++;
    s.boatBusy = true; s.boatError = ''; renderNow();
    try {
      const boat = (await host.call<BoatConnection[]>('cloud_disconnect', { provider: 'boat' })).find(item => item.provider === 'boat');
      s.boat = boat; s.confirmBoatDisconnect = false; syncLive();
      // The returned list is the truth: a boat still connected keeps its connected state and says so.
      if (boat?.connected) {
        s.boatError = STILL_CONNECTED; announce(`Couldn’t disconnect boat: ${STILL_CONNECTED}`);
        finishBoatAction(step, 'button[data-action="boat-disconnect"]'); return;
      }
      announce('Disconnected from boat');
      finishBoatAction(step, '#pandaos-boat-key'); return;
    } catch (error) { s.boatError = errorText(error); announce(`Couldn’t disconnect boat: ${s.boatError}`); }
    s.boatBusy = false; render();
  }
  /** Refreshes the global boat connection between connect and disconnect actions. */
  async function refreshBoat(): Promise<void> {
    if (s.disposed || s.boatBusy) return;
    const seq = ++boatSeq;
    let connections: BoatConnection[];
    try { connections = await host.call<BoatConnection[]>('cloud_connections'); } catch { return; }
    if (s.disposed || s.boatBusy || seq !== boatSeq) return;
    const boat = connections.find(item => item.provider === 'boat');
    if (JSON.stringify(boat ?? null) === JSON.stringify(s.boat ?? null)) return;
    // A question about the old connection (Replace it, Disconnect it) no longer applies.
    s.boat = boat; s.confirmBoatReplaceUrl = null; s.confirmBoatDisconnect = false; s.boatError = '';
    syncLive(); render();
  }

  async function startSignIn(origin: 'hero' | 'guide'): Promise<void> {
    if (s.signingIn) return;
    s.signingIn = true; s.signInError = ''; s.openUrlFailed = false; s.signInOrigin = origin;
    const mine = ++s.attempt;
    render();
    try {
      const started = await host.call<RemoteSignIn>('remote_sign_in_start');
      if (mine !== s.attempt || s.disposed) return;
      const focusCode = canFocusSignIn();
      s.signIn = started; render();
      if (focusCode) focusIn(root, byKey('copy-code'));
      else announce('GitHub sign-in code is ready');
      void openDeviceUrl(mine);
      const status = await host.call<RemoteStatus>('remote_sign_in_finish');
      if (mine !== s.attempt || s.disposed) return;
      s.remote = status; s.signIn = undefined; s.signingIn = false;
      await loadDevices(); announce('Signed in to PandaCode Connect'); syncLive(); focusAfterSignIn(true);
      return;
    } catch (error) {
      if (mine !== s.attempt || s.disposed) return;
      s.signIn = undefined; s.signingIn = false; s.signInError = errorText(error);
    }
    render();
  }
  async function openDeviceUrl(mine = s.attempt): Promise<void> {
    const url = s.signIn?.verificationUri;
    if (!url) return;
    try {
      await host.openUrl(url);
      if (mine === s.attempt && s.openUrlFailed) { s.openUrlFailed = false; render(); }
    } catch {
      if (s.disposed || mine !== s.attempt || !s.signIn) return;
      s.openUrlFailed = true; render(); announce(`Couldn’t open the browser automatically. Open ${url} and enter the code.`);
    }
  }
  function cancelSignIn(): void {
    s.attempt++; s.signIn = undefined; s.signingIn = false; s.signInError = ''; s.openUrlFailed = false; render();
    focusIn(root, s.signInOrigin === 'guide' && s.step === 2 ? byKey('guide-sign-in') : byKey('hero-sign-in'));
    void host.call('remote_sign_in_cancel').catch(error => { s.signInError = errorText(error); render(); });
  }
  function onRemoteStatus(status: RemoteStatus): void {
    if (s.signingIn && !status.signedIn) return;
    const fromFlow = s.signingIn || Boolean(s.signIn);
    s.remote = status;
    if (status.signedIn) { s.signIn = undefined; s.signingIn = false; }
    void loadDevices().then(() => { syncLive(); focusAfterSignIn(fromFlow); });
  }
  const onPresence = (next: unknown) => {
    if (Array.isArray(next)) { s.devices = next as RemoteDevice[]; syncLive(); render(); }
  };
  /* ---------- Clipboard ---------- */
  /** A code block's Copy (`__prompt` is the setup agent prompt). */
  function copy(id: string, button: HTMLButtonElement): Promise<void> {
    const prompt = id === '__prompt';
    const text = prompt ? buildInstallAgentPrompt(s.draft).prompt
      : buildSetupCommands(s.draft, s.os).find(block => block.id === id)?.command ?? '';
    return copyText(text, button, id, prompt ? 'Copy prompt' : 'Copy', 'Copied to the clipboard');
  }
  const copyCode = async (button: HTMLButtonElement) => {
    if (s.signIn) await copyText(s.signIn.userCode, button, '__code', 'Copy code', 'Code copied');
  };
  /* ---------- Loading ---------- */
  async function loadDevices(): Promise<void> {
    try { s.devices = s.remote?.signedIn ? await host.call<RemoteDevice[]>('remote_devices') : []; } catch { s.devices = []; }
  }
  /** Retry hands off focus only if the user is still on Retry or the focused element is gone. */
  async function load(user = false): Promise<void> {
    if (s.loading) return;
    s.loading = true; render();
    const startingBoatSeq = boatSeq;
    if (checklistWrites.size) await Promise.all([...checklistWrites.values()].map(write => write.done));
    if (s.disposed) return;
    const [targets, status, connections] = await Promise.allSettled([
      host.call<PandaOsWireSnapshot>('pandaos_load'), host.call<RemoteStatus>('remote_status'),
      host.call<BoatConnection[]>('cloud_connections')]);
    if (s.disposed) return;
    if (targets.status === 'fulfilled') { s.snapshot = fromWireSnapshot(targets.value); s.loadError = ''; }
    else s.loadError = errorText(targets.reason);
    if (status.status === 'fulfilled') { s.remote = status.value; await loadDevices(); }
    if (connections.status === 'fulfilled' && startingBoatSeq === boatSeq && !s.boatBusy) {
      s.boat = connections.value.find(item => item.provider === 'boat');
    }
    s.loading = false;
    if (s.disposed) return;
    const restoreFocus = user && (focusDetached() || document.activeElement?.matches(byKey('reload')));
    syncLive(); render();
    if (!user) return;
    if (restoreFocus) {
      if (s.loadError) focusIn(fleet, byKey('reload'));
      else if (!focusIn(fleet, '[data-action="open-target"]') && !focusIn(root, '[data-action="manage-remote"]')) focusStart();
    }
    announce(s.loadError ? `Couldn’t load saved setups: ${s.loadError}` : 'PandaOS setups loaded');
  }
  /** Escape: closes whichever inline question is open (focus returns to the button that asked); false when none is. */
  function cancelOpenConfirm(): boolean {
    const group = document.activeElement?.closest('.pandaos [role="group"].pandaos-layer:not([inert])');
    const cancel = group?.querySelector<HTMLButtonElement>(
      '[data-action="discard-cancel"], [data-action="remove-cancel"], [data-action="launch-confirm-cancel"], '
      + '[data-action="boat-replace-cancel"], [data-action="boat-disconnect-cancel"]');
    if (cancel && root.contains(cancel)) { cancel.click(); return true; }
    if (s.pendingDiscard) cancelDiscard();
    else if (s.confirmRemove) cancelRemove();
    else if (s.confirmLaunch) cancelLaunch();
    else if (s.confirmBoatReplaceUrl !== null) cancelBoatReplace();
    else if (s.confirmBoatDisconnect) cancelBoatDisconnect();
    else return false;
    return true;
  }
  /** Stops in-flight sign-in attempts and pending saves from landing after the page is gone; keeps unsaved edits. */
  const dispose = () => { stashDraft(s, view()); s.disposed = true; s.attempt++; window.clearTimeout(armTimer); armTimer = 0; };
  return {
    view, validation, goStep, next, back, advance, openWizard, newWizard, askDiscard, runDiscard, cancelDiscard, openSaved,
    setMode, pickMode, jumpToPhase, setProfile, toggleCli, setSegment, pickHarness, setLaunchMode,
    toggleHarnesses, toggleWrap, toggleAccess, save, launch, confirmLaunch, cancelLaunch, clearLaunchConfirm, dropStaleLaunchConfirm,
    toggleCheck, bindDevice,
    askRemove, cancelRemove, removeTarget,
    clearBoatProbe, clearSshProbe, refreshBoat, probeSsh: () => probe('ssh'), probeBoat: () => probe('boat'), connectBoat, confirmBoatReplace, cancelBoatReplace,
    askBoatDisconnect, cancelBoatDisconnect, disconnectBoat, startSignIn, openDeviceUrl, cancelSignIn, onRemoteStatus,
    onPresence, copy, copyCode, load, loadDevices, cancelOpenConfirm, syncArming, dispose,
  };
}
