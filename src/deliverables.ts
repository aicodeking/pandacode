import type { TurnChangeFile, TurnChanges } from './types.ts';
import { escape, fileIcon, icon } from './dom.ts';

/** A prose deliverable worth surfacing on a turn card: a new markdown document, or an existing
 * one the turn extended by at least a short document's worth of lines (user decisions D3 and
 * the second batch: .md/.mdx only; creations over the lower bar, edits over a higher one). */
export interface DeliverableFile { path: string; additions: number; status: 'added' | 'modified' }

/** A new document needs at least this many added lines to count as a deliverable, and at
 * most `DELIVERABLE_MAX` are shown per turn (D3: >=30 additions, cap 3). */
export const DELIVERABLE_MIN_ADDITIONS = 30;
/** An edited document qualifies only over a higher bar than a new one's, so touch-ups and
 * small additions stay out of the strip: an edit must add a short document's worth of lines. */
export const DELIVERABLE_EDIT_MIN_ADDITIONS = 60;
export const DELIVERABLE_MAX = 3;

/** A preview excerpt's bounds: at most this many characters and at most this many non-blank
 * lines, whichever ends first (deliverableExcerpt). */
export const DELIVERABLE_EXCERPT_CHARS = 1500;
export const DELIVERABLE_EXCERPT_LINES = 12;

/** Whether a changed path can be a deliverable at all: a .md/.mdx document (case-insensitive,
 * D3 deliberately excludes .markdown and other prose formats) outside the internal
 * .pandacode state directory. Purely lexical; no filesystem access. */
export function isDeliverablePath(path: string): boolean {
  const parts = path.split('/');
  if (parts.includes('.pandacode')) return false;
  const name = parts[parts.length - 1] ?? '';
  const dot = name.lastIndexOf('.');
  if (dot <= 0) return false;
  const extension = name.slice(dot + 1).toLowerCase();
  return extension === 'md' || extension === 'mdx';
}

/** The turn's prose deliverables for the O2 strip: substantial new or extended markdown
 * documents, ranked and capped. Rules: attributed changes only; a file with status 'added'
 * over `DELIVERABLE_MIN_ADDITIONS`, or status 'modified' over `DELIVERABLE_EDIT_MIN_ADDITIONS`
 * (deleted/renamed files are not documents this turn produced); .md/.mdx paths only (via
 * isDeliverablePath, which also excludes .pandacode/); not binary; an unknown `null` count
 * cannot be verified and is left out.
 *
 * Combined cards (isCombined / CombinedChanges) already carry one merged `files` array
 * with per-file sums (combineChanges), so this reads `changes.files` directly and never
 * re-merges runs.
 *
 * Ranking, deterministic for stable UI order: shallower paths first (segment count, so
 * root documents and short docs/ paths outrank deeply nested ones), then new documents
 * before edited ones (at one glance the fresh document is the turn's headline), then more
 * additions first (the most substantial document leads), then path ascending to break
 * remaining ties. Capped at DELIVERABLE_MAX entries. */
export function deliverableFiles(changes: TurnChanges | undefined | null): DeliverableFile[] {
  if (!changes || !changes.attributed) return [];
  const depth = (path: string): number => path.split('/').length;
  const isNew = (status: DeliverableFile['status']): number => status === 'added' ? 0 : 1;
  const qualifies = (file: TurnChangeFile): boolean => {
    if (file.binary || !isDeliverablePath(file.path) || file.additions === null) return false;
    if (file.status === 'added') return file.additions >= DELIVERABLE_MIN_ADDITIONS;
    if (file.status === 'modified') return file.additions >= DELIVERABLE_EDIT_MIN_ADDITIONS;
    return false;
  };
  const candidates = changes.files.filter(qualifies)
    .map(file => ({ path: file.path, additions: file.additions as number, status: file.status as DeliverableFile['status'] }));
  candidates.sort((a, b) => depth(a.path) - depth(b.path) || isNew(a.status) - isNew(b.status)
    || b.additions - a.additions || (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return candidates.slice(0, DELIVERABLE_MAX);
}

/** The one document to open when a run finishes (O3, the opt-in auto-open): a deliverable only, and
 * exactly one of them. With none there is nothing to read, and with two or more the reader would have
 * to guess which document the turn was for, so none opens and the strip stays the way to choose. */
export function autoOpenTarget(files: DeliverableFile[]): DeliverableFile | undefined {
  return files.length === 1 ? files[0] : undefined;
}

/** The head of a document for its inline preview: cut at whichever bound ends first —
 * DELIVERABLE_EXCERPT_LINES non-blank lines (blank separators ride along) or
 * DELIVERABLE_EXCERPT_CHARS characters. Rendered as-is, frontmatter included. */
export function deliverableExcerpt(content: string): string {
  const kept: string[] = [];
  let nonBlank = 0;
  for (const line of content.split('\n')) {
    if (nonBlank === DELIVERABLE_EXCERPT_LINES) break;
    kept.push(line);
    if (line.trim()) ++nonBlank;
  }
  const excerpt = kept.join('\n');
  return excerpt.length > DELIVERABLE_EXCERPT_CHARS ? excerpt.slice(0, DELIVERABLE_EXCERPT_CHARS) : excerpt;
}

/** The turn-card foot's deliverables strip (O2): one compact row per document from deliverableFiles,
 * each with Read (opens the file; prose renders first), Diff (the turn's saved diff) and a Preview
 * toggle (`expanded` tells which rows draw open; the region itself starts empty — main.ts fills an
 * opened one from the file and re-fills it after redraws), plus one dismiss for the whole strip.
 * Rendered beside the card's changes foot; main.ts keeps the reader's dismissals and open previews by
 * session and change-set id and feeds them back here. A modified document says so in an `Updated`
 * caption, the change list's own language. The additions count reuses the change counts' spans
 * (turn-changes.ts changeCounts). */
export function deliverablesStrip(sessionId: string, changes: TurnChanges, dismissed = false, expanded: (path: string) => boolean = () => false): string {
  if (dismissed) return '';
  const files = deliverableFiles(changes);
  if (!files.length) return '';
  const rows = files.map((file, index) => {
    const open = expanded(file.path);
    const excerptId = `deliverable-excerpt-${escape(sessionId)}-${escape(changes.id)}-${index}`;
    const updated = file.status === 'modified' ? '<span class="turn-deliverable-updated">Updated</span>' : '';
    const name = file.path.split('/').pop() ?? file.path;
    // Diff stays the row's last chip, where it has always been: the reader's floating file window
    // parks over a card's right edge, and Preview slots between Read and Diff rather than past it.
    return `<span class="turn-deliverable">${fileIcon(name, false)}<span class="change-path" title="${escape(file.path)}">${escape(name)}</span><span class="change-counts"><span class="change-additions">+${file.additions.toLocaleString()}</span></span>${updated}<button type="button" class="turn-deliverable-chip" data-action="open-file" data-path="${escape(file.path)}" title="Read ${escape(file.path)}" aria-label="Read ${escape(file.path)}">Read</button><button type="button" class="turn-deliverable-chip" data-action="preview-deliverable" data-path="${escape(file.path)}" aria-expanded="${open}" aria-controls="${excerptId}" title="Preview ${escape(file.path)}" aria-label="Preview ${escape(file.path)}">Preview</button><button type="button" class="turn-deliverable-chip" data-action="open-turn-diff" data-path="${escape(file.path)}" title="View the diff for ${escape(file.path)}" aria-label="View the diff for ${escape(file.path)}">Diff</button></span><div class="turn-deliverable-excerpt markdown" id="${excerptId}" data-path="${escape(file.path)}"${open ? '' : ' hidden'}></div>`;
  }).join('');
  return `<section class="turn-deliverables" aria-label="Documents created this turn" data-session-id="${escape(sessionId)}" data-changes-id="${escape(changes.id)}" data-changes="${escape(JSON.stringify(changes))}"><div class="turn-deliverables-head"><span class="turn-deliverables-label">Documents</span><button type="button" class="turn-deliverables-dismiss" data-action="dismiss-deliverables" title="Dismiss documents from this turn" aria-label="Dismiss documents from this turn">${icon('close')}</button></div>${rows}</section>`;
}
