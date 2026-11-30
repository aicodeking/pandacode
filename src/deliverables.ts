import type { TurnChangeFile, TurnChanges } from './types.ts';
import { escape, fileIcon, icon } from './dom.ts';

/** A prose deliverable worth surfacing on a turn card: a newly created markdown
 * document with substantial content (user decision D3: new .md/.mdx only). */
export interface DeliverableFile { path: string; additions: number }

/** A file needs at least this many added lines to count as a deliverable, and at
 * most `DELIVERABLE_MAX` are shown per turn (D3: >=30 additions, cap 3). */
export const DELIVERABLE_MIN_ADDITIONS = 30;
export const DELIVERABLE_MAX = 3;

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

/** The turn's prose deliverables for the O2 strip: newly created substantial markdown
 * documents, ranked and capped. Rules (D3): attributed changes only; files with status
 * 'added' (modified/deleted/renamed are edits, not new documents); .md/.mdx paths only
 * (via isDeliverablePath, which also excludes .pandacode/); not binary; additions of 30
 * or more (an unknown `null` count cannot be verified and is left out).
 *
 * Combined cards (isCombined / CombinedChanges) already carry one merged `files` array
 * with per-file sums (combineChanges), so this reads `changes.files` directly and never
 * re-merges runs.
 *
 * Ranking, deterministic for stable UI order: shallower paths first (segment count, so
 * root documents and short docs/ paths outrank deeply nested ones), then more additions
 * first (the most substantial document leads), then path ascending to break remaining
 * ties. Capped at DELIVERABLE_MAX entries. */
export function deliverableFiles(changes: TurnChanges | undefined | null): DeliverableFile[] {
  if (!changes || !changes.attributed) return [];
  const depth = (path: string): number => path.split('/').length;
  const candidates = changes.files.filter((file: TurnChangeFile) =>
    file.status === 'added' && !file.binary && (file.additions ?? 0) >= DELIVERABLE_MIN_ADDITIONS && isDeliverablePath(file.path))
    .map(file => ({ path: file.path, additions: file.additions as number }));
  candidates.sort((a, b) => depth(a.path) - depth(b.path) || b.additions - a.additions || (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return candidates.slice(0, DELIVERABLE_MAX);
}

/** The turn-card foot's deliverables strip (O2): one compact row per document from deliverableFiles,
 * each with Read (opens the file; prose renders first) and Diff (the turn's saved diff), plus one
 * dismiss for the whole strip. Rendered beside the card's changes foot; main.ts keeps the reader's
 * dismissal by session and change-set id and feeds it back here, so a dismissed strip draws nothing.
 * The additions count reuses the change counts' spans (turn-changes.ts changeCounts). */
export function deliverablesStrip(sessionId: string, changes: TurnChanges, dismissed = false): string {
  if (dismissed) return '';
  const files = deliverableFiles(changes);
  if (!files.length) return '';
  const rows = files.map(file => `<span class="turn-deliverable">${fileIcon(file.path.split('/').pop() ?? file.path, false)}<span class="change-path" title="${escape(file.path)}">${escape(file.path.split('/').pop() ?? file.path)}</span><span class="change-counts"><span class="change-additions">+${file.additions.toLocaleString()}</span></span><button type="button" class="turn-deliverable-chip" data-action="open-file" data-path="${escape(file.path)}" title="Read ${escape(file.path)}" aria-label="Read ${escape(file.path)}">Read</button><button type="button" class="turn-deliverable-chip" data-action="open-turn-diff" data-path="${escape(file.path)}" title="View the diff for ${escape(file.path)}" aria-label="View the diff for ${escape(file.path)}">Diff</button></span>`).join('');
  return `<section class="turn-deliverables" aria-label="Documents created this turn" data-session-id="${escape(sessionId)}" data-changes-id="${escape(changes.id)}" data-changes="${escape(JSON.stringify(changes))}"><div class="turn-deliverables-head"><span class="turn-deliverables-label">Documents</span><button type="button" class="turn-deliverables-dismiss" data-action="dismiss-deliverables" title="Dismiss documents from this turn" aria-label="Dismiss documents from this turn">${icon('close')}</button></div>${rows}</section>`;
}
