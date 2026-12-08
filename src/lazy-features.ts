import type { AgentSource } from './action-dock';
import type { BtwPanel } from './btw-panel';
import type { GoalState } from './command-center';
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
    runScript: async (requestId?: string): Promise<() => boolean> => (await loadTerminalPanel()).runScript(requestId),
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
