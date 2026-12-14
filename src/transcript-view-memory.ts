/* The memory release's side of the transcript (src-tauri/src/memory_release/): what the main window shows, reported to
 * Rust, the shed it asks for before a release, and the rows of the last threads left (transcript-view.ts re-exports
 * leftRowsCache and leftViews). */
import { shedMarkup, type DrawnRow } from './transcript-rows';
import { pruneCodeScroll, syncCodeScrollIn, unobserveCodeScrollInAll } from './dom';
import { MEMORY_SHED, VISIBLE_PAINT } from './streaming-markdown';
import { releaseDeferredRows } from './transcript-window';

/* What the main window shows, for the idle memory release (src-tauri/src/memory_release/). The page reports the threads
 * on screen (the open thread, its side thread and any tiles) whenever that set changes, and, at most once a PAINT_REPORT_MS, that streaming
 * text painted. Rust then may release while only threads that are not on screen stream, once that has been still. Before
 * any release it sends SHED_EVENT, which becomes MEMORY_SHED here: every module drops what it keeps for hidden threads.
 * Every report also carries `inputMs`, the time since the page's last trusted keydown, input, pointerdown or wheel, and
 * input itself reports (at most once an INPUT_REPORT_MS, with a trailing one), so typing that never passes the HID system
 * (Screen Sharing, text expanders, Switch Control) holds the release's synchronous GC off as a hardware key does. */
const FOREGROUND_EVENT = 'memory-release://foreground', SHED_EVENT = 'memory-release://shed';
const PAINT_REPORT_MS = 1_000;
/** Below Rust's 2 s hold window, so continuous typing keeps it held between reports. */
const INPUT_REPORT_MS = 1_000;
const INPUT_EVENTS = ['keydown', 'input', 'pointerdown', 'wheel'] as const;
const nativeWindow = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
let eventsModule: Promise<typeof import('@tauri-apps/api/event')> | undefined;
const events = (): Promise<typeof import('@tauri-apps/api/event')> => eventsModule ??= import('@tauri-apps/api/event');
let paneSession = '', btwSession = '', reportedVisible: string | undefined, paintReportedAt = -Infinity;
let lastInputAt = -Infinity, inputReportedAt = -Infinity, inputReportTimer: ReturnType<typeof setTimeout> | undefined;

/** Milliseconds since the page's last trusted input, or null before any. */
const inputMs = (): number | null => Number.isFinite(lastInputAt) ? Math.max(0, Math.round(performance.now() - lastInputAt)) : null;

// Read computed surface styles once per view change, never measure boxes in streaming/input paths.
let surfaceStyles = new WeakMap<HTMLElement, { display: string; visibility: string }>();
if (typeof window !== 'undefined') window.addEventListener('resize', () => { surfaceStyles = new WeakMap(); });
function surfaceVisible(surface: HTMLElement | null): boolean {
  if (document.hidden || !surface?.isConnected) return false;
  for (let node: HTMLElement | null = surface; node; node = node.parentElement) {
    if (node.hidden || node.inert || node.style.display === 'none'
      || node.classList.contains('terminal-maximized') || node.classList.contains('settings-open')) return false;
    let style = surfaceStyles.get(node);
    if (!style) {
      const computed = getComputedStyle(node);
      style = { display: computed.display, visibility: computed.visibility };
      surfaceStyles.set(node, style);
    }
    if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse') return false;
  }
  return true;
}

/** The threads on screen in this window. Sorted, so a redraw reads the same. */
export function visibleTileIds(): Set<string> {
  const ids = new Set<string>();
  for (const tile of document.querySelectorAll<HTMLElement>('.thread-tile[data-tile]')) if (tile.dataset.tile && surfaceVisible(tile)) ids.add(tile.dataset.tile);
  return ids;
}

export function visibleThreads(): string[] {
  const ids = visibleTileIds();
  if (paneSession && surfaceVisible(document.querySelector<HTMLElement>('.work-area > .conversation-pane'))) ids.add(paneSession);
  if (btwSession && surfaceVisible(document.querySelector<HTMLElement>('.btw-panel'))) ids.add(btwSession);
  return [...ids].sort();
}

const threadViewListeners = new Set<() => void>();
function threadViewChanged(): void { for (const listener of threadViewListeners) listener(); }

/** Recheck after view changes settle: a single layout may move a thread from one view to another. */
export function observeThreadViews(area: HTMLElement, listener: () => void): void {
  let pending = false;
  const changed = () => {
    surfaceStyles = new WeakMap();
    if (pending) return;
    pending = true;
    queueMicrotask(() => { pending = false; surfaceStyles = new WeakMap(); listener(); reportForeground(false); });
  };
  threadViewListeners.add(changed);
  const surfaces = '.thread-tile[data-tile], .conversation-pane, .btw-panel';
  const ancestors = new Set<HTMLElement>();
  for (let node = area.parentElement; node; node = node.parentElement) ancestors.add(node);
  const inspector = typeof document.getElementById === 'function' ? document.getElementById('inspector') : null;
  const inspectorContent = typeof document.getElementById === 'function' ? document.getElementById('inspector-content') : null;
  const observer = new MutationObserver(records => {
    if (records.some(record => record.type === 'attributes'
      ? record.target === area || record.target === inspector || record.target === inspectorContent
        || ancestors.has(record.target as HTMLElement) || (record.target as Element).matches(surfaces)
      : [...record.removedNodes, ...record.addedNodes].some(node => node instanceof Element && node.matches(surfaces)))) changed();
  });
  const attributes = { attributes: true, attributeFilter: ['class', 'style', 'hidden', 'inert'] };
  observer.observe(area, { ...attributes, childList: true, subtree: true });
  if (inspector && inspector !== area) observer.observe(inspector, { attributes: true });
  if (inspectorContent && inspectorContent !== area && inspectorContent !== inspector) observer.observe(inspectorContent, attributes);
  for (const ancestor of ancestors) if (ancestor !== inspector && ancestor !== inspectorContent) observer.observe(ancestor, attributes);
  document.addEventListener('visibilitychange', changed);
  if (typeof window !== 'undefined') window.addEventListener('resize', changed);
}

/** Sends what is on screen when it changed, or (`painting`) that streaming text painted. Only in the desktop app. */
export function reportForeground(painting: boolean): void {
  if (!nativeWindow) return;
  const visible = visibleThreads(), key = document.hidden ? '\0' : visible.join('\n');
  const visiblePaint = painting && visible.length > 0;
  if (!visiblePaint && key === reportedVisible) return;
  sendReport(visible, visiblePaint);
}

function sendReport(visible: string[], painting: boolean): void {
  const hidden = Boolean(document.hidden);
  reportedVisible = hidden ? '\0' : visible.join('\n');
  const report = { visible, painting, hidden, inputMs: inputMs() };
  events().then(({ emit }) => emit(FOREGROUND_EVENT, report)).catch(error => console.warn('PandaCode: could not report the visible threads to the memory release', error));
}

/** Reports input at most once an INPUT_REPORT_MS; input inside the window gets one trailing report at its end. */
function reportInput(): void {
  const wait = inputReportedAt + INPUT_REPORT_MS - performance.now();
  if (wait > 0) {
    inputReportTimer ??= setTimeout(() => { inputReportTimer = undefined; reportInput(); }, wait);
    return;
  }
  inputReportedAt = performance.now();
  sendReport(visibleThreads(), false);
}

/** Capture-phase and passive on window: it only stamps the time (and maybe reports), never touches the event. */
function noteInput(event: Event): void {
  if (!event.isTrusted) return;
  lastInputAt = performance.now();
  reportInput();
}

if (nativeWindow) {
  for (const type of INPUT_EVENTS) window.addEventListener(type, noteInput, { capture: true, passive: true });
  window.addEventListener(VISIBLE_PAINT, () => {
    const now = performance.now();
    if (now - paintReportedAt < PAINT_REPORT_MS) return;
    paintReportedAt = now;
    reportForeground(true);
  });
  events().then(({ listen }) => listen(SHED_EVENT, () => window.dispatchEvent(new Event(MEMORY_SHED))))
    .catch(error => console.warn('PandaCode: the memory release cannot ask this page to shed', error));
}

/** Every detached-row cache's clear, run on MEMORY_SHED. */
const leftCaches = new Set<() => void>();
/** The mounted views own their rows. Cached copies can all go, even for a thread also shown in a tile. */
export function shedHiddenThreads(): void {
  for (const clear of leftCaches) clear();
  shedMarkup(new Set(visibleThreads()));
}
if (typeof window !== 'undefined') window.addEventListener(MEMORY_SHED, shedHiddenThreads);

/** The pane opened `sessionId` (transcript-view.ts): the memory release learns the threads on screen if they changed. */
export function notePaneSession(sessionId: string): void {
  if (sessionId !== paneSession) { paneSession = sessionId; reportForeground(false); threadViewChanged(); }
}

/** The By the way panel opened or closed its side thread. */
export function noteBtwSession(sessionId: string): void {
  if (sessionId !== btwSession) { btwSession = sessionId; reportForeground(false); threadViewChanged(); }
}

/** Upper bound on the demotion delay, also capped by the original switch-back deadline. */
export const LEFT_ROWS_KEEP_MS = 20_000;
/** Match the native memory release's quiet window. */
export const LEFT_ROWS_LAST_KEEP_MS = 5_000;
const LEFT_ROWS_BYTES = 1024 * 1024;

/** Budget the saved markup and live text (including formatted replies) as UTF-16, without serializing the DOM. */
function detachedRowBytes(rows: readonly DrawnRow[], maxBytes: number): number {
  let bytes = 0;
  for (const row of rows) {
    bytes += row.html.length * 2;
    if (bytes > maxBytes) return bytes;
    for (const root of row.nodes) {
      if (!root.ownerDocument) continue;
      if (root.nodeType === root.TEXT_NODE) {
        bytes += (root as Text).length * 2;
      } else {
        const walker = root.ownerDocument.createTreeWalker(root, NodeFilter.SHOW_TEXT);
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
          bytes += (node as Text).length * 2;
          if (bytes > maxBytes) return bytes;
        }
      }
      if (bytes > maxBytes) return bytes;
    }
  }
  return bytes;
}

export function unobserveDetachedRows(rows: readonly DrawnRow[]): void {
  if (typeof Element !== 'function') return;
  const detached: Element[] = [];
  for (const row of rows) for (const node of row.nodes) if (node instanceof Element && !node.isConnected) detached.push(node);
  unobserveCodeScrollInAll(detached);
}

/** The rows of the last threads left, out of the document, so switching straight back reattaches them instead of
 *  parsing, formatting and measuring every turn again. Nothing stale comes back: drawRows keeps a row only while its
 *  markup (every input of which is in the turn's parts or markupEnv) is identical, and redraws the rest; a reply that
 *  finished formatting while out of the document is formatted again (main.ts staleMarkdown). `keys` are each row's
 *  turn's last message id, which a trim keys what the reader set by (takeTrimmed). The last thread left is kept for
 *  LEFT_ROWS_LAST_KEEP_MS: it is the one a switch straight back returns to. Leaving a later thread can shorten
 *  that deadline to `keepMs` from then. A shed drops every cached row immediately. */
export function leftRowsCache<Views>(limit = 2, maxRows = 120, keepMs = LEFT_ROWS_KEEP_MS, maxBytes = LEFT_ROWS_BYTES) {
  type Left = { rows: DrawnRow[]; trimmed: ReadonlyMap<string, Views>; keys: readonly string[] };
  type Slot = { kept: Left; bytes: number; until: number; timer?: ReturnType<typeof setTimeout> };
  const left = new Map<string, Slot>();
  /** The thread left last, with the longer switch-back expiry. */
  let last = '';
  const remove = (id: string): Left | undefined => {
    const slot = left.get(id);
    if (!slot) return;
    left.delete(id);
    if (last === id) last = '';
    clearTimeout(slot.timer);
    return slot.kept;
  };
  const schedule = (id: string, slot: Slot, until: number, now: number): void => {
    if (slot.timer !== undefined && until >= slot.until) return;
    clearTimeout(slot.timer);
    slot.until = until;
    const timer = setTimeout(() => {
      if (drop(id)) pruneCodeScroll();
    }, Math.max(0, until - now));
    // Node (tests) must not stay alive for a pending expiry.
    (timer as { unref?: () => void }).unref?.();
    slot.timer = timer;
  };
  /** Whether `node` is in rows kept to come back. */
  const holds = (node: Node): boolean => {
    for (const { kept } of left.values()) if (kept.rows.some(row => row.nodes.some(root => root.contains(node)))) return true;
    return false;
  };
  // A switch may still be showing these rows while its page loads. The scroller's observer handles their removal.
  const discard = (rows: readonly DrawnRow[]): void => {
    releaseDeferredRows(rows, target => !target.isConnected && !holds(target));
  };
  const drop = (id: string): boolean => {
    const kept = remove(id);
    if (kept) discard(kept.rows);
    return Boolean(kept);
  };
  const clear = (): void => {
    if (!left.size) return;
    for (const id of left.keys()) drop(id);
    pruneCodeScroll();
  };
  leftCaches.add(clear);
  return {
    clear,
    keep(sessionId: string, kept: Left): void {
      const previousLast = last;
      const previous = remove(sessionId);
      unobserveDetachedRows(kept.rows);
      const now = Date.now();
      const demoted = previousLast === sessionId ? undefined : left.get(previousLast);
      if (demoted) schedule(previousLast, demoted, now + keepMs, now);
      const rowCount = (entry: Left) => entry.rows.length + entry.trimmed.size;
      const entryRows = rowCount(kept);
      const bytes = entryRows > maxRows ? 0 : detachedRowBytes(kept.rows, maxBytes);
      if (entryRows > maxRows || bytes > maxBytes) {
        last = '';
        discard(kept.rows);
        if (previous && previous.rows !== kept.rows) discard(previous.rows);
        pruneCodeScroll();
        return;
      }
      const slot: Slot = { kept, bytes, until: now + LEFT_ROWS_LAST_KEEP_MS };
      left.set(sessionId, slot);
      last = sessionId;
      schedule(sessionId, slot, slot.until, now);
      if (previous && previous.rows !== kept.rows) discard(previous.rows);
      let rows = 0, totalBytes = 0;
      for (const thread of left.values()) {
        rows += rowCount(thread.kept);
        totalBytes += thread.bytes;
      }
      for (const [id, thread] of left) {
        if (left.size <= limit && rows <= maxRows && totalBytes <= maxBytes) break;
        drop(id);
        rows -= rowCount(thread.kept);
        totalBytes -= thread.bytes;
      }
    },
    /** `id`'s rows, once: only rows nothing else took into the document in the meantime. */
    take(id: string): Left | undefined {
      const slot = left.get(id), kept = remove(id);
      if (!kept || !slot) return;
      if (slot.until > Date.now() && kept.rows.every(row => row.nodes.every(node => !node.parentNode))) {
        if (typeof Element === 'function') for (const row of kept.rows) for (const node of row.nodes) if (node instanceof Element) syncCodeScrollIn(node);
        return kept;
      }
      discard(kept.rows);
    },
    holds,
  };
}

/** What the reader set in rows of a thread switched back to that the reopened window leaves out (a widened window
 *  opens from its tail again): kept as a trim keeps them, so they come back as the reader left them. `drawn` are the
 *  rows now on screen; `dropped` says whether a turn (by its last message id) is above the reopened window. */
export function leftViews<Views>(left: { rows: readonly DrawnRow[]; keys: readonly string[]; trimmed: ReadonlyMap<string, Views> }, drawn: readonly DrawnRow[], dropped: (key: string) => boolean, capture: (row: DrawnRow) => Views | undefined): ReadonlyMap<string, Views> {
  const shown = new Set(drawn);
  const taken = left.rows.flatMap((row, index): [string, Views][] => {
    const key = left.keys[index];
    if (shown.has(row) || key === undefined || !dropped(key)) return [];
    const views = capture(row);
    return views === undefined ? [] : [[key, views]];
  });
  return taken.length ? new Map([...left.trimmed, ...taken]) : left.trimmed;
}
