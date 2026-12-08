/* Design Studio input: pointer (select, pin, drag a board, pan), wheel (pan, scroll the docked grid, pinch and
 * Ctrl/Command-scroll zoom), native drags, double-click (Full View docked, text edit in place), the keyboard (tools,
 * zoom, undo, Space-pan, tab arrows, Escape and leaving a field), the inspector forms and every toolbar and panel
 * button. It owns only the gesture in progress (a drag, a Space-pan, Alt-measure, the docked click before a double-click
 * and the guard after an open from the thread); everything else is design-canvas.ts's, reached through `StudioInputHost`. */
import { isImeKey } from './dom';
import { safeDocumentBody, safeElementStyle, safeElementTagName, safeQuerySelector } from './design-tokens';
import { ASK_AGENT_PROMPT, commentPrompt, stripInvisible, hasAuditIssues, fixAuditPrompt, implementPrompt, syncTokenChips } from './design-canvas-panels';
import { commentBox, selectionOf, type Board, type Pick, type Selection } from './design-canvas-frames';
import { DOCKED_WRAP_WIDTH, ROW_ADVANCE_PX, STACKED_STUDIO_MAX_WIDTH, type View } from './design-canvas-layout';
import type { BoardPlacementPatch, DesignComment, DesignTool, StudioPanelTab } from './design-studio-types';
import { canvasZoomOwner, zoomShortcutDirection } from './ui-size';

export const FIELD = 'input,textarea,select,[contenteditable]';
const CANVAS_CONTROL = `button,[role="button"],.design-board-actions,.design-draft-pin,${FIELD}`;
/** A comment pin, or the Full View draft pin: never an element to hover-outline. */
const PIN_TARGET = '.design-pin,.design-draft-pin';
/** Clicks this close together are one double-click: the rail state before its first click is what it restores. */
const DOUBLE_CLICK_MS = 600;
/** After Full View opens from the thread, how near its opening click a canvas click must land to be taken as the rest
 *  of that double-click rather than a selection. */
const OPEN_GUARD_RADIUS_PX = 24;
/** A pointer must travel this far before a press becomes a drag. */
const DRAG_SLOP_PX = 4;
const WHEEL_SETTLE_MS = 140, MICRO_WHEEL_WINDOW_MS = 600;
const TOOL_KEYS: Record<string, DesignTool> = { v: 'select', h: 'hand', m: 'measure', c: 'comment' };
const TABS: StudioPanelTab[] = ['system', 'inspect', 'comments', 'history'];
const TOOLS: DesignTool[] = ['select', 'hand', 'measure', 'comment'];
const ROVING_KEYS = ['ArrowRight', 'ArrowLeft', 'Home', 'End'];
/** Focusable by Tab right now: enabled, in the tab order and rendered (a hidden strip's buttons are not). */
const tabbable = (el: HTMLElement): boolean => el.tabIndex >= 0 && !el.matches(':disabled') && el.getClientRects().length > 0
  && !el.closest('[data-strip-clipped], [inert]') && getComputedStyle(el).visibility === 'visible';
/** Shown and usable right now, whatever its tabindex: a strip button the roving tabindex may move to. */
const stripShown = (el: HTMLElement): boolean => !el.matches(':disabled') && el.getClientRects().length > 0
  && !el.closest('[data-strip-clipped], [inert]') && getComputedStyle(el).visibility === 'visible';
/** A board's quick-action strip buttons that show now, in reading order. */
const stripButtons = (boardEl: HTMLElement): HTMLElement[] => [...boardEl.querySelectorAll<HTMLElement>('.design-board-actions button')].filter(stripShown);
/** A board's quick-action strip is one Tab stop (a roving tabindex): the button last moved to while it still shows,
 *  else the first that shows. Every other strip button leaves the Tab order. Returns the stop (undefined when none shows). */
export function syncStripStop(boardEl: HTMLElement, to?: HTMLElement): HTMLElement | undefined {
  const all = [...boardEl.querySelectorAll<HTMLElement>('.design-board-actions button')], shown = all.filter(stripShown);
  const stop = to && shown.includes(to) ? to : shown.find(el => el.tabIndex === 0) ?? shown[0];
  for (const el of all) { const index = el === stop ? 0 : -1; if (el.tabIndex !== index) el.tabIndex = index; }
  return stop;
}
/** The comment pins over `boardEl` that show now (frames.ts `.design-pin`: marks are the world's children, not the board's). */
export function boardPins(boardEl: HTMLElement): HTMLElement[] {
  const world = boardEl.parentElement, name = boardEl.dataset.board;
  if (!world || name === undefined) return [];
  return [...world.querySelectorAll<HTMLElement>(`:scope > .design-mark[data-board="${CSS.escape(name)}"] > .design-pin`)].filter(stripShown);
}
/** A board's pins are one Tab stop (a roving tabindex, as its strip): the pin last moved to, else the first. */
export function syncPinStop(boardEl: HTMLElement, to?: HTMLElement): HTMLElement | undefined {
  const name = boardEl.dataset.board, world = boardEl.parentElement;
  if (!world || name === undefined) return undefined;
  const all = [...world.querySelectorAll<HTMLElement>(`:scope > .design-mark[data-board="${CSS.escape(name)}"] > .design-pin`)], shown = all.filter(stripShown);
  const stop = to && shown.includes(to) ? to : shown.find(el => el.tabIndex === 0) ?? shown[0];
  for (const el of all) { const index = el === stop ? 0 : -1; if (el.tabIndex !== index) el.tabIndex = index; }
  return stop;
}
/** The board a pin marks. */
const pinBoard = (world: HTMLElement, target: HTMLElement): HTMLElement | null => {
  const name = target.matches('.design-pin') ? target.closest<HTMLElement>('.design-mark')?.dataset.board : undefined;
  return name === undefined ? null : world.querySelector<HTMLElement>(`:scope > .design-board[data-board="${CSS.escape(name)}"]`);
};
/** Screen room kept above a board revealed by keyboard focus (its name and the quick-action strip over it), and beside it. */
const REVEAL_HEAD_PX = 64, REVEAL_SIDE_PX = 12;

export type StudioInputHost = {
  root: HTMLElement; viewport: HTMLElement; world: HTMLElement;
  tool(name: string): HTMLButtonElement;
  $<T extends HTMLElement>(selector: string): T;
  boards: Board[];
  wrap: ReadonlyMap<object, unknown> | null;
  view: View;
  selected: Selection | null;
  activeName: string;
  readonly focusedBoardName: string | null;
  readonly userAdjustedView: boolean;
  readonly mode: DesignTool;
  readonly tab: StudioPanelTab;
  readonly fullView: boolean;
  readonly expanded: boolean;
  host: { compose(prompt: string): void; notify(text: string): void; onFullViewChange?(full: boolean): void };
  notes: {
    pick(): Pick | null; hasDraft(): boolean; setPick(pick: Pick | null): void; render(): void; releasePick(): void; all(): DesignComment[];
    cancelDraft(): void; toggle(index: number): void; remove(index: number): Promise<unknown>;
  };
  sys: { confirming(): boolean; cancelExtraction(restoreFocus?: boolean): void; comparing(): boolean; closeComparison(restoreFocus?: boolean): void; save(extract: boolean, confirmed?: boolean): Promise<unknown>; reload(): void };
  layers: { key(event: KeyboardEvent, row: HTMLElement): boolean; render(): void; focus(row: HTMLElement): void; toggle(row: HTMLElement): void };
  edits: { editing(): boolean; editText(target: Selection): void; writeElement(b: Board, selector: string, change: (el: HTMLElement) => void): Promise<unknown>; draftText(): string | null; applyDraft(): Promise<unknown>; dismissRecovery(): void };
  history: { remember(b: Board, patch: BoardPlacementPatch, origin?: { x: number; y: number }): void; travel(redo: boolean): Promise<void>; createBoard(source?: Board): Promise<unknown> };
  active(): Board | undefined;
  /** Flips `b` between light and dark (dropping a Full View card theme it showed), as one saved, undoable step. */
  toggleBoardTheme(b: Board): void;
  stopFocus(): void;
  hitAt(clientX: number, clientY: number): Selection | null;
  hover(next: Selection | null): void;
  /** A comment pin was clicked or pressed: the Comments panel opens, scrolled to that comment and highlighting it. */
  openComment(id: string): void;
  clearHover(): void;
  layout(): void;
  place(): void;
  userMoved(keepFraming?: boolean): void;
  clampWrapView(next: View): View;
  clampReadingView(next: View, board: Board): View;
  zoom(factor: number, px?: number, py?: number): void;
  fit(): void;
  scrollDockedGrid(): void;
  snapDockedGrid(startY: number, intent: number): void;
  keyboardPanView(dx: number, dy: number, edge?: 'start' | 'end'): View;
  /** The docked grid's boards in reading order (row by row, left to right); null off the docked grid. */
  dockedOrder(): Board[] | null;
  /** The camera y that shows docked board `b` whole on a row's name line, or null when it already shows. */
  revealRowY(b: Board): number | null;
  /** Deletes a listed board the Studio could not read (its rail row's Delete). */
  deleteBroken(name: string): void;
  /** New artboard: asks for its name in an inline field at `anchor` first. */
  promptNewBoard(anchor: HTMLElement): void;
  /** Closes an open New artboard or Rename field, wherever focus is; true when one was open. */
  closeNameField(): boolean;
  syncFrameResidency(): void;
  renderBoardList(): void;
  renderInspector(): void;
  renderSuggestions(): void;
  paintMarks(): void;
  /** `at`: the viewport point a pointer click landed on (Full View draws its draft pin there). */
  pinComment(pick: Pick, at?: { x: number; y: number }): void;
  select(next: Selection): void;
  setMode(next: DesignTool, focusViewport?: boolean): void;
  setTab(next: StudioPanelTab, userToggled?: boolean): void;
  setInspectorOpen(on: boolean, userToggled?: boolean): void;
  syncCommentsPanel(): void;
  syncFullBoard(name: string): void;
  focusBoard(b: Board, box?: Pick['bbox'], options?: { instant?: boolean; auto?: boolean }): void;
  openFullView(requested?: string, origin?: { rect?: DOMRect | null; trigger?: HTMLElement | null; point?: { x: number; y: number } }): void;
  exitFullView(): void;
  setPreviewTheme(next: 'light' | 'dark'): void;
  /** Reset layout over an unreadable canvas.json (the recovery banner). */
  resetLayout(): Promise<void>;
  recoverPlacementSave(retry: boolean): Promise<void>;
  setExpanded(on: boolean): void;
  toggleThreadStrip(): void;
  refresh(): Promise<void>;
  fail(message: string, error: unknown): void;
};

/** Wires every Studio listener onto `s.root` and its viewport; returns the gesture state the rest of the Studio reads. */
export function bindStudioInput(s: StudioInputHost) {
  const { root, viewport, world, tool } = s;
  /** `pan`: a header drag in the docked grid pans instead, so wrapped display positions are never saved. */
  let drag: { pointerId: number; x: number; y: number; vx: number; vy: number; moved: boolean; board?: Board; pan?: boolean; stray?: boolean } | null = null;
  // Native-style handlers also support PandaCode's pointer-drag replay in WKWebView.
  let nativeBoardDrag: { board: Board; dx: number; dy: number } | null = null;
  let spacePan: { panned: boolean } | null = null, altMeasure = false;
  let wheelSettle: ReturnType<typeof setTimeout> | undefined;
  let wheelStartY: number | undefined;
  let wheelDelta = 0, microWheel: { delta: number; at: number } | undefined;
  function cancelWheelSettle(): void {
    clearTimeout(wheelSettle); wheelSettle = undefined; wheelStartY = undefined; wheelDelta = 0; microWheel = undefined;
  }
  /** The docked rail before a single click selected an element, so the double-click that opens Full View undoes it. */
  let dockedClick: { board: string; tab: StudioPanelTab; rightOpen: string | undefined; pick: Pick | null; at: number } | null = null;
  /** Full View just opened from the thread: until `until`, a canvas click near `point` (or one of count 2+) finishes
   *  the double-click that opened it and selects nothing. Escape, toolbar buttons and clicks elsewhere are never held. */
  let openGuard: { until: number; point: { x: number; y: number } | null } | null = null;

  /* ---------- pointer ---------- */
  root.addEventListener('pointerdown', cancelWheelSettle, { capture: true });
  viewport.addEventListener('pointerdown', event => {
    s.stopFocus();
    if (drag || event.button !== 0 || (event.target as Element).closest(CANVAS_CONTROL)) return;
    const header = spacePan ? null : (event.target as Element).closest<HTMLElement>('[data-board-drag]');
    const b = header ? s.boards.find(b => b.name === header.dataset.boardDrag) : undefined;
    if (header || spacePan) event.preventDefault();
    const movable = !!b && !s.wrap, view = s.view;
    drag = { pointerId: event.pointerId, x: event.clientX, y: event.clientY, vx: movable && b ? b.x : view.x, vy: movable && b ? b.y : view.y, moved: false, board: b, pan: !movable, stray: strayOpenClick(event.clientX, event.clientY, 0) };
    viewport.setPointerCapture(event.pointerId); viewport.focus({ preventScroll: true });
  });
  // Pointer events carry no click count: the mousedown that follows its pointerdown does.
  viewport.addEventListener('mousedown', event => { if (drag && strayOpenClick(event.clientX, event.clientY, event.detail)) drag.stray = true; });
  viewport.addEventListener('pointermove', event => {
    if (!drag) {
      if (spacePan) return;
      // A comment pin (or its preview, which belongs to the pin) over an element is not that element: hovering it
      // outlines nothing, so the pin and its preview read on their own (design-canvas.css `.design-pin`).
      if ((event.target as Element).closest(PIN_TARGET)) s.clearHover();
      else s.hover(s.hitAt(event.clientX, event.clientY));
      return;
    }
    if (event.pointerId !== drag.pointerId) return;
    const dx = event.clientX - drag.x, dy = event.clientY - drag.y;
    if (!drag.moved && Math.hypot(dx, dy) < DRAG_SLOP_PX) return;
    drag.moved = true; s.clearHover(); viewport.classList.add('design-panning');
    if (drag.board && !drag.pan) { drag.board.x = drag.vx + dx / s.view.z; drag.board.y = drag.vy + dy / s.view.z; s.layout(); }
    else { s.userMoved(); if (spacePan) spacePan.panned = true; s.view = s.clampWrapView({ ...s.view, x: drag.vx + dx, y: drag.vy + dy }); s.place(); }
  });
  viewport.addEventListener('pointerup', event => {
    if (drag?.pointerId !== event.pointerId) return;
    const ended = drag; drag = null; viewport.classList.remove('design-panning');
    if (viewport.hasPointerCapture(event.pointerId)) viewport.releasePointerCapture(event.pointerId);
    if ((event.target as Element).closest(CANVAS_CONTROL)) return;
    if (ended.board) {
      if (ended.moved) { if (!ended.pan) s.history.remember(ended.board, { x: ended.board.x, y: ended.board.y }, { x: ended.vx, y: ended.vy }); }
      else { s.activeName = ended.board.name; s.syncFullBoard(ended.board.name); s.syncFrameResidency(); s.layers.render(); s.renderBoardList(); }
      return;
    }
    if (ended.moved || s.mode === 'hand' || spacePan) return;
    if (ended.stray) { clearSelection(); return; }
    const next = s.hitAt(event.clientX, event.clientY); if (!next) return;
    // Docked in the app, the first click of a double-click selects: remember the rail, so the double-click that
    // opens Full View can put it back.
    const now = performance.now();
    if (!s.fullView && s.host.onFullViewChange && (!dockedClick || now - dockedClick.at > DOUBLE_CLICK_MS)) dockedClick = { board: next.artboard, tab: s.tab, rightOpen: root.dataset.rightOpen, pick: s.notes.pick(), at: now };
    if (s.mode === 'comment') s.pinComment(next, { x: event.clientX, y: event.clientY });
    else s.select(next);
  });
  /* ---------- keyboard focus on boards ---------- */
  // Tab onto a board, or into its quick actions, brings it on screen, since the canvas camera owns the scroll.
  world.addEventListener('focusin', event => {
    // A comment pin is a mark beside its board in the DOM (after every board): it counts as its board's.
    const el = event.target as HTMLElement, boardEl = el.closest<HTMLElement>('.design-board') ?? pinBoard(world, el);
    if (!boardEl) return;
    // Pointer focus never moves the camera: a press on a quick action must land where it started.
    if (!document.documentElement.hasAttribute('data-keyboard-focus')) return;
    if (redirectGridEntry(el, event.relatedTarget as Node | null)) return;
    revealBoard(boardEl, el);
  });
  /** The Tab press focus is moving on (its direction), so only Tab entering the grid is redirected, never focus a
   *  script returns to a board (Full View's exit). */
  let tabPress: { back: boolean; at: number } | null = null;
  const gridTab = (event: KeyboardEvent) => event.key === 'Tab' && !event.ctrlKey && !event.metaKey && !isImeKey(event);
  root.addEventListener('keydown', event => { if (gridTab(event)) tabPress = { back: event.shiftKey, at: performance.now() }; }, { capture: true });
  /** Tab entering the docked grid from outside lands where its reading order starts: the first board coming forward
   *  (row 1, column 1), the last board's last stop coming back, whatever the boards' DOM order. */
  function redirectGridEntry(el: HTMLElement, from: Node | null): boolean {
    const order = s.dockedOrder(), press = tabPress && performance.now() - tabPress.at < 500 ? tabPress : null;
    tabPress = null;
    if (!press || !order?.length || (from && world.contains(from))) return false;
    const board = press.back ? order.at(-1)!.el : order[0].el;
    if (board !== el) board.focus({ preventScroll: true });
    // Coming back: on to that board's last quick action, which shows once the board holds focus.
    const last = press.back ? boardStops(board).at(-1) : undefined;
    if (last && last !== document.activeElement) last.focus({ preventScroll: true });
    return board !== el || (!!last && last !== el);
  }
  /** A board's Tab stops: the board, its quick-action strip's one stop, then its comment pins' one stop (roving
   *  tabindex), each while it shows (the strip only while its board holds focus). */
  const boardStops = (boardEl: HTMLElement): HTMLElement[] => {
    const stop = syncStripStop(boardEl), pin = syncPinStop(boardEl);
    return [boardEl, ...[stop, pin].filter((el): el is HTMLElement => !!el && tabbable(el))];
  };
  // Focus reaching a board (or its strip) keeps that strip's one Tab stop on a button that shows, so the browser's own
  // Tab order (outside the docked grid) also takes the board, then one strip stop.
  // Shift+Tab arriving on a board from a later stop goes on to its strip's stop (the board's last), as in the docked grid.
  let shiftTabAt = -Infinity;
  root.addEventListener('keydown', event => { if (gridTab(event) && event.shiftKey) shiftTabAt = performance.now(); }, { capture: true });
  world.addEventListener('focusin', event => {
    const target = event.target as HTMLElement, boardEl = target.closest<HTMLElement>('.design-board');
    if (!boardEl || !world.contains(boardEl)) return;
    const stop = syncStripStop(boardEl, target.closest<HTMLElement>('.design-board-actions button') ?? undefined);
    const from = event.relatedTarget as Node | null;
    const backInto = target === boardEl && performance.now() - shiftTabAt < 500 && !!from && !boardEl.contains(from)
      && !!(boardEl.compareDocumentPosition(from) & Node.DOCUMENT_POSITION_FOLLOWING);
    if (backInto && stop && tabbable(stop)) { shiftTabAt = -Infinity; stop.focus({ preventScroll: true }); }
  });
  // The arrows, Home and End move along a board's strip; the strip keeps the button they land on as its Tab stop.
  world.addEventListener('keydown', event => {
    const target = event.target as HTMLElement, button = target.closest<HTMLElement>('.design-board-actions button');
    const boardEl = button?.closest<HTMLElement>('.design-board');
    if (!button || !boardEl || isImeKey(event) || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
    if (!['ArrowRight', 'ArrowLeft', 'ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const buttons = stripButtons(boardEl), at = buttons.indexOf(button);
    if (at < 0 || !buttons.length) return;
    const next = event.key === 'Home' ? buttons[0] : event.key === 'End' ? buttons.at(-1)!
      : buttons[(at + (event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1 : buttons.length - 1)) % buttons.length];
    event.preventDefault(); event.stopPropagation();
    syncStripStop(boardEl, next);
    next.focus({ preventScroll: true });
  });
  // The arrows, Home and End move between one board's pins; Enter and Space press the pin (a button) as usual.
  world.addEventListener('keydown', event => {
    const target = event.target as HTMLElement, boardEl = target.matches('.design-pin') ? pinBoard(world, target) : null;
    if (!boardEl || isImeKey(event) || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
    if (!['ArrowRight', 'ArrowLeft', 'ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const pins = boardPins(boardEl), at = pins.indexOf(target);
    if (at < 0) return;
    const next = event.key === 'Home' ? pins[0] : event.key === 'End' ? pins.at(-1)!
      : pins[(at + (event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1 : pins.length - 1)) % pins.length];
    event.preventDefault(); event.stopPropagation();
    syncPinStop(boardEl, next);
    next.focus({ preventScroll: true });
  });
  /** Tab and Shift+Tab inside the docked grid follow its reading order (row by row, left to right, each board's quick
   *  actions right after it), never the boards' DOM order, and no board element ever moves (a moved iframe reloads). */
  world.addEventListener('keydown', event => {
    if (!gridTab(event)) return;
    const target = event.target as HTMLElement, boardEl = target.closest<HTMLElement>('.design-board') ?? pinBoard(world, target), order = s.dockedOrder();
    const index = order?.findIndex(b => b.el === boardEl) ?? -1;
    if (!order || !boardEl || index < 0) return;
    const stops = boardStops(boardEl), at = stops.indexOf(target);
    let next: HTMLElement | undefined;
    if (event.shiftKey) next = at > 0 ? stops[at - 1] : index > 0 ? order[index - 1].el : viewport;
    else next = at >= 0 && at < stops.length - 1 ? stops[at + 1] : index < order.length - 1 ? order[index + 1].el : afterGrid();
    if (!next) return;
    event.preventDefault();
    next.focus({ preventScroll: true });
    // Back onto the previous board: on to its last quick action, which shows now that it holds focus.
    if (event.shiftKey && at <= 0 && index > 0) boardStops(next).at(-1)?.focus({ preventScroll: true });
  });
  /** The first Tab stop after the docked grid (the tool dock, the More boards cue). */
  function afterGrid(): HTMLElement | undefined {
    return [...root.querySelectorAll<HTMLElement>('button, [tabindex], input, select, textarea, a[href]')]
      .find(el => !world.contains(el) && !!(world.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) && !el.contains(world) && tabbable(el));
  }
  // Focus moving into a board can still scroll the overflow-hidden viewport: the camera owns placement, so undo it.
  viewport.addEventListener('scroll', () => { if (viewport.scrollTop || viewport.scrollLeft) { viewport.scrollTop = 0; viewport.scrollLeft = 0; } });
  /** Pans the camera the least that shows the focused element, or the board's thumbnail with its name and quick actions. In the
   *  docked grid the camera comes to rest on a row's name line (`revealRowY`), so no row above is left decapitated. */
  function revealBoard(boardEl: HTMLElement, focused: HTMLElement): void {
    // Native focus scrolls before focusin; measure against the camera after undoing that hidden scroll.
    viewport.scrollTop = 0; viewport.scrollLeft = 0;
    const boardFocus = focused === boardEl;
    const body = (boardFocus ? boardEl.querySelector<HTMLElement>('.design-board-body') : focused)?.getBoundingClientRect(), box = viewport.getBoundingClientRect();
    const b = s.boards.find(b => b.el === boardEl);
    if (!body || !b) return;
    const framedFull = s.fullView && !s.wrap && s.focusedBoardName === b.name && s.active()?.name === b.name;
    // Tab onto an auto-framed Full View board is focus navigation, not a manual pan: keep auto-framing intact so
    // subsequent resizes still re-fit it instead of dropping `focusedBoardName` or stranding the camera.
    if (boardFocus && framedFull && !s.userAdjustedView) return;
    const top = body.top - (boardFocus ? REVEAL_HEAD_PX : REVEAL_SIDE_PX), bottom = body.bottom + (boardFocus ? 0 : REVEAL_SIDE_PX);
    const left = body.left - REVEAL_SIDE_PX, right = body.right + REVEAL_SIDE_PX;
    const snapY = s.wrap ? s.revealRowY(b) : null;
    const dy = s.wrap ? (snapY === null ? 0 : snapY - s.view.y) : top < box.top ? box.top - top : bottom > box.bottom ? Math.max(box.bottom - bottom, box.top - top) : 0;
    const dx = left < box.left ? box.left - left : right > box.right ? Math.max(box.right - right, box.left - left) : 0;
    if (Math.abs(dx) < .5 && Math.abs(dy) < .5) return;
    s.stopFocus();
    s.userMoved(framedFull);
    const next = { ...s.view, x: s.view.x + dx, y: s.view.y + dy };
    s.view = framedFull ? s.clampReadingView(next, b) : s.clampWrapView(next);
    s.place();
  }
  /** Enter or Space on a focused board: docked in the app it opens in Full View (as a double-click does); elsewhere the
   *  camera frames it and it becomes the active board. */
  /** C on a focused board: the Comment tool, its draft pinned to the board's page and focused, announced. False when
   *  the board's page cannot be pinned (not loaded, read-only, a save in flight): plain C then arms the tool. */
  function commentOnBoard(boardEl: HTMLElement): boolean {
    const b = s.boards.find(b => b.el === boardEl), doc = b?.frame.contentDocument, body = doc && safeDocumentBody(doc);
    if (!b || !body) return false;
    s.setMode('comment', false);
    if (s.mode !== 'comment') return false;
    s.pinComment(selectionOf(b, body as HTMLElement));
    if (s.notes.pick()?.artboard !== b.name) return false;
    s.$('.design-announcement').textContent = `Commenting on ${stripInvisible(b.name)} page`;
    return true;
  }
  /** C with a selection: the Comment tool, its draft pinned to the selected element and focused, announced. False with
   *  no live selection or when it cannot be pinned (read-only, a save in flight): plain C then arms the tool. */
  function commentOnSelection(): boolean {
    const selected = s.selected;
    if (!selected?.element.isConnected || !s.boards.some(b => b.name === selected.artboard)) return false;
    s.setMode('comment', false);
    if (s.mode !== 'comment') return false;
    s.pinComment(selected);
    const pick = s.notes.pick();
    if (pick?.artboard !== selected.artboard || pick.selector !== selected.selector) return false;
    s.$('.design-announcement').textContent = `Commenting on ${stripInvisible(safeElementTagName(selected.element).toLowerCase())} in ${stripInvisible(selected.artboard)}`;
    return true;
  }
  function openFocusedBoard(boardEl: HTMLElement): void {
    const b = s.boards.find(b => b.el === boardEl); if (!b) return;
    if (!s.fullView && s.host.onFullViewChange) {
      clearSelection();
      s.openFullView(b.name, { rect: b.el.querySelector<HTMLElement>('.design-board-body')!.getBoundingClientRect(), trigger: boardEl });
    }
    else s.focusBoard(b);
  }
  viewport.addEventListener('pointercancel', event => {
    if (drag?.pointerId !== event.pointerId) return;
    if (drag.board && drag.moved && !drag.pan) s.history.remember(drag.board, { x: drag.board.x, y: drag.board.y }, { x: drag.vx, y: drag.vy });
    drag = null; viewport.classList.remove('design-panning');
  });
  viewport.addEventListener('pointerleave', () => { if (!drag) s.clearHover(); });
  // On the Studio, not the viewport: docked, the first click's Inspect rail can shorten the canvas so far that the
  // second click lands outside it (on the rail or the pane's intro), yet it is still a double-click on that board.
  root.addEventListener('dblclick', event => {
    // The click that followed a Full View opener cannot start an in-place text edit.
    if (strayOpenClick(event.clientX, event.clientY, 0)) { event.preventDefault(); return; }
    const inViewport = viewport.contains(event.target as Node);
    // Docked in the app (a host that shows Full View), a double-click on any board opens it in Full View; the clicks
    // before it still select or pin as usual. Full View and the standalone canvas edit text in place.
    // The pointer capture taken on pointerdown retargets the event to the viewport: the board is found at the point.
    const under = document.elementsFromPoint(event.clientX, event.clientY);
    if (!s.fullView && s.host.onFullViewChange && !under[0]?.closest(CANVAS_CONTROL)) {
      const el = inViewport ? under.map(el => el.closest<HTMLElement>('.design-board')).find(el => !!el && world.contains(el)) : undefined;
      // The grid moved under the second click: the board the first click hit still opens.
      const clicked = dockedClick && performance.now() - dockedClick.at <= DOUBLE_CLICK_MS * 2 ? dockedClick.board : undefined;
      const b = s.boards.find(b => b.el === el) ?? s.boards.find(b => b.name === clicked);
      if (b) {
        event.preventDefault(); undoDockedClick();
        s.openFullView(b.name, { rect: b.el.querySelector<HTMLElement>('.design-board-body')!.getBoundingClientRect(), trigger: b.el });
        return;
      }
    }
    if (!inViewport || s.mode !== 'select') return; const next = s.hitAt(event.clientX, event.clientY); if (next) s.edits.editText(next);
  });
  /** True for a canvas click finishing the double-click that just opened Full View (see `openGuard`). */
  function strayOpenClick(x: number, y: number, count: number): boolean {
    if (!openGuard || !s.fullView) return false;
    if (performance.now() > openGuard.until) { openGuard = null; return false; }
    return count >= 2 || (!!openGuard.point && Math.hypot(x - openGuard.point.x, y - openGuard.point.y) <= OPEN_GUARD_RADIUS_PX);
  }
  /** A board opens without an element selection, so the first Escape can leave Full View. */
  function clearSelection(): void {
    if (!s.selected) return;
    s.selected = null; s.clearHover(); s.paintMarks(); s.layers.render(); s.renderInspector();
  }
  /** The clicks before a docked double-click selected an element (or pinned a comment) and opened the rail on it:
   *  Full View opens with neither, the rail as it was, so one Escape goes back. */
  function undoDockedClick(): void {
    const before = dockedClick && performance.now() - dockedClick.at <= DOUBLE_CLICK_MS * 2 ? dockedClick : null;
    dockedClick = null;
    s.selected = null; s.clearHover();
    if (before && s.notes.pick() !== before.pick && !s.notes.hasDraft()) { s.notes.setPick(before.pick); s.notes.render(); }
    s.paintMarks(); s.layers.render(); s.renderInspector();
    if (!before) return;
    if (before.tab !== s.tab) s.setTab(before.tab);
    if (before.rightOpen === 'false' && root.dataset.rightOpen !== 'false') {
      root.dataset.rightOpen = 'false'; tool('inspector').setAttribute('aria-pressed', 'false'); s.syncCommentsPanel();
    }
  }
  viewport.addEventListener('dragstart', event => {
    const header = (event.target as Element).closest<HTMLElement>('[data-board-drag]');
    const b = s.boards.find(b => b.name === header?.dataset.boardDrag); if (!b) return;
    s.stopFocus();
    // The docked grid is display-only: its boards are not moved by drag (Full View or a wider pane can).
    if (s.wrap) { event.preventDefault(); return; }
    const rect = viewport.getBoundingClientRect(), view = s.view;
    nativeBoardDrag = { board: b, dx: (event.clientX - rect.left - view.x) / view.z - b.x, dy: (event.clientY - rect.top - view.y) / view.z - b.y };
    event.dataTransfer?.setData('text/plain', b.name); if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move';
  });
  viewport.addEventListener('dragover', event => { if (nativeBoardDrag) event.preventDefault(); });
  viewport.addEventListener('drop', event => {
    if (!nativeBoardDrag) return; event.preventDefault(); const rect = viewport.getBoundingClientRect(), { board: b, dx, dy } = nativeBoardDrag, view = s.view;
    const x = (event.clientX - rect.left - view.x) / view.z - dx, y = (event.clientY - rect.top - view.y) / view.z - dy;
    const origin = { x: b.x, y: b.y };
    Object.assign(b, { x, y });
    s.history.remember(b, { x, y }, origin); nativeBoardDrag = null;
  });
  viewport.addEventListener('dragend', () => { nativeBoardDrag = null; });
  viewport.addEventListener('wheel', event => {
    if ((event.target as Element).closest('[contenteditable]')) return;
    const dockedBurst = s.wrap && !drag && !event.shiftKey && !event.ctrlKey && !event.metaKey;
    const at = performance.now();
    const carry = dockedBurst && wheelStartY === undefined && microWheel && at - microWheel.at <= MICRO_WHEEL_WINDOW_MS
      && Math.sign(microWheel.delta) === -Math.sign(event.deltaY) ? microWheel.delta : 0;
    if (!dockedBurst || wheelStartY === undefined) s.stopFocus();
    event.preventDefault(); const rect = viewport.getBoundingClientRect(), view = s.view;
    if (event.ctrlKey || event.metaKey) s.zoom(Math.exp(-event.deltaY / 300), event.clientX - rect.left, event.clientY - rect.top);
    else if (s.fullView && s.focusedBoardName === s.active()?.name) {
      const dx = event.shiftKey ? event.deltaX || event.deltaY : event.deltaX;
      s.view = s.keyboardPanView(-dx, event.shiftKey ? 0 : -event.deltaY);
      s.userMoved(true); s.place(); s.clearHover();
    }
    else if (event.shiftKey) { s.userMoved(); s.view = s.clampWrapView({ ...view, x: view.x - (event.deltaX || event.deltaY) }); s.place(); }
    else if (s.wrap) {
      // The docked grid scrolls between its first and last rows: never off into blank canvas, and an unmoved
      // camera stays the grid's own (a refit still follows new boards).
      let y = view.y - event.deltaY;
      if (event.deltaY && dockedBurst) {
        const startY = wheelStartY ??= view.y;
        wheelDelta += carry - event.deltaY;
        const delta = wheelDelta;
        const advances = Math.abs(delta) >= ROW_ADVANCE_PX;
        // Hold a settled row through tiny ticks, then use their accumulated distance once they can advance it.
        y = advances ? startY + delta : startY;
        clearTimeout(wheelSettle);
        wheelSettle = setTimeout(() => {
          cancelWheelSettle();
          if (advances) s.snapDockedGrid(startY, delta);
          else microWheel = { delta, at };
        }, WHEEL_SETTLE_MS);
      }
      const next = s.clampWrapView({ ...view, x: view.x - event.deltaX, y });
      if (Math.abs(next.x - view.x) < .5 && Math.abs(next.y - view.y) < .5) return;
      s.userMoved(); s.view = next; s.place(); s.clearHover();
    }
    else {
      s.userMoved(); s.view = { ...view, x: view.x - event.deltaX, y: view.y - event.deltaY }; s.place();
    }
  }, { passive: false });

  /* ---------- keyboard ---------- */
  document.addEventListener('keydown', event => {
    const direction = zoomShortcutDirection(event);
    if (direction === undefined || canvasZoomOwner(event.target) !== root) return;
    event.preventDefault();
    event.stopPropagation();
    s.zoom(direction === 0 ? 1 / s.view.z : direction < 0 ? .8 : 1.25);
  }, true);
  viewport.addEventListener('keydown', event => {
    const target = event.target as Element;
    if (event.defaultPrevented || isImeKey(event) || event.ctrlKey || event.metaKey || event.altKey || target.closest(`button,${FIELD}`) || document.querySelector('.workspace.settings-open')) return;
    const step = event.shiftKey ? 200 : 80;
    let dx = 0, dy = 0, edge: 'start' | 'end' | undefined;
    switch (event.key) {
      case 'ArrowUp': dy = step; break;
      case 'ArrowDown': dy = -step; break;
      case 'ArrowLeft': dx = step; break;
      case 'ArrowRight': dx = -step; break;
      case 'PageUp': dy = Math.round(viewport.clientHeight * .85); break;
      case 'PageDown': dy = -Math.round(viewport.clientHeight * .85); break;
      case 'Home': edge = 'start'; break;
      case 'End': edge = 'end'; break;
      default: return;
    }
    event.preventDefault();
    s.stopFocus();
    s.userMoved(s.fullView && !s.wrap);
    s.view = s.keyboardPanView(dx, dy, edge); s.place(); s.clearHover();
  });
  function endSpacePan(): void { if (!spacePan) return; spacePan = null; viewport.dataset.tool = s.mode; viewport.classList.remove('design-space-pan'); }
  function closeLayersOverlay(restoreFocus = false): boolean {
    const rail = s.$('.design-left-rail');
    if (root.dataset.leftOpen !== 'true' || getComputedStyle(rail).position !== 'absolute') return false;
    const returnToLayers = restoreFocus || rail.contains(document.activeElement);
    // Narrow-pane dismissal clears the overlay flag without persisting a collapsed rail into wider/Full View layouts.
    delete root.dataset.leftOpen;
    tool('layers').setAttribute('aria-pressed', 'false');
    if (returnToLayers) tool('layers').focus({ preventScroll: true });
    return true;
  }
  root.addEventListener('click', event => {
    if (!(event.target as Element).closest('.design-left-rail, [data-design="layers"], .design-name-field')) closeLayersOverlay();
  });
  root.addEventListener('keydown', event => {
    if (event.key !== 'Escape' || isImeKey(event)) return;
    // The name field's own Escape cancels only the field and returns focus to its anchor (design-canvas-rail.ts
    // `createNameField`).
    if ((event.target as Element | null)?.closest?.('.design-name-field')) return;
    // A field still open with focus elsewhere (a busy field, a click that moved focus to the canvas) takes this
    // Escape the same way, so it is never left orphaned over the thread once Full View ends.
    if (s.closeNameField()) { event.preventDefault(); event.stopPropagation(); return; }
    const closedLayers = closeLayersOverlay(true);
    if (closedLayers) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (root.dataset.rightOpen !== 'false' && s.tab === 'system') {
      if (s.sys.confirming()) {
        event.preventDefault();
        event.stopPropagation();
        s.sys.cancelExtraction();
        return;
      }
      if (s.sys.comparing()) {
        event.preventDefault();
        event.stopPropagation();
        s.sys.closeComparison(true);
        return;
      }
    }
  }, { capture: true });
  // Canvas shortcuts work anywhere in the studio except where the user is typing.
  root.addEventListener('keydown', event => {
    const target = event.target as HTMLElement;
    // Settings covering the Studio (still loading, focus not yet moved) owns every key: Escape there closes Settings.
    if (isImeKey(event) || document.querySelector('.workspace.settings-open')) return;
    if (root.dataset.switching && event.key !== 'Escape') return;
    if (target.closest(FIELD)) { leaveField(event, target); return; }
    if (root.dataset.autoCollapsedInspector && target === tool('inspector') && gridTab(event) && !event.altKey && !event.shiftKey) {
      // WebKit's default Tab order can skip toolbar buttons.
      const next = tool('new');
      if (tabbable(next)) { event.preventDefault(); next.focus({ preventScroll: true }); return; }
    }
    const row = target.closest<HTMLElement>('[role="treeitem"]');
    if (row && !event.metaKey && !event.ctrlKey && !event.altKey && s.layers.key(event, row)) return;
    if (target.closest('.design-tool-dock') && ROVING_KEYS.includes(event.key) && !event.altKey && !event.shiftKey && !event.metaKey && !event.ctrlKey) {
      moveToolFocus(event.key, target); event.preventDefault(); return;
    }
    if (target.closest('[role="tab"]') && ROVING_KEYS.includes(event.key)) {
      const tabs = TABS, index = Math.max(0, tabs.indexOf(s.tab));
      s.setTab(event.key === 'Home' ? tabs[0] : event.key === 'End' ? tabs[tabs.length - 1] : tabs[(index + (event.key === 'ArrowRight' ? 1 : tabs.length - 1)) % tabs.length], true);
      root.querySelector<HTMLElement>(`[data-tab="${s.tab}"]`)?.focus(); event.preventDefault(); return;
    }
    const modified = event.metaKey || event.ctrlKey;
    if ((event.key === 'Enter' || event.key === ' ') && !modified && !event.altKey && target.classList.contains('design-board') && world.contains(target)) {
      event.preventDefault(); event.stopPropagation();
      if (!event.repeat) openFocusedBoard(target);
      return;
    }
    if (modified && event.key.toLowerCase() === 'z') { event.preventDefault(); event.stopPropagation(); void s.history.travel(event.shiftKey); return; }
    if (!modified && !event.altKey && event.shiftKey && (event.key === '!' || event.code === 'Digit1')) {
      event.preventDefault(); event.stopPropagation();
      s.fit();
      return;
    }
    // Hold Space to pan with any tool; a quick tap still presses the focused button.
    if (event.key === ' ' && !modified && !event.altKey && !target.closest('summary')) {
      event.preventDefault(); event.stopPropagation();
      if (!spacePan) { spacePan = { panned: false }; viewport.dataset.tool = 'hand'; viewport.classList.add('design-space-pan'); s.clearHover(); }
      return;
    }
    if (event.key === 'Escape') {
      event.stopPropagation(); event.preventDefault();
      // A first Escape clears a pick, selection or tool; with nothing left to clear it leaves Full View.
      const idle = !s.notes.pick() && !s.selected && s.mode === 'select' && !s.edits.editing();
      s.notes.releasePick(); s.selected = null; s.setMode('select'); s.renderInspector();
      if (idle && s.fullView) s.exitFullView();
      return;
    }
    if (modified) return;
    if (event.key === 'Alt') { altMeasure = true; if (s.selected) s.hover(s.selected); return; }
    const nextMode = TOOL_KEYS[event.key.toLowerCase()];
    // C with an element selected (on the canvas or in Layers) opens the comment draft on that element.
    if (nextMode === 'comment' && !event.altKey && !event.shiftKey && commentOnSelection()) {
      event.preventDefault(); event.stopPropagation();
      return;
    }
    // C on a keyboard-focused board pins a comment to its page (body) and moves focus into the draft.
    if (nextMode === 'comment' && !event.altKey && !event.shiftKey && target.classList.contains('design-board') && world.contains(target) && commentOnBoard(target)) {
      event.preventDefault(); event.stopPropagation();
      return;
    }
    if (!event.altKey && !event.shiftKey && nextMode) {
      event.preventDefault();
      s.setMode(nextMode, !(row && nextMode === 'comment'));
    }
  });
  /** The tool dock is one Tab stop (roving tabindex): the arrows, Home and End move focus among its tools, and the
   *  focused tool holds the stop until focus leaves the dock, which hands it back to the active tool. */
  function moveToolFocus(key: string, target: HTMLElement): void {
    const current = TOOLS.indexOf((target.closest<HTMLElement>('[data-design]')?.dataset.design ?? s.mode) as DesignTool);
    const index = key === 'Home' ? 0 : key === 'End' ? TOOLS.length - 1 : (Math.max(0, current) + (key === 'ArrowRight' ? 1 : TOOLS.length - 1)) % TOOLS.length;
    for (const [i, name] of TOOLS.entries()) tool(name).tabIndex = i === index ? 0 : -1;
    tool(TOOLS[index]).focus();
  }
  s.$('.design-tool-dock').addEventListener('focusout', event => {
    if (s.$('.design-tool-dock').contains(event.relatedTarget as Node | null)) return;
    for (const name of TOOLS) tool(name).tabIndex = name === s.mode ? 0 : -1;
  });
  /** Full View: Escape in a Studio field (a text field, Quick style's property <select>, an editable layer) leaves the
   *  field for the canvas, so the next Escape clears the selection and the one after leaves Full View. */
  function leaveField(event: KeyboardEvent, target: HTMLElement): void {
    const field = target.closest<HTMLElement>('input,textarea,select,[contenteditable]:not([contenteditable="false"])');
    if (event.key !== 'Escape' || !s.fullView || !field || event.defaultPrevented) return;
    event.preventDefault(); event.stopPropagation();
    field.blur(); viewport.focus({ preventScroll: true });
  }
  root.addEventListener('keyup', event => {
    if (event.key === 'Alt') { altMeasure = false; s.clearHover(); }
    if (event.key !== ' ' || !spacePan) return;
    event.preventDefault(); const tap = !spacePan.panned && !drag; endSpacePan();
    const pressed = (event.target as Element).closest<HTMLElement>('button:not(:disabled)'); if (tap && pressed && root.contains(pressed)) pressed.click();
  });
  root.addEventListener('focusout', event => { if (!root.contains(event.relatedTarget as Node | null)) endSpacePan(); });
  viewport.addEventListener('blur', () => { altMeasure = false; s.clearHover(); });

  /** Escape while Full View is on, from wherever focus is; true when the Studio took it. The host asks first (its
   *  keydown runs before `onFullKey`), so Escape never falls through to Stop a run behind Full View. Focus inside the
   *  Studio: its own handlers already answered (a field, a select or an editable layer was blurred back to the canvas)
   *  and Escape goes nowhere else. Focus outside it (plain Studio text clicked, an inspector tab): a first Escape clears
   *  a selection or tool, the next leaves Full View. A dialog, a menu, the toast or a field outside the Studio keep Escape. */
  function handleFullEscape(target: EventTarget | null): boolean {
    if (!s.fullView) return false;
    const el = target instanceof Element ? target : null;
    if (el && root.contains(el)) return true;
    // Settings opened over Full View closes first; Full View keeps the next Escape.
    if (document.querySelector('dialog[open], .floating-menu, .workspace.settings-open') || el?.closest(`${FIELD},#toast`)) return false;
    if (root.dataset.rightOpen !== 'false' && s.tab === 'system') {
      if (s.sys.confirming()) { s.sys.cancelExtraction(); return true; }
      if (s.sys.comparing()) { s.sys.closeComparison(true); return true; }
    }
    if (s.selected || s.mode !== 'select') { s.selected = null; s.setMode('select'); s.clearHover(); s.paintMarks(); s.renderInspector(); return true; }
    s.exitFullView();
    return true;
  }
  function onFullKey(event: KeyboardEvent): void {
    // The host's handler (main.ts) may have taken it already: never handled twice.
    if (event.key !== 'Escape' || isImeKey(event) || event.defaultPrevented) return;
    if (handleFullEscape(event.target)) event.preventDefault();
  }

  /* ---------- panels and buttons ---------- */
  s.$('.design-style-form select').addEventListener('change', () => s.renderSuggestions());
  // Typing a value keeps the token chips' pressed state on the token it names (none for a literal).
  s.$('.design-style-form input').addEventListener('input', () => syncTokenChips(s.$<HTMLFormElement>('.design-style-form')));
  s.$('.design-style-form').addEventListener('keydown', event => { if (event.key === 'Enter' && isImeKey(event)) event.preventDefault(); });
  s.$('.design-inspect').addEventListener('submit', event => {
    event.preventDefault(); const selected = s.selected; if (!selected) return;
    const b = s.boards.find(b => b.name === selected.artboard), form = event.target as HTMLFormElement;
    const property = form.querySelector('select')!.value, value = form.querySelector('input')!.value.trim();
    if (!b || !value) return;
    if (!CSS.supports(property, value) || /url\s*\(|[<>]/i.test(value)) { s.host.notify('Enter a valid style value or CSS token.'); return; }
    void s.edits.writeElement(b, selected.selector, el => safeElementStyle(el)?.setProperty(property, value));
  });
  root.addEventListener('click', event => {
    const el = (event.target as Element).closest<HTMLElement>('[data-design]');
    if (root.dataset.switching) {
      if (el?.dataset.design === 'back') s.exitFullView();
      return;
    }
    if (event.detail > 0 && strayOpenClick(event.clientX, event.clientY, event.detail)) {
      event.preventDefault();
      return;
    }
    if (!el) return;
    // A double-click landing on a board's quick actions (they sit inside its thumbnail) never duplicates it twice or
    // composes twice: the second click of the pair does nothing.
    if (event.detail >= 2 && (el.dataset.design === 'duplicate' || el.dataset.design === 'implement')) return;
    if (!canvasAction(el, event)) panelAction(el);
  });
  /** Tools, camera, history and Full View buttons; false when `el` is not one. */
  function canvasAction(el: HTMLElement, event: MouseEvent): boolean {
    switch (el.dataset.design) {
      case 'select': case 'hand': case 'measure': case 'comment': s.setMode(s.mode === 'comment' && el.dataset.design === 'comment' ? 'select' : el.dataset.design); break;
      case 'in': s.zoom(1.25); break;
      case 'out': s.zoom(.8); break;
      case 'undo': void s.history.travel(false); break;
      case 'redo': void s.history.travel(true); break;
      case 'fit': s.fit(); break;
      case 'docked-more': s.scrollDockedGrid(); break;
      case 'refresh': case 'retry-list': void s.refresh(); break;
      case 'reset-layout': void s.resetLayout(); break;
      case 'retry-placement': case 'dismiss-placement': void s.recoverPlacementSave(el.dataset.design === 'retry-placement'); break;
      case 'back': s.exitFullView(); break;
      case 'full-view': if (s.fullView) s.exitFullView(); else s.openFullView(s.activeName || undefined, { trigger: el }); break;
      case 'thread-strip-more': s.toggleThreadStrip(); break;
      // The stacked Full View's Previous / Next artboard: frames that board as the rail's row does in Full View.
      case 'switch-board': { const b = s.boards.find(b => b.name === el.dataset.board); if (b) s.focusBoard(b, undefined, s.fullView ? { auto: true } : {}); break; }
      case 'full-view-board': {
        const origin = el.closest('.design-artboard-item') ?? el.closest('.design-board')?.querySelector('.design-board-body') ?? el;
        const point = !s.fullView && event.detail > 0 ? { x: event.clientX, y: event.clientY } : undefined;
        if (!s.fullView) clearSelection();
        if (el.dataset.board) s.openFullView(el.dataset.board, { rect: origin.getBoundingClientRect(), trigger: s.fullView ? null : el, point });
        break;
      }
      case 'expand': s.setExpanded(!s.expanded); break;
      case 'layers': {
        const rail = s.$('.design-left-rail');
        const on = getComputedStyle(rail).display === 'none';
        // Narrow (the overlay) and in a stacked Full View (≤ 899 px), the rail is collapsed by default: opening it is a
        // choice for that width band only (design-canvas.ts drops it when the band changes), and closing it restores the
        // default.
        const width = root.getBoundingClientRect().width, compact = width < DOCKED_WRAP_WIDTH || (s.fullView && width <= STACKED_STUDIO_MAX_WIDTH);
        if (on) {
          if (compact) root.dataset.leftOpen = 'true';
          else delete root.dataset.leftOpen;
        } else {
          if (compact || getComputedStyle(rail).position === 'absolute') delete root.dataset.leftOpen;
          else root.dataset.leftOpen = 'false';
        }
        el.setAttribute('aria-pressed', String(getComputedStyle(rail).display !== 'none'));
        break;
      }
      case 'inspector': { const on = root.dataset.rightOpen === 'false'; if (!on) s.sys.cancelExtraction(false); s.setInspectorOpen(on, true); break; }
      case 'tab': s.setTab(el.dataset.tab as StudioPanelTab, true); break;
      case 'light': case 'dark': s.setPreviewTheme(el.dataset.design); break;
      default: return false;
    }
    return true;
  }
  /** Board, comment, layer, style, text-draft and design-system buttons. */
  function panelAction(el: HTMLElement): void {
    const index = Number(el.dataset.index), b = s.boards.find(b => b.name === el.dataset.board);
    switch (el.dataset.design) {
      case 'cancel': s.notes.cancelDraft(); break;
      case 'send': { const prompt = commentPrompt(s.notes.all()); if (prompt) s.host.compose(prompt); break; }
      case 'toggle': s.notes.toggle(index); break;
      case 'delete': void s.notes.remove(index); break;
      case 'open-comment': if (el.dataset.pinFor) s.openComment(el.dataset.pinFor); break;
      case 'focus-comment': { const comment = s.notes.all()[index], target = comment && s.boards.find(b => b.name === comment.artboard); if (target) s.focusBoard(target, commentBox(comment, target)); break; }
      case 'board-theme': if (b) s.toggleBoardTheme(b); break;
      case 'breakpoint': if (b && b.width !== Number(el.dataset.width)) s.history.remember(b, { width: Number(el.dataset.width) }); break;
      case 'focus-board': if (b) s.focusBoard(b, undefined, s.fullView ? { auto: true } : {}); break;
      case 'layer-toggle': { const row = el.closest<HTMLElement>('[role="treeitem"]'); if (row) { s.layers.focus(row); s.layers.toggle(row); } break; }
      case 'layer': {
        const target = s.active(), element = safeQuerySelector<HTMLElement>(target?.frame.contentDocument, el.dataset.selector!);
        if (target && element) { const next = selectionOf(target, element); if (s.mode === 'comment') s.pinComment(next); else s.select(next); }
        break;
      }
      case 'edit-selected-text': if (s.selected) s.edits.editText(s.selected); break;
      case 'copy-text-draft': { const text = s.edits.draftText(); if (text !== null) void navigator.clipboard.writeText(text).then(() => s.host.notify('Draft copied'), error => s.fail('Could not copy draft', error)); break; }
      case 'apply-text-draft': void s.edits.applyDraft(); break;
      case 'dismiss-text-draft': s.edits.dismissRecovery(); break;
      case 'suggest-token': { const value = s.$<HTMLInputElement>('.design-style-form input'); value.value = `var(${el.dataset.token})`; syncTokenChips(s.$<HTMLFormElement>('.design-style-form')); value.focus(); break; }
      case 'new': s.promptNewBoard(el); break;
      case 'ask-agent': s.host.compose(ASK_AGENT_PROMPT); break;
      case 'duplicate': if (b) void s.history.createBoard(b); break;
      case 'delete-broken': if (el.dataset.board) s.deleteBroken(el.dataset.board); break;
      case 'implement': if (b) s.host.compose(implementPrompt(b.name, b.width)); break;
      case 'fix-audit': { const target = s.active(); if (target?.audit && hasAuditIssues(target.audit)) s.host.compose(fixAuditPrompt(target.name, target.audit)); break; }
      case 'extract': void s.sys.save(true); break;
      case 'cancel-extract': s.sys.cancelExtraction(); break;
      case 'confirm-extract': void s.sys.save(true, true); break;
      case 'save-system': void s.sys.save(false); break;
      case 'reload-system': s.sys.reload(); break;
    }
  }

  return {
    altMeasure: (): boolean => altMeasure,
    endSpacePan, cancelWheelSettle,
    /** A context switch drops any gesture in progress. */
    reset(): void { endSpacePan(); dockedClick = null; drag = null; nativeBoardDrag = null; viewport.classList.remove('design-panning'); },
    /** Full View entry holds the rest of its double-click; null ends the hold. */
    guardOpen(guard: { until: number; point: { x: number; y: number } | null } | null): void { openGuard = guard; },
    handleFullEscape, onFullKey,
  };
}
export type StudioInput = ReturnType<typeof bindStudioInput>;
