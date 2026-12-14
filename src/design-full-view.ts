/* Design Studio's Full View takes over the inspector (Design tab, open, unsuppressed) while it is on screen. This module
 * keeps what the inspector was before, and decides once, for every way Full View can end, what it goes back to (the
 * inspector half is DOM-free: main.ts and design-host.ts read and write the inspector state and lay the workspace out),
 * holds Full View's two short motions (`playFullOpen`, `playFullExit`), which only animate the elements they are given,
 * and the Studio's Full View controller (`createFullViewController`): opening, staging a cold open, the held entrance,
 * waiting on a board's first measure, and leaving. */
import { icon } from './dom';
import { reducedMotion, springKeyframes } from './motion';

/** The inspector state Full View replaces. `kind`: what the inspector's tab shows (a file, a diff). */
export type InspectorSnapshot<Tab extends string, Kind extends string> = {
  inspector: boolean;
  tab: Tab;
  suppressed: boolean;
  kind: Kind;
};

/** How Full View is ending:
 *  - `back`: Escape, Back, the Studio's Full View button, a thread, project or view switch, a shared channel. The
 *    inspector is put back as it was.
 *  - `cancel`: an open that never took over (cancelled while staging or refused). Same as `back`.
 *  - `hide`: ⌘⇧B or "Hide inspector". Full View ends with the inspector closed on the tab it showed before, so the
 *    next toggle opens that tab, not Design.
 *  - `close-design`: the Design tab itself was closed. The inspector is put back as it was; a Design tab saved there is
 *    replaced by `fallback` (the tab the strip selects next).
 *  - `switch`: another inspector tab was chosen. That tab stands, docked and open; nothing saved is restored.
 *  - `drop`: discard what was saved without restoring it (a second open finding Full View already on). */
export type FullViewExit = 'back' | 'cancel' | 'hide' | 'close-design' | 'switch' | 'drop';

export type FullViewExitOptions<Tab extends string, Kind extends string> = {
  /** The Design tab's own value, for choosing its replacement when it closes. */
  designTab: Tab;
  /** The `kind` of a tab shown fresh (nothing selected in it). */
  emptyKind: Kind;
  /** `close-design`: the tab selected once Design is closed. */
  fallback?: Tab;
};

/** The inspector's tab strip (inspector-tabs.ts). */
export type TabStrip<Tab extends string> = { open: Tab[]; selected: Tab };

/** What an exit hands back: the inspector state to apply (undefined leaves it as it is), and whether the Design tab
 *  Full View put in the strip goes again (it was not there before, say because the user had closed it). */
export type FullViewResolution<Tab extends string, Kind extends string> = {
  target: InspectorSnapshot<Tab, Kind> | undefined;
  removeTab: boolean;
};

export type FullViewReturn<Tab extends string, Kind extends string> = {
  /** Saves `current` as the state to go back to, and whether the strip had the Design tab before Full View put it
   *  there. Called only on entering Full View, never by a second open. */
  remember(current: InspectorSnapshot<Tab, Kind>, hadTab: boolean): void;
  /** The saved state, unchanged (for layout decisions while Full View is on). */
  peek(): Readonly<InspectorSnapshot<Tab, Kind>> | undefined;
  /** Ends Full View's claim: forgets what was saved and returns the state to apply, or undefined to leave the
   *  inspector as it is. */
  resolve(exit: FullViewExit, current: InspectorSnapshot<Tab, Kind>, options: FullViewExitOptions<Tab, Kind>): FullViewResolution<Tab, Kind>;
  /** The strip to save while Full View holds the inspector: as it will be once Full View ends (its temporary Design
   *  tab gone, the saved tab selected), so quitting in Full View never relaunches docked on Design. `tabs` otherwise. */
  storedTabs(tabs: TabStrip<Tab>, designTab: Tab): TabStrip<Tab>;
  /** The strip wants the Design tab on its own account now (the thread made a new board): an exit keeps it. */
  keepTab(): void;
};

export function createFullViewReturn<Tab extends string, Kind extends string>(): FullViewReturn<Tab, Kind> {
  let saved: InspectorSnapshot<Tab, Kind> | undefined, hadTab = true;
  const target = (exit: FullViewExit, stored: InspectorSnapshot<Tab, Kind> | undefined, current: InspectorSnapshot<Tab, Kind>,
    { designTab, fallback, emptyKind }: FullViewExitOptions<Tab, Kind>): InspectorSnapshot<Tab, Kind> | undefined => {
    switch (exit) {
      case 'drop':
      case 'switch':
        return undefined;
      case 'hide':
        // Opened from the docked Studio (nothing saved): the inspector closes on Design, where it was.
        return { ...(stored ?? current), inspector: false, suppressed: false };
      case 'close-design': {
        const base = stored ?? current;
        const tab = base.tab === designTab && fallback !== undefined ? fallback : base.tab;
        return { ...base, tab, kind: tab === base.tab ? base.kind : emptyKind };
      }
      case 'back':
      case 'cancel':
      default:
        return stored;
    }
  };
  return {
    remember(current, had) { saved = { ...current }; hadTab = had; },
    peek: () => saved,
    resolve(exit, current, options) {
      const stored = saved, temporary = stored !== undefined && !hadTab;
      saved = undefined; hadTab = true;
      // A second open finding Full View on only forgets what it saved; every real exit takes the temporary tab away.
      return { target: target(exit, stored, current, options), removeTab: temporary && exit !== 'drop' };
    },
    storedTabs(tabs, designTab) {
      if (!saved) return tabs;
      const open = hadTab ? tabs.open : tabs.open.filter(view => view !== designTab);
      if (!open.length) return tabs;
      const selected = open.includes(saved.tab) ? saved.tab : open.includes(tabs.selected) ? tabs.selected : open[0];
      return { open: [...open], selected };
    },
    keepTab() { hadTab = true; },
  };
}

/** The strip once Full View's temporary Design tab goes: the tab shown after the exit stays selected when it is open. */
export function withoutTab<Tab extends string>(tabs: TabStrip<Tab>, view: Tab, selected: Tab): TabStrip<Tab> {
  const open = tabs.open.filter(item => item !== view);
  if (!open.length) return tabs;
  return { open, selected: open.includes(selected) ? selected : open.includes(tabs.selected) ? tabs.selected : open[0] };
}

/** Everything main.ts tracks while a Full View opens or ends, in one object instead of loose module flags. */
export type FullViewHostState<Tab extends string> = {
  /** The exit in progress while main.ts asks the Studio to leave Full View (read when the Studio reports it left). */
  exit: { exit: FullViewExit; fallback?: Tab } | undefined;
  /** True while main.ts renders the inspector Full View put back, so that render never ends Full View again. */
  restoring: boolean;
  /** True while a cold open stages the Studio invisibly behind the docked inspector's tab. */
  staging: boolean;
  /** Opens waiting on the Studio module or its staged first read: nothing on screen has changed for them yet. */
  opensLoading: number;
  /** Bumped to cancel an open still waiting on the Studio module: it does nothing when the module lands. */
  openSeq: number;
  /** True only while the inspector renders instantly: no panel motion, no focus handed to its toggle. */
  instantRender: boolean;
};

export type FullViewHost<Tab extends string> = {
  readonly state: Readonly<FullViewHostState<Tab>>;
  /** Runs `fn` (synchronous) with `flag` set, and clears it however `fn` ends. */
  during<T>(flag: 'restoring' | 'instantRender', fn: () => T): T;
  /** Runs `fn` with `exit` recorded as the exit in progress. */
  exiting<T>(exit: FullViewExit, fallback: Tab | undefined, fn: () => T): T;
  /** Counts an open waiting on `wait` (the Studio module, or with `staging` its staged first read) while it runs. */
  loading<T>(wait: () => Promise<T>, staging?: boolean): Promise<T>;
  /** Cancels opens still waiting; returns the new sequence. */
  cancelOpens(): number;
};

export function createFullViewHost<Tab extends string>(): FullViewHost<Tab> {
  const state: FullViewHostState<Tab> = { exit: undefined, restoring: false, staging: false, opensLoading: 0, openSeq: 0, instantRender: false };
  /** Stages in flight: a newer open superseding a staging one stages before the old one's cleanup runs. */
  let stages = 0;
  return {
    state,
    during(flag, fn) {
      const before = state[flag];
      state[flag] = true;
      try { return fn(); } finally { state[flag] = before; }
    },
    exiting(exit, fallback, fn) {
      const before = state.exit;
      state.exit = { exit, fallback };
      try { return fn(); } finally { state.exit = before; }
    },
    async loading(wait, staging = false) {
      state.opensLoading++;
      if (staging) { stages++; state.staging = true; }
      try { return await wait(); } finally { state.opensLoading--; if (staging) { stages--; state.staging = stages > 0; } }
    },
    cancelOpens: () => ++state.openSeq,
  };
}

/** True when applying `target` over `current` changes anything. */
export function snapshotChanges<Tab extends string, Kind extends string>(current: InspectorSnapshot<Tab, Kind>, target: InspectorSnapshot<Tab, Kind>): boolean {
  return target.inspector !== current.inspector || target.tab !== current.tab || target.suppressed !== current.suppressed
    || target.kind !== current.kind;
}

/** Full View may animate `element`: the app is ready (`data-ready`), the page visible and the Web Animations API there. */
export function fullMotionReady(element: HTMLElement): boolean {
  return document.documentElement.hasAttribute('data-ready') && !document.hidden && typeof element.animate === 'function';
}

/** Releases the thread panes `hideThreadUnder` holds hidden, once. */
let releaseThread: (() => void) | undefined;
export function releaseThreadUnder(): void { const release = releaseThread; releaseThread = undefined; release?.(); }
/** While the entrance moves the Studio in, the thread's own panes (sidebar and conversation) under it are held at
 *  opacity 0: the Studio fades in over the bare frame, so the thread's rails and its board card never show through it
 *  twice. Held by a fill animation (no inline style to clean up), released when the entrance settles or Full View exits. */
function hideThreadUnder(surface: HTMLElement): () => void {
  releaseThreadUnder();
  const panes = surface.closest('.workspace')?.querySelectorAll<HTMLElement>(':scope>.sidebar, :scope>.main-pane') ?? [];
  const holds = [...panes].filter(pane => typeof pane.animate === 'function').map(pane => pane.animate([{ opacity: 0 }, { opacity: 0 }], { duration: 1, fill: 'forwards' }));
  const release = () => { holds.forEach(hold => hold.cancel()); if (releaseThread === release) releaseThread = undefined; };
  releaseThread = release;
  // This entrance's own release: a superseded entrance settling late never releases the next one's hold.
  return release;
}

/** The card (or row) rect settles into the full panel: scale 0.985–0.992 about the centre and at most 12px of travel
 *  toward the card, on a critically damped ~180 ms spring with opacity leading; the thread under it is hidden while it
 *  moves (`hideThreadUnder`). Transform and opacity only; reduced motion is a 120 ms cross-fade over the thread.
 *  `settled` runs once it ends or is cancelled. Input is never held. */
export function playFullOpen(surface: HTMLElement, rect: DOMRect | null | undefined, settled: () => void, afterLayout = false): void {
  surface.getAnimations().forEach(animation => animation.cancel());
  if (reducedMotion()) { surface.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 120, easing: 'ease-out' }).finished.then(settled, settled); return; }
  const release = hideThreadUnder(surface);
  // The thread stays hidden until the entrance's own `settled` has ended `.design-studio-entering` (whose CSS then
  // hides the panes for good), so no frame shows it between the two.
  const done = () => { settled(); release(); };
  const to = surface.getBoundingClientRect(), clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));
  let start = { x: 0, y: 6, s: .99 };
  if (rect && rect.width > 0 && to.width > 0) {
    const reach = 12, s = clamp(rect.width / to.width, .985, .992);
    start = { s, x: clamp((rect.left + rect.width / 2 - (to.left + to.width / 2)) * .04, -reach, reach), y: clamp((rect.top + rect.height / 2 - (to.top + to.height / 2)) * .04, -reach, reach) };
  }
  const { keyframes, duration } = springKeyframes({ damping: 1, response: .13 }, progress => ({
    opacity: Math.min(1, .3 + progress * 1.4), transformOrigin: '50% 50%',
    transform: `translate(${(start.x * (1 - progress)).toFixed(2)}px, ${(start.y * (1 - progress)).toFixed(2)}px) scale(${(start.s + (1 - start.s) * progress).toFixed(4)})`,
  }));
  const entrance = surface.animate(keyframes, { duration, easing: 'linear' });
  entrance.finished.then(done, done);
  // `afterLayout`: the spring holds its first pose until the full-size layout has committed (two frames on), so that
  // layout and the spring's first frames never share a frame; the surface is never transparent meanwhile.
  if (afterLayout) {
    entrance.pause();
    requestAnimationFrame(() => requestAnimationFrame(() => { if (entrance.playState === 'paused') entrance.play(); }));
  }
}

/** Full View's exit, the entrance's mirror at ~120 ms: the thread settles in around the card it came from (opacity and
 *  a subtle scale), and the sidebar and a docked inspector return with it (opacity only). Reduced motion keeps the
 *  short opacity fade without the scale. Input is never held: focus has already returned when it plays. */
export function playFullExit(workspace: Element | null, rect: DOMRect | null | undefined): void {
  releaseThreadUnder();
  const thread = workspace?.querySelector<HTMLElement>(':scope>.main-pane');
  if (!thread || !fullMotionReady(thread)) return;
  const reduced = reducedMotion(), easing = reduced ? 'ease-out' : 'cubic-bezier(.2, 0, 0, 1)';
  const sidebar = workspace!.classList.contains('sidebar-collapsed') ? null : workspace!.querySelector<HTMLElement>(':scope>.sidebar');
  const inspector = workspace!.classList.contains('inspector-closed') ? null : workspace!.querySelector<HTMLElement>(':scope>.inspector');
  for (const pane of [sidebar, inspector]) {
    if (pane && !pane.hidden && pane.getClientRects().length) pane.animate([{ opacity: reduced ? .4 : .55 }, { opacity: 1 }], { duration: 120, easing });
  }
  if (reduced) { thread.animate([{ opacity: .4 }, { opacity: 1 }], { duration: 120, easing }); return; }
  const box = thread.getBoundingClientRect();
  const origin = rect ? `${(rect.left + rect.width / 2 - box.left).toFixed(1)}px ${(rect.top + rect.height / 2 - box.top).toFixed(1)}px` : '50% 50%';
  thread.animate([{ opacity: .55, transform: 'scale(1.012)', transformOrigin: origin }, { opacity: 1, transform: 'none', transformOrigin: origin }], { duration: 120, easing });
}

/** What opened Full View, as far as its exit needs it (design-canvas.ts `FullViewOrigin`). */
export type FullViewOpener = { rect?: DOMRect | null; trigger?: HTMLElement | null; refind?: () => HTMLElement | null };

/** Where Full View's exit settles: the opener's live box now that the thread is back (a reply may have scrolled or
 *  redrawn it; `refind` finds a redrawn card), so the exit grows from where the card is, not where it was. The box it
 *  opened from stands in only when the opener is gone or out of view. */
export function exitRect(origin: FullViewOpener | null | undefined): DOMRect | null | undefined {
  if (!origin) return undefined;
  let opener = origin.trigger?.isConnected ? origin.trigger : null;
  if (!opener) { try { opener = origin.refind?.() ?? null; } catch { opener = null; } }
  const live = opener?.isConnected ? opener.getBoundingClientRect() : null;
  const inView = !!live && live.width > 0 && live.height > 0 && live.bottom > 0 && live.right > 0 && live.top < innerHeight && live.left < innerWidth;
  return inView ? live : origin.rect ?? live;
}

/* ---------- Full View controller ---------- */

/** What opened Full View (design-canvas.ts `FullViewOrigin`). */
export type FullViewOriginLike = FullViewOpener & {
  theme?: 'light' | 'dark'; holdMs?: number; fromThread?: boolean; point?: { x: number; y: number } | null; checkoutId?: string;
};
type Camera = { x: number; y: number; z: number };
/** A board as Full View needs it. */
type FullBoard = { name: string; measured: boolean };
const ENTRANCE_HOLD_MS = 450;
/** Below this much budget a hold is not worth starting: the entrance plays at once. */
const ENTRANCE_MIN_HOLD_MS = 40;
/** Below this window width the inspector is an overlay and cannot be widened. */
const NARROW_WINDOW_PX = 920;
/** After Full View opens from the thread, how long the rest of that double-click is held as the opener's. */
const OPEN_GUARD_MS = 450;
/** Full View waiting for its board's first measure keeps the canvas hidden at most this long. */
const MEASURE_HOLD_MS = 400;
/** As `LOADING_ARTBOARDS` (design-canvas-panels.ts), kept literal so the host's eager import stays light. */
const LOADING_LABEL = 'Loading artboards…';
/** The stacked Full View's board switcher (≤ 899 px, design-canvas.css): the active board's place in the Artboards
 *  order ("home.html · 2 of 4") and its neighbours, wrapping at both ends. Null with no active board. */
export type BoardSwitcherState = { name: string; index: number; total: number; prev: string; next: string };
export function boardSwitcherState(order: readonly string[], activeName: string | undefined): BoardSwitcherState | null {
  const index = activeName ? order.indexOf(activeName) : -1;
  if (index < 0) return null;
  const total = order.length;
  return { name: order[index], index, total, prev: order[(index - 1 + total) % total], next: order[(index + 1) % total] };
}
/** Fills the switcher in place (its buttons keep focus): hidden with no active board, steps off with one board. */
export function renderBoardSwitcher(el: HTMLElement, state: BoardSwitcherState | null): void {
  el.hidden = !state;
  if (!state) return;
  const name = el.querySelector<HTMLElement>('.design-board-switcher-name')!, count = el.querySelector<HTMLElement>('.design-board-switcher-count')!;
  const countText = ` · ${state.index + 1} of ${state.total}`;
  if (name.textContent !== state.name) name.textContent = state.name;
  if (count.textContent !== countText) count.textContent = countText;
  el.setAttribute('aria-label', `Switch artboard: ${state.name}, ${state.index + 1} of ${state.total}`);
  el.title = `${state.name}${countText}`;
  for (const button of el.querySelectorAll<HTMLButtonElement>('[data-design="switch-board"]')) {
    const prev = button.dataset.step === 'prev', target = prev ? state.prev : state.next;
    button.dataset.board = target;
    button.disabled = state.total < 2;
    const label = `${prev ? 'Previous' : 'Next'} artboard: ${target}`;
    button.setAttribute('aria-label', label); button.title = label;
  }
}

/** The Studio as Full View drives it (design-canvas.ts): its elements, camera, boards and the calls that frame them. */
export type FullViewStudio<B extends FullBoard> = {
  root: HTMLElement; viewport: HTMLElement;
  tool(name: string): HTMLButtonElement;
  host: { notify(text: string): void; onFullViewChange?(full: boolean): void; onEntranceChange?(entering: boolean): void };
  /** Shows the Studio (mounts it, starts its load). */
  show(): void;
  readonly visible: boolean;
  /** The Studio's boards are out of date, or show another checkout than the host targets. */
  readonly needsRefresh: boolean;
  readonly loading: boolean;
  readonly boards: B[];
  readonly cameraSet: boolean;
  readonly fitted: boolean;
  readonly expanded: boolean;
  activeName: string;
  view: Camera;
  userAdjustedView: boolean;
  dockedManualZoom: boolean;
  focusedBoardName: string | null;
  /** Full View's view-only themes (the opening card's), never saved; cleared when Full View ends. */
  viewThemes: Map<string, 'light' | 'dark'>;
  themeOf(name: string): 'light' | 'dark';
  findBoard(name: string): B | undefined;
  refresh(): Promise<void>;
  focusBoard(b: B, box: undefined, options: { instant?: boolean; auto?: boolean }): void;
  fit(): void;
  clampReadingView(next: Camera, b: B): Camera;
  place(): void;
  stopFocus(): void;
  layout(): void;
  setBoardEntry(name?: string, resetToggle?: boolean): void;
  applyTokens(): void;
  syncTheme(): void;
  syncFullFocus(): void;
  setExpanded(on: boolean): void;
  renderBoardList(): void;
  /** Closes an open New artboard or Rename field, wherever focus is; true when one was open. */
  closeNameField(): boolean;
  syncFrameResidency(): void;
  say(text: string): void;
  emptyText(): string;
  announce(text: string): void;
  /** Holds (or with null, ends the hold on) the rest of the double-click that opened Full View (design-canvas-input.ts). */
  guardOpen(guard: { until: number; point: { x: number; y: number } | null } | null): void;
  onFullKey(event: KeyboardEvent): void;
};

/** Full View's orchestration: opening on a board (warm, or cold with an entrance held until the board is framed),
 *  staging a cold open invisibly, waiting on a board's first measure, leaving (focus and the docked camera restored)
 *  and the motions. The Studio owns its boards and camera; this owns only Full View's own state. */
export function createFullViewController<B extends FullBoard>(s: FullViewStudio<B>) {
  const { root, viewport, tool, host } = s;
  let on = false, openId = 0, origin: FullViewOriginLike | null = null, pendingFocus = '', pendingResetToggle = true;
  /** The board this open already re-read the checkout for: a board missing from the boards the Studio last read (written
   *  quietly, with no design-changed event, while the Studio was hidden) gets one reload before it is called missing. */
  let reloadedFor = '';
  /** A cold open staging the Studio invisibly (`stage`) until the board it opens for is loaded and measured, so whatever
   *  the inspector shows (Changes) stays painted instead of a held, transparent Full View over an empty column. */
  let staging: { name: string; resolve: (ready: boolean) => void; timer: ReturnType<typeof setTimeout> } | null = null;
  /** The docked camera when Full View opened, so leaving it restores a view the user set or refits one they did not. */
  let preDocked: { view: Camera; userAdjustedView: boolean; dockedManualZoom: boolean; expanded: boolean } | null = null;
  /** A cold Full View holds its entrance (surface transparent, input live) until the board it opens for is framed. */
  let entrance: { rect?: DOMRect | null; timer: ReturnType<typeof setTimeout>; hold?: Animation; waitFor?: string } | null = null;
  let entranceSeq = 0;
  /** Full View waiting on its board's first measure (a slow first read): the canvas stays hidden until it is framed. */
  let measuring: { name: string; timer: ReturnType<typeof setTimeout> } | null = null;
  /** Full View opened while the Studio was inert (its first load): focus the canvas once that load settles. */
  let focusWhenSettled = false;

  const surface = (): HTMLElement => root.closest<HTMLElement>('.inspector') ?? root;
  function syncChrome(): void {
    root.dataset.full = String(on);
    root.querySelector<HTMLElement>('.design-back')!.hidden = !on;
    tool('expand').hidden = on;
    const toggle = tool('full-view'), label = on ? 'Exit full view' : 'Open full view';
    toggle.setAttribute('aria-pressed', String(on)); toggle.setAttribute('aria-label', label); toggle.title = label;
    // Swap only the glyph: the docked face's "Open" label (design-canvas-panels.ts) is hidden in Full View by CSS.
    const glyph = toggle.querySelector('.icon');
    if (glyph) glyph.outerHTML = icon(on ? 'collapse' : 'expand'); else toggle.insertAdjacentHTML('afterbegin', icon(on ? 'collapse' : 'expand'));
  }
  /** Centres the exact board Full View was opened for once it has loaded; a name not in this checkout says so. A held
   *  entrance (cold open) frames the board instantly and then plays. */
  function focusPending(instant = false): void {
    if (!pendingFocus || root.dataset.switching) return;
    const name = pendingFocus, target = s.findBoard(name);
    // A board an agent just wrote may arrive with the load in flight; it is looked for again when that settles.
    if (!target && s.loading) return;
    // Not in the last read (written quietly while the Studio was hidden): read once more before calling it missing.
    if (!target && s.visible && reloadedFor !== name) { reloadedFor = name; void s.refresh(); return; }
    pendingFocus = '';
    const resetToggle = pendingResetToggle;
    pendingResetToggle = true;
    if (target) {
      s.setBoardEntry(target.name, resetToggle);
      // Instant when held, or when nothing was framed yet (a slow first read): no flight from the default camera.
      const slow = !s.cameraSet;
      s.focusBoard(target, undefined, { instant: instant || !!entrance || !s.cameraSet, auto: true });
      // Cold: hold the entrance (still within its cap) until the board's real height is measured, so a cold open
      // frames it exactly as a warm one does; `measured` frames it again and releases.
      if (entrance && !target.measured) { entrance.waitFor = target.name; return; }
      // Open already (the hold ran out on a slow read): the canvas stays hidden until `measured` frames the board at
      // its real height, so it never paints as a blank placeholder and then jumps.
      if (on && !target.measured) beginMeasuring(target.name, slow);
      announceFull(target.name);
    } else { host.notify(`${name} is not in this checkout’s design boards.`); if (!s.userAdjustedView) s.fit(); }
    releaseEntrance();
  }
  /** Hides the canvas (`data-measuring`) until `name` is measured, at most MEASURE_HOLD_MS; `label` keeps the loading
   *  label showing meanwhile (a slow first read already shows it). */
  function beginMeasuring(name: string, label: boolean): void {
    endMeasuring();
    root.dataset.measuring = 'true';
    if (label) s.say(LOADING_LABEL);
    measuring = { name, timer: setTimeout(endMeasuring, MEASURE_HOLD_MS) };
  }
  function endMeasuring(): void {
    if (!measuring) return;
    clearTimeout(measuring.timer); measuring = null;
    delete root.dataset.measuring;
    if (s.emptyText() === LOADING_LABEL && s.boards.length) s.say('');
  }
  function announceFull(name: string): void { s.announce(`${name} in full view. Press Escape to go back to the thread.`); }
  /** Cold open: the surface stays transparent (input stays live: Escape works) until the board is framed, at most
   *  ENTRANCE_HOLD_MS; the hold is an animation, so it can never outlive that even if nothing releases it. */
  function holdEntrance(target: HTMLElement, rect: DOMRect | null | undefined, budget: number): void {
    releaseEntrance(false);
    const hold = fullMotionReady(target) ? target.animate([{ opacity: 0 }, { opacity: 0 }], { duration: budget }) : undefined;
    entranceSeq++; host.onEntranceChange?.(true);
    entrance = { rect, hold, timer: setTimeout(() => releaseEntrance(), Math.max(0, budget - 20)) };
  }
  function releaseEntrance(play = true): void {
    if (!entrance) return;
    const { rect, timer, hold, waitFor } = entrance;
    entrance = null;
    clearTimeout(timer); hold?.cancel();
    if (waitFor && play && on) {
      announceFull(waitFor);
      // The hold ran out before the board's first measure: the canvas stays hidden until `measured` frames it.
      if (s.boards.some(b => b.name === waitFor && !b.measured)) beginMeasuring(waitFor, true);
    }
    if (play && on) animateOpen(surface(), rect);
    else host.onEntranceChange?.(false);
  }
  /** The entrance (`playFullOpen`); the thread stays painted under it until it settles. */
  function animateOpen(target: HTMLElement, rect?: DOMRect | null): void {
    const seq = ++entranceSeq;
    if (!fullMotionReady(target)) { host.onEntranceChange?.(false); return; }
    host.onEntranceChange?.(true);
    playFullOpen(target, rect, () => { if (seq === entranceSeq) host.onEntranceChange?.(false); }, true);
  }
  function open(boardName?: string, from?: FullViewOriginLike): void {
    const wasOn = on;
    if (!wasOn) {
      openId++;
      origin = from ?? null;
      preDocked = s.visible && !root.hidden && !root.dataset.staging ? { view: { ...s.view }, userAdjustedView: s.userAdjustedView, dockedManualZoom: s.dockedManualZoom, expanded: s.expanded } : null;
    } else {
      if (from?.fromThread && from?.theme) openId++;
      if (from?.trigger) origin = { ...origin, ...from };
    }
    on = true;
    if (s.expanded) s.setExpanded(false);
    syncChrome();
    host.onFullViewChange?.(true);
    if (!s.visible) s.show();
    if (!wasOn) document.addEventListener('keydown', s.onFullKey);
    if (boardName && from?.theme && s.themeOf(boardName) !== from.theme) { s.viewThemes.set(boardName, from.theme); s.layout(); s.applyTokens(); }
    // The staged Studio (a cold open that preloaded it) shows now, in the same task as the layout flip.
    endStage(false); delete root.dataset.staging;
    if (reloadedFor !== boardName) reloadedFor = '';
    const known = !!boardName && !!s.findBoard(boardName);
    // A board the warm Studio has not read yet (written quietly while it was hidden): one reload, which the entrance
    // waits on like a cold read, so it is framed rather than declared missing.
    if (boardName && !s.loading && !known && !reloadedFor) { reloadedFor = boardName; void s.refresh(); }
    // Cold (the board is still loading): hold the entrance until focusPending frames it. Warm: frame it now, then play.
    const waiting = !!boardName && !known && s.loading;
    // One hold budget from the click: what the host's own hold already spent is not spent again here.
    const budget = Math.min(ENTRANCE_HOLD_MS, Math.max(0, from?.holdMs ?? ENTRANCE_HOLD_MS));
    const held = !wasOn && waiting && budget > ENTRANCE_MIN_HOLD_MS;
    if (held) holdEntrance(surface(), from?.rect, budget);
    // Thread and docked board openers can move the canvas under a double-click. A held entrance extends the guard.
    if (from?.fromThread || from?.point) s.guardOpen({ until: performance.now() + OPEN_GUARD_MS + (held ? budget : 0), point: from.point ?? null });
    else if (!wasOn) s.guardOpen(null);
    if (boardName) { pendingFocus = boardName; pendingResetToggle = !wasOn; focusPending(!wasOn); }
    else { if (!wasOn) s.setBoardEntry(s.activeName || undefined, true); s.announce('Design Studio in full view. Press Escape to go back to the thread.'); }
    if (!wasOn && !entrance) animateOpen(surface(), from?.rect);
    s.syncTheme();
    focusViewport(!wasOn);
  }
  /** Full View puts focus on the canvas so H, Escape and Tab work at once. The first open mounts the Studio, which
   *  stays inert while its first load runs: focus then waits for that load to settle (`settleFocus`). */
  function focusViewport(entering = false): void {
    const current = document.activeElement;
    if (!on || (!entering && current && root.contains(current))) return;
    if (root.inert) { focusWhenSettled = true; return; }
    viewport.focus({ preventScroll: true });
    if (document.activeElement !== viewport) tool('back').focus({ preventScroll: true });
  }
  function settleFocus(): void {
    if (!focusWhenSettled) return;
    focusWhenSettled = false;
    focusViewport(true);
  }
  /** Focus goes back to what opened Full View. An opener redrawn meanwhile is found again: a thread card by the host's
   *  `refind`, a Studio row by its action and board. */
  function returnFocus(from: FullViewOriginLike | null): void {
    const trigger = from?.trigger;
    if (!trigger) return;
    const pointer = !!from.point;
    const focus = (el: HTMLElement | null | undefined): boolean => {
      if (!el?.isConnected || !el.getClientRects().length) return false;
      focusOpener(el, pointer);
      return document.activeElement === el;
    };
    if (focus(trigger)) return;
    let found: HTMLElement | null = null;
    try { found = from.refind?.() ?? null; } catch { found = null; }
    if (focus(found)) return;
    const { design, board: name } = trigger.dataset;
    if (!name) return;
    const board = `[data-board="${CSS.escape(name)}"]`;
    // A quick action can be hidden once the pointer leaves it. The same board still has a visible Tab stop.
    if (trigger.closest('.design-board') && focus(root.querySelector<HTMLElement>(`.design-board${board}`))) return;
    if (design) [...root.querySelectorAll<HTMLElement>(`[data-design="${CSS.escape(design)}"]${board}`)].some(focus);
  }
  /** Focus back on the opener. One opened by a pointer is marked `data-pointer-return` until it is left or typed on, so
   *  the Escape that left Full View never paints it as keyboard-focused (design-board-embed.css). */
  function focusOpener(el: HTMLElement, pointer: boolean): void {
    if (pointer) {
      el.setAttribute('data-pointer-return', '');
      const clear = (): void => { el.removeAttribute('data-pointer-return'); el.removeEventListener('keydown', clear); el.removeEventListener('blur', clear); };
      el.addEventListener('keydown', clear); el.addEventListener('blur', clear);
    }
    el.focus({ preventScroll: true, focusVisible: !pointer } as FocusOptions);
  }
  function exit(restoreFocus = true): void {
    if (!on) return;
    const from = origin, docked = preDocked;
    releaseEntrance(false); endMeasuring();
    entranceSeq++; host.onEntranceChange?.(false); releaseThreadUnder();
    on = false; origin = null; pendingFocus = ''; reloadedFor = ''; focusWhenSettled = false; preDocked = null; s.focusedBoardName = null;
    // What belongs to Full View alone goes with it: an open name field never stays orphaned over the thread.
    s.closeNameField();
    s.setBoardEntry();
    s.guardOpen(null);
    s.syncFullFocus();
    document.removeEventListener('keydown', s.onFullKey);
    // The opening card's view-only theme ends with Full View.
    if (s.viewThemes.size) { s.viewThemes.clear(); s.layout(); s.applyTokens(); }
    if (root.dataset.leftOpen === 'true') delete root.dataset.leftOpen;
    syncChrome(); s.syncTheme();
    host.onFullViewChange?.(false);
    // Widen pane → Full View → back: the docked Studio comes back widened, unless the window is now too narrow for it.
    if (docked?.expanded && !root.hidden && !matchMedia(`(max-width: ${NARROW_WINDOW_PX}px)`).matches) s.setExpanded(true);
    const leftRail = root.querySelector<HTMLElement>('.design-left-rail');
    if (leftRail) tool('layers').setAttribute('aria-pressed', String(getComputedStyle(leftRail).display !== 'none'));
    restoreDockedCamera(docked);
    // Input is never held: focus returns at once and the ~120 ms settle plays over a live thread, toward the card's
    // live position (`exitRect`).
    if (restoreFocus) returnFocus(from);
    playFullExit(root.closest('.workspace'), exitRect(from));
  }
  /** Leaving Full View, the docked pane gets back the view the user had set, or a fit of every board (and the
   *  ResizeObserver fits again once the docked width settles). */
  function restoreDockedCamera(docked: typeof preDocked): void {
    s.stopFocus();
    s.dockedManualZoom = docked?.dockedManualZoom ?? false;
    if (docked?.userAdjustedView) { s.userAdjustedView = true; s.view = { ...docked.view }; s.place(); return; }
    s.userAdjustedView = false;
    if (s.boards.length && s.fitted) s.fit();
  }
  /** Cold open, before the layout flips: loads (and measures) `boardName` while the Studio stays invisible where it is,
   *  so the inspector keeps painting its tab. Resolves true once the board is measured, false when it is missing, the
   *  budget runs out or the open is cancelled (a newer stage supersedes it); the caller then opens Full View (which shows
   *  the Studio) or hides it. */
  function stage(boardName: string, budgetMs: number): Promise<boolean> {
    endStage(false);
    if (on) return Promise.resolve(true);
    reloadedFor = '';
    return new Promise<boolean>(resolve => {
      staging = { name: boardName, resolve, timer: setTimeout(() => endStage(false), Math.max(0, budgetMs)) };
      // Hidden: shown invisibly in place (design-canvas.css), never painted until Full View takes over. A docked Studio
      // already on screen simply keeps painting while it reads.
      if (!s.visible || root.hidden) { root.dataset.staging = 'true'; s.show(); }
      else if (s.needsRefresh) void s.refresh();
      checkStage();
    });
  }
  function checkStage(): void {
    if (!staging) return;
    const name = staging.name, target = s.findBoard(name);
    if (target) {
      if (target.measured) { endStage(true); return; }
      // Keep its frame resident (it may sit outside the docked fit), so it loads and measures its real height.
      if (staging.name !== target.name) staging.name = target.name;
      if (s.activeName !== target.name) { s.activeName = target.name; s.renderBoardList(); }
      s.syncFrameResidency();
      return;
    }
    if (s.loading || root.dataset.switching) return;
    if (reloadedFor !== name) { reloadedFor = name; void s.refresh(); return; }
    endStage(false);
  }
  function endStage(ready: boolean): void {
    if (!staging) return;
    const { resolve, timer } = staging;
    staging = null; clearTimeout(timer); resolve(ready);
  }
  /** A board's height was just measured (`first`: its first; `before`: its last height). Full View framing it (cold or
   *  on its own) frames it again at its real height; true when it did, so the Studio leaves its own camera alone. */
  function frameMeasured(b: B, first: boolean, before: number, height: number): boolean {
    if (entrance?.waitFor === b.name) { s.focusBoard(b, undefined, { instant: true, auto: true }); announceFull(b.name); releaseEntrance(); return true; }
    if (on && s.focusedBoardName === b.name && (first || before !== height)) {
      if (!s.userAdjustedView) s.focusBoard(b, undefined, { instant: true, auto: true });
      else { s.stopFocus(); s.view = s.clampReadingView(s.view, b); s.place(); }
      return true;
    }
    return false;
  }
  /** After a measure: a hidden canvas waiting on `b` shows, and a stage waiting on it resolves. */
  function settleMeasured(b: B): void {
    if (measuring?.name === b.name) endMeasuring();
    if (staging?.name === b.name) checkStage();
  }

  return {
    isOn: (): boolean => on,
    openId: (): number => openId,
    open, exit, stage, checkStage, focusPending, endMeasuring, settleFocus, frameMeasured, settleMeasured,
    cancelStage: (): void => endStage(false),
    /** The board a stage is loading, or null when none is. */
    stagingBoard: (): string | null => staging?.name ?? null,
    /** The board an invisible stage measures alone (its neighbours load once Full View shows), or null. */
    stagedOnly: (): string | null => (staging && root.dataset.staging ? staging.name : null),
    /** The board Full View is waiting to frame, or ''. */
    pending: (): string => pendingFocus,
    /** The Studio is hiding: a stage resolves false, a measure hold ends, and Full View ends without moving focus. */
    hide(): void { endStage(false); endMeasuring(); delete root.dataset.staging; reloadedFor = ''; if (on) exit(false); },
  };
}
export type FullViewController = ReturnType<typeof createFullViewController>;
