// Warm paths for the full diff viewer: the viewer module, its worker pool and
// themes start only on real intent (preloadDiffsWhenWanted: a diff target hovered or focused, or
// preloadDiffsAfterPaint when a diff or code view is about to mount), never on a timer or because a
// panel is visible: the engine (worker JSC heap, Shiki WASM, grammars) costs hundreds of MB in
// WebContent. diff-viewer retires it again once no diff or code view has been mounted for a while,
// and forgets this preload so the next intent starts it afresh. The patch splitting here is shared
// with mounting, so every viewer derives the same pool cache keys.

let preloaded: Promise<unknown> | undefined;
/** Imports the diff viewer and starts @pierre/diffs, its worker pool and themes, once per engine life. */
export function preloadDiffs(): Promise<unknown> {
  preloaded ??= import('./diff-viewer').then(viewer => viewer.preloadDiffViewer()).catch(() => { preloaded = undefined; });
  return preloaded;
}
/** Called by diff-viewer when it retires the engine: the next intent or mount starts a new one. */
export function forgetDiffPreload(): void { preloaded = undefined; }

// Invalidate intent even if the governor import is still in flight.
let afterPaint: object | undefined;
let thread: string | null = null;
let governor: typeof import('./loom-governor') | undefined;
let predictor: import('./loom-governor').ThreadPredictor | undefined;
let delay = 0;
/** The real thread is known before the lazy sky mounts. Its first setThread
 * must not cancel a hover that began on this very thread during boot. */
export function noteDiffThread(id: string | null): void {
  if (id === thread) return;
  const from = thread;
  delay = 0;
  if (from && id) void import('./loom-governor').then(module => {
    predictor ??= new module.ThreadPredictor();
    // Give repeat destinations first chance after paint. A new route waits
    // one extra frame for input before starting speculative work.
    if (thread === id) delay = predictor.predict(from, [id]) ? 0 : 16;
    predictor.recordTransition(from, id);
  }).catch(() => {});
  thread = id;
  afterPaint = undefined;
  governor?.setLoomThread(id);
}

async function loadViewer(): Promise<() => void> {
  const viewer = await import('./diff-viewer');
  return () => {
    preloaded = viewer.preloadDiffViewer().catch(() => { preloaded = undefined; });
  };
}

/** Speculate only after paint. The import itself can't be aborted, so recheck
 * the same frontier and input budget before starting the expensive worker pool. */
export function preloadDiffsAfterPaint(): void {
  if (preloaded || afterPaint) return;
  const intent = afterPaint = {};
  requestAnimationFrame(() => setTimeout(() => {
    if (intent !== afterPaint) return;
    void import('./loom-governor').then(module => {
      if (intent !== afterPaint) return;
      afterPaint = undefined;
      governor = module;
      governor.setLoomThread(thread);
      governor.scheduleDiffPrefetch(() => !!preloaded, loadViewer);
    }).catch(() => {
      if (intent === afterPaint) afterPaint = undefined;
    });
  }, delay));
}

/** Pointing at or focusing one of these is a full diff viewer about to open: a turn's change rows, Open diff, a review's
 * files. The Changes tab and its files are not here: that panel draws light rows without the engine (changes-rows.ts). */
export const DIFF_INTENT = '.turn-changes, [data-action="open-turn-diff"], .change-review-files';
let watching: Pick<Document, 'addEventListener'> | undefined;

/**
 * Starts the engine only when a diff is likely: something matching DIFF_INTENT is hovered or
 * focused (keyboard focus counts). The listeners stay for the app's life, so intent after the engine
 * retired starts it again. There is no idle preload: a diff opened without any intent still renders,
 * since mounting starts the engine itself.
 */
export function preloadDiffsWhenWanted(doc: Pick<Document, 'addEventListener'> = document): void {
  if (watching === doc) return;
  watching = doc;
  const near = (event: Event) => {
    if (preloaded || afterPaint) return;
    if ((event.target as Element | null)?.closest?.(DIFF_INTENT)) preloadDiffsAfterPaint();
  };
  doc.addEventListener('pointerover', near, { passive: true });
  doc.addEventListener('focusin', near);
}

let changedNames: string[] = [];
/** File names in the current git status, so the pool warms their grammars first. */
export function noteChangedPaths(paths: string[]): void {
  changedNames = paths.slice(0, 50).map(path => path.slice(path.lastIndexOf('/') + 1));
}
export function likelyFileNames(): string[] { return changedNames; }

/** cyrb53 (53 bits) plus the length: a reopened, unchanged patch reuses its highlighted rows. */
export function patchKey(path: string, text: string): string {
  let h1 = 0xdeadbeef, h2 = 0x41c6ce57;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ c, 2654435761);
    h2 = Math.imul(h2 ^ c, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return `${path}:${text.length}:${(4294967296 * (2097151 & h2) + (h1 >>> 0)).toString(36)}`;
}

export interface PatchChunk { text: string; lines: number; continued: boolean }
// Files longer than SPLIT_FROM lines become groups of whole hunks: a short first group
// so the first screen is highlighted (and parsed) first, then larger ones.
const SPLIT_FROM = 300;
const FIRST_CHUNK_LINES = 60;
const CHUNK_LINES = 500;

/**
 * Splits a patch at `diff --git` sections and, inside long sections, between hunks.
 * A continued chunk repeats its section's header so it parses on its own. Joining the
 * chunks' bodies gives back the patch; patches without hunks stay whole.
 */
export function splitPatch(patch: string): PatchChunk[] {
  const files: number[] = [], hunks: { at: number; line: number }[] = [];
  const lineAt = new Map<number, number>();
  let line = 0;
  for (let i = 0; ; line++) {
    if (patch.startsWith('diff --git ', i)) { files.push(i); lineAt.set(i, line); } else if (patch.startsWith('@@ ', i)) hunks.push({ at: i, line });
    const next = patch.indexOf('\n', i);
    if (next === -1 || next + 1 >= patch.length) { line++; break; }
    i = next + 1;
  }
  if (!files.length) { files.push(0); lineAt.set(0, 0); }
  const chunks: PatchChunk[] = [];
  let h = 0;
  files.forEach((headerAt, index) => {
    // Text before the first section (a commit message, say) stays with it, outside the repeated header.
    const start = index ? headerAt : 0;
    const end = files[index + 1] ?? patch.length, endLine = files[index + 1] !== undefined ? lineAt.get(end)! : line;
    const startLine = index ? lineAt.get(start)! : 0;
    const own: { at: number; line: number }[] = [];
    while (h < hunks.length && hunks[h].at < end) own.push(hunks[h++]);
    if (endLine - startLine <= SPLIT_FROM || own.length < 2 || !patch.startsWith('diff --git ', headerAt)) { chunks.push({ text: patch.slice(start, end), lines: endLine - startLine, continued: false }); return; }
    const header = patch.slice(headerAt, own[0].at);
    let groupAt = start, groupLine = startLine, target = FIRST_CHUNK_LINES;
    for (let k = 1; k <= own.length; k++) {
      const next = own[k] ?? { at: end, line: endLine };
      if (k < own.length && next.line - groupLine < target) continue;
      const continued = groupAt !== start;
      chunks.push({ text: (continued ? header : '') + patch.slice(groupAt, next.at), lines: next.line - groupLine, continued });
      groupAt = next.at; groupLine = next.line; target = CHUNK_LINES;
    }
  });
  return chunks;
}
