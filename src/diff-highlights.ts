import type { FileDiffOptions, ThemedDiffResult } from '@pierre/diffs';
import { decodeLgpFrame, type PackedHighlights } from './render-segment.ts';

type Content = ThemedDiffResult['code']['additionLines'][number];
type Line = { runs: PackedHighlights; line: number };
const MAX_RANGES = 8192;
// Light rows split that between their syntax colors and changed words, so neither can crowd out the other.
const MAX_WORD_RANGES = MAX_RANGES / 2;
const MAX_IN_FLIGHT = 2;

// The first 12 IDs are the native LGP1 palette. Shiki's paired theme colors
// follow, deduplicated across all the engine's hunks and shadow roots.
const palette = [
  '--text', '--ds-tone-team', '--ds-success', '--ds-info', '--muted', '--accent-ink',
  '--ds-tone-edit', '--ds-tone-plan', '--ds-warn', '--ds-success', '--ds-danger', '--ds-info',
];
const name = (index: number) => 'pandacode-diff-' + index;
const colors = new Map<string, number>();
let sheet: CSSStyleSheet | undefined;
let previewSheet: CSSStyleSheet | undefined;
let previews = 0;

function nativeRules(styles: CSSStyleSheet, selector: string): void {
  palette.forEach((token, id) => {
    const at = styles.insertRule('[data-line]::highlight(pandacode-diff-token) {}');
    const rule = styles.cssRules[at] as CSSStyleRule;
    rule.selectorText = selector + '::highlight(' + name(id) + ')';
    rule.style.color = 'var(' + token + ')';
  });
}

function tokenColor(style: string, emphasis: boolean): number {
  if (!style && !emphasis) return 0;
  const key = style + (emphasis ? '!' : '');
  const known = colors.get(key);
  if (known !== undefined) return known;
  const index = palette.length + colors.size;
  if (index >= 256) return 0;
  // Only the hex values of the two known Shiki properties may reach CSSOM.
  const light = /--diffs-token-light:(#[a-f\d]{6}(?:[a-f\d]{2})?)(?:;|$)/i.exec(style)?.[1];
  const dark = /--diffs-token-dark:(#[a-f\d]{6}(?:[a-f\d]{2})?)(?:;|$)/i.exec(style)?.[1];
  const color = light && dark ? 'light-dark(' + light + ',' + dark + ')' : 'var(--diffs-fg)';
  const at = sheet!.insertRule('[data-line]::highlight(pandacode-diff-token) {}');
  const rule = sheet!.cssRules[at] as CSSStyleRule;
  rule.selectorText = '[data-line]::highlight(' + name(index) + ')';
  rule.style.color = color;
  if (emphasis) rule.style.backgroundColor = 'var(--diffs-word-emphasis)';
  colors.set(key, index);
  return index;
}

// Only the read-only flat renderer uses this cache key space. A line keeps
// its original properties (gutter, numbering, selection) and one text child.
// Packed metadata lives exactly as long as its cached or mounted lines.
const packed = new WeakMap<Content[], Line>();
const compacted = new WeakSet<ThemedDiffResult>();
function pack(rows: Content[]): void {
  const ends: number[] = [], ids: number[] = [], offsets = [0];
  const children: Content[][] = [];
  let text = '';
  function visit(node: Content, style = '', emphasis = false): void {
    if (node.type === 'element') {
      const token = node.properties.style;
      for (const child of node.children) visit(child, typeof token === 'string' ? token : style,
        emphasis || node.properties['data-diff-span'] != null);
    } else if (node.type === 'text' && node.value) {
      text += node.value;
      const id = tokenColor(style, emphasis);
      if (ids.length > offsets[offsets.length - 1] && ids[ids.length - 1] === id) ends[ends.length - 1] = text.length;
      else { ids.push(id); ends.push(text.length); }
    }
  }
  for (const row of rows) {
    if (row?.type !== 'element' || row.properties['data-line'] == null || packed.has(row.children)) continue;
    text = '';
    for (const node of row.children) visit(node);
    row.children.length = 1;
    row.children[0] = { type: 'text', value: text || '\n' };
    children.push(row.children);
    offsets.push(ends.length);
  }
  if (!children.length) return;
  const runs = { lineOffsets: Uint32Array.from(offsets), runEnds: Uint32Array.from(ends), palette: Uint8Array.from(ids) };
  children.forEach((key, line) => packed.set(key, { runs, line }));
}

const registered = new Map<number, Highlight>();
export function retireDiffHighlights(): void {
  for (const [id, group] of registered) {
    // Native previews do not hold the Shiki engine open.
    if (previews && id < palette.length) continue;
    if (CSS.highlights.get(name(id)) === group) CSS.highlights.delete(name(id));
    registered.delete(id);
  }
  colors.clear();
  sheet = undefined;
}

type Paint = { ranges: Map<Range, number>; next: number };
/** Resume at the first unpainted run when the viewer frees more slots. */
export function paintLine(text: Text, runs: PackedHighlights, line: number, budget: number,
  paint: Paint = { ranges: new Map(), next: runs.lineOffsets[line] }): Map<Range, number> {
  const { ranges } = paint;
  let from = paint.next === runs.lineOffsets[line] ? 0 : runs.runEnds[paint.next - 1];
  while (paint.next < runs.lineOffsets[line + 1] && budget > 0) {
    const i = paint.next++;
    // The DOM may omit the trailing LF present in an LGP frame.
    const to = Math.min(runs.runEnds[i], text.length), id = runs.palette[i];
    if (id && to > from) {
      let group = registered.get(id);
      if (!group) {
        group = new Highlight();
        registered.set(id, group);
        CSS.highlights.set(name(id), group);
      }
      const range = new Range();
      range.setStart(text, from);
      range.setEnd(text, to);
      group.add(range);
      ranges.set(range, id);
      budget--;
    }
    from = to;
  }
  return ranges;
}

export function removeRanges(ranges: Map<Range, number>): void {
  for (const [range, id] of ranges) {
    const group = registered.get(id);
    if (!group || !group.delete(range) || group.size) continue;
    if (CSS.highlights.get(name(id)) === group) CSS.highlights.delete(name(id));
    registered.delete(id);
  }
}

function supported(): boolean {
  return typeof CSS !== 'undefined' && !!CSS.highlights && typeof Highlight === 'function' &&
    typeof Range === 'function' && typeof IntersectionObserver === 'function' && typeof CSSStyleSheet === 'function';
}

/** One observer and range budget per viewer, including split columns and all
 * hunk groups. The viewport observer also clips to nested scroll containers. */
function createPainter(maxRanges = MAX_RANGES) {
  const lines = new Map<Element, Line>();
  const active = new Map<Element, Paint>();
  const waiting = new Set<Element>();
  let count = 0;
  function hide(row: Element): void {
    waiting.delete(row);
    const paint = active.get(row);
    if (!paint) return;
    active.delete(row);
    count -= paint.ranges.size;
    removeRanges(paint.ranges);
  }
  function backfill(): void {
    for (const row of waiting) {
      if (count >= maxRanges) break;
      if (!(row.firstChild instanceof Text)) continue;
      const { runs, line } = lines.get(row)!;
      const paint = active.get(row) ?? { ranges: new Map(), next: runs.lineOffsets[line] };
      const before = paint.ranges.size;
      paintLine(row.firstChild, runs, line, maxRanges - count, paint);
      active.set(row, paint);
      count += paint.ranges.size - before;
      if (paint.next === runs.lineOffsets[line + 1]) waiting.delete(row);
    }
  }
  const observer = new IntersectionObserver(entries => {
    for (const { target, isIntersecting } of entries) {
      if (isIntersecting && lines.has(target)) waiting.add(target);
      else hide(target);
    }
    backfill();
  });
  function observe(row: Element, info: Line): void {
    if (!lines.has(row)) observer.observe(row);
    else if (active.has(row)) { hide(row); waiting.add(row); }
    lines.set(row, info);
  }
  function forget(row: Element): void {
    observer.unobserve(row);
    lines.delete(row);
    hide(row);
  }
  function dispose(): void {
    observer.disconnect();
    waiting.clear();
    for (const row of active.keys()) hide(row);
    lines.clear();
  }
  return { lines, observe, forget, backfill, dispose };
}

type Compile = typeof import('./bridge').loomCompileHighlights;
async function nativeRuns(compile: Compile, language: string, source: string): Promise<PackedHighlights | undefined> {
  try {
    const bytes = await compile(language, source);
    if (!bytes) return;
    const { text, lineOffsets, runEnds, palette } = decodeLgpFrame(bytes);
    // Never apply columns calculated for different text or retain the echoed source.
    if (text === source && palette.some(id => id !== 0)) return { lineOffsets, runEnds, palette };
  } catch { /* Unsupported language, older host or invalid frame: keep the original rows. */ }
}

function installPreviewSheet(): void {
  if (previewSheet) return;
  const styles = new CSSStyleSheet();
  nativeRules(styles, ':is(.diff-viewer-raw span,.code-preview .code-line code,.cr-code)');
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, styles];
  previewSheet = styles;
}

/** Colors and changed-word marks for the Changes panel's light rows (one text node each), or undefined where the engine
 * has no CSS Custom Highlight API. */
export function createRowHighlights(compile: Compile) {
  if (!supported() || !('adoptedStyleSheets' in document)) return;
  try { installPreviewSheet(); } catch { return; }
  const painter = createPainter(MAX_RANGES - MAX_WORD_RANGES);
  let marked = 0;
  const marks = new Map<Element, { group: string; ranges: Range[] }>();
  let disposed = false;
  previews++;
  function unmark(row: Element): void {
    const mark = marks.get(row);
    if (!mark) return;
    marks.delete(row);
    marked -= mark.ranges.length;
    const group = CSS.highlights.get(mark.group);
    for (const range of mark.ranges) group?.delete(range);
    if (group && !group.size) CSS.highlights.delete(mark.group);
  }
  return {
    compile: (language: string, source: string) => nativeRuns(compile, language, source),
    paint(row: Element, runs: PackedHighlights, line: number): void {
      if (!disposed) painter.observe(row, { runs, line });
    },
    /** Marks a line's changed words, all or none: past the budget it stays plain. The rules for these two highlight names
     *  are in changes-rows.css. */
    mark(row: Element, side: 'add' | 'del', spans: readonly (readonly [number, number])[]): void {
      const text = row.firstChild;
      if (disposed || !spans.length || marked + spans.length > MAX_WORD_RANGES || !(text instanceof Text)) return;
      const group = `pandacode-diff-word-${side}`;
      if (!CSS.highlights.has(group)) CSS.highlights.set(group, new Highlight());
      const highlight = CSS.highlights.get(group)!;
      const ranges = spans.map(([from, to]) => {
        const range = new Range();
        range.setStart(text, from);
        range.setEnd(text, to);
        highlight.add(range);
        return range;
      });
      marks.set(row, { group, ranges });
      marked += ranges.length;
    },
    forget(row: Element): void { painter.forget(row); unmark(row); },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      previews--;
      painter.dispose();
      for (const row of [...marks.keys()]) unmark(row);
    },
  };
}
export type RowHighlights = NonNullable<ReturnType<typeof createRowHighlights>>;

/** Document previews already have one code node per line. A bounded raw patch
 * starts as one text node and only needs line wrappers after a successful IPC. */
export async function highlightPreview(host: HTMLElement, language: string, source: string, compile: Compile) {
  if (!supported() || !('adoptedStyleSheets' in document)) return;
  const runs = await nativeRuns(compile, language, source);
  if (!runs || !host.isConnected) return;
  const painter = createPainter();
  try {
    installPreviewSheet();
    if (host.localName === 'pre') {
      const fragment = document.createDocumentFragment();
      for (const line of source.split(/(?<=\n)/)) {
        const row = document.createElement('span');
        row.textContent = line;
        fragment.appendChild(row);
      }
      host.replaceChildren(fragment);
    }
    const rows = host.querySelectorAll(host.localName === 'pre' ? 'span' : '.code-line code');
    rows.forEach((row, line) => painter.observe(row, { runs, line }));
    previews++;
    let disposed = false;
    return () => {
      if (disposed) return;
      disposed = true;
      previews--;
      painter.dispose();
    };
  } catch { painter.dispose(); return; }
}

export function createDiffHighlights(lib: typeof import('@pierre/diffs'), compile?: Compile) {
  if (!supported() || typeof ShadowRoot === 'undefined' || !('adoptedStyleSheets' in ShadowRoot.prototype)) return;
  if (!sheet) {
    try {
      const styles = new CSSStyleSheet();
      styles.replaceSync(`
        [data-line-type="change-addition"] { --diffs-word-emphasis: var(--diffs-bg-addition-emphasis); }
        [data-line-type="change-deletion"] { --diffs-word-emphasis: var(--diffs-bg-deletion-emphasis); }
      `);
      nativeRules(styles, '[data-line]');
      sheet = styles;
    } catch { return; }
  }
  const observed = new Map<HTMLElement, Set<Element>>();
  const painter = createPainter();

  // Each mounted file can have one waiting batch per side. Build its source
  // at dispatch so unmounted rows never cross IPC. In-flight line numbers
  // stay fixed even as rows disappear from the middle of the window.
  type Batch = { language: string; rows: Map<Element, number> };
  const queued = new Map<HTMLElement, Batch[]>();
  const running = new Set<Batch>();
  let disposed = false;
  function detach(row: Element): void {
    for (const batch of running) batch.rows.delete(row);
  }
  function drain(): void {
    if (!compile) return;
    while (queued.size && running.size < MAX_IN_FLIGHT) {
      const [node, batches] = queued.entries().next().value!;
      const batch = batches.shift()!;
      if (!batches.length) queued.delete(node);
      const lines: string[] = [];
      for (const row of batch.rows.keys()) {
        // A row can leave the DOM while the two compile slots are busy.
        if (row.isConnected === false || !(row.firstChild instanceof Text)) {
          batch.rows.delete(row);
          continue;
        }
        batch.rows.set(row, lines.length);
        lines.push(row.firstChild.textContent!.replace(/\n$/, ''));
      }
      if (!lines.length) continue;
      running.add(batch);
      void nativeRuns(compile, batch.language, lines.join('\n')).then(runs => {
        if (!runs || !batch.rows.size) return;
        for (const [row, line] of batch.rows) {
          if (painter.lines.has(row)) painter.observe(row, { runs, line });
        }
        painter.backfill();
      }).finally(() => {
        running.delete(batch);
        drain();
      });
    }
  }

  // Pierre returns HAST for just the rendered window. Pack it before it is
  // serialized to HTML, including the plain first paint and partial updates.
  const pending = new Map<number, Line>();
  let serial = 0;
  function compact(result?: ThemedDiffResult): void {
    if (!result || !sheet || compacted.has(result)) return;
    pack(result.code.additionLines);
    pack(result.code.deletionLines);
    compacted.add(result);
  }
  class Hunks extends lib.DiffHunksRenderer {
    override renderDiff(...args: Parameters<InstanceType<typeof lib.DiffHunksRenderer>['renderDiff']>) {
      const result = super.renderDiff(...args);
      if (!result || disposed) return;
      for (const rows of [result.unifiedContentAST, result.additionsContentAST, result.deletionsContentAST]) {
        if (!rows) continue;
        pack(rows);
        for (const row of rows) {
          if (row.type !== 'element') continue;
          const info = packed.get(row.children);
          if (!info) continue;
          pending.set(++serial, info);
          row.properties['data-loom-row'] = serial;
        }
      }
      return result;
    }
    override onHighlightSuccess(...args: Parameters<InstanceType<typeof lib.DiffHunksRenderer>['onHighlightSuccess']>) {
      compact(args[1]);
      super.onHighlightSuccess(...args);
    }
  }
  type Options = FileDiffOptions<undefined, undefined>;
  class FlatFile extends lib.FileDiff {
    protected override createHunksRenderer(options: Options) {
      return new Hunks(this.getHunksRendererOptions(options), this.getAnnotationSlotName, this.handleHighlightRender, this.workerManager);
    }
  }
  class FlatVirtualFile extends lib.VirtualizedFileDiff {
    protected override createHunksRenderer(options: Options) {
      return new Hunks(this.getHunksRendererOptions(options), this.getAnnotationSlotName, this.handleHighlightRender, this.workerManager);
    }
  }
  function update(node: HTMLElement, unmount: boolean, language?: string): void {
    if (disposed) return;
    const root = node.shadowRoot;
    const rows = new Set(!unmount && root ? root.querySelectorAll('[data-loom-row]') : []);
    for (const row of observed.get(node) ?? []) {
      if (rows.has(row)) continue;
      detach(row);
      painter.forget(row);
    }
    painter.backfill();
    if (unmount || !root) { observed.delete(node); queued.delete(node); return; }
    observed.set(node, rows);
    if (!root.adoptedStyleSheets.includes(sheet!)) root.adoptedStyleSheets = [...root.adoptedStyleSheets, sheet!];
    const additions = new Map<Element, number>(), deletions = new Map<Element, number>();
    // Partial renders only tag newly rendered rows. Rebuild the union in DOM
    // order so retained rows keep their place and replaced rows drop out.
    const waiting = queued.get(node);
    for (const row of rows) {
      const info = pending.get(Number(row.getAttribute('data-loom-row')));
      if (info) {
        if (painter.lines.has(row)) detach(row);
        painter.observe(row, info);
      } else if (!waiting?.some(batch => batch.rows.has(row))) continue;
      if (compile && language && row.firstChild instanceof Text) {
        (row.getAttribute('data-line-type') === 'change-deletion' ? deletions : additions).set(row, 0);
      }
    }
    pending.clear();
    const batches: Batch[] = [];
    if (language) {
      if (additions.size) batches.push({ rows: additions, language });
      if (deletions.size) batches.push({ rows: deletions, language });
    }
    if (batches.length) queued.set(node, batches);
    else queued.delete(node);
    drain();
  }
  function dispose(): void {
    disposed = true;
    queued.clear();
    for (const batch of running) batch.rows.clear();
    running.clear();
    painter.dispose();
    observed.clear();
    pending.clear();
  }
  return { FileDiff: FlatFile, VirtualizedFileDiff: FlatVirtualFile, update, dispose, compact };
}
