import './thread-tiles.css';
import { loomCompileSegment, nativeDesktop } from './bridge';
import { escape, icon, unobserveCodeScrollIn } from './dom';
import { releaseOnEnd } from './motion';
import { afterTypingQuiet, cancelStreamWork, scheduleStreamWork } from './stream-priority';
import { ROWS_MARGIN } from './transcript-rows';
import { MAX_TILES, tileAt, tileRects, tilesThatFit, type TileRect } from './tile-layout';
import { animateMotion, prefersReducedMotion } from './reduced-motion';
import { disposeStreamMarkdown, scanBlocks, streamMarkdown } from './streaming-markdown';

// Keep only the identity of this run of appends, never the stream or a second
// copy of its growing source in a DOM attribute. A trimmed tail moves its start.
type TileReply = {
  epoch: object; start: number; end: number; settled: number;
  checked?: number; blankAt?: number;
  tail?: HTMLElement; pending?: { text: string }; fallback?: boolean;
};
const painted = new WeakMap<HTMLElement, TileReply>();

// Only send paragraphs, simple emphasis and ATX headings shared by the two
// parsers. Keep links, entities, math, HTML, fences and containers with md4c.
function simpleBlocks(value: string): boolean {
  if (/:\/\/|www\./i.test(value)) return false;
  return value.split('\n').every(line => {
    if (!line) return true;
    if (/^\s|\s$|^[-+=]|^\d+[.)]\s|^#(?!#{0,3} \S)| #+$/.test(line)) return false;
    return !line.replace(/(\*\*?)\b[^*\n]+?\b\1/g, '').includes('*');
  });
}

// Check only new characters until a full line follows a blank line. At that
// point a simple paragraph must split. Leave anything else (including loose
// lists) to the incremental renderer instead of rescanning an open block.
function simpleBoundary(state: TileReply, rest: string): number | undefined {
  const from = state.checked ?? 0;
  if (rest.length <= 65_536 && !/[\0\r\t$<>\\`~_\[\]&|@^]/.test(rest.slice(from))) {
    state.checked = rest.length;
    const blank = state.blankAt ?? rest.indexOf('\n\n', Math.max(0, from - 1));
    if (blank < 0) return;
    state.blankAt = blank;
    if (rest.indexOf('\n', Math.max(from, blank + 2)) < 0) return;
    const boundary = scanBlocks(rest).offsets.at(-1);
    if (boundary && simpleBlocks(rest.slice(0, boundary))) return boundary;
  }
  state.fallback = true;
}

function paintRemainder(output: HTMLElement, scroller: HTMLElement, state: TileReply, text: string, append: boolean): void {
  // One request per mirror. Appends that arrive during IPC share the same
  // immutable prefix and replace only the queued tail.
  if (state.pending) { state.pending.text = text; return; }
  const rest = text.slice(state.settled);
  const boundary = nativeDesktop && !state.fallback && simpleBoundary(state, rest);
  if (!boundary) {
    streamMarkdown(state.tail ?? output, rest, scroller, { append });
    return;
  }
  const pending = state.pending = { text };
  const finish = (fragment?: DocumentFragment) => {
    clearTimeout(timer);
    if (painted.get(output) !== state || state.pending !== pending || !output.isConnected) return;
    state.pending = undefined;
    if (fragment) {
      disposeStreamMarkdown(state.tail ?? output);
      if (!state.tail) {
        state.tail = document.createElement('div');
        state.tail.style.display = 'contents';
        output.replaceChildren(state.tail);
      }
      output.insertBefore(fragment, state.tail);
      state.settled += boundary;
      state.checked = state.blankAt = undefined;
    } else state.fallback = true;
    paintRemainder(output, scroller, state, pending.text, false);
  };
  // A slow or unavailable accelerator must never hold up the live reply.
  const timer = setTimeout(() => finish(), 150);
  void Promise.all([import('./render-segment'), loomCompileSegment(rest.slice(0, boundary))])
    .then(([{ decodeRenderSegment, renderSegmentToFragment }, bytes]) => {
      if (painted.get(output) !== state || state.pending !== pending || !output.isConnected) return;
      const fragment = renderSegmentToFragment(decodeRenderSegment(bytes));
      if (!fragment.firstChild) return;
      for (const node of fragment.children) node.setAttribute('dir', 'auto');
      return fragment;
    }).then(finish, () => finish());
}

export function paintTileReply(output: HTMLElement, scroller: HTMLElement, text: string, epoch: object, end: number): void {
  const previous = painted.get(output), start = end - text.length;
  const append = previous?.epoch === epoch && previous.start === start && end >= previous.end;
  if (append && end === previous.end) return;
  if (!append && previous?.tail) {
    disposeStreamMarkdown(previous.tail);
    output.replaceChildren();
  }
  const state = append ? previous : { epoch, start, end, settled: 0 };
  state.end = end;
  painted.set(output, state);
  paintRemainder(output, scroller, state, text, append);
}

export function releaseTileReply(rows: HTMLElement): void {
  const output = rows.querySelector<HTMLElement>('.thread-mirror-live .turn-card-reply .message-content');
  const state = output && painted.get(output);
  if (output && state) {
    painted.delete(output);
    disposeStreamMarkdown(state.tail ?? output);
  }
}

/** Up to six threads tiled in the thread area (`.work-area`). The focused tile is the real thread: the one
 * `.conversation-pane`, placed over its tile, with every composer, approval and streaming path as it always was. The
 * others are live read-only views of the same turn cards; a click focuses one, which is an ordinary thread switch.
 * With fewer than two threads there are no tiles and nothing here touches the layout. */
export interface TileHost {
  area: HTMLElement;
  pane: HTMLElement;
  workspace: HTMLElement;
  title(id: string): string;
  /** The word and tone for the tile's bar: only states that need the reader, plus running. */
  signal(id: string): { status: string; label: string; word: string };
  exists(id: string): boolean;
  running(id: string): boolean;
  /** Opens the thread in the real pane; `scrollTop` keeps the place the reader had in its view. */
  open(id: string, scrollTop?: number): Promise<unknown>;
  focusPrompt(): void;
  /** Draws (or redraws) a thread's read-only rows. */
  draw(id: string, rows: HTMLElement, scroller: HTMLElement): void;
  /** The reader neared the top of a view: draws more of its older turns, holding their place. */
  more(id: string, rows: HTMLElement, scroller: HTMLElement): void;
  /** The thread's scene, in its tile. */
  scene(tile: HTMLElement, id: string): { setThread(id: string | null): void; refresh(): void; dispose(): void };
  notify(text: string): void;
}

/** The bar every tile carries; the pane starts below it. */
const BAR_HEIGHT = 38;
const STORE = 'pandacode.tiles';
const MOVE_MS = 220, ARRIVE_MS = 180;
const EASE = 'cubic-bezier(.22,1,.36,1)';
/** A dragged tile's new place shifts what is under the pointer, so a change waits this long after the last one. */
const PREVIEW_SETTLE_MS = 120;
/** Unfocused threads redraw at most this often while they stream. */
const DRAW_MS = 250;

interface Tile {
  el: HTMLElement; bar: HTMLElement; mirror: HTMLElement; scroller: HTMLElement; rows: HTMLElement;
  scene: ReturnType<TileHost['scene']>; stick: boolean; resize: ResizeObserver; rowsChanged: MutationObserver;
  onScreen: boolean; dirty: boolean | 'handoff'; cancelPaint?: () => void;
}
const still = (): boolean => document.hidden || prefersReducedMotion() || !document.documentElement.hasAttribute('data-ready');

export function mountThreadTiles(host: TileHost) {
  const { area, pane, workspace } = host;
  const tiles = new Map<string, Tile>();
  const ring = document.createElement('div');
  ring.className = 'thread-tile-ring'; ring.setAttribute('aria-hidden', 'true'); ring.hidden = true;
  area.append(ring);
  let ids: string[] = [], focused = '';
  let preview: { id: string; list: string[]; at: number } | null = null, dragId = '', dropped = false;
  let restored = false, settling = 0;

  const shown = (): string[] => preview?.list ?? ids;
  const save = (): void => {
    try { if (ids.length > 1) localStorage.setItem(STORE, JSON.stringify(ids)); else localStorage.removeItem(STORE); }
    catch { /* Tiling still works for this session. */ }
  };
  const load = (): string[] => {
    try { const saved: unknown = JSON.parse(localStorage.getItem(STORE) ?? '[]'); return Array.isArray(saved) ? saved.filter((id): id is string => typeof id === 'string') : []; }
    catch { return []; }
  };
  // The rail layout (≤650px) is one column: there the thread is the plain pane.
  const narrow = matchMedia('(max-width: 650px)');
  const available = (): boolean => !narrow.matches && !workspace.matches('.board-view,.github-view,.settings-open');
  const size = (): { width: number; height: number } => ({ width: area.clientWidth, height: area.clientHeight });
  const visibility = new IntersectionObserver(entries => {
    for (const entry of entries) {
      const id = (entry.target as HTMLElement).dataset.tile!, tile = tiles.get(id);
      if (tile?.el !== entry.target) continue;
      tile.onScreen = entry.isIntersecting;
      if (tile.onScreen) { follow(tile); queuePaint(id, tile); }
      else cancelPaint(tile);
    }
  });
  document.addEventListener('visibilitychange', () => {
    for (const [id, tile] of tiles) {
      if (document.hidden) cancelPaint(tile);
      else queuePaint(id, tile);
    }
  });

  function follow(tile: Tile): void {
    if (tile.stick && tile.onScreen && !document.hidden && !tile.mirror.hidden) tile.scroller.scrollTop = tile.scroller.scrollHeight;
  }

  function make(id: string): Tile {
    const el = document.createElement('section');
    el.className = 'thread-tile'; el.dataset.tile = id; el.setAttribute('role', 'group');
    el.innerHTML = `<header class="thread-tile-bar" draggable="true"><button type="button" class="icon-button thread-tile-close" aria-label="Close view">${icon('close')}</button><button type="button" class="thread-tile-title"><span class="thread-tile-mark" aria-hidden="true"></span><span class="thread-tile-name"></span><span class="thread-tile-word"></span></button></header><div class="conversation-pane thread-mirror"><div class="transcript thread-mirror-rows" tabindex="-1"></div><button type="button" class="thread-mirror-composer">Ask for follow-up changes…</button></div>`;
    const bar = el.querySelector<HTMLElement>('.thread-tile-bar')!, mirror = el.querySelector<HTMLElement>('.thread-mirror')!;
    // The rows are the scroller's own children, as in the real transcript, so its CSS applies; each is inert (`quiet`), the scroller is not, so the wheel still scrolls.
    const scroller = el.querySelector<HTMLElement>('.transcript')!, rows = scroller;
    area.append(el);
    const tile: Tile = { el, bar, mirror, scroller, rows, scene: host.scene(el, id), stick: true, onScreen: false, dirty: false,
      // Rows grow as Markdown lands; a view at its end stays there.
      resize: new ResizeObserver(() => follow(tile)),
      rowsChanged: new MutationObserver(() => {
        for (const child of scroller.children) if (!child.hasAttribute('inert')) { child.setAttribute('inert', ''); tile.resize.observe(child); }
        follow(tile);
      }) };
    tile.rowsChanged.observe(scroller, { childList: true });
    tile.resize.observe(scroller);
    scroller.addEventListener('scroll', () => { tile.stick = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 48; if (!tile.stick && scroller.scrollTop < ROWS_MARGIN) host.more(id, rows, scroller); }, { passive: true });
    el.addEventListener('click', event => {
      const target = event.target as Element;
      event.stopPropagation();
      if (target.closest('.thread-tile-close')) { close(id); return; }
      const toPrompt = Boolean(target.closest('.thread-mirror-composer'));
      if (id === focused) { host.focusPrompt(); return; }
      focus(id, toPrompt);
    }, true);
    bar.addEventListener('dragstart', event => {
      if (!event.dataTransfer || ids.length < 2) { event.preventDefault(); return; }
      event.dataTransfer.effectAllowed = 'move';
      event.dataTransfer.setData('application/x-pandacode-thread', id);
    });
    tiles.set(id, tile);
    visibility.observe(el);
    tile.scene.setThread(id);
    if (id !== focused) host.draw(id, rows, scroller);
    return tile;
  }
  function drop(id: string): void {
    const tile = tiles.get(id);
    if (!tile) return;
    // Nothing outlives the tile: its sky's WebGL context, canvases and still go with `dispose`, and its mirrored rows are
    // emptied so no row (or what a row holds on to) stays reachable once the tile is gone.
    cancelPaint(tile); visibility.unobserve(tile.el); tile.rowsChanged.disconnect(); tile.resize.disconnect();
    releaseTileReply(tile.rows);
    tile.scene.dispose(); unobserveCodeScrollIn(tile.rows); tile.rows.replaceChildren(); tile.el.remove(); tiles.delete(id);
  }
  function bars(): void {
    for (const [id, tile] of tiles) paintBar(id, tile);
  }
  function paintBar(id: string, tile: Tile): void {
    const title = host.title(id), signal = host.signal(id), isFocused = id === focused;
    tile.el.setAttribute('aria-label', title);
    tile.el.toggleAttribute('data-focused', isFocused);
    tile.el.toggleAttribute('data-running', host.running(id));
    tile.el.toggleAttribute('data-ghost', preview?.id === id && !ids.includes(id));
    tile.bar.dataset.status = signal.status;
    tile.bar.querySelector('.thread-tile-name')!.textContent = title;
    tile.bar.querySelector('.thread-tile-word')!.textContent = signal.word;
    const button = tile.bar.querySelector<HTMLElement>('.thread-tile-title')!;
    button.setAttribute('aria-label', `${isFocused ? 'Focused' : 'Focus'}: ${title}${signal.label ? `, ${signal.label}` : ''}`);
    button.setAttribute('aria-current', String(isFocused));
    if (isFocused && !tile.mirror.hidden) releaseTileReply(tile.rows);
    tile.mirror.hidden = isFocused;
  }

  /** Places everything at once; a tile that moved slides from where it was, and its text reflows only the once. */
  function layout(animate: boolean): void {
    const list = shown();
    // One thread (the usual open) needs no size: reading it would force a layout of the thread being drawn.
    const rects = list.length > 1 && available() ? tileRects(list.length, area.clientWidth, area.clientHeight) : null;
    const before = new Map<string, DOMRect>();
    if (animate && !still()) for (const [id, tile] of tiles) before.set(id, tile.el.getBoundingClientRect());
    for (const id of [...tiles.keys()]) if (!list.includes(id)) drop(id);
    if (!rects) {
      // One thread, the board, or a pane too small for the tiles: the thread is the plain pane. The tiles stay in `ids`.
      for (const id of [...tiles.keys()]) drop(id);
      delete area.dataset.tiles;
      // Untouched attributes are not written again: each write would restyle the pane on every thread switch.
      if (pane.hasAttribute('style')) pane.removeAttribute('style');
      if (!ring.hidden) ring.hidden = true;
      clipWallpaper(null);
      return;
    }
    area.dataset.tiles = String(list.length);
    list.forEach((id, index) => {
      const fresh = !tiles.has(id), tile = tiles.get(id) ?? make(id), rect = rects[index];
      place(tile.el, rect);
      if (id === focused) { place(pane, { ...rect, top: rect.top + BAR_HEIGHT, height: rect.height - BAR_HEIGHT }); place(ring, rect); ring.hidden = false; }
      if (!animate || still()) return;
      const old = before.get(id);
      if (fresh) releaseOnEnd(animateMotion(tile.el, [{ opacity: 0, scale: .98 }, { opacity: 1, scale: 1 }], { duration: ARRIVE_MS, easing: EASE }));
      else if (old) slide(tile.el, old, id === focused);
    });
    clipWallpaper(rects);
    bars();
  }
  /** A wallpaper is one image behind the whole pane: cut to the tiles, so each has its rounded corners and the frame
   * shows between them. Each tile's sky is its own canvas, clipped by the tile. */
  function clipWallpaper(rects: TileRect[] | null): void {
    const layer = document.querySelector<HTMLElement>('.workspace-wallpaper');
    if (!layer) return;
    if (!rects) { if (layer.style.clipPath) layer.style.removeProperty('clip-path'); return; }
    const from = layer.getBoundingClientRect(), to = area.getBoundingClientRect();
    const radius = parseFloat(getComputedStyle(tiles.values().next().value?.el ?? area).borderTopLeftRadius) || 0;
    const paths = rects.map(rect => roundedPath(rect.left + to.left - from.left, rect.top + to.top - from.top, rect.width, rect.height, radius));
    layer.style.clipPath = `path("${paths.join(' ')}")`;
  }
  function roundedPath(x: number, y: number, width: number, height: number, r: number): string {
    return `M${x + r} ${y}H${x + width - r}A${r} ${r} 0 0 1 ${x + width} ${y + r}V${y + height - r}A${r} ${r} 0 0 1 ${x + width - r} ${y + height}H${x + r}A${r} ${r} 0 0 1 ${x} ${y + height - r}V${y + r}A${r} ${r} 0 0 1 ${x + r} ${y}Z`;
  }
  function place(el: HTMLElement, rect: TileRect): void {
    el.style.left = `${rect.left}px`; el.style.top = `${rect.top}px`; el.style.width = `${rect.width}px`; el.style.height = `${rect.height}px`;
  }
  function slide(el: HTMLElement, old: DOMRect, withPane: boolean): void {
    const now = el.getBoundingClientRect(), dx = old.left - now.left, dy = old.top - now.top;
    if (Math.abs(dx) < 1 && Math.abs(dy) < 1) return;
    const frames = [{ translate: `${dx}px ${dy}px` }, { translate: '0 0' }], timing = { duration: MOVE_MS, easing: EASE };
    releaseOnEnd(animateMotion(el, frames, timing));
    if (withPane) { releaseOnEnd(animateMotion(pane, frames, timing)); releaseOnEnd(animateMotion(ring, frames, timing)); }
  }
  function cancelPaint(tile: Tile): void {
    cancelStreamWork(tile);
    tile.cancelPaint?.();
    tile.cancelPaint = undefined;
  }
  function queuePaint(id: string, tile: Tile): void {
    if (!tile.dirty || tile.cancelPaint || !tile.onScreen || document.hidden || !available()) return;
    const paint = () => {
      tile.cancelPaint = undefined;
      if (!tile.onScreen || document.hidden || !available()) return;
      tile.dirty = false;
      paintBar(id, tile);
      if (!tile.mirror.hidden) host.draw(id, tile.rows, tile.scroller);
    };
    if (tile.dirty === 'handoff') scheduleStreamWork(tile, paint);
    else tile.cancelPaint = afterTypingQuiet(paint, id === focused ? 0 : DRAW_MS);
  }
  function focus(id: string, toPrompt = false): void {
    const tile = tiles.get(id);
    const keep = tile && !tile.stick ? tile.scroller.scrollTop : undefined;
    void host.open(id, keep).then(() => { if (toPrompt) host.focusPrompt(); });
  }
  function close(id: string): void {
    const index = ids.indexOf(id);
    if (index < 0) return;
    const next = ids.filter(other => other !== id);
    ids = next.length > 1 ? next : [];
    if (id === focused && next.length) { focused = next[Math.min(index, next.length - 1)]; void host.open(focused); }
    save();
    layout(true);
    if (!ids.length) focused = next[0] ?? '';
  }

  /** Adds a thread beside the others, at `index` or the end; the open thread is the first tile. */
  function open(id: string, index?: number): void {
    if (!host.exists(id)) return;
    const base = ids.length ? ids : focused && focused !== id ? [focused] : [];
    if (base.includes(id)) { focus(id); return; }
    const { width, height } = size();
    if (base.length >= Math.min(MAX_TILES, tilesThatFit(width, height))) { host.notify('No room for another view. Close one or widen the window.'); return; }
    ids = [...base]; ids.splice(index ?? ids.length, 0, id);
    save();
    if (ids.length > 1) layout(true);
    void host.open(id);
  }

  /** The thread that opened in the real pane. It takes its own tile if it has one, else the focused tile's place. */
  function sync(id: string | null): void {
    if (!restored && id) {
      restored = true;
      const saved = load().filter(host.exists);
      if (saved.length > 1 && saved.includes(id)) ids = saved;
    }
    // Nothing open (a new task's page): a later drag has no thread to sit beside.
    if (!id) { if (!ids.length) focused = ''; return; }
    const previous = focused;
    if (ids.length) {
      if (!ids.includes(id)) ids = ids.includes(previous) ? ids.map(other => other === previous ? id : other) : [...ids.slice(0, -1), id];
      const known = ids.filter(host.exists).concat(ids.includes(id) && !host.exists(id) ? [id] : []);
      ids = known.length > 1 ? known : [];
      save();
    }
    focused = id;
    if (previous !== id) {
      for (const changed of [previous, id]) {
        const tile = tiles.get(changed);
        if (tile) { cancelPaint(tile); tile.dirty = false; }
      }
    }
    layout(false);
    if (previous && previous !== id) { const tile = tiles.get(previous); if (tile) host.draw(previous, tile.rows, tile.scroller); }
    bars();
  }

  // Drag: a thread from the sidebar, or a tile by its bar. The tiles re-tile as soon as it is over the area, with the
  // real thread in its place, so dropping changes nothing but its ghost look.
  document.addEventListener('dragstart', event => {
    const target = event.target as Element | null;
    dragId = target?.closest?.<HTMLElement>('.thread-tile')?.dataset.tile ?? target?.closest?.<HTMLElement>('.task-item[data-id]')?.dataset.id ?? '';
    if (dragId && !host.exists(dragId)) dragId = '';
    dropped = false;
  }, true);
  const previewAt = (x: number, y: number): string[] | null => {
    const { width, height } = size();
    const base = ids.length ? ids : focused ? [focused] : [];
    const rest = base.filter(id => id !== dragId);
    if (!rest.length) return null;
    const cap = Math.min(MAX_TILES, tilesThatFit(width, height));
    if (cap < 2) return null;
    const list = shown().length > 1 ? shown() : base;
    const rects = list.length > 1 ? tileRects(list.length, width, height) : [{ left: 0, top: 0, width, height }];
    if (!rects) return null;
    const hit = tileAt(rects, x, y);
    if (!hit) return null;
    const over = list[hit.index];
    // Over its own place it stays: moving it would slide another tile under the pointer and back.
    if (over === dragId) return preview?.list ?? (base.includes(dragId) ? base : null);
    // Full: the tile under the pointer gives its place.
    if (!base.includes(dragId) && base.length >= cap) return base.map(id => id === over ? dragId : id);
    const next = [...rest];
    next.splice(rest.indexOf(over) + Number(hit.after), 0, dragId);
    return next;
  };
  /** Moves the preview to this point, or once the last move has settled, so the last point always lands. */
  const previewTo = (x: number, y: number): void => {
    clearTimeout(settling);
    const list = dragId ? previewAt(x, y) : null;
    if (!list || list.join('\0') === shown().join('\0')) return;
    const now = performance.now();
    if (preview && now - preview.at < PREVIEW_SETTLE_MS) { settling = window.setTimeout(() => previewTo(x, y), PREVIEW_SETTLE_MS - (now - preview.at)); return; }
    preview = { id: dragId, list, at: now };
    layout(true);
  };
  const dragOver = (event: DragEvent): void => {
    if (!dragId || !event.dataTransfer?.types.includes('application/x-pandacode-thread')) return;
    const bounds = area.getBoundingClientRect(), x = event.clientX - bounds.left, y = event.clientY - bounds.top;
    // With nothing open (a new task's page) there is nothing to sit beside: the drop just opens the thread.
    const opensAlone = !ids.length && !focused;
    if (!opensAlone && !previewAt(x, y)) return;
    event.preventDefault(); event.dataTransfer.dropEffect = 'move';
    if (!opensAlone) previewTo(x, y);
  };
  // Entering a new element reports the pointer too, so the preview answers before the next dragover.
  area.addEventListener('dragenter', dragOver);
  area.addEventListener('dragover', dragOver);
  const endPreview = (): void => {
    clearTimeout(settling);
    if (!preview) return;
    preview = null;
    layout(true);
  };
  area.addEventListener('dragleave', event => { if (!area.contains(event.relatedTarget as Node | null)) endPreview(); });
  area.addEventListener('drop', event => {
    if (!dragId) return;
    clearTimeout(settling);
    if (!ids.length && !focused) { event.preventDefault(); event.stopPropagation(); dropped = true; void host.open(dragId); return; }
    const bounds = area.getBoundingClientRect();
    const list = previewAt(event.clientX - bounds.left, event.clientY - bounds.top) ?? preview?.list;
    if (!list) return;
    event.preventDefault(); event.stopPropagation();
    dropped = true;
    ids = list; preview = null;
    save();
    layout(false);
    void host.open(dragId);
  });
  document.addEventListener('dragend', () => { if (!dropped) endPreview(); dragId = ''; dropped = false; });
  // ⌘-click (Ctrl-click elsewhere) on a sidebar row opens it beside the others.
  document.addEventListener('click', event => {
    if (!event.metaKey && !event.ctrlKey) return;
    const row = (event.target as Element | null)?.closest?.<HTMLElement>('#navigation .task-item[data-id]');
    if (!row) return;
    event.preventDefault(); event.stopPropagation();
    open(row.dataset.id!);
  }, true);
  // ⌘⌥←/→ moves focus between tiles.
  document.addEventListener('keydown', event => {
    if (!event.altKey || !(event.metaKey || event.ctrlKey) || (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') || !area.dataset.tiles) return;
    const index = ids.indexOf(focused);
    if (index < 0) return;
    event.preventDefault();
    focus(ids[(index + (event.key === 'ArrowLeft' ? -1 : 1) + ids.length) % ids.length]);
  });
  new ResizeObserver(() => { if (ids.length || preview) layout(false); }).observe(area);
  narrow.addEventListener('change', () => { if (ids.length) layout(false); });
  new MutationObserver(() => { if (ids.length) layout(false); }).observe(workspace, { attributes: true, attributeFilter: ['class'] });

  return {
    open, sync,
    /** Whether this thread has a tile already. */
    has: (id: string): boolean => ids.includes(id),
    /** An agent event only repaints a visible tile. The real pane handles its own transcript. */
    event(id: string, handoff = false): void {
      const tile = tiles.get(id);
      if (!tile) return;
      if (handoff && tile.dirty !== 'handoff') {
        cancelPaint(tile);
        tile.dirty = 'handoff';
      } else tile.dirty ||= true;
      queuePaint(id, tile);
    },
    /** Sidebar data changed (titles, statuses, deletes). */
    refresh(): void {
      if (!ids.length) return;
      const known = ids.filter(host.exists);
      if (known.length !== ids.length) { ids = known.length > 1 ? known : []; save(); layout(true); }
      bars();
    },
    /** The Wallpapers switch changed. */
    refreshScenes(): void { for (const tile of tiles.values()) tile.scene.refresh(); },
    /** For specs and the menu. */
    title: (id: string): string => escape(host.title(id)),
  };
}
