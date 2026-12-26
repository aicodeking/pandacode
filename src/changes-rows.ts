// The inspector's Changes panel draws a diff as plain rows: the diff engine (its Shiki worker, Oniguruma WASM and
// grammars, about 60 MB in WebContent) stays unloaded until a view that needs it opens. Rows come from the engine's
// own parser, so order, line pairing and changed words match it; colors come from the native highlighter. Importing
// these names from the package pulls in only its parser (tests/changes-rows.test.mjs checks the bundle).
import { getFiletypeFromFileName, parsePatchFiles, pushOrJoinSpan, type FileDiffMetadata } from '@pierre/diffs';
import { diffWordsWithSpace } from 'diff';
import type { RowHighlights } from './diff-highlights.ts';

export { parsePatchFiles };

type Side = 'add' | 'del';
export interface DiffRow {
  kind: 'hunk' | 'context' | Side;
  text: string;
  /** Its number in the new file, or in the old one for a removed line. */
  no?: number;
  /** The "No newline at end of file" note under a line. */
  eof?: true;
  /** The removed line and the added one that replaced it, shared by both rows: their differing words are marked. */
  pair?: LinePair;
}
export interface LinePair { readonly del: string; readonly add: string; spans?: Readonly<Record<Side, Span[]>> }
type Span = [from: number, to: number];

// Shiki language → the native highlighter's name (loom_compile_highlights); '' is a file the engine shows plain too.
const NATIVE: Readonly<Record<string, string>> = { text: '', typescript: 'ts', tsx: 'tsx', javascript: 'js', jsx: 'js', rust: 'rs', python: 'py', json: 'json', css: 'css', html: 'html', zsh: 'sh', diff: 'diff' };
/** The native highlighter's language for a file, '' for plain text, or undefined when only the engine colors it. */
export const rowsLanguage = (path: string): string | undefined => NATIVE[getFiletypeFromFileName(path.slice(path.lastIndexOf('/') + 1))];

const clean = (line = ''): string => line.replace(/\r?\n$/, '');

/** One file's unified rows, in the engine's order. */
export function diffRows(file: FileDiffMetadata): DiffRow[] {
  const rows: DiffRow[] = [];
  for (const hunk of file.hunks) {
    if (hunk.collapsedBefore > 0) rows.push({ kind: 'hunk', text: (hunk.hunkSpecs ?? '').trimEnd() });
    let oldNo = hunk.deletionStart, newNo = hunk.additionStart;
    hunk.hunkContent.forEach((block, index) => {
      const last = index === hunk.hunkContent.length - 1;
      const note = (kind: DiffRow['kind'], missing: boolean) => { if (last && missing) rows.push({ kind, eof: true, text: 'No newline at end of file' }); };
      if (block.type === 'context') {
        for (let i = 0; i < block.lines; i++) rows.push({ kind: 'context', no: newNo + i, text: clean(file.additionLines[block.additionLineIndex + i]) });
        oldNo += block.lines; newNo += block.lines;
        note('context', hunk.noEOFCRDeletions);
        note('context', hunk.noEOFCRAdditions);
        return;
      }
      const removed = Array.from({ length: block.deletions }, (_, i) => clean(file.deletionLines[block.deletionLineIndex + i]));
      const added = Array.from({ length: block.additions }, (_, i) => clean(file.additionLines[block.additionLineIndex + i]));
      const pairs = removed.slice(0, added.length).map((del, i): LinePair => ({ del, add: added[i] }));
      removed.forEach((text, i) => rows.push({ kind: 'del', no: oldNo + i, text, pair: pairs[i] }));
      note('del', hunk.noEOFCRDeletions && removed.length > 0);
      added.forEach((text, i) => rows.push({ kind: 'add', no: newNo + i, text, pair: pairs[i] }));
      note('add', hunk.noEOFCRAdditions && added.length > 0);
      oldNo += removed.length; newNo += added.length;
    });
  }
  return rows;
}

// The engine's limit (HIGHLIGHT.maxLineDiffLength in diff-viewer.ts).
const MAX_WORD_DIFF = 1_000;
// The comparison's cost grows with the square of the words that differ (jsdiff's edit length). A pair past the limit shows
// no word marks, nor do the pairs left once a block has spent its share: about 50 ms, or 250 lines of 32 changes each.
const MAX_WORD_EDITS = 128;
const MAX_BLOCK_WORK = 2 ** 18;
/** Column ranges of the words that differ in each line of a pair. The two are compared once, when first drawn, and what
 *  that cost is taken from `work`, which the block's pairs share. */
export function wordSpans(pair: LinePair, work = { left: MAX_BLOCK_WORK }): Readonly<Record<Side, Span[]>> {
  if (!pair.spans) {
    const maxEditLength = Math.min(MAX_WORD_EDITS, Math.floor(Math.sqrt(work.left)));
    const long = Math.max(pair.del.length, pair.add.length) > MAX_WORD_DIFF;
    const found = long ? [] : diffWordsWithSpace(pair.del, pair.add, { maxEditLength });
    if (!long) work.left -= (found?.reduce((edits, part) => edits + (part.added || part.removed ? part.count : 0), 0) ?? maxEditLength) ** 2;
    const parts = found ?? [];
    pair.spans = { del: sideSpans('del', parts), add: sideSpans('add', parts) };
  }
  return pair.spans;
}
/** One side's changed words, joined as the engine's `word-alt` does. */
function sideSpans(side: Side, parts: ReturnType<typeof diffWordsWithSpace>): Span[] {
  const joined: [0 | 1, string][] = [];
  parts.forEach((item, index) => {
    if (side === 'add' ? item.removed : item.added) return;
    pushOrJoinSpan({ item, arr: joined, enableJoin: true, isNeutral: !item.added && !item.removed, isLastItem: index === parts.length - 1 });
  });
  let at = 0;
  return joined.flatMap(([changed, value]) => {
    const from = at;
    at += value.length;
    return changed ? [[from, at] as Span] : [];
  });
}

// A longer diff keeps only the blocks of rows near the viewport in the document.
const WINDOW_FROM = 500;
const BLOCK_ROWS = 100;
const OVERSCROLL = '400px 0px';
// Lines sent to the native highlighter together: a hunk's side, cut at this length.
const UNIT_ROWS = 1_000;

/** Each side's lines colored together, so a comment or string that spans rows keeps its color. */
interface Unit { lines: Record<Side, string[]>; runs: Partial<Record<Side, ReturnType<RowHighlights['compile']>>> }

const KEY_STEP = 40;
/** Left, Right, Home and End scroll the focused diff sideways, at once. Code runs left to right in every interface
 *  direction. A key with nowhere to go keeps its own meaning, so Home and End still reach the list's ends. */
export function scrollRowsByKey(event: KeyboardEvent, table: HTMLElement): void {
  if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const by = { ArrowLeft: -KEY_STEP, ArrowRight: KEY_STEP, Home: -table.scrollWidth, End: table.scrollWidth }[event.key];
  if (!by) return;
  const before = table.scrollLeft;
  table.scrollLeft += by;
  if (table.scrollLeft !== before) event.preventDefault();
}

export function mountDiffRows(host: HTMLElement, rows: DiffRow[], language: string, scroller: HTMLElement, highlights: RowHighlights): { ready: Promise<void>; dispose(): void } {
  const table = document.createElement('div');
  table.className = 'cr';
  // The diff region around it is the one Tab stop, and passes on its sideways keys (scrollRowsByKey).
  table.tabIndex = -1;
  const list = document.createElement('div');
  list.className = 'cr-list';
  const digits = rows.reduce((most, row) => Math.max(most, String(row.no ?? '').length), 2);
  // Reserving the longest line keeps the sideways scroll steady while blocks come and go (a tab is two columns). Wide
  // characters take more than their one column here: hold() keeps the width they were drawn at.
  const columns = rows.reduce((most, row) => Math.max(most, row.text.length + (row.text.match(/\t/g)?.length ?? 0)), 0);
  table.style.setProperty('--cr-digits', String(digits));
  table.style.setProperty('--cr-columns', String(columns));
  table.append(list);
  host.append(table);

  let disposed = false;
  const units = new Map<DiffRow, { unit: Unit; side: Side; line: number; pending?: boolean }>();
  if (language) {
    let unit: Unit | undefined;
    for (const row of rows) {
      if (row.kind === 'hunk' || !unit || Math.max(unit.lines.add.length, unit.lines.del.length) >= UNIT_ROWS) unit = { lines: { add: [], del: [] }, runs: {} };
      if (row.kind === 'hunk' || row.eof) continue;
      const side: Side = row.kind === 'del' ? 'del' : 'add';
      units.set(row, { unit, side, line: unit.lines[side].length });
      if (row.kind !== 'add') unit.lines.del.push(row.text);
      if (row.kind !== 'del') unit.lines.add.push(row.text);
    }
  }
  // One request at a time: visible blocks ask first, and a disposed diff asks for nothing more.
  let queue: Promise<unknown> = Promise.resolve();
  type Block = { rows: DiffRow[]; codes?: Map<DiffRow, HTMLElement> };
  function color(block: Block): void {
    for (const row of block.rows) {
      const place = units.get(row);
      if (!place || place.pending) continue;
      const { unit, side, line } = place;
      if (!unit.runs[side]) {
        const runs = queue.then(() => disposed ? undefined : highlights.compile(language, unit.lines[side].join('\n')));
        unit.runs[side] = runs;
        queue = runs;
      }
      place.pending = true;
      void unit.runs[side].then(runs => {
        place.pending = false;
        const code = block.codes?.get(row);
        if (runs && !disposed && code?.isConnected) highlights.paint(code, runs, line);
      });
    }
  }

  function element(row: DiffRow): { el: HTMLElement; code: HTMLElement } {
    const el = document.createElement('div'), no = document.createElement('span'), code = document.createElement('span');
    el.className = 'cr-row';
    el.dataset.kind = row.kind;
    if (row.eof) el.dataset.eof = '';
    no.className = 'cr-no';
    if (row.no !== undefined) no.textContent = String(row.no);
    code.className = 'cr-code';
    if (row.kind === 'hunk') code.append(Object.assign(document.createElement('span'), { textContent: row.text }));
    // An empty line keeps a newline, so copying a selection keeps the blank line.
    else code.textContent = row.text || '\n';
    el.append(no, code);
    return { el, code };
  }

  /** What stays put sideways, drawn once per block: a sticky number in each row would give every row its own layer in
   *  WebKit. The rows keep the same text unseen, for its place and for screen readers. */
  function gutter(own: readonly DiffRow[]): HTMLElement {
    const el = document.createElement('div');
    el.className = 'cr-gutter';
    el.setAttribute('aria-hidden', 'true');
    el.append(...own.map(row => {
      const line = document.createElement('span');
      line.dataset.kind = row.kind;
      if (row.kind === 'hunk') line.append(Object.assign(document.createElement('span'), { textContent: row.text }));
      else line.textContent = String(row.no ?? '');
      return line;
    }));
    return el;
  }

  const blocks = new Map<Element, Block>();
  function show(el: Element): void {
    const block = blocks.get(el)!;
    if (block.codes) return;
    const codes = block.codes = new Map<DiffRow, HTMLElement>();
    el.replaceChildren(gutter(block.rows), ...block.rows.map(row => { const made = element(row); codes.set(row, made.code); return made.el; }));
    const work = { left: MAX_BLOCK_WORK };
    for (const [row, code] of codes) {
      if (row.pair && (row.kind === 'add' || row.kind === 'del')) highlights.mark(code, row.kind, wordSpans(row.pair, work)[row.kind]);
    }
    color(block);
  }
  /** Keeps the drawn width before rows leave: only layout knows how wide a fallback font's characters are. Read from the
   *  scroller, as WebKit lets such rows run past the list; in `em`, so it follows the interface size. */
  let held = 0;
  function hold(): void {
    const width = table.scrollWidth / parseFloat(getComputedStyle(table).fontSize);
    if (table.scrollWidth <= table.clientWidth || !(width > held)) return;
    held = width;
    list.style.setProperty('--cr-held', `${width}em`);
  }
  function hide(el: Element): void {
    const block = blocks.get(el)!;
    for (const code of block.codes?.values() ?? []) highlights.forget(code);
    block.codes = undefined;
    el.replaceChildren();
  }

  const windowed = rows.length > WINDOW_FROM;
  for (let at = 0; at < rows.length; at += windowed ? BLOCK_ROWS : rows.length) {
    const el = document.createElement('div'), own = windowed ? rows.slice(at, at + BLOCK_ROWS) : rows;
    const hunks = own.filter(row => row.kind === 'hunk').length;
    el.className = 'cr-block';
    // Its height never depends on its rows being mounted, so scrolling stays exact at any interface size.
    el.style.setProperty('--cr-lines', String(own.length - hunks));
    el.style.setProperty('--cr-hunks', String(hunks));
    blocks.set(el, { rows: own });
    list.append(el);
  }
  let observer: IntersectionObserver | undefined;
  let ready = Promise.resolve(), settle = (): void => {};
  if (windowed) ready = new Promise(resolve => {
    settle = resolve;
    observer = new IntersectionObserver(records => {
      // A block can cross the margin more than once before delivery.
      const latest = new Map<Element, boolean>();
      for (const record of records) latest.set(record.target, record.isIntersecting);
      if (records.some(({ target }) => !latest.get(target) && blocks.get(target)?.codes)) hold();
      // Rows that leave first: they give back their highlight ranges.
      for (const [target, isIntersecting] of latest) if (!isIntersecting) hide(target);
      for (const [target, isIntersecting] of latest) if (isIntersecting) show(target);
      resolve();
    }, { root: scroller, rootMargin: OVERSCROLL });
    for (const el of blocks.keys()) observer.observe(el);
  });
  else for (const el of blocks.keys()) show(el);

  return {
    ready,
    dispose() {
      if (disposed) return;
      disposed = true;
      observer?.disconnect();
      highlights.dispose();
      table.remove();
      settle();
    },
  };
}
