/* Design boards embedded in thread replies. A ```board fence (JSON or a bare name) or a ```ui
 * `{"type":"design-board"}` spec draws a live miniature of `.pandacode/design/<name>` inside the
 * reply's <pandacode-ui> shadow root. The artboard renders as an inert, scriptless sandbox document
 * (the same `injectDesignSystem` path Studio uses); only names that pass `normalizeBoardName` are
 * ever read. Clicking the card asks the app to open that board in Design Studio's Full View.
 *
 * The top level is DOM-free so Node tests (and the tool-trace catalog) can import the parsers. */

import { canonicalBoardPlacements, isCorruptCanvasError, stripHiddenText, type Artboard, type ArtboardSnapshot, type BoardTheme, type CanvasState, type DesignSystemPayload, type DesignTokens } from './design-studio-types.ts';
import { icon, isImeKey } from './dom.ts';
import { artboardHeight, artboardWidth, injectDesignSystem, safeDocumentBody, safeDocumentElement, safeElementMetric } from './design-tokens.ts';
import { applyPreviewColorScheme, computedBoardTheme, explicitAuthoredTheme, inferBoardTheme, syncBoardFrameTheme } from './design-board-theme.ts';
import { isBoardGone } from './design-errors.ts';
/** The theme helpers moved to design-board-theme.ts; re-exported so existing importers keep one entry point. */
export { applyPreviewColorScheme, backgroundTheme, colorLuminance, computedBoardTheme, explicitAuthoredTheme, inferBoardTheme, resolveBoardTheme, rewritePrefersColorSchemeCss, syncBoardFrameTheme } from './design-board-theme.ts';

export const BOARD_NAME = /^[A-Za-z0-9._-]{1,64}\.html$/;
export const OPEN_BOARD_EVENT = 'pandacode-open-design-board';
/** Live sandboxed miniatures kept at once; past this, cards scrolled out of view drop back to their skeleton. */
export const MAX_LIVE_BOARDS = 6;
/** A card shows its new frame on the frame's load, or after this long if load never fires. */
const FRAME_SHOW_FALLBACK_MS = 400;
const TITLE_MAX = 120, SOURCE_MAX = 4096;
/** A caption's cap, shared with the streaming placeholder so its partial caption wraps as the finished one will. */
export const CAPTION_MAX = 400;
/** The card's action label, which a streaming placeholder (generative-ui.ts) also lays out, unseen, to match its width. */
export const OPEN_FULL_LABEL = 'Open full view';
const OPEN_FULL = OPEN_FULL_LABEL, OPEN_TAB = 'Open Design tab', OPENING = 'Opening…', CANCEL = 'Cancel';

export type { BoardTheme } from './design-studio-types.ts';
/** `anyCase`: the embed named a bare stem (`Home`), which the host resolves ignoring case, as it does for agent tools;
 *  a name written with `.html` must match the stored spelling exactly. */
export type BoardEmbedSpec = { name: string; title?: string; caption?: string; theme?: BoardTheme; anyCase?: true };
export type BoardEmbedParse = { ok: true; spec: BoardEmbedSpec } | { ok: false; error: string };
/** `mode: 'tab'`: the board is missing, so open the docked Design tab rather than a Full View that has nothing to show. */
/** `projectId`/`sessionId`: the thread the card belongs to (`boardOwner`); `projectId: ''` for a card with no
 *  openable owner. The host opens nothing when they name another thread than the focused one. */
/** `point`: where a pointer click landed (absent for the keyboard), so Full View can tell the rest of a double-click
 *  landing on its canvas from a deliberate click. */
export type OpenBoardDetail = { name: string; theme?: BoardTheme; checkoutId?: string; sourceRect?: DOMRect; trigger?: HTMLElement | null; mode?: 'full' | 'tab'; projectId?: string; sessionId?: string | null; point?: { x: number; y: number } };

const WINDOWS_RESERVED_DEVICE = /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;

/** `home`, `home.html` or `.pandacode/design/home.html` → `home.html`; anything else (paths,
 * traversal, hidden, reserved Windows device or over-long names) → null. Mirrors the native `artboard_name` rules. */
export function normalizeBoardName(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  let name = raw.trim().replace(/^\.pandacode\/design\//, '');
  if (!name.endsWith('.html')) name += '.html';
  const stem = name.slice(0, -5);
  if (!BOARD_NAME.test(name) || stem.startsWith('.') || stem.endsWith('.') || stem.includes('..')) return null;
  const firstSegment = stem.split('.', 1)[0];
  if (WINDOWS_RESERVED_DEVICE.test(firstSegment)) return null;
  return name;
}

/** The item named `wanted`: an exact match first, else the one whose name matches ignoring case (`Home.html` finds
 *  `home.html`), for legacy placement keys and other lookups that accept aliases. Undefined when neither matches. */
export function findByBoardName<T>(items: Iterable<T>, wanted: string | null | undefined, nameOf: (item: T) => string): T | undefined {
  if (!wanted) return undefined;
  const list = [...items], lower = wanted.toLowerCase();
  return list.find(item => nameOf(item) === wanted) ?? list.find(item => nameOf(item).toLowerCase() === lower);
}
/** A board's `canvas.json` placement, found as `findByBoardName` finds boards (exact key first, then ignoring case), so
 *  "This thread" attribution, card themes and Full View never disagree about which placement a board has. */
export function boardPlacement<P>(boards: Readonly<Record<string, P>> | null | undefined, name: string | null | undefined): P | undefined {
  if (!boards || !name) return undefined;
  if (Object.prototype.hasOwnProperty.call(boards, name)) return boards[name];
  return findByBoardName(Object.entries(boards), name, ([key]) => key)?.[1];
}
/** True when `a` and `b` name the same board (case-insensitively, as `findByBoardName` falls back to). */
export const sameBoardName = (a: string | null | undefined, b: string | null | undefined): boolean => !!a && !!b && a.toLowerCase() === b.toLowerCase();

const text = (value: unknown, max: number): string | undefined =>
  typeof value === 'string' ? stripHiddenText(value).trim().slice(0, max) || undefined : undefined;
const theme = (value: unknown): BoardTheme | undefined => value === 'light' || value === 'dark' ? value : undefined;

/** Validates a board spec object (from a ```board JSON fence or a ```ui design-board view). */
export function boardSpecFrom(value: unknown): BoardEmbedParse {
  const raw = value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
  const given = raw.name ?? raw.board ?? raw.artboard;
  const name = normalizeBoardName(given);
  if (!name) {
    const shown = text(given, 80);
    return { ok: false, error: shown ? `“${shown}” is not a valid board name.` : 'A design board needs a "name", like "home.html".' };
  }
  const spec: BoardEmbedSpec = { name };
  if (typeof given === 'string' && !given.trim().endsWith('.html')) spec.anyCase = true;
  const title = text(raw.title, TITLE_MAX), caption = text(raw.caption ?? raw.description, CAPTION_MAX), tone = theme(raw.theme);
  if (title) spec.title = title;
  if (caption) spec.caption = caption;
  if (tone) spec.theme = tone;
  return { ok: true, spec };
}

/** A ```board fence: JSON `{"name":"home.html",…}` or a single line naming the board. */
export function parseBoardSource(source: string): BoardEmbedParse {
  if (source.length > SOURCE_MAX) return { ok: false, error: 'This board embed is larger than 4 KB.' };
  const trimmed = source.trim();
  if (trimmed.startsWith('{')) {
    let value: unknown;
    try { value = JSON.parse(trimmed); } catch { return { ok: false, error: 'This board embed is not valid JSON.' }; }
    return boardSpecFrom(value);
  }
  const lines = trimmed.split(/\r?\n/).map(line => line.trim()).filter(Boolean);
  if (lines.length !== 1) return { ok: false, error: 'A board embed names one board, like "home.html".' };
  return boardSpecFrom({ name: lines[0] });
}

/** A board's display name: its title, else the file name without `.html`. */
export const boardLabel = (spec: Pick<BoardEmbedSpec, 'name' | 'title'>): string =>
  text(spec.title, TITLE_MAX) ?? stripHiddenText(spec.name).replace(/\.html$/, '');

/* ---------- data bridge ---------- */

/** Whose boards a card shows: the thread that owns the transcript it sits in. */
export type BoardContext = { projectId: string; sessionId: string | null; checkoutKey?: string | null };
export type BoardEmbedHost = {
  /** The focused thread; only consulted for a card inside the main `#transcript` with no owner tag. */
  context(): BoardContext | null;
  call<T>(command: string, args: Record<string, unknown>): Promise<T>;
};
type CardState = 'idle' | 'loading' | 'ready' | 'missing';
/** The card's frame fits the board's declared or measured height. */
type Loaded = { html: string; width: number; height?: number; theme?: BoardTheme; autoTheme: boolean; colors: DesignTokens['colors']; extra?: DesignTokens['extra']; fingerprint: string; checkoutId?: string };
type Owner = { context: BoardContext } | { error: string };

/** Cached artboard reads, least recently used first; capped so a long session does not hold every board's HTML. */
export const MAX_CACHED_READS = 24;
/** Cached design-system and canvas reads (two per thread checkout), least recently used first. */
export const MAX_CACHED_SHARED = 16;
/** Live frames allowed while every one of them is on screen: above the 24-child `ui` grid limit, so a dense grid
 * never leaves a visible card as a skeleton. Off-screen cards still trim down to `MAX_LIVE_BOARDS`. */
export const LIVE_CEILING = 32;
/** A card that was built but never reached a document (its view threw or was replaced) is freed after this long. */
const ORPHAN_GRACE_MS = 1000;
/** Owner tags a transcript container carries (`data-design-project-id`, `data-design-session-id`, `data-design-checkout`). */
export const OWNER_ATTRIBUTES = { project: 'data-design-project-id', session: 'data-design-session-id', checkout: 'data-design-checkout' } as const;
/** Registered by the desktop transcript owner. A gallery can await its checkout token before reading an image. */
export const galleryCheckoutReaders = new WeakMap<Element, () => Promise<string | undefined>>();
const NO_OWNER = 'Open this thread to preview its board.';

let host: BoardEmbedHost | undefined;
let generation = 0;
const reads = new Map<string, Promise<ArtboardSnapshot>>();
const shared = new Map<string, Promise<unknown>>();
/** Last verified live checkoutId per contextKey, and in-flight live checkout probes (deduplicated per contextKey). */
const cachedCheckoutIds = new Map<string, string>();
const checkoutProbes = new Map<string, Promise<{ checkoutId?: string; failed?: boolean }>>();
const cards = new Set<BoardCard>();
const registry = new WeakMap<Element, BoardCard>();
const pendingMotion = new Set<HTMLElement>();
let readyObserver: MutationObserver | undefined;
let live: BoardCard[] = [];

/** Stamps `data-motion` once `html[data-ready]` is present, observing `documentElement` one-shot for startup-rendered cards. */
function stampCardMotion(card: HTMLElement): void {
  if (typeof document === 'undefined') return;
  if (document.documentElement.hasAttribute('data-ready')) {
    card.dataset.motion = 'on';
    return;
  }
  pendingMotion.add(card);
  if (readyObserver || typeof MutationObserver === 'undefined') return;
  readyObserver = new MutationObserver(() => {
    if (!document.documentElement.hasAttribute('data-ready')) return;
    readyObserver?.disconnect();
    readyObserver = undefined;
    for (const active of cards) active.element.dataset.motion = 'on';
    for (const node of pendingMotion) node.dataset.motion = 'on';
    pendingMotion.clear();
  });
  readyObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-ready'] });
}

/** The app registers how embeds read boards, placements and tokens from the checkout. */
export function registerBoardEmbedHost(next: BoardEmbedHost): void { host = next; }

/** After a `design-changed` event or a canvas save: drop cached reads (selected boards, or all; for one project or
 * every project) and redraw the cards that show them. */
export function refreshBoardEmbeds(board?: string | readonly string[] | null, projectId?: string | null): void {
  generation++;
  const names = typeof board === 'string' ? [board] : board ?? [];
  const refreshed = new Set(names.map(name => normalizeBoardName(name)?.toLowerCase()).filter(Boolean));
  const matches = (name: string) => !refreshed.size || refreshed.has(name.toLowerCase());
  const inProject = (key: string) => !projectId || key.startsWith(`${projectId}\u0000`);
  for (const key of [...reads.keys()]) if (inProject(key) && matches(key.slice(key.lastIndexOf('\u0000') + 1).replace(/\u0001$/, ''))) reads.delete(key);
  for (const key of [...shared.keys()]) if (inProject(key)) shared.delete(key);
  for (const key of [...cachedCheckoutIds.keys()]) if (inProject(key)) cachedCheckoutIds.delete(key);
  for (const card of [...cards]) {
    if (!card.element.isConnected) { dispose(card); continue; }
    if (!matches(card.spec.name)) continue;
    if (projectId && card.projectId && card.projectId !== projectId) {
      const owner = boardOwner(card.element);
      if (!('context' in owner) || owner.context.projectId !== projectId) continue;
    }
    card.reload();
  }
}

/** The thread a card belongs to: the nearest owner-tagged container, crossing shadow roots. A card in the main
 * transcript without a tag falls back to the focused thread; any other untagged place (a worker panel, a
 * tile still drawing) shows nothing rather than another thread's checkout. */
export function boardOwner(node: Node): Owner {
  let current: Node | null = node;
  while (current) {
    if (current.nodeType === 1) {
      const element = current as Element;
      const projectId = element.getAttribute(OWNER_ATTRIBUTES.project);
      if (projectId !== null) {
        if (!projectId) return { error: 'Boards from another computer cannot be previewed here.' };
        return { context: { projectId, sessionId: element.getAttribute(OWNER_ATTRIBUTES.session) || null, checkoutKey: element.getAttribute(OWNER_ATTRIBUTES.checkout) } };
      }
      if (element.id === 'transcript') {
        const context = host?.context();
        return context ? { context } : { error: 'Open a project to preview this board.' };
      }
    }
    current = current.nodeType === 11 && 'host' in current ? (current as ShadowRoot).host : current.parentNode;
  }
  return { error: NO_OWNER };
}

function contextKey(context: BoardContext): string {
  return `${context.projectId}\u0000${context.sessionId ?? ''}\u0000${context.checkoutKey ?? ''}`;
}
function once<T>(cache: Map<string, Promise<T>>, key: string, make: () => Promise<T>, limit = Infinity): Promise<T> {
  let pending = cache.get(key);
  if (pending) {
    // Most recently used goes last, so the oldest read is the first to go.
    cache.delete(key); cache.set(key, pending);
    return pending;
  }
  pending = make();
  cache.set(key, pending);
  while (cache.size > limit) cache.delete(cache.keys().next().value as string);
  pending.catch(() => { if (cache.get(key) === pending) cache.delete(key); });
  return pending;
}
function forgetContext(key: string): void {
  cachedCheckoutIds.delete(key);
  for (const cache of [reads, shared] as Map<string, unknown>[]) for (const entry of [...cache.keys()]) if (entry.startsWith(`${key}\u0000`)) cache.delete(entry);
}

/** Verifies the live checkout identity at `context` before trusting cached previews keyed by the same path.
 *  In-flight probes for the same context share one IPC call so a grid of cards never duplicates the check. */
async function probeLiveCheckout(context: BoardContext, key: string): Promise<{ checkoutId?: string; failed?: boolean }> {
  const existing = checkoutProbes.get(key);
  if (existing) return existing;
  if (!host) return { failed: true };
  const call = host.call.bind(host);
  const args = { projectId: context.projectId, sessionId: context.sessionId };
  const probe = (async (): Promise<{ checkoutId?: string; failed?: boolean }> => {
    try {
      const canvas = await call<CanvasState>('design_canvas_read', args);
      if (canvas?.checkoutId) return { checkoutId: canvas.checkoutId };
      const sys = await call<DesignSystemPayload>('design_system_read', args);
      return { checkoutId: sys?.checkoutId };
    } catch (error) {
      if (isCorruptCanvasError(error)) {
        try {
          const sys = await call<DesignSystemPayload>('design_system_read', args);
          return { checkoutId: sys?.checkoutId };
        } catch {
          return { failed: true };
        }
      }
      return { failed: true };
    }
  })().finally(() => {
    if (checkoutProbes.get(key) === probe) checkoutProbes.delete(key);
  });
  checkoutProbes.set(key, probe);
  return probe;
}

/** A read's cache key: a stem embed (looked up ignoring case) never shares a cached read with an exact `.html` one. */
const readKey = (key: string, spec: BoardEmbedSpec) => `${key}\u0000${spec.name}${spec.anyCase ? '\u0001' : ''}`;

async function readBoard(spec: BoardEmbedSpec, context: BoardContext) {
  if (!host) throw new Error('Open a project to preview this board.');
  const call = host.call.bind(host), key = contextKey(context);
  const args = { projectId: context.projectId, sessionId: context.sessionId };
  return Promise.all([
    once(reads, readKey(key, spec), () => call<ArtboardSnapshot>('design_read', { ...args, name: spec.name, exact: !spec.anyCase }), MAX_CACHED_READS),
    once(shared as Map<string, Promise<DesignSystemPayload>>, `${key}\u0000system`, () => call<DesignSystemPayload>('design_system_read', args), MAX_CACHED_SHARED),
    // A failed canvas read is evicted, not cached as an empty canvas without a checkout: the next card reads it again.
    once(shared as Map<string, Promise<CanvasState>>, `${key}\u0000canvas`, () => call<CanvasState>('design_canvas_read', args), MAX_CACHED_SHARED).catch((): CanvasState => ({ boards: {} })),
  ]);
}

/** True when every read that names its checkout names the same one. */
export function sameCheckout(...snapshots: ({ checkoutId?: string } | undefined)[]): boolean {
  return new Set(snapshots.map(item => item?.checkoutId).filter(Boolean)).size <= 1;
}

async function loadBoard(spec: BoardEmbedSpec, context: BoardContext, selfCard?: BoardCard): Promise<Loaded> {
  const key = contextKey(context);
  const expectedCheckout = cachedCheckoutIds.get(key);
  const hasCached = expectedCheckout !== undefined && (reads.has(readKey(key, spec)) || shared.has(`${key}\u0000system`) || shared.has(`${key}\u0000canvas`));
  if (hasCached) {
    const live = await probeLiveCheckout(context, key);
    if (live.failed || (live.checkoutId && live.checkoutId !== expectedCheckout)) {
      forgetContext(key);
      if (live.checkoutId && live.checkoutId !== expectedCheckout) {
        // Reload other connected cards from this superseded checkout immediately.
        generation++;
        for (const other of [...cards]) {
          if (other === selfCard || !other.element.isConnected) continue;
          const owner = boardOwner(other.element);
          if ('context' in owner && contextKey(owner.context) === key) other.reload();
        }
      }
    }
  }
  let [snapshot, system, canvas] = await readBoard(spec, context);
  if (!sameCheckout(snapshot, system, canvas)) {
    // A cached read predates a checkout switch: drop this thread's reads and read all three again.
    forgetContext(key);
    [snapshot, system, canvas] = await readBoard(spec, context);
    if (!sameCheckout(snapshot, system, canvas)) { forgetContext(key); throw new Error('The checkout changed while this board loaded. Try again.'); }
  }
  const resolvedCheckout = snapshot.checkoutId ?? system.checkoutId ?? canvas.checkoutId;
  if (resolvedCheckout) cachedCheckoutIds.set(key, resolvedCheckout);
  const name = spec.name;
  if (snapshot.name !== name) throw new Error(`No artboard named ${name}.`);
  let placement = canvas.boards?.[name];
  if (!placement && boardPlacement(canvas.boards, name) && host) {
    // Only read the list for aliases. An exact key for another live board belongs to that board.
    const call = host.call.bind(host);
    const names = await once(shared as Map<string, Promise<Artboard[]>>, `${key}\u0000list`,
      () => call<Artboard[]>('design_list', { projectId: context.projectId, sessionId: context.sessionId }), MAX_CACHED_SHARED)
      .catch(() => []);
    const canonical = canonicalBoardPlacements(canvas.boards, key => findByBoardName(names, key, b => b.name)?.name);
    placement = canonical[name];
  }
  const width = placement?.width && Number.isFinite(placement.width) ? placement.width : artboardWidth(snapshot.html);
  // Unified theme resolution: explicit card theme -> saved placement -> explicit authored data-theme -> inferred theme.
  const declared = spec.theme ?? placement?.theme ?? explicitAuthoredTheme(snapshot.html);
  const colors = system.tokens.colors;
  const tone = declared ?? inferBoardTheme(snapshot.html, colors, system.tokens.extra);
  const effectiveTheme: BoardTheme = tone ?? 'light';
  // The miniature never scrolls or shows scrollbars; it is a picture of the artboard's first screen, so its CSS motion
  // is removed: keyframes and animation/transition declarations are stripped from the source (no `!important` or inline
  // style brings them back), and a blanket rule covers anything left. The inert document also drops animated
  // rasters and bounds the decoded pixels shared by its markup and styles.
  const injected = injectDesignSystem(snapshot.html, system.tokensCss, effectiveTheme, { freezeMotion: true, viewportHeight: artboardHeight(snapshot.html) ?? firstScreenHeight(width) })
    .replace('<style data-pandacode-tokens>', `<style>${MINIATURE_CSS}</style><style data-pandacode-tokens>`);
  const doc = applyPreviewColorScheme(injected, effectiveTheme);
  const shown = Math.min(3840, Math.max(200, width));
  // The document already carries the tokens: a compact hash and length stand for both, never a second full copy.
  const height = artboardHeight(snapshot.html) ?? undefined;
  return { html: doc, width: shown, height, theme: tone, autoTheme: !declared, colors, extra: system.tokens.extra, checkoutId: resolvedCheckout, fingerprint: `${shown}:${effectiveTheme}:${declared ?? ''}:${snapshot.modified}:${system.modified ?? ''}:${doc.length}:${hashText(doc)}` };
}
const MINIATURE_CSS = 'html{overflow:hidden!important;scrollbar-width:none}html::-webkit-scrollbar{display:none}*,*::before,*::after{animation:none!important;transition:none!important}';
/** Two 32-bit FNV-1a passes (different offsets), hex: enough to tell one rendered document from the next. */
function hashText(text: string): string {
  let a = 0x811c9dc5, b = 0x01000193 ^ 0x9e3779b9;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    a = Math.imul(a ^ code, 0x01000193);
    b = Math.imul(b ^ code, 0x01000193) ^ (b >>> 15);
  }
  return (a >>> 0).toString(16).padStart(8, '0') + (b >>> 0).toString(16).padStart(8, '0');
}

/* ---------- residency: lazy, and few live frames ---------- */

/** On-screen cards that found every live slot taken by other on-screen cards; admitted as soon as a slot frees. */
let deferred: BoardCard[] = [];
let observer: IntersectionObserver | undefined;
/** Cards load a little before they scroll into view. Cards live in scrolled panes (#transcript), whose own clip
 *  `rootMargin` does not reach: `scrollMargin` (where supported) widens that clip by the same amount. */
const PRELOAD = { rootMargin: '400px 0px', scrollMargin: '400px 0px' } as IntersectionObserverInit;
/** Sweeps run at most once per task: a transcript of N cards watched in one draw scans the cards once, not N times. */
let sweepQueued = false;
function queueSweep(): void {
  if (sweepQueued) return;
  sweepQueued = true;
  setTimeout(() => { sweepQueued = false; sweepDisconnectedBoardEmbeds(); }, 0);
}
function watch(card: BoardCard): void {
  if (card.disposed) return;
  card.watchCaption?.();
  queueSweep();
  cards.add(card);
  registry.set(card.element, card);
  if (typeof document !== 'undefined' && document.documentElement.hasAttribute('data-ready')) card.element.dataset.motion = 'on';
  if (typeof IntersectionObserver === 'undefined') { card.visible(true); return; }
  observer ??= new IntersectionObserver(entries => {
    queueSweep();
    for (const entry of entries) {
      const found = registry.get(entry.target);
      if (!found || found.disposed) continue;
      // Removed after it was shown: free it. A card whose view is still being built (not attached yet) waits.
      if (!entry.target.isConnected) { if (found.attached) dispose(found); continue; }
      found.attached = true;
      found.visible(entry.isIntersecting);
    }
  }, PRELOAD);
  observer.observe(card.element);
}
/** Stops watching a card and frees its frame; `reviveBoardEmbeds` brings it back if it is reattached. */
function dispose(card: BoardCard): void {
  card.disposed = true;
  cards.delete(card);
  pendingMotion.delete(card.element);
  observer?.unobserve(card.element);
  live = live.filter(item => item !== card);
  deferred = deferred.filter(item => item !== card);
  card.release();
  promote();
}
function trim(): void {
  for (const stale of live.filter(item => !item.element.isConnected)) dispose(stale);
  // Cards in view always stay live (a grid of boards never leaves one stuck as a skeleton); cards that
  // scrolled away go first, down to MAX_LIVE_BOARDS.
  let excess = live.length - MAX_LIVE_BOARDS;
  for (const item of [...live]) {
    if (excess <= 0) break;
    if (item.onScreen) continue;
    live = live.filter(other => other !== item); item.release(); excess--;
  }
  // Only past the on-screen ceiling does a visible card wait, least recently seen first; it comes back
  // on its own when a slot frees.
  while (live.length > LIVE_CEILING) {
    const [oldest] = live;
    live = live.slice(1);
    oldest.release();
    if (oldest.onScreen && !deferred.includes(oldest)) deferred = [...deferred, oldest];
  }
}
/** Reloads deferred on-screen cards into the slots that are free now. */
function promote(): void {
  deferred = deferred.filter(item => !item.disposed && item.onScreen && item.element.isConnected && !live.includes(item));
  const free = LIVE_CEILING - live.length;
  if (free <= 0 || !deferred.length) return;
  const next = deferred.slice(0, free);
  deferred = deferred.slice(free);
  for (const item of next) item.reload();
}
function admit(card: BoardCard): void {
  deferred = deferred.filter(item => item !== card);
  live = [...live.filter(item => item !== card), card];
  trim();
}
function leave(card: BoardCard): void {
  live = live.filter(item => item !== card);
  promote();
}

/** Frees cards that left the document: any that was shown, and any that was built but never placed (a view that
 * threw part way, or a draw a newer one replaced) once it is older than a short grace. */
export function sweepDisconnectedBoardEmbeds(): void {
  const now = Date.now();
  for (const card of [...cards]) {
    if (card.disposed || card.element.isConnected) continue;
    if (card.attached || now - card.born > ORPHAN_GRACE_MS) dispose(card);
  }
}

/** Frees the board cards under `root` (a <pandacode-ui> shadow root that left the document, or a view a newer draw replaced). */
export function disposeBoardEmbeds(root: ParentNode): void {
  for (const element of root.querySelectorAll('.gu-board')) { const card = registry.get(element); if (card && !card.disposed) dispose(card); }
}
/** Watches the board cards under `root` again after it was reattached. */
export function reviveBoardEmbeds(root: ParentNode): void {
  for (const element of root.querySelectorAll('.gu-board')) { const card = registry.get(element); if (card?.disposed) { card.disposed = false; watch(card); } }
}
/** Live frames and watched cards right now (tests and diagnostics). */
export const boardEmbedStats = () => ({ live: live.length, cards: cards.size, reads: reads.size, shared: shared.size, deferred: deferred.length });

/* ---------- the card ---------- */

let ids = 0;
type BoardCard = {
  element: HTMLElement; spec: BoardEmbedSpec; onScreen: boolean; disposed: boolean;
  /** Seen in a document at least once (so a later disconnect means it was removed, not still being built). */
  attached: boolean;
  /** When the card was built (`Date.now()`), so a never-placed orphan is freed after a grace. */
  born: number;
  /** The project the card last read from, so a refresh for another project leaves it alone. */
  projectId: string | null;
  visible(on: boolean): void; reload(): void; release(): void; watchCaption?(): void;
  /** The app is opening this card's Full View (a cold open can hold a few hundred ms): show it at once. */
  opening(on: boolean, cancel?: () => void): void;
};

/** Marks `card` (a `.gu-board`) as opening Full View, or clears the mark. The card's size never changes. */
export function setBoardCardOpening(card: HTMLElement, on: boolean, cancel?: () => void): void {
  const found = registry.get(card);
  if (found) { found.opening(on, cancel); return; }
  if (on) { card.dataset.opening = 'true'; card.setAttribute('aria-busy', 'true'); } else { delete card.dataset.opening; card.removeAttribute('aria-busy'); }
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls: string, attrs: Record<string, string> = {}): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = cls;
  for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
  return node;
}
function svg(name: string): DocumentFragment {
  const template = document.createElement('template');
  template.innerHTML = icon(name);
  return template.content;
}

/** A board's first screen, in its own pixels: what a miniature may show of it at most (the Studio's docked thumbnails
 *  use the same ratios, design-canvas-layout.ts `dockedHeight`). A desktop board is about one 16:10 screen, a phone one
 *  about one tall screen; never less than one 760px viewport. */
export function firstScreenHeight(width: number): number {
  return Math.max(760, Math.round(width * (width < 600 ? 2.2 : .85)));
}

/** Fits the artboard into the stage: wide boards fill it edge to edge under a small inset, narrow (phone) boards stand
 *  centred; both run past the stage's lower edge, a peek at the first screen. The frame is never taller than the board's
 *  first screen (`firstScreenHeight`) or the board's declared or measured height. */
function fitFrame(stage: HTMLElement, frame: HTMLElement, iframe: HTMLIFrameElement, width: number, height?: number): void {
  const box = stage.getBoundingClientRect();
  if (!box.width || !box.height) return;
  const inset = Math.round(Math.min(18, box.width * .035));
  const narrow = width < 700 && (height ?? firstScreenHeight(width)) > width * 1.15;
  const available = box.width - inset * 2;
  const shown = narrow ? Math.min(available, box.height * .52) : Math.min(available, width);
  const scale = shown / width;
  // Keep grid stages aligned. A standalone wide landscape can fit closer to the artwork.
  const landscape = height !== undefined && height / width < 9 / 16;
  const compactHeight = landscape && !stage.closest('.gu-grid')
    ? `${Math.min(360, Math.ceil(height * scale + inset * 2 + 1))}px` : '';
  let stageHeight = box.height;
  if (compactHeight !== stage.style.height) {
    stage.style.height = compactHeight;
    stageHeight = stage.getBoundingClientRect().height;
  }
  const frameHeight = Math.min(height ?? Infinity, firstScreenHeight(width), Math.ceil((stageHeight - inset) / scale));
  const short = inset + frameHeight * scale < stageHeight - 1;
  if (short) frame.dataset.short = 'true'; else delete frame.dataset.short;
  const top = short ? (stageHeight - frameHeight * scale) / 2 : inset;
  frame.style.width = `${width}px`;
  frame.style.height = `${frameHeight}px`;
  frame.style.transform = `translate(${((box.width - shown) / 2).toFixed(2)}px, ${top.toFixed(2)}px) scale(${scale.toFixed(5)})`;
  // The hairline ring is drawn inside the scaled frame: widen it by 1/scale so it stays one screen pixel (design-board-embed.css).
  frame.style.setProperty('--frame-inverse', Math.max(1, 1 / scale).toFixed(3));
  iframe.style.height = '100%';
}

/** A card's static parts: the stage (skeleton and missing note) and the bar (glyph, title, meta pills, caption and the
 *  open action). Listeners and state live in `renderBoardEmbed`. */
type CardParts = {
  card: HTMLElement; stage: HTMLElement; missingTitle: HTMLElement; missingText: HTMLElement;
  widthPill: HTMLElement; themePill: HTMLElement; caption: HTMLElement | null; disclosure: HTMLButtonElement | null;
  open: HTMLButtonElement; openLabel: HTMLElement; openIcon: HTMLElement;
  /** The card's `aria-describedby`: its meta row, its caption when it has one, and the missing note when missing. */
  describedBy(missing: boolean): string;
};

/** The stage: a skeleton while loading, and the note that says why a board is unavailable. */
function buildCardStage(id: string): Pick<CardParts, 'stage' | 'missingTitle' | 'missingText'> {
  // The preview is decoration (the card's label names the board): hidden from assistive tech, except the missing note.
  const stage = el('div', 'gu-board-stage', { 'aria-hidden': 'true' });
  const skeleton = el('div', 'gu-board-skeleton', { 'aria-hidden': 'true' });
  skeleton.append(el('span', 'gu-board-skel-bar is-wide'), el('span', 'gu-board-skel-bar'), el('span', 'gu-board-skel-block'));
  const missing = el('div', 'gu-board-missing', { id: `${id}-missing` });
  // A neutral notice glyph, distinct from the bar's board glyph below it.
  const missingIcon = el('span', 'gu-board-missing-icon', { 'aria-hidden': 'true' }); missingIcon.append(svg('info'));
  const missingTitle = el('strong', 'gu-board-missing-title'), missingText = el('span', 'gu-board-missing-text');
  missing.append(missingIcon, missingTitle, missingText);
  stage.append(skeleton, missing);
  return { stage, missingTitle, missingText };
}

/** The bar's title and meta row (file name under a real title, width and theme pills). */
function buildCardText(card: HTMLElement, id: string, label: string, displayName: string): { textBox: HTMLElement; widthPill: HTMLElement; themePill: HTMLElement } {
  const textBox = el('span', 'gu-board-text');
  // An untitled card names its board once: the title carries the file name (full name on hover), with no file line
  // repeating it. A real title keeps the file name under it.
  const titled = label !== displayName && label !== displayName.replace(/\.html$/, '');
  // Its meta row holds only pills, which a narrow grid card hides by width alone: CSS drops the row by this, not by
  // whether the pills are still [hidden] while loading, so the title never moves when they unhide.
  if (!titled) card.dataset.untitled = 'true';
  const title = el('span', 'gu-board-title'); title.textContent = label; title.title = titled ? label : displayName;
  textBox.append(title);
  const meta = el('span', 'gu-board-meta', { id: `${id}-meta` });
  const widthPill = el('span', 'gu-board-pill', { 'data-pill': 'width', hidden: '' });
  const themePill = el('span', 'gu-board-pill', { 'data-pill': 'theme', hidden: '' });
  if (titled) { const file = el('span', 'gu-board-file'); file.textContent = displayName; file.title = displayName; meta.append(file); }
  meta.append(widthPill, themePill);
  textBox.append(meta);
  return { textBox, widthPill, themePill };
}

/** The caption and its More/Less toggle, appended to `textBox`; null parts when the card has no caption. */
function buildCardCaption(card: HTMLElement, textBox: HTMLElement, id: string, captionText: string | undefined): Pick<CardParts, 'caption' | 'disclosure'> {
  if (!captionText) return { caption: null, disclosure: null };
  const caption = el('span', 'gu-board-caption', { id: `${id}-caption` });
  const disclosure = el('button', 'gu-board-caption-toggle', { type: 'button', hidden: '', 'aria-expanded': 'false', 'aria-controls': caption.id });
  card.classList.add('has-caption');
  caption.textContent = captionText;
  disclosure.textContent = 'More';
  const captionWrap = el('span', 'gu-board-caption-wrap');
  captionWrap.append(caption, disclosure);
  textBox.append(captionWrap);
  return { caption, disclosure };
}

/** The open action: a real button sibling of `.gu-board-caption-toggle` (never nested inside a button role),
 *  icon-only in a narrow card. While opening, "Opening…" is drawn over the label (design-board-embed.css), so the
 *  action never changes width. */
function buildCardOpen(spec: BoardEmbedSpec, label: string): Pick<CardParts, 'open' | 'openLabel' | 'openIcon'> {
  const open = el('button', 'gu-board-open', { type: 'button', 'data-board': spec.name, title: OPEN_FULL, 'aria-label': `${OPEN_FULL}: ${label}` });
  const openLabel = el('span', 'gu-board-open-label', { 'data-busy-label': OPENING }); openLabel.textContent = OPEN_FULL;
  const openIcon = el('span', 'gu-board-open-icon', { 'data-icon': 'expand' }); openIcon.append(svg('expand'));
  open.append(openIcon, openLabel);
  return { open, openLabel, openIcon };
}

function buildCardParts(spec: BoardEmbedSpec, id: string, label: string): CardParts {
  const displayName = stripHiddenText(spec.name);
  const captionText = text(spec.caption, CAPTION_MAX);
  // Read with the card: its meta row, its caption when it has one, and why it is unavailable when it is missing.
  const describedBy = (missing: boolean) => [missing ? `${id}-missing` : '', `${id}-meta`, captionText ? `${id}-caption` : ''].filter(Boolean).join(' ');
  const card = el('div', 'gu-board', { role: 'group', 'data-board': spec.name, 'data-state': 'idle', 'aria-label': label, 'aria-describedby': describedBy(false) });
  stampCardMotion(card);
  const stageParts = buildCardStage(id);
  const bar = el('div', 'gu-board-bar');
  const glyph = el('span', 'gu-board-glyph'); glyph.append(svg('sketch'));
  const { textBox, widthPill, themePill } = buildCardText(card, id, label, displayName);
  const captionParts = buildCardCaption(card, textBox, id, captionText);
  const openParts = buildCardOpen(spec, label);
  // Open comes before the caption in the DOM, so Tab reaches it before the caption's More toggle; `order` in
  // design-board-embed.css keeps it drawn at the bar's end.
  bar.append(glyph, openParts.open, textBox);
  card.append(stageParts.stage, bar);
  return { card, ...stageParts, widthPill, themePill, ...captionParts, ...openParts, describedBy };
}

/** More/Less expands the caption; its keys never reach the card's own open. */
function wireCaptionToggle(caption: HTMLElement, disclosure: HTMLButtonElement, toggled: () => void): void {
  disclosure.addEventListener('click', event => {
    event.stopPropagation();
    const expanded = disclosure.getAttribute('aria-expanded') !== 'true';
    disclosure.setAttribute('aria-expanded', String(expanded));
    caption.toggleAttribute('data-expanded', expanded);
    disclosure.textContent = expanded ? 'Less' : 'More';
    toggled();
  });
  disclosure.addEventListener('keydown', event => {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.stopPropagation();
    if (isImeKey(event) || event.repeat) event.preventDefault();
  });
}

/** A collapsed caption that fits shows no toggle; focus on a toggle that goes moves to the open action (or the card). */
function syncCaptionToggle({ card, caption, disclosure, open }: CardParts): void {
  if (!caption || !disclosure || caption.hasAttribute('data-expanded')) return;
  const hide = caption.scrollHeight <= caption.clientHeight + 1;
  if (hide && !disclosure.hidden) {
    const root = card.getRootNode() as Document | ShadowRoot;
    if (root.activeElement === disclosure || document.activeElement === disclosure) {
      const target = !open.hidden && open.tabIndex >= 0 ? open : card.tabIndex >= 0 ? card : null;
      target?.focus({ preventScroll: true });
    }
  }
  disclosure.hidden = hide;
}

/** A loaded frame's document: a board with no declared height takes its natural height, and an automatic theme takes
 *  the palette the document actually paints (`setTheme` when it differs from the inferred one). */
function adoptLoadedFrame(stage: HTMLElement, frame: HTMLElement, iframe: HTMLIFrameElement, loaded: Loaded, setTheme: (tone: BoardTheme) => void): void {
  try {
    const doc = iframe.contentDocument;
    if (doc && loaded.height === undefined) {
      const root = safeDocumentElement(doc);
      const scrollHeight = safeElementMetric(root, 'scrollHeight');
      const overflowHeight = scrollHeight > safeElementMetric(root, 'clientHeight') ? scrollHeight : 0;
      const naturalHeight = Math.max(overflowHeight, safeElementMetric(safeDocumentBody(doc), 'scrollHeight'));
      if (naturalHeight > 0) {
        loaded.height = naturalHeight;
        fitFrame(stage, frame, iframe, loaded.width, naturalHeight);
      }
    }
    const computed = doc && loaded.autoTheme && computedBoardTheme(doc, loaded.colors, loaded.extra);
    if (computed && computed !== (loaded.theme ?? 'light') && syncBoardFrameTheme(iframe, computed)) {
      loaded.theme = computed;
      setTheme(computed);
    }
  } catch { /* A malformed preview keeps its inferred theme. */ }
}

/** A drag that selected caption text ends in a click on the caption: that copies, it never opens the board. A plain
 *  click on the caption collapses any selection on its mousedown, so it still opens. */
function selectingCaption(card: HTMLElement, event: MouseEvent): boolean {
  if (!(event.target instanceof Element) || !event.target.closest('.gu-board-caption')) return false;
  const root = card.getRootNode() as Document | (ShadowRoot & { getSelection?: () => Selection | null });
  const selection = (typeof root.getSelection === 'function' ? root.getSelection() : null) ?? document.getSelection();
  return !!selection && !selection.isCollapsed && selection.toString().trim() !== '';
}

/** Asks the app to open the card's board (`OPEN_BOARD_EVENT`): Full View, or the Design tab when the board is missing. */
function requestBoardOpen(card: HTMLElement, spec: BoardEmbedSpec, open: HTMLButtonElement, loaded: Loaded | undefined, event?: MouseEvent): void {
  if (card.dataset.ownerless === 'true') return;
  if (event && event.detail > 0 && selectingCaption(card, event)) return;
  // Already opening (a cold open holds a few hundred ms), or the second click of a double-click: one open is enough.
  if (card.dataset.opening === 'true' || (event && event.detail >= 2)) return;
  const point = event && event.detail > 0 ? { x: event.clientX, y: event.clientY } : undefined;
  const owner = boardOwner(card);
  const ownerDetail = 'context' in owner ? { projectId: owner.context.projectId, sessionId: owner.context.sessionId } : { projectId: '', sessionId: null };
  card.dispatchEvent(new CustomEvent<OpenBoardDetail>(OPEN_BOARD_EVENT, {
    bubbles: true, composed: true,
    detail: { name: spec.name, theme: loaded?.theme ?? spec.theme, checkoutId: loaded?.checkoutId, sourceRect: card.getBoundingClientRect(), trigger: open, ...(point ? { point } : {}), ...ownerDetail, ...(card.dataset.state === 'missing' ? { mode: 'tab' as const } : {}) },
  }));
}

/** A live board card. `spec.name` has already passed `normalizeBoardName`. */
export function renderBoardEmbed(spec: BoardEmbedSpec): HTMLElement {
  const id = `gu-board-${++ids}`;
  const label = boardLabel(spec);
  const parts = buildCardParts(spec, id, label);
  const { card, stage, missingTitle, missingText, widthPill, themePill, caption, disclosure, open, openLabel, openIcon, describedBy } = parts;
  if (caption && disclosure) wireCaptionToggle(caption, disclosure, () => scheduleResize());

  const setTheme = (tone: BoardTheme | undefined) => {
    themePill.hidden = !tone;
    themePill.textContent = tone === 'dark' ? 'Dark' : tone === 'light' ? 'Light' : '';
    if (tone) card.dataset.boardTheme = tone; else delete card.dataset.boardTheme;
  };
  setTheme(spec.theme);

  let frameBox: HTMLElement | undefined, iframe: HTMLIFrameElement | undefined, loaded: Loaded | undefined;
  let wanted = false, request = 0, seenGeneration = -1, loadedOwnerKey: string | undefined;
  /** The refresh generation whose read found the board missing: scrolling back keeps the note until a new refresh. */
  let missingGeneration = -1;
  let resizeFrame: number | undefined;
  function scheduleResize(): void {
    resizeFrame ??= requestAnimationFrame(() => {
      resizeFrame = undefined;
      if (frameBox && iframe && loaded) fitFrame(stage, frameBox, iframe, loaded.width, loaded.height);
      syncCaptionToggle(parts);
    });
  }
  const resize = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(scheduleResize);

  let cancelOpen: (() => void) | undefined;
  const syncAction = () => {
    const missing = card.dataset.state === 'missing';
    const actionLabel = missing ? OPEN_TAB : OPEN_FULL;
    openLabel.textContent = actionLabel;
    openLabel.dataset.busyLabel = cancelOpen ? CANCEL : OPENING;
    const glyph = cancelOpen ? 'close' : missing ? 'panel' : 'expand';
    if (openIcon.dataset.icon !== glyph) { openIcon.dataset.icon = glyph; openIcon.replaceChildren(svg(glyph)); }
    open.setAttribute('aria-label', cancelOpen ? CANCEL : `${actionLabel}: ${label}`);
    open.title = cancelOpen ? CANCEL : card.dataset.opening ? OPENING : actionLabel;
  };
  const state = (next: CardState) => {
    card.dataset.state = next;
    const missing = next === 'missing';
    syncAction();
    card.setAttribute('aria-label', label);
    // Missing: the note (why the board is unavailable) is read with the card; the live preview never is.
    if (missing) stage.removeAttribute('aria-hidden'); else stage.setAttribute('aria-hidden', 'true');
    card.setAttribute('aria-describedby', describedBy(missing));
  };
  /** Removes every frame on the stage (a refresh can briefly hold two) and empties each document. */
  const dropFrames = () => {
    resize?.unobserve(stage);
    for (const frame of stage.querySelectorAll<HTMLElement>('.gu-board-frame')) {
      const doc = frame.querySelector('iframe');
      if (doc) doc.srcdoc = '';
      frame.remove();
    }
    frameBox = undefined; iframe = undefined; loaded = undefined; loadedOwnerKey = undefined; seenGeneration = -1;
    setTheme(undefined);
  };
  const fail = (error: unknown) => {
    const message = stripHiddenText(error instanceof Error ? error.message : String((error as { message?: unknown })?.message ?? error ?? ''));
    const gone = isBoardGone(message);
    // A deleted board never keeps showing its old preview behind the note, nor holds a live slot.
    dropFrames();
    stage.style.removeProperty('height');
    leave(api);
    widthPill.hidden = true;
    missingTitle.textContent = gone ? 'Board unavailable' : 'Preview unavailable';
    missingText.textContent = gone ? 'It may have been renamed or deleted.' : message.slice(0, 160) || 'This board could not be shown.';
    state('missing');
  };
  const release = () => {
    request++;
    dropFrames();
    if (api.disposed) {
      resize?.disconnect();
      if (resizeFrame !== undefined) cancelAnimationFrame(resizeFrame);
      resizeFrame = undefined;
    }
    if (card.dataset.state !== 'missing') state('idle');
  };
  /** Released by a reload while off screen: the frameless card also gives up its live slot at once. */
  const releaseOffscreen = () => { release(); leave(api); };
  /** No thread here can open Design for this card (another computer's or the cloud's thread, a shared channel, a
   *  place with no owner): it is a picture with a note, not a button that silently does nothing. */
  const setOwnerless = (on: boolean) => {
    if (on === (card.dataset.ownerless === 'true')) return;
    open.hidden = on;
    if (on) {
      card.dataset.ownerless = 'true';
    } else {
      delete card.dataset.ownerless;
      state(card.dataset.state as CardState);
    }
  };
  /** Puts a read's document on the stage: the new frame paints over the old one before it goes, so a refresh never
   *  flashes the skeleton. */
  const showResult = (result: Loaded) => {
    loaded = result;
    setTheme(result.theme ?? 'light');
    const nextFrame = el('div', 'gu-board-frame', { 'aria-hidden': 'true' });
    // Same scriptless sandbox and offline policy as Studio. Same-origin access lets the parent read the palette.
    const nextIframe = el('iframe', 'gu-board-iframe', { sandbox: 'allow-same-origin', referrerpolicy: 'no-referrer', tabindex: '-1', title: `${label} preview`, 'aria-hidden': 'true', 'data-preview-theme': result.theme ?? 'light' });
    nextIframe.srcdoc = result.html;
    nextFrame.append(nextIframe);
    const previous = frameBox;
    frameBox = nextFrame; iframe = nextIframe;
    stage.append(nextFrame);
    fitFrame(stage, nextFrame, nextIframe, result.width, result.height);
    // The new frame stays transparent over the skeleton (or the previous frame) until its document has painted, so
    // a dark --bg box never flashes before a light board. A frame that never fires load shows after the fallback.
    let shown = false;
    const show = () => {
      if (shown) return;
      shown = true;
      const old = previous?.querySelector('iframe'); if (old) old.srcdoc = ''; previous?.remove();
      if (frameBox !== nextFrame || api.disposed) return;
      nextFrame.dataset.loaded = 'true';
      state('ready');
    };
    nextIframe.addEventListener('load', () => {
      if (frameBox === nextFrame && !api.disposed && loaded) adoptLoadedFrame(stage, nextFrame, nextIframe, loaded, setTheme);
      show();
    }, { once: true });
    setTimeout(show, FRAME_SHOW_FALLBACK_MS);
    resize?.observe(stage);
    admit(api);
  };
  const load = () => {
    const mine = ++request;
    const owner = boardOwner(card);
    if ('error' in owner) { fail(new Error(owner.error)); setOwnerless(true); return; }
    setOwnerless(false);
    api.projectId = owner.context.projectId;
    const ownerKey = contextKey(owner.context);
    if (loadedOwnerKey && loadedOwnerKey !== ownerKey) { dropFrames(); state('loading'); }
    if (card.dataset.state !== 'ready') state('loading');
    seenGeneration = generation;
    loadBoard(spec, owner.context, api).then(result => {
      if (mine !== request || !card.isConnected || api.disposed) return;
      // The card moved to another thread's transcript (or lost its owner) while it read: that read is not its board.
      const now = boardOwner(card);
      if ('error' in now || contextKey(now.context) !== ownerKey) { load(); return; }
      if (loaded && loaded.checkoutId !== result.checkoutId) {
        dropFrames(); seenGeneration = generation; state('loading');
      }
      loadedOwnerKey = ownerKey;
      widthPill.textContent = `${Math.round(result.width)}px`; widthPill.hidden = false;
      // Nothing that reaches the frame changed (a design-changed event for another board, a canvas save of
      // another field): keep the frame as it is rather than reparse the document.
      if (frameBox?.isConnected && iframe && loaded?.fingerprint === result.fingerprint) {
        // A frame still waiting for its first paint turns ready when it shows, never before.
        result.theme = loaded.theme;
        result.height ??= loaded.height;
        loaded = result; if (frameBox.dataset.loaded === 'true') state('ready'); admit(api); return;
      }
      showResult(result);
    }, error => { if (mine === request && card.isConnected && !api.disposed) { fail(error); missingGeneration = generation; } });
  };
  const api: BoardCard = {
    element: card, spec, onScreen: false, disposed: false, attached: false, born: Date.now(), projectId: null,
    watchCaption: caption ? () => { resize?.observe(caption); scheduleResize(); } : undefined,
    visible(on: boolean) {
      api.onScreen = on;
      // Scrolled away: past the live budget this card (or an older one) goes back to its skeleton.
      if (!on) { deferred = deferred.filter(item => item !== api); trim(); promote(); return; }
      wanted = true;
      // Already known missing in this refresh generation: no second failing read, no loading flicker.
      if (card.dataset.state === 'missing' && missingGeneration === generation) return;
      if (!frameBox || seenGeneration !== generation) load();
      else admit(api);
    },
    reload() { if (wanted && api.onScreen) load(); else releaseOffscreen(); },
    release,
    opening(on: boolean, cancel?: () => void) {
      cancelOpen = on ? cancel : undefined;
      if (on) { card.dataset.opening = 'true'; card.setAttribute('aria-busy', 'true'); } else { delete card.dataset.opening; card.removeAttribute('aria-busy'); }
      syncAction();
    },
  };

  open.addEventListener('click', event => {
    event.stopPropagation();
    if (cancelOpen) cancelOpen(); else requestBoardOpen(card, spec, open, loaded, event);
  });
  open.addEventListener('keydown', event => {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    // A held key or IME commit must not re-activate the opener.
    if (isImeKey(event) || event.repeat) event.preventDefault();
  });
  card.addEventListener('click', event => {
    if (event.target instanceof Element && event.target.closest('.gu-board-caption-toggle, .gu-board-open')) return;
    requestBoardOpen(card, spec, open, loaded, event);
  });
  registry.set(card, api);
  // Watch once it is in a document, so the observer sees a real box.
  queueMicrotask(() => watch(api));
  return card;
}

/** A spec that failed validation: an honest note, never a fetch. It is drawn as the card a missing board shows ("Board
 *  unavailable" with the reason under it), not a bare error line, and is not a `.gu-board` (nothing opens it). */
export function renderBoardEmbedError(message: string): HTMLElement {
  const box = el('div', 'gu-board-invalid', { role: 'note' });
  const icon = el('span', 'gu-board-missing-icon', { 'aria-hidden': 'true' }); icon.append(svg('info'));
  const title = el('strong', 'gu-board-missing-title'); title.textContent = 'Board unavailable';
  const reason = el('span', 'gu-board-missing-text'); reason.textContent = stripHiddenText(message).slice(0, 160) || 'This board could not be shown.';
  box.append(icon, title, reason);
  return box;
}
