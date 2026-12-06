import type { AgentSource } from './action-dock';
import type { TeamSnapshot } from './architect-types';
import type { BtwPanel } from './btw-panel';
import type { GoalState } from './command-center';
import { OPEN_BOARD_EVENT } from './design-board-owner';
import type { InspectorTabs, InspectorView } from './inspector-tabs';
import type { SkyController } from './sky-window';
import type { TerminalPanel } from './terminal-panel';
import type { Message, MessagePage, Session } from './types';

type CallFn = typeof import('./bridge').call;

/** Loads a feature module once, on first use, so it stays out of the startup chunk; a failed load is retried next time. */
export function lazyModule<T>(load: () => Promise<T>): () => Promise<T> {
  let pending: Promise<T> | undefined;
  return () => pending ??= load().catch((error: unknown) => { pending = undefined; throw error; });
}

/** A load failure handler for optional features: logs it and answers `fallback`, as the feature does when it is off. */
export function featureUnavailable<T>(feature: string, fallback: T): (error: unknown) => T {
  return error => { console.warn(`Could not load ${feature}:`, error); return fallback; };
}

/* Machine orchestration (src/machine-orchestration.ts) starts after the first frame (boot's afterBootPaint); it draws
 * nothing before its host is set, so until then its transcript and composer hooks have nothing to do. */
export function createLazyOrchestration() {
  let orchestration: typeof import('./machine-orchestration') | undefined;
  const loadOrchestration = lazyModule(() => import('./machine-orchestration').then(module => orchestration = module));
  /** The Agents dock's Lineage source: empty until orchestration has loaded and found machine threads. */
  const lineageSource: AgentSource = {
    get present() { return orchestration?.lineageSource.present ?? false; },
    get running() { return orchestration?.lineageSource.running ?? 0; },
    get isOpen() { return orchestration?.lineageSource.isOpen ?? false; },
    open: () => orchestration?.lineageSource.open(),
    close: () => orchestration?.lineageSource.close(),
  };
  return {
    loadOrchestration,
    decorateTranscript: (): void => orchestration?.decorateTranscript(),
    syncOrchestration: (): void => orchestration?.syncOrchestration(),
    lineageSource,
  };
}

/* A thread's wake-ups (src/schedules-thread.ts): the composer's strip, the sidebar clocks and the transcript's marks.
 * Boot loads it beside the startup read (loadFirstFrameModules) and starts it after the first frame (initWakeups);
 * schedules.css stays in the shell for the composer's strip. Before it loads nothing is known to show. */
export function createLazyWakeups(report: (error: unknown) => void) {
  let wakeups: typeof import('./schedules-thread') | undefined;
  const loadWakeups = lazyModule(() => import('./schedules-thread').then(module => wakeups = module));
  return {
    loadWakeups,
    wakeStrip: (sessionId: string): string => wakeups?.wakeStrip(sessionId) ?? '<section id="wake-strip" class="wake-strip" aria-label="Wake-ups" hidden></section>',
    wakeGlyph: (sessionId: string): string => wakeups?.wakeGlyph(sessionId) ?? '',
    scheduledMark: (content: string): string => wakeups?.scheduledMark(content) ?? '',
    /** -1 until loaded, so markup cached before then (keyed on it) redraws with the marks. */
    schedulesVersion: (): number => wakeups?.schedulesVersion() ?? -1,
    openWakeComposer: (anchor: HTMLElement, sessionId?: string): void => { void loadWakeups().then(module => module.openWakeComposer(anchor, sessionId)).catch(report); },
    wakeCommand: async (...args: Parameters<typeof import('./schedules-thread').wakeCommand>): Promise<void> => (await loadWakeups()).wakeCommand(...args),
  };
}

/* Crash recovery (src/crash-recovery.ts) loads beside the startup read; its notice hooks are no-ops until it shows. */
export function createLazyCrashRecovery() {
  let crashRecoveryModule: typeof import('./crash-recovery') | undefined;
  const loadCrashRecovery = lazyModule(() => import('./crash-recovery').then(module => crashRecoveryModule = module));
  return {
    take: () => loadCrashRecovery().then(module => module.takeCrashRecovery()).catch(featureUnavailable('crash recovery', null)),
    tasksChanged: (): void => crashRecoveryModule?.tasksChanged(),
    heldBackOpened: (): void => crashRecoveryModule?.heldBackOpened(),
    show: (options: Parameters<typeof import('./crash-recovery').showCrashRecovery>[0]): void => {
      void loadCrashRecovery().then(({ showCrashRecovery }) => showCrashRecovery(options))
        .catch((error: unknown) => console.warn('Could not show the crash recovery notice:', error));
    },
  };
}

/* The terminal drawer (src/terminal-panel.ts) loads on the first terminal opened; until then nothing is open to show. */
export function createLazyTerminalPanel(drawer: HTMLElement, host: HTMLElement, report: (error: unknown) => void) {
  let loadedTerminalPanel: TerminalPanel | undefined;
  let terminalSelection: Parameters<TerminalPanel['select']> = [undefined, ''];
  const loadTerminalPanel = lazyModule(() => import('./terminal-panel').then(({ TerminalPanel: Panel }) => {
    const panel = loadedTerminalPanel ??= new Panel(drawer, host, report);
    panel.select(...terminalSelection);
    return panel;
  }));
  return {
    get open(): boolean { return loadedTerminalPanel?.open ?? false; },
    select: (...selection: Parameters<TerminalPanel['select']>): void => { terminalSelection = selection; loadedTerminalPanel?.select(...selection); },
    restoreSize: (): void => loadedTerminalPanel?.restoreSize(),
    minimize: (): void => loadedTerminalPanel?.minimize(),
    forget: (sessionIds: string[]): void => loadedTerminalPanel?.forget(sessionIds),
    toggle: async (): Promise<void> => { await (await loadTerminalPanel()).toggle(); },
    add: async (...args: Parameters<TerminalPanel['add']>): Promise<void> => { await (await loadTerminalPanel()).add(...args); },
    runCommand: async (command: string, loginProvider?: 'muse'): Promise<void> => (await loadTerminalPanel()).runCommand(command, loginProvider),
    runScript: async (requestId?: string): ReturnType<TerminalPanel['runScript']> => (await loadTerminalPanel()).runScript(requestId),
  };
}

/* Optional GitHub through the user's gh CLI (src/github.ts). Status checks and worktree controls load it on demand. */
type GithubFeature = ReturnType<typeof import('./github').createGithub>;
export function createLazyGithub(
  options: Parameters<typeof import('./github').createGithub>[0],
  report: (error: unknown) => void,
) {
  let githubFeature: GithubFeature | undefined;
  const loadGithub = lazyModule(() => import('./github').then(({ createGithub }) => githubFeature ??= createGithub(options)));
  const github = {
    connected: (projectId: string): boolean => githubFeature?.connected(projectId) ?? false,
    // Status, links and context are best effort, as before: a chunk that fails to load reads as not connected.
    status: (projectId: string) => loadGithub().then(feature => feature.status(projectId), featureUnavailable('GitHub', null)),
    refreshLinks: (projectId: string) => loadGithub().then(feature => feature.refreshLinks(projectId), featureUnavailable('GitHub', undefined)),
    mentionSearch: async (...args: Parameters<GithubFeature['mentionSearch']>) => (await loadGithub()).mentionSearch(...args),
    contextFor: (...args: Parameters<GithubFeature['contextFor']>) => loadGithub().then(feature => feature.contextFor(...args), featureUnavailable('GitHub', '')),
    menuItems: (task: Session) => githubFeature?.menuItems(task) ?? [],
    onMenu: async (...args: Parameters<GithubFeature['onMenu']>) => (await loadGithub()).onMenu(...args),
    showImport: (projectId: string): void => { void loadGithub().then(feature => feature.showImport(projectId)).catch(report); },
    submit: async (...args: Parameters<GithubFeature['submit']>) => (await loadGithub()).submit(...args),
    fetchGithubAccounts: (...args: Parameters<GithubFeature['fetchGithubAccounts']>) => loadGithub().then(feature => feature.fetchGithubAccounts(...args)),
    setGithubAccount: async (...args: Parameters<GithubFeature['setGithubAccount']>) => (await loadGithub()).setGithubAccount(...args),
    mountSettings: (target: HTMLElement, projectId: string): (() => void) => {
      let dispose: (() => void) | undefined, gone = false;
      void loadGithub().then(feature => { if (!gone) dispose = feature.mountSettings(target, projectId); }).catch(report);
      return () => { gone = true; dispose?.(); };
    },
  };
  return { loadGithub, github };
}

/* Per-thread token saving: packs ride along with messages as folded guidance. The panel (src/token-saver-panel.ts)
 * loads after first paint; token-saver.css stays in the shell because the composer draws its button. */
type TokenSaverFeature = ReturnType<typeof import('./token-saver-panel').createTokenSaver>;
export function createLazyTokenSaver(
  options: Parameters<typeof import('./token-saver-panel').createTokenSaver>[0],
  report: (error: unknown) => void,
) {
  let tokenSaverFeature: TokenSaverFeature | undefined;
  const loadTokenSaver = lazyModule(() => import('./token-saver-panel').then(({ createTokenSaver }) => {
    const feature = tokenSaverFeature = createTokenSaver(options);
    void feature.loadTools();
    return feature;
  }));
  const tokenSaver = {
    button: (sessionId: string): string => tokenSaverFeature?.button(sessionId) ?? '',
    // A send that beats the panel load still applies the thread's saved guidance.
    contextFor: (sessionId: string): string | Promise<string> => tokenSaverFeature
      ? tokenSaverFeature.contextFor(sessionId)
      : loadTokenSaver().then(feature => feature.contextFor(sessionId), featureUnavailable('Token saver', '')),
    open: (anchor: HTMLElement, sessionId: string): void => { void loadTokenSaver().then(feature => feature.open(anchor, sessionId)).catch(report); },
  };
  return { loadTokenSaver, tokenSaver };
}

/* Council: an automatic team whose reviewers score the work until they reach the user's target. Its panel
 * (src/council-panel.ts) loads after first paint; council.css stays in the shell for the composer's button and strip. */
type CouncilFeature = ReturnType<typeof import('./council-panel').createCouncil>;
export function createLazyCouncil(
  options: Parameters<typeof import('./council-panel').createCouncil>[0],
  escapeHtml: (value: string) => string,
  report: (error: unknown) => void,
) {
  let councilFeature: CouncilFeature | undefined;
  const loadCouncil = lazyModule(() => import('./council-panel').then(({ createCouncil }) => councilFeature = createCouncil(options)));
  const council = {
    /** Before the chunk arrives the composer leaves the button out and the strip's slot empty. */
    button: (sessionId: string): string => councilFeature?.button(sessionId) ?? '',
    strip: (sessionId: string): string => councilFeature?.strip(sessionId) ?? `<div class="council-strip-slot" data-session-id="${escapeHtml(sessionId)}"></div>`,
    sync: (sessionId: string): void => councilFeature?.sync(sessionId),
    toggle: (sessionId: string): void => councilFeature?.toggle(sessionId),
    dismiss: (sessionId: string): void => councilFeature?.dismiss(sessionId),
    open: (...args: Parameters<CouncilFeature['open']>): void => { void loadCouncil().then(feature => feature.open(...args)).catch(report); },
    act: async (...args: Parameters<CouncilFeature['act']>) => (await loadCouncil()).act(...args),
    /** "Turn on for new threads" still applies to a first send that beats the chunk: it waits for it. */
    enableForNewThread: (sessionId: string): Promise<string> | undefined => councilFeature
      ? councilFeature.enableForNewThread(sessionId)
      : loadCouncil().then(feature => feature.enableForNewThread(sessionId) ?? '', featureUnavailable('Council', '')),
  };
  return { loadCouncil, council };
}

/* The inspector's Search tab (src/search-panel.ts) loads the first time it shows. */
type SearchFeature = ReturnType<typeof import('./search-panel').createSearchPanel>;
export function createLazySearchPanel(
  options: Parameters<typeof import('./search-panel').createSearchPanel>[0],
  stillWanted: (target: HTMLElement) => boolean,
  report: (error: unknown) => void,
) {
  let searchFeature: SearchFeature | undefined;
  const loadSearchPanel = lazyModule(() => import('./search-panel').then(({ createSearchPanel }) => searchFeature ??= createSearchPanel(options)));
  return {
    ready: loadSearchPanel,
    show: (target: HTMLElement): void => {
      if (searchFeature) { searchFeature.show(target); return; }
      // Shown once loaded, if the inspector still shows Search there.
      void loadSearchPanel().then(feature => { if (stillWanted(target)) feature.show(target); }).catch(report);
    },
    refresh: (): void => searchFeature?.refresh(),
  };
}

/* The inspector's Pull request tab (src/github-pull.ts) loads the first time it shows. */
type PullFeature = ReturnType<typeof import('./github-pull').createPullView>;
export function createLazyPullView(
  options: Parameters<typeof import('./github-pull').createPullView>[0],
  report: (error: unknown) => void,
) {
  let pullFeature: PullFeature | undefined, pullShowTicket = 0;
  const loadPullView = lazyModule(() => import('./github-pull').then(({ createPullView }) => pullFeature ??= createPullView(options)));
  return {
    show: (target: HTMLElement, task: Session): void => {
      if (pullFeature) { pullFeature.show(target, task); return; }
      // A later show or dispose (the inspector redrew) supersedes this one while the chunk loads.
      const ticket = ++pullShowTicket;
      void loadPullView().then(view => { if (ticket === pullShowTicket && target.isConnected) view.show(target, task); }).catch(report);
    },
    dispose: (): void => { ++pullShowTicket; pullFeature?.dispose(); },
    forget: (sessionId: string): void => pullFeature?.forget(sessionId),
  };
}

/* Branch and worktree actions (src/worktrees.ts) load after first paint with GitHub, whose menu items they offer;
 * worktrees.css stays in the shell because the composer draws the branch chip. */
type WorktreeFeature = ReturnType<typeof import('./worktrees').createWorktrees>;
export function createLazyWorktrees(
  loadGithub: () => Promise<unknown>,
  options: Parameters<typeof import('./worktrees').createWorktrees>[0],
  report: (error: unknown) => void,
) {
  let worktreeFeature: WorktreeFeature | undefined;
  const loadWorktrees = lazyModule(() => Promise.all([import('./worktrees'), loadGithub()]).then(([{ createWorktrees }]) => worktreeFeature = createWorktrees(options)));
  const worktrees = {
    /** Until the chunk arrives the composer shows an empty context bar. */
    contextBar: (task: Session, fresh: boolean): string => worktreeFeature?.contextBar(task, fresh) ?? `<div class="composer-context ${fresh ? '' : 'composer-context-compact'}"></div>`,
    cleanupOffer: async (...args: Parameters<WorktreeFeature['cleanupOffer']>) => (await loadWorktrees()).cleanupOffer(...args),
    remove: async (...args: Parameters<WorktreeFeature['remove']>) => (await loadWorktrees()).remove(...args),
    openDialog: (...args: Parameters<WorktreeFeature['openDialog']>): void => { void loadWorktrees().then(feature => feature.openDialog(...args)).catch(report); },
    showMenu: async (...args: Parameters<WorktreeFeature['showMenu']>) => (await loadWorktrees()).showMenu(...args),
    submit: async (...args: Parameters<WorktreeFeature['submit']>) => (await loadWorktrees()).submit(...args),
  };
  return { loadWorktrees, worktrees };
}

/** Voice input records on the PandaCode machine; a browser tab never starts it (the server refuses `voice_*`). */
const VOICE_DESKTOP_ONLY = 'Voice input is available in the desktop app.';

/* Dictation (src/voice-dictation.ts: capture, keys, waveform) loads right after the first frame (afterBootPaint); the mic
 * button's markup and voice-dictation.css stay in the shell, since the composer draws them. Until it arrives nothing can
 * be recording, so sends go ahead, and a mic press or the shortcut loads it and is replayed. */
type VoiceFeature = ReturnType<typeof import('./voice-dictation').createVoiceDictation>;
export function createLazyVoiceDictation(deps: {
  webMode: boolean;
  call: CallFn;
  isImeKey: (event: KeyboardEvent) => boolean;
  report: (error: unknown) => void;
  options: (voiceCall: CallFn) => Parameters<typeof import('./voice-dictation').createVoiceDictation>[0];
}) {
  const { webMode, call, isImeKey, report } = deps;
  const voiceCall: CallFn = webMode
    ? (command, args) => command.startsWith('voice_') ? Promise.reject(new Error(VOICE_DESKTOP_ONLY)) : call(command, args)
    : call;
  // Ahead of the dictation keys (document capture): ⌘/Ctrl+Shift+D does nothing in a browser tab.
  if (webMode) window.addEventListener('keydown', event => {
    // preventDefault too: Chrome's own ⌘/Ctrl+Shift+D (bookmark all tabs) must not fire either.
    if ((event.metaKey || event.ctrlKey) && event.shiftKey && !event.altKey && event.key.toLowerCase() === 'd') { event.preventDefault(); event.stopPropagation(); }
  }, true);
  let voiceFeature: VoiceFeature | undefined, voicePrompt: HTMLTextAreaElement | null = null;
  const loadVoiceDictation = lazyModule(() => import('./voice-dictation').then(({ createVoiceDictation }) => {
    if (voiceFeature) return voiceFeature;
    const feature = voiceFeature = createVoiceDictation(deps.options(voiceCall));
    feature.bind(voicePrompt?.isConnected ? voicePrompt : null);
    return feature;
  }));
  const voiceDictation = {
    bind: (prompt: HTMLTextAreaElement | null): void => { voicePrompt = prompt; voiceFeature?.bind(prompt); },
    prepareSubmit: (): boolean => voiceFeature?.prepareSubmit() ?? true,
    beginSubmit: (id?: string | null): (() => void) | null => voiceFeature ? voiceFeature.beginSubmit(id) : () => {},
    submit: async (action: () => Promise<void>): Promise<void> => { if (voiceFeature) await voiceFeature.submit(action); else await action(); },
    ownsThread: (id: string | null): boolean => voiceFeature?.ownsThread(id) ?? false,
    detach: (): void => voiceFeature?.detach(),
    invalidate: (message?: string): void => voiceFeature?.invalidate(message),
    discardThreads: (ids: readonly string[]): void => voiceFeature?.discardThreads(ids),
    migrateThread: (from: string, to: string): void => voiceFeature?.migrateThread(from, to),
    draftCleared: (threadId?: string | null): void => voiceFeature?.draftCleared(threadId ?? undefined),
    refreshPreferences: async (): Promise<void> => { await voiceFeature?.refreshPreferences(); },
  };
  /** A mic press or dictation shortcut that beats the chunk: held, then replayed to it once loaded. */
  const replayOnVoiceLoad = (event: Event, replay: () => void): void => {
    if (voiceFeature) return;
    event.preventDefault(); event.stopImmediatePropagation();
    void loadVoiceDictation().then(replay).catch(report);
  };
  document.addEventListener('click', event => {
    const mic = (event.target as Element | null)?.closest?.<HTMLElement>('[data-voice]');
    // The composer may have redrawn meanwhile: the press goes to the same control in the current one.
    if (mic) replayOnVoiceLoad(event, () => (mic.isConnected ? mic : document.querySelector<HTMLElement>(`#composer-area [data-voice="${CSS.escape(mic.dataset.voice ?? '')}"]`))?.click());
  }, true);
  document.addEventListener('keydown', event => {
    if (!(event.metaKey || event.ctrlKey) || !event.shiftKey || event.altKey || event.key.toLowerCase() !== 'd' || event.repeat || isImeKey(event)) return;
    let released = false;
    const release = (up: KeyboardEvent) => { if (/^(d|D|Meta|Control|Shift)$/.test(up.key)) released = true; };
    if (!voiceFeature) document.addEventListener('keyup', release, true);
    const init = { key: event.key, code: event.code, metaKey: event.metaKey, ctrlKey: event.ctrlKey, shiftKey: true, bubbles: true, cancelable: true };
    replayOnVoiceLoad(event, () => {
      document.removeEventListener('keyup', release, true);
      document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', init));
      if (released) document.activeElement?.dispatchEvent(new KeyboardEvent('keyup', { ...init, metaKey: false, ctrlKey: false }));
    });
  }, true);
  return { loadVoiceDictation, voiceDictation };
}

/* Goals and the Codex command panels (src/command-center.ts, with the usage heatmap) load on first use: the goal banner
 * is built above the composer the first time a thread has a goal to show. */
export function createLazyCommandCenter(
  bannerOptions: Parameters<typeof import('./command-center').createGoalBanner>[0],
  mountBefore: () => HTMLElement,
  report: (error: unknown) => void,
) {
  const loadCommandCenter = lazyModule(() => import('./command-center'));
  let goalBannerFeature: ReturnType<typeof import('./command-center').createGoalBanner> | undefined, goalWanted: GoalState | null = null;
  const goalBanner = {
    update: (goal: GoalState | null): void => {
      goalWanted = goal;
      if (goalBannerFeature) { goalBannerFeature.update(goal); return; }
      if (!goal) return;
      void loadCommandCenter().then(({ createGoalBanner }) => {
        if (!goalBannerFeature) {
          goalBannerFeature = createGoalBanner(bannerOptions);
          mountBefore().before(goalBannerFeature.element);
        }
        goalBannerFeature.update(goalWanted);
      }).catch(report);
    },
  };
  return { loadCommandCenter, goalBanner };
}

/* The sky (src/sky-window.ts, its scenes and WebGL) is its own chunk. Boot loads the main pane's sky beside the startup
 * read and awaits it before its first render (loadFirstFrameModules), so the first frame still has it and its scene mark. */
const loadSkyWindow = lazyModule(() => import('./sky-window'));

/** A scene controller that mounts once sky-window has loaded, replaying the latest thread; usable at once. */
export function lazySky(mount: (module: typeof import('./sky-window')) => SkyController): SkyController & { ready(): Promise<void> } {
  let controller: SkyController | undefined, thread: string | null | undefined, disposed = false, loading: Promise<void> | undefined;
  const ready = (): Promise<void> => loading ??= loadSkyWindow().then(module => {
    if (disposed || controller) return;
    controller = mount(module);
    if (thread !== undefined) controller.setThread(thread);
  }).catch((error: unknown) => { loading = undefined; throw error; });
  return {
    ready,
    refresh: () => controller?.refresh(),
    setThread: id => { thread = id; controller?.setThread(id); },
    dispose: () => { disposed = true; controller?.dispose(); controller = undefined; },
  };
}

/** The sky is scenery: a chunk that fails to load leaves the plain pane, as a failed WebGL context does. */
export function skyFailed(error: unknown): void { console.warn('Could not load the thread sky:', error); }

/* The By the way panel (src/btw-panel.ts, with btw.css) loads the first time it shows: its drafts, messages and stream
 * exist only once it has, so until then every query is empty and every update has nothing to redraw. */
export function createLazyBtwPanel(
  options: ConstructorParameters<typeof BtwPanel>[0],
  stillWanted: (target: HTMLElement) => boolean,
  report: (error: unknown) => void,
) {
  let btwFeature: BtwPanel | undefined, btwFocusWanted = false;
  const loadBtwPanel = lazyModule(() => import('./btw-panel').then(({ BtwPanel: Panel }) => btwFeature ??= new Panel(options)));
  return {
    hasUnlinkedDraft: (mainId: string): boolean => btwFeature?.hasUnlinkedDraft(mainId) ?? false,
    forgetUnlinkedDraft: (mainId: string): void => btwFeature?.forgetUnlinkedDraft(mainId),
    moveUnlinkedDraft: (from: string, to: string): void => btwFeature?.moveUnlinkedDraft(from, to),
    linkDraft: (mainId: string, sideId: string): void => btwFeature?.linkDraft(mainId, sideId),
    restorePanelDraft: (sideId: string, restore: Parameters<BtwPanel['restorePanelDraft']>[1]): boolean => btwFeature?.restorePanelDraft(sideId, restore) ?? false,
    shownId: (): string | undefined => btwFeature?.shownId(),
    message: (id: number): Message | undefined => btwFeature?.message(id),
    event: (sessionId: string, kind: string): void => btwFeature?.event(sessionId, kind),
    refresh: (): void => btwFeature?.refresh(),
    harnessChanged: (): void => btwFeature?.harnessChanged(),
    sent: (sideId: string, message: Message): void => btwFeature?.sent(sideId, message),
    unsent: (sideId: string, message: Message): void => btwFeature?.unsent(sideId, message),
    dispose: (): void => btwFeature?.dispose(),
    reload: async (): Promise<void> => { await btwFeature?.reload(); },
    acceptPage: (id: string, page: MessagePage): void => btwFeature?.acceptPage(id, page),
    show: (target: HTMLElement): void => {
      if (btwFeature) { btwFeature.show(target); return; }
      // Shown once loaded, if the inspector still shows By the way there; a focus asked for meanwhile follows.
      void loadBtwPanel().then(panel => {
        if (!stillWanted(target)) return;
        panel.show(target);
        if (btwFocusWanted) panel.focus();
      }).catch(report).finally(() => { btwFocusWanted = false; });
    },
    focus: (): void => { if (btwFeature) btwFeature.focus(); else btwFocusWanted = true; },
  };
}

/* Design mode (src/design-mode-panel.ts): structured multi-model design workflow. Loads after first paint alongside
 * Council; design-mode.css stays in the shell for the composer's button and strip. */
type DesignModeFeature = ReturnType<typeof import('./design-mode-panel').createDesignMode>;
export function createLazyDesignMode(
  options: Parameters<typeof import('./design-mode-panel').createDesignMode>[0],
  escapeHtml: (value: string) => string,
  report: (error: unknown) => void,
) {
  let designModeFeature: DesignModeFeature | undefined;
  let noticeFn: typeof import('./design-mode').designModeNotice | undefined;
  const loadDesignMode = lazyModule(() => Promise.all([import('./design-mode-panel'), import('./design-mode')]).then(([{ createDesignMode }, { designModeNotice }]) => {
    noticeFn = designModeNotice;
    return designModeFeature ??= createDesignMode(options);
  }));
  const designMode = {
    button: (sessionId: string): string => designModeFeature?.button(sessionId) ?? '',
    strip: (sessionId: string): string => designModeFeature?.strip(sessionId) ?? `<div class="design-mode-strip-slot" data-session-id="${escapeHtml(sessionId)}"></div>`,
    notice: (team: TeamSnapshot): string | null => noticeFn?.(team) ?? null,
    sync: (sessionId: string): void => designModeFeature?.sync(sessionId),
    toggle: (sessionId: string): void => designModeFeature?.toggle(sessionId),
    dismiss: (sessionId: string): void => designModeFeature?.dismiss(sessionId),
    close: (): void => designModeFeature?.close(),
    open: (...args: Parameters<DesignModeFeature['open']>): void => { void loadDesignMode().then(feature => feature.open(...args)).catch(report); },
    act: async (...args: Parameters<DesignModeFeature['act']>) => (await loadDesignMode()).act(...args),
    enableForNewThread: (sessionId: string): Promise<string | null> => designModeFeature
      ? designModeFeature.enableForNewThread(sessionId)
      : loadDesignMode().then(feature => feature.enableForNewThread(sessionId), featureUnavailable('Design mode', '')),
    waitForConfiguration: async (sessionId: string): Promise<void> => {
      if (designModeFeature) { await designModeFeature.waitForConfiguration(sessionId); return; }
      const feature = await loadDesignMode().catch(error => {
        console.warn('Design mode failed to load:', error);
        return undefined;
      });
      await feature?.waitForConfiguration(sessionId);
    },
  };
  return { loadDesignMode, designMode };
}

/* Design Studio host (src/design-host.ts) and board embeds (src/design-board-embed.ts): loads after first paint or on
 * first open, keeping design-host, design-full-view, design-board-embed and design-tokens out of the startup graph. */
type DesignHostFeature = ReturnType<typeof import('./design-host').createDesignHost>;
export function createLazyDesignHost(
  deps: Parameters<typeof import('./design-host').createDesignHost>[0],
  report: (error: unknown) => void,
) {
  let host: DesignHostFeature | undefined;
  let refreshEmbedsFn: typeof import('./design-board-embed').refreshBoardEmbeds | undefined;
  let installed = false;
  let observedScopes: Element[] = [];
  let replayOpenBoard: ((event: Event) => void) | undefined;
  let replayButtonClick: ((event: MouseEvent) => void) | undefined;
  const detachReplay = (): void => {
    if (replayOpenBoard) { document.removeEventListener(OPEN_BOARD_EVENT, replayOpenBoard); replayOpenBoard = undefined; }
    if (replayButtonClick) { document.removeEventListener('click', replayButtonClick); replayButtonClick = undefined; }
  };
  const loadDesignHost = lazyModule(() => Promise.all([import('./design-host'), import('./design-board-embed')]).then(([{ createDesignHost }, { refreshBoardEmbeds }]) => {
    refreshEmbedsFn = refreshBoardEmbeds;
    if (!host) {
      host = createDesignHost(deps);
      detachReplay();
      if (installed) host.install();
      if (observedScopes.length) host.observe(observedScopes);
    }
    return host;
  }));
  const design = {
    install(): void {
      installed = true;
      if (host) { host.install(); return; }
      replayOpenBoard = (event: Event) => {
        if (host) return;
        const custom = event as CustomEvent;
        void loadDesignHost().then(() => { document.dispatchEvent(new CustomEvent(OPEN_BOARD_EVENT, { detail: custom.detail })); }).catch(report);
      };
      replayButtonClick = (event: MouseEvent) => {
        if (host) return;
        const button = (event.target as Element | null)?.closest?.<HTMLElement>('[data-open-design-board]');
        if (!button) return;
        event.preventDefault();
        void loadDesignHost().then(() => { if (button.isConnected) button.click(); }).catch(report);
      };
      document.addEventListener(OPEN_BOARD_EVENT, replayOpenBoard);
      document.addEventListener('click', replayButtonClick);
    },
    observe(scopes: Element[]): void {
      observedScopes = scopes;
      host?.observe(scopes);
    },
    isFullView: (): boolean => host?.isFullView() ?? false,
    exitFullView: (restoreFocus = true): void => host?.exitFullView(restoreFocus),
    handleFullEscape: (target: EventTarget | null): boolean => host?.handleFullEscape(target) ?? false,
    discardPendingWrites: (): void => host?.discardPendingWrites(),
    syncReadOnly: (): void => host?.syncReadOnly(),
    refresh: (): void => host?.refresh(),
    refreshBoardEmbeds: (names?: readonly string[], projectId?: string): void => refreshEmbedsFn?.(names, projectId),
    syncPanel: (): void => {
      if (host) { host.syncPanel(); return; }
      if (deps.state.inspector && deps.state.inspectorTab === 'design') void loadDesignHost().then(feature => feature.syncPanel()).catch(report);
    },
    openTab: (): void => {
      if (host) { host.openTab(); return; }
      void loadDesignHost().then(feature => feature.openTab()).catch(report);
    },
    syncThreadTab: (): Promise<void> => host ? host.syncThreadTab() : Promise.resolve(),
    dismissThreadTab: (): void => host?.dismissThreadTab(),
    resetThread: (): void => host?.resetThread(),
    changed: (event: unknown): void => {
      if (host) { host.changed(event); return; }
      void loadDesignHost().then(feature => feature.changed(event)).catch(report);
    },
    fullActive: (): boolean => host?.fullActive() ?? false,
    endFullView: (...args: Parameters<DesignHostFeature['endFullView']>): boolean => host?.endFullView(...args) ?? false,
    cancelColdOpen: (...args: Parameters<DesignHostFeature['cancelColdOpen']>): boolean => host?.cancelColdOpen(...args) ?? false,
    leaveFullView: (): void => host?.leaveFullView(),
    instantRender: (): boolean => host?.instantRender() ?? false,
    storedTabs: (tabs: InspectorTabs): InspectorTabs => host ? host.storedTabs(tabs) : tabs,
    savedTab: (): InspectorView | undefined => host?.savedTab(),
    syncInspectorColumn: (): void => host?.syncInspectorColumn(),
    queueOpenBoardSync: (): void => host?.queueOpenBoardSync(),
  };
  return { loadDesignHost, design };
}

/* File-mention picker (src/file-mentions.ts): loads after first paint or on first `@` typed in a composer. */
type FileMentionsModule = typeof import('./file-mentions');
type FileMentionPicker = ReturnType<FileMentionsModule['mountFileMentions']>;
export function createLazyFileMentions(report: (error: unknown) => void) {
  let mod: FileMentionsModule | undefined;
  const pending = new Set<() => void>();
  const loadFileMentions = lazyModule(() => import('./file-mentions').then(module => {
    mod = module;
    for (const upgrade of [...pending]) upgrade();
    pending.clear();
    return module;
  }));
  const mount = (
    textarea: HTMLTextAreaElement,
    options: Parameters<FileMentionsModule['mountFileMentions']>[1],
  ): FileMentionPicker => {
    if (mod) return mod.mountFileMentions(textarea, options);
    let inner: FileMentionPicker | undefined;
    let disposed = false;
    let refreshPending = false;
    const upgrade = (): void => {
      if (disposed || inner || !mod) return;
      pending.delete(upgrade);
      textarea.removeEventListener('input', onInput);
      if (!textarea.isConnected) return;
      inner = mod.mountFileMentions(textarea, options);
      if (refreshPending) inner.refresh();
    };
    const onInput = (): void => {
      if (!textarea.value.includes('@')) return;
      void loadFileMentions().then(upgrade).catch(report);
    };
    pending.add(upgrade);
    textarea.addEventListener('input', onInput);
    return {
      refresh: () => { if (inner) inner.refresh(); else refreshPending = true; },
      dispose: () => { disposed = true; pending.delete(upgrade); textarea.removeEventListener('input', onInput); inner?.dispose(); },
    };
  };
  return { loadFileMentions, mountFileMentions: mount };
}

/* Slash-command picker (src/slash-commands.ts): loads after first paint or on first `/` typed in a composer. */
type SlashCommandsModule = typeof import('./slash-commands');
type SlashPicker = ReturnType<SlashCommandsModule['mountSlashCommands']>;
export function createLazySlashCommands(report: (error: unknown) => void) {
  let mod: SlashCommandsModule | undefined;
  const pending = new Set<() => void>();
  const loadSlashCommands = lazyModule(() => import('./slash-commands').then(module => {
    mod = module;
    for (const upgrade of [...pending]) upgrade();
    pending.clear();
    return module;
  }));
  const mount = (
    textarea: HTMLTextAreaElement,
    options: Parameters<SlashCommandsModule['mountSlashCommands']>[1],
  ): SlashPicker => {
    if (mod) return mod.mountSlashCommands(textarea, options);
    let inner: SlashPicker | undefined;
    let disposed = false;
    let refreshPending: boolean | undefined;
    const upgrade = (): void => {
      if (disposed || inner || !mod) return;
      pending.delete(upgrade);
      textarea.removeEventListener('input', onInput);
      if (!textarea.isConnected) return;
      inner = mod.mountSlashCommands(textarea, options);
      if (refreshPending !== undefined) inner.refresh(refreshPending);
    };
    const onInput = (): void => {
      if (!textarea.value.trimStart().startsWith('/')) return;
      void loadSlashCommands().then(upgrade).catch(report);
    };
    pending.add(upgrade);
    textarea.addEventListener('input', onInput);
    return {
      refresh: (force?: boolean) => { if (inner) inner.refresh(force); else refreshPending = Boolean(refreshPending || force); },
      dispose: () => { disposed = true; pending.delete(upgrade); textarea.removeEventListener('input', onInput); inner?.dispose(); },
    };
  };
  return { loadSlashCommands, mountSlashCommands: mount };
}

/* Agent input questions (src/agent-input.ts): loads on demand when an agent asks a question. */
type AgentInputModule = typeof import('./agent-input');
export function createLazyAgentInput(report: (error: unknown) => void) {
  let mod: AgentInputModule | undefined;
  const loadAgentInput = lazyModule(() => import('./agent-input').then(module => mod = module));
  const create = (
    sessionId: string,
    requestId: string,
    data: unknown,
    done: () => void,
    remote = false,
    projectId?: string,
  ): import('./agent-input').AgentInput => {
    if (mod) return mod.createAgentInput(sessionId, requestId, data, done, remote, () => mod!.readAgentImageCheckout(sessionId, projectId));
    const shell = document.createElement('form');
    shell.className = 'agent-input';
    let inner: import('./agent-input').AgentInput | undefined;
    let disposed = false, focusWanted = false;
    void loadAgentInput().then(loaded => {
      if (disposed) return;
      inner = loaded.createAgentInput(sessionId, requestId, data, done, remote, () => loaded.readAgentImageCheckout(sessionId, projectId));
      shell.replaceWith(inner.element);
      if (focusWanted && inner.element.isConnected) inner.focus();
    }).catch(report);
    return {
      get element() { return inner?.element ?? shell; },
      focus: () => { if (inner) inner.focus(); else focusWanted = true; },
      dispose: () => { disposed = true; inner?.dispose(); shell.remove(); },
    };
  };
  const readCheckout = async (sessionId: string, projectId?: string): Promise<string | undefined> =>
    (await loadAgentInput()).readAgentImageCheckout(sessionId, projectId);
  return { createAgentInput: create, readAgentImageCheckout: readCheckout };
}

/* Open file tabs and editor/document viewer (src/file-tabs.ts): loads on first opened file. */
type FileTabsFeature = ReturnType<typeof import('./file-tabs').createFileTabs>;
export function createLazyFileTabs(
  options: Parameters<typeof import('./file-tabs').createFileTabs>[0],
  report: (error: unknown) => void,
) {
  let feature: FileTabsFeature | undefined;
  let shown: [string, string] | undefined;
  const loadFileTabs = lazyModule(() => import('./file-tabs').then(({ createFileTabs }) => {
    if (feature) return feature;
    feature = createFileTabs(options);
    if (shown) feature.show(...shown);
    return feature;
  }));
  return {
    get count(): number { return feature?.count ?? 0; },
    get visible(): boolean { return feature?.visible ?? false; },
    get active(): string { return feature?.active ?? ''; },
    hasChanges: (...args: Parameters<FileTabsFeature['hasChanges']>): boolean => feature?.hasChanges(...args) ?? false,
    show: (sessionId: string, key: string): void => { shown = [sessionId, key]; feature?.show(sessionId, key); },
    remap: (...args: Parameters<FileTabsFeature['remap']>): void => feature?.remap(...args),
    reload: (): void => feature?.reload(),
    forget: (sessionId: string): void => feature?.forget(sessionId),
    toggle: (): void => feature?.toggle(),
    open: async (...args: Parameters<FileTabsFeature['open']>): Promise<void> => {
      try { (await loadFileTabs()).open(...args); } catch (error) { report(error); }
    },
  };
}

/* Subagents flyout panel (src/subagents.ts): loads after first paint or on first subagent event / deep link. */
type SubagentsInstance = import('./subagents').Subagents;
export function createLazySubagents(
  args: ConstructorParameters<typeof import('./subagents').Subagents>,
  report: (error: unknown) => void,
) {
  let instance: SubagentsInstance | undefined;
  let lastTask: [string, boolean] | undefined;
  const loadSubagents = lazyModule(() => import('./subagents').then(({ Subagents }) => {
    if (instance) return instance;
    instance = new Subagents(...args);
    if (lastTask) instance.setTask(...lastTask);
    return instance;
  }));
  const subagents: AgentSource & {
    setTask(id: string, visible: boolean): void;
    receive(sessionId: string, value: unknown): void;
    runEnded(id: string): void;
    forget(id: string): void;
    showAgent(agentId: string): Promise<void>;
  } = {
    get present(): boolean { return instance?.present ?? false; },
    get running(): number { return instance?.running ?? 0; },
    get isOpen(): boolean { return instance?.isOpen ?? false; },
    open: (focus = true): void => { instance?.open(focus); },
    close: (focus = true): void => { instance?.close(focus); },
    setTask: (id: string, visible: boolean): void => { lastTask = [id, visible]; instance?.setTask(id, visible); },
    receive: (sessionId: string, value: unknown): void => {
      if (instance) { instance.receive(sessionId, value); return; }
      void loadSubagents().then(loaded => loaded.receive(sessionId, value)).catch(report);
    },
    runEnded: (id: string): void => { instance?.runEnded(id); },
    forget: (id: string): void => { instance?.forget(id); },
    showAgent: async (agentId: string): Promise<void> => { await (await loadSubagents()).showAgent(agentId); },
  };
  return { loadSubagents, subagents };
}

/* Bot thread decoration (src/bot-thread.ts): loads alongside `ensureBotProjects` in afterBootPaint. */
type BotThreadModule = typeof import('./bot-thread');
export function createLazyBotThread() {
  let mod: BotThreadModule | undefined;
  const loadBotThread = lazyModule(() => import('./bot-thread').then(module => mod = module));
  const botThread = {
    noteThread: (id: string): void => mod?.noteThread(id),
    nextModel: (id: string) => mod?.nextModel(id),
    setNextModel: (...args: Parameters<BotThreadModule['setNextModel']>): void => mod?.setNextModel(...args),
    crumbHtml: (...args: Parameters<BotThreadModule['crumbHtml']>): string => mod?.crumbHtml(...args) ?? '',
    welcomeHtml: (...args: Parameters<BotThreadModule['welcomeHtml']>): string => mod?.welcomeHtml(...args) ?? '',
    decorateTranscript: (...args: Parameters<BotThreadModule['decorateTranscript']>): void => mod?.decorateTranscript(...args),
    paintWorking: (...args: Parameters<BotThreadModule['paintWorking']>): void => mod?.paintWorking(...args),
    paintReplyChip: (...args: Parameters<BotThreadModule['paintReplyChip']>): void => mod?.paintReplyChip(...args),
    failoverHtml: (...args: Parameters<BotThreadModule['failoverHtml']>): string => mod?.failoverHtml(...args) ?? '',
    pickLabel: (previous: string): string => mod?.pickLabel(previous) ?? 'Working on it…',
  };
  return { loadBotThread, botThread };
}
