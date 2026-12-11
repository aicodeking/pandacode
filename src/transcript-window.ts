/* The bookkeeping of a windowed transcript (see transcript-rows.ts for the window itself): what a view has drawn,
 * the steps that widen and narrow it, and how they hold the reader's place. Everything here takes its host and
 * scroller, so the main transcript and the tiles share it; what a row holds (turn cards, folds) stays with main.ts. */
import { markdownCache, markdownHtml, pruneCodeScroll, unobserveCodeScrollInAll } from './dom';
import { isFollowingTranscript, restoreScrollTop, scrollRemainder } from './transcript-scroll';
import { widerWindow, windowAnchor, windowStart, MORE_TURNS, ROW_BUDGET, type DrawnRow, type TurnIds } from './transcript-rows';

const opening = new WeakSet<HTMLElement>();
/** The first draw of a switched window can defer measurements that the browser's first layout delivers. */
export function noteOpeningTranscript(scroller: HTMLElement): void {
  if (opening.has(scroller)) return;
  opening.add(scroller);
  queueMicrotask(() => opening.delete(scroller));
}
export const isOpeningTranscript = (scroller: HTMLElement): boolean => opening.has(scroller);

/** What a view has drawn: its thread, the anchor of its oldest drawn turn (null: all of them), every saved turn and its
 *  ids, the rows, and what the reader had set in rows a trim took down, by each turn's last message id (a joined page
 *  adds only at a turn's head). */
export type RowsWindow<Turn, Views> = {
  sessionId: string; first: string | null; ids: TurnIds[]; turns: Turn[]; rows: DrawnRow[]; trimmed: ReadonlyMap<string, Views>;
};

export function emptyWindow<Turn, Views>(): RowsWindow<Turn, Views> {
  return { sessionId: '', first: null, ids: [], turns: [], rows: [], trimmed: new Map() };
}

/** The index of the oldest drawn turn. */
export const drawnFrom = (view: { ids: TurnIds[]; first: string | null }): number => windowStart(view.ids, view.first);
/** Where the next step up starts. */
export const stepFrom = (view: { ids: TurnIds[]; first: string | null }, more = MORE_TURNS, budget = ROW_BUDGET): number =>
  widerWindow(view.ids, drawnFrom(view), more, budget);

/** How long formatting may hold the main thread before it lets a frame through. */
const MARKDOWN_SLICE_MS = 8;
/** Formats assistant text ahead of drawing it, a slice at a time, so a long page never freezes the scroll.
 * `onFormatted` sees each reply's HTML before the next one can evict it from the cache. */
export async function prepareMarkdown(
  messages: readonly ({ role: string; content: string } | undefined)[],
  progress?: () => void,
  onFormatted?: (message: { role: string; content: string }, html: string) => void,
): Promise<void> {
  let sliceStart = performance.now();
  for (const message of messages) {
    if (message?.role !== 'assistant') continue;
    const cached = markdownCache.get(message.content);
    if (cached !== undefined && !onFormatted) continue;
    const html = cached ?? await markdownHtml(message.content);
    onFormatted?.(message, html);
    if (cached === undefined) progress?.();
    if (performance.now() - sliceStart < MARKDOWN_SLICE_MS) continue;
    await new Promise(resolve => setTimeout(resolve));
    sliceStart = performance.now();
  }
}

/** What `stepWhenFormatted` tracks per view: present while its formatting runs, holding the latest request made meanwhile. */
export type StepBusy<Key> = { has(key: Key): boolean; get(key: Key): (() => void) | null | undefined; set(key: Key, again: (() => void) | null): unknown; delete(key: Key): unknown };

/** How long a step waits on formatting that makes no progress (the Markdown engine still loading on a cold start)
 *  before it draws its rows unformatted; they format as they arrive, as any unprepared text does. */
export const FORMAT_STALL_MS = 1000;

/** Formats `messages`, then runs `step` once; or sooner if formatting stalls for FORMAT_STALL_MS, so a reader is never
 *  left looking at nothing while the engine loads. A view asked again while its formatting runs is not formatted twice:
 *  the latest `again` (the caller asking afresh, its own checks included) runs once the step is done, so a request
 *  made while a step that turns out stale was formatting is never lost. False when the view was already waiting. */
export function stepWhenFormatted<Key>(busy: StepBusy<Key>, key: Key, messages: Parameters<typeof prepareMarkdown>[0], step: () => void, report: (error: unknown) => void, again?: () => void): boolean {
  if (busy.has(key)) { if (again) busy.set(key, again); return false; }
  busy.set(key, null);
  let stepped = false, stall: ReturnType<typeof setTimeout> | undefined;
  const run = (): void => {
    if (stepped) return;
    stepped = true; clearTimeout(stall);
    const next = busy.get(key);
    busy.delete(key);
    // Inside a promise's settling or a timer: an error must reach `report`, never go unhandled.
    try { step(); } catch (error) { report(error); } finally { next?.(); }
  };
  const waiting = (): void => { clearTimeout(stall); if (!stepped) stall = setTimeout(run, FORMAT_STALL_MS); };
  waiting();
  void prepareMarkdown(messages, waiting).catch(report).finally(run);
  return true;
}

/** Reads the scroller once; the returned call puts the reader back where they were after content above them changed.
 *  An absolute position, so it lands the same whether or not the engine anchored the scroll itself. Call it after every
 *  write above the reader (the replies' clamps too), so it reads the final extent; `pending` is what writes still to
 *  come will change above the reader, always counted: never trust `overflow-anchor`, which WebKit reports as supported
 *  without anchoring the transcript. */
export function holdPlace(scroller: HTMLElement): (pending?: number) => number {
  // Carry what a webview that rounds scrollTop dropped last time, so repeated prepends never drift a pixel at a time.
  const top = scroller.scrollTop + scrollRemainder(scroller), height = scroller.scrollHeight;
  return (later = 0) => {
    // Nothing above the reader changed: no write at all, since any scrollTop write ends a WKWebView momentum scroll.
    if (scroller.scrollHeight === height && later === 0) return scroller.scrollTop;
    restoreScrollTop(scroller, top + scroller.scrollHeight - height + later);
    return scroller.scrollTop;
  };
}

/** Puts `rows` (parsed, not yet placed) above `anchor` in one insertion. `prepare` runs on the fragment first, so
 *  formatting lands before anything lays out (it may swap nodes in the fragment). */
export function insertRowsAbove(host: ParentNode, anchor: ChildNode | null, rows: readonly DrawnRow[], prepare: (fragment: DocumentFragment) => void = () => {}): void {
  const fragment = document.createDocumentFragment();
  const nodes = rows.flatMap(row => row.nodes);
  fragment.append(...nodes);
  prepare(fragment);
  host.insertBefore(fragment, anchor);
}

/** The first node of the oldest drawn row: what older rows go in front of. */
export const firstRowNode = (rows: readonly DrawnRow[], host: ParentNode): ChildNode | null => rows.find(row => row.nodes.length)?.nodes[0] ?? host.firstChild;

/** Each of the first `count` rows' distance below the first row, in one pass of reads. A row with nothing to measure
 *  sits where the row before it ended, which the next read corrects. Undefined when the first row has no box. */
export function rowTops(rows: readonly DrawnRow[], count: number): number[] | undefined {
  const elementTop = (row: DrawnRow): number | undefined => row.nodes.find((node): node is Element => node instanceof Element)?.getBoundingClientRect().top;
  const origin = rows[0] && elementTop(rows[0]);
  if (origin === undefined) return undefined;
  return rows.slice(0, count).reduce<number[]>((list, row) => [...list, (elementTop(row) ?? origin + (list.at(-1) ?? 0)) - origin], []);
}

/** Takes `rows` (consecutive, in order) out of the document in one operation. */
export function removeRows(rows: readonly DrawnRow[]): void {
  const nodes = rows.flatMap(row => row.nodes), first = nodes[0], last = nodes.at(-1);
  releaseDeferredRoots(nodes);
  if (typeof Element === 'function') unobserveCodeScrollInAll(nodes.filter((node): node is Element => node instanceof Element));
  // Only a run with nothing else between its nodes (a decoration drawn beside a row) goes as one range.
  let at: ChildNode | null = first ?? null, index = 0;
  while (at && index < nodes.length && at === nodes[index]) { at = at.nextSibling; index++; }
  if (!first || !last || index < nodes.length) { nodes.forEach(node => node.remove()); return; }
  const range = document.createRange();
  range.setStartBefore(first); range.setEndAfter(last);
  range.deleteContents();
}

/** The view after its first `cut` rows came down: the rows leave the document, and what the reader had set in them is
 *  kept. `capture` answers undefined for a row with nothing set (never opened), which is then not kept. */
export function trimWindow<Turn, Views>(view: RowsWindow<Turn, Views>, cut: number, capture: (row: DrawnRow) => Views | undefined): RowsWindow<Turn, Views> {
  const start = drawnFrom(view);
  const taken = view.rows.slice(0, cut).flatMap((row, index): [string, Views][] => { const views = capture(row); return views === undefined ? [] : [[view.ids[start + index].at(-1)!, views]]; });
  removeRows(view.rows.slice(0, cut));
  return { ...view, first: windowAnchor(view.ids, start + cut), rows: view.rows.slice(cut), trimmed: taken.length ? new Map([...view.trimmed, ...taken]) : view.trimmed };
}

/** What the reader had set in the turns `from` up to the drawn window, as a trim left them, and the trimmed map without them. */
export function takeTrimmed<Turn, Views>(view: RowsWindow<Turn, Views>, from: number): { back: (Views | undefined)[]; trimmed: ReadonlyMap<string, Views> } {
  const keys = view.ids.slice(from, drawnFrom(view)).map(ids => ids.at(-1)!), back = keys.map(key => view.trimmed.get(key));
  return { back, trimmed: back.some(Boolean) ? new Map([...view.trimmed].filter(([key]) => !keys.includes(key))) : view.trimmed };
}

/** Rows this far (px) outside the viewport skip style and layout. */
export const FAR_MARGIN = 2400;
/** A change in a far row's height, or in the scroll, smaller than this (px) is rounding. */
const SHIFT_EPSILON = 0.5;
const REVEAL_BUDGET_MS = 4, MAX_REVEALS_PER_FRAME = 4;
/** Above-viewport rows at least this far (px) above the reader wait until momentum settles before revealing. */
const ABOVE_DEFER_MARGIN = 400;

/** Rows far from the reader skip style and layout (`content-visibility: auto`), so a thread scrolled deep into its
 *  history costs a step what a short one does: every forced read lays out only what is near. A row is set aside at the
 *  height it was last laid out with, read from the observer's entry (no extra layout); when it comes near it lays out
 *  again, and a row above the reader that changed size meanwhile (a worker joined its slot, the window narrowed, its
 *  reply formatted) moves the scroll by what it changed, less what the engine's scroll anchoring already moved it, so
 *  nothing on screen shifts. WebKit reports `overflow-anchor` as supported yet does not anchor the transcript, so what
 *  the engine did is measured rather than assumed. */
export function skipFarRows(scroller: HTMLElement, onShift: () => void, deferAboveReveal?: () => boolean): { sync(nodes: readonly ChildNode[]): void; isAside(node: Node): boolean; reveal(node: Node | null): void; flush(): void } {
  if (typeof IntersectionObserver === 'undefined') return { sync() {}, isAside: () => false, reveal() {}, flush() {} };
  const aside = new WeakMap<HTMLElement, { height: number; size: string; priority: string }>(), watched = new Map<HTMLElement, number>();
  const pending = new Set<HTMLElement>(), deferredAbove: HTMLElement[] = [];
  type MeasuredRow = { row: HTMLElement; height: number; above: boolean };
  let revealFrame = 0, revealLimit = 1, lastScrollTop: number | undefined;
  let scanOnFrame: 'near' | 'visible' | undefined;
  // Observer entries are queued by distance. Keep deferred rows in DOM order for viewport searches.
  const deferRow = (row: HTMLElement): void => {
    const order = watched.get(row)!;
    let low = 0, high = deferredAbove.length;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (watched.get(deferredAbove[mid])! < order) low = mid + 1;
      else high = mid;
    }
    if (deferredAbove[low] !== row) deferredAbove.splice(low, 0, row);
  };
  const forgetDeferred = (row: HTMLElement): void => {
    const index = deferredAbove.lastIndexOf(row);
    if (index !== -1) deferredAbove.splice(index, 1);
  };
  const clearAside = (row: HTMLElement): void => {
    const held = aside.get(row);
    if (!held) return;
    aside.delete(row);
    row.style.removeProperty('content-visibility');
    row.style.setProperty('block-size', held.size, held.priority);
  };
  /** After `rows` (laid out again, compared with their held heights) changed size, moves the scroll by what those above
   *  the reader changed and the engine's anchoring (applied in the same layout) has not moved it yet. `before` is the
   *  scrollTop read before any write. A transcript following its bottom is pinned again by its owner after layout:
   *  moving it here (up, for a row that shrank) would read as the reader leaving the bottom. */
  const shiftReader = (rows: readonly MeasuredRow[], before: number, remainder: number): void => {
    // Flush the batch even if it is below the reader, so its layout counts against the budget.
    const anchored = scroller.scrollTop - before;
    if (!rows.some(({ above }) => above) || isFollowingTranscript(scroller)) return;
    const shift = rows.reduce((total, { row, height, above }) => above ? total + row.getBoundingClientRect().height - height : total, 0);
    const missing = shift + remainder - anchored;
    // Leave subpixel reveals alone so their rounding does not build up into a write during momentum scroll.
    if (Math.abs(missing) >= SHIFT_EPSILON) restoreScrollTop(scroller, before + shift + remainder);
    if (Math.abs(missing) >= SHIFT_EPSILON || Math.abs(anchored) >= SHIFT_EPSILON) onShift();
  };
  const revealMeasured = (rows: readonly MeasuredRow[]): void => {
    const before = scroller.scrollTop, remainder = scrollRemainder(scroller);
    for (const { row } of rows) { pending.delete(row); clearAside(row); }
    shiftReader(rows, before, remainder);
  };
  const revealBatch = (rows: readonly HTMLElement[]): void => {
    if (!rows.length) return;
    // Classify against the current viewport before writing, since the reader may have moved since the IO batch.
    const readerTop = scroller.getBoundingClientRect().top;
    revealMeasured(rows.map(row => ({ row, height: aside.get(row)!.height, above: row.getBoundingClientRect().bottom <= readerTop })));
  };
  const learnRevealLimit = (start: number, count: number): void => {
    // A DOM layout cannot yield partway through. Size the next batch from this one's measured cost.
    const elapsed = performance.now() - start;
    const affordable = Math.floor(REVEAL_BUDGET_MS * count / Math.max(elapsed, 0.1));
    revealLimit = Math.max(1, Math.min(MAX_REVEALS_PER_FRAME, revealLimit + 1, affordable));
  };
  const hasPending = (): boolean => Boolean(scanOnFrame && deferredAbove.length) || pending.size > 0;
  const scheduleReveals = (): void => {
    if (hasPending() && !revealFrame) revealFrame = requestAnimationFrame(runReveals);
  };
  const scanApproachingRows = (start: number, mode: 'near' | 'visible'): { more: boolean; revealed: number } => {
    const last = deferredAbove.length - 1;
    if (last < 0) return { more: false, revealed: 0 };
    const { top, bottom } = scroller.getBoundingClientRect();
    // Scrolling down only probes for visible rows, in case a layout change brought one into view.
    const edge = mode === 'visible' ? top : top - ABOVE_DEFER_MARGIN;
    let box = deferredAbove[last].getBoundingClientRect();
    if (box.bottom <= edge) return { more: false, revealed: 0 };
    const outOfTime = (): boolean => performance.now() - start >= REVEAL_BUDGET_MS;
    const limit = revealLimit;
    let revealed = 0;
    if (box.bottom > top) {
      let low = 0, high = last;
      // Ordinary scrolling often reaches just the last row. Reuse that measurement when it does.
      if (last > 0 && box.top < bottom) {
        const before = deferredAbove[last - 1].getBoundingClientRect();
        if (before.bottom <= top) low = last;
        else { high--; box = before; }
      }
      // Jump past the off-screen suffix to the first row crossing the viewport's top edge.
      while (low < high) {
        const mid = (low + high) >>> 1, probe = deferredAbove[mid].getBoundingClientRect();
        if (probe.bottom <= top) low = mid + 1;
        else { high = mid; box = probe; }
      }
      // Geometry alone can exhaust the budget. Always reveal the first intersecting row to avoid starvation.
      while (low < deferredAbove.length && box.bottom > top && box.top < bottom && revealed < limit && (!revealed || !outOfTime())) {
        const [row] = deferredAbove.splice(low, 1), held = aside.get(row);
        if (held && row.parentNode === scroller) {
          revealMeasured([{ row, height: held.height, above: false }]);
          revealed++;
        }
        if (low < deferredAbove.length) box = deferredAbove[low].getBoundingClientRect();
      }
      if (revealed) learnRevealLimit(start, revealed);
      if (low < deferredAbove.length && box.top < bottom) return { more: true, revealed };
      // Every remaining row from here down is below the viewport. No more geometry reads are needed.
      for (const row of deferredAbove.splice(low)) pending.add(row);
      if (mode === 'visible' || !deferredAbove.length) return { more: false, revealed };
      if (revealed === limit || outOfTime()) return { more: true, revealed };
      box = deferredAbove.at(-1)!.getBoundingClientRect();
    }
    // Queue nearby rows above the viewport after the intersecting rows have been revealed.
    for (let scanned = 0; box.bottom > edge; scanned++) {
      if (scanned === MAX_REVEALS_PER_FRAME || outOfTime()) return { more: true, revealed };
      pending.add(deferredAbove.pop()!);
      const previous = deferredAbove.at(-1);
      if (!previous) break;
      box = previous.getBoundingClientRect();
    }
    return { more: false, revealed };
  };
  // The far-margin observer won't fire again when a deferred row reaches the actual viewport.
  if (deferAboveReveal) scroller.addEventListener('scroll', () => {
    if (!deferredAbove.length) { lastScrollTop = undefined; return; }
    const top = scroller.scrollTop;
    const mode = lastScrollTop !== undefined && top > lastScrollTop ? 'visible' : 'near';
    scanOnFrame = scanApproachingRows(performance.now(), mode).more ? mode : undefined;
    lastScrollTop = top;
    scheduleReveals();
  }, { passive: true });
  const runReveals = (): void => {
    revealFrame = 0;
    if (!hasPending()) return;
    const start = performance.now();
    let limit = revealLimit;
    if (scanOnFrame) {
      const { more, revealed } = scanApproachingRows(start, scanOnFrame);
      if (!more) scanOnFrame = undefined;
      limit -= revealed;
      if (!limit || performance.now() - start >= REVEAL_BUDGET_MS) { scheduleReveals(); return; }
    }
    const deferAbove = Boolean(deferAboveReveal?.());
    const readerTop = deferAbove ? scroller.getBoundingClientRect().top : 0;
    const rows: HTMLElement[] = [];
    for (const row of pending) {
      if (performance.now() - start >= REVEAL_BUDGET_MS) break;
      if (row.parentNode !== scroller || !aside.has(row)) { pending.delete(row); continue; }
      if (deferAbove && row.getBoundingClientRect().bottom <= readerTop - ABOVE_DEFER_MARGIN) {
        pending.delete(row);
        deferRow(row);
        continue;
      }
      rows.push(row);
      if (rows.length === limit) break;
    }
    // A row can become deferred without a scroll event. Use this layout pass to seed the next event's direction.
    if (lastScrollTop === undefined && deferredAbove.length) lastScrollTop = scroller.scrollTop;
    if (rows.length) {
      revealBatch(rows);
      learnRevealLimit(start, rows.length);
    }
    scheduleReveals();
  };
  const observer = new IntersectionObserver(entries => {
    const near: { row: HTMLElement; distance: number }[] = [];
    for (const entry of entries) {
      const row = entry.target as HTMLElement, box = entry.boundingClientRect, root = entry.rootBounds;
      if (!watched.has(row) || row.parentNode !== scroller) continue;
      if (!entry.isIntersecting) {
        pending.delete(row);
        forgetDeferred(row);
        // A hidden scroller measures nothing: nothing to hold the place of.
        if (aside.has(row) || box.height <= 0 || !root?.height) continue;
        setRowAside(row, box.height);
      } else if (aside.has(row)) {
        forgetDeferred(row);
        const distance = root ? Math.max(root.top + FAR_MARGIN - box.bottom, box.top - root.bottom + FAR_MARGIN, 0) : 0;
        near.push({ row, distance });
      }
    }
    for (const { row } of near.sort((a, b) => a.distance - b.distance)) pending.add(row);
    scheduleReveals();
  }, { root: scroller, rootMargin: `${FAR_MARGIN}px 0px` });
  const release = (row: HTMLElement): void => {
    observer.unobserve(row); watched.delete(row); pending.delete(row); forgetDeferred(row);
    clearAside(row);
  };
  /** The direct child of the scroller holding `node`. */
  const rowOf = (node: Node | null): HTMLElement | undefined => {
    for (let at = node; at && at !== scroller; at = at.parentNode) if (at.parentNode === scroller) return at instanceof HTMLElement ? at : undefined;
    return undefined;
  };
  const setRowAside = (row: HTMLElement, height: number): void => {
    aside.set(row, { height, size: row.style.getPropertyValue('block-size'), priority: row.style.getPropertyPriority('block-size') });
    // The engine can lay out an auto-skipped row early. Keep its box fixed until the anchor-corrected batch.
    row.style.setProperty('block-size', `${height}px`);
    row.style.setProperty('content-visibility', 'auto');
  };
  return {
    /** Whether `node` is in a row set aside: measuring inside it would lay it out. */
    isAside(node) {
      for (let at: Node | null = node; at && at !== scroller; at = at.parentNode) if (at.parentNode === scroller) return aside.has(at as HTMLElement);
      return false;
    },
    /** Lays out now the row holding `node` and its neighbours, if set aside, so a jump to it measures exact positions.
     *  A revealed row above the reader that changed size moves the scroll by that change (shiftReader). */
    reveal(node) {
      const row = rowOf(node);
      if (!row) return;
      const rows = [row.previousElementSibling, row, row.nextElementSibling].filter((at): at is HTMLElement => at instanceof HTMLElement && aside.has(at));
      for (const at of rows) forgetDeferred(at);
      revealBatch(rows);
    },
    /** Commits off-screen above-viewport reveals deferred during momentum scrolling. */
    flush() {
      if (!deferredAbove.length) return;
      for (const row of deferredAbove) {
        if (row.parentNode === scroller && row.isConnected !== false && aside.has(row)) pending.add(row);
      }
      deferredAbove.length = 0;
      scanOnFrame = undefined;
      scheduleReveals();
    },
    /** Watches exactly `nodes` (the drawn rows), letting go of any no longer among them. */
    sync(nodes) {
      const rows = new Set(nodes.filter((node): node is HTMLElement => node instanceof HTMLElement));
      const detached: HTMLElement[] = [];
      for (const row of watched.keys()) if (!rows.has(row)) {
        release(row);
        if (!row.isConnected) detached.push(row);
      }
      unobserveCodeScrollInAll(detached);
      // `nodes` is the drawn transcript in DOM order. Refresh ranks after a prepend, trim, or redraw.
      let order = 0;
      for (const row of rows) {
        if (!watched.has(row)) observer.observe(row);
        watched.set(row, order++);
      }
      deferredAbove.sort((a, b) => watched.get(a)! - watched.get(b)!);
      if (!hasPending() && revealFrame) { cancelAnimationFrame(revealFrame); revealFrame = 0; }
      // A new window has no deferred rows. If a change moved existing ones, scan after the draw has settled.
      scanOnFrame = deferredAbove.length ? 'near' : undefined;
      if (!scanOnFrame) lastScrollTop = undefined;
      scheduleReveals();
    },
  };
}

/** Rows the reader touched (a click, a fold toggled, a scroll inside): only those have views worth keeping. */
export function touchedRows(scroller: HTMLElement): { has(node: Node): boolean; add(node: Node): void } {
  const touched = new WeakSet<Node>();
  const mark = (event: Event): void => {
    let node = event.target as Node | null;
    if (node === scroller) return;
    while (node && node.parentNode !== scroller) node = node.parentNode;
    if (node) touched.add(node);
  };
  for (const type of ['click', 'toggle', 'scroll']) scroller.addEventListener(type, mark, { capture: true, passive: true });
  return { has: node => touched.has(node), add: node => { touched.add(node); } };
}

/** A folded saved reply this long is formatted only as it nears the viewport: its clamp shows a few lines either way,
 *  so its height does not change, and a step or an open never waits on formatting text the reader may never see. */
export const LAZY_REPLY_CHARS = 8000;
const DEFERRED_MARKDOWN = 'data-deferred-markdown';
const releaseTarget = new WeakMap<HTMLElement, () => void>();

function releaseDeferredRoots(roots: Iterable<Node>, discard: (target: HTMLElement) => boolean = () => true): void {
  const selector = `[${DEFERRED_MARKDOWN}]`;
  const release = (target: HTMLElement): void => {
    const drop = releaseTarget.get(target);
    if (drop && discard(target)) drop();
  };
  for (const root of roots) {
    if (typeof HTMLElement === 'undefined' || !(root instanceof HTMLElement)) continue;
    if (root.hasAttribute(DEFERRED_MARKDOWN)) release(root);
    root.querySelectorAll<HTMLElement>(selector).forEach(release);
  }
}

/** Releases observer targets within rows the detached-row cache is discarding. */
export function releaseDeferredRows(rows: readonly DrawnRow[], discard?: (target: HTMLElement) => boolean): void {
  const nodes = rows.flatMap(row => row.nodes);
  releaseDeferredRoots(nodes, discard);
  if (typeof Element === 'function') unobserveCodeScrollInAll(nodes.filter((node): node is Element => node instanceof Element && !node.isConnected));
}

/** Formats Markdown targets in `scroller` only as they come within FAR_MARGIN of its viewport; `paint` formats one.
 *  `defer` is false where nothing can watch (no IntersectionObserver): the caller formats at once. `kept` says whether a
 *  target out of the document will come back (a thread's rows kept across a switch): it stays deferred; any other is let go. */
export function lazyMarkdown(scroller: HTMLElement, paint: (target: HTMLElement, follow: () => void) => void, kept: (target: HTMLElement) => boolean = () => false): {
  defer(target: HTMLElement, follow: () => void, source?: string): boolean;
  prune(): void;
  pending(): HTMLElement[];
  flush(ready: (target: HTMLElement) => boolean): void;
  flushSource(source: string): void;
} {
  if (typeof IntersectionObserver === 'undefined') return { defer: () => false, prune() {}, pending: () => [], flush() {}, flushSource() {} };
  /** Deferred targets; one out of the document stays while `kept` says it will come back. */
  const waiting = new Map<HTMLElement, { follow: () => void; source?: string }>();
  const bySource = new Map<string, Set<HTMLElement>>();
  const unindex = (target: HTMLElement, source: string | undefined): void => {
    if (source === undefined) return;
    const bucket = bySource.get(source);
    if (!bucket) return;
    bucket.delete(target);
    if (!bucket.size) bySource.delete(source);
  };
  const release = (target: HTMLElement): void => {
    observer.unobserve(target);
    unindex(target, waiting.get(target)?.source);
    waiting.delete(target);
    releaseTarget.delete(target);
    target.removeAttribute(DEFERRED_MARKDOWN);
  };
  const take = (target: HTMLElement): void => {
    const entry = waiting.get(target);
    if (!entry) return;
    release(target);
    paint(target, entry.follow);
  };
  const observer = new IntersectionObserver(entries => {
    for (const entry of entries) {
      const target = entry.target as HTMLElement;
      if (entry.isIntersecting && target.isConnected) take(target);
    }
  }, { root: scroller, rootMargin: `${FAR_MARGIN}px 0px` });
  const discarded = (target: HTMLElement): boolean => !target.isConnected && !kept(target);
  const prune = (): void => {
    for (const target of waiting.keys()) if (discarded(target)) release(target);
    pruneCodeScroll();
  };
  // A redraw can discard rows in place. Check after the task, when any reused targets have been reattached.
  new MutationObserver(records => {
    const detached: Element[] = [];
    for (const { removedNodes } of records) {
      if (waiting.size) releaseDeferredRoots(removedNodes, discarded);
      for (const node of removedNodes) if (typeof Element === 'function' && node instanceof Element && !node.isConnected) detached.push(node);
    }
    unobserveCodeScrollInAll(detached);
  }).observe(scroller, { childList: true });
  const connected = (): HTMLElement[] => {
    prune();
    return [...waiting.keys()].filter(target => target.isConnected);
  };
  return {
    defer(target, follow, source) {
      const previous = waiting.get(target);
      if (previous?.source !== source) {
        unindex(target, previous?.source);
        if (source !== undefined) {
          let bucket = bySource.get(source);
          if (!bucket) bySource.set(source, bucket = new Set());
          bucket.add(target);
        }
      }
      waiting.set(target, { follow, source });
      if (!previous) {
        releaseTarget.set(target, () => release(target));
        target.setAttribute(DEFERRED_MARKDOWN, '');
        observer.observe(target);
      }
      return true;
    },
    prune,
    /** The deferred targets in the document. */
    pending: connected,
    /** Paints now every deferred target in the document that `ready` says is formatted (Find searching its text). */
    flush(ready) { for (const target of connected()) if (ready(target)) take(target); },
    /** Find has formatted one source. Visit only targets registered for it. */
    flushSource(source) {
      const bucket = bySource.get(source);
      if (!bucket) return;
      for (const target of [...bucket]) {
        if (waiting.get(target)?.source !== source) continue;
        if (target.isConnected) take(target);
        else if (discarded(target)) release(target);
      }
    },
  };
}
