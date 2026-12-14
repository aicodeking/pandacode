/* The app's side of Design Studio: mounting the Studio in the inspector's Design tab, the tab's board count and its
 * surfacing for a thread's own boards, Full View (opening it from thread cards and tool rows, cold staging, handing the
 * inspector back), and the tool rows' "Open full view" buttons. main.ts owns the inspector and the app state; it hands
 * them in through `DesignHostDeps` and calls the returned API from its own handlers. */
import { $ } from './dom';
import { OPEN_BOARD_EVENT, OWNER_ATTRIBUTES, boardOwner, findByBoardName, normalizeBoardName, refreshBoardEmbeds, registerBoardEmbedHost, setBoardCardOpening, type OpenBoardDetail } from './design-board-embed';
import type { FullViewOrigin } from './design-canvas';
import { createFullViewHost, createFullViewReturn, snapshotChanges, withoutTab, type FullViewExit, type FullViewOriginLike, type InspectorSnapshot } from './design-full-view';
import { canonicalBoardPlacements, stripHiddenText, type Artboard, type ArtboardSnapshot, type CanvasState } from './design-studio-types';
import type { InspectorTabs, InspectorView } from './inspector-tabs';

type Kind = '' | 'diff';
type DesignPanel = ReturnType<typeof import('./design-canvas').mountDesignCanvas>;
type BoardOpenTarget = { name: string | null; checkoutId?: string; origin: FullViewOriginLike; card: HTMLElement | null };
/** The app state Design reads, and the inspector fields Full View writes (main.ts `state`). */
export type DesignAppState = {
  projectId: string; sessionId: string; sharedChannelId: string; view: string;
  sessions: readonly { id: string; projectId: string; archived?: boolean }[];
  inspector: boolean; inspectorTab: InspectorView; selectedKind: Kind;
};
export type DesignHostDeps = {
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  notify(text: string): void;
  notifyError(text: string): void;
  report(error: unknown): void;
  run(work: Promise<unknown>): void;
  state: DesignAppState;
  /** The inspector main.ts renders: its suppression, tab strip and render. */
  inspector: {
    suppressed(): boolean; setSuppressed(on: boolean): void;
    tabs(): InspectorTabs; setTabs(tabs: InspectorTabs): void; persistTabs(): void;
    render(): void;
  };
  /** The focused thread: its checkout, and whether it runs on another computer or in the cloud. */
  session(): { worktreePath?: string | null; remoteDevice?: unknown; cloud?: unknown; archived?: boolean } | undefined;
  projectPath(): string | undefined;
  /** The Design view exists on this platform (INSPECTOR_AVAILABLE). */
  designAvailable: boolean;
  newTaskView(): boolean;
  /** Opens a checkout-relative file (e.g. `DESIGN.md`) in the host's file viewer. */
  openFile?: (path: string) => void;
};

/** Boards per thread when the user closed its Design tab; a board new since then brings the tab back. Kept across
 *  restarts (the most recent DESIGN_DISMISSED_MAX threads) so a closed tab stays closed. */
const DESIGN_DISMISSED_KEY = 'pandacode.design.dismissed', DESIGN_DISMISSED_MAX = 100;
/** A cold open's hold budget: the Studio's own entrance hold (design-canvas.ts) keeps Full View transparent at most this
 *  long while its first read lands. The budget starts when the layout flips, after the module has loaded. */
const DESIGN_OPEN_HOLD_MS = 450;
/** The longest `.design-studio-entering` can last (hold plus entrance), whatever path ends Full View's open. */
const DESIGN_ENTERING_MAX_MS = 1000;

function loadDesignDismissed(): Map<string, Set<string>> {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(DESIGN_DISMISSED_KEY) ?? '[]');
    if (!Array.isArray(raw)) return new Map();
    const entries = raw.flatMap((entry): [string, Set<string>][] => Array.isArray(entry) && typeof entry[0] === 'string' && entry[0].length <= 128 && Array.isArray(entry[1])
      ? [[entry[0], new Set(entry[1].filter((name: unknown): name is string => typeof name === 'string' && normalizeBoardName(name) === name).slice(0, 100))]] : []);
    return new Map(entries.slice(-DESIGN_DISMISSED_MAX));
  } catch { return new Map(); }
}

/** The Design tab's badge always shows the checkout's board total, unreadable boards included, as the Studio's
 *  status and Artboards heading count them. A thread with boards of its own tints it (`data-thread-boards`), and its
 *  accessible name and tooltip say how many are this thread's (`designCountLabel`). */
export function designCountBadge(count: number): string {
  return count ? String(count) : '';
}
/** The badge's accessible name and tooltip: the checkout total, and this thread's share of it. */
export function designCountLabel(count: number, mine = 0): string {
  if (!count) return 'Design';
  if (mine > 0 && mine < count) return `Design, ${mine} in this thread (${count} total)`;
  const boards = `Design, ${count} ${count === 1 ? 'board' : 'boards'}`;
  return mine ? `${boards} (all in this thread)` : boards;
}

/** The Design tab's tooltip: "Design · 3 boards · 2 open comments" (this thread's share when it is only part of the
 *  checkout); plain "Design" with nothing to count. */
export function designTabTip(count: number, mine = 0, open = 0): string {
  const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;
  return ['Design', count ? plural(count, 'board') : '', mine > 0 && mine < count ? `${mine} in this thread` : '', open > 0 ? plural(open, 'open comment') : '']
    .filter(Boolean).join(' \u00b7 ');
}

/** The `kind` a desktop (Studio) save names in its `design-changed` event (native `design::ipc::ChangeKind`). */
export type DesignChangeKind = 'board' | 'system' | 'comments' | 'canvas';
const SAVE_KINDS: Readonly<Record<string, DesignChangeKind>> = {
  design_write: 'board', design_delete: 'board', design_rename: 'board',
  design_system_save: 'system', design_system_extract: 'system',
  design_save_comments: 'comments', design_canvas_save: 'canvas', design_canvas_repack: 'canvas',
};
/** How long after its reply a Studio save may still match its own `design-changed` event. Native emits before the
 *  reply, so the event normally lands while the call is pending; this only covers a reordered delivery, and is short so
 *  a save that emitted nothing cannot swallow another window's real event for long. */
export const OWN_SAVE_GRACE_MS = 500;
/** A `design-changed` payload; desktop saves add `origin: "studio"` and `kind`, agent, Connect and file events carry neither. */
export type DesignChange = { projectId?: string | null; sessionId?: string | null; board?: string | null; oldName?: unknown; previous?: unknown; origin?: unknown; kind?: unknown; modified?: unknown };
export function designChangeKind(change: DesignChange): DesignChangeKind | undefined {
  return typeof change.kind === 'string' && Object.values(SAVE_KINDS).includes(change.kind as DesignChangeKind) ? change.kind as DesignChangeKind : undefined;
}
function designChangeBoards(change: DesignChange): string[] {
  return [change.board, change.oldName, change.previous].map(normalizeBoardName).filter((name): name is string => !!name);
}
const numberOf = (value: unknown): number | undefined => (typeof value === 'number' && Number.isFinite(value) ? value : undefined);
/** True when a save's reply shows it wrote nothing, so native emitted no `design-changed`: an extract that saved
 *  nothing (`saved: false`), a repack that moved no board (`moved: []`), or a canvas save whose revision is the one it
 *  expected or the one last seen for its checkout (native leaves an unchanged canvas.json and its revision alone). */
function savedNothing(command: string, args: Record<string, unknown> | undefined, result: unknown, lastCanvas: number | undefined): boolean {
  const reply = result && typeof result === 'object' ? result as { saved?: unknown; moved?: unknown; modified?: unknown } : undefined;
  if (reply?.saved === false) return true;
  if (command === 'design_canvas_repack') return Array.isArray(reply?.moved) && reply.moved.length === 0;
  if (command !== 'design_canvas_save') return false;
  const modified = numberOf(reply?.modified);
  return modified !== undefined && (modified === numberOf(args?.expectedModified) || modified === lastCanvas);
}
/** The saves this Studio instance has in flight (or just settled), so its own `origin: "studio"` events are told apart
 *  from another Studio's (another window) without a round-tripped nonce: each save matches at most one event of its
 *  kind, project, thread and checkout (`checkout()` names the checkout targeted now, read at the save and at the event).
 *  A failed call, or a save that wrote nothing (`savedNothing`), emits no event and leaves no entry. */
export function createOwnSaveLedger(now: () => number = () => Date.now(), checkout: () => string = () => '', replay: (change: DesignChange) => void = () => {}) {
  type Entry = { kind: DesignChangeKind; projectId: string; sessionId: string; checkout: string; settledAt?: number; modified?: number; claimed: DesignChange[]; renameBoards?: Set<string> };
  let entries: readonly Entry[] = [];
  /** The canvas revision each project, thread and checkout last read or saved. */
  let canvasSeen: ReadonlyMap<string, number> = new Map();
  const live = (entry: Entry) => entry.settledAt === undefined || now() - entry.settledAt <= OWN_SAVE_GRACE_MS;
  const drop = (entry: Entry) => { entries = entries.filter(other => other !== entry); };
  const scopeKey = (projectId: string, sessionId: string, where: string) => `${projectId}\n${sessionId}\n${where}`;
  const isCanvas = (command: string) => command === 'design_canvas_read' || SAVE_KINDS[command] === 'canvas';
  return {
    /** Runs `call` for `command`, recording it while it is a Studio save. */
    async track<T>(command: string, args: Record<string, unknown> | undefined, call: () => Promise<T>): Promise<T> {
      const kind = SAVE_KINDS[command], projectId = typeof args?.projectId === 'string' ? args.projectId : '';
      const sessionId = typeof args?.sessionId === 'string' ? args.sessionId : '';
      if (!projectId || (!kind && !isCanvas(command))) return call();
      const where = checkout(), scope = scopeKey(projectId, sessionId, where);
      const entry: Entry | undefined = kind ? { kind, projectId, sessionId, checkout: where, claimed: [] } : undefined;
      if (entry && command === 'design_rename') {
        const names = [args?.name, args?.newName].map(normalizeBoardName).filter((name): name is string => !!name);
        entry.renameBoards = new Set(names.map(name => name.toLowerCase()));
      }
      if (entry) entries = [...entries, entry];
      try {
        const result = await call();
        const nothing = entry && savedNothing(command, args, result, canvasSeen.get(scope));
        if (isCanvas(command)) {
          const modified = numberOf(result && typeof result === 'object' ? (result as { modified?: unknown }).modified : undefined);
          if (modified !== undefined) canvasSeen = new Map([...canvasSeen, [scope, modified]]);
        }
        if (entry) {
          entry.modified = numberOf(result && typeof result === 'object' ? (result as { modified?: unknown }).modified : undefined);
          // A pending match is provisional: a no-op/failure cannot have emitted it.
          for (const change of entry.claimed) {
            if (nothing || (numberOf(change.modified) !== undefined && entry.modified !== numberOf(change.modified))) replay(change);
          }
          if (!nothing && entries.includes(entry)) entries = entries.map(other => (other === entry ? { ...entry, settledAt: now() } : other));
          else drop(entry);
        }
        return result;
      } catch (error) { if (entry) { drop(entry); entry.claimed.forEach(replay); } throw error; }
    },
    /** True (and the matching save is consumed) when this instance made the save `change` reports. */
    claim(change: DesignChange, projectId: string): boolean {
      entries = entries.filter(live);
      const kind = designChangeKind(change);
      if (change.origin !== 'studio' || !kind) return false;
      const sessionId = typeof change.sessionId === 'string' ? change.sessionId : '', where = checkout();
      const names = designChangeBoards(change).map(name => name.toLowerCase());
      const match = entries.find(entry => entry.kind === kind && entry.projectId === projectId && entry.sessionId === sessionId && entry.checkout === where
        && (!entry.renameBoards || names.some(name => entry.renameBoards!.has(name))));
      if (!match) return false;
      if (match.settledAt !== undefined && numberOf(change.modified) !== undefined && match.modified !== numberOf(change.modified)) return false;
      if (match.settledAt === undefined) match.claimed.push({ ...change, projectId });
      // A rename can report both names at once or emit a board event for each name.
      if (match.renameBoards) for (const name of names) match.renameBoards.delete(name);
      if (!match.renameBoards?.size) drop(match);
      return true;
    },
  };
}

export function createDesignHost(deps: DesignHostDeps) {
  const { call, notify, notifyError, report, run, state, inspector } = deps;
  let designPanel: DesignPanel | undefined, designLoading: Promise<void> | undefined;
  const designTabDismissed = loadDesignDismissed();
  let threadDesignBoards: { sessionId: string; mine: string[] } | undefined, designTabSeq = 0, designCommentSeq = 0;
  /** What the Design tab's tooltip counts (`designTabTip`). */
  let designTabCounts = { count: 0, mine: 0, open: 0 };
  /** Threads whose Design tab was closed before their first board sync landed: that sync records the boards it finds
   *  as dismissed instead of reopening the tab. */
  const pendingDesignDismissals = new Set<string>();
  /** Where Full View was opened from, so leaving it puts the inspector back as it was (design-full-view.ts). */
  const designFullReturn = createFullViewReturn<InspectorView, Kind>();
  /** Full View's opens and exits in flight (the exit in progress, a restoring render, a staged or loading open, the
   *  instant-render flag), one state object kept by design-full-view.ts. */
  const fullHost = createFullViewHost<InspectorView>();
  /** The board and checkout of an open waiting for the Studio or a live checkout read. */
  let inFlightBoard: BoardOpenTarget | undefined;
  let designEnteringTimer: ReturnType<typeof setTimeout> | undefined;
  /** The thread card whose Full View is opening: marked from the click, so a cold open's hold is never a dead click. */
  let designOpeningCard: HTMLElement | null = null;
  let openBoardSyncQueued = false;
  let pendingFocusObserver: MutationObserver | undefined, pendingFocusSeq = 0;
  function cancelPendingStudioFocus(): void {
    pendingFocusSeq += 1;
    pendingFocusObserver?.disconnect();
    pendingFocusObserver = undefined;
  }
  const ownSaves = createOwnSaveLedger(undefined, () => deps.session()?.worktreePath || deps.projectPath() || '', change => designChanged({ ...change, origin: undefined }));
  const workspace = () => $('.workspace');
  const designWanted = () => state.inspector && state.inspectorTab === 'design' && !inspector.suppressed() && !state.sharedChannelId;

  function saveDesignDismissed(): void {
    const entries = [...designTabDismissed].slice(-DESIGN_DISMISSED_MAX).map(([id, names]) => [id, [...names]]);
    try { localStorage.setItem(DESIGN_DISMISSED_KEY, JSON.stringify(entries)); } catch { /* storage full or blocked: the tab just comes back next launch */ }
  }
  /** Renders the inspector with no panel motion and no focus handed to its toggle; a closed inspector renders no tab
   *  content (so no diff loads for a panel nobody sees). main.ts reads the flag through `instantRender`. */
  function renderInspectorInstantly(): void { fullHost.during('instantRender', inspector.render); }

  /** The design canvas stays mounted once opened; hidden, it makes no calls. */
  function syncDesignPanel(): void {
    designPanel?.syncReadOnly();
    // A cold open is staging the Studio invisibly behind the inspector's tab: it settles the panel itself when that ends.
    if (fullHost.state.staging) return;
    const panel = $('#design-panel');
    delete panel.dataset.staging;
    const wanted = designWanted();
    panel.hidden = !wanted;
    if (wanted) { $('#inspector-content').hidden = true; $('#inspector-refresh').hidden = true; }
    // Hidden by another choice (another tab, a closed inspector): that choice stands, and Full View ends without restoring.
    if (!wanted) {
      cancelPendingStudioFocus();
      if (!fullHost.state.restoring && (designPanel?.isFullView() || workspace().classList.contains('design-studio-full'))) endDesignFullView('switch', false);
      workspace().classList.remove('design-studio-expanded', 'design-studio-full'); syncInspectorColumn(); setDesignEntering(false); designPanel?.hide(); return;
    }
    if (designPanel) { designPanel.show(); return; }
    // The Studio module is still loading: the tab says so (mounting replaces this), so it is never a blank panel.
    if (!panel.childElementCount) panel.innerHTML = '<div class="design-loading" role="status" aria-live="polite">Loading design studio…</div>';
    ensureDesignPanel().then(() => { if (designWanted() && !fullHost.state.staging) designPanel?.show(); }, report);
  }
  /** Imports and mounts the Studio, hidden, without touching the inspector or the workspace layout: a cold Full View
   *  waits on this first, so whatever is on screen (the thread, the Changes panel) stays painted while the module loads. */
  function ensureDesignPanel(): Promise<void> {
    designLoading ??= import('./design-canvas').then(({ mountDesignCanvas, mergeDesignCommentPrompt }) => {
      if (designPanel) return;
      designPanel = mountDesignCanvas($('#design-panel'), {
        call: <T>(command: string, values?: Record<string, unknown>) => ownSaves.track(command, values, () => call<T>(command, values)),
        notify, notifyError,
        isArchived: sessionId => state.sessions.some(task => task.id === sessionId && task.archived),
        onExpandChange: expanded => workspace().classList.toggle('design-studio-expanded', expanded && state.inspector && state.inspectorTab === 'design' && !inspector.suppressed()),
        onFullViewChange: designFullViewChanged,
        onEntranceChange: setDesignEntering,
        // The path tracks route changes. Studio gets the checkout identity from its read snapshots.
        context: () => state.projectId ? { projectId: state.projectId, sessionId: state.sessionId || null, checkoutKey: deps.session()?.worktreePath || deps.projectPath() } : null,
        // Replace previous design-comment feedback while preserving the user’s surrounding draft.
        // From Full View the composer is hidden under the Studio: go back to the thread first, so the prompt is in view.
        compose: text => {
          if (deps.session()?.archived) return;
          if (designPanel?.isFullView()) designPanel.exitFullView(false);
          const prompt = document.querySelector<HTMLTextAreaElement>('#prompt');
          if (!prompt) return;
          prompt.value = mergeDesignCommentPrompt(prompt.value, text); prompt.dispatchEvent(new Event('input', { bubbles: true }));
          prompt.focus(); prompt.setSelectionRange(prompt.value.length, prompt.value.length);
        },
        // Studio committed a theme or width: the thread's board cards show the same placement.
        onCanvasSaved: (projectId, names) => refreshBoardEmbeds(names.length === 1 ? names[0] : undefined, projectId),
        onOpenFile: path => deps.openFile?.(path),
      });
    }).catch(error => { designLoading = undefined; throw error; });
    return designLoading;
  }
  /** Design boards live in a local checkout: threads mirrored from another computer or running in the cloud have none here. */
  function designAvailableHere(): boolean {
    const task = deps.session();
    return Boolean(state.projectId) && !state.sharedChannelId && deps.designAvailable && !task?.remoteDevice && !task?.cloud;
  }
  /** The docked inspector column is on screen (open, laid out, not closed or suppressed). */
  function inspectorColumnShown(): boolean {
    const column = document.querySelector<HTMLElement>('#inspector');
    return Boolean(column) && state.inspector && !inspector.suppressed() && !workspace().classList.contains('inspector-closed')
      && !column!.hidden && column!.getClientRects().length > 0;
  }
  /** True when a board open names a thread (`projectId`/`sessionId`) other than the focused one, or no openable thread. */
  function designOwnerMismatch(owner: { projectId?: string; sessionId?: string | null }): boolean {
    if (owner.projectId === undefined && owner.sessionId === undefined) return false;
    return owner.projectId !== state.projectId || (owner.sessionId || null) !== (state.sessionId || null);
  }
  /** Full View opened with the inspector closed keeps the closed two-column grid under its absolute overlay, so the
   *  thread never narrows for a frame; otherwise a visible inspector has its column. */
  function syncInspectorColumn(): void {
    const visible = state.inspector && !inspector.suppressed() && !state.sharedChannelId;
    if (workspace().classList.contains('design-studio-full') && designFullReturn.peek()?.inspector === false) workspace().classList.add('inspector-closed');
    else if (visible) workspace().classList.remove('inspector-closed');
  }

  /* ---------- the Design tab: its count and surfacing for a thread's own boards ---------- */
  function setDesignCount(count: number, mine = 0): void {
    const badge = document.querySelector<HTMLElement>('#design-count'), tab = designTab();
    const text = designCountBadge(count);
    if (badge) {
      badge.textContent = text;
      if (mine > 0) badge.dataset.threadBoards = 'true'; else delete badge.dataset.threadBoards;
    }
    // The unselected tab's floor holds its icon and a badge of this many characters on one line (inspector-bar.css).
    tab?.parentElement?.style.setProperty('--design-count-digits', String(text.length));
    designTabCounts = { ...designTabCounts, count, mine };
    if (!tab) return;
    tab.setAttribute('aria-label', designCountLabel(count, mine));
    renderDesignTip();
  }
  const designTab = () => document.querySelector<HTMLElement>('.inspector-tabs [data-action="tab-design"]');
  /** The tab's tooltip, with its counts. A press puts it away until the pointer leaves the tab: a native tooltip shown
   *  over the tab would otherwise linger over the Studio's toolbar (its zoom controls) that the press just opened. */
  function renderDesignTip(): void {
    const tab = designTab();
    if (!tab) return;
    const tip = designTabTip(designTabCounts.count, designTabCounts.mine, designTabCounts.open);
    tab.dataset.tip = tip;
    if (!tab.dataset.tipPressed) tab.title = tip;
    if (tab.dataset.tipWired) return;
    tab.dataset.tipWired = 'true';
    tab.addEventListener('pointerdown', () => { tab.dataset.tipPressed = 'true'; tab.removeAttribute('title'); });
    tab.addEventListener('pointerleave', () => {
      if (!tab.dataset.tipPressed) return;
      delete tab.dataset.tipPressed;
      tab.title = tab.dataset.tip ?? 'Design';
    });
  }
  /** Counts the open comments for the tooltip (a failed read leaves the last count). */
  async function syncDesignCommentCount(): Promise<void> {
    const projectId = state.projectId, sessionId = state.sessionId, seq = ++designCommentSeq;
    if (!projectId || !sessionId || !designAvailableHere()) { designTabCounts = { ...designTabCounts, open: 0 }; renderDesignTip(); return; }
    try {
      const snapshot = await call<{ comments?: { status?: string }[] }>('design_comments', { projectId, sessionId });
      if (seq !== designCommentSeq || state.sessionId !== sessionId) return;
      const open = Array.isArray(snapshot?.comments) ? snapshot.comments.filter(c => c?.status === 'open').length : 0;
      designTabCounts = { ...designTabCounts, open };
      renderDesignTip();
    } catch { /* The board count still shows; the comment clause waits for the next change. */ }
  }
  /** Counts the checkout's boards and keeps the Design tab in the strip while this thread has boards of its own. */
  async function syncThreadDesignTab(): Promise<void> {
    const sessionId = state.sessionId, projectId = state.projectId, seq = ++designTabSeq;
    void syncDesignCommentCount();
    if (!sessionId || !projectId || !designAvailableHere()) {
      // No sync runs, so none would consume a pending dismissal.
      setDesignCount(0); threadDesignBoards = undefined; return;
    }
    const [listed, ownership] = await Promise.allSettled([
        call<Artboard[]>('design_list', { projectId, sessionId }),
        call<CanvasState>('design_canvas_read', { projectId, sessionId }),
    ]);
    if (seq !== designTabSeq || state.sessionId !== sessionId) return;
    const names = listed.status === 'fulfilled' && Array.isArray(listed.value) ? listed.value.map(board => board.name) : [];
    if (listed.status === 'rejected' || ownership.status === 'rejected' || ownership.value.corrupt) {
      setDesignCount(names.length, threadDesignBoards?.sessionId === sessionId ? threadDesignBoards.mine.length : 0);
      return;
    }
    const canvas = ownership.value;
    // Only boards canvas.json attributes to this thread count: a board this thread placed is stamped with its
    // sessionId when written, while an edit to an existing project board never claims it (or reopens a closed tab).
    const placements = canonicalBoardPlacements(canvas.boards, name => findByBoardName(names, name, board => board));
    const mine = names.filter(name => placements[name]?.sessionId === sessionId);
    threadDesignBoards = { sessionId, mine };
    setDesignCount(names.length, mine.length);
    if (pendingDesignDismissals.delete(sessionId)) { rememberDesignDismissal(sessionId, mine); return; }
    if (!mine.length) return;
    const dismissed = designTabDismissed.get(sessionId);
    if (dismissed && mine.every(name => dismissed.has(name))) return;
    if (designTabDismissed.delete(sessionId)) saveDesignDismissed();
    // The thread wants its Design tab now: one Full View put in the strip stays when Full View ends.
    designFullReturn.keepTab();
    const tabs = inspector.tabs();
    if (tabs.open.includes('design')) return;
    inspector.setTabs({ open: [...tabs.open, 'design'], selected: tabs.selected }); inspector.persistTabs();
    inspector.render();
  }
  function dismissThreadDesignTab(): void {
    if (!state.sessionId) return;
    const synced = threadDesignBoards?.sessionId === state.sessionId;
    // Closed while this thread's first sync is still running: that sync fills in the boards rather than reopening the tab.
    // A transient read failure leaves ownership unknown until the next successful sync.
    if (!synced) { pendingDesignDismissals.add(state.sessionId); return; }
    rememberDesignDismissal(state.sessionId, threadDesignBoards!.mine);
  }
  function rememberDesignDismissal(sessionId: string, mine: string[]): void {
    // Re-inserted, so the thread is the most recent one kept.
    designTabDismissed.delete(sessionId);
    designTabDismissed.set(sessionId, new Set(mine));
    while (designTabDismissed.size > DESIGN_DISMISSED_MAX) designTabDismissed.delete(designTabDismissed.keys().next().value as string);
    saveDesignDismissed();
  }
  /** A `design-changed` event: cards of the event's project redraw, and the focused project's Studio and tab refresh.
   *  A save from this Studio (`origin: "studio"`, matched in `ownSaves`) skips the Studio's own refresh, since it already
   *  holds the result; comment and canvas changes never reload board cards (a Studio theme or width save redraws them
   *  through `onCanvasSaved`) or change the thread's board count. */
  function designChanged(event: unknown): void {
    const change: DesignChange = event && typeof event === 'object' ? event : {};
    const projectId = designChangeProject(change);
    // A Connect event naming only an unknown thread belongs to no project here: nothing to refresh.
    if (projectId === null) return;
    const kind = designChangeKind(change), own = ownSaves.claim(change, projectId);
    const boardsChanged = kind !== 'comments' && kind !== 'canvas';
    // Scoped to the event's project, before the focused-project check: thread tiles of another project redraw
    // their cards, and other projects keep their cached reads. The board name matches cards case-insensitively.
    if (boardsChanged) refreshBoardEmbeds(change.sessionId && change.sessionId !== state.sessionId ? undefined : designChangeBoards(change), projectId);
    if (projectId !== state.projectId) return;
    if (!own) void designPanel?.refresh();
    if (boardsChanged && kind !== 'system') void syncThreadDesignTab();
    else if (kind === 'comments') void syncDesignCommentCount();
  }
  /** The project a design change belongs to. A `{sessionId}`-only event (Connect) names another thread's project, never
   *  the focused one by default; null when that thread is unknown here. */
  function designChangeProject(change: { projectId?: string | null; sessionId?: string | null }): string | null {
    if (change.projectId) return change.projectId;
    if (!change.sessionId || change.sessionId === state.sessionId) return state.projectId;
    return state.sessions.find(task => task.id === change.sessionId)?.projectId ?? null;
  }

  /* ---------- Full View: entering and handing the inspector back ---------- */
  function designFullViewChanged(full: boolean): void {
    if (full) {
      // An open from the Studio itself has not gone through openDesignBoardNow to save the open inspector.
      if (!workspace().classList.contains('design-studio-full')) {
        designFullReturn.remember(inspectorSnapshot(), inspector.tabs().open.includes('design'));
        workspace().classList.add('design-studio-full');
      }
      return;
    }
    if (inFlightBoard) { inFlightBoard = undefined; fullHost.cancelOpens(); }
    const exit = fullHost.state.exit;
    restoreFromFullView(exit?.exit ?? 'back', exit?.fallback);
  }
  function inspectorSnapshot(): InspectorSnapshot<InspectorView, Kind> {
    return { inspector: state.inspector, tab: state.inspectorTab, suppressed: inspector.suppressed(), kind: state.selectedKind };
  }
  /** Hands the inspector back to its saved state, which can be an open overlay on a narrow window. */
  function restoreFromFullView(exit: FullViewExit, fallback?: InspectorView): void {
    setDesignEntering(false);
    const current = inspectorSnapshot();
    const { target: back, removeTab } = designFullReturn.resolve(exit, current, { designTab: 'design', emptyKind: '', fallback });
    const changed = Boolean(back && snapshotChanges(current, back));
    if (back && changed) { state.inspector = back.inspector; state.inspectorTab = back.tab; inspector.setSuppressed(back.suppressed); state.selectedKind = back.kind; }
    // The Design tab Full View added to a strip without one (the user had closed it) goes again; its dismissal stands.
    const tabs = inspector.tabs();
    if (removeTab && tabs.open.includes('design')) {
      if (state.inspectorTab === 'design') { state.inspectorTab = withoutTab(tabs, 'design', tabs.selected).selected; state.selectedKind = ''; }
      inspector.setTabs(withoutTab(tabs, 'design', state.inspectorTab)); inspector.persistTabs();
    }
    // Restored while the Full View class is still on and without motion: a closed inspector is hidden before the thread
    // widens back, so no docked panel (or its tab's content) paints for a frame, and its toggle never takes focus.
    if (changed) fullHost.during('restoring', renderInspectorInstantly);
    // Another tab was chosen (`switch`, from inside the render that showed it): the strip redraws once that render ends.
    else if (removeTab) queueMicrotask(inspector.render);
    workspace().classList.remove('design-studio-full');
    syncInspectorColumn();
  }
  /** True while Full View is on screen or flipping into it. */
  function designFullActive(): boolean {
    return Boolean(designPanel?.isFullView()) || workspace().classList.contains('design-studio-full');
  }
  /** Ends Full View, or an open still on its way into it, by `exit` (design-full-view.ts). Every exit goes through here:
   *  Escape and Back reach it through the Studio's own exit (`designFullViewChanged`). False when there was none. */
  function endDesignFullView(exit: FullViewExit, restoreFocus = true, fallback?: InspectorView): boolean {
    let ended = false;
    if (designPanel?.isFullView()) {
      fullHost.exiting(exit, fallback, () => designPanel!.exitFullView(restoreFocus));
      ended = true;
    }
    return cancelColdDesignOpen(exit, fallback) || ended;
  }
  /** While Full View's cold hold or entrance plays, the sidebar and thread stay painted beneath it (inset-shell.css),
   *  so the window never shows a bare frame; once settled they are hidden from Tab and screen readers. */
  function setDesignEntering(entering: boolean): void {
    clearTimeout(designEnteringTimer); designEnteringTimer = undefined;
    // An inspector rerender may end entrance styling while a cold open still owns its card.
    if (!entering && !inFlightBoard) markDesignOpening(null);
    workspace().classList.toggle('design-studio-entering', entering);
    if (entering) designEnteringTimer = setTimeout(() => setDesignEntering(false), DESIGN_ENTERING_MAX_MS);
  }
  function markDesignOpening(card: HTMLElement | null): void {
    if (designOpeningCard && designOpeningCard !== card) setBoardCardOpening(designOpeningCard, false);
    designOpeningCard = card;
    if (card) setBoardCardOpening(card, true);
  }
  /** Leaves Full View (and cancels one still loading) before a thread or project switch saves the departing panel. */
  function leaveDesignFullView(): void { endDesignFullView('back', false); }
  /** Cancels a Full View open still loading or verifying its checkout. The waiting open does nothing when it resumes. */
  function cancelColdDesignOpen(exit: FullViewExit = 'cancel', fallback?: InspectorView): boolean {
    if (inFlightBoard && fullHost.state.opensLoading > 0 && !workspace().classList.contains('design-studio-full')) {
      const { origin, card } = inFlightBoard;
      if (card) setBoardCardOpening(card, false);
      inFlightBoard = undefined; markDesignOpening(null); fullHost.cancelOpens(); designPanel?.cancelStage();
      if (exit === 'cancel') {
        const opener = origin.trigger?.getClientRects().length ? origin.trigger : origin.refind?.();
        opener?.focus({ preventScroll: true });
      }
      return true;
    }
    if (!workspace().classList.contains('design-studio-full') || designPanel?.isFullView()) return false;
    inFlightBoard = undefined;
    markDesignOpening(null);
    fullHost.cancelOpens();
    restoreFromFullView(exit, fallback);
    return true;
  }

  /* ---------- Full View: opening a board ---------- */
  /** Opens Design Studio in Full View on `name` (from a thread card, a tool row or the Design tab). Cold, the Studio
   *  module loads and mounts first while the window stays exactly as it was (the thread at full width, or the Changes
   *  panel painted); with an inspector column on screen the Studio then stages the board invisibly behind it (its read and
   *  height, within the hold budget), so the column never blanks; only then does the layout flip, once, into Full View. */
  async function openDesignBoard(name: string | null, origin: FullViewOriginLike = {}): Promise<void> {
    if (!designAvailableHere()) return;
    // A second open from the same card or another card embedding the same in-flight board: the first open frames it,
    // and this one leaves the first card's busy state undisturbed. Another board's open takes over (last click wins).
    const card = origin.trigger?.closest<HTMLElement>('.gu-board') ?? null;
    const checkoutId = origin.checkoutId;
    if ((card && card === designOpeningCard) || (inFlightBoard?.name === name && inFlightBoard.checkoutId === checkoutId)) return;
    markDesignOpening(card);
    const target = { name, checkoutId, origin, card };
    inFlightBoard = target;
    try { await openDesignBoardNow(name, origin, card); } finally {
      if (inFlightBoard === target) {
        inFlightBoard = undefined;
        // An entrance still playing clears the card when it settles (setDesignEntering).
        if (!workspace().classList.contains('design-studio-entering')) markDesignOpening(null);
      }
    }
  }
  async function openDesignBoardNow(name: string | null, origin: FullViewOriginLike, card: HTMLElement | null): Promise<void> {
    const seq = fullHost.cancelOpens();
    if (fullHost.state.staging) designPanel?.cancelStage();
    const sessionId = state.sessionId, projectId = state.projectId, view = state.view, fresh = deps.newTaskView();
    // Escape, a thread, project or view switch, a newer open or a new task while the open waited: nothing was shown, so
    // nothing to undo.
    const cancelled = () => seq !== fullHost.state.openSeq || state.sessionId !== sessionId || state.projectId !== projectId
      || state.view !== view || deps.newTaskView() !== fresh || !designAvailableHere();
    if (!designPanel) {
      try { await fullHost.loading(ensureDesignPanel); } catch (error) { report(error); return; }
      if (cancelled()) return;
    }
    const panel = designPanel;
    if (!panel) return;
    const staged = !!name && !panel.isFullView() && !workspace().classList.contains('design-studio-full') && inspectorColumnShown();
    if (origin.checkoutId) {
      if (!name) return;
      if (card) setBoardCardOpening(card, true, () => { cancelColdDesignOpen(); });
      // A checkout can be replaced at the same path while the card or Studio still shows its old board.
      const context = { projectId, sessionId: sessionId || null };
      const { live, unreadable } = await fullHost.loading(async () => {
        try {
          const live = await call<ArtboardSnapshot>('design_read', { ...context, name, exact: true });
          return { live };
        } catch {
          // A failed exact read cannot identify its checkout. Confirm the identity separately before using the list's error.
          const [listed, canvas] = await Promise.allSettled([
            call<Artboard[]>('design_list', context), call<CanvasState>('design_canvas_read', context),
          ]);
          const unreadable = listed.status === 'fulfilled' && canvas.status === 'fulfilled' && canvas.value.checkoutId === origin.checkoutId
            ? listed.value.find(board => board.name === name)?.error
            : undefined;
          return { unreadable };
        }
      });
      if (cancelled()) return;
      if (card) setBoardCardOpening(card, true);
      if (live?.checkoutId !== origin.checkoutId) {
        refreshBoardEmbeds(undefined, projectId);
        void designPanel?.refresh();
        void syncThreadDesignTab();
        notify(unreadable ? `${stripHiddenText(name)} could not be read: ${stripHiddenText(unreadable)}` : 'This board is no longer available in the current checkout.');
        return;
      }
      panel.prepareFullViewCheckout(origin.checkoutId);
    }
    if (staged) {
      await fullHost.loading(() => panel.stage(name, DESIGN_OPEN_HOLD_MS), true);
      if (cancelled()) { syncDesignPanel(); return; }
    }
    // A second open (a quick double Enter) finds Full View already on: it must not overwrite the inspector state saved.
    const wasFull = panel.isFullView() || workspace().classList.contains('design-studio-full');
    if (!wasFull) {
      designFullReturn.remember(inspectorSnapshot(), inspector.tabs().open.includes('design'));
      // Full layout first, so the docked tab (and a thread narrowed by it) never paints before Full View takes over.
      setDesignEntering(true);
      workspace().classList.add('design-studio-full');
    }
    inspector.setSuppressed(false); state.inspector = true; state.inspectorTab = 'design'; state.selectedKind = '';
    inspector.render();
    // Full View never took over: whatever the open changed (the inspector forced to Design) goes back as it was.
    const settle = () => { if (!panel.isFullView()) restoreFromFullView(wasFull ? 'drop' : 'cancel'); };
    // Something else holds the inspector (a shared channel): no Full View.
    if (!(state.inspector && state.inspectorTab === 'design' && !inspector.suppressed())) { settle(); return; }
    // Same task as the flip above, so no frame paints between them; the Studio's entrance hold covers its first read.
    const fullOrigin: FullViewOrigin = { ...origin, holdMs: wasFull || staged ? 0 : DESIGN_OPEN_HOLD_MS };
    panel.openFullView(name ?? undefined, fullOrigin);
    settle();
  }
  /** Finds `trigger` again after a redraw replaced it (a reply re-rendered while Full View was open): the same-named
   *  opener of the focused thread at the same position among its kind, or the last one. Cards sit in <pandacode-ui>
   *  shadow roots, tool rows in the light DOM; another thread's tile never matches. Names match exact stored casing. */
  function refindThreadOpener(trigger: HTMLElement | null | undefined, selector: string, attribute: 'board' | 'open-design-board', name: string): () => HTMLElement | null {
    const matching = (): HTMLElement[] => {
      const query = `${selector}[data-${attribute}="${CSS.escape(name)}"]`;
      const roots: ParentNode[] = [document, ...[...document.querySelectorAll('pandacode-ui')].flatMap(host => host.shadowRoot ? [host.shadowRoot] : [])];
      return roots.flatMap(root => [...root.querySelectorAll<HTMLElement>(query)]).filter(el => {
        if (!el.getClientRects().length) return false;
        const owner = boardOwner(el);
        return 'context' in owner && !designOwnerMismatch(owner.context);
      });
    };
    const index = trigger ? matching().indexOf(trigger) : -1;
    return () => { const found = matching(); return found[index] ?? found.at(-1) ?? null; };
  }
  function openDesignTab(): void {
    if (!designAvailableHere()) return;
    cancelColdDesignOpen('switch');
    cancelPendingStudioFocus();
    if (state.sessionId) pendingDesignDismissals.delete(state.sessionId);
    if (designPanel?.isFullView()) designPanel.exitFullView(false);
    const tabs = inspector.tabs();
    if (!tabs.open.includes('design')) { inspector.setTabs({ open: [...tabs.open, 'design'], selected: tabs.selected }); inspector.persistTabs(); }
    inspector.setSuppressed(false); state.inspector = true; state.inspectorTab = 'design'; state.selectedKind = ''; inspector.render();
    const focusStudio = (el: HTMLElement | null): boolean => {
      if (!el || el.hidden || el.dataset.switching) return false;
      const target = el.querySelector<HTMLElement>('.design-viewport')
        ?? el.querySelector<HTMLElement>('button:not(:disabled), [tabindex="0"]');
      if (!target) return false;
      target.focus({ preventScroll: true });
      return document.activeElement === target;
    };
    const panel = document.querySelector<HTMLElement>('#design-panel');
    if (focusStudio(panel)) return;
    const tab = designTab();
    tab?.focus({ preventScroll: true });
    if (!designWanted()) return;
    const seq = ++pendingFocusSeq;
    const handoff = () => {
      if (seq !== pendingFocusSeq || !designWanted() || fullHost.state.staging || designPanel?.isFullView()) {
        cancelPendingStudioFocus();
        return;
      }
      const currentTab = designTab();
      if (!currentTab || document.activeElement !== currentTab) {
        cancelPendingStudioFocus();
        return;
      }
      const mounted = document.querySelector<HTMLElement>('#design-panel');
      if (!mounted || mounted.hidden) {
        cancelPendingStudioFocus();
        return;
      }
      if (focusStudio(mounted)) {
        cancelPendingStudioFocus();
        return;
      }
      if (mounted.dataset.switching && !pendingFocusObserver) {
        pendingFocusObserver = new MutationObserver(() => {
          if (!mounted.dataset.switching) handoff();
        });
        pendingFocusObserver.observe(mounted, { attributes: true, attributeFilter: ['data-switching'] });
      }
    };
    if (designPanel) handoff();
    else ensureDesignPanel().then(handoff, () => { if (seq === pendingFocusSeq) cancelPendingStudioFocus(); });
  }
  function onOpenBoard(event: Event): void {
    const detail = (event as CustomEvent<OpenBoardDetail>).detail;
    // A card of another thread (an unfocused tile, even from the keyboard) never opens the focused thread's Studio.
    if (!detail || designOwnerMismatch(detail)) return;
    // A missing board has nothing for Full View to centre: its card opens the docked Design tab instead.
    if (detail.mode === 'tab') { openDesignTab(); return; }
    const theme = detail.theme === 'dark' || detail.theme === 'light' ? detail.theme : undefined;
    const rawCheckoutId = (detail as OpenBoardDetail & { checkoutId?: unknown }).checkoutId;
    const checkoutId = typeof rawCheckoutId === 'string' && rawCheckoutId ? rawCheckoutId : undefined;
    const name = normalizeBoardName(detail.name);
    const card = detail.trigger?.closest<HTMLElement>('.gu-board') ?? null;
    const trigger = card ? card.querySelector<HTMLElement>('.gu-board-open') ?? detail.trigger : detail.trigger;
    const rect = detail.sourceRect ?? card?.getBoundingClientRect();
    run(openDesignBoard(name, { rect, trigger, theme, checkoutId, fromThread: true, point: detail.point ?? null, refind: name ? refindThreadOpener(trigger, '.gu-board-open', 'board', name) : undefined }));
  }
  function onOpenBoardButton(event: MouseEvent): void {
    const button = (event.target as Element | null)?.closest?.<HTMLElement>('[data-open-design-board]');
    if (!button) return;
    event.preventDefault();
    // The second click of a double-click: the first already opens the board.
    if (event.detail >= 2) return;
    // The tool row's thread (its nearest owner container) must be the focused one.
    const owner = boardOwner(button);
    if (!('context' in owner) || designOwnerMismatch(owner.context)) return;
    const card = button.closest<HTMLElement>('.tool-trace') ?? button, name = normalizeBoardName(button.dataset.openDesignBoard);
    const point = event.detail > 0 ? { x: event.clientX, y: event.clientY } : null;
    run(openDesignBoard(name, { rect: card.getBoundingClientRect(), trigger: button, fromThread: true, point, refind: name ? refindThreadOpener(button, '.tool-trace-open-board', 'open-design-board', name) : undefined }));
  }

  /* ---------- tool rows' "Open full view" ---------- */
  /** A tool row's "Open full view" opens only where a board can: a local checkout of the focused thread. Elsewhere it is
   *  never a silent dead click: hidden where the boards are not on this computer (cloud, remote, a shared channel, no
   *  owner), disabled with a reason in another thread's tile. */
  function syncOpenBoardButtons(): void {
    openBoardSyncQueued = false;
    for (const button of document.querySelectorAll<HTMLButtonElement>('button[data-open-design-board]')) {
      const owner = boardOwner(button), context = 'context' in owner ? owner.context : null;
      const local = Boolean(context?.projectId) && !state.sharedChannelId && deps.designAvailable;
      const here = local && context !== null && !designOwnerMismatch(context);
      const hidden = !local || (here && !designAvailableHere()), disabled = !hidden && !here;
      if (button.hidden !== hidden) button.hidden = hidden;
      if (button.disabled !== disabled) button.disabled = disabled;
      const tip = disabled ? 'Open this thread to view its board in full view' : '';
      if ((button.title || '') !== tip) { if (tip) button.title = tip; else button.removeAttribute('title'); }
    }
  }
  function queueOpenBoardSync(): void {
    if (openBoardSyncQueued) return;
    openBoardSyncQueued = true;
    requestAnimationFrame(syncOpenBoardButtons);
  }
  // Lean on purpose: streaming prose adds text nodes and leaf elements on every chunk, so a sync already queued skips the
  // scan, text nodes are never inspected, and only an element with children is searched for a tool row.
  const holdsOpenBoardButton = (node: Node): boolean => node.nodeType === Node.ELEMENT_NODE
    && ((node as Element).matches('[data-open-design-board]') || ((node as Element).childElementCount > 0 && (node as Element).querySelector('[data-open-design-board]') !== null));
  const openBoardObserver = new MutationObserver(records => {
    if (openBoardSyncQueued) return;
    for (const record of records) {
      if (record.type === 'attributes') { queueOpenBoardSync(); return; }
      for (const node of record.addedNodes) if (holdsOpenBoardButton(node)) { queueOpenBoardSync(); return; }
    }
  });

  return {
    /** Registers how board cards read their boards, and the document listeners that open boards from thread cards and
     *  tool rows. Called once, where main.ts installs its other document listeners (their order is kept). */
    install(): void {
      registerBoardEmbedHost({ call, context: () => state.projectId && !state.sharedChannelId ? { projectId: state.projectId, sessionId: state.sessionId || null, checkoutKey: deps.session()?.worktreePath || deps.projectPath() || null } : null });
      document.addEventListener(OPEN_BOARD_EVENT, onOpenBoard);
      document.addEventListener('click', onOpenBoardButton);
    },
    /** The mounted Studio, if any (its Full View state, Escape handling and refresh). */
    isFullView: (): boolean => Boolean(designPanel?.isFullView()),
    /** Leaves Full View without the inspector exit bookkeeping (a project or task switch moving focus itself). */
    exitFullView: (restoreFocus = true): void => { if (designPanel?.isFullView()) designPanel.exitFullView(restoreFocus); },
    handleFullEscape: (target: EventTarget | null): boolean => Boolean(designPanel?.handleFullEscape(target)),
    discardPendingWrites: (): void => { designPanel?.discardPendingWrites(); },
    syncReadOnly: (): void => { designPanel?.syncReadOnly(); },
    refresh: (): void => { void designPanel?.refresh(); },
    syncPanel: syncDesignPanel,
    openTab: openDesignTab,
    syncThreadTab: syncThreadDesignTab,
    dismissThreadTab: dismissThreadDesignTab,
    /** No thread: no thread boards, and any in-flight count for the old thread is dropped. */
    resetThread: (): void => { threadDesignBoards = undefined; designTabSeq++; setDesignCount(0); },
    changed: designChanged,
    fullActive: designFullActive,
    endFullView: endDesignFullView,
    cancelColdOpen: cancelColdDesignOpen,
    leaveFullView: leaveDesignFullView,
    /** True only while the inspector renders instantly: no panel motion, no focus handed to its toggle. */
    instantRender: (): boolean => fullHost.state.instantRender,
    /** The strip to save while Full View holds the inspector (design-full-view.ts `storedTabs`). */
    storedTabs: (tabs: InspectorTabs): InspectorTabs => designFullReturn.storedTabs(tabs, 'design'),
    /** The inspector tab Full View will hand back, while it holds the inspector. */
    savedTab: (): InspectorView | undefined => designFullReturn.peek()?.tab,
    syncInspectorColumn,
    queueOpenBoardSync,
    /** Watches where transcripts live for tool rows and owner changes (see `queueOpenBoardSync`). */
    observe(scopes: Element[]): void {
      for (const scope of scopes) openBoardObserver.observe(scope, { childList: true, subtree: true, attributes: true, attributeFilter: Object.values(OWNER_ATTRIBUTES) });
    },
  };
}
export type DesignHostApi = ReturnType<typeof createDesignHost>;
