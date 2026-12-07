import { t } from './i18n.ts';
/* Design Studio: a task-scoped canvas of HTML artboards. This module is the orchestrator: the Studio's state, its
 * camera and docked grid, frames and audits, loading, marks and panels. History and canvas.json persistence are in
 * design-canvas-history.ts, pointer, keyboard and button input in design-canvas-input.ts, Full View in
 * design-full-view.ts, layout math, headers, the docked footer and the thread strip in design-canvas-layout.ts, panel
 * markup and prompts in design-canvas-panels.ts, frames and marks in design-canvas-frames.ts. */
import './design-canvas.css';
import { escape, icon, isImeKey } from './dom';
import { errorText } from './error-text';
import { reducedMotion, springProgress, trackSegment } from './motion';
import { artboardHeight, artboardWidth, auditArtboardDocument, safeDocumentBody, safeDefaultView, safeDocumentElement, safeElementGetAttribute, safeOwnerDocument, safeQuerySelector } from './design-tokens';
import { isCorruptCanvasError, stripHiddenText, type Artboard, type CanvasRepackResult, type ArtboardSnapshot, type Bbox, type BoardPlacementPatch, type CanvasState, type CommentsSnapshot, type DesignAudit, type DesignComment, type DesignSystemPayload, type DesignTool, type StudioPanelTab } from './design-studio-types';
import { computedBoardTheme, explicitAuthoredTheme, findByBoardName, inferBoardTheme, type BoardTheme } from './design-board-embed';
import { boardSwitcherState, createFullViewController, renderBoardSwitcher } from './design-full-view';
import { clampToRange, createDockedFooter, createHeaderPlacer, DOCKED_NARROW_WIDTH, DOCKED_STRIP_WIDTH, DOCKED_WRAP_WIDTH, dockedHeight, dockedOccupiedHeight, dockedStepY, fitThreadStrip, fitView, frameView, fullStageClearances, GAP, MAX_HEIGHT, repackNeeded, MIN_ROW_HEIGHT_PX, PROJECT_DIVIDER_PX, renderThreadStrip as renderThreadStripInto, restingRowY, revealRowY, scrollRatio, STACKED_STUDIO_MAX_WIDTH, threadFirstOrder, wrappedPositions, WRAP_HEAD_PX, WRAP_TOP_PAD, wrapRange, zoomView, type Placed, type Point, type View, type WrapRange } from './design-canvas-layout';
import { auditCardHtml, baselineAudit, combineAudit, createCommentsPanel, createLayersTree, createSystemPanel, elementLayerNode, emptyStateHtml, fitLabel, FIX_AUDIT_READ_ONLY, FIX_AUDIT_UNVERIFIED, LOADING_ARTBOARDS, listFailureHtml, type CommentPin, INSPECT_INTRO, INSPECT_UNAVAILABLE, inspectDetailsHtml, renderSuggestions as renderTokenChips, studioShell, withDesignDocPromptRefs } from './design-canvas-panels';
import { boardListHtml, boardNameError, BROKEN_TILE_HEIGHT, BROKEN_TILE_WIDTH, brokenTileHtml, brokenTileReason, createBrokenBoards, createHistoryPanel, createNameField, createStageToast, railKeydown, railSections, readingOrderNames, syncRailTabStops } from './design-canvas-rail';
import { boardAriaLabel, boxHtml, colorAlpha, commentMarksHtml, commentMoved, createBoard as createBoardElement, createDirectEdits, drawMeasurements, highlightHtml, hitAt as hitBoardAt, hoverLabel, isEditableTextElement, measureFrame, restyleFrame, selectionOf, selectorPath, showScore, writeFrame, type Board, type Pick, type Selection } from './design-canvas-frames';
import { createStudioHistory, type CanvasReplay } from './design-canvas-history';
import { bindStudioInput } from './design-canvas-input';
import { isArtboardConflict, isCanvasStale, isChangedSince, isCheckoutMissing, isNoArtboard } from './design-errors.ts';
export type { Artboard, Bbox, DesignComment } from './design-studio-types';
export { middleTruncateLabel, shareRow } from './design-canvas-layout';
export { commentPrompt, mergeDesignCommentPrompt } from './design-canvas-panels';
export { selectorPath } from './design-canvas-frames';
export { artboardWidth } from './design-tokens';

export type DesignContext = { projectId: string; sessionId: string | null; checkoutKey?: string };
type EditContext = DesignContext & { checkoutId?: string };
export type DesignHost = {
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  notify(text: string): void;
  notifyError?(text: string): void;
  context(): DesignContext | null;
  isArchived?(sessionId: string): boolean;
  /** Put a prompt in the composer without sending it. */
  compose(prompt: string): void;
  onExpandChange?(expanded: boolean): void;
  /** Full View: the Studio spans the whole workspace (`.workspace.design-studio-full`); false restores the thread. */
  onFullViewChange?(full: boolean): void;
  /** True while Full View's cold hold or entrance plays (the thread stays painted beneath); false once it settles. */
  onEntranceChange?(entering: boolean): void;
  /** A placement change (theme, width) reached `canvas.json`: board cards in threads redraw to match. */
  onCanvasSaved?(projectId: string, boards: string[]): void;
  /** Open a checkout-relative file (e.g. `DESIGN.md`) in the host's file viewer. */
  onOpenFile?(path: string): void;
};
export type DesignCanvasOptions = DesignHost;
/** `theme`: the preview theme the opening card showed; Full View shows that board in it without saving it.
 *  `holdMs`: what is left of the caller's cold-open hold budget, so the entrance hold never outlasts one total budget.
 *  `fromThread`: opened from the thread (a board card or a tool row), so the rest of that double-click is guarded;
 *  `point`: where its opening click landed (absent for a keyboard open). `refind`: finds the opener again when it was
 *  redrawn while Full View was open (a thread card re-rendered by a reply), so focus never drops to the page. */
export type FullViewOrigin = {
  rect?: DOMRect | null; trigger?: HTMLElement | null; theme?: BoardTheme; holdMs?: number; checkoutId?: string;
  fromThread?: boolean; point?: { x: number; y: number } | null; refind?: () => HTMLElement | null;
};
const MAX_RESIDENT_FRAMES = 12;
/** Below this zoom a docked comment pin is a small dot (design-canvas.css `data-pin-dot`); at or above it, the numbered pin. */
const PIN_DOT_ZOOM = .35;
/** Quiet time after the last board measure before the repack check runs (frames measure in bursts as they load). */
const REPACK_DELAY_MS = 300;
/** Said after a post while the Comment tool is on: it stays armed until Escape or another tool. */
const COMMENT_TOOL_STAYS = 'Comment tool still on: click another element, or press Escape to stop.';
/** A stacked Full View's stage keeps this share of the Studio body above its open drawer (design-canvas.css, 30%
 *  drawer); when that stage would be under FULL_SHORT_DRAWER_STAGE px, the Comments drawer starts collapsed. */
const FULL_DRAWER_STAGE_SHARE = .7, FULL_SHORT_DRAWER_STAGE = 560;
class StaleBoardRead extends Error {}

/** A task-scoped studio. Artboards are inert sandbox documents, never executable pages. */
/** The Studio's state for the checkout on show: `switchContext` starts each context from a fresh one. */
function freshCheckoutState<B, S>() {
  return {
    boards: [] as B[], fitted: false, userAdjustedView: false,
    /** An explicit zoom (buttons, keys, pinch, Ctrl/Command-scroll). Scrolling or panning the docked grid is not one: a
     *  pane resize re-zooms a scrolled grid to the new width and keeps its scroll position, and only a chosen zoom holds. */
    dockedManualZoom: false,
    selected: null as S | null, activeName: '',
    /** A listed artboard can lose its frame during a failed read. Keep its source to reconcile Undo on recovery. */
    lastKnownHtml: new Map<string, string>(),
    resetUnplacedPositions: false,
    pendingLocalHtml: new Map<string, Map<string, number>>(),
    readingLocalHtml: undefined as Map<string, Set<string>> | undefined,
    /** This context's first load has settled, and the camera has been framed (fit or focus) at least once: until then
     *  the status, board count and zoom say "loading" rather than an empty checkout at the default 50%. */
    loadedOnce: false, cameraSet: false,
    loadedCheckoutId: undefined as string | undefined,
    openingCheckoutId: undefined as string | undefined,
    checkoutError: '', checkoutMissing: false,
    confirmDeleteBoard: undefined as { name: string; modified: number } | undefined,
    lastOverflowFocus: null as 'undo' | 'redo' | 'trigger' | null,
    theme: 'light' as 'light' | 'dark', globalThemeExplicit: false,
    /** The board Full View framed on its own (not a user pan or zoom): a resize or its first measure re-centres it. */
    focusedBoardName: null as string | null,
    projectStart: undefined as B | undefined,
    dockedEndRequested: false,
    /** This thread's boards as the board list last saw them: a change re-sorts the docked grid. */
    threadBoardKey: '',
    /** Full View's view-only themes (the opening card's), never written to canvas.json; cleared when Full View ends. */
    viewThemes: new Map<string, BoardTheme>(),
    boardThemeOverridesGlobal: new Set<string>(),
    preferredFrame: undefined as B | undefined,
    unreadableRevisions: new Map<string, number>(),
    lastListedBoards: new Set<string>(),
    /** Boards this Studio deleted itself (its own `design_delete`, in flight or done): their removal is never reported as
     *  an outside change. A done entry goes once the board is listed again or Full View has let it go. */
    ownDeletes: new Map<string, 'pending' | 'done'>(),
  };
}

export function mountDesignCanvas(root: HTMLElement, host: DesignHost) {
  const isMac = typeof navigator !== 'undefined' && /mac|iphone|ipad/i.test(navigator.platform || navigator.userAgent);
  const undoHint = isMac ? '⌘Z' : 'Ctrl+Z', redoHint = isMac ? '⌘⇧Z' : 'Ctrl+Shift+Z';
  root.innerHTML = studioShell(undoHint, redoHint);
  const $ = <T extends HTMLElement>(s: string) => root.querySelector<T>(s)!;
  const viewport = $('.design-viewport'), world = $('.design-world'), empty = $('.design-empty'), list = $('.design-comments');
  const tool = (name: string) => $<HTMLButtonElement>(`[data-design="${name}"]`);
  // Keep the toolbar start (Back and the loading status) available while the rest of Studio is inert.
  const loadingRegions = [...root.querySelectorAll<HTMLElement>(':scope > :not(.design-toolbar), :scope > .design-toolbar > :not(.design-toolbar-start)')];
  const shortcut = isMac ? 'Meta+Z' : 'Control+Z', redoShortcut = isMac ? 'Meta+Shift+Z' : 'Control+Shift+Z';
  const overflow = document.createElement('div');
  overflow.className = 'design-history-overflow';
  overflow.innerHTML = `<button type="button" class="design-history-trigger" aria-haspopup="menu" aria-expanded="false" aria-label="More actions" title="More actions">${icon('more')}</button>
    <div class="design-history-menu" role="menu" aria-label="More actions" tabindex="-1" hidden>
      <button type="button" role="menuitem" aria-label="Undo" aria-keyshortcuts="${shortcut}" tabindex="-1" disabled>${icon('undo')}<span>Undo</span><kbd>${undoHint}</kbd></button>
      <button type="button" role="menuitem" aria-label="Redo" aria-keyshortcuts="${redoShortcut}" tabindex="-1" disabled>${icon('redo')}<span>Redo</span><kbd>${redoHint}</kbd></button>
      <button type="button" role="menuitem" data-menu="rename" tabindex="-1" disabled>${icon('edit')}<span>Rename…</span></button>
      <button type="button" role="menuitemcheckbox" data-menu="expand" data-menu-docked aria-checked="false" tabindex="-1">${tool('expand').innerHTML}<span>Widen pane</span><span class="design-menu-check" aria-hidden="true">${icon('check')}</span></button>
      <button type="button" role="menuitemcheckbox" data-menu="inspector" data-menu-docked aria-checked="true" tabindex="-1">${icon('panel')}<span>Panels</span><span class="design-menu-check" aria-hidden="true">${icon('check')}</span></button>
    </div>`;
  tool('redo').after(overflow);
  const historyTrigger = $<HTMLButtonElement>('.design-history-trigger'), historyMenu = $('.design-history-menu');
  historyMenu.id = `design-history-${crypto.randomUUID()}`;
  historyTrigger.setAttribute('aria-controls', historyMenu.id);
  const historyItems = [...historyMenu.querySelectorAll('button')];
  /** The menu's items a keyboard reaches: enabled and shown (Widen pane and Panels show only in a narrow docked pane). */
  const reachableItems = () => historyItems.filter(item => !item.disabled && item.getClientRects().length > 0);
  /** Narrow and docked, Widen pane and Panels leave the toolbar for the … menu (design-canvas.css): its items mirror the
   *  toolbar toggles' state and press them. */
  const dockedItems = [...historyMenu.querySelectorAll<HTMLButtonElement>('[data-menu-docked]')];
  function syncDockedItems(): void {
    for (const item of dockedItems) {
      const source = tool(item.dataset.menu!);
      item.setAttribute('aria-checked', String(source.getAttribute('aria-pressed') === 'true'));
      item.disabled = source.disabled || source.hidden;
    }
  }
  // ← / → on the stacked Full View's switcher step boards too: WebKit's default Tab order skips buttons, so moving
  // between Previous and Next never depends on it.
  const switcher = $('.design-board-switcher');
  switcher.addEventListener('keydown', event => {
    if (isImeKey(event) || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    const step = switcher.querySelector<HTMLButtonElement>(`[data-step="${event.key === 'ArrowLeft' ? 'prev' : 'next'}"]`);
    if (!step || step.disabled) return;
    event.preventDefault(); event.stopPropagation();
    step.focus({ preventScroll: true }); step.click();
  });
  const syncDockedFooter = createDockedFooter($('.design-dock-footer'), $('.design-tool-dock'), $<HTMLButtonElement>('.design-docked-more'), viewport);
  const placeBoardHeaders = createHeaderPlacer<Board>();
  const projectDivider = $('.design-project-divider'), threadDivider = $('.design-thread-divider'), moreBelow = $('.design-more-below');
  /** A broken board's docked-grid placeholder: laid out like a board, drawn by `syncBrokenTiles`. */
  type BrokenTile = Placed & { error: string; el: HTMLElement };
  let brokenTiles: BrokenTile[] = [];
  let view: View = { x: 40, y: 70, z: .5 };
  /** Everything scoped to the checkout on show (`freshCheckoutState`): `switchContext` replaces it in one assignment. */
  let cs = freshCheckoutState<Board, Selection>();
  let staleRecheckQueued = false;
  let visible = false, stale = true, contextKey = '', loading: Promise<void> | null = null;
  let renderedContext: DesignContext | null = null, viewGen = 0;
  let archived = false;
  let mode: DesignTool = 'select', tab: StudioPanelTab = 'comments', expanded = false;
  let inspectorBoardName: string | undefined, inspectorBeforeCollapse: boolean | undefined;
  let userToggledInspectorRail = false;
  /** Docked-narrow grid positions, on screen only; null uses each board's saved x/y. */
  let wrap: Map<Placed, Point> | null = null, wrapKey = '', wrapZoom = 1, measuredHead = 0;
  /** The docked thread strip's `+N more` state, reset when the Studio shows another thread. */
  let threadStripExpanded = false, threadStripSession: string | null = null;
  /** The thread's boards the strip last drew, so a pane crossing DOCKED_NARROW_WIDTH can redraw (or drop) it. */
  let threadStripBoards: Board[] = [], threadStripRepeats = false, threadStripKey = '';
  const inferredThemeOf = (name: string): BoardTheme | undefined => {
    const board = findBoard(name);
    if (board) return board.explicitTheme ?? board.computedTheme ?? board.sourceTheme;
    const html = cs.lastKnownHtml.get(name);
    return html ? (explicitAuthoredTheme(html) ?? inferBoardTheme(html, sys.current().tokens.colors, sys.current().tokens.extra)) : undefined;
  };
  const globalThemeOf = (name: string): BoardTheme | undefined =>
    cs.globalThemeExplicit && !cs.boardThemeOverridesGlobal.has(name) ? cs.theme : undefined;
  const themeOf = (name: string): BoardTheme =>
    (full.isOn() ? cs.viewThemes.get(name) : undefined) ?? globalThemeOf(name) ?? placementOf(name)?.theme ?? inferredThemeOf(name) ?? cs.theme;
  const frameRecency = new Map<Board, number>();
  /** The docked pane's resident frames, kept through Full View (as room allows) so leaving it shows them at once rather
   *  than re-parsing every docked thumbnail during the exit. */
  let dockedResident = new Set<Board>();
  /** Listed boards the last read could not load (the rail's error rows), and the failure toasts already shown. */
  const broken = createBrokenBoards();
  /** The inline name field New artboard and Rename open (design-canvas-rail.ts). */
  const nameField = createNameField(root);
  let frameClock = 0, reloadRequested = false, focusFrame: number | undefined;
  const settlingPins = new WeakMap<CommentPin, Promise<boolean>>();
  /** The System tab: the design system as last read, saved or edited, and its editor (design-canvas-panels.ts). */
  const sys = createSystemPanel<EditContext>({
    editor: $('.design-system-editor'), tool, call: (command, values) => host.call(command, values), notify: text => host.notify(text),
    announce: text => announce(text),
    fail: (message, error) => fail(message, error), editContext: () => editContext(), readArgs: context => readArgs(context), ipcArgs: context => ipcArgs(context),
    viewGen: () => viewGen, currentView: gen => currentView(gen), checkout: () => cs.loadedCheckoutId, adoptCheckout: id => { cs.loadedCheckoutId ??= id; },
    readOnly: () => readOnly(), unverified: () => !!cs.checkoutError, applyTokens: () => applyTokens(), refresh: () => { void refresh(); }, renderStatus: () => renderStatus(),
    forgetStaticAudits: () => { for (const b of cs.boards) { b.staticAuditKey = undefined; b.staticAudit = undefined; } },
    openFile: path => host.onOpenFile?.(path),
  });
  /** The active board's semantic layers (design-canvas-panels.ts). */
  const layers = createLayersTree({
    tree: $('.design-layer-tree'), title: $('.design-layer-name'),
    active: () => { const b = active(); return b && { name: b.name, doc: b.frame.contentDocument }; },
    selected: () => cs.selected?.element,
    hover: element => { const b = active(); if (element && b) hover(selectionOf(b, element)); else clearHover(); },
    unavailable: () => cs.checkoutMissing,
  }, selectorPath);
  /** The Studio's Undo toast, bottom centre of the stage (design-canvas-rail.ts): its Undo is the toolbar's. */
  const stageToast = createStageToast($('.design-stage'), () => { void history.travel(false); });
  /** Comments, the pinned element and its unsent draft (design-canvas-panels.ts). */
  const notes = createCommentsPanel<EditContext>({
    list, send: tool('send'), sendText: $('.design-send-label'), call: (command, values) => host.call(command, values),
    notify: text => host.notify(text), notifyError: text => (host.notifyError ?? host.notify)(text), fail: (message, error) => fail(message, error),
    editContext: () => editContext(), readArgs: context => readArgs(context), ipcArgs: context => ipcArgs(context), viewGen: () => viewGen,
    currentView: gen => currentView(gen), stillTargets: context => stillTargetsCheckout(context), checkout: () => cs.loadedCheckoutId,
    refresh: () => { void refresh(); }, readOnly: () => readOnly(), pinState, preparePin,
    targetLabel: pin => elementLayerNode(findBoard(pin.artboard)?.frame.contentDocument, pin.selector),
    systemDirty: () => sys.dirty(), record: entry => history.record(entry),
    announce: text => announce(text), undoToast: text => stageToast.show(text, `Undo (${undoHint})`), undoHint, focusCanvas: () => viewport.focus({ preventScroll: true }), changed: () => { paintMarks(); renderBoardList(); syncFullInspectorRail(); },
    posted: () => mode === 'comment' ? COMMENT_TOOL_STAYS : undefined,
    unavailable: () => cs.checkoutMissing, unverified: () => !!cs.checkoutError, hasBoards: () => cs.lastListedBoards.size > 0,
    loading: () => !!contextKey && !cs.loadedOnce && !cs.checkoutError, movedSince,
  });
  /** In-place text, Quick style and the kept text draft (design-canvas-frames.ts). */
  const edits = createDirectEdits<DesignContext>({
    world, viewport, recovery: $('.design-text-recovery'), tool, call: callWithLocalHtml, fail: (message, error) => fail(message, error),
    boards: () => cs.boards, posOf: b => posOf(b), visible: () => visible, editContext: () => editContext(), readArgs: context => readArgs(context), ipcArgs: context => ipcArgs(context),
    viewGen: () => viewGen, currentView: gen => currentView(gen), rewrite: (b, html, revision, expectedModified) => {
      rewriteBoard(b, html, revision);
      history.rewritten(b.name, expectedModified, revision.modified);
    },
    record: entry => history.record(entry), refresh: () => refresh(),
  });
  /** Undo/redo and canvas.json persistence (design-canvas-history.ts). */
  const history = createStudioHistory({
    call: callWithLocalHtml, onCanvasSaved: (projectId, names) => host.onCanvasSaved?.(projectId, names), tool,
    boards: () => cs.boards, editContext: () => editContext(), ipcArgs: context => ipcArgs(context), keyOf: context => keyOf(context), currentKey: () => keyOf(args()),
    viewGen: () => viewGen, currentView: gen => currentView(gen), stillTargets: context => stillTargetsCheckout(context), placementSaveChanged: () => renderCanvasRecovery(),
    fail: (message, error) => fail(message, error), historyButtonsChanged: () => { syncHistoryMenu(); historyPanel?.render(); },
    toastStale: () => stageToast.hide(),
    notify: text => (host.notifyError ?? host.notify)(text), announce: text => announce(text), undoHint, notes, setTab: next => setTab(next),
    rewrite: rewriteBoard,
    fullViewOpenId: () => full.openId(), setTheme: (cardThemes, boardOverrides) => {
      if (cardThemes) {
        cs.viewThemes.clear();
        if (full.isOn()) for (const [name, tone] of cardThemes) cs.viewThemes.set(name, tone);
      }
      if (boardOverrides) {
        cs.boardThemeOverridesGlobal.clear();
        for (const name of boardOverrides) cs.boardThemeOverridesGlobal.add(name);
      }
    }, syncTheme: () => syncTheme(), refresh: () => refresh(), layout: () => layout(), applyTokens: () => applyTokens(),
    measure: b => measure(b), syncFrameResidency: () => syncFrameResidency(), focusBoard: b => focusBoard(b),
    renameBoard: async (from, to, expectedModified) => {
      const moved = await moveBoard(from, to, viewGen, expectedModified);
      return moved && { name: moved.name, modified: moved.modified };
    },
  });
  /** Full View's History tab (design-canvas-rail.ts): the undo/redo steps and agents' writes, newest first. */
  const historyPanel = createHistoryPanel($('.design-history'), { timeline: () => history.timeline(), travelTo: entry => history.travelTo(entry), restoreAgentWrite: id => history.restoreAgentWrite(id), comments: () => notes.all() }, () => readOnly() || !!cs.checkoutError);
  /** The Studio's state and calls as Full View and the input handlers reach them. */
  const studioHost: DesignHost = {
    ...host,
    compose: prompt => host.compose(withDesignDocPromptRefs(prompt, Boolean(sys.current().hasDesignDoc))),
  };
  const studio = {
    root, viewport, world, tool, $, host: studioHost, notes, sys, layers, edits, history, get viewThemes() { return cs.viewThemes; },
    get boards() { return cs.boards; }, get wrap() { return wrap; }, get visible() { return visible; }, get loading() { return !!loading; },
    get needsRefresh() { return stale || contextKey !== keyOf(args()); }, get cameraSet() { return cs.cameraSet; }, get fitted() { return cs.fitted; },
    get expanded() { return expanded; }, get mode() { return mode; }, get tab() { return tab; }, get fullView() { return full.isOn(); },
    get view() { return view; }, set view(next: View) { view = next; },
    get selected() { return cs.selected; }, set selected(next: Selection | null) { cs.selected = next; },
    get activeName() { return cs.activeName; }, set activeName(next: string) { cs.activeName = next; },
    get userAdjustedView() { return cs.userAdjustedView; }, set userAdjustedView(next: boolean) { cs.userAdjustedView = next; },
    get dockedManualZoom() { return cs.dockedManualZoom; }, set dockedManualZoom(next: boolean) { cs.dockedManualZoom = next; },
    get focusedBoardName() { return cs.focusedBoardName; }, set focusedBoardName(next: string | null) { cs.focusedBoardName = next; },
    show: () => api.show(), active, themeOf, findBoard: (name: string) => findBoard(name), refresh, focusBoard, fit, place, stopFocus, layout, applyTokens, syncTheme,
    syncFullFocus, setExpanded, renderBoardList, syncFrameResidency, say, emptyText: () => empty.textContent ?? '', announce: (text: string) => announce(text),
    guardOpen: (guard: Parameters<typeof input.guardOpen>[0]) => input.guardOpen(guard), onFullKey: (event: KeyboardEvent) => input.onFullKey(event),
    openComment: (id: string) => { setTab('comments'); notes.reveal(id); },
    hitAt: (x: number, y: number) => hitAt(x, y), hover, clearHover, userMoved, clampWrapView: (next: View) => clampWrapView(next), clampReadingView: (next: View, b: Board) => clampReadingView(next, b, vp()), zoom, scrollDockedGrid,
    snapDockedGrid: (startY: number, intent: number) => restDockedGrid(true, startY, intent), keyboardPanView,
    renderInspector, renderSuggestions: () => renderSuggestions(), paintMarks, pinComment, select, setMode, setTab, setInspectorOpen, syncCommentsPanel,
    setBoardEntry, syncFullBoard,
    /** History is Full View's only tab: the docked pane goes back to Comments, leaving the inspector as it is. */
    openFullView, exitFullView: () => { full.exit(); restDockedGrid(); },
    dockedOrder: () => (wrap ? [...cs.boards].sort((a, b) => posOf(a).y - posOf(b).y || posOf(a).x - posOf(b).x) : null),
    revealRowY: (b: Board) => revealRowY(view.y, { ...posOf(b), width: b.width, height: dockedFootprint(b) }, dockedSpots(), view.z, vp(), headHeight()),
    deleteBroken: (name: string) => { void deleteBroken(name); },
    promptNewBoard: (anchor: HTMLElement) => promptNewBoard(anchor),
    closeNameField: () => { const open = nameField.isOpen(); nameField.close(); return open; },
    setPreviewTheme, toggleBoardTheme, resetLayout: () => resetLayout(), recoverPlacementSave,
    toggleThreadStrip: () => { threadStripExpanded = !threadStripExpanded; renderBoardList(); syncFrameResidency(); }, fail: (message: string, error: unknown) => fail(message, error),
  };
  /** Full View (design-full-view.ts `createFullViewController`). */
  const full = createFullViewController<Board>(studio);
  /** Every listener (design-canvas-input.ts). */
  const input = bindStudioInput(studio);

  function openFullView(boardName?: string, origin?: FullViewOrigin): void {
    const expected = origin?.checkoutId, current = cs.loadedCheckoutId;
    if (expected && current && expected !== current) {
      host.notify('This board is no longer available in the current checkout.');
      void refresh();
      return;
    }
    full.open(boardName, origin);
    // The host verifies the card with a fresh read. On a cold open, verify Studio's first snapshot too.
    cs.openingCheckoutId = current ? undefined : expected;
  }

  /** The host has just verified the card against disk. Discard cached Studio state before staging that checkout. */
  function prepareFullViewCheckout(checkoutId: string): void {
    const key = keyOf(args());
    if (key !== contextKey || !cs.loadedCheckoutId || cs.loadedCheckoutId === checkoutId) return;
    switchContext(key, true);
    stale = true;
    if (loading) reloadRequested = true;
  }

  function syncHistoryMenu(): void {
    if (cs.checkoutError || readOnly()) tool('undo').disabled = tool('redo').disabled = true;
    historyItems[0].disabled = tool('undo').disabled;
    historyItems[1].disabled = tool('redo').disabled;
    syncRenameItem();
  }
  /** The … menu's Rename… names the active board, and is off while nothing can be renamed. */
  function syncRenameItem(): void {
    const board = active(), item = historyItems[2];
    item.disabled = !board || !!cs.checkoutError || readOnly();
    item.setAttribute('aria-label', board ? `Rename ${board.name}` : 'Rename artboard');
  }
  function closeHistoryMenu(restoreFocus = false): void {
    if (historyMenu.hidden) return;
    historyMenu.hidden = true;
    historyMenu.classList.remove('floating-menu');
    historyTrigger.setAttribute('aria-expanded', 'false');
    document.removeEventListener('pointerdown', outsideHistoryMenu, true);
    document.removeEventListener('keydown', historyMenuKeydown, true);
    if (restoreFocus) historyTrigger.focus({ preventScroll: true });
  }
  function outsideHistoryMenu(event: PointerEvent): void {
    if (!overflow.contains(event.target as Node)) closeHistoryMenu();
  }
  function historyMenuKeydown(event: KeyboardEvent): void {
    if (isImeKey(event)) {
      if (event.key === 'Enter' && historyMenu.contains(event.target as Node)) event.preventDefault();
      return;
    }
    if (event.key === 'Tab') { closeHistoryMenu(true); return; }
    if (event.key === 'Escape') {
      event.preventDefault(); event.stopPropagation(); closeHistoryMenu(true);
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp' && event.key !== 'Home' && event.key !== 'End') return;
    event.preventDefault(); event.stopPropagation();
    const enabled = reachableItems();
    const focused = enabled.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? enabled.length - 1
      : event.key === 'ArrowDown' ? (focused + 1) % enabled.length : (focused < 1 ? enabled.length - 1 : focused - 1);
    enabled[next]?.focus({ preventScroll: true });
  }
  function positionHistoryMenu(): void {
    const anchor = historyTrigger.getBoundingClientRect(), toolbar = $('.design-toolbar').getBoundingClientRect();
    const menuW = historyMenu.offsetWidth, menuH = historyMenu.offsetHeight;
    const maxLeft = Math.max(4, Math.min(toolbar.right, window.innerWidth) - menuW - 4);
    const minLeft = Math.min(maxLeft, Math.max(4, toolbar.left + 4));
    const below = anchor.bottom + 3;
    const top = below + menuH <= window.innerHeight - 4 ? below : Math.max(4, anchor.top - menuH - 3);
    // A wrapped toolbar puts Send on the row under the trigger: the menu ends short of it, never covering half of it.
    const send = $('.design-send').getBoundingClientRect();
    const coversSend = (x: number) => send.width > 0 && x < send.right && x + menuW > send.left && top < send.bottom && top + menuH > send.top;
    let left = Math.min(maxLeft, Math.max(minLeft, anchor.right - menuW));
    if (coversSend(left) && send.left - 4 - menuW >= minLeft) left = send.left - 4 - menuW;
    if (top < toolbar.bottom) historyMenu.dataset.overlapsToolbar = 'true';
    else delete historyMenu.dataset.overlapsToolbar;
    historyMenu.style.left = `${left}px`;
    historyMenu.style.top = `${top}px`;
  }
  overflow.addEventListener('focusin', event => {
    const target = event.target as HTMLElement | null;
    cs.lastOverflowFocus = target === historyItems[0] ? 'undo' : target === historyItems[1] ? 'redo' : 'trigger';
  });
  overflow.addEventListener('focusout', event => {
    const next = event.relatedTarget as Node | null;
    if (next && !overflow.contains(next)) cs.lastOverflowFocus = null;
  });
  root.addEventListener('focusin', event => {
    if (!overflow.contains(event.target as Node | null)) cs.lastOverflowFocus = null;
  });
  historyTrigger.addEventListener('keydown', event => {
    if (event.key === 'Enter' && isImeKey(event)) event.preventDefault();
  });
  historyTrigger.addEventListener('click', () => {
    if (!historyMenu.hidden) { closeHistoryMenu(true); return; }
    syncRenameItem(); syncDockedItems();
    historyMenu.hidden = false;
    historyMenu.classList.add('floating-menu');
    historyTrigger.setAttribute('aria-expanded', 'true');
    positionHistoryMenu();
    document.addEventListener('pointerdown', outsideHistoryMenu, true);
    document.addEventListener('keydown', historyMenuKeydown, true);
    (reachableItems()[0] ?? historyMenu).focus({ preventScroll: true });
  });
  for (const item of dockedItems) item.addEventListener('click', () => {
    cs.lastOverflowFocus = null;
    closeHistoryMenu(true);
    tool(item.dataset.menu!).click();
  });
  historyItems.slice(0, 2).forEach((item, index) => item.addEventListener('click', () => {
    cs.lastOverflowFocus = null;
    closeHistoryMenu(true);
    void history.travel(index === 1);
  }));
  // Rename… renames the active board, its field placed at the menu's trigger.
  historyItems[2].addEventListener('click', () => {
    cs.lastOverflowFocus = null;
    const board = active();
    closeHistoryMenu(true);
    if (board) promptRename(board.name, historyTrigger);
  });
  root.addEventListener('pointerdown', event => {
    if (readOnly() && (event.target as Element).closest('[data-board-drag]')
      && !(event.target as Element).closest('button')) event.stopPropagation();
  }, { capture: true });
  const boardListEl = $('.design-board-list');
  boardListEl.addEventListener('click', event => {
    if (root.dataset.switching) return;
    const button = (event.target as Element).closest<HTMLElement>('[data-design]');
    const boardName = button?.dataset.board;
    if (!button || !boardName || readOnly()) return;
    if (button.dataset.design === 'row-menu') {
      event.stopPropagation();
      // The row's "…" opens the same menu as a right-click, under the button at the row's trailing edge.
      const row = button.closest('.design-artboard-item')?.querySelector<HTMLElement>('[data-design="focus-board"]');
      const at = button.getBoundingClientRect();
      if (row) openRowMenu(boardName, row, { x: at.left, y: at.bottom + 2 }, button);
    } else if (button.dataset.design === 'delete-board') {
      event.stopPropagation();
      const board = cs.boards.find(item => item.name === boardName);
      if (!board) return;
      cs.confirmDeleteBoard = { name: board.name, modified: board.modified };
      renderBoardList();
      boardListEl.querySelector<HTMLElement>(`[data-design="cancel-delete-board"][data-board="${CSS.escape(boardName)}"]`)?.focus({ preventScroll: true });
    } else if (button.dataset.design === 'cancel-delete-board') {
      event.stopPropagation();
      cs.confirmDeleteBoard = undefined;
      renderBoardList();
      findDeleteButton(boardName)?.focus({ preventScroll: true });
    } else if (button.dataset.design === 'confirm-delete-board') {
      event.stopPropagation();
      void deleteReadableBoard(boardName);
    }
  });
  /** A readable row's context menu (right-click, Shift+F10, the context-menu key or the row's "…" button): Rename…,
   *  Duplicate, Open in Full View and Delete…, each running the row's own command. */
  const rowMenu = document.createElement('div');
  rowMenu.className = 'design-row-menu';
  rowMenu.setAttribute('role', 'menu');
  rowMenu.tabIndex = -1;
  rowMenu.hidden = true;
  root.append(rowMenu);
  let rowMenuFor: { name: string; row: HTMLElement; trigger?: HTMLElement } | null = null;
  const rowMenuItems = () => [...rowMenu.querySelectorAll<HTMLButtonElement>('button:not(:disabled)')];
  function closeRowMenu(restoreFocus = false): void {
    if (rowMenu.hidden) return;
    const row = rowMenuFor?.row, trigger = rowMenuFor?.trigger;
    rowMenu.hidden = true; rowMenuFor = null;
    document.removeEventListener('pointerdown', outsideRowMenu, true);
    window.removeEventListener('resize', resizedRowMenu);
    trigger?.removeAttribute('aria-expanded');
    if (!restoreFocus) return;
    if (trigger?.isConnected && trigger.getClientRects().length) trigger.focus({ preventScroll: true });
    else if (row?.isConnected) row.focus({ preventScroll: true });
  }
  function outsideRowMenu(event: PointerEvent): void { if (!rowMenu.contains(event.target as Node)) closeRowMenu(); }
  /** A resized window moves the row a menu is anchored to: the menu closes (as the … menu does) and focus returns to the row. */
  function resizedRowMenu(): void { closeRowMenu(true); }
  // A scrolled rail moves the row the same way.
  $('.design-left-rail').addEventListener('scroll', () => closeRowMenu(true), { passive: true });
  function openRowMenu(name: string, row: HTMLElement, at?: { x: number; y: number }, trigger?: HTMLElement): void {
    if (readOnly() || cs.checkoutError || !findBoard(name)) return;
    closeHistoryMenu();
    closeRowMenu();
    rowMenuFor = { name, row, trigger };
    trigger?.setAttribute('aria-expanded', 'true');
    const n = escape(name), fullView = Boolean(host.onFullViewChange) && !full.isOn();
    rowMenu.setAttribute('aria-label', `${name} actions`);
    rowMenu.innerHTML = `<button type="button" role="menuitem" tabindex="-1" data-row-action="rename" aria-label="Rename ${n}" aria-keyshortcuts="F2">${icon('edit')}<span>Rename…</span><kbd>F2</kbd></button><button type="button" role="menuitem" tabindex="-1" data-row-action="duplicate" aria-label="Duplicate ${n}">${icon('copy')}<span>Duplicate</span></button>${fullView ? `<button type="button" role="menuitem" tabindex="-1" data-row-action="full-view">${icon('expand')}<span>Open in Full View</span></button>` : ''}<button type="button" role="menuitem" tabindex="-1" data-row-action="delete">${icon('trash')}<span>Delete…</span></button>`;
    rowMenu.hidden = false;
    const box = row.getBoundingClientRect(), width = rowMenu.offsetWidth, height = rowMenu.offsetHeight;
    const x = at?.x ?? box.left + 8, y = at?.y ?? box.bottom + 2;
    rowMenu.style.left = `${Math.max(4, Math.min(window.innerWidth - width - 4, x))}px`;
    rowMenu.style.top = `${y + height <= window.innerHeight - 4 ? y : Math.max(4, y - height)}px`;
    document.addEventListener('pointerdown', outsideRowMenu, true);
    window.addEventListener('resize', resizedRowMenu);
    rowMenuItems()[0]?.focus({ preventScroll: true });
  }
  /** Duplicate from a row's menu: the rail redraws with the copy, so the menu's item is gone when the write lands.
   *  Focus follows the copy's row, or returns to the source's when no copy was made. */
  async function duplicateRow(source: Board): Promise<void> {
    const copy = history.freeName(source), gen = viewGen;
    await history.createBoard(source);
    if (!currentView(gen)) return;
    const row = (name: string) => boardListEl.querySelector<HTMLElement>(`[data-design="focus-board"][data-board="${CSS.escape(name)}"]`);
    (row(copy) ?? row(source.name) ?? viewport).focus({ preventScroll: true });
  }
  rowMenu.addEventListener('click', event => {
    const item = (event.target as Element).closest<HTMLElement>('[data-row-action]'), target = rowMenuFor;
    if (!item || !target) return;
    event.stopPropagation();
    closeRowMenu();
    const action = item.dataset.rowAction, escaped = CSS.escape(target.name);
    if (action === 'rename') promptRename(target.name, target.row.isConnected ? target.row : boardListEl, target.row.isConnected);
    else if (action === 'duplicate') { const board = findBoard(target.name); if (board) void duplicateRow(board); }
    else if (action === 'full-view') boardListEl.querySelector<HTMLButtonElement>(`[data-design="full-view-board"][data-board="${escaped}"]`)?.click();
    else boardListEl.querySelector<HTMLButtonElement>(`[data-design="delete-board"][data-board="${escaped}"]`)?.click();
  });
  rowMenu.addEventListener('keydown', event => {
    if (isImeKey(event)) { if (event.key === 'Enter') event.preventDefault(); return; }
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeRowMenu(true); return; }
    if (event.key === 'Tab') { event.preventDefault(); closeRowMenu(true); return; }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault(); event.stopPropagation();
    const items = rowMenuItems(), at = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : (at + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
    items[next]?.focus({ preventScroll: true });
  });
  boardListEl.addEventListener('contextmenu', event => {
    const row = (event.target as Element).closest<HTMLElement>('[data-design="focus-board"]');
    if (!row?.dataset.board || root.dataset.switching) return;
    event.preventDefault();
    // A keyboard context-menu key reports no pointer position: the menu opens under the row.
    openRowMenu(row.dataset.board, row, event.button === 0 && event.clientX === 0 && event.clientY === 0 ? undefined : { x: event.clientX, y: event.clientY });
  });
  boardListEl.addEventListener('keydown', event => {
    if (isImeKey(event)) return;
    const row = (event.target as Element).closest<HTMLElement>('[data-design="focus-board"]');
    // F2 renames the focused row's board; Shift+F10 or the context-menu key opens its menu.
    if (row?.dataset.board && !root.dataset.switching && !event.altKey && !event.ctrlKey && !event.metaKey
      && ((event.key === 'F2' && !event.shiftKey) || (event.key === 'F10' && event.shiftKey) || event.key === 'ContextMenu')) {
      event.preventDefault(); event.stopPropagation();
      if (event.key === 'F2') promptRename(row.dataset.board, row, true); else openRowMenu(row.dataset.board, row);
      return;
    }
    if (!root.dataset.switching && !(readOnly() && (event.key === 'Delete' || event.key === 'Backspace')) && railKeydown(boardListEl, event)) {
      event.preventDefault(); event.stopPropagation(); return;
    }
    if (event.key !== 'Escape' || !cs.confirmDeleteBoard) return;
    const target = event.target as Element | null;
    if (!target?.closest('.design-artboard-confirm')) return;
    event.preventDefault();
    event.stopPropagation();
    const { name: cancelled } = cs.confirmDeleteBoard;
    cs.confirmDeleteBoard = undefined;
    renderBoardList();
    findDeleteButton(cancelled)?.focus({ preventScroll: true });
  });

  /** The Preview control shows the active board's effective theme in both Full View and the docked Design tab — a
   *  view-only card override, a saved placement theme, or an authored theme — and says so; a click on Light or Dark overrides all. */
  function syncTheme(): void {
    syncMarkThemes();
    const board = active();
    const override = full.isOn() && board ? cs.viewThemes.get(board.name) : undefined;
    const temporary = board && globalThemeOf(board.name);
    const saved = board && !override && !temporary ? placementOf(board.name)?.theme : undefined;
    const authored = board && !override && !saved && !temporary ? inferredThemeOf(board.name) : undefined;
    const shown = override ?? (board ? themeOf(board.name) : cs.theme);
    for (const t of ['light', 'dark']) tool(t).setAttribute('aria-pressed', String(shown === t));
    const group = $('.design-theme');
    const toneLabel = shown === 'dark' ? 'Dark' : 'Light';
    const label = override
      ? `Preview theme: ${toneLabel} from the thread card`
      : saved
        ? `Preview theme: ${toneLabel} saved for ${board!.name}`
        : authored
          ? `Preview theme: ${toneLabel} authored by ${board!.name}`
          : 'Preview theme';
    const title = override
      ? `Showing ${board!.name} in ${override} as in the thread card. Choose Light or Dark to change the preview.`
      : saved
        ? `Showing ${board!.name} in its saved ${saved} theme. Choose Light or Dark to change the preview.`
        : authored
          ? `Showing ${board!.name} in its authored ${authored} theme. Choose Light or Dark to override the preview.`
          : '';
    group.setAttribute('aria-label', label);
    group.title = title;
    group.toggleAttribute('data-card-override', !!override);
    trackSegment(group, tool(shown));
    syncBoardLabels();
    refreshPin();
  }
  function syncBoardLabels(): void {
    const canOpen = Boolean(host.onFullViewChange) && !full.isOn();
    for (const b of cs.boards) {
      const label = boardAriaLabel(b.name, canOpen);
      if (b.el.getAttribute('aria-label') !== label) b.el.setAttribute('aria-label', label);
    }
  }
  /** A toolbar preview is view-only (including when it replaces the opening card's theme): it never enters undo/redo
   *  or History, and changes no file. */
  function setPreviewTheme(next: BoardTheme): void {
    if (!cs.loadedOnce || cs.checkoutError) return;
    cs.viewThemes.clear(); cs.boardThemeOverridesGlobal.clear();
    cs.theme = next;
    cs.globalThemeExplicit = true;
    syncTheme(); layout(); applyTokens();
  }
  function toggleBoardTheme(b: Board): void {
    if (!editContext()) return;
    const next = themeOf(b.name) === 'light' ? 'dark' : 'light';
    const beforeViewThemes = new Map(cs.viewThemes), beforeBoardOverrides = new Set(cs.boardThemeOverridesGlobal);
    cs.viewThemes.delete(b.name);
    if (cs.globalThemeExplicit) cs.boardThemeOverridesGlobal.add(b.name);
    history.remember(b, { theme: next }, undefined, {
      beforeViewThemes, afterViewThemes: new Map(cs.viewThemes),
      beforeBoardOverrides, afterBoardOverrides: new Set(cs.boardThemeOverridesGlobal),
      fullViewOpenId: full.isOn() ? full.openId() : undefined,
    });
    syncTheme();
  }

  /* ---------- context ---------- */
  const readArgs = (context: DesignContext) => ({ projectId: context.projectId, sessionId: context.sessionId });
  const ipcArgs = (context: EditContext) => {
    const expectedCheckout = context.checkoutId ?? context.checkoutKey;
    return { ...readArgs(context), ...(expectedCheckout ? { expectedCheckout } : {}) };
  };
  const routeOf = (context: DesignContext) => JSON.stringify([context.projectId, context.sessionId]);
  const keyOf = (context: DesignContext | null) => context ? JSON.stringify([context.projectId, context.sessionId, context.checkoutKey ?? '']) : '';
  const checkoutByRoute = new Map<string, string>();
  function args(): DesignContext | null {
    const context = host.context();
    if (!context) return null;
    checkoutByRoute.set(routeOf(context), keyOf(context));
    return { ...context };
  }
  function stillTargetsCheckout(context: DesignContext): boolean {
    args();
    const key = keyOf(context);
    return !readOnly(context) && !(cs.checkoutError && key === contextKey) && checkoutByRoute.get(routeOf(context)) === key;
  }
  const currentView = (gen: number) => gen === viewGen && contextKey === keyOf(args());
  function readOnly(context = host.context()): boolean {
    return !!context?.sessionId && !!host.isArchived?.(context.sessionId);
  }
  function editContext(): EditContext | null {
    return !cs.checkoutError && !readOnly() && renderedContext && keyOf(renderedContext) === contextKey && currentView(viewGen) ? { ...renderedContext, checkoutId: cs.loadedCheckoutId } : null;
  }
  function syncReadOnly(): void {
    const next = readOnly();
    if (archived === next) return;
    archived = next;
    root.toggleAttribute('data-read-only', archived);
    if (archived) {
      if (renderedContext && keyOf(renderedContext) === keyOf(host.context())) history.discardPending({ ...renderedContext, checkoutId: cs.loadedCheckoutId });
      cs.confirmDeleteBoard = undefined;
      input.reset();
      edits.cancel();
      sys.cancelExtraction(false);
      if (mode === 'comment') setMode('select', false);
    }
    setCheckoutControls(cs.loadedOnce && !cs.checkoutError);
    // An empty canvas showing the invitation says read-only instead once the thread is archived (and invites again when
    // it is not): the host flips this state without a re-read.
    if (!empty.hidden && cs.loadedOnce && !cs.checkoutError && !cs.boards.length) sayEmpty();
    renderCanvasRecovery(); renderInspector(); renderStatus(); sys.render(); notes.render();
  }
  const fail = (message: string, error: unknown) => (host.notifyError ?? host.notify)(`${message}: ${errorText(error)}`);
  const announce = (text: string) => { $('.design-announcement').textContent = text; };
  function active(): Board | undefined { return cs.boards.find(b => b.name === cs.activeName) ?? threadFirstOrder(cs.boards, threadBoards())[0]; }
  /** History has already assigned placement keys to their live boards. */
  const placementOf = (name: string) => history.canvas().boards[name];
  /** Full View requests carry the exact filename from the board list or the normalized embed. */
  const findBoard = (name: string | null | undefined): Board | undefined =>
    cs.boards.find(b => b.name === name);
  /** Comments found moved since they were made (`commentMoved`), by the revision of the board they were judged on. A
   *  board's document is read when its frame loads and released when the frame goes, so the verdict is kept for as long as
   *  the board holds that revision; a saved board is judged again. */
  const movedComments = new Map<string, number>();
  /** Whether `c`'s element is gone from its board: judged when the board's document is loaded, else remembered for the
   *  board's current revision. Pins and rows then say "Moved since comment" (`commentMarksHtml`, the Comments panel). */
  function movedSince(c: DesignComment): boolean {
    const b = findBoard(c.artboard);
    if (!b) return false;
    if (b.frame.contentDocument) {
      if (commentMoved(c, b)) movedComments.set(c.id, b.modified);
      else movedComments.delete(c.id);
    }
    return movedComments.get(c.id) === b.modified;
  }

  /* ---------- camera and layout ---------- */
  /** `floored`: the stacked Full View's viewport ends above the tool dock's floor strip (design-canvas.css). */
  const vp = () => {
    const stacked = root.clientWidth <= STACKED_STUDIO_MAX_WIDTH;
    return { width: viewport.clientWidth, height: viewport.clientHeight, stacked, floored: stacked && root.dataset.full === 'true' };
  };
  /** Full View framing one board on its own hides every other board, so no neighbour shows as a cropped sliver;
   *  free panning, Fit or exit hands the whole canvas back. */
  function syncFullFocus(): void {
    const framed = full.isOn() && !!cs.focusedBoardName && active()?.name === cs.focusedBoardName;
    if (framed) world.dataset.fullFocus = 'true'; else delete world.dataset.fullFocus;
    // Comment pins, picks, selection and hover boxes are the world's own children: each follows its board.
    for (const mark of world.querySelectorAll<HTMLElement>(':scope > [data-board]:not(.design-board)')) mark.toggleAttribute('data-full-active', fullMarkActive(mark.dataset.board));
    syncBoardLabels();
  }
  function fullMarkActive(name: string | undefined): boolean { return !!name && name === cs.focusedBoardName; }
  function place(): void {
    syncWrap(); syncFullFocus();
    world.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.z})`;
    world.style.setProperty('--inverse', String(1 / view.z));
    renderZoom();
    viewport.style.setProperty('--grid-x', `${view.x}px`);
    viewport.style.setProperty('--grid-y', `${view.y}px`);
    viewport.style.setProperty('--grid-step', `${Math.max(10, 20 * view.z)}px`);
    placeHeaders(); syncMarkPins(); syncPinPreviews(); syncFrameResidency(); syncDockedFooter(rangeAt(view.z), view.y); syncMoreBelow();
  }
  /** Stacked Full View: a board running past the stage's bottom fades out there and says "More below", so its first
   *  screen never reads as the whole board. */
  function syncMoreBelow(): void {
    const size = vp(), board = full.isOn() && size.stacked ? readingBoard() ?? active() : undefined;
    const { bottomClear } = fullStageClearances(size.height, size.stacked, size.floored);
    const more = !!board && view.y + (board.y + board.height) * view.z > size.height - bottomClear + 1;
    if (more) viewport.style.setProperty('--more-below-bottom', `${bottomClear}px`);
    // The fade is the board's own surface (a light board under a dark app theme fades to white, never a dark band).
    const surface = more && board ? boardSurface(board) : undefined;
    if (surface && board) {
      const left = Math.max(0, view.x + board.x * view.z), right = Math.min(size.width, view.x + (board.x + board.width) * view.z);
      moreBelow.style.setProperty('--more-below-surface', surface);
      moreBelow.style.setProperty('--more-below-left', `${left}px`);
      moreBelow.style.setProperty('--more-below-width', `${Math.max(0, right - left)}px`);
    } else for (const name of ['--more-below-surface', '--more-below-left', '--more-below-width']) moreBelow.style.removeProperty(name);
    moreBelow.toggleAttribute('data-board-surface', !!surface);
    viewport.toggleAttribute('data-more-below', more);
    moreBelow.hidden = !more;
  }
  /** The opaque colour `b` paints behind its content (its page's body or root background, else its frame's), or
   *  undefined when none is readable yet. */
  function boardSurface(b: Board): string | undefined {
    const doc = b.frame.contentDocument, view = doc && safeDefaultView(doc);
    if (doc && view) {
      for (const el of [safeDocumentBody(doc), safeDocumentElement(doc)]) {
        const color = el ? view.getComputedStyle(el).backgroundColor : '';
        if (color && colorAlpha(color) >= 1) return color;
      }
    }
    const own = getComputedStyle(b.frame).backgroundColor;
    return colorAlpha(own) >= 1 ? own : undefined;
  }
  /** The docked footer's More cue's action: one step (most of a pane) further down the grid, never past its last row. */
  function scrollDockedGrid(): void {
    if (!wrap || !cs.boards.length) return;
    userMoved();
    // One step down from where the camera is, ending on a row's name line.
    const from = clampWrapView(view), step = Math.max(120, viewport.clientHeight * .7);
    moveView({ ...from, y: dockedStepY(from.y, step, dockedSpots(), from.z, vp(), headHeight()) });
  }
  function renderZoom(): void {
    const empty = cs.loadedOnce && !cs.boards.length;
    const known = empty || cs.cameraSet;
    const percentage = empty ? '100%' : known ? `${Math.round(view.z * 100)}%` : '…';
    for (const name of ['out', 'fit', 'in'] as const) tool(name).disabled = empty;
    tool('fit').textContent = percentage;
    tool('fit').setAttribute('aria-label', known ? fitLabel(percentage) : t('Fit artboards'));
  }
  function stopFocus(): void {
    input.cancelWheelSettle();
    if (focusFrame !== undefined) cancelAnimationFrame(focusFrame);
    focusFrame = undefined;
  }
  function moveView(next: View): void {
    stopFocus();
    if (reducedMotion() || !document.documentElement.hasAttribute('data-ready')) { view = next; place(); return; }
    const from = { ...view }, spring = springProgress({ response: .18, damping: 1 }), start = performance.now();
    const dockedViewport = wrap ? vp() : null;
    const frame = (now: number) => {
      // A frame can run before the ResizeObserver on the resize's first paint. Leave the old grid for it to reframe.
      if (dockedViewport && (viewport.clientWidth !== dockedViewport.width || viewport.clientHeight !== dockedViewport.height)) {
        focusFrame = undefined;
        return;
      }
      // A first frame stamped before `start` (rAF reports the frame's start time) must never index samples[-1].
      const progress = Math.max(0, Math.min(1, (now - start) / spring.duration)), sample = spring.samples[Math.min(spring.samples.length - 1, Math.floor(progress * (spring.samples.length - 1)))];
      view = { x: from.x + (next.x - from.x) * sample, y: from.y + (next.y - from.y) * sample, z: from.z + (next.z - from.z) * sample }; place();
      if (progress < 1) focusFrame = requestAnimationFrame(frame); else { focusFrame = undefined; view = next; place(); }
    };
    focusFrame = requestAnimationFrame(frame);
  }
  function zoom(factor: number, px = viewport.clientWidth / 2, py = viewport.clientHeight / 2): void {
    if (!cs.boards.length) return;
    const reading = readingBoard(), next = zoomView(view, factor, px, py);
    stopFocus(); userMoved(!!reading); cs.dockedManualZoom = true;
    view = reading ? clampReadingView(next, reading, vp()) : next;
    place(); clearHover();
  }
  function userMoved(keepFraming = false): void {
    cs.userAdjustedView = true;
    if (wrap) cs.dockedEndRequested = false;
    if (!keepFraming) cs.focusedBoardName = null;
    syncFullFocus();
  }
  function setExpanded(on: boolean): void {
    expanded = on;
    tool('expand').setAttribute('aria-pressed', String(on));
    host.onExpandChange?.(on);
    if (visible) resizeFrame ??= requestAnimationFrame(resizeViewport);
  }
  const posOf = (b: Placed): Point => wrap?.get(b) ?? b;
  /** The height a board shows at: its first screen in the docked grid, the whole board everywhere else. */
  const shownHeight = (b: Board): number => wrap ? Math.max(dockedHeight(b), MIN_ROW_HEIGHT_PX / wrapZoom) : b.height;
  const dockedFootprint = (b: Board): number => dockedOccupiedHeight(shownHeight(b), wrapZoom);
  function dockedSidebar(): boolean {
    const viewportWidth = viewport.clientWidth;
    return !full.isOn() && viewportWidth > 0 && viewportWidth < DOCKED_WRAP_WIDTH;
  }
  function dockedNarrow(): boolean {
    return dockedSidebar() && cs.boards.length > 0 && cs.boards.length + broken.all().length > 1;
  }
  const dockedSpots = () => [...cs.boards.map(b => ({
    ...posOf(b), width: Math.max(b.width, DOCKED_STRIP_WIDTH / wrapZoom),
    height: dockedFootprint(b), projectStart: b === cs.projectStart,
  })), ...brokenTiles.map(t => ({ ...posOf(t), width: t.width, height: brokenTileHeight(t) }))];
  /** A board name bar's rendered height above its thumbnail (screen pixels: the bar is scaled by 1 / zoom), measured
   *  once it shows, so the docked grid scrolls to the real name line of a row. */
  function headHeight(): number {
    if (!measuredHead) measuredHead = cs.boards.map(b => b.el.querySelector<HTMLElement>('.design-board-name')?.offsetHeight ?? 0).find(h => h > 0) ?? 0;
    return measuredHead || WRAP_HEAD_PX;
  }
  /** The docked grid's vertical range at zoom `z` (design-canvas-layout.ts `wrapRange`); null off the docked grid. */
  function rangeAt(z: number): WrapRange | null {
    return wrap && cs.boards.length ? wrapRange(dockedSpots(), z, vp(), headHeight()) : null;
  }
  const clampWrapView = (next: View): View => clampToRange(next, rangeAt(next.z), vp());
  function readingBoard(): Board | undefined {
    const board = active();
    return full.isOn() && board?.name === cs.focusedBoardName ? board : undefined;
  }
  /** Keep the opened board in the viewport at the camera's current (or incoming) zoom. */
  function clampReadingView(next: View, board: Board, size: ReturnType<typeof vp>, edge?: 'start' | 'end'): View {
    const { z } = next;
    const { topClear, bottomClear } = fullStageClearances(size.height, size.stacked, size.floored);
    const top = topClear - board.y * z;
    const bottom = size.height - bottomClear - (board.y + board.height) * z;
    const left = -board.x * z, right = size.width - (board.x + board.width) * z;
    return {
      z,
      x: right < left ? Math.min(left, Math.max(right, next.x)) : (left + right) / 2,
      y: bottom < top ? edge === 'start' ? top : edge === 'end' ? bottom : Math.min(top, Math.max(bottom, next.y)) : (top + bottom) / 2,
    };
  }
  function keyboardPanView(dx: number, dy: number, edge?: 'start' | 'end'): View {
    const next = { ...view, x: view.x + dx, y: view.y + dy }, range = rangeAt(view.z), size = vp();
    if (range) {
      if (edge) {
        cs.dockedEndRequested = edge === 'end';
        next.y = edge === 'start' ? range.maxY : range.minY;
      }
      else if (dy) next.y = restingRowY(next.y, dockedSpots(), view.z, size, headHeight(), view.y) ?? next.y;
      return clampToRange(next, range, size);
    }
    const reading = readingBoard();
    if (reading) return clampReadingView(next, reading, size, edge);
    const board = active();
    if (full.isOn() && board && (edge || dy)) {
      const { topClear, bottomClear } = fullStageClearances(size.height, size.stacked, size.floored);
      const top = topClear - board.y * view.z;
      const bottom = size.height - bottomClear - (board.y + board.height) * view.z;
      if (bottom < top) next.y = edge === 'start' ? top : edge === 'end' ? bottom : Math.min(top, Math.max(bottom, next.y));
      else if (edge) next.y = (top + bottom) / 2;
    }
    return next;
  }
  /** The pane resized a scrolled docked grid: show it at its new layout's zoom, centred, at the same scroll position. */
  function reframeDockedGrid(ratio: number): void {
    const range = rangeAt(wrapZoom);
    if (!range) return;
    view = clampWrapView({ x: view.x, y: range.maxY + (range.minY - range.maxY) * ratio, z: wrapZoom });
    place(); clearHover(); restDockedGrid();
  }
  /** A docked camera handed back (Full View's exit, a re-laid-out grid) rests on a row's name line, never on a row cut to
   *  a nameless sliver under the top edge. */
  function restDockedGrid(animate = false, startY?: number, intent?: number): void {
    if (!wrap || !cs.boards.length || full.isOn()) return;
    const y = restingRowY(view.y, dockedSpots(), view.z, vp(), headHeight(), startY, intent);
    if (y === null || Math.abs(y - view.y) < .5) return;
    const next = clampWrapView({ ...view, y });
    if (animate) moveView(next);
    else { stopFocus(); view = next; place(); }
  }
  /** Recomputes the docked grid when the pane or a board's size changes, and moves the boards to match. This thread's
   *  boards lead it (`threadFirstOrder`), so the docked tab opens on what this thread made. */
  function syncWrap(): void {
    const on = dockedNarrow();
    if (root.dataset.dockedGrid !== String(on)) root.dataset.dockedGrid = String(on);
    // The narrowest docked pane (DOCKED_NARROW_WIDTH): one width-filling column and a shorter drawer.
    const narrow = on && viewport.clientWidth < DOCKED_NARROW_WIDTH;
    if (root.dataset.dockedNarrow !== String(narrow)) root.dataset.dockedNarrow = String(narrow);
    root.dataset.dockedActions = String(on || (!full.isOn() && (dockedSidebar() || !expanded) && !!host.onFullViewChange));
    const mine = threadBoards();
    const tilesKey = syncBrokenTiles(on && cs.boards.length > 0);
    const key = on ? `${viewport.clientWidth}x${viewport.clientHeight}|${cs.boards.map(b => `${b.name}:${b.width}:${dockedHeight(b)}:${mine.has(b) ? 't' : ''}`).join('|')}|${tilesKey}` : '';
    if (key === wrapKey && (on ? !!wrap : !wrap)) return;
    wrapKey = key;
    if (on) {
      // Unreadable boards' tiles follow the readable ones; the project divider stays over the first project board.
      const order: Placed[] = [...threadFirstOrder(cs.boards, mine), ...brokenTiles];
      const laid = wrappedPositions(order, vp(), mine.size < cs.boards.length ? mine.size : 0);
      wrap = laid.positions; wrapZoom = laid.zoom; cs.projectStart = laid.projectStart as Board | undefined;
      world.style.setProperty('--docked-min-height', `${MIN_ROW_HEIGHT_PX / wrapZoom}px`);
    } else { wrap = null; cs.projectStart = undefined; }
    const minFrameHeight = wrap ? Math.ceil(MIN_ROW_HEIGHT_PX / wrapZoom) : 0;
    for (const b of cs.boards) {
      const p = posOf(b);
      b.el.style.left = `${p.x}px`; b.el.style.top = `${p.y}px`;
      b.frame.style.height = `${Math.max(b.height, minFrameHeight)}px`;
    }
    placeBrokenTiles();
    clearHover(); paintMarks();
    // At every docked width, a thread strip whose boards all show on the grid's first screen (the grid leads with them,
    // under their names) only repeats them: it steps aside. Hiding it gives the grid its height back, and a grid wider
    // than the narrow column zooms with that height, which can push a board past the first screen again: the choice
    // holds for the pane's size (the strip's own height aside) and the thread's boards, so the strip never flickers.
    const stripKey = `${root.clientWidth}x${root.clientHeight}|${cs.boards.filter(b => mine.has(b)).map(b => b.name).join('\n')}`;
    const fits = () => cs.boards.filter(b => mine.has(b))
      .every(b => WRAP_TOP_PAD + (cs.projectStart ? PROJECT_DIVIDER_PX : 0) + (posOf(b).y + shownHeight(b)) * wrapZoom <= viewport.clientHeight);
    const repeats = on && mine.size > 0 && ((threadStripRepeats && stripKey === threadStripKey) || fits());
    if (repeats) threadStripKey = stripKey;
    if (repeats !== threadStripRepeats) { threadStripRepeats = repeats; renderThreadStrip(threadStripBoards); }
  }
  /** The docked grid's placeholder tiles for boards a read could not load (`broken`): one per board, kept across
   *  renders; none off the docked grid (`on` false), where the Artboards rail lists them. Returns their layout key. */
  function syncBrokenTiles(on: boolean): string {
    const wanted = on ? broken.all() : [];
    const kept = new Map(brokenTiles.map(t => [t.name, t]));
    brokenTiles = wanted.map(({ name, error }) => {
      const reuse = kept.get(name);
      kept.delete(name);
      const tile = reuse ?? { name, error: '', x: 0, y: 0, width: BROKEN_TILE_WIDTH, height: BROKEN_TILE_HEIGHT, el: document.createElement('div') };
      if (!reuse) { tile.el.className = 'design-broken-tile'; tile.el.setAttribute('role', 'group'); world.append(tile.el); }
      if (tile.error !== error || !reuse) {
        tile.error = error;
        tile.el.dataset.brokenBoard = name;
        tile.el.setAttribute('aria-label', `${name}: Preview unavailable · ${brokenTileReason(error)}`);
        tile.el.innerHTML = brokenTileHtml({ name, error });
      }
      return tile;
    });
    for (const gone of kept.values()) gone.el.remove();
    return brokenTiles.map(t => `${t.name}:${t.error}`).join('|');
  }
  const brokenTileHeight = (t: BrokenTile): number => Math.max(dockedHeight(t), MIN_ROW_HEIGHT_PX / wrapZoom);
  function placeBrokenTiles(): void {
    for (const t of brokenTiles) {
      const at = posOf(t);
      Object.assign(t.el.style, { left: `${at.x}px`, top: `${at.y}px`, width: `${t.width}px`, height: `${brokenTileHeight(t)}px` });
    }
  }
  function fit(): void {
    stopFocus(); cs.userAdjustedView = false; cs.dockedManualZoom = false; cs.dockedEndRequested = false; cs.focusedBoardName = null; syncFullFocus();
    if (!cs.boards.length) return;
    cs.cameraSet = true;
    syncWrap();
    const spots = wrap ? dockedSpots() : cs.boards;
    view = fitView(spots, vp(), wrap ? wrapZoom : null);
    place();
  }
  /** Align board names and the project divider in screen pixels. */
  const placeHeaders = (): void => {
    const width = viewport.clientWidth;
    placeBoardHeaders(cs.boards, posOf, view, width,
      wrap ? { paneHeight: viewport.clientHeight, shown: shownHeight, strip: $('.design-thread-strip') } : undefined, viewport.clientHeight);
    projectDivider.hidden = !cs.projectStart;
    // Two groups in the grid: this thread's boards lead under "This thread", matching the Project boards divider.
    threadDivider.hidden = !cs.projectStart;
    if (cs.projectStart) {
      const divider = (el: HTMLElement, top: number) => Object.assign(el.style, {
        left: `${(12 - view.x) / view.z}px`, top: `${top - (headHeight() + PROJECT_DIVIDER_PX) / view.z}px`, width: `${Math.max(0, width - 24)}px`,
      });
      divider(projectDivider, posOf(cs.projectStart).y);
      divider(threadDivider, Math.min(...cs.boards.map(b => posOf(b).y)));
    }
  };
  /** The boards this thread created (their canvas.json `sessionId` is the focused thread's). */
  function threadBoards(): Set<Board> {
    const sessionId = host.context()?.sessionId;
    return new Set(sessionId ? cs.boards.filter(b => placementOf(b.name)?.sessionId === sessionId) : []);
  }
  /** `auto`: Full View framing the board it opened for. It leaves the camera unmoved by the user, so a resize or the
   *  board's first real measure re-centres it; any other focus is the user's and keeps its camera. */
  function focusBoard(b: Board, box?: Bbox, options: { instant?: boolean; auto?: boolean } = {}): void {
    if (cs.selected && cs.selected.artboard !== b.name) { cs.selected = null; paintMarks(); clearHover(); }
    cs.activeName = b.name;
    if (options.auto) { cs.userAdjustedView = false; cs.focusedBoardName = b.name; } else userMoved();
    cs.cameraSet = true;
    if (full.isOn()) syncFullBoard(b.name);
    syncWrap(); syncFrameResidency(); renderBoardList();
    const next = frameView(b, posOf(b), box, view, vp());
    if (options.instant) { stopFocus(); view = next; place(); } else moveView(next);
    syncTheme(); layers.render(); renderBoardList(); renderInspector();
  }
  function layout(): void {
    syncWrap();
    const minFrameHeight = wrap ? Math.ceil(MIN_ROW_HEIGHT_PX / wrapZoom) : 0;
    for (const b of cs.boards) {
      const at = posOf(b);
      b.el.querySelectorAll<HTMLElement>('[data-design="breakpoint"]').forEach(btn => btn.setAttribute('aria-pressed', String(Number(btn.dataset.width) === b.width)));
      Object.assign(b.el.style, { left: `${at.x}px`, top: `${at.y}px`, width: `${b.width}px` });
      b.frame.style.height = `${Math.max(b.height, minFrameHeight)}px`;
      b.el.style.setProperty('--board-height', `${b.height}px`); b.el.style.setProperty('--docked-height', `${dockedHeight(b)}px`);
      const toggle = b.el.querySelector<HTMLButtonElement>('[data-design="board-theme"]')!, dark = themeOf(b.name) === 'dark';
      toggle.title = `Switch ${b.name} to ${dark ? 'light' : 'dark'} preview`; toggle.setAttribute('aria-label', toggle.title); toggle.innerHTML = icon(dark ? 'sun' : 'moon');
    }
    syncBoardLabels(); paintMarks(); placeHeaders();
  }

  /* ---------- frames, measuring and audits ---------- */
  function staticAudit(b: Board): void {
    const system = sys.current(), context = args(), gen = viewGen, revision = `${b.modified}:${system.modified ?? system.tokensCss}`;
    if (!context || sys.tokensDirty() || b.staticAuditKey === revision) return;
    b.staticAuditKey = revision; b.staticAudit = undefined;
    // Static checks are optional on older hosts. Never let a late result cross a checkout or revision.
    void host.call<DesignAudit>('design_audit', { ...readArgs(context), name: b.name, exact: true }).then(audit => {
      if (!currentView(gen) || !cs.boards.includes(b) || b.staticAuditKey !== revision || audit.artboard !== b.name) return;
      b.staticAudit = audit;
      if (!b.auditLive) { showBaseline(b); renderBoardList(); }
      if (visible) measure(b);
    }).catch(() => { /* The live DOM audit remains available when the host has no static audit. */ });
  }
  /** A board with no live audit (its frame has not mounted: off screen past the residency margin, or still loading)
   *  shows a source-only baseline score, merged with the host's static audit once that lands; the live DOM audit
   *  replaces it when the board mounts. A board whose HTML has not loaded keeps the neutral "—". */
  function showBaseline(b: Board): void {
    if (b.auditLive || b.modified < 0) return;
    const merged = sys.tokensDirty() ? undefined : b.staticAudit, key = `${b.modified}:${b.size}:${merged ? b.staticAuditKey : ''}`;
    if (b.audit && b.baselineKey === key) return;
    b.baselineKey = key;
    try {
      b.audit = combineAudit(baselineAudit(b.name, b.html), merged);
      showScore(b, b.audit.score);
      staticAudit(b);
    } catch { /* A malformed board never aborts checkout load; its header stays neutral until a live audit lands. */ }
  }
  /** One malformed board never aborts token updates or measures for the others: it keeps its previous size. */
  function measure(b: Board): void {
    // A board whose document cannot be read keeps its last height.
    try { measureBoard(b); } catch { b.frame.style.height = `${Math.max(b.height, wrap ? Math.ceil(MIN_ROW_HEIGHT_PX / wrapZoom) : 0)}px`; }
  }
  function measureBoard(b: Board): void {
    let measured = measureFrame(b, MAX_HEIGHT); if (!measured) return;
    if (!b.themeChecked && !b.explicitTheme && !placementOf(b.name)?.theme && !cs.globalThemeExplicit && !cs.viewThemes.has(b.name)) {
      b.themeChecked = true;
      // Check painted coverage at the measured height, after the short measurement viewport.
      b.frame.style.height = `${measured.height}px`;
      const computed = computedBoardTheme(measured.doc, sys.current().tokens.colors, sys.current().tokens.extra);
      if (computed && computed !== (b.sourceTheme ?? 'light')) {
        b.computedTheme = computed;
        restyleFrame(b, sys.current().tokensCss, themeOf(b.name));
        measured = measureFrame(b, MAX_HEIGHT) ?? measured;
        syncTheme();
      }
    }
    const { doc } = measured, before = b.height, first = !b.measured;
    const range = before !== measured.height ? rangeAt(view.z) : null;
    const atDockedEnd = range && (cs.dockedEndRequested || (range.minY < range.maxY && Math.abs(view.y - range.minY) < .5));
    const layoutBefore = wrapKey;
    const ratioBefore = wrap ? scrollRatio(range, view.y) : 0;
    b.height = measured.height; b.frame.style.height = `${b.height}px`; b.measured = true;
    staticAudit(b);
    // A cold open waits on this board's height alone: its audit runs in the next task, after Full View has flipped.
    if (full.stagingBoard() === b.name) setTimeout(() => { if (cs.boards.includes(b) && b.frame.contentDocument === doc) { auditBoard(b, doc); if (active()?.name === b.name) renderInspector(); } });
    else auditBoard(b, doc);
    if (cs.selected?.artboard === b.name) {
      const el = safeQuerySelector<HTMLElement>(doc, cs.selected.selector);
      cs.selected = el ? selectionOf(b, el) : null;
    }
    layout(); renderBoardList(); if (active()?.name === b.name) { layers.render(); renderInspector(); }
    const endZ = cs.dockedManualZoom ? view.z : wrapZoom;
    const updatedRange = atDockedEnd && rangeAt(endZ);
    if (updatedRange) {
      stopFocus();
      view = clampWrapView({ ...view, y: updatedRange.minY, z: endZ });
      place();
    } else if (before !== b.height && wrap && !full.isOn() && cs.userAdjustedView && !atDockedEnd) {
      stopFocus();
      if (!cs.dockedManualZoom && wrapKey !== layoutBefore) reframeDockedGrid(ratioBefore);
      else { view = clampWrapView(view); place(); }
    }
    // Full View framing this board (cold, or on its own) frames it at its real height. Otherwise the docked grid first
    // fits placeholder heights: once a real height lands, refit an unmoved camera so the first open settles at the
    // same zoom (and row clearance) as pressing Fit.
    if (!full.frameMeasured(b, first, before, b.height) && before !== b.height && !cs.userAdjustedView && !full.isOn() && cs.fitted && dockedSidebar()) fit();
    full.settleMeasured(b);
    if (before !== b.height || first) scheduleRepack();
  }
  /* ---------- repack of automatically placed boards ---------- */
  /** Boards PandaCode placed (`auto`) reserve a default height until measured. Once measured rows overlap the row below
   *  or leave a wide gap above it (`repackNeeded`), the host re-flows only those boards, once per set of measured
   *  heights: debounced, guarded by the canvas revision, and never an undo step. Canvas positions show in Full View, the
   *  widened pane and any docked pane wide enough not to wrap (the narrow docked pane lays boards out in its own grid,
   *  which a repack leaves untouched), so the check runs whenever they are on screen, and again as they come back. */
  let repackTimer: ReturnType<typeof setTimeout> | undefined, repackedKey = '';
  const showsCanvasPositions = (): boolean => visible && (full.isOn() || !dockedNarrow());
  new MutationObserver(() => { if (showsCanvasPositions()) scheduleRepack(); }).observe(root, { attributes: true, attributeFilter: ['data-full', 'data-docked-grid'] });
  function scheduleRepack(): void {
    clearTimeout(repackTimer);
    repackTimer = setTimeout(() => { repackTimer = undefined; void repack(); }, REPACK_DELAY_MS);
  }
  async function repack(): Promise<void> {
    const context = editContext(), gen = viewGen;
    if (!showsCanvasPositions() || !context || history.corrupt() || history.hasFailedSave(context)) return;
    // A read or a placement save in flight: check again once it has settled.
    if (loading || history.hasPendingSave(context)) { scheduleRepack(); return; }
    const canvas = history.canvas(), expectedModified = canvas.modified;
    // The host requires the revision this layout was read at.
    if (expectedModified === undefined) return;
    const placed = cs.boards.flatMap(b => {
      const spot = canvas.boards[b.name];
      return spot ? [{ name: b.name, x: spot.x, y: spot.y, width: b.width, height: b.height, auto: spot.auto === true, measured: b.measured }] : [];
    });
    if (!repackNeeded(placed)) return;
    const measuredHeights = Object.fromEntries(placed.filter(b => b.auto && b.measured).map(b => [b.name, Math.max(1, Math.min(MAX_HEIGHT, Math.round(b.height)))]));
    const key = `${contextKey}\n${JSON.stringify(Object.entries(measuredHeights).sort(([a], [b]) => (a < b ? -1 : 1)))}`;
    if (key === repackedKey) return;
    repackedKey = key;
    let result: CanvasRepackResult;
    try {
      result = await host.call<CanvasRepackResult>('design_canvas_repack', { ...ipcArgs(context), measuredHeights, expectedModified });
    } catch (error) {
      if (!currentView(gen)) return;
      // Another writer got there first: a fresh read re-checks against its layout.
      if (isCanvasStale(errorText(error))) repackedKey = '';
      else fail('Could not tidy the board layout', error);
      await refresh();
      return;
    }
    if (!currentView(gen)) return;
    // A placement edit queued meanwhile was made against the old layout: read the canvas again instead.
    if (loading || history.hasPendingSave(context) || history.canvas().modified !== expectedModified) { await refresh(); return; }
    applyRepack(context, result);
  }
  /** The repacked placements and revision become the Studio's canvas (no undo step); the boards move to them and an
   *  unmoved camera refits, as after a read. */
  function applyRepack(context: EditContext, result: CanvasRepackResult): void {
    const live = [...cs.lastListedBoards];
    history.adoptRepack(context, result, name => findByBoardName(live, name, board => board));
    if (result.warning) host.notify(result.warning);
    if (!result.moved.length) return;
    const canvas = history.canvas();
    for (const b of cs.boards) {
      const spot = canvas.boards[b.name];
      if (spot) { b.x = spot.x; b.y = spot.y; }
    }
    layout(); renderBoardList();
    frameAfterLoad();
  }
  /** The live audit of a measured board, and its header's score. */
  function auditBoard(b: Board, doc: Document): void {
    // Disk audits use saved tokens; unsaved token previews must reflect the current DOM alone.
    b.audit = combineAudit({ ...auditArtboardDocument(doc, b.html, sys.current().tokens), artboard: b.name }, sys.tokensDirty() ? undefined : b.staticAudit);
    b.auditLive = true; b.baselineKey = undefined;
    showScore(b, b.audit.score);
  }
  function board(name: string): Board {
    const made = createBoardElement(name, world, item => {
      if (!visible || !cs.boards.includes(item)) return;
      const doc = item.frame.contentDocument, element = doc && safeDocumentElement(doc), tone = themeOf(item.name);
      // A canvas read can change the theme while this srcdoc is still navigating.
      if (element && safeElementGetAttribute(element, 'data-theme') !== tone) restyleFrame(item, sys.current().tokensCss, tone);
      measure(item);
      if (notes.pick()?.artboard === item.name) { notes.boardsChanged(); paintMarks(); }
      // The document is readable now: a pin whose element is gone (or back) gets its "Moved since comment" mark.
      else if (notes.all().some(c => c.artboard === item.name)) { notes.boardsChanged(); paintMarks(); }
    }, Boolean(host.onFullViewChange) && !full.isOn());
    const promote = () => {
      if (made.frame.isConnected || made.el.querySelector<HTMLElement>('.design-board-placeholder')!.hidden) return;
      cs.preferredFrame = made; syncFrameResidency();
    };
    made.el.addEventListener('pointerenter', promote);
    made.el.addEventListener('focusin', promote);
    made.el.addEventListener('pointerleave', () => { if (cs.preferredFrame === made && !made.el.matches(':focus-within')) cs.preferredFrame = undefined; });
    made.el.addEventListener('focusout', event => {
      if (cs.preferredFrame === made && !made.el.contains(event.relatedTarget as Node) && !made.el.matches(':hover')) cs.preferredFrame = undefined;
    });
    return made;
  }
  function applyTokens(): void {
    refreshPin();
    if (!sys.compile()) return;
    const { tokensCss } = sys.current();
    for (const b of cs.boards) {
      if (!b.frame.isConnected) continue;
      try { if (restyleFrame(b, tokensCss, themeOf(b.name))) measure(b); else writeFrame(b, tokensCss, themeOf(b.name)); }
      catch { /* A malformed board keeps its old tokens; every other board still updates. */ }
    }
    renderStatus();
  }
  function releaseFrame(b: Board): void {
    b.frame.remove();
    b.frame.removeAttribute('srcdoc');
    frameRecency.delete(b);
    if (cs.selected?.artboard === b.name) {
      cs.selected = null; clearHover(); paintMarks(); renderInspector();
    }
  }
  function syncFrameResidency(): void {
    if (!visible || !viewport.clientWidth || !viewport.clientHeight) return;
    const margin = 160, width = viewport.clientWidth, height = viewport.clientHeight;
    const staged = full.stagedOnly(), fullOn = full.isOn();
    const currentActive = active();
    const candidates = cs.boards.flatMap(b => {
      if (b.modified < 0 || (staged && b.name !== staged)) return [];
      const at = posOf(b), x = view.x + at.x * view.z, y = view.y + at.y * view.z;
      const w = b.width * view.z, h = shownHeight(b) * view.z;
      const inView = x < width && x + w > 0 && y < height && y + h > 0;
      const isActive = b === currentActive;
      const pinned = b.name === cs.selected?.artboard || b.name === notes.pick()?.artboard || (isActive && (fullOn || inView)) || b.name === staged;
      const retained = fullOn && !staged && dockedResident.has(b);
      if (!pinned && !retained && !(x < width + margin && x + w > -margin && y < height + margin && y + h > -margin)) return [];
      const distToCenter = (x + w / 2 - width / 2) ** 2 + (y + h / 2 - height / 2) ** 2;
      return [{ b, inView, pinned, isActive, retained, distToCenter }];
    });
    candidates.sort((a, b) => Number(b.pinned) - Number(a.pinned)
      || Number(b.inView) - Number(a.inView)
      || Number(b.inView && b.isActive) - Number(a.inView && a.isActive)
      || Number(b.inView && b.b === cs.preferredFrame) - Number(a.inView && a.b === cs.preferredFrame)
      || Number(b.retained) - Number(a.retained)
      || a.distToCenter - b.distToCenter
      || (frameRecency.get(b.b) ?? 0) - (frameRecency.get(a.b) ?? 0));
    // An invisible cold-open stage needs one board measured before Full View can flip: only its frame loads, so it never
    // waits behind its neighbours' parses (they load once Full View shows).
    let free = MAX_RESIDENT_FRAMES - candidates.filter(candidate => candidate.pinned).length;
    const keep = new Set<Board>();
    for (const { b, pinned } of candidates) {
      if (pinned) keep.add(b);
      else if (free > 0) { keep.add(b); free--; }
    }
    for (const b of frameRecency.keys()) if (!keep.has(b)) releaseFrame(b);
    if (!fullOn && !staged) dockedResident = keep;
    for (const b of keep) {
      if (b.frame.isConnected) continue;
      frameRecency.set(b, ++frameClock);
      // The document goes in before the frame does, so it loads once (never an about:blank first).
      writeFrame(b, sys.current().tokensCss, themeOf(b.name), true);
      b.el.querySelector('.design-board-body')!.prepend(b.frame);
    }
    const placeholders = new Set(candidates.filter(({ b, inView }) => inView && !keep.has(b)).map(({ b }) => b));
    for (const b of cs.boards) {
      const placeholder = b.el.querySelector<HTMLElement>('.design-board-placeholder')!;
      placeholder.hidden = !placeholders.has(b);
      if (!placeholder.hidden) {
        placeholder.dataset.theme = themeOf(b.name);
        const dimensions = `${b.width} × ${b.height}`;
        const label = placeholder.querySelector('small')!;
        if (label.textContent !== dimensions) label.textContent = dimensions;
      }
    }
  }

  /* ---------- loading ---------- */
  /** Native emits design-changed after the write commits and before the IPC reply. Match that refresh by source. */
  async function callWithLocalHtml<T>(command: string, values?: Record<string, unknown>): Promise<T> {
    const { name, html, expectedModified } = values ?? {};
    if (command === 'design_delete' && typeof name === 'string') return deleteOwnBoard<T>(name, values);
    if (command !== 'design_write' || typeof name !== 'string' || typeof html !== 'string' || typeof expectedModified !== 'number') {
      return host.call<T>(command, values);
    }
    const pending = cs.pendingLocalHtml.get(name) ?? new Map<string, number>();
    cs.pendingLocalHtml.set(name, pending);
    pending.set(html, (pending.get(html) ?? 0) + 1);
    if (cs.readingLocalHtml) {
      const overlapping = cs.readingLocalHtml.get(name) ?? new Set<string>();
      overlapping.add(html);
      cs.readingLocalHtml.set(name, overlapping);
    }
    try { return await host.call<T>(command, values); }
    finally {
      const remaining = (pending.get(html) ?? 1) - 1;
      if (remaining) pending.set(html, remaining); else pending.delete(html);
      if (!pending.size && cs.pendingLocalHtml.get(name) === pending) cs.pendingLocalHtml.delete(name);
    }
  }
  /** A `design_delete` this Studio sends: the name is on record before the call (a watcher refresh may land first). */
  async function deleteOwnBoard<T>(name: string, values: Record<string, unknown> | undefined): Promise<T> {
    cs.ownDeletes.set(name, 'pending');
    try {
      const result = await host.call<T>('design_delete', values);
      cs.ownDeletes.set(name, 'done');
      return result;
    } catch (error) {
      cs.ownDeletes.delete(name);
      throw error;
    }
  }
  function rewriteBoard(b: Board, html: string, { modified, size }: { modified: number; size: number }): void {
    cs.lastKnownHtml.set(b.name, html);
    if (b.html !== html) {
      b.explicitTheme = explicitAuthoredTheme(html);
      b.sourceTheme = b.explicitTheme ?? inferBoardTheme(html, sys.current().tokens.colors, sys.current().tokens.extra);
      b.computedTheme = undefined;
      b.themeChecked = false;
      b.declaredHeight = artboardHeight(html) ?? undefined;
      if (!b.measured) b.height = b.declaredHeight ?? b.height;
    }
    Object.assign(b, { html, modified, size });
    writeFrame(b, sys.current().tokensCss, themeOf(b.name));
  }
  function switchContext(key: string, replaced = false): void {
    if (key === contextKey && !replaced) return;
    const keepDraft = key === contextKey;
    if (!cs.checkoutError) history.flush();
    viewGen++; renderedContext = null; contextKey = key;
    closeHistoryMenu(); stopFocus(); input.reset(); edits.cancel(); full.endMeasuring();
    for (const b of cs.boards) { releaseFrame(b); b.el.remove(); }
    cs = freshCheckoutState<Board, Selection>();
    movedComments.clear();
    projectDivider.hidden = true; threadDivider.hidden = true;
    root.dataset.switching = 'true';
    for (const region of loadingRegions) region.inert = true;
    notes.reset(keepDraft);
    syncFullFocus(); setBoardEntry();
    layers.reset(); edits.reset(); nameField.close(); closeRowMenu();
    history.reset(); sys.reset(); broken.reset(); clearHover(); renderCanvasRecovery();
    setCheckoutControls(false);
    tool('retry-placement').disabled = tool('dismiss-placement').disabled = false;
    say(key ? LOADING_ARTBOARDS : t('Open a project to see its designs.'));
    notes.render(); sys.render(); layers.render(); renderInspector(); renderStatus(); renderBoardCount(); renderBoardList(); syncTheme(); renderZoom();
    empty.removeAttribute('role');
    layout();
  }
  function markCheckoutUnverified(message: string): void {
    cs.checkoutError = message;
    cs.checkoutMissing = isCheckoutMissing(message);
    if (cs.checkoutMissing) {
      // Remove previews of a missing folder. Keep the checkout ID, drafts and history for the next verification.
      for (const b of cs.boards) { releaseFrame(b); b.el.remove(); }
      cs.boards = []; cs.selected = null; clearHover();
    }
    input.reset();
    setCheckoutControls(false);
    empty.setAttribute('role', 'alert');
    sayListFailure(message);
    sys.render(); layers.render(); renderBoardList(); renderInspector(); renderCanvasRecovery(); renderStatus(); renderBoardCount(); notes.render();
  }
  function setCheckoutControls(enabled: boolean): void {
    for (const action of ['new', 'reset-layout']) tool(action).disabled = !enabled || readOnly();
    for (const action of ['light', 'dark']) tool(action).disabled = !enabled;
    syncCanvasTools(enabled);
    tool('apply-text-draft').disabled = !enabled || readOnly();
    syncEmptyActions();
    syncHistoryMenu();
  }
  /** The canvas tools (Select, Hand, Measure, Comment) work on boards: while the list loads, fails or is empty they are
   *  off, and an active tool other than Select falls back to it. Comment is also off in an archived thread. */
  function syncCanvasTools(listed: boolean): void {
    const usable = listed && cs.boards.length > 0;
    for (const name of ['select', 'hand', 'measure']) tool(name).disabled = !usable;
    tool('comment').disabled = !usable || readOnly();
    if (!usable && mode !== 'select') setMode('select', false);
  }
  function settleLoading(): void {
    delete root.dataset.switching;
    for (const region of loadingRegions) region.inert = false;
    if (full.isOn() && document.activeElement === tool('back')) viewport.focus({ preventScroll: true });
  }
  async function load(): Promise<void> {
    const context = args(), key = keyOf(context);
    switchContext(key);
    const gen = viewGen;
    await Promise.all([history.writes(), notes.writes()]);
    if (!currentView(gen)) return;
    if (!context) {
      say(t('Open a project to see its designs.'));
      settleFirstLoad();
      settleLoading();
      return;
    }
    // Retain writes that overlap this read even if they settle before its response arrives.
    const replay = history.beginRead(key);
    const localHtml = new Map([...cs.pendingLocalHtml].map(([name, pending]) => [name, new Set(pending.keys())]));
    cs.readingLocalHtml = localHtml;
    let unavailable = '';
    try { if (!await readCheckout(context, key, gen, replay, localHtml)) return; }
    catch (error) { unavailable = errorText(error) || 'This design checkout is unavailable.'; }
    finally { if (cs.readingLocalHtml === localHtml) cs.readingLocalHtml = undefined; history.endRead(); }
    if (!currentView(gen)) return;
    if (unavailable) markCheckoutUnverified(unavailable);
    settleFirstLoad();
    settleLoading();
    notes.render();
  }
  /** One read of the checkout: boards, comments, system and canvas. False when the view changed or the checkout was
   *  replaced (a reload is queued); throws when the board list could not be read. */
  async function readCheckout(context: DesignContext, key: string, gen: number, replay: CanvasReplay, localHtml: Map<string, Set<string>>): Promise<boolean> {
    const idAtRead = cs.loadedCheckoutId;
    const unsavedAtRead = history.unsaved({ ...context, checkoutId: idAtRead });
    const revision = notes.revision(), systemAtRead = sys.current();
    const boardList = host.call<Artboard[]>('design_list', readArgs(context));
    const metadata = Promise.allSettled([
      host.call<CommentsSnapshot | DesignComment[]>('design_comments', readArgs(context)),
      host.call<DesignSystemPayload>('design_system_read', readArgs(context)), host.call<CanvasState>('design_canvas_read', readArgs(context)),
    ]);
    const listed = await boardList;
    const [commentsResult, systemResult, canvasResult] = await metadata;
    if (!currentView(gen)) return false;
    // An unreadable canvas.json shows the recovery banner instead of a toast (and pauses placement saves).
    const corruptCanvas = canvasResult.status === 'rejected' && isCorruptCanvasError(canvasResult.reason);
    for (const [result, label] of [[commentsResult, 'comments.json'], [systemResult, 'tokens.json / system.md'], [canvasResult, 'canvas.json']] as const) {
      if (result.status === 'rejected' && !(corruptCanvas && result === canvasResult)) fail(`Could not load ${label}; artboards are still available`, result.reason);
    }
    const keep = new Map(cs.boards.map(b => [b.name, b]));
    const reads = await Promise.allSettled(listed.map(artboard => readListedBoard(artboard, keep.get(artboard.name), context)));
    if (!currentView(gen)) return false;
    const ids = new Set([commentsResult, systemResult, canvasResult, ...reads].flatMap(result => {
      if (result.status !== 'fulfilled' || !result.value || Array.isArray(result.value)) return [];
      return result.value.checkoutId ? [result.value.checkoutId] : [];
    }));
    if (ids.size > 1) throw new Error('Checkout changed while Studio was loading. Refresh before editing.');
    const checkoutId = ids.values().next().value;
    if (cs.checkoutError && cs.loadedCheckoutId && !checkoutId) throw new Error('Could not verify the design checkout. Reload before editing.');
    if (cs.openingCheckoutId) {
      const expected = cs.openingCheckoutId;
      cs.openingCheckoutId = undefined;
      if (full.isOn() && expected !== checkoutId) {
        host.notify('This board is no longer available in the current checkout.');
        full.exit(false);
        if (!currentView(gen)) return false;
      }
    }
    if (cs.loadedCheckoutId && checkoutId && cs.loadedCheckoutId !== checkoutId) {
      // Discard state tied to the old checkout, including snapshots skipped by revision above.
      switchContext(key, true);
      reloadRequested = true;
      return false;
    }
    cs.loadedCheckoutId ??= checkoutId;
    cs.checkoutError = ''; cs.checkoutMissing = false;
    cs.lastListedBoards = new Set(listed.map(({ name }) => name));
    for (const [name, state] of cs.ownDeletes) if (state === 'done' && cs.lastListedBoards.has(name)) cs.ownDeletes.delete(name);
    const listedNames = new Set(cs.lastListedBoards);
    // Only a successful listing confirms deletion; a failed exact read merely schedules a fresh listing.
    for (const result of reads) {
      if (result.status === 'rejected' && result.reason instanceof StaleBoardRead) {
        if (!staleRecheckQueued) { staleRecheckQueued = true; reloadRequested = true; }
      }
    }
    history.listed([...listedNames]);
    for (const name of cs.lastKnownHtml.keys()) if (!listedNames.has(name)) cs.lastKnownHtml.delete(name);
    const draftScope = JSON.stringify([key, cs.loadedCheckoutId]);
    sys.adoptRead(systemResult, systemAtRead, draftScope);
    const read = canvasResult.status === 'fulfilled' ? canvasResult.value : corruptCanvas ? { boards: {}, corrupt: true } : null;
    const unsaved = idAtRead === cs.loadedCheckoutId ? unsavedAtRead : history.unsaved({ ...context, checkoutId: cs.loadedCheckoutId });
    const liveNames = [...listedNames];
    const canvasWarning = read && history.adoptCanvas(read, replay, unsaved, name => findByBoardName(liveNames, name, board => board));
    if (canvasWarning) host.notify(canvasWarning);
    const canvas = history.canvas(), created = createInReadingOrder(listed, reads, keep, canvas);
    broken.begin();
    cs.unreadableRevisions.clear();
    const unreadableNotices: { message: string; reason: unknown }[] = [];
    cs.boards = listed.flatMap((artboard, i) => {
      const read = reads[i];
      // A board that stays unreadable (not UTF-8, too large) toasts once per failure, never on every refresh.
      if (read.status === 'rejected') {
        if (read.reason instanceof StaleBoardRead) return [];
        cs.unreadableRevisions.set(artboard.name, artboard.modified);
        if (broken.report(artboard.name, `${artboard.modified}:${artboard.size}`, errorText(read.reason))) {
          const message = full.isOn() && cs.focusedBoardName === artboard.name ? `${artboard.name} could not be read` : `Could not load ${artboard.name}`;
          unreadableNotices.push({ message, reason: read.reason });
        }
        return [];
      }
      const target = keep.get(artboard.name) ?? created.get(artboard.name)!;
      const snapshot = read.value;
      if (snapshot !== null) {
        const { html } = snapshot;
        const previousHtml = keep.has(artboard.name) ? target.html : cs.lastKnownHtml.get(artboard.name);
        // New HTML: its old audit no longer applies (a mounted board re-audits live; an unmounted one shows a baseline).
        if (previousHtml !== undefined && html !== previousHtml) {
          if (!localHtml.get(target.name)?.has(html)) { history.forget(target.name); history.observeAgentWrite(target.name, previousHtml, html); }
          target.auditLive = false; target.baselineKey = undefined;
        }
        target.width = canvas.boards[target.name]?.width ?? artboardWidth(html);
        rewriteBoard(target, html, snapshot);
      } else {
        target.width = canvas.boards[target.name]?.width ?? artboardWidth(target.html); target.el.style.width = `${target.width}px`;
        if (restyleFrame(target, sys.current().tokensCss, themeOf(target.name))) measure(target);
      }
      return [target];
    });
    const loaded = new Set(cs.boards);
    for (const previous of keep.values()) if (!loaded.has(previous)) { releaseFrame(previous); previous.el.remove(); }
    broken.settle();
    // History keeps steps while the board is listed or can be restored by undoing its deletion.
    history.prune(true);
    notes.boardsChanged();
    if (cs.selected && !cs.boards.some(b => b.name === cs.selected?.artboard)) { cs.selected = null; clearHover(); paintMarks(); }
    const resetPositions = !!read && cs.resetUnplacedPositions;
    placeNewBoards(keep, canvas, resetPositions);
    if (resetPositions) cs.resetUnplacedPositions = false;
    notes.adoptRead(commentsResult, revision, draftScope);
    if (!cs.boards.some(b => b.name === cs.activeName)) cs.activeName = threadFirstOrder(cs.boards, threadBoards())[0]?.name ?? '';
    cs.loadedOnce = true;
    const leftDockedGrid = !!wrap && cs.boards.length === 1 && !full.isOn();
    renderBoardList(); layout();
    frameAfterLoad(leftDockedGrid);
    if (cs.boards.length) say(''); else sayEmpty();
    renderedContext = context;
    empty.removeAttribute('role'); setCheckoutControls(true);
    renderCanvasRecovery();
    renderStatus(); sys.render(); renderBoardList(); layers.render(); renderInspector(); syncTheme(); renderZoom();
    announceUnreadable(unreadableNotices);
    scheduleRepack();
    return true;
  }
  /** A board this read could not load says so once. Where its row (the Artboards rail, the reason in its tooltip) or
   *  its docked tile already shows the reason, the notice is a plain one that dismisses itself after a few seconds, not
   *  an error notice held over the canvas; with neither on screen it stays an error notice. */
  function announceUnreadable(notices: readonly { message: string; reason: unknown }[]): void {
    if (!notices.length) return;
    const railShown = getComputedStyle($('.design-left-rail')).display !== 'none';
    const reasonShown = railShown || brokenTiles.length > 0;
    for (const { message, reason } of notices) {
      if (reasonShown) host.notify(`${message}: ${errorText(reason)}`);
      else fail(message, reason);
    }
  }
  /** A list describes exact files. A replacement by a case sibling is a stale listing, never a new snapshot. */
  async function readListedBoard(artboard: Artboard, previous: Board | undefined, context: DesignContext): Promise<ArtboardSnapshot | null> {
    if (artboard.error !== undefined) throw new Error(artboard.error);
    if (previous?.modified === artboard.modified && previous.size === artboard.size) return null;
    const snapshot = await host.call<ArtboardSnapshot>('design_read', { ...readArgs(context), name: artboard.name, exact: true }).catch(error => {
      if (isNoArtboard(errorText(error))) throw new StaleBoardRead();
      throw error;
    });
    if (snapshot?.name !== artboard.name) throw new StaleBoardRead();
    return snapshot;
  }
  /** The elements of boards new to this read, created in the docked grid's reading order (design-canvas-rail.ts
   *  `readingOrderNames`). Existing boards never move: a moved frame would reload. */
  function createInReadingOrder(listed: Artboard[], reads: PromiseSettledResult<unknown>[], keep: Map<string, Board>, canvas: CanvasState): Map<string, Board> {
    const fresh = listed.filter((artboard, i) => reads[i].status === 'fulfilled' && !keep.has(artboard.name)).map(artboard => artboard.name);
    return new Map(readingOrderNames(fresh, name => canvas.boards[name], host.context()?.sessionId).map(name => [name, board(name)]));
  }
  /** Saved boards take their canvas.json place. Dismissing a failed move also recomputes unsaved default positions. */
  function placeNewBoards(keep: Map<string, Board>, canvas: CanvasState, resetPositions: boolean): void {
    let nextX = 0;
    for (const b of cs.boards) {
      const placement = canvas.boards[b.name];
      if (placement) { b.x = placement.x; b.y = placement.y; }
      if (placement || (!resetPositions && keep.has(b.name))) nextX = Math.max(nextX, b.x + b.width + GAP);
    }
    for (const b of cs.boards) {
      if (canvas.boards[b.name] || (!resetPositions && keep.has(b.name))) continue;
      b.x = nextX;
      b.y = 0;
      nextX += b.width + GAP;
    }
  }
  /** Full View waiting on a board frames that board directly (focusPending), never a fit then a long flight. Boards
   *  added or removed while the Studio is open refit an unmoved camera, so new boards never clip past the pane or sit
   *  under the tool dock; a Full View framing (or about to frame) one board keeps that framing. The board Full View
   *  framed was deleted: frame the boards that remain rather than an empty spot. */
  function frameAfterLoad(forceFit = false): void {
    if (cs.focusedBoardName && !cs.boards.some(b => b.name === cs.focusedBoardName)) {
      // A delete this Studio made already said so (its Undo toast); only an outside removal gets the notice.
      const own = cs.ownDeletes.get(cs.focusedBoardName);
      if (own === 'done') cs.ownDeletes.delete(cs.focusedBoardName);
      if (full.isOn() && !own && !cs.lastListedBoards.has(cs.focusedBoardName)) host.notify(`${cs.focusedBoardName} was removed.`);
      cs.focusedBoardName = null;
      syncFullFocus();
    }
    const pending = full.pending(), framing = full.isOn() && (!!pending || !!cs.focusedBoardName);
    if (!cs.fitted && cs.boards.length) { cs.fitted = true; if (framing && pending && findBoard(pending)) syncFrameResidency(); else fit(); }
    else if (cs.boards.length && !framing && (forceFit || !cs.userAdjustedView)) fit();
    else syncFrameResidency();
  }
  function renderCanvasRecovery(): void {
    const corrupt = history.corrupt();
    $('.design-layout-recovery').hidden = !corrupt;
    $('.design-placement-recovery').hidden = corrupt || !history.hasFailedSave(editContext());
    syncFullInspectorRail();
  }
  async function recoverPlacementSave(retry: boolean): Promise<void> {
    const context = editContext(), gen = viewGen;
    const retryButton = tool('retry-placement'), dismissButton = tool('dismiss-placement');
    if (!context || retryButton.disabled || !history.hasFailedSave(context)) return;
    retryButton.disabled = dismissButton.disabled = true;
    try {
      if (retry) await history.retryFailedSave(context);
      else {
        cs.resetUnplacedPositions ||= [...history.unsaved(context).values()].some(patch => 'x' in patch || 'y' in patch);
        history.dismissFailedSave(context);
        await refresh();
      }
      if (currentView(gen) && !history.hasFailedSave(context)) {
        if (document.activeElement === document.body || $('.design-placement-recovery').contains(document.activeElement)) viewport.focus({ preventScroll: true });
        if (retry) announce('Canvas positions saved');
      }
    } finally {
      if (currentView(gen)) { retryButton.disabled = dismissButton.disabled = false; renderCanvasRecovery(); }
    }
  }
  /** Reset layout: one full canvas save of the boards as they show (the host backs the unreadable file up and says
   *  where), then placement saves resume. A failure keeps the banner and the paused edits. */
  async function resetLayout(): Promise<void> {
    const context = editContext(), gen = viewGen, button = tool('reset-layout');
    if (!context || !history.corrupt() || button.disabled) return;
    const recovery = $('.design-layout-recovery');
    const hadFocus = button.matches(':focus') || recovery.contains(document.activeElement);
    const restoreFocus = (target: HTMLElement) => {
      const focused = document.activeElement;
      if (hadFocus && (!focused || focused === document.body || recovery.contains(focused))) target.focus({ preventScroll: true });
    };
    button.disabled = true;
    try {
      const warning = await history.resetLayout(context);
      if (!currentView(gen)) return;
      restoreFocus(viewport);
      renderCanvasRecovery();
      host.notify(warning ?? 'Layout reset');
      await refresh();
    } catch (error) {
      if (currentView(gen)) {
        button.disabled = false;
        restoreFocus(button);
        fail('Could not reset the layout', error);
      }
    } finally { if (currentView(gen)) button.disabled = false; }
  }
  /** Deletes a board the Studio could not read (its rail row's Delete), then reads the checkout again. */
  async function deleteBroken(name: string): Promise<void> {
    const context = editContext(), gen = viewGen;
    const expectedModified = cs.unreadableRevisions.get(name);
    if (!context || expectedModified === undefined) return;
    const button = findDeleteButton(name);
    const hadFocus = !!button && document.activeElement === button;
    if (hadFocus) viewport.focus({ preventScroll: true });
    try {
      await callWithLocalHtml('design_delete', { ...ipcArgs(context), name, expectedModified });
      if (!currentView(gen)) return;
      announce(`${name} deleted`); host.notify(`Deleted ${name}`);
      await refresh();
    } catch (error) {
      if (!currentView(gen)) return;
      if (hadFocus && document.activeElement === viewport) findDeleteButton(name)?.focus({ preventScroll: true });
      fail(`Could not delete ${name}`, error);
      if (isArtboardConflict(errorText(error))) void refresh();
    }
  }
  /** Where a delete's focus returns: a readable row's More button (its Delete is in that menu), or a broken row's Delete. */
  function findDeleteButton(name: string): HTMLElement | null {
    const board = `[data-board="${CSS.escape(name)}"]`;
    return $('.design-board-list').querySelector<HTMLElement>(`[data-design="row-menu"]${board}, [data-design="delete-broken"]${board}`);
  }
  /** Deletes a readable board transactionally via `design_delete` after inline confirmation, restoring focus cleanly. */
  /* ---------- naming: New artboard and Rename ---------- */
  /** New artboard asks for a name first: the field opens at `anchor`, prefilled with the first free name. */
  function promptNewBoard(anchor: HTMLElement): void {
    if (readOnly() || cs.checkoutError || !editContext()) return;
    const suggested = history.freeName().replace(/\.html$/i, '');
    nameField.open({
      anchor, title: 'New artboard', value: suggested, confirm: 'Create',
      // Opened from the rail's + (or a toolbar button above it), the field sits beside the Artboards names, never over them.
      avoid: () => $('.design-board-list'),
      // Opened from the empty state, that button is hidden once the board exists: focus follows the new board's row,
      // or the canvas where the rail is hidden (stacked Full View), never the page.
      focusCreated: stem => {
        const row = $('.design-board-list').querySelector<HTMLElement>(`[data-design="focus-board"][data-board="${CSS.escape(`${stem}.html`)}"]`);
        return row && row.getClientRects().length ? row : viewport;
      },
      validate: stem => boardNameError(stem) ?? (history.nameTaken(`${stem}.html`) ? `${stem}.html already exists. Choose another name.` : null),
      submit: stem => history.createBoard(undefined, `${stem}.html`),
    });
  }
  /** Rename asks for the new name at `anchor` (over the rail row with `overlay`), prefilled with the current stem. */
  function promptRename(name: string, anchor: HTMLElement, overlay = false): void {
    if (readOnly() || cs.checkoutError || !editContext() || !findBoard(name)) return;
    const stem = name.replace(/\.html$/i, '');
    nameField.open({
      anchor, overlay, title: `Rename ${name}`, value: stem, confirm: 'Rename',
      validate: next => boardNameError(next) ?? (`${next}.html` === name ? 'Type a new name, or press Escape to keep this one.'
        : history.nameTaken(`${next}.html`, name) ? `${next}.html already exists. Choose another name.` : null),
      submit: next => renameBoard(name, `${next}.html`),
    });
  }
  /** Renames `from` to `to` with `design_rename` (it moves the file, its placement and its comments, and refuses a taken
   *  or invalid name and a stale revision), as one undoable step. Resolves to the refusal (shown in the name field) or null. */
  async function renameBoard(from: string, to: string): Promise<string | null> {
    const gen = viewGen;
    if (!editContext() || !findBoard(from)) return `${from} is no longer available.`;
    try {
      const moved = await moveBoard(from, to, gen);
      if (!moved || !currentView(gen)) return null;
      const { name: stored } = moved;
      history.record({ name: stored, renamedBoard: { from, to: stored, revision: moved.modified }, label: `Renamed ${from} to ${stored}` });
      host.notify(`Renamed ${from} to ${stored}. Press ${undoHint} to undo`);
      $('.design-board-list').querySelector<HTMLElement>(`[data-design="focus-board"][data-board="${CSS.escape(stored)}"]`)?.focus({ preventScroll: true });
      return null;
    } catch (error) {
      if (!currentView(gen)) return null;
      const text = errorText(error);
      // A stale revision: the board changed since it was read. Reload it, then the user can try again.
      if (isChangedSince(text)) { void refresh(); return `${from} changed since it was loaded. It has been reloaded; try again.`; }
      return text;
    }
  }
  /** The rename itself (the name field's and History's): `design_rename`, then the Studio's names, themes and camera
   *  follow the board. `expectedModified` is the revision the board must still hold: the one the caller read (the name
   *  field) or the one a History step recorded (Undo and Redo, so a board replaced under the name is refused). Resolves to
   *  the stored new name and the board's revision under it (null when the view changed); throws the host's refusal. */
  async function moveBoard(from: string, to: string, gen: number, expectedModified?: number): Promise<{ name: string; modified: number } | null> {
    const context = editContext(), board = findBoard(from);
    if (!context || !board) throw new Error(`${from} is no longer available.`);
    await history.flushSave(context);
    if (!currentView(gen)) return null;
    const renamed = await host.call<Artboard>('design_rename', { ...ipcArgs(context), name: from, newName: to, expectedModified: expectedModified ?? board.modified });
    if (!currentView(gen)) return null;
    const stored = renamed?.name || to, modified = renamed?.modified ?? board.modified;
    history.renamed(from, stored, renamed?.placement, modified, expectedModified ?? board.modified);
    const html = cs.lastKnownHtml.get(from);
    if (html !== undefined) { cs.lastKnownHtml.delete(from); cs.lastKnownHtml.set(stored, html); }
    const viewTheme = cs.viewThemes.get(from);
    if (viewTheme) { cs.viewThemes.delete(from); cs.viewThemes.set(stored, viewTheme); }
    if (cs.boardThemeOverridesGlobal.delete(from)) cs.boardThemeOverridesGlobal.add(stored);
    if (cs.activeName === from) cs.activeName = stored;
    if (cs.focusedBoardName === from) cs.focusedBoardName = stored;
    if (inspectorBoardName === from) inspectorBoardName = undefined;
    if (cs.selected?.artboard === from) { cs.selected = null; renderInspector(); }
    announce(`Renamed ${from} to ${stored}`);
    await refresh();
    if (!currentView(gen)) return null;
    const made = findBoard(stored);
    if (made) { cs.activeName = stored; if (full.isOn()) syncFullBoard(stored); focusBoard(made); renderBoardList(); }
    return { name: stored, modified };
  }

  async function deleteReadableBoard(name: string): Promise<void> {
    const context = editContext(), gen = viewGen;
    const confirmed = cs.confirmDeleteBoard;
    if (!context || confirmed?.name !== name) return;
    const rail = $('.design-board-list');
    const orderedNames = [...rail.querySelectorAll<HTMLElement>('[data-design="focus-board"][data-board]')].map(el => el.dataset.board!).filter(Boolean);
    const idx = orderedNames.indexOf(name);
    const neighbor = idx >= 0 ? (orderedNames[idx + 1] ?? orderedNames[idx - 1]) : undefined;
    const itemSelector = `[data-confirm-delete][data-board="${CSS.escape(name)}"]`;
    const canRestoreFocus = () => {
      const active = document.activeElement;
      return !active || active === document.body || !active.isConnected || !!active.closest(itemSelector);
    };
    cs.confirmDeleteBoard = undefined;
    const board = findBoard(name);
    try {
      if (board) {
        if (!await history.deleteBoard(board, confirmed.modified, context, gen)) return;
      } else {
        await callWithLocalHtml('design_delete', { ...ipcArgs(context), name, expectedModified: confirmed.modified });
      }
      if (!currentView(gen)) return;
      const restoreNeighbor = canRestoreFocus();
      const message = `${name} deleted. Press ${undoHint} to undo`;
      announce(message);
      if (board) stageToast.show(message, `Undo (${undoHint})`); else host.notify(`Deleted ${name}`);
      await refresh();
      if (!currentView(gen)) return;
      if (restoreNeighbor && canRestoreFocus()) {
        const nextRow = neighbor
          ? rail.querySelector<HTMLElement>(`[data-design="focus-board"][data-board="${CSS.escape(neighbor)}"]`)
          : rail.querySelector<HTMLElement>('[data-design="focus-board"][data-board]');
        (nextRow ?? viewport).focus({ preventScroll: true });
      }
    } catch (error) {
      if (!currentView(gen)) return;
      const restoreDelete = canRestoreFocus();
      if (isArtboardConflict(errorText(error))) {
        host.notify(`${name} changed after you opened the delete confirmation. Review the updated artboard before deleting it.`);
        await refresh();
      } else {
        renderBoardList();
        fail(`Could not delete ${name}`, error);
      }
      if (currentView(gen) && restoreDelete && canRestoreFocus()) findDeleteButton(name)?.focus({ preventScroll: true });
    }
  }
  function say(text: string): void { empty.textContent = text; empty.hidden = !text; }
  /** The listing failed: warning, reason and Retry (`retry-list`), never the muted loading line. */
  function sayListFailure(reason: string): void {
    empty.innerHTML = listFailureHtml(reason);
    empty.hidden = false;
  }
  /** No artboards yet: the invitation and its actions, New artboard (the toolbar's command) and Ask the agent; an
   *  archived thread, where both are off, is told it is read-only instead. */
  function sayEmpty(): void {
    empty.innerHTML = emptyStateHtml(readOnly());
    empty.hidden = false;
    syncEmptyActions();
  }
  function syncEmptyActions(): void {
    // The toolbar's New artboard is the first; the rail heading's + and the empty state's button follow its state.
    for (const create of root.querySelectorAll<HTMLButtonElement>('[data-design="new"]')) create.disabled = tool('new').disabled;
    const ask = empty.querySelector<HTMLButtonElement>('[data-design="ask-agent"]');
    if (ask) ask.disabled = readOnly();
  }
  /** The first load of this context settled (read or failed): the chrome shows what it found. */
  function settleFirstLoad(): void {
    if (cs.loadedOnce && cs.cameraSet) return;
    cs.loadedOnce = true; renderStatus(); renderBoardCount(); renderZoom();
  }
  /** Every listed board, unreadable ones included, as the Design tab's badge counts them (design-host.ts). */
  const boardTotal = (): number => cs.boards.length + broken.all().filter(b => !findBoard(b.name)).length;
  function renderBoardCount(): void {
    const count = $('.design-board-count'), total = boardTotal(), unreadable = total - cs.boards.length;
    // A failed listing knows no count: a dash, never a misleading 0.
    count.textContent = cs.checkoutError && !total ? '\u2014' : cs.loadedOnce ? String(total) : '…';
    count.title = cs.loadedOnce && unreadable ? `${total} artboards, ${unreadable} unreadable` : '';
  }
  function renderStatus(): void {
    $('.design-archive-status').hidden = !readOnly();
    const status = $('.design-status');
    const show = (text: string, html = text) => {
      status.innerHTML = html;
      status.title = text;
      status.setAttribute('aria-label', text);
    };
    if (cs.checkoutError) { show('Artboards unavailable'); return; }
    if (!cs.loadedOnce && contextKey) { show(LOADING_ARTBOARDS); return; }
    const total = boardTotal(), count = `${total} artboard${total === 1 ? '' : 's'}`, detail = ` · ${sys.statusLabel()}`;
    show(count + detail, `${count}<span class="design-status-detail">${escape(detail)}</span>`);
  }

  /* ---------- marks and panels ---------- */
  const highlight = (cls: string, b: Board, box: Bbox) => highlightHtml(cls, b, posOf(b), shownHeight(b), box, fullMarkActive(b.name));
  function syncMarkPins(): void {
    const docked = !!wrap || root.dataset.dockedActions === 'true';
    for (const mark of world.querySelectorAll<HTMLElement>(':scope > .design-mark')) {
      const x = Number(mark.dataset.pinX), y = Number(mark.dataset.pinY);
      // In every mode a pin whose element starts within a pin of the board's top edge stays inside the board: the usual
      // up-and-left pin would overhang into the board's name label (Full View too, for a page or top-left pin). Docked,
      // the left edge and a far zoom keep it inside as well.
      const top = Number.isFinite(y) && y * view.z < 20, left = Number.isFinite(x) && x * view.z < 20;
      const inside = !!wrap || top || (docked && (left || view.z < .45));
      mark.toggleAttribute('data-pin-inside', inside);
      // Docked thumbnails (far zoom): a small dot at the element's outer corner, so the pin never hides what it marks.
      mark.toggleAttribute('data-pin-dot', docked && view.z < PIN_DOT_ZOOM);
    }
  }
  /** Each pin's ring takes its board's preview theme (`.design-mark[data-board-theme]` in design-canvas.css). */
  function syncMarkThemes(): void {
    for (const mark of world.querySelectorAll<HTMLElement>(':scope > .design-mark')) {
      const shown = mark.dataset.board ? themeOf(mark.dataset.board) : 'light';
      if (mark.dataset.boardTheme !== shown) mark.dataset.boardTheme = shown;
    }
  }
  /** Place the active previews in visible canvas space, then convert back to the pin's CSS pixels. */
  function syncPinPreviews(): void {
    const pins = world.querySelectorAll<HTMLElement>('.design-pin[data-preview]:is(:hover,:focus-visible)');
    if (!pins.length) return;
    const canvas = viewport.getBoundingClientRect();
    for (const pin of pins) {
      const anchor = pin.getBoundingClientRect(), scale = anchor.height / pin.offsetHeight;
      if (!scale) continue;
      const inset = 6 * scale;
      const preview = getComputedStyle(pin, '::after');
      const width = parseFloat(preview.width) * scale, height = parseFloat(preview.height) * scale;
      const below = anchor.bottom + inset;
      const top = below + height <= canvas.bottom - inset ? below : anchor.top - inset - height;
      const x = Math.max(canvas.left + inset, Math.min(anchor.left, canvas.right - inset - width));
      const y = Math.max(canvas.top + inset, Math.min(top, canvas.bottom - inset - height));
      pin.style.setProperty('--pin-preview-left', `${(x - anchor.left) / scale}px`);
      pin.style.setProperty('--pin-preview-top', `${(y - anchor.top) / scale}px`);
    }
  }
  world.addEventListener('pointerover', syncPinPreviews);
  world.addEventListener('focusin', syncPinPreviews);
  function paintMarks(): void {
    // Each board's pin Tab stop (roving tabindex) and a focused pin survive the repaint.
    const pinId = (el: Element | null) => (el as HTMLElement | null)?.dataset.pinFor;
    const focusedPin = pinId(document.activeElement?.closest('.design-world > .design-mark > .design-pin') ?? null);
    const stops = new Set([...world.querySelectorAll<HTMLElement>(':scope > .design-mark > .design-pin[tabindex="0"]')].map(pinId));
    world.querySelectorAll('.design-mark, .design-pick, .design-selection, .design-draft-pin').forEach(el => el.remove());
    const marks = commentMarksHtml(notes.all(), cs.boards, { docked: !!wrap, posOf, shownHeight, active: fullMarkActive, moved: movedSince });
    world.insertAdjacentHTML('beforeend', marks);
    syncMarkPins(); syncMarkThemes();
    const pins = [...world.querySelectorAll<HTMLElement>(':scope > .design-mark > .design-pin')], seen = new Set<string>();
    const boardOf = (pin: HTMLElement) => pin.parentElement?.dataset.board ?? '';
    const kept = new Set(pins.filter(pin => stops.has(pin.dataset.pinFor)).map(boardOf));
    for (const pin of pins) {
      const board = boardOf(pin);
      if (seen.has(board) || (kept.has(board) && !stops.has(pin.dataset.pinFor))) continue;
      seen.add(board); pin.tabIndex = 0;
    }
    if (focusedPin) pins.find(pin => pin.dataset.pinFor === focusedPin)?.focus({ preventScroll: true });
    syncPinPreviews();
    // While a comment draft is open only its pin target is accent-outlined: the Select outline steps aside until it closes.
    const pick = notes.shownPick();
    for (const [shown, cls] of [[pick, 'design-pick'], [pick ? null : cs.selected, 'design-selection']] as const) {
      const b = shown && cs.boards.find(b => b.name === shown.artboard); if (b) world.insertAdjacentHTML('beforeend', highlight(cls, b, shown!.bbox));
    }
    const draftBoard = pick?.draftPoint && full.isOn() && findBoard(pick.artboard);
    if (draftBoard && pick?.draftPoint) {
      const box = { ...pick.draftPoint, width: 18, height: 18 };
      world.insertAdjacentHTML('beforeend', boxHtml('design-draft-pin', draftBoard.name, posOf(draftBoard), box,
        fullMarkActive(draftBoard.name), 'aria-hidden="true"', '', '+'));
    }
  }
  function setTab(next: StudioPanelTab, userToggled = false): void {
    selectTab(next);
    setInspectorOpen(true, userToggled);
  }
  function selectTab(next: StudioPanelTab): void {
    if (next !== 'system') sys.cancelExtraction(false);
    tab = next;
    root.querySelectorAll<HTMLElement>('[role="tab"]').forEach(el => { const on = el.dataset.tab === tab; el.setAttribute('aria-selected', String(on)); el.tabIndex = on ? 0 : -1; });
    $('.design-system-editor').hidden = tab !== 'system'; $('.design-inspect').hidden = tab !== 'inspect';
    $('.design-history').hidden = tab !== 'history';
    historyPanel.shown(tab === 'history');
    syncCommentsPanel();
  }
  function setInspectorOpen(on: boolean, userToggled = false): void {
    if (userToggled && full.isOn()) userToggledInspectorRail = true;
    inspectorBeforeCollapse = undefined;
    delete root.dataset.autoCollapsedInspector;
    updateInspectorOpen(on);
  }
  function updateInspectorOpen(on: boolean): void {
    root.dataset.rightOpen = String(on);
    tool('inspector').setAttribute('aria-pressed', String(on));
    syncCommentsPanel();
  }
  function setBoardEntry(name?: string, resetToggle = true): void {
    if (name === inspectorBoardName) return;
    if (resetToggle || !name) restoreAutoCollapsedInspector();
    inspectorBoardName = name;
    if (resetToggle || !name) userToggledInspectorRail = false;
    syncFullInspectorRail();
  }
  function syncFullBoard(name: string): void {
    syncTheme();
    if (!full.isOn() || inspectorBoardName === name) return;
    inspectorBoardName = name;
    syncFullInspectorRail();
  }
  function restoreAutoCollapsedInspector(): void {
    if (inspectorBeforeCollapse !== undefined) setInspectorOpen(inspectorBeforeCollapse);
  }
  /** Give a board the bottom rail's space while the short, stacked rail has no open comments to show; when the stage
   *  above the drawer would be shorter than FULL_SHORT_DRAWER_STAGE, the drawer starts collapsed even with open comments
   *  (their pins still show on the board), until the user opens it. */
  function syncFullInspectorRail(): void {
    if (!inspectorBoardName || userToggledInspectorRail) return;
    const body = $('.design-studio-body');
    const stacked = getComputedStyle(body).getPropertyValue('--design-stacked-rail').trim() === '1';
    const shortStage = body.clientHeight * FULL_DRAWER_STAGE_SHARE < FULL_SHORT_DRAWER_STAGE;
    if (!stacked || !matchMedia('(max-height: 640px)').matches || tab !== 'comments' || notes.pick()
      || notes.corrupt() || notes.readFailed() || !$('.design-layout-recovery').hidden || !$('.design-placement-recovery').hidden || !$('.design-text-recovery').hidden
      || (!shortStage && notes.all().some(comment => comment.status === 'open'))) {
      restoreAutoCollapsedInspector();
      return;
    }
    if (inspectorBeforeCollapse !== undefined) return;
    inspectorBeforeCollapse = root.dataset.rightOpen !== 'false';
    const restoreFocus = $('.design-right-rail').contains(document.activeElement);
    root.dataset.autoCollapsedInspector = 'true';
    updateInspectorOpen(false);
    if (restoreFocus) tool('inspector').focus({ preventScroll: true });
  }
  function syncCommentsPanel(): void {
    const drawer = root.dataset.rightOpen === 'false';
    const collapsed = drawer && !!root.dataset.autoCollapsedInspector;
    $('.design-right-rail').hidden = collapsed;
    list.hidden = collapsed || (tab !== 'comments' && !drawer);
    if (tab === 'comments') list.setAttribute('role', 'tabpanel'); else list.removeAttribute('role');
    list.classList.toggle('design-comments-drawer', drawer);
  }
  function renderBoardList(): void {
    const rail = $('.design-board-list'), focusedEl = rail.contains(document.activeElement) ? (document.activeElement as HTMLElement).closest<HTMLElement>('[data-board]') : null;
    const focused = focusedEl?.dataset.board, focusedKind = focusedEl?.dataset.design ?? 'focus-board';
    const activeBoard = active(), current = activeBoard?.name;
    for (const b of cs.boards) { b.el.dataset.active = String(b === activeBoard); showBaseline(b); }
    syncFullFocus();
    renderBoardCount();
    // Boards this thread created lead under "This thread"; the checkout's others follow under their group or "Project boards".
    // In the docked grid's and the thread strip's order (`threadFirstOrder`), never the list's name order.
    const mineSet = threadBoards(), mine = threadFirstOrder(cs.boards.filter(b => mineSet.has(b)), mineSet);
    // Artboards are files in the project's checkout: every board is in the project; this thread's own say so too.
    $('.design-stage-caption-scope').textContent = activeBoard && !mineSet.has(activeBoard) ? 'In this project' : 'In this project, made in this thread';
    for (const b of cs.boards) b.el.dataset.threadBoard = String(mineSet.has(b));
    const nextThreadKey = mine.map(b => b.name).join('\n');
    if (nextThreadKey !== cs.threadBoardKey) {
      cs.threadBoardKey = nextThreadKey;
      // The docked grid leads with this thread's boards: re-sort it, refitting a camera the user has not moved.
      if (wrap) { syncWrap(); if (cs.fitted && !cs.userAdjustedView && !full.isOn()) fit(); else place(); }
    }
    const openCounts = new Map<string, number>(), commentCounts = new Map<string, number>();
    for (const comment of notes.all()) {
      commentCounts.set(comment.artboard, (commentCounts.get(comment.artboard) ?? 0) + 1);
      if (comment.status === 'open') openCounts.set(comment.artboard, (openCounts.get(comment.artboard) ?? 0) + 1);
    }
    const maxCount = Math.max(0, ...cs.boards.map(b => openCounts.get(b.name) ?? 0));
    rail.dataset.hasComments = String(maxCount > 0);
    rail.style.setProperty('--design-comment-digits', String(String(maxCount).length));
    // The strip's chips follow the docked grid's order, so its first chips are the grid's first boards.
    renderThreadStrip(mine);
    const confirming = cs.confirmDeleteBoard?.name;
    if (confirming && !cs.boards.some(b => b.name === confirming)) cs.confirmDeleteBoard = undefined;
    const { sections, showGroups } = railSections(cs.boards, mine, name => placementOf(name)?.group);
    const locked = !!cs.checkoutError || readOnly();
    rail.innerHTML = boardListHtml(sections, showGroups, openCounts, current, broken.all(), cs.confirmDeleteBoard?.name ?? '', commentCounts, locked);
    if (locked) for (const button of rail.querySelectorAll<HTMLButtonElement>('[data-design="delete-board"], [data-design="row-menu"], [data-design="delete-broken"]')) button.disabled = true;
    for (const b of cs.boards) {
      b.el.querySelector<HTMLElement>('[data-board-drag]')!.draggable = !locked;
      for (const button of b.el.querySelectorAll<HTMLButtonElement>('[data-design="duplicate"], [data-design="breakpoint"], [data-design="board-theme"], [data-design="implement"]')) button.disabled = locked;
    }
    if (locked) { tool('undo').disabled = tool('redo').disabled = true; syncHistoryMenu(); }
    if (focused) rail.querySelector<HTMLElement>(`[data-design="${CSS.escape(focusedKind)}"][data-board="${CSS.escape(focused)}"]`)?.focus({ preventScroll: true });
    syncRailTabStops(rail);
    // The stacked Full View's switcher steps through the boards in the rail's order (shown only there, by CSS).
    const order = [...rail.querySelectorAll<HTMLElement>('[data-design="focus-board"][data-board]')].map(el => el.dataset.board!);
    renderBoardSwitcher(switcher, boardSwitcherState(order, current));
  }
  /** The docked thread strip (design-canvas-layout.ts `renderThreadStrip`); its `+N more` resets for another thread. */
  function renderThreadStrip(ordered: Board[]): void {
    const sessionId = host.context()?.sessionId ?? null;
    if (sessionId !== threadStripSession) { threadStripSession = sessionId; threadStripExpanded = false; }
    threadStripBoards = ordered;
    renderThreadStripInto($('.design-thread-strip'), threadStripRepeats ? [] : ordered, active()?.name, threadStripExpanded);
    // The chips just fitted their own row: each then reads as its board's label below it does.
    if (wrap) placeHeaders();
  }
  const renderSuggestions = () => renderTokenChips($<HTMLFormElement>('.design-style-form'), sys.current().tokens, themeOf(active()?.name ?? ''));
  function renderInspector(): void {
    const b = active(), audit = b?.audit, form = $<HTMLFormElement>('.design-style-form');
    const locked = !!cs.checkoutError || readOnly();
    // The fix action asks the agent to edit the board: in an archived thread or an unverified checkout it stays, disabled, saying why.
    const fixOff = readOnly() ? FIX_AUDIT_READ_ONLY : cs.checkoutError ? FIX_AUDIT_UNVERIFIED : '';
    $('.design-inspect-audit').innerHTML = b && audit ? auditCardHtml(b.name, audit, fixOff) : '';
    const current = cs.selected && cs.selected.element.isConnected && safeDefaultView(safeOwnerDocument(cs.selected.element)) ? cs.selected : null;
    $('.design-inspect-details').innerHTML = current ? inspectDetailsHtml(current.element, current.selector, current.bbox, sys.current().tokens) : (cs.checkoutError ? INSPECT_UNAVAILABLE : INSPECT_INTRO);
    tool('edit-selected-text').hidden = !current || !isEditableTextElement(current.element);
    tool('edit-selected-text').disabled = locked;
    // The style form is never rebuilt, so a background refresh cannot drop a half-typed value or its focus.
    const key = current ? `${current.artboard}\n${current.selector}` : '';
    if (form.dataset.selection !== key && !form.contains(document.activeElement)) { form.querySelector('input')!.value = ''; form.dataset.selection = key; }
    form.hidden = !current || locked; renderSuggestions();
  }

  /* ---------- selection, hover and tools ---------- */
  const hitAt = (clientX: number, clientY: number) => hitBoardAt(cs.boards, clientX, clientY, view.z);
  function refreshPin(): void {
    if (!notes.pick()) return;
    notes.boardsChanged();
    paintMarks();
  }
  function pinState(pin: CommentPin): 'valid' | 'loading' | 'unreadable' | 'deleted' | 'stale' {
    if (pin.checkoutId !== cs.loadedCheckoutId) return 'stale';
    const board = findBoard(pin.artboard);
    if (!board) return cs.lastListedBoards.has(pin.artboard) ? 'unreadable' : 'deleted';
    if (!settlingPins.has(pin) && pin.expectedCanvasModified !== history.canvas().modified) return 'stale';
    if (board.modified !== pin.expectedBoardModified) return 'stale';
    if (pin.theme !== themeOf(pin.artboard) || pin.expectedSystemModified !== (sys.current().modified ?? 0)) return 'stale';
    const doc = board.frame.contentDocument;
    if (!safeQuerySelector(doc, 'style[data-pandacode-tokens]')) return 'loading';
    return safeQuerySelector(doc, pin.selector) ? 'valid' : 'stale';
  }
  function pinGeometryMatches(pin: CommentPin): boolean {
    const board = findBoard(pin.artboard);
    const element = board && safeQuerySelector<HTMLElement>(board.frame.contentDocument, pin.selector);
    if (!board || !element) return false;
    const { selector, bbox } = selectionOf(board, element);
    return selector === pin.selector && (['x', 'y', 'width', 'height'] as const)
      .every(key => Math.abs(bbox[key] - pin.bbox[key]) <= 1);
  }
  function settlePinLayout(pin: CommentPin, context: EditContext): Promise<boolean> {
    // Hold the original pin while Studio's own canvas writes advance its revision.
    const settled = history.flushSave(context).then(saved => {
      const current = notes.pick() === pin && stillTargetsCheckout(context);
      const valid = current && saved && pinState(pin) === 'valid' && !sys.dirty() && pinGeometryMatches(pin);
      if (valid) pin.expectedCanvasModified = history.canvas().modified;
      settlingPins.delete(pin);
      if (current && !valid) notes.invalidatePin(pin);
      return valid;
    });
    settlingPins.set(pin, settled);
    return settled;
  }
  async function preparePin(pin: CommentPin, context: EditContext): Promise<boolean> {
    const pending = settlingPins.get(pin);
    if (pending && !await pending) return false;
    if (pinState(pin) !== 'valid' || sys.dirty()) return false;
    if (history.hasPendingSave(context) && !await settlePinLayout(pin, context)) return false;
    if (sys.dirty()) return false;
    if (history.corrupt() || history.hasFailedSave(context) || pinState(pin) !== 'valid' || !pinGeometryMatches(pin)) {
      notes.invalidatePin(pin);
      return false;
    }
    return true;
  }
  function pinComment({ artboard, selector, bbox }: Pick, clientPoint?: Point): void {
    const board = findBoard(artboard), context = editContext();
    if (!board || !context || notes.saving()) return;
    const doc = board.frame.contentDocument, element = doc && safeDocumentElement(doc);
    const renderedTheme = element && safeElementGetAttribute(element, 'data-theme');
    const pin: CommentPin = {
      artboard, selector, bbox, checkoutId: context.checkoutId,
      theme: renderedTheme === 'light' || renderedTheme === 'dark' ? renderedTheme : themeOf(artboard),
      expectedBoardModified: board.modified, expectedCanvasModified: history.canvas().modified,
      expectedSystemModified: sys.current().modified ?? 0,
    };
    if (full.isOn() && clientPoint) {
      const frame = board.frame.getBoundingClientRect();
      pin.draftPoint = { x: (clientPoint.x - frame.left) / view.z, y: (clientPoint.y - frame.top) / view.z };
    }
    clearHover();
    notes.setPick(pin);
    if (!sys.dirty() && history.hasPendingSave(context)) void settlePinLayout(pin, context);
    cs.activeName = artboard;
    syncFrameResidency();
    syncTheme();
    setTab('comments');
    notes.render();
    notes.focusField();
  }
  /** The narrow docked grid keeps its lower panel (Comments, say) on a click: Inspect there would take the canvas's
   *  height and bury lower boards. Full View and the wide Studio open Inspect for the selection. */
  function select(next: Selection): void {
    cs.selected = next; cs.activeName = next.artboard; syncFrameResidency(); syncTheme(); paintMarks(); layers.render(); renderBoardList(); renderInspector();
    if (!dockedNarrow()) setTab('inspect');
  }
  function clearHover(): void { world.querySelectorAll('.design-hover, .design-hover-label, .design-redline').forEach(el => el.remove()); }
  function hover(next: Selection | null): void {
    clearHover(); if (!next) return;
    // The docked grid's thumbnails are a few hundred pixels wide: an element box and tag would bury them. The board's
    // own hover ring and quick actions stay; measuring still draws.
    const altMeasure = input.altMeasure();
    if ((wrap || dockedSidebar()) && mode !== 'measure' && !altMeasure) return;
    const b = cs.boards.find(b => b.name === next.artboard)!, at = posOf(b), on = fullMarkActive(b.name);
    world.insertAdjacentHTML('beforeend', highlight('design-hover', b, next.bbox));
    world.append(hoverLabel(b, at, next, view.z, !!wrap, on));
    if ((mode === 'measure' || altMeasure) && cs.selected?.artboard === next.artboard) {
      drawMeasurements(world, b, at, view.z, on, cs.selected.bbox, next.element === cs.selected.element ? null : next.bbox);
      // A gap that rounds to 0 px (touching edges) has nothing to measure: no "0 px" redline.
      // ponytail: filters drawMeasurements' output by its label; skip the line in design-canvas-frames.ts once that file is in scope.
      for (const line of world.querySelectorAll<HTMLElement>(':scope > .design-redline')) if (line.textContent === '0 px') line.remove();
    }
  }
  function setMode(next: DesignTool, focusViewport = true): void {
    if (next === 'comment' && readOnly()) return;
    // A tool that is off (no boards listed) is not picked by its key either; Select is always the fallback.
    if (next !== 'select' && tool(next).disabled) return;
    mode = next; viewport.dataset.tool = next; viewport.classList.toggle('design-commenting', next === 'comment');
    // The tool dock's one Tab stop is the active tool (roving tabindex, design-canvas-input.ts).
    for (const name of ['select', 'hand', 'measure', 'comment']) { tool(name).setAttribute('aria-pressed', String(next === name)); tool(name).tabIndex = next === name ? 0 : -1; }
    if (next !== 'comment') notes.releasePick();
    if (next === 'comment') setTab('comments');
    notes.render(); clearHover();
    if (focusViewport) viewport.focus({ preventScroll: true });
  }

  function refresh(): Promise<void> {
    syncReadOnly();
    if (!visible) { stale = true; return Promise.resolve(); }
    stale = false;
    switchContext(keyOf(args()));
    if (loading) { reloadRequested = true; return loading; }
    staleRecheckQueued = false;
    loading = (async () => {
      do { reloadRequested = false; await load(); } while (reloadRequested && visible);
      if (reloadRequested && !visible) { stale = true; reloadRequested = false; }
    })().finally(() => { loading = null; full.focusPending(); full.checkStage(); });
    return loading;
  }
  // A resize, Expand Studio or a hidden tab coming back never throws away a camera the user moved.
  // Full View re-centres the board it framed on its own; otherwise an unmoved camera refits.
  let resizeFrame: number | undefined;
  /** The Studio's width band when last measured: an opened Layers rail (`data-left-open=true`, the narrow overlay or
   *  the stacked column) belongs to its band, so crossing into another band puts back that band's default. */
  let studioBand: 'overlay' | 'stacked' | 'wide' | undefined;
  const bandOf = (width: number) => (width < DOCKED_WRAP_WIDTH ? 'overlay' : width <= STACKED_STUDIO_MAX_WIDTH ? 'stacked' : 'wide');
  const resize = new ResizeObserver(() => { resizeFrame ??= requestAnimationFrame(resizeViewport); });
  function resizeViewport(): void {
    resizeFrame = undefined;
    const studioWidth = root.getBoundingClientRect().width;
    if (studioWidth > 0) {
      const band = bandOf(studioWidth);
      if ((band === 'wide' || band !== studioBand) && root.dataset.leftOpen === 'true') delete root.dataset.leftOpen;
      studioBand = band;
    }
    const activeEl = document.activeElement as HTMLElement | null;
    const overflowHidden = !historyTrigger.getClientRects().length;
    const focusInOverflow = !!activeEl && overflow.contains(activeEl);
    const lostOverflowFocus = overflowHidden && cs.lastOverflowFocus !== null && (!activeEl || activeEl === document.body);
    if (!historyMenu.hidden) {
      if (!overflowHidden) positionHistoryMenu();
      else closeHistoryMenu();
    }
    // A row's menu is anchored to its row, which this re-layout may have moved: it closes, focus back on the row.
    closeRowMenu(true);
    if (overflowHidden && (focusInOverflow || lostOverflowFocus)) {
      const which = activeEl === historyItems[0] ? 'undo' : activeEl === historyItems[1] ? 'redo' : cs.lastOverflowFocus;
      cs.lastOverflowFocus = null;
      const preferred = which === 'undo' ? tool('undo')
        : which === 'redo' ? tool('redo')
        : !tool('undo').disabled ? tool('undo') : tool('redo');
      const usable = (btn: HTMLButtonElement | undefined): btn is HTMLButtonElement => !!btn && !btn.disabled && btn.getClientRects().length > 0;
      const target = [
        preferred,
        tool('undo'),
        tool('redo'),
        tool('refresh'),
        tool('in'),
        tool('fit'),
        tool('out'),
        ...root.querySelectorAll<HTMLButtonElement>('.design-toolbar button'),
      ].find(usable) ?? viewport;
      target.focus({ preventScroll: true });
    }
    if (wrap) stopFocus();
    syncFullInspectorRail(); syncCommentsPanel(); tool('layers').setAttribute('aria-pressed', String(getComputedStyle($('.design-left-rail')).display !== 'none'));
    // Read before the grid re-lays out for the new size: how far down a scrolled docked grid was.
    const ratio = scrollRatio(rangeAt(view.z), view.y), layoutBefore = wrapKey;
    syncWrap(); fitThreadStrip($('.design-thread-strip')); if (wrap) placeHeaders();
    const framed = readingBoard();
    if (cs.boards.length && cs.fitted && !cs.userAdjustedView) { if (framed) focusBoard(framed, undefined, { instant: true, auto: true }); else fit(); }
    // A scrolled (not zoomed) docked grid takes its new layout's zoom at the same scroll position, so a narrower pane
    // never clips its right column; a zoom the user chose stays, kept between the grid's first and last rows.
    else if (wrap && !cs.dockedManualZoom && wrapKey !== layoutBefore) reframeDockedGrid(ratio);
    else if (wrap) { view = clampWrapView(view); place(); }
    else if (framed) { view = clampReadingView(view, framed, vp()); place(); }
    else { placeHeaders(); syncPinPreviews(); syncFrameResidency(); }
  }
  place(); sys.render(); renderInspector(); setTab('comments'); trackSegment($('.design-theme'), tool(cs.theme));
  const api = {
    // The viewport too: a lower panel tab (Inspect, System, Comments) changes its height without resizing the Studio.
    show(): void { syncReadOnly(); resize.observe(root); resize.observe(viewport); visible = true; root.hidden = false; const studioWidth = root.getBoundingClientRect().width; if (studioWidth > 0) studioBand = bandOf(studioWidth); syncFrameResidency(); if (stale || contextKey !== keyOf(args())) void refresh(); },
    hide(): void { clearTimeout(repackTimer); cs.lastOverflowFocus = null; closeHistoryMenu(); nameField.close(); closeRowMenu(); full.hide(); resize.disconnect(); if (resizeFrame !== undefined) cancelAnimationFrame(resizeFrame); resizeFrame = undefined; stopFocus(); input.endSpacePan(); history.flushPending(); visible = false; root.hidden = true; edits.cancel(); for (const b of frameRecency.keys()) releaseFrame(b); dockedResident = new Set(); setExpanded(false); },
    discardPendingWrites(): void { history.discardPending(editContext()); },
    syncReadOnly,
    refresh,
    /** Opens the Studio across the workspace, centred on `boardName`; `origin` is where it grew from and where focus returns. */
    openFullView,
    prepareFullViewCheckout,
    /** Cold open: preloads `boardName` invisibly, within `budgetMs`, before the caller flips the layout (see `stage`). */
    stage: (boardName: string, budgetMs: number): Promise<boolean> => full.stage(boardName, budgetMs),
    /** Ends a stage early (Escape, a thread switch, a newer open): it resolves false; the caller hides the Studio. */
    cancelStage: (): void => full.cancelStage(),
    /** The board a stage is loading, or null when none is. */
    stagingBoard: (): string | null => full.stagingBoard(),
    /** `restoreFocus: false` when the caller moves focus itself (the composer, a thread switch). */
    exitFullView: (restoreFocus = true): void => { full.exit(restoreFocus); restDockedGrid(); },
    isFullView: (): boolean => full.isOn(),
    /** Escape the host saw first: true when Full View took it (cleared a selection or tool, or left), so the host stops there. */
    handleFullEscape: (target: EventTarget | null): boolean => input.handleFullEscape(target),
  };
  return api;
}
