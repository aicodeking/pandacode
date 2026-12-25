/* Line comments' anchoring and patch reading (docs/line-comments.md § Anchoring). Pure, with no
 * runtime imports, so `node --test` loads it directly. */
import type { ReviewAnchor, ReviewComment, ReviewUpdate } from './review-comments.ts';
import type { DiffLineRange } from './diff-viewer.ts';

/** A document's lines, 1-based by index + 1. A diff knows only some lines; the others are `undefined`. */
export type SparseLines = readonly (string | undefined)[];

const CONTEXT_LINES = 3;

const norm = (line: string | undefined): string | undefined => line?.replace(/\s+$/, '');

/** What a new comment remembers: the text of its lines and up to three known lines of context each side. */
export function makeAnchor(lines: SparseLines, startLine: number, endLine: number): ReviewAnchor {
  const before: string[] = [], after: string[] = [];
  for (let line = startLine - 1; line >= 1 && before.length < CONTEXT_LINES && lines[line - 1] !== undefined; line--) before.unshift(lines[line - 1]!);
  for (let line = endLine + 1; line <= lines.length && after.length < CONTEXT_LINES && lines[line - 1] !== undefined; line++) after.push(lines[line - 1]!);
  const covered = Array.from({ length: Math.max(1, endLine - startLine + 1) }, (_, k) => lines[startLine - 1 + k] ?? '');
  return { text: covered.join('\n'), before, after };
}

type AnchorLocation = {
  /** `same`: still at its lines; `moved`: found elsewhere; `outdated`: not found (gone, or not shown here). */
  state: 'same' | 'moved' | 'outdated';
  startLine: number; endLine: number;
};

/** How far a context line may have moved from where it was and still agree. */
const CONTEXT_WINDOW = 3;

/** How many of the anchor's context lines are found near `start`: each within CONTEXT_WINDOW lines of
 * where it was, in order, nearest first (a line inserted next to the comment keeps the rest). Blank
 * lines are everywhere, so they never count. */
function contextScore(lines: SparseLines, start: number, length: number, { before, after }: ReviewAnchor): number {
  let score = 0, limit = start;
  for (let k = 1; k <= before.length; k++) {
    const want = norm(before[before.length - k]), expected = start - k;
    if (want) for (let line = Math.min(limit - 1, expected + CONTEXT_WINDOW); line >= Math.max(1, expected - CONTEXT_WINDOW); line--) {
      if (norm(lines[line - 1]) === want) { score++; limit = line; break; }
    }
  }
  limit = start + length - 1;
  for (let k = 0; k < after.length; k++) {
    const want = norm(after[k]), expected = start + length + k;
    if (want) for (let line = Math.max(limit + 1, expected - CONTEXT_WINDOW); line <= expected + CONTEXT_WINDOW; line++) {
      if (norm(lines[line - 1]) === want) { score++; limit = line; break; }
    }
  }
  return score;
}

/** Whether the nearest non-blank context line on either side is within a line of where it is expected
 * at `start`: a copy elsewhere with only farther context agreeing (a guard line in the next function) is not it. */
function closeContext(lines: SparseLines, start: number, length: number, { before, after }: ReviewAnchor): boolean {
  const near = (want: string, expected: number) => [expected - 1, expected, expected + 1].some(line => line >= 1 && norm(lines[line - 1]) === want);
  const k = [...before].reverse().findIndex(line => norm(line)), j = after.findIndex(line => norm(line));
  return (k >= 0 && near(norm(before[before.length - 1 - k])!, start - 1 - k)) || (j >= 0 && near(norm(after[j])!, start + length + j));
}

/**
 * Finds a comment's lines in a diff's current lines: every position holding exactly its text
 * (trailing whitespace ignored; a long range keeps only its first lines) is scored by how much of its
 * context agrees, and the best wins, the nearest to the old position on a tie. Away from its old
 * position a copy needs some agreeing context (unless the anchor has none), its nearest context line on
 * one side within a line of where it was: one without is another place.
 */
export function locateAnchor(lines: SparseLines, comment: Pick<ReviewComment, 'startLine' | 'endLine' | 'anchor'>): AnchorLocation {
  const want = comment.anchor.text.split('\n').map(norm), span = comment.endLine - comment.startLine + 1;
  const matches = (start: number) => want.every((text, k) => norm(lines[start - 1 + k]) === text);
  const hasContext = [...comment.anchor.before, ...comment.anchor.after].some(line => norm(line));
  const starts = Array.from({ length: Math.max(0, lines.length - want.length + 1) }, (_, k) => k + 1).filter(matches);
  let best = 0, bestScore = -1, bestDistance = Infinity;
  for (const start of starts) {
    const score = contextScore(lines, start, span, comment.anchor), distance = Math.abs(start - comment.startLine);
    if (hasContext && start !== comment.startLine && !(score && closeContext(lines, start, span, comment.anchor))) continue;
    if (score > bestScore || (score === bestScore && distance < bestDistance)) { best = start; bestScore = score; bestDistance = distance; }
  }
  if (best) return { state: best === comment.startLine ? 'same' : 'moved', startLine: best, endLine: best + span - 1 };
  return { state: 'outdated', startLine: comment.startLine, endLine: comment.endLine };
}

export type PlacedComment = { comment: ReviewComment; startLine: number; endLine: number; outdated: boolean };

/**
 * Places comments against a diff's current lines and lists what to remember: new lines for moved
 * comments, `outdated` for open ones not found (gone, or not shown), `open` again for outdated ones
 * that came back. An outdated comment keeps the lines it was written on.
 */
export function reconcileComments(comments: readonly ReviewComment[], lines: SparseLines): { placed: PlacedComment[]; updates: ReviewUpdate[] } {
  const placed: PlacedComment[] = [], updates: ReviewUpdate[] = [];
  for (const comment of comments) {
    const where = locateAnchor(lines, comment), found = where.state !== 'outdated';
    const update: ReviewUpdate = { id: comment.id };
    if (where.state === 'moved') Object.assign(update, { startLine: where.startLine, endLine: where.endLine });
    if (comment.status === 'open' && !found) update.status = 'outdated';
    if (comment.status === 'outdated' && found) update.status = 'open';
    if (Object.keys(update).length > 1) updates.push(update);
    placed.push({ comment, startLine: where.startLine, endLine: where.endLine, outdated: !found });
  }
  return { placed, updates };
}

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/;

/** One row of a unified patch: a context line has both numbers, a deleted line only `old`, an added one only `new`. */
export type PatchRow = { old?: number; new?: number; text: string };

export type PatchHunk = { oldStart: number; oldCount: number; newStart: number; newCount: number };

/** The rows of a unified patch, in order, and its hunk headers. Each hunk takes exactly the lines its
 * header counts, so the empty string after the final newline is not a blank context line. */
export function patchRows(patch: string): { rows: PatchRow[]; hunks: PatchHunk[] } {
  const rows: PatchRow[] = [], hunks: PatchHunk[] = [];
  let a = 0, b = 0, oldLeft = 0, newLeft = 0;
  for (const line of patch.split('\n')) {
    const hunk = HUNK.exec(line);
    if (hunk) {
      a = Number(hunk[1]); oldLeft = hunk[2] === undefined ? 1 : Number(hunk[2]);
      b = Number(hunk[3]); newLeft = hunk[4] === undefined ? 1 : Number(hunk[4]);
      hunks.push({ oldStart: a, oldCount: oldLeft, newStart: b, newCount: newLeft });
      continue;
    }
    if (oldLeft <= 0 && newLeft <= 0) continue;
    const mark = line[0], text = line.slice(1);
    // An empty line inside a hunk is a blank context line whose leading space was stripped.
    if (mark === ' ' || line === '') { rows.push({ old: a++, new: b++, text }); oldLeft--; newLeft--; }
    else if (mark === '-') { rows.push({ old: a++, text }); oldLeft--; }
    else if (mark === '+') { rows.push({ new: b++, text }); newLeft--; }
    else if (mark !== '\\') { oldLeft = 0; newLeft = 0; }
  }
  return { rows, hunks };
}

/** The lines a unified patch shows for each side, by line number (context lines are on both). */
export function patchSideLines(rows: readonly PatchRow[]): { old: (string | undefined)[]; new: (string | undefined)[] } {
  const old: (string | undefined)[] = [], next: (string | undefined)[] = [];
  for (const row of rows) {
    if (row.old !== undefined) old[row.old - 1] = row.text;
    if (row.new !== undefined) next[row.new - 1] = row.text;
  }
  return { old, new: next };
}

export type DiffSide = NonNullable<DiffLineRange['side']>;

/** A diff selection kept to the hunk it starts in (the collapsed gap between hunks is not shown): a
 * range that runs into another hunk ends at its own hunk's edge, on the side it started on. */
export function clampToHunk(hunks: readonly PatchHunk[], range: DiffLineRange): DiffLineRange {
  const side = range.side ?? 'additions', endSide = range.endSide ?? side;
  const hunkOf = (on: DiffSide, line: number) => hunks.findIndex(h => on === 'deletions' ? line >= h.oldStart && line < h.oldStart + h.oldCount : line >= h.newStart && line < h.newStart + h.newCount);
  const own = hunkOf(side, range.start), other = hunkOf(endSide, range.end);
  if (own < 0 || other === own) return range;
  const h = hunks[own];
  const [first, last] = side === 'deletions' ? [h.oldStart, h.oldStart + h.oldCount - 1] : [h.newStart, h.newStart + h.newCount - 1];
  const forward = other < 0 ? range.end >= range.start : other > own;
  return { start: range.start, side, end: forward ? last : first, endSide: side };
}

/** clampToHunk for the keyboard: an end kept on an old-side context line (a hunk's edge usually is
 * one) moves to its new-side number, which the unified gutter shows (Shift+End or Shift+Home across hunks). */
export function clampToGutter({ rows, hunks }: { rows: readonly PatchRow[]; hunks: readonly PatchHunk[] }, range: DiffLineRange): DiffLineRange {
  const kept = clampToHunk(hunks, range);
  const row = kept.endSide === 'deletions' && kept.end !== range.end ? rows.find(r => r.old === kept.end) : undefined;
  return row?.new !== undefined ? { ...kept, end: row.new, endSide: 'additions' } : kept;
}

/** The lines a diff selection comments on (a unified diff's). A range of added or context lines keeps
 * its lines; one from a deleted line covers the new-side lines among the rows between its ends (their
 * old-side lines when there are none: deleted lines only). A range whose ends are not rows of the
 * patch is none (null), never a range of no lines. */
export function selectionSpan(rows: readonly PatchRow[], range: DiffLineRange): { side: 'old' | 'new'; startLine: number; endLine: number } | null {
  const side = range.side ?? 'additions', endSide = range.endSide ?? side;
  if (!Number.isFinite(range.start) || !Number.isFinite(range.end)) return null;
  const sameSide = (on: 'old' | 'new') => ({ side: on, startLine: Math.min(range.start, range.end), endLine: Math.max(range.start, range.end) });
  if (side === 'additions' && endSide === 'additions') return sameSide('new');
  const rowOf = (on: DiffSide, line: number) => rows.findIndex(row => on === 'deletions' ? row.old === line && row.new === undefined : row.new === line);
  const a = rowOf(side, range.start), b = rowOf(endSide, range.end);
  if (a < 0 || b < 0) return side === endSide ? sameSide('old') : null;
  const covered = rows.slice(Math.min(a, b), Math.max(a, b) + 1);
  const newLines = covered.flatMap(row => row.new === undefined ? [] : [row.new]);
  if (newLines.length) return { side: 'new', startLine: Math.min(...newLines), endLine: Math.max(...newLines) };
  const oldLines = covered.flatMap(row => row.old === undefined ? [] : [row.old]);
  return { side: 'old', startLine: Math.min(...oldLines), endLine: Math.max(...oldLines) };
}
