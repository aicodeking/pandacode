/// <reference types="vite/client" />
import type { FileDiff, FileDiffMetadata, FileDiffOptions, VirtualizedFileDiff, Virtualizer } from '@pierre/diffs';
import type { WorkerPoolManager } from '@pierre/diffs/worker';
// A real module URL, not a blob: the app CSP allows no blob: workers.
import DiffWorker from '@pierre/diffs/worker/worker.js?worker';
import { loomCompileHighlights } from './bridge';
import { createDiffHighlights, highlightPreview, retireDiffHighlights } from './diff-highlights';
import { forgetDiffPreload, likelyFileNames, patchKey, splitPatch, type PatchChunk } from './diff-prefetch';
import './diff-viewer.css';

export interface DiffViewerInput {
  patch: string;
  path?: string;
  binary?: boolean;
  truncated?: boolean;
  error?: string;
  layout?: 'unified' | 'split';
  /** Defaults on for virtualized patches where CSS Custom Highlight is available. */
  flatHighlights?: boolean;
  /**
   * The element that scrolls when the viewer itself does not (a list of inline diffs).
   * Its first element child must hold all of its content: large files are virtualized
   * against it, and the virtualizer watches that child for scroll-height changes.
   */
  scrollRoot?: HTMLElement;
  /** Constant CSS added to every diff's shadow root (never patch content). */
  shadowCSS?: string;
  /** Work on the diff's lines (line comments, review-comments-diff.ts): pierre's own line selection
   * (click, drag or Shift-click line numbers) is reported to it, and it renders line annotations, while
   * the layout is unified (the hooks read unified rows); Split shows the diff without them. */
  review?: DiffReviewHooks;
}

/** A line range as pierre's line selection reports it. */
export type DiffLineRange = { start: number; side?: 'deletions' | 'additions'; end: number; endSide?: 'deletions' | 'additions' };
/** A rendered hunk's line spans, as pierre gives them. */
export type DiffHunkSpan = { additionStart: number; additionCount: number; deletionStart: number; deletionCount: number };
/** A line annotation: rendered below `lineNumber` (0: above the first hunk), `metadata` keying its element. */
export type DiffAnnotation = { side: 'deletions' | 'additions'; lineNumber: number; metadata: string };
/** What a viewer offers the feature working on its lines. */
export type DiffReviewHost = {
  /** The viewer's root; the line numbers are in the shadow roots of its `diffs-container`s. */
  root: HTMLElement;
  /** Reapplies the annotations and CSS. */
  repaint(): void;
  /** Shows a line selection without reporting it back; null drops it. */
  show(range: DiffLineRange | null): void;
};
/** The hooks a feature working on a diff's lines gives the viewer. The viewer knows nothing else of it. */
export interface DiffReviewHooks {
  /** Annotations for one rendered hunk group. */
  annotations(hunks: readonly DiffHunkSpan[]): DiffAnnotation[];
  /** The element for an annotation's key; the same key returns the same element. */
  render(key: string): HTMLElement | undefined;
  /** Shadow-root CSS for the lines (never patch text). */
  css(): string;
  /** The user selected lines on the line numbers. */
  select(range: DiffLineRange | null): void;
  /** Connects a viewer before its first rows mount: `rendered` runs after pierre draws, `detach` on dispose. */
  attach(host: DiffReviewHost): { rendered(): void; detach(): void };
}

export interface DiffViewerController {
  /** Resolves after the first render or a safe fallback; never rejects. */
  ready: Promise<void>;
  /** Safe to call during the lazy import, and more than once. */
  dispose(): void;
}

// FileDiff's public, framework-free API: https://diffs.com/docs
// https://github.com/pierrecomputer/pierre/tree/main/packages/diffs
// Shiki (Oniguruma WASM) highlights in a one-worker pool: the main thread paints
// plain rows at once and swaps in highlighted ones when the worker answers, or paints
// highlighted rows at once when the pool already holds them (primed on hover, or a
// reopened file). The pool highlights whole files only, so long files are split into
// hunk groups (splitPatch) that parse, mount and highlight first-screen first. If the
// workers cannot start, everything renders on the main thread.
// The engine is costly to keep (each worker holds a JSC heap with Oniguruma WASM and its
// grammars), so it starts only for a real diff or code view (or intent to open one) and
// retires once none has been mounted for RETIRE_AFTER_MS; the next mount starts it again.
const MAX_PATCH_LENGTH = 2_000_000;
const MAX_PATCH_LINES = 40_000;
// Above this many patch lines, files render virtualized (only rows near the viewport).
const VIRTUALIZE_LINES = 500;
// Rows rendered beyond the viewport, and the batch they are added in. Pierre's defaults
// (1000 px, 50 lines) put more highlighted rows into each scroll frame than WebKit can
// lay out in 34 ms on a 30k-line diff.
const OVERSCROLL_PX = 400;
const RENDER_BATCH_LINES = 20;
const POOL_SIZE = 1;
// With no diff or code view mounted for this long, the workers are terminated and the main
// thread's highlighter disposed, giving back their memory.
export const RETIRE_AFTER_MS = 30_000;
// Grammars warmed ahead of a click: the languages of the first few files in the git status.
const MAX_WARM_LANGUAGES = 4;
// A file (hunk group) with more lines than this on one side skips Shiki: applying a
// highlighted result that large blocks the main thread (30k lines ≈ 250 ms, so 5k ≈ 40 ms).
// The flat renderer can still color the mounted window with LGP1.
const TOKENIZE_MAX_LINES = 5_000;
// Highlighted ASTs the pool keeps (per hunk group), so memory stays bounded.
const AST_CACHE_ENTRIES = 20;
// Hover priming highlights about one screen and a half.
const PRIME_LINES = 150;
// A virtualized diff primes at most this many hunk groups around the viewport (well
// under AST_CACHE_ENTRIES), nearest first, with at most POOL_SIZE in flight, so a
// newly visible group never waits behind a queue of offscreen ones.
const PRIME_WINDOW = 6;
// Offscreen priming waits until scrolling has paused this long, so no highlighted result
// lands mid-scroll; visible groups request their own highlighting as they render.
const SCROLL_SETTLE_MS = 120;
// Mounting yields to the next frame after this much work, so no task blocks for long.
const FIRST_SLICE_MS = 12;
const SLICE_MS = 8;
const THEMES = { dark: 'pierre-dark', light: 'pierre-light' } as const;
// The pool's options override each viewer's theme and line-diff options, so both use these.
const HIGHLIGHT = { theme: THEMES, lineDiffType: 'word-alt', maxLineDiffLength: 1_000, tokenizeMaxLineLength: 2_000 } as const;
const MAX_FILES = 40;
const RAW_PREVIEW_LENGTH = 100_000;
const RAW_PREVIEW_LINES = 1_200;
const SPLIT_MIN_WIDTH = 680;
const mountedViewers = new WeakMap<HTMLElement, DiffViewerController>();
// One Virtualizer per scroll root, shared by every viewer in it: each Virtualizer keeps
// its own scroll anchor and applies its own scroll fix, so several on one root would
// correct the same scrollTop for different anchors, and each would only notice its own
// content's size changes.
const sharedVirtualizers = new WeakMap<HTMLElement, { virtualizer: Virtualizer; users: number }>();
function acquireVirtualizer(lib: Diffs, root: HTMLElement): Virtualizer {
  let shared = sharedVirtualizers.get(root);
  if (!shared) {
    shared = { virtualizer: new lib.Virtualizer({ overscrollSize: OVERSCROLL_PX }), users: 0 };
    // Without a content container, pierre observes the root's first element child.
    shared.virtualizer.setup(root);
    sharedVirtualizers.set(root, shared);
  }
  shared.users++;
  return shared.virtualizer;
}
function releaseVirtualizer(root: HTMLElement): void {
  const shared = sharedVirtualizers.get(root);
  if (!shared || --shared.users > 0) return;
  shared.virtualizer.cleanUp();
  sharedVirtualizers.delete(root);
}

function element<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function themeType(): 'light' | 'dark' {
  return document.documentElement.dataset.theme === 'light' ? 'light' : 'dark';
}

function rawPreview(patch: string): { text: string; clipped: boolean } {
  const prefix = patch.slice(0, RAW_PREVIEW_LENGTH);
  let end = prefix.length;
  let lines = 0;
  for (let i = 0; i < prefix.length; i++) {
    if (prefix[i] === '\n' && ++lines === RAW_PREVIEW_LINES) { end = i; break; }
  }
  return { text: prefix.slice(0, end), clipped: end < patch.length };
}

function lineCount(patch: string): number {
  let lines = 1;
  for (let i = patch.indexOf('\n'); i !== -1; i = patch.indexOf('\n', i + 1)) lines++;
  return lines;
}

type Diffs = typeof import('@pierre/diffs');
type EngineName = 'worker-wasm' | 'main-wasm' | 'main-js';
interface Engine { lib: Diffs; pool?: WorkerPoolManager; terminatePool?: () => void; highlighter: 'shiki-wasm' | 'shiki-js'; name: EngineName }
let engine: Promise<Engine> | undefined;
// Set while a retired engine is being torn down: a new one starts after it, so the teardown
// never disposes the new engine's shared highlighter.
let retiring: Promise<void> | undefined;
// Bumped whenever an engine starts or retires, so a retired engine's warm-up stops.
let generation = 0;
// Mounted diff and code views (and mounts in progress) holding the engine.
let holders = 0;
let retireTimer: ReturnType<typeof setTimeout> | undefined;

function engineReady(): Promise<Engine> {
  if (!engine) {
    const life = ++generation;
    const started = (retiring ?? Promise.resolve()).then(() => startEngine(life));
    engine = started;
    // Started on intent alone (a hover) with nothing mounted: it still retires if no view follows.
    started.then(() => { if (engine === started && !holders) scheduleRetire(); }, () => { if (engine === started) engine = undefined; });
  }
  return engine;
}

/** Keeps the engine alive until the returned release runs (safe to call more than once). */
function holdEngine(): () => void {
  holders++;
  if (retireTimer !== undefined) { clearTimeout(retireTimer); retireTimer = undefined; }
  let held = true;
  return () => {
    if (!held) return;
    held = false;
    if (--holders === 0) scheduleRetire();
  };
}

function scheduleRetire(): void {
  if (retireTimer !== undefined) clearTimeout(retireTimer);
  retireTimer = setTimeout(retireEngine, RETIRE_AFTER_MS);
}

/** Terminates the worker pool and disposes the main-thread highlighter; the next mount starts a new engine. */
function retireEngine(): void {
  retireTimer = undefined;
  const current = engine;
  if (!current || holders) return;
  engine = undefined;
  generation++;
  retireDiffHighlights();
  forgetDiffPreload();
  const done = current.then(async ({ lib, terminatePool }) => {
    terminatePool?.();
    await lib.disposeHighlighter();
  }).catch(() => {});
  retiring = done;
  void done.then(() => { if (retiring === done) retiring = undefined; });
}

if (typeof window !== 'undefined') window.addEventListener('pandacode:memory-shed', () => {
  if (holders) return;
  if (retireTimer !== undefined) clearTimeout(retireTimer);
  retireEngine();
});

const highlightable = (file: FileDiffMetadata) => Math.max(file.additionLines.length, file.deletionLines.length) <= TOKENIZE_MAX_LINES;

function parseChunk(lib: Diffs, path: string, chunk: PatchChunk): FileDiffMetadata[] {
  return lib.parsePatchFiles(chunk.text, patchKey(path, chunk.text), true).flatMap(patch => patch.files);
}

const idle = () => new Promise<void>(resolve => typeof requestIdleCallback === 'function' ? requestIdleCallback(() => resolve(), { timeout: 1_000 }) : setTimeout(resolve, 30));
const poolBusy = (pool: WorkerPoolManager) => { const stats = pool.getStats(); return stats.busyWorkers > 0 || stats.queuedTasks > 0; };

// Code-like lines in no particular language: tokenizing them compiles the grammar's
// common rules (Oniguruma compiles each on first use), not just its entry point.
const WARM_HUNK = '@@ -1,2 +1,2 @@\n-import { a } from "b"; const c = { d: [1, \'e\', true], f: (g) => g?.h ?? null }; // i\n'
  + '-export function j(k: number): string { if (k > 2) return `l${k}`; } /* m */\n'
  + '+def n(o): return [p for p in o if p] # q\n+- r: s\n';

/**
 * Loads the grammars of the files in the current git status into the worker, one per idle
 * period while the pool has nothing visible to do, so the next click is likely highlighted
 * at once. Nothing else is warmed: any other language loads with the diff that needs it.
 */
async function warmLanguages(lib: Diffs, pool: WorkerPoolManager, life: number): Promise<void> {
  const warmed = new Set<string>(['text']);
  for (let first = true; warmed.size <= MAX_WARM_LANGUAGES; first = false) {
    // The first language warms at once (a click may be coming); the rest when idle.
    if (!first) await idle();
    if (life !== generation) return;
    if (!first && poolBusy(pool)) continue;
    const name = likelyFileNames().find(candidate => !warmed.has(lib.getFiletypeFromFileName(candidate)));
    if (!name) return;
    warmed.add(lib.getFiletypeFromFileName(name));
    try {
      const file = lib.parsePatchFiles(`diff --git a/${name} b/${name}\n--- a/${name}\n+++ b/${name}\n${WARM_HUNK}`, `warm:${name}`, true)[0].files[0];
      await pool.primeDiffHighlightCache(file);
      pool.evictDiffFromCache(file.cacheKey!);
    } catch { return; }
  }
}

async function startEngine(life: number): Promise<Engine> {
  // Spawn the workers first: their scripts load while the main thread imports the library.
  let spare: Worker[] = [];
  try { spare = Array.from({ length: POOL_SIZE }, () => new DiffWorker()); } catch { /* the pool reports it */ }
  const lib = await import('@pierre/diffs');
  const started = (result: Engine): Engine => {
    // One line per app run, so a WKWebView that refuses the worker is visible in logs.
    console.info(`PandaCode diff engine: ${result.name}`);
    return result;
  };
  // The main thread only builds plain rows (Shiki's `text`), so its shared highlighter
  // uses the JavaScript engine and skips compiling Oniguruma's WASM; it is a singleton,
  // so creating it first decides that. The workers tokenize with WASM.
  const mainReady = lib.preloadHighlighter({ themes: [THEMES.dark, THEMES.light], langs: ['text'], preferredHighlighter: 'shiki-js' });
  try {
    const { getOrCreateWorkerPoolSingleton, terminateWorkerPoolSingleton } = await import('@pierre/diffs/worker');
    await mainReady;
    const pool = getOrCreateWorkerPoolSingleton({
      poolOptions: { workerFactory: () => spare.pop() ?? new DiffWorker(), poolSize: POOL_SIZE, totalASTLRUCacheSize: AST_CACHE_ENTRIES },
      highlighterOptions: { ...HIGHLIGHT, preferredHighlighter: 'shiki-wasm' },
    });
    await pool.initialize();
    void warmLanguages(lib, pool, life);
    return started({ lib, pool, terminatePool: terminateWorkerPoolSingleton, highlighter: 'shiki-wasm', name: 'worker-wasm' });
  } catch {
    for (const worker of spare) worker.terminate();
    (await import('@pierre/diffs/worker').catch(() => undefined))?.terminateWorkerPoolSingleton();
    // Main-thread rendering with the JavaScript engine created above.
    await mainReady.catch(() => {});
    return started({ lib, highlighter: 'shiki-js', name: 'main-js' });
  }
}

/** Starts the renderer, worker pool and themes ahead of the first diff. Safe to call often. */
export function preloadDiffViewer(): Promise<unknown> {
  return engineReady();
}

export async function mountCodeFile(host: HTMLElement, path: string, contents: string, wrap: boolean): Promise<() => void> {
  const language = path.split('.').pop()!;
  const native = await highlightPreview(host, language, contents, loomCompileHighlights);
  if (native) return native;
  if (!host.isConnected) return () => {};
  const release = holdEngine();
  let loaded: Engine;
  try { loaded = await engineReady(); } catch (error) { release(); throw error; }
  const { lib, pool, highlighter } = loaded;
  if (!host.isConnected) { release(); return () => {}; }
  const options = () => ({ theme: THEMES, themeType: themeType(), preferredHighlighter: highlighter, disableFileHeader: true, overflow: wrap ? 'wrap' as const : 'scroll' as const, tokenizeMaxLineLength: 2000, unsafeCSS: ':host{--diffs-font-family:var(--mono);--diffs-font-size:var(--mono-size);--diffs-line-height:calc(var(--mono-size) * 1.6);--diffs-bg:var(--bg)}[data-gutter]{user-select:none}' });
  const file = new lib.File(options(), pool);
  host.replaceChildren();
  file.render({ file: { name: path, contents, cacheKey: patchKey(path, contents) }, containerWrapper: host });
  const observer = new MutationObserver(() => { file.setOptions(options()); file.rerender(); });
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme', 'data-vsix'] });
  return () => { observer.disconnect(); file.cleanUp(); release(); };
}

export type SelectedCode = { text: string; startLine: number; endLine: number; buffer: string };
export type CodeSelection = SelectedCode & { action: 'ask' | 'fix'; question: string };

export async function mountCodeEditor(host: HTMLElement, path: string, contents: string, stateKey: string, change: (content: string) => void, select: (selection: SelectedCode | undefined) => void) {
  const release = holdEngine();
  let loaded: [Engine, typeof import('@pierre/diffs/edit')];
  try { loaded = await Promise.all([engineReady(), import('@pierre/diffs/edit')]); } catch (error) { release(); throw error; }
  const [{ lib, pool, highlighter }, { Editor }] = loaded;
  if (!host.isConnected) { release(); return; }
  const options = () => ({ theme: THEMES, themeType: themeType(), preferredHighlighter: highlighter, disableFileHeader: true, tokenizeMaxLineLength: 2000, unsafeCSS: ':host{--diffs-font-family:var(--mono);--diffs-font-size:var(--mono-size);--diffs-line-height:calc(var(--mono-size) * 1.6);--diffs-bg:var(--ds-card-inner);--diffs-editor-cursor-fg:var(--text);--diffs-editor-selection-bg:var(--accent-tint);--diffs-editor-bracket-match-bg:var(--accent-tint);--diffs-editor-bracket-match-border:var(--accent)}[data-gutter]{user-select:none}' });
  const file = new lib.File({ ...options(), onEditComplete: event => { event.file.cacheKey = crypto.randomUUID(); return 'accept'; } }, pool);
  let selectionFrame = 0;
  const editor = new Editor('file', { ownsVerticalViewport: true, onChange: event => { change(event.file.contents); select(undefined); scheduleSelection(); } }, stateKey);
  host.replaceChildren();
  file.render({ file: { name: path, contents, cacheKey: patchKey(path, contents) }, containerWrapper: host });
  editor.edit(file);
  function captureSelection(clear = false): void {
    if (!host.contains(document.activeElement)) return;
    const range = editor.getViewState().selections?.at(-1), textDocument = editor.getEditState()?.document;
    const text = range && textDocument?.getText(range);
    const selection = range && text ? { text, startLine: range.start.line + 1, endLine: Math.max(range.start.line + 1, range.end.line + (range.end.character ? 1 : 0)), buffer: editor.getText() } : undefined;
    if (selection || clear) select(selection);
  }
  function scheduleSelection(): void {
    if (!selectionFrame) selectionFrame = requestAnimationFrame(() => { selectionFrame = 0; captureSelection(); });
  }
  function selectionEnded(): void { captureSelection(true); scheduleSelection(); }
  function selectionChanged(): void { if (host.contains(document.activeElement)) scheduleSelection(); }
  host.addEventListener('pointerup', selectionEnded);
  host.addEventListener('keyup', selectionEnded);
  document.addEventListener('selectionchange', selectionChanged);
  const observer = new MutationObserver(() => { file.setOptions({ ...file.options, ...options() }); file.rerender(); });
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme', 'data-vsix'] });
  return { focus: () => editor.focus(), dispose: () => { observer.disconnect(); cancelAnimationFrame(selectionFrame); host.removeEventListener('pointerup', selectionEnded); host.removeEventListener('keyup', selectionEnded); document.removeEventListener('selectionchange', selectionChanged); editor.cleanUp(); file.cleanUp(); release(); } };
}

/** Read-only, bounded diff rendering. Replacing a viewer cancels its old mount. */
export function mountDiffViewer(host: HTMLElement, input: DiffViewerInput): DiffViewerController {
  mountedViewers.get(host)?.dispose();
  let disposed = false;
  // `annotated`: pierre holds line annotations for it (see `annotations`).
  let renderers: { view: FileDiff<string>; header: boolean; file: FileDiffMetadata; annotated?: boolean }[] = [];
  const review = input.review;
  let reviewLink: ReturnType<DiffReviewHooks['attach']> | undefined;
  /** The review's annotations for a renderer, or undefined when it has none and pierre holds none:
   * pierre is never handed an empty list, which makes a virtualized diff's parked rows drift
   * (tests/diff-perf.spec.ts, "scroll the whole list"). */
  const annotations = (entry: { file: FileDiffMetadata; annotated?: boolean }) => {
    const list = reviewLink ? review!.annotations(entry.file.hunks) : [];
    const wanted = list.length || entry.annotated ? list : undefined;
    entry.annotated = list.length > 0;
    return wanted;
  };
  let pool: WorkerPoolManager | undefined;
  let rerenderFrame = 0, primeFrame = 0, settleTimer = 0, scrolling = false, viewHeight = 0;
  const priming = new Set<string>();
  let virtualizer: Virtualizer | undefined;
  let highlights: ReturnType<typeof createDiffHighlights>;
  let disposePreview: (() => void) | undefined;
  let width = 0;
  let highlighter: Engine['highlighter'] = 'shiki-wasm';
  let resizeObserver: ResizeObserver | undefined;
  let themeObserver: MutationObserver | undefined;
  let resizeFrame = 0;
  let mountFrame = 0;
  let requestedLayout = input.layout ?? 'unified';
  let layout: 'unified' | 'split' = 'unified';
  let wrap = false;
  let release = () => {};
  const listeners = new AbortController();

  const root = element('section', 'diff-viewer');
  root.setAttribute('aria-label', input.path ? `Changes to ${input.path}` : 'File changes');
  root.dataset.diffState = 'loading';
  const toolbar = element('div', 'diff-viewer-toolbar');
  const title = element('span', 'diff-viewer-title', input.path ?? 'Changes');
  title.title = input.path ?? 'Changes';
  const controls = element('div', 'diff-viewer-controls');
  const layouts = element('div', 'diff-viewer-layout');
  layouts.setAttribute('role', 'group');
  layouts.setAttribute('aria-label', 'Diff layout');
  const unified = element('button', 'diff-viewer-button', 'Unified');
  const split = element('button', 'diff-viewer-button', 'Split');
  const wrapping = element('button', 'diff-viewer-button diff-viewer-wrap', 'Wrap');
  for (const [button, label] of [[unified, 'Unified diff'], [split, 'Split diff'], [wrapping, 'Wrap lines']] as const) {
    button.type = 'button';
    button.setAttribute('aria-label', label);
    button.title = label;
    button.disabled = true;
  }
  layouts.append(unified, split);
  controls.append(layouts, wrapping);
  toolbar.append(title, controls);
  // Comments read unified rows: Split says where they are (and disables a saved diff's Add, review-send.ts).
  const splitNote = input.review && element('span', 'rc-split-note', 'Comments are hidden in Split. Switch to Unified to add or review them.');
  if (splitNote) { splitNote.hidden = true; controls.prepend(splitNote); }
  const status = element('p', 'diff-viewer-status', 'Loading diff…');
  status.setAttribute('role', 'status');
  status.setAttribute('aria-live', 'polite');
  const content = element('div', 'diff-viewer-content');
  content.tabIndex = 0;
  content.setAttribute('role', 'region');
  content.setAttribute('aria-label', 'Read-only diff');
  content.setAttribute('aria-busy', 'true');
  root.append(toolbar, status, content);
  host.replaceChildren(root);
  // The element that actually scrolls: this viewer's content, or an ancestor list.
  const scroller = input.scrollRoot ?? content;

  const options = (header: boolean): FileDiffOptions<string, undefined> => ({
    themeType: themeType(),
    preferredHighlighter: highlighter,
    diffStyle: layout,
    overflow: wrap ? 'wrap' : 'scroll',
    diffIndicators: 'classic',
    disableLineNumbers: false,
    disableFileHeader: !header,
    stickyHeader: false,
    // Patches contain only recorded context. Never fetch current files to fill
    // historical gaps, or offer expand buttons for lines we do not possess.
    hunkSeparators: 'metadata',
    ...HIGHLIGHT,
    tokenizeMaxLength: TOKENIZE_MAX_LINES,
    disableErrorHandling: true,
    // The content strip is each diff's one Tab stop; Chrome would also stop on the scroller inside the shadow root.
    onPostRender: (node, view, phase) => {
      node.shadowRoot?.querySelectorAll<HTMLElement>('[data-code]').forEach(code => { code.tabIndex = -1; });
      const file = view.fileDiff;
      highlights?.update(node, phase === 'unmount', file && !highlightable(file) ? file.name.split('.').pop() : undefined);
      reviewLink?.rendered();
    },
    enableLineSelection: Boolean(reviewLink),
    ...(review ? { onLineSelected: (range: DiffLineRange | null) => review.select(range), renderAnnotation: (annotation: { metadata: string }) => review.render(annotation.metadata) } : {}),
    // This CSS is constant apart from the review's line rules (line numbers only); no patch content is ever interpolated into it.
    // Pierre adds it to every container it creates, including hunk groups mounted later.
    unsafeCSS: ':host { --diffs-font-family: var(--mono); --diffs-font-size:var(--mono-size); }' + (input.shadowCSS ?? '') + (reviewLink ? review!.css() : ''),
  });

  // Distance in pixels from the viewport to a virtualized renderer (0 when visible).
  function distance(entry: { view: FileDiff<string> }, top: number, bottom: number): number {
    const view = entry.view as VirtualizedFileDiff<string>, start = view.top ?? 0, end = start + view.height;
    return start > bottom ? start - bottom : end < top ? top - end : 0;
  }

  /** Primes the hunk groups nearest the viewport; reruns as primes finish and on scroll. */
  function primeNearby(): void {
    primeFrame = 0;
    if (disposed || !pool || !virtualizer) return;
    // Cached positions only: no layout reads while the virtualizer is writing.
    const top = virtualizer.getScrollTop(), height = viewHeight || scroller.clientHeight, bottom = top + height;
    // While scrolling only visible groups prime; offscreen ones wait for the scroll to settle.
    if (!scrolling) keepFirstScreen(false);
    const reach = scrolling ? 0 : height;
    const near = renderers.map(entry => ({ entry, away: distance(entry, top, bottom) }))
      .filter(({ entry, away }) => away <= reach && highlightable(entry.file))
      .sort((a, b) => a.away - b.away).slice(0, PRIME_WINDOW);
    for (const { entry: { file } } of near) {
      if (priming.size >= POOL_SIZE) break;
      const key = file.cacheKey!;
      if (priming.has(key) || pool.getDiffResultCache(file)) continue;
      priming.add(key);
      void pool.primeDiffHighlightCache(file).then(() => highlights?.compact(pool?.getDiffResultCache(file)?.result))
        .catch(() => {}).finally(() => { priming.delete(key); schedulePrime(); });
    }
  }
  /** Keeps the first screen recent in the pool's LRU (re-highlighting it if it was evicted), so a reopen paints highlighted. */
  function keepFirstScreen(rehighlight: boolean): void {
    for (let i = 0, lines = 0; pool && i < renderers.length && lines < PRIME_LINES; lines += Math.max(renderers[i].file.additionLines.length, renderers[i++].file.deletionLines.length)) {
      const { file } = renderers[i];
      if (rehighlight && highlightable(file)) void pool.primeDiffHighlightCache(file).catch(() => {}); else pool.getDiffResultCache(file);
    }
  }
  function schedulePrime(): void {
    if (!disposed && pool && virtualizer && !primeFrame) primeFrame = requestAnimationFrame(primeNearby);
  }
  scroller.addEventListener('scroll', () => {
    if (!virtualizer) return;
    scrolling = true;
    clearTimeout(settleTimer);
    schedulePrime();
    settleTimer = window.setTimeout(() => { scrolling = false; schedulePrime(); }, SCROLL_SETTLE_MS);
  }, { passive: true, signal: listeners.signal });

  function cleanRenderers(): void {
    cancelAnimationFrame(mountFrame);
    cancelAnimationFrame(rerenderFrame);
    cancelAnimationFrame(primeFrame);
    clearTimeout(settleTimer);
    for (const { view } of renderers) view.cleanUp();
    highlights?.dispose();
    highlights = undefined;
    disposePreview?.();
    disposePreview = undefined;
    renderers = [];
    if (virtualizer) releaseVirtualizer(scroller);
    virtualizer = undefined;
  }

  function showFallback(message: string, showPatch = true): void {
    if (disposed) return;
    cleanRenderers();
    resizeObserver?.disconnect();
    themeObserver?.disconnect();
    reviewLink?.detach();
    reviewLink = undefined;
    content.replaceChildren();
    content.setAttribute('aria-busy', 'false');
    root.dataset.diffState = 'fallback';
    controls.hidden = true;
    status.hidden = false;
    status.textContent = message;
    if (showPatch && input.patch) {
      const preview = rawPreview(input.patch);
      const pre = element('pre', 'diff-viewer-raw', preview.text);
      pre.setAttribute('aria-label', 'Plain text patch');
      content.append(pre);
      if (input.flatHighlights !== false) void highlightPreview(pre, 'diff', preview.text, loomCompileHighlights).then(cleanup => {
        if (disposed || !content.contains(pre)) cleanup?.();
        else disposePreview = cleanup;
      });
      if (preview.clipped) content.append(element('p', 'diff-viewer-note', 'Preview shortened to keep the app responsive.'));
    }
  }

  function updateControls(): void {
    // The width comes from the ResizeObserver; measure here only before it has reported.
    if (!width) width = root.getBoundingClientRect().width;
    const narrow = width < SPLIT_MIN_WIDTH;
    layout = requestedLayout === 'split' && !narrow ? 'split' : 'unified';
    root.dataset.diffLayout = layout;
    unified.disabled = false;
    split.disabled = narrow;
    split.title = narrow ? 'Widen the panel to use a split diff' : 'Split diff';
    wrapping.disabled = false;
    unified.setAttribute('aria-pressed', String(layout === 'unified'));
    split.setAttribute('aria-pressed', String(layout === 'split'));
    wrapping.setAttribute('aria-pressed', String(wrap));
  }

  const reviewHost: DiffReviewHost = {
    root,
    repaint: () => { if (!disposed) rerender(); },
    show: range => { for (const { view } of renderers) view.setSelectedLines(range, { notify: false }); },
  };
  /** The review works on the lines only while the layout is unified: Split drops its selection, comments and keys. */
  function linkReview(): void {
    if (!review || disposed) return;
    if (splitNote) splitNote.hidden = layout === 'unified';
    if (layout === 'unified') reviewLink ??= review.attach(reviewHost);
    else if (reviewLink) { reviewLink.detach(); reviewLink = undefined; reviewHost.show(null); }
  }

  /** Applies the current options: visible renderers now, the rest in frame-sized slices. */
  function rerender(): void {
    if (disposed || !renderers.length) return;
    cancelAnimationFrame(rerenderFrame);
    const scrollTop = scroller.scrollTop;
    const failed = () => showFallback('Unable to format this diff. Showing the recorded patch.');
    const apply = (entry: (typeof renderers)[number]) => {
      entry.view.setOptions(options(entry.header));
      const list = annotations(entry);
      if (list) entry.view.setLineAnnotations(list);
      entry.view.rerender();
    };
    try {
      updateControls();
      linkReview();
      let order = renderers, now = renderers.length;
      if (virtualizer) {
        const bottom = scrollTop + scroller.clientHeight;
        const ranked = renderers.map(entry => ({ entry, away: distance(entry, scrollTop, bottom) })).sort((a, b) => a.away - b.away);
        order = ranked.map(({ entry }) => entry);
        now = Math.max(1, ranked.filter(({ away }) => !away).length);
      }
      order.slice(0, now).forEach(apply);
      scroller.scrollTop = scrollTop;
      let next = now;
      const slice = () => {
        rerenderFrame = 0;
        if (disposed) return;
        try {
          const start = performance.now();
          while (next < order.length && performance.now() - start < SLICE_MS) apply(order[next++]);
          if (next < order.length) rerenderFrame = requestAnimationFrame(slice);
        } catch { failed(); }
      };
      if (next < order.length) rerenderFrame = requestAnimationFrame(slice);
    } catch {
      failed();
    }
  }

  unified.addEventListener('click', () => { requestedLayout = 'unified'; rerender(); }, { signal: listeners.signal });
  split.addEventListener('click', () => { requestedLayout = 'split'; rerender(); }, { signal: listeners.signal });
  wrapping.addEventListener('click', () => { wrap = !wrap; rerender(); }, { signal: listeners.signal });
  layouts.addEventListener('keydown', event => {
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key) || split.disabled) return;
    event.preventDefault();
    const button = event.key === 'ArrowLeft' || event.key === 'Home' ? unified : split;
    button.focus();
    button.click();
  }, { signal: listeners.signal });

  async function initialize(): Promise<void> {
    if (input.error) { showFallback(input.error); return; }
    if (input.binary || /^(?:GIT binary patch|Binary files .+ differ)$/m.test(input.patch)) {
      showFallback('Binary file changed. A text diff is not available.', false); return;
    }
    if (!input.patch.trim()) { showFallback('No text changes to display.', false); return; }
    const lines = input.patch.length > MAX_PATCH_LENGTH ? Infinity : lineCount(input.patch);
    if (lines > MAX_PATCH_LINES) {
      showFallback('Large diff — showing a limited plain text preview.'); return;
    }
    const chunks = splitPatch(input.patch);
    const sections = chunks.filter(chunk => !chunk.continued).length;
    if (sections > MAX_FILES) { showFallback('Large diff — showing a limited plain text preview.'); return; }
    const fail = () => showFallback(input.truncated
      ? 'This patch was shortened when recorded. Showing the available plain text patch.'
      : 'Unable to format this diff. Showing the recorded patch.');
    try {
      release = holdEngine();
      const loaded = await engineReady();
      if (disposed) return;
      const { lib } = loaded;
      if (input.flatHighlights ?? lines > VIRTUALIZE_LINES) highlights = createDiffHighlights(lib, loomCompileHighlights);
      const renderer = highlights ?? lib;
      pool = loaded.pool;
      highlighter = loaded.highlighter;
      root.dataset.diffEngine = loaded.name;
      if (!pool) {
        // Main thread: load the languages in this patch before the first render.
        const names = chunks.flatMap(chunk => chunk.continued ? [] : parseChunk(lib, '', chunk).map(file => file.name));
        await lib.preloadHighlighter({
          themes: [THEMES.dark, THEMES.light],
          langs: [...new Set(names.map(name => lib.getFiletypeFromFileName(name)))],
          preferredHighlighter: highlighter,
        });
        if (disposed) return;
      }
      updateControls();
      let list: HTMLElement = content;
      let rowSize: HTMLElement | undefined;
      let observedRowHeight = 0;
      const metrics = { ...lib.DEFAULT_VIRTUAL_FILE_METRICS, hunkLineCount: RENDER_BATCH_LINES };
      const applyRowHeight = (height: number) => {
        metrics.lineHeight = height;
        // Use the same layout-rounded length for the rows, spacer heights, and Pierre's estimates.
        root.style.setProperty('--diff-row-pitch', `${height}px`);
      };
      if (lines > VIRTUALIZE_LINES) {
        list = element('div', 'diff-viewer-list');
        content.append(list);
        rowSize = element('div', 'diff-viewer-row-size');
        list.append(rowSize);
        applyRowHeight(parseFloat(getComputedStyle(rowSize).height) || metrics.lineHeight);
        virtualizer = acquireVirtualizer(lib, scroller);
      }
      // Every chunk gets a frame now, sized from its line count until it mounts, so the
      // scroll height is estimated from the first frame without measuring each chunk.
      const frames = chunks.map(chunk => {
        const frame = element('div', chunk.continued ? 'diff-viewer-file diff-viewer-continued' : 'diff-viewer-file');
        if (chunks.length > 1) frame.style.minHeight = `calc(${chunk.lines} * var(--diff-row-pitch))`;
        list.append(frame);
        return frame;
      });
      const mounted: FileDiffMetadata[] = [];
      let next = 0;
      const mountChunk = (): void => {
        const chunk = chunks[next], frame = frames[next++];
        const files = parseChunk(lib, input.path ?? '', chunk);
        frame.style.minHeight = '';
        let target = frame;
        files.forEach((file, index) => {
          if (index) { const extra = element('div', 'diff-viewer-file'); target.after(extra); target = extra; }
          target.setAttribute('aria-label', file.name);
          const header = !chunk.continued && (sections > 1 || files.length > 1);
          // Packed rows must never be reused by a span renderer or the editor.
          if (highlights && file.cacheKey) file.cacheKey = 'flat:' + file.cacheKey;
          const view = virtualizer ? new renderer.VirtualizedFileDiff<string>(options(header), virtualizer, metrics, pool) : new renderer.FileDiff<string>(options(header), pool);
          const entry = { view, header, file };
          renderers.push(entry);
          mounted.push(file);
          view.render({ fileDiff: file, containerWrapper: target, lineAnnotations: annotations(entry) });
          if (!file.hunks.length) {
            const message = file.type === 'rename-pure'
              ? `Renamed ${file.prevName ?? 'file'} to ${file.name}. Contents unchanged.`
              : file.mode !== file.prevMode && file.prevMode
                ? `File mode changed from ${file.prevMode} to ${file.mode ?? 'unknown'}.`
                : 'File metadata changed. No line changes.';
            target.append(element('p', 'diff-viewer-note', message));
          }
        });
      };
      const finish = (): void => {
        content.setAttribute('aria-busy', 'false');
        if (!mounted.length) { showFallback('No line changes in this patch.'); return; }
        schedulePrime();
      };
      // Mount (and parse) the first screen now and the rest in frame-sized slices.
      const pump = (budget: number): void => {
        const start = performance.now();
        do mountChunk(); while (next < chunks.length && performance.now() - start < budget);
        if (next < chunks.length) {
          mountFrame = requestAnimationFrame(() => {
            if (disposed) return;
            try { pump(SLICE_MS); } catch { fail(); }
          });
        } else finish();
      };
      // Attached before the first rows mount, so they render the annotations as they are now.
      linkReview();
      pump(FIRST_SLICE_MS);
      if (root.dataset.diffState === 'fallback') return;
      schedulePrime();
      root.dataset.diffState = 'ready';
      status.hidden = !input.truncated;
      status.textContent = input.truncated ? 'This patch was shortened when recorded. Only available changes are shown.' : '';
      themeObserver = new MutationObserver(() => {
        if (!disposed) for (const { view } of renderers) view.setThemeType(themeType());
      });
      themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
      resizeObserver = new ResizeObserver(entries => {
        for (const entry of entries) {
          if (entry.target === rowSize) { observedRowHeight = entry.contentRect.height; continue; }
          if (entry.target === scroller) { viewHeight = entry.contentRect.height; continue; }
          width = entry.borderBoxSize?.[0]?.inlineSize ?? entry.contentRect.width;
        }
        if (disposed || resizeFrame) return;
        resizeFrame = requestAnimationFrame(() => {
          resizeFrame = 0;
          if (disposed) return;
          if (observedRowHeight > 0 && observedRowHeight !== metrics.lineHeight) {
            applyRowHeight(observedRowHeight);
            for (const { view, file } of renderers) {
              if (!(view instanceof lib.VirtualizedFileDiff)) continue;
              // Recompute even offscreen: setMetrics alone leaves an existing placeholder at its old height.
              view.updateCodeViewLayout(file, view.top ?? 0, {
                metrics,
                resetFileLayoutCache: false,
                resetDiffLayoutCache: true,
                includeEstimatedDiffHeights: true,
              });
              view.rerender();
            }
          }
          const previousLayout = layout;
          updateControls();
          if (layout !== previousLayout) rerender();
        });
      });
      resizeObserver.observe(root);
      resizeObserver.observe(scroller);
      if (rowSize) resizeObserver.observe(rowSize);
    } catch {
      fail();
    }
  }

  const controller: DiffViewerController = {
    ready: initialize(),
    dispose() {
      if (disposed) return;
      disposed = true;
      listeners.abort();
      reviewLink?.detach();
      resizeObserver?.disconnect();
      themeObserver?.disconnect();
      cancelAnimationFrame(resizeFrame);
      if (virtualizer) keepFirstScreen(true);
      cleanRenderers();
      release();
      root.remove();
      if (mountedViewers.get(host) === controller) mountedViewers.delete(host);
    },
  };
  mountedViewers.set(host, controller);
  return controller;
}
