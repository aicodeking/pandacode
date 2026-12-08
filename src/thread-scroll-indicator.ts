/** The left-side thread scroll indicator: a slim floating rail of turn ticks beside the transcript.
 * One click jumps to a turn, a vertical drag scrubs across ticks with a live preview, and the chevrons
 * load earlier history or jump to the latest reply. The model lives in thread-scroll-model.ts; this file
 * mounts the rail and its shared preview as siblings of #transcript in the conversation pane, places them
 * between the top band and the composer, and keeps nodes (and so focus and hover) stable while the
 * thread scrolls or streams. */
import './thread-scroll-indicator.css';
import { buildScrollIndicatorModel, findActiveTurnIndex, type ScrollIndicatorState, type ScrollMarker, type ScrollTurnSummary } from './thread-scroll-model';

export type ThreadScrollSnapshot = {
  hidden: boolean;
  turns: readonly ScrollTurnSummary[];
  hasOlder: boolean;
  atBottom: boolean;
  /** The line a reader is at, in the same coordinates as `drawnTops()`. */
  readingLine: number;
  /** Tops of the turns currently drawn (a windowed transcript draws only some), sorted by top. */
  drawnTops: () => { index: number; top: number }[];
};

export interface ThreadScrollIndicatorHost {
  pane: HTMLElement;
  scroller: HTMLElement;
  composer: HTMLElement;
  workspace: HTMLElement;
  getSnapshot(): ThreadScrollSnapshot;
  /** Whether the host keeps the transcript pinned to its end (the snapshot's `atBottom` short of the gap test). It reads
   *  no layout, so the frame after a measure can apply the snapshot's rule to the measured extent. */
  following?(): boolean;
  jumpToTurn(targetId: string, options: { viaKeyboard: boolean }): void;
  jumpToLatest(options: { viaKeyboard: boolean }): void;
  loadEarlier(): void;
}

export type ThreadScrollIndicator = {
  element: HTMLElement;
  previewElement: HTMLElement;
  /** Redraws the rail just after the coming frame paints (coalesced); `syncNow` redraws it before returning. */
  sync(): void;
  syncNow(): void;
  /** Rows moved or an anchor was restored: the current tick is worked out again in the next frame, measuring then. */
  syncScroll(): void;
  /** The same, from a point where the host has just laid the page out (its ResizeObserver delivery, after its own scroll
   *  writes): the transcript is measured now, so the next frame's update reads no layout. */
  syncScrollAfterLayout(): void;
  /** The host wrote or read the scroll offset where layout is clean (an eased step, a pin): the next update uses it. */
  noteScrollTop(top: number): void;
  dispose(): void;
};

/** Clearance from the top band and the composer. */
const GAP = 12;
/** The smallest top band: the header's height when nothing else sits above the transcript. */
const MIN_TOP_BAND = 52;
const MIN_PANE_WIDTH = 540;
const MIN_HEIGHT = 100;
/** Rail geometry the slot count is derived from: vertical padding, a chevron button, a tick. */
const RAIL_PAD = 12, STEP_ROOM = 24, TICK_ROOM = 16, SLOT_CAP = 16;
const PIP_CLEAR = 8, PIP_EDGE = 80;
const SCRUB_THRESHOLD = 4;
const HOVER_DELAY = 90, LEAVE_GRACE = 120;
const PREVIEW_GAP = 8;
/** Pixels per wheel line, for a wheel that reports lines (matches action-dock.ts). */
const WHEEL_LINE = 16;
const HIDDEN_VIEWS = ['board-view', 'github-view'];
const HIDDEN_PANES = ['new-task-page', 'channel-thread'];
const SVG_NS = 'http://www.w3.org/2000/svg';

type Band = { start: number; end: number };

function chevron(direction: 'up' | 'down'): SVGSVGElement {
  const svg = document.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', '0 0 12 12'); svg.setAttribute('aria-hidden', 'true'); svg.setAttribute('focusable', 'false');
  const path = document.createElementNS(SVG_NS, 'path');
  path.setAttribute('d', direction === 'up' ? 'M3 7.5 6 4.5l3 3' : 'M3 4.5 6 7.5l3-3');
  for (const [name, value] of [['fill', 'none'], ['stroke', 'currentColor'], ['stroke-width', '1.6'], ['stroke-linecap', 'round'], ['stroke-linejoin', 'round']]) path.setAttribute(name, value);
  svg.append(path);
  return svg;
}

function stepButton(action: 'earlier' | 'latest', label: string): HTMLButtonElement {
  const button = document.createElement('button');
  button.type = 'button'; button.className = 'thread-scroll-step'; button.dataset.scrollAction = action;
  button.setAttribute('aria-label', label); button.dataset.previewTitle = label; button.hidden = true; button.tabIndex = -1;
  button.append(chevron(action === 'earlier' ? 'up' : 'down'));
  return button;
}

function createTick(key: string): HTMLButtonElement {
  const tick = document.createElement('button');
  tick.type = 'button'; tick.className = 'thread-scroll-tick'; tick.dataset.scrollKey = key; tick.tabIndex = -1;
  const bar = document.createElement('span');
  bar.className = 'thread-scroll-tick-bar'; bar.setAttribute('aria-hidden', 'true');
  tick.append(bar);
  return tick;
}

const setFlag = (element: HTMLElement, name: string, on: boolean) => { if (on !== element.hasAttribute(name)) element.toggleAttribute(name, on); };
const setAttr = (element: HTMLElement, name: string, value: string) => { if (element.getAttribute(name) !== value) element.setAttribute(name, value); };

function paintTick(tick: HTMLButtonElement, marker: ScrollMarker): void {
  tick.dataset.targetId = marker.targetId;
  tick.dataset.previewTitle = marker.title;
  tick.dataset.previewText = marker.preview;
  setAttr(tick, 'aria-label', marker.preview ? `${marker.title}: ${marker.preview}` : marker.title);
  setFlag(tick, 'data-live', marker.isLive);
  setFlag(tick, 'data-error', marker.hasError);
  setActive(tick, marker.active);
}

function setActive(tick: HTMLElement, active: boolean): void {
  setFlag(tick, 'data-active', active);
  if (active) setAttr(tick, 'aria-current', 'location'); else if (tick.hasAttribute('aria-current')) tick.removeAttribute('aria-current');
}

/** Whether the pane's current view has a thread to navigate. */
function contextAllows(host: ThreadScrollIndicatorHost): boolean {
  if (HIDDEN_VIEWS.some(name => host.workspace.classList.contains(name))) return false;
  if (HIDDEN_PANES.some(name => host.pane.classList.contains(name))) return false;
  return host.pane.clientWidth >= MIN_PANE_WIDTH;
}

const shown = (element: Element | null): element is HTMLElement =>
  element instanceof HTMLElement && !element.hidden && element.getClientRects().length > 0;

/** The free band, in pane coordinates: below whatever sits above the transcript, above the composer,
 * and clear of a visible progress or Colab pip at the left edge. */
function freeBand(host: ThreadScrollIndicatorHost): Band {
  const frame = host.pane.getBoundingClientRect();
  let top = MIN_TOP_BAND;
  for (const child of host.pane.children) {
    if (child === host.scroller) break;
    if (!shown(child) || getComputedStyle(child).position === 'absolute') continue;
    top = Math.max(top, child.getBoundingClientRect().bottom - frame.top);
  }
  const bottom = shown(host.composer) ? host.composer.getBoundingClientRect().top - frame.top : frame.height;
  return avoidPips(host.pane, { start: top + GAP, end: bottom - GAP }, frame);
}

/** The pips that float over the pane's edge: the progress pip, and the Colab pip when it docks on the left. */
const PIPS = [':scope > #progress-pip', ':scope > #colab-pip'];

function avoidPips(pane: HTMLElement, band: Band, frame: DOMRect): Band {
  return PIPS.reduce((free, selector) => avoidPip(pane.querySelector<HTMLElement>(selector), free, frame), band);
}

function avoidPip(pip: HTMLElement | null, band: Band, frame: DOMRect): Band {
  if (!shown(pip)) return band;
  const box = pip.getBoundingClientRect();
  const top = box.top - frame.top, bottom = box.bottom - frame.top;
  if (box.left - frame.left > PIP_EDGE || bottom <= band.start || top >= band.end) return band;
  const above = top - PIP_CLEAR - band.start, below = band.end - (bottom + PIP_CLEAR);
  return below >= above ? { start: bottom + PIP_CLEAR, end: band.end } : { start: band.start, end: top - PIP_CLEAR };
}

const slotsFor = (height: number): number => Math.min(SLOT_CAP, Math.floor((height - RAIL_PAD - 2 * STEP_ROOM) / TICK_ROOM));

export function mountThreadScrollIndicator(host: ThreadScrollIndicatorHost): ThreadScrollIndicator {
  const element = document.createElement('nav');
  element.id = 'thread-scroll-indicator'; element.className = 'thread-scroll-indicator';
  element.setAttribute('aria-label', 'Thread navigation'); element.setAttribute('aria-orientation', 'vertical'); element.hidden = true;
  const earlier = stepButton('earlier', 'Load earlier messages');
  const latest = stepButton('latest', 'Jump to latest');
  const track = document.createElement('div');
  track.className = 'thread-scroll-track';
  element.append(earlier, track, latest);

  const previewElement = document.createElement('div');
  previewElement.id = 'thread-scroll-preview'; previewElement.className = 'thread-scroll-preview';
  previewElement.setAttribute('role', 'tooltip'); previewElement.hidden = true;
  const previewTitle = document.createElement('span'); previewTitle.className = 'thread-scroll-preview-title';
  const previewText = document.createElement('span'); previewText.className = 'thread-scroll-preview-text';
  previewElement.append(previewTitle, previewText);
  host.pane.append(element, previewElement);

  let state: ScrollIndicatorState | undefined, band: Band = { start: 0, end: 0 };
  let bandDirty = true, scrollGeometryDirty = false, scrollEnd = 0;
  let turnTops: number[] = [], turnIndices: number[] = [];
  let scrollFrame = 0, layoutFrame = 0, syncFrame = 0, syncTimer = 0, disposed = false, syncPending = false;
  /** The scroll offset as last read where layout was already clean (a scroll event, a measure), and the bottom state a
   *  measure took from the host for that offset. The scroll-time update reads these, never the scroller, so an animation
   *  frame that follows a keystroke does not force that frame's style and layout before its own pass. */
  let knownTop: number | undefined;
  /** The next update is the geometry pass a measure after layout stood in for: it decides the bottom by the snapshot's
   *  rule (`following` or the gap), as the pass that measured in the frame did; a scroll-only update uses the gap alone. */
  let geometryPass = false, measuredAtBottom = false;
  /** A measure taken after layout found the turns or the scroll extent changed shape: the next frame redraws. */
  let scrollNeedsSync = false;

  const ticks = () => [...track.children] as HTMLButtonElement[];
  const items = () => [...element.querySelectorAll<HTMLButtonElement>('button')].filter(button => !button.hidden);
  const focusedItem = () => { const active = document.activeElement; return active instanceof HTMLButtonElement && element.contains(active) && !active.hidden ? active : undefined; };

  /** One Tab stop: the focused button, else the current tick, else the first shown button. */
  const rove = (target?: HTMLButtonElement) => {
    const list = items();
    const current = target && list.includes(target) ? target : focusedItem() ?? track.querySelector<HTMLButtonElement>('[data-active]') ?? list[0];
    for (const button of element.querySelectorAll<HTMLButtonElement>('button')) { const index = button === current ? 0 : -1; if (button.tabIndex !== index) button.tabIndex = index; }
  };

  // ---- Preview bubble ----
  let anchor: HTMLButtonElement | undefined, openTimer = 0, closeTimer = 0;
  const clearTimers = () => { clearTimeout(openTimer); clearTimeout(closeTimer); openTimer = closeTimer = 0; };
  const hidePreview = () => {
    clearTimers();
    anchor?.removeAttribute('data-hover'); anchor = undefined;
    previewElement.hidden = true;
  };
  const placePreview = () => {
    if (!anchor || previewElement.hidden) return;
    const frame = host.pane.getBoundingClientRect(), box = anchor.getBoundingClientRect(), height = previewElement.offsetHeight;
    const centre = box.top - frame.top + box.height / 2;
    const top = Math.max(band.start, Math.min(centre - height / 2, band.end - height));
    previewElement.style.left = `${Math.round(element.offsetLeft + element.offsetWidth + PREVIEW_GAP)}px`;
    previewElement.style.top = `${Math.round(top)}px`;
  };
  const fillPreview = (button: HTMLButtonElement) => {
    const title = button.dataset.previewTitle ?? '', text = button.dataset.previewText ?? '';
    if (previewTitle.textContent !== title) previewTitle.textContent = title;
    if (previewText.textContent !== text) previewText.textContent = text;
  };
  const openPreview = (button: HTMLButtonElement) => {
    clearTimers();
    if (anchor !== button) { anchor?.removeAttribute('data-hover'); anchor = button; }
    fillPreview(button);
    previewElement.hidden = false;
    placePreview();
  };
  /** After a re-render: new text for the same anchor, leaving any pending open or close alone. */
  const refreshPreview = () => {
    if (!anchor) return;
    if (anchor.hidden || !anchor.isConnected) { hidePreview(); return; }
    fillPreview(anchor); placePreview();
  };
  /** Opens at once when the bubble is already up (moving between items), else after a short hover. */
  const hoverPreview = (button: HTMLButtonElement) => {
    clearTimeout(closeTimer); closeTimer = 0;
    if (!previewElement.hidden) { openPreview(button); return; }
    clearTimeout(openTimer);
    openTimer = window.setTimeout(() => openPreview(button), HOVER_DELAY);
  };
  const leavePreview = () => {
    clearTimeout(openTimer); openTimer = 0;
    clearTimeout(closeTimer);
    closeTimer = window.setTimeout(hidePreview, LEAVE_GRACE);
  };

  // ---- Rendering ----
  const renderTicks = (markers: readonly ScrollMarker[]) => {
    const existing = new Map(ticks().map(tick => [tick.dataset.scrollKey ?? '', tick]));
    const next = markers.map(marker => {
      const tick = existing.get(marker.key) ?? createTick(marker.key);
      existing.delete(marker.key);
      paintTick(tick, marker);
      return tick;
    });
    const hadFocus = [...existing.values()].some(tick => tick === document.activeElement);
    for (const stale of existing.values()) { if (stale === anchor) hidePreview(); stale.remove(); }
    next.forEach((tick, index) => { if (track.children[index] !== tick) track.insertBefore(tick, track.children[index] ?? null); });
    if (hadFocus) track.querySelector<HTMLButtonElement>('[data-active]')?.focus({ preventScroll: true });
  };

  /** Store the scroll offset at which each drawn turn reaches the reading line. Scrolling alone never changes it. */
  const measureScroll = (snapshot: ThreadScrollSnapshot): number => {
    const top = host.scroller.scrollTop;
    knownTop = top;
    scrollEnd = host.scroller.scrollHeight - host.scroller.clientHeight;
    const drawn = snapshot.drawnTops();
    turnTops = drawn.map(turn => turn.top - snapshot.readingLine + top);
    turnIndices = drawn.map(turn => turn.index);
    scrollGeometryDirty = false;
    return top;
  };
  const activeTurn = (top: number): number => turnIndices[findActiveTurnIndex(turnTops, top, false)] ?? 0;

  const hide = () => {
    if (!element.hidden) element.hidden = true;
    hidePreview(); endScrub();
  };

  const place = () => {
    if (!state || element.hidden) return;
    // The fixed slots in thread-scroll-indicator.css include the track's padding and a gap per chevron.
    const steps = Number(state.showEarlier) + Number(state.showLatest);
    const height = RAIL_PAD + TICK_ROOM * state.markers.length + STEP_ROOM * steps;
    const top = Math.round(Math.max(band.start, band.start + (band.end - band.start - height) / 2));
    const next = `${top}px`;
    if (element.style.top !== next) element.style.top = next;
    refreshPreview();
  };

  const sync = () => {
    syncPending = false; scrollNeedsSync = false; geometryPass = false;
    if (disposed) return;
    const snapshot = host.getSnapshot();
    if (snapshot.hidden || !contextAllows(host)) { state = undefined; hide(); return; }
    if (bandDirty) { band = freeBand(host); bandDirty = false; }
    const height = band.end - band.start;
    if (height < MIN_HEIGHT) { state = undefined; hide(); return; }
    const top = measureScroll(snapshot);
    const model = buildScrollIndicatorModel({
      turns: snapshot.turns, activeTurnIndex: activeTurn(top), hasOlder: snapshot.hasOlder,
      atBottom: snapshot.atBottom, scrollable: scrollEnd > 1, maxSlots: slotsFor(height),
    });
    state = model;
    if (!model.visible) { hide(); return; }
    earlier.hidden = !model.showEarlier;
    latest.hidden = !model.showLatest;
    renderTicks(model.markers);
    if (element.hidden) element.hidden = false;
    rove();
    place();
  };

  /** The scroll-time update: moves the current tick and toggles the latest button, keeping every node. */
  const trackScroll = () => {
    scrollFrame = 0;
    if (disposed || !state || syncPending) return;
    if (scrollNeedsSync) { sync(); return; }
    const total = state.markers[0]?.totalTurns ?? 0;
    let top = knownTop ?? host.scroller.scrollTop, atBottom = scrollEnd - top <= 2;
    if (geometryPass) atBottom = host.following ? host.following() || atBottom : measuredAtBottom;
    geometryPass = false;
    if (scrollGeometryDirty) {
      const snapshot = host.getSnapshot();
      if (snapshot.hidden || snapshot.turns.length !== total || snapshot.hasOlder !== state.showEarlier) { sync(); return; }
      const wasScrollable = scrollEnd > 1;
      top = measureScroll(snapshot);
      atBottom = snapshot.atBottom;
      if (total === 1 && wasScrollable !== (scrollEnd > 1)) { sync(); return; }
    }
    if (element.hidden) return;
    const turn = activeTurn(top);
    const index = atBottom ? state.markers.length - 1 : state.markers.findIndex(marker => turn <= marker.endIndex);
    const showLatest = !atBottom && scrollEnd > 1 && total > 0;
    if (index === state.activeMarkerIndex && showLatest === state.showLatest) return;
    if (index !== state.activeMarkerIndex) {
      const previous = track.children[state.activeMarkerIndex] as HTMLElement | undefined;
      const current = track.children[index] as HTMLElement | undefined;
      if (previous) setActive(previous, false);
      if (current) setActive(current, true);
      state.activeMarkerIndex = index;
    }
    if (showLatest !== state.showLatest) {
      if (!showLatest && document.activeElement === latest) (track.children[index] as HTMLElement | undefined)?.focus({ preventScroll: true });
      if (anchor === latest && !showLatest) hidePreview();
      latest.hidden = !showLatest;
      state.showLatest = showLatest;
      place();
    }
    rove();
  };
  const scheduleScroll = () => { if (!scrollFrame && !disposed && state) scrollFrame = requestAnimationFrame(trackScroll); };
  // The host calls this after anchor restores and jumps. Native scroll events only need the cached positions.
  const syncScroll = () => { scrollGeometryDirty = true; scheduleScroll(); };
  /** A scroll event: the offset is read here, where the host's own scroll handler has just read it (layout is clean). */
  const onScroll = () => {
    if (disposed || !state) return;
    knownTop = host.scroller.scrollTop;
    scheduleScroll();
  };
  /** Called from the host's ResizeObserver, after its follow: the rows have just been laid out, so what the animation
   *  frame used to read (scrollTop, the extent, the drawn turns' tops) is read now, at no layout cost, and the frame only
   *  moves the current tick. Shape changes (turns added or gone, the only turn becoming scrollable) still redraw then. */
  const syncScrollAfterLayout = () => {
    if (disposed) return;
    if (!state || syncPending) { syncScroll(); return; }
    // Earlier attribute writes, including the follow's height update on .transcript-tail-spacer, are covered by this measure.
    handlePlacement(placement.takeRecords(), true);
    const total = state.markers[0]?.totalTurns ?? 0, snapshot = host.getSnapshot();
    if (snapshot.hidden || snapshot.turns.length !== total || snapshot.hasOlder !== state.showEarlier) { scrollNeedsSync = true; scheduleScroll(); return; }
    const wasScrollable = scrollEnd > 1;
    measureScroll(snapshot);
    scrollGeometryDirty = false;
    if (total === 1 && wasScrollable !== (scrollEnd > 1)) scrollNeedsSync = true;
    else { geometryPass = true; measuredAtBottom = snapshot.atBottom; }
    scheduleScroll();
  };

  const scheduleLayout = () => {
    bandDirty = true;
    if (layoutFrame || disposed) return;
    layoutFrame = requestAnimationFrame(() => {
      layoutFrame = 0;
      // An open already scheduled its redraw after paint, including any changes to the band.
      if (!syncPending && bandDirty) sync();
    });
  };
  /** The host's redraw request. A thread open or row change asks while it is still writing the transcript, so reading
   *  the rail's geometry then would lay the whole thread out mid-render. The read waits until just after the coming
   *  frame paints, once however many times it was asked: an open or a switch paints its turns first, without the rail's
   *  layout reads and tick building in its frame, and the rail follows a frame later. */
  const requestSync = () => {
    if (disposed) return;
    syncPending = true;
    if (syncFrame || syncTimer) return;
    syncFrame = requestAnimationFrame(() => {
      syncFrame = 0;
      syncTimer = window.setTimeout(() => { syncTimer = 0; if (syncPending && !disposed) sync(); }, 0);
    });
  };
  /** Whether an attribute record can move the rail: a value written back unchanged (a pip restating its class on every
   *  keystroke) or a change on chrome that stays hidden cannot, and re-measuring the band for it would lay the pane out
   *  once per keystroke. */
  const moves = (record: MutationRecord): boolean => {
    if (record.type !== 'attributes' || !record.attributeName) return true;
    const target = record.target as HTMLElement;
    if (record.oldValue === target.getAttribute(record.attributeName)) return false;
    return record.attributeName === 'hidden' || target === host.pane || target === host.scroller || !target.hidden;
  };
  // Chrome can resize or move without resizing the pane itself. Watch its boxes and placement attributes only.
  const observer = new ResizeObserver(scheduleLayout);
  const chrome = new Set<Element>();
  /** `scrollMeasured`: the transcript is being measured right now, so a scroller record needs no measure of its own. */
  function handlePlacement(records: MutationRecord[], scrollMeasured = false): void {
    if (!records.length) return;
    if (records.some(record => record.type === 'childList')) observeChrome();
    if (records.some(record => record.target !== host.scroller && moves(record))) scheduleLayout();
    if (!scrollMeasured && records.some(record => record.target === host.scroller && moves(record))) syncScroll();
  }
  const placement = new MutationObserver(records => handlePlacement(records));
  function observeChrome(): void {
    const targets = new Set<Element>([host.composer]);
    for (const child of host.pane.children) {
      if (child === host.scroller) break;
      targets.add(child);
    }
    for (const target of chrome) if (!targets.has(target)) observer.unobserve(target);
    placement.disconnect();
    placement.observe(host.pane, { childList: true, attributes: true, attributeOldValue: true, attributeFilter: ['class', 'style', 'hidden'] });
    placement.observe(host.scroller, { attributes: true, attributeOldValue: true, attributeFilter: ['class', 'style'] });
    for (const target of targets) {
      if (!chrome.has(target)) observer.observe(target);
      placement.observe(target, { attributes: true, attributeOldValue: true, attributeFilter: ['class', 'style', 'hidden', 'data-corner'] });
    }
    chrome.clear();
    for (const target of targets) chrome.add(target);
  }
  for (const target of [host.pane, host.scroller]) observer.observe(target);
  observeChrome();

  // ---- Activation ----
  let scrub: { pointerId: number; startY: number; active: boolean; target?: HTMLButtonElement } | undefined;
  let swallowClick = false;
  const tickAt = (clientY: number): HTMLButtonElement | undefined => {
    let best: HTMLButtonElement | undefined, distance = Infinity;
    for (const tick of ticks()) {
      const box = tick.getBoundingClientRect(), gap = Math.abs(box.top + box.height / 2 - clientY);
      if (gap < distance) { distance = gap; best = tick; }
    }
    return best;
  };
  const jumpTo = (tick: HTMLButtonElement, viaKeyboard: boolean) => { const id = tick.dataset.targetId; if (id) host.jumpToTurn(id, { viaKeyboard }); };
  function endScrub(): void {
    if (!scrub) return;
    if (track.hasPointerCapture?.(scrub.pointerId)) track.releasePointerCapture(scrub.pointerId);
    scrub = undefined; element.removeAttribute('data-scrubbing');
  }

  element.addEventListener('click', event => {
    const button = (event.target as Element).closest<HTMLButtonElement>('button');
    if (!button || !element.contains(button)) return;
    if (swallowClick) { swallowClick = false; return; }
    const viaKeyboard = event.detail === 0;
    rove(button);
    if (button === earlier) host.loadEarlier();
    else if (button === latest) host.jumpToLatest({ viaKeyboard });
    else jumpTo(button, viaKeyboard);
  });

  track.addEventListener('pointerdown', event => {
    if (event.button !== 0 || !event.isPrimary) return;
    swallowClick = false;
    scrub = { pointerId: event.pointerId, startY: event.clientY, active: false };
  });
  track.addEventListener('pointermove', event => {
    if (!scrub || event.pointerId !== scrub.pointerId) return;
    if (!scrub.active) {
      if (Math.abs(event.clientY - scrub.startY) <= SCRUB_THRESHOLD) return;
      scrub.active = true; element.setAttribute('data-scrubbing', '');
      track.setPointerCapture?.(event.pointerId);
    }
    const tick = tickAt(event.clientY);
    if (tick && tick !== scrub.target) { scrub.target = tick; tick.setAttribute('data-hover', ''); openPreview(tick); }
  });
  track.addEventListener('pointerup', event => {
    if (!scrub || event.pointerId !== scrub.pointerId) return;
    const { active } = scrub;
    const tick = active ? tickAt(event.clientY) : undefined;
    endScrub();
    if (!tick) return;
    // The click that follows a drag would land on whichever tick the drag began on.
    swallowClick = true; window.setTimeout(() => { swallowClick = false; }, 0);
    rove(tick); jumpTo(tick, false);
  });
  track.addEventListener('pointercancel', () => { endScrub(); leavePreview(); });
  track.addEventListener('lostpointercapture', () => { if (scrub?.active) endScrub(); });

  // ---- Hover and focus preview ----
  element.addEventListener('pointerover', event => {
    if (scrub?.active) return;
    const button = (event.target as Element).closest<HTMLButtonElement>('button');
    if (button && element.contains(button)) hoverPreview(button);
  });
  element.addEventListener('pointerleave', () => { if (!scrub?.active) leavePreview(); });
  element.addEventListener('focusin', event => { const button = event.target; if (button instanceof HTMLButtonElement) { rove(button); openPreview(button); } });
  element.addEventListener('focusout', event => { if (!(event.relatedTarget instanceof Node && element.contains(event.relatedTarget))) hidePreview(); });

  // ---- Keyboard ----
  element.addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      if (previewElement.hidden) return;
      event.preventDefault(); event.stopPropagation(); hidePreview(); return;
    }
    const list = items();
    if (!list.length || !['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const at = Math.max(0, list.indexOf(focusedItem() ?? list[0]));
    const index = event.key === 'Home' ? 0 : event.key === 'End' ? list.length - 1 : (at + (event.key === 'ArrowDown' ? 1 : -1) + list.length) % list.length;
    rove(list[index]); list[index].focus();
  });

  // ---- Wheel pass-through ----
  // The rail sits outside the transcript, so the browser would not chain a wheel to it. The event is re-sent
  // too, because the transcript's own wheel listener releases the bottom pin and fetches older history.
  element.addEventListener('wheel', event => {
    const scroller = host.scroller;
    if (event.ctrlKey || scroller.closest('[inert]')) return;
    scroller.dispatchEvent(new WheelEvent('wheel', event));
    const unit = [1, WHEEL_LINE, scroller.clientHeight][event.deltaMode] ?? 1;
    scroller.scrollTop += event.deltaY * unit;
  }, { passive: true });

  host.scroller.addEventListener('scroll', onScroll, { passive: true });

  const dispose = () => {
    if (disposed) return;
    disposed = true;
    observer.disconnect();
    placement.disconnect();
    cancelAnimationFrame(scrollFrame); cancelAnimationFrame(layoutFrame); cancelAnimationFrame(syncFrame); clearTimeout(syncTimer);
    clearTimers(); endScrub();
    host.scroller.removeEventListener('scroll', onScroll);
    element.remove(); previewElement.remove();
  };

  return { element, previewElement, sync: requestSync, syncNow: sync, syncScroll, syncScrollAfterLayout, noteScrollTop: top => { knownTop = top; }, dispose };
}
