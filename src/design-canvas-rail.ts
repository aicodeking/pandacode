/* Design Studio rails: the Artboards list's sections ("This thread" first, then saved groups), its rows (score,
 * open comments, Full View), the calm error rows of boards a read could not load (with Delete), and the bookkeeping that
 * shows each such failure once; and the right rail's History tab (the undo/redo steps and the agents' writes, newest
 * first). Markup only over the state design-canvas.ts passes in; every name is escaped. */
import { escape, icon, isImeKey } from './dom.ts';
import { commentNumber, commentSnippet, placementFields, stripHiddenText } from './design-studio-types.ts';
import type { DesignAudit, DesignComment } from './design-studio-types';
import { stripInvisible } from './design-canvas-panels.ts';
import type { AgentWrite, HistoryEntry } from './design-canvas-history.ts';

/** The rail's section for the boards this thread created: keyed by a symbol, so no saved `group` string can join it. */
const THREAD_GROUP = Symbol('this-thread'), THREAD_GROUP_LABEL = 'This thread';
type RailSection = { label: string; thread: boolean; items: RailBoard[] };

/** The rail's sections: this thread's boards (`mine`, already in the docked grid's order) under "This thread", then the
 *  checkout's others under their saved group, or "Project boards" ("Artboards" when the thread made none). A label
 *  differing only by hidden characters is the same group (and shows without them), and no saved group can join the
 *  thread's own section. `showGroups`: headings show (more than one section, or any saved group). */
export function railSections<B extends RailBoard>(boards: readonly B[], mine: readonly B[], groupOf: (name: string) => string | undefined): { sections: RailSection[]; showGroups: boolean } {
  const mineSet = new Set(mine), groups = new Map<string | typeof THREAD_GROUP, B[]>(mine.length ? [[THREAD_GROUP, [...mine]]] : []);
  for (const b of boards) {
    if (mineSet.has(b)) continue;
    const saved = stripHiddenText(groupOf(b.name) ?? '').trim();
    const group = saved && saved.toLowerCase() !== THREAD_GROUP_LABEL.toLowerCase() ? saved : (mine.length ? 'Project boards' : 'Artboards');
    groups.set(group, [...(groups.get(group) ?? []), b]);
  }
  const showGroups = groups.size > 1 || mine.length > 0 || boards.some(b => groupOf(b.name));
  return { sections: [...groups].map(([group, items]) => ({ label: group === THREAD_GROUP ? THREAD_GROUP_LABEL : group, thread: group === THREAD_GROUP, items })), showGroups };
}

/** `names` in the docked grid's reading order: this thread's (`thread`) first, then placed before unplaced, each by saved
 *  place (`spot`), so boards new to a read are created (and browsed) in the order the grid shows them. */
export function readingOrderNames(names: readonly string[], spot: (name: string) => { x: number; y: number; sessionId?: string } | undefined, thread: string | null | undefined): string[] {
  const rank = (name: string) => { const at = spot(name); return [thread && at?.sessionId === thread ? 0 : 1, at ? 0 : 1, at?.y ?? 0, at?.x ?? 0]; };
  return [...names].sort((a, b) => { const ra = rank(a), rb = rank(b); return ra.reduce((d, v, i) => d || v - rb[i], 0); });
}

export type RailBoard = { name: string; width: number; audit?: DesignAudit };

/** The one way an audit score reads, on the canvas, in the rail (narrow too) and on the Inspect card: "100/100" on
 *  screen, "Audit score 100 out of 100" for assistive tech and in its tooltip. */
export const scoreLabel = (score: number): string => `Audit score ${score} out of 100`;
export const scoreHtml = (score: number): string => `${score}<span class="design-score-of">/100</span>`;

/** A row's spoken name: "pricing.html, audit score 100 out of 100, 1 open comment" (or "not audited yet"; no comment clause at 0). */
export function artboardRowLabel(b: RailBoard, count: number): string {
  const score = b.audit ? scoreLabel(b.audit.score).toLowerCase() : 'not audited yet';
  return `${stripInvisible(b.name)}, ${score}${count ? `, ${count} open comment${count === 1 ? '' : 's'}` : ''}`;
}

/** A readable board's row. `readOnly` (an archived thread, an unverified checkout): F2 and the context menu rename
 *  nothing there, so the row offers neither the shortcut nor the hint. */
function artboardRow(b: RailBoard, count: number, active: boolean, readOnly: boolean): string {
  const n = escape(b.name);
  const score = b.audit ? `<span class="design-score-pill" aria-label="${scoreLabel(b.audit.score)}" title="${scoreLabel(b.audit.score)}">${scoreHtml(b.audit.score)}</span>` : '<span class="design-score-pill" data-pending="true" aria-label="Not audited yet" title="This artboard has not been audited yet">—</span>';
  return `<button type="button" class="design-artboard-row" data-design="focus-board" data-board="${n}" aria-label="${escape(artboardRowLabel(b, count))}" aria-current="${active}"${readOnly ? '' : ' aria-keyshortcuts="F2 Shift+F10"'} title="${n} · ${b.width}px${readOnly ? '' : ' · F2 or right-click to rename'}"><span class="design-board-item-name" title="${n}"><span aria-hidden="true">${icon('board')}</span>${n}</span>${score}<small class="design-comment-count"${count ? ` aria-label="${count} open comment${count === 1 ? '' : 's'}"` : ' aria-hidden="true"'}>${count ? `${count} ${icon('chat')}` : ''}</small></button>`;
}

/** A listed board the Studio could not read (not UTF-8, too large, unreadable). */
export type BrokenBoard = { name: string; error: string };
/** A broken board's placeholder in the docked grid (design-canvas.ts `syncBrokenTiles`), laid out as a board of
 *  this size so it takes a cell like any other: the warning icon, its name and "Preview unavailable · <reason>", as the
 *  thread card says it. */
export const BROKEN_TILE_WIDTH = 1280, BROKEN_TILE_HEIGHT = 760;
export const brokenTileReason = (error: string): string => stripInvisible(error).trim().slice(0, 160) || 'This board could not be shown.';
export function brokenTileHtml({ name, error }: BrokenBoard): string {
  const n = escape(name), reason = escape(brokenTileReason(error));
  return `<div class="design-broken-tile-note"><span class="design-broken-icon" data-state-tone="near" aria-hidden="true">${icon('alert')}</span><span class="design-broken-tile-name" title="${n}">${n}</span><span class="design-broken-tile-text" title="${reason}">Preview unavailable · ${reason}</span></div>`;
}
/** A broken board's calm rail row: its name, an `Unreadable` pill (the reason in its title) and a Delete button. */
function brokenRow({ name, error }: BrokenBoard): string {
  const n = escape(name), reason = escape(stripInvisible(error).slice(0, 300));
  return `<div class="design-artboard-item" data-board-error="true" title="${n} is unreadable: ${reason}"><span class="design-artboard-row design-artboard-broken" role="group" aria-label="${n}, unreadable" title="${n} is unreadable: ${reason}"><span class="design-broken-icon" aria-hidden="true">${icon('alert')}</span><span class="design-board-item-name" title="${n}">${n}</span><span class="design-broken-pill" title="${reason}">Unreadable</span></span><button type="button" class="design-artboard-delete" data-design="delete-broken" data-board="${n}" aria-label="Delete ${n} (unreadable)" title="Delete ${n}">${icon('trash')}</button></div>`;
}
/** The delete confirmation's honest copy: deleting a board also deletes every comment on it (open or resolved); Undo
 *  brings both back. */
export function deleteBoardPrompt(name: string, comments: number): string {
  const count = Math.max(0, Math.floor(comments));
  return count ? `Delete ${name} and its ${count} comment${count === 1 ? '' : 's'}?` : `Delete ${name}?`;
}
/** The rail's sections: `thread` marks this thread's own (headed "This thread" and its count). Boards that could not be
 *  read (`broken`) follow in their own section, so a damaged board can be deleted from the Studio. `readOnly` (an
 *  archived thread, an unverified checkout): the rows offer no rename shortcut or hint. */
export function boardListHtml(
  groups: RailSection[],
  showGroups: boolean,
  openCounts: ReadonlyMap<string, number>,
  activeName: string | undefined,
  broken: readonly BrokenBoard[] = [],
  confirmDelete = '',
  commentCounts: ReadonlyMap<string, number> = new Map(),
  readOnly = false,
): string {
  const sections = groups.map(({ label, thread, items }) => `<section${thread ? ' data-thread-boards' : ''}>${showGroups ? `<h3>${thread ? `${escape(stripInvisible(label))} <span class="design-group-count">${items.length}</span>` : escape(stripInvisible(label))}</h3>` : ''}${items.map(b => {
    const n = escape(b.name), confirming = confirmDelete === b.name;
    const row = artboardRow(b, openCounts.get(b.name) ?? 0, activeName === b.name, readOnly);
    if (confirming) {
      return `<div class="design-artboard-item" data-confirm-delete="true" data-board="${n}">${row}<div class="design-artboard-confirm" role="group" aria-label="Confirm delete ${n}"><span class="design-artboard-confirm-text">${escape(deleteBoardPrompt(b.name, commentCounts.get(b.name) ?? 0))}</span><div class="design-artboard-confirm-actions"><button type="button" class="ds-btn" data-design="cancel-delete-board" data-board="${n}" aria-label="Cancel deleting ${n}">Cancel</button><button type="button" class="ds-btn design-artboard-confirm-delete" data-design="confirm-delete-board" data-board="${n}" aria-label="Confirm delete ${n}">Delete</button></div></div></div>`;
    }
    return `<div class="design-artboard-item">${row}<div class="design-artboard-item-actions"><button type="button" class="design-artboard-full" data-design="full-view-board" data-board="${n}" aria-label="Open full view: ${n}" title="Open ${n} in full view">${icon('expand')}</button><button type="button" class="design-artboard-more" data-design="row-menu" data-board="${n}" aria-label="More actions: ${n}" aria-haspopup="menu" title="More actions">${icon('more')}</button></div><button type="button" class="design-artboard-delete-proxy" data-design="delete-board" data-board="${n}" aria-label="Delete ${n}" tabindex="-1" hidden></button></div>`;
  }).join('')}</section>`).join('');
  return broken.length ? `${sections}<section data-broken-boards>${showGroups || groups.length ? '<h3>Unreadable</h3>' : ''}${broken.map(brokenRow).join('')}</section>` : sections;
}

/* ---------- Artboards list keyboard: one Tab stop, arrows between rows ---------- */

/** A row's one keyboard stop: its focus button, or a broken board's Delete (it has no other control). */
const RAIL_STOP = '[data-design="focus-board"], [data-design="delete-broken"]';
/** A readable row's quick actions (Full View, More): revealed on hover or focus, reached with → from the row. Delete
 *  is in the More menu; the row keeps a hidden Delete button that the menu, the Delete key and the lock all drive. */
const RAIL_ACTION = '.design-artboard-item-actions button';
const visibleIn = (el: HTMLElement): boolean => el.getClientRects().length > 0 && getComputedStyle(el).visibility !== 'hidden';

/** The Artboards list takes one Tab stop (a roving tabindex): the focused row, else the active board's, else the first.
 *  The rows' quick actions leave the Tab order; a delete confirmation's buttons stay in it. Call after every render. */
export function syncRailTabStops(list: HTMLElement): void {
  const stops = [...list.querySelectorAll<HTMLElement>(RAIL_STOP)];
  const active = document.activeElement;
  const focused = active && list.contains(active) ? stops.find(el => (el.closest('.design-artboard-item') ?? el).contains(active)) : undefined;
  const current = focused ?? stops.find(el => el.getAttribute('aria-current') === 'true') ?? stops[0];
  for (const stop of stops) stop.tabIndex = stop === current ? 0 : -1;
  for (const action of list.querySelectorAll<HTMLElement>(RAIL_ACTION)) action.tabIndex = -1;
}

/** ↑/↓ (Home/End) move between rows, carrying the Tab stop; → enters a row's revealed quick actions and ← leaves them;
 *  Delete or Backspace on a row asks to delete its board (its Delete button's click). True when the key was handled. */
export function railKeydown(list: HTMLElement, event: KeyboardEvent): boolean {
  if (event.altKey || event.ctrlKey || event.metaKey) return false;
  const target = event.target as HTMLElement, stops = [...list.querySelectorAll<HTMLElement>(RAIL_STOP)];
  const item = target.closest<HTMLElement>('.design-artboard-item');
  const row = item?.querySelector<HTMLElement>(RAIL_STOP) ?? null;
  const actions = item ? [...item.querySelectorAll<HTMLElement>(RAIL_ACTION)].filter(visibleIn) : [];
  const move = (to: HTMLElement | undefined): boolean => {
    if (!to) return true;
    for (const stop of stops) stop.tabIndex = stop === to ? 0 : -1;
    to.focus({ preventScroll: false });
    return true;
  };
  const at = row ? stops.indexOf(row) : -1;
  if (at < 0 || !(target === row || actions.includes(target))) return false;
  switch (event.key) {
    case 'ArrowDown': return move(stops[Math.min(stops.length - 1, at + 1)]);
    case 'ArrowUp': return move(stops[Math.max(0, at - 1)]);
    case 'Home': return move(stops[0]);
    case 'End': return move(stops[stops.length - 1]);
    case 'ArrowRight': {
      if (target === row) { actions[0]?.focus({ preventScroll: true }); return true; }
      const next = actions[actions.indexOf(target) + 1];
      next?.focus({ preventScroll: true });
      return true;
    }
    case 'ArrowLeft': {
      if (target === row) return false;
      const i = actions.indexOf(target);
      (i > 0 ? actions[i - 1] : row!).focus({ preventScroll: true });
      return true;
    }
    case 'Delete': case 'Backspace': {
      if (target !== row) return false;
      const remove = item!.querySelector<HTMLButtonElement>('[data-design="delete-board"], [data-design="delete-broken"]');
      if (remove && !remove.disabled) remove.click();
      return true;
    }
    default: return false;
  }
}

/** The boards a checkout read could not load, and the failure toasts already shown: one per board and failure (its
 *  revision and message), so a persistently unreadable board never toasts again on every refresh. Reset per checkout. */
export function createBrokenBoards() {
  let current: BrokenBoard[] = [], next: BrokenBoard[] = [];
  const shown = new Map<string, string>();
  return {
    all: (): readonly BrokenBoard[] => current,
    /** A read begins: failures it reports replace the last read's once it `settle`s. */
    begin(): void { next = []; },
    /** `name` (listed at `revision`) failed with `error`; true when this failure has not been shown yet. */
    report(name: string, revision: string, error: string): boolean {
      next.push({ name, error });
      const key = `${revision}\n${error}`;
      if (shown.get(name) === key) return false;
      shown.set(name, key);
      return true;
    },
    settle(): void {
      current = next;
      for (const name of [...shown.keys()]) if (!current.some(b => b.name === name)) shown.delete(name);
    },
    has: (name: string): boolean => current.some(b => b.name === name),
    reset(): void { current = []; next = []; shown.clear(); },
  };
}

/* ---------- History tab ---------- */

const STYLE_BLOCK = /<style\b[^>]*>[\s\S]*?<\/style\s*>/gi, STYLE_ATTR = /\sstyle\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/gi;
/** The HTML without its styles (`<style>` blocks and `style` attributes), and that again without its text. */
const unstyled = (html: string): string => html.replace(STYLE_BLOCK, '').replace(STYLE_ATTR, '');
const skeleton = (html: string): string => unstyled(html).replace(/>[^<]*</g, '><');
const themeName = (theme: unknown): string => theme === 'dark' ? 'Dark' : theme === 'light' ? 'Light' : 'the preview';

/** A short label for one undo step ("Resized hero.html", "Edited text in home.html"), from what the step changes. */
export function historyLabel(entry: HistoryEntry, comments: readonly DesignComment[] = [], kept?: ReadonlySet<number>): string {
  if (entry.label) return stripInvisible(entry.label);
  const name = stripInvisible(entry.name);
  const ref = (board: string) => `${commentStepRef(entry, comments, kept)} on ${stripInvisible(board)}${commentStepSnippet(entry, comments)}`;
  if (entry.commentDraft) return `Discarded a comment on ${stripInvisible(entry.commentDraft.pick.artboard)}`;
  if (entry.deletedComment) return `Deleted ${ref(entry.deletedComment.artboard)}`;
  if (entry.addedComment) return `Added ${ref(entry.addedComment.artboard)}`;
  if (entry.commentStatus) return `${entry.commentStatus.after === 'resolved' ? 'Resolved' : 'Reopened'} ${ref(entry.commentStatus.artboard)}`;
  if (entry.commentEdit) return `${entry.commentEdit.kind === 'reply' ? 'Replied to' : 'Edited'} ${ref(entry.commentEdit.artboard)}`;
  if (entry.deletedBoard) return `Deleted ${stripInvisible(entry.deletedBoard.name)}`;
  if (entry.renamedBoard) return `Renamed ${stripInvisible(entry.renamedBoard.from)} to ${stripInvisible(entry.renamedBoard.to)}`;
  if (entry.beforeHtml !== undefined || entry.afterHtml !== undefined) {
    const before = entry.beforeHtml ?? '', after = entry.afterHtml ?? '';
    if (unstyled(before) === unstyled(after)) return `Restyled ${name}`;
    return skeleton(before) === skeleton(after) ? `Edited text in ${name}` : `Edited ${name}`;
  }
  const patches = [...entry.patchAfter?.values() ?? []];
  const names = new Set([...entry.patchBefore?.keys() ?? [], ...entry.patchAfter?.keys() ?? []]);
  const who = names.size > 1 ? `${names.size} boards` : stripInvisible([...names][0] ?? entry.name);
  const changed = (field: typeof placementFields[number]) => patches.some(patch => field in patch);
  if (changed('width')) return `Resized ${who}`;
  if (changed('theme')) return `Set ${who} to ${themeName(patches.find(patch => 'theme' in patch)?.theme)} theme`;
  if (changed('group')) return `Regrouped ${who}`;
  if (changed('x') || changed('y')) return `Moved ${who}`;
  return `Changed ${name}`;
}

/** The comment a step names: its id (deleted, posted, re-statused or edited comment), else undefined. */
const commentStepId = (entry: HistoryEntry): string | undefined =>
  entry.deletedComment?.id ?? entry.addedComment?.id ?? entry.commentStatus?.id ?? entry.commentEdit?.id;
/** The number a deleted comment had (`commentIndex` + 1), or 0. */
const deletedNumber = (entry: HistoryEntry): number => entry.deletedComment && entry.commentIndex !== undefined ? entry.commentIndex + 1 : 0;
/** The numbers deleted comments may keep in History: ones no comment holds now and only one deleted comment had, so two
 *  rows never name different comments with one number (the comments after a deleted one move up a number). */
export function keptCommentNumbers(entries: readonly HistoryEntry[], comments: readonly DesignComment[]): Set<number> {
  const live = new Set(comments.map(c => c.id)), owners = new Map<number, Set<string>>();
  for (const entry of entries) {
    const number = deletedNumber(entry);
    if (!number || live.has(entry.deletedComment!.id) || number <= comments.length) continue;
    owners.set(number, (owners.get(number) ?? new Set()).add(entry.deletedComment!.id));
  }
  return new Set([...owners].filter(([, ids]) => ids.size === 1).map(([number]) => number));
}
/** "comment 2" with the pin number it has now (`commentNumber`); a deleted one keeps the number it had when deleted
 *  (`commentIndex`) while that number is `kept` (by default: while no comment holds it); "a comment" otherwise. */
function commentStepRef(entry: HistoryEntry, comments: readonly DesignComment[], kept: ReadonlySet<number> = keptCommentNumbers([entry], comments)): string {
  const id = commentStepId(entry), live = id ? commentNumber(comments, id) : 0;
  const removed = live ? 0 : deletedNumber(entry);
  const number = live || (kept.has(removed) ? removed : 0);
  return number ? `comment ${number}` : 'a comment';
}
/** `: “Tighten the hero…”`: a short quote of the comment's text now (or as the step kept it), so two steps apart. */
function commentStepSnippet(entry: HistoryEntry, comments: readonly DesignComment[]): string {
  const id = commentStepId(entry), live = id ? comments.find(c => c.id === id) : undefined;
  const text = live?.text ?? entry.deletedComment?.text ?? entry.addedComment?.text ?? (entry.commentEdit?.kind === 'edit' ? entry.commentEdit.after : '');
  const snippet = commentSnippet(text ?? '');
  return snippet ? `: \u201c${snippet}\u201d` : '';
}

/** "just now", "4 min ago", "2 h ago", "3 d ago". */
export function relativeTime(at: number, now: number): string {
  const seconds = Math.max(0, Math.round((now - at) / 1000));
  if (seconds < 45) return 'just now';
  const minutes = Math.max(1, Math.round(seconds / 60));
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  return hours < 24 ? `${hours} h ago` : `${Math.round(hours / 24)} d ago`;
}

/** One History row: an undo step (`current` is the newest applied one, `undone` can be redone), or an agent's write. */
export type HistoryRow =
  | { kind: 'step'; state: 'current' | 'done' | 'undone'; entry: HistoryEntry; label: string; at: number }
  | { kind: 'agent'; write: AgentWrite; label: string; at: number };

/** Every step and agent write, newest first: the undo stack, the undone steps after it, and the agent writes by time. */
export function historyRows(undo: readonly HistoryEntry[], redo: readonly HistoryEntry[], agent: readonly AgentWrite[], comments: readonly DesignComment[] = []): HistoryRow[] {
  const kept = keptCommentNumbers([...undo, ...redo], comments);
  const steps: { row: HistoryRow; rank: number }[] = [
    ...undo.map((entry, i) => ({ entry, state: i === undo.length - 1 ? 'current' as const : 'done' as const })),
    ...[...redo].reverse().map(entry => ({ entry, state: 'undone' as const })),
  ].map(({ entry, state }, rank) => ({ rank, row: { kind: 'step', state, entry, label: historyLabel(entry, comments, kept), at: entry.at ?? 0 } }));
  const writes = agent.map((write, i) => ({ rank: i, row: { kind: 'agent' as const, write, label: `Agent updated ${stripInvisible(write.name)}`, at: write.at } }));
  // Newest first by time; steps keep their stack order (and agent writes theirs) within one millisecond.
  return [...steps, ...writes].sort((a, b) => b.row.at - a.row.at || b.rank - a.rank).map(({ row }) => row);
}

/** The History tab's list (or its empty state). Rows are buttons (`data-history="step"`, index into `rows`); an agent's
 *  write offers Restore (`data-history="restore"`). `busy` (a step runs) or `readOnly` marks them unavailable. */
export function historyPanelHtml(rows: readonly HistoryRow[], now: number, busy: boolean, readOnly: boolean): string {
  if (!rows.length) {
    return `<div class="design-history-empty"><span class="design-history-empty-icon" aria-hidden="true">${icon('clock')}</span><strong>No history yet</strong><p>Your edits and comments in the Studio, and changes agents make while it is open, show here.</p></div>`;
  }
  // aria-disabled, never `disabled`: a row keeps keyboard focus while the step it started runs.
  const disabled = busy || readOnly ? ' aria-disabled="true"' : '';
  const time = (at: number) => `<time class="design-history-time" datetime="${new Date(at).toISOString()}" title="${escape(new Date(at).toLocaleString())}">${relativeTime(at, now)}</time>`;
  const items = rows.map((row, i) => {
    const label = escape(row.label);
    if (row.kind === 'agent') {
      return `<li class="design-history-item" data-kind="agent"><span class="design-history-icon" aria-hidden="true">${icon('bot')}</span><span class="design-history-text"><span class="design-history-label" title="${label}">${label}</span>${time(row.at)}</span><button type="button" class="ds-btn design-history-restore" data-history="restore" data-index="${i}" aria-label="Restore ${escape(stripInvisible(row.write.name))} to before this change"${disabled}>Restore</button></li>`;
    }
    const state = row.state === 'current' ? 'Current' : row.state === 'undone' ? 'Undone' : '';
    const action = row.state === 'current' ? '' : row.state === 'undone' ? ' — redo to here' : ' — undo to here';
    return `<li class="design-history-item" data-kind="step" data-state="${row.state}"><button type="button" class="design-history-step" data-history="step" data-index="${i}"${row.state === 'current' ? ' aria-current="step"' : ''} aria-label="${label}, ${relativeTime(row.at, now)}${action}"${disabled}><span class="design-history-icon" aria-hidden="true">${icon(row.state === 'undone' ? 'redo' : 'undo')}</span><span class="design-history-text"><span class="design-history-label" title="${label}">${label}</span><span class="design-history-meta">${time(row.at)}${state ? `<span class="design-history-state">${state}</span>` : ''}</span></span></button></li>`;
  }).join('');
  return `<ol class="design-history-list" aria-label="Studio history, newest first">${items}</ol>`;
}

/** What the History tab drives (design-canvas-history.ts `StudioHistory`). */
type HistorySource = {
  timeline(): { undo: readonly HistoryEntry[]; redo: readonly HistoryEntry[]; agent: readonly AgentWrite[]; busy: boolean };
  /** The comments now, so comment steps name their pin number and text. */
  comments?(): readonly DesignComment[];
  travelTo(entry: HistoryEntry): Promise<void>;
  restoreAgentWrite(id: number): Promise<boolean>;
};
const HISTORY_TICK_MS = 30_000;

/** The History tab's panel: renders `history` while shown (and its relative times every 30 s), keeps keyboard focus on
 *  the same row across renders, steps undo/redo to a clicked step and restores a clicked agent write. */
export function createHistoryPanel(panel: HTMLElement, history: HistorySource, readOnly: () => boolean) {
  let rows: HistoryRow[] = [], tick: ReturnType<typeof setInterval> | undefined;
  const same = (a: HistoryRow, b: HistoryRow): boolean => a.kind === 'step' ? b.kind === 'step' && a.entry === b.entry : b.kind === 'agent' && a.write.id === b.write.id;
  const buttons = () => [...panel.querySelectorAll<HTMLButtonElement>('.design-history-list button')];
  function render(): void {
    if (panel.hidden) return;
    const focused = panel.contains(document.activeElement) ? (document.activeElement as HTMLElement).closest<HTMLElement>('[data-index]') : null;
    const before = focused ? rows[Number(focused.dataset.index)] : undefined, action = focused?.dataset.history;
    const { undo, redo, agent, busy } = history.timeline();
    rows = historyRows(undo, redo, agent, history.comments?.() ?? []);
    panel.innerHTML = historyPanelHtml(rows, Date.now(), busy, readOnly());
    if (!focused) return;
    const index = before ? rows.findIndex(row => same(row, before)) : -1;
    const target = index >= 0 ? panel.querySelector<HTMLElement>(`[data-index="${index}"][data-history="${action}"]`) : null;
    (target ?? panel.querySelector<HTMLElement>('[aria-current="step"]') ?? buttons()[0] ?? panel).focus({ preventScroll: true });
  }
  panel.addEventListener('click', event => {
    const button = (event.target as Element).closest<HTMLElement>('[data-history]');
    const row = button && rows[Number(button.dataset.index)];
    if (!button || !row || button.getAttribute('aria-disabled') === 'true') return;
    event.stopPropagation();
    if (row.kind === 'step') void history.travelTo(row.entry).finally(render);
    else void history.restoreAgentWrite(row.write.id).finally(render);
  });
  panel.addEventListener('keydown', event => {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp' && event.key !== 'Home' && event.key !== 'End') return;
    const all = buttons(), at = all.indexOf(document.activeElement as HTMLButtonElement);
    if (at < 0) return;
    event.preventDefault(); event.stopPropagation();
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? all.length - 1 : Math.min(all.length - 1, Math.max(0, at + (event.key === 'ArrowDown' ? 1 : -1)));
    all[next]?.focus({ preventScroll: true });
  });
  return {
    render,
    /** The tab shows or hides: render now and keep the relative times current while it shows. */
    shown(on: boolean): void {
      clearInterval(tick); tick = undefined;
      if (!on) return;
      render();
      tick = setInterval(() => { if (panel.isConnected && !panel.hidden) render(); else { clearInterval(tick); tick = undefined; } }, HISTORY_TICK_MS);
    },
  };
}

/* ---------- Name field: New artboard and Rename ---------- */

/** The longest artboard file stem (`<stem>.html`), as native `design::validate_name` allows. */
export const BOARD_STEM_MAX = 64;
/** What the user typed, as a file stem: trimmed, a typed `.html` dropped. */
export const boardStem = (value: string): string => value.trim().replace(/\.html$/i, '');
/** Why `stem` cannot name an artboard file, or null when it can (native rules: ASCII letters, digits, `.`, `_`, `-`;
 *  1–64 characters; no leading or trailing `.` and no `..`). */
export function boardNameError(stem: string): string | null {
  if (!stem) return 'Enter a name for the artboard.';
  if (stem.length > BOARD_STEM_MAX) return `Use at most ${BOARD_STEM_MAX} characters.`;
  if (/[^A-Za-z0-9._-]/.test(stem)) return 'Use only letters, digits, “.”, “_” and “-”.';
  if (stem.startsWith('.') || stem.endsWith('.') || stem.includes('..')) return 'A name cannot start or end with “.” or contain “..”.';
  return null;
}

export type NameFieldRequest = {
  /** The control it opens from: placed below it (over it with `overlay`, as an inline row edit), focus returns to it. */
  anchor: HTMLElement; overlay?: boolean;
  /** A region the field must not cover (the Artboards rail's names): a field that would overlap it opens beside it. */
  avoid?: () => HTMLElement | null;
  /** Where focus goes once `submit` succeeded and `anchor` is hidden by then (the empty state's button, once a board
   *  exists): the created board's row, say, so focus never drops to the page. */
  focusCreated?: (stem: string) => HTMLElement | null | undefined;
  title: string; value: string; confirm: string;
  /** A refusal known before any call (an invalid or taken name), shown inline. */
  validate(stem: string): string | null;
  /** Creates or renames; resolves to the host's refusal (shown inline, the field stays open) or null when done. */
  submit(stem: string): Promise<string | null>;
};
const NAME_FIELD_WIDTH = 264, NAME_FIELD_MARGIN = 4;

/** One inline name field for the Studio (New artboard, Rename): prefilled and selected; Enter confirms and Escape
 *  cancels (both ignore IME composition keys, `isImeKey`); Tab stays inside it while it is open; refusals show inline;
 *  a click outside cancels. */
/** A field placed under the toolbar drops below the Studio's panel tabs it would cover (Inspect, Comments, System),
 *  so they stay readable and clickable; it stays put when there is no room below them. */
function clearOfTabs(root: HTMLElement, box: { left: number; top: number; width: number; height: number }): number {
  let top = box.top;
  for (const tabs of root.querySelectorAll<HTMLElement>('[role="tablist"]')) {
    const r = tabs.getBoundingClientRect();
    if (!r.width || !r.height) continue;
    const overlaps = box.left < r.right && r.left < box.left + box.width && top < r.bottom && r.top < top + box.height;
    if (overlaps && r.bottom + NAME_FIELD_MARGIN + box.height <= window.innerHeight - NAME_FIELD_MARGIN) top = r.bottom + NAME_FIELD_MARGIN;
  }
  return top;
}
/** The field's left edge, moved beside `avoid` (just past its right edge) when the field would cover it and there is
 *  room there; unchanged otherwise. */
export function besideAvoided(avoid: HTMLElement | null | undefined, box: { left: number; top: number; width: number; height: number }): number {
  const r = avoid?.getBoundingClientRect();
  if (!r || !r.width || !r.height) return box.left;
  const overlaps = box.left < r.right && r.left < box.left + box.width && box.top < r.bottom && r.top < box.top + box.height;
  const beside = r.right + NAME_FIELD_MARGIN;
  return overlaps && beside + box.width <= window.innerWidth - NAME_FIELD_MARGIN ? beside : box.left;
}
export function createNameField(root: HTMLElement) {
  let form: HTMLFormElement | null = null, request: NameFieldRequest | null = null, busy = false;
  const errorId = `design-name-error-${crypto.randomUUID()}`, inputId = `design-name-input-${crypto.randomUUID()}`;
  function place(): void {
    if (!form || !request) return;
    const anchor = request.anchor.getBoundingClientRect(), width = Math.min(window.innerWidth - NAME_FIELD_MARGIN * 2, Math.max(NAME_FIELD_WIDTH, request.overlay ? anchor.width : 0));
    form.style.width = `${width}px`;
    const height = form.offsetHeight;
    const below = request.overlay ? anchor.top : anchor.bottom + NAME_FIELD_MARGIN;
    const top = below + height <= window.innerHeight - NAME_FIELD_MARGIN ? below : Math.max(NAME_FIELD_MARGIN, anchor.top - height - NAME_FIELD_MARGIN);
    const start = request.overlay ? anchor.left : anchor.right - width;
    const left = besideAvoided(request.avoid?.(), { left: Math.min(window.innerWidth - width - NAME_FIELD_MARGIN, Math.max(NAME_FIELD_MARGIN, start)), top, width, height });
    form.style.left = `${left}px`;
    form.style.top = `${request.overlay ? top : clearOfTabs(root, { left, top, width, height })}px`;
  }
  function showError(text: string | null): void {
    if (!form) return;
    const error = form.querySelector<HTMLElement>('.design-name-error')!, input = form.querySelector('input')!;
    error.textContent = text ?? '';
    error.hidden = !text;
    input.setAttribute('aria-invalid', String(!!text));
    place();
  }
  function setBusy(on: boolean): void {
    busy = on;
    if (!form) return;
    form.toggleAttribute('aria-busy', on);
    form.querySelector('input')!.readOnly = on;
    for (const button of form.querySelectorAll('button')) button.disabled = on;
  }
  /** On screen, so focusable: connected and laid out (a `hidden` or display:none ancestor leaves it no rects). */
  const shown = (el: HTMLElement | null | undefined): el is HTMLElement => !!el?.isConnected && el.getClientRects().length > 0;
  function close(restoreFocus = false, created?: HTMLElement | null): void {
    if (!form) return;
    const anchor = request?.anchor, hadFocus = form.contains(document.activeElement);
    form.remove(); form = null; request = null; busy = false;
    root.removeAttribute('data-naming');
    document.removeEventListener('pointerdown', outside, true);
    window.removeEventListener('resize', place);
    // Focus returns to the control the field opened from, or to the board it created once that control is gone (the
    // empty state's button, hidden as soon as a board exists): never to the page behind the Studio.
    const back = shown(anchor) ? anchor : shown(created) ? created : undefined;
    if ((restoreFocus || hadFocus) && back) back.focus({ preventScroll: true });
  }
  function outside(event: PointerEvent): void {
    if (form && !busy && !form.contains(event.target as Node)) close();
  }
  /** The dialog's Tab stops as they are now: its input, then its enabled buttons (a busy field has the input alone). */
  function tabStops(): HTMLElement[] {
    return form ? [form.querySelector('input')!, ...form.querySelectorAll<HTMLButtonElement>('button')].filter(el => !el.disabled) : [];
  }
  /** Moves focus one stop on (or back) inside the open dialog, wrapping at its ends. */
  function tabTo(step: 1 | -1): void {
    const all = tabStops(), at = all.indexOf(document.activeElement as HTMLElement);
    (at < 0 ? (step > 0 ? all[0] : all.at(-1)) : all[(at + step + all.length) % all.length])?.focus({ preventScroll: true });
  }
  async function confirm(): Promise<void> {
    if (!form || !request || busy) return;
    const current = request, stem = boardStem(form.querySelector('input')!.value);
    const invalid = current.validate(stem);
    if (invalid) { showError(invalid); return; }
    setBusy(true);
    let refusal: string | null;
    try { refusal = await current.submit(stem); } catch (error) { refusal = String((error as Error)?.message ?? error); }
    if (request !== current) return;
    setBusy(false);
    if (!refusal) { close(false, current.focusCreated?.(stem)); return; }
    showError(refusal);
    const input = form?.querySelector('input');
    input?.focus({ preventScroll: true }); input?.select();
  }
  function open(next: NameFieldRequest): void {
    close();
    request = next;
    form = document.createElement('form');
    form.className = 'design-name-field';
    form.noValidate = true;
    form.setAttribute('role', 'dialog');
    form.setAttribute('aria-label', next.title);
    form.innerHTML = `<label class="design-name-label" for="${inputId}">${escape(next.title)}</label><div class="design-name-row"><input id="${inputId}" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" maxlength="${BOARD_STEM_MAX + 5}" aria-describedby="${errorId}" aria-invalid="false"><span class="design-name-ext" aria-hidden="true">.html</span></div><p class="design-name-error" id="${errorId}" role="alert" hidden></p><div class="design-name-actions"><button type="button" class="ds-btn" data-name-action="cancel">Cancel</button><button type="submit" class="ds-btn-primary">${escape(next.confirm)}</button></div>`;
    const input = form.querySelector('input')!;
    input.value = next.value;
    form.addEventListener('submit', event => { event.preventDefault(); void confirm(); });
    form.querySelector('[data-name-action="cancel"]')!.addEventListener('click', () => close(true));
    form.addEventListener('keydown', event => {
      if (isImeKey(event)) return;
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); if (!busy) close(true); return; }
      if (event.key === 'Enter' && event.target === input) { event.preventDefault(); event.stopPropagation(); void confirm(); return; }
      // Tab stays in the dialog: its last stop wraps round to its first (Shift+Tab the other way), so the open field
      // never leaves the keyboard on the page behind it.
      if (event.key === 'Tab') { event.preventDefault(); event.stopPropagation(); tabTo(event.shiftKey ? -1 : 1); return; }
      // Typing a name never reaches the canvas shortcuts (V, H, M, C, Space, ⌘Z).
      event.stopPropagation();
    });
    // A keystroke clears a refusal it may have fixed.
    input.addEventListener('input', () => { if (!form?.querySelector<HTMLElement>('.design-name-error')!.hidden) showError(null); });
    root.append(form);
    // The boards' quick-action strips stay hidden while a name is typed (design-canvas.css), so the field never sits over
    // half a strip or reads as one with it.
    root.setAttribute('data-naming', '');
    place();
    document.addEventListener('pointerdown', outside, true);
    window.addEventListener('resize', place);
    input.focus({ preventScroll: true });
    input.select();
  }
  return { open, close, isOpen: (): boolean => !!form, place };
}

/** The Studio's own Undo toast: a short notice at the bottom centre of the stage (over the canvas, never over the rails,
 *  Quick style or the tool dock), with an Undo button. It goes when its Undo, or any undo or redo, runs, when another
 *  replaces it, or after `holdMs` (held while hovered or focused). The text is announced by the Studio's live region. */
export const STAGE_TOAST_HOLD_MS = 6000;
/** The ". Press ⌘Z to undo" tail of an undoable announcement. The toast never shows it: its Undo button says it (with
 *  the shortcut in its tooltip), and a toast that drops the tail only when it overflows keeps the long text after the
 *  stage narrows. */
const UNDO_TAIL = /\.\s+Press\s.+\sto undo$/;
/** `message` without its undo tail ("Comment draft discarded"), the text the toast shows. */
export const shortToastText = (message: string): string => message.replace(UNDO_TAIL, '');
export function createStageToast(stage: HTMLElement, undo: () => void, holdMs = STAGE_TOAST_HOLD_MS) {
  const toast = document.createElement('div');
  toast.className = 'design-stage-toast';
  toast.hidden = true;
  toast.innerHTML = '<span class="design-stage-toast-text"></span><button type="button" class="design-stage-toast-undo">Undo</button>';
  const text = toast.querySelector<HTMLElement>('.design-stage-toast-text')!, button = toast.querySelector<HTMLButtonElement>('button')!;
  stage.append(toast);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const hideLater = (delay: number): void => {
    clearTimeout(timer);
    timer = setTimeout(() => { if (toast.matches(':hover, :focus-within')) hideLater(1200); else hide(); }, delay);
  };
  function hide(): void {
    clearTimeout(timer); timer = undefined;
    if (toast.hidden) return;
    // Focus on the toast's button returns to the canvas rather than dropping to the page.
    const refocus = toast.contains(document.activeElement);
    toast.hidden = true;
    if (refocus) stage.querySelector<HTMLElement>('.design-viewport')?.focus({ preventScroll: true });
  }
  function show(message: string, undoTitle: string): void {
    // The name stays "Undo" (the toolbar's Undo keeps its "Undo (⌘Z)" name); the shortcut is in the tooltip.
    button.title = undoTitle;
    toast.hidden = false;
    // Always the short text: the live region announces the whole message, and a resize never leaves a cut-off tail.
    text.textContent = shortToastText(message);
    text.title = text.textContent;
    hideLater(holdMs);
  }
  button.addEventListener('click', () => { hide(); undo(); });
  return { show, hide, element: toast, visible: (): boolean => !toast.hidden };
}
export type StageToast = ReturnType<typeof createStageToast>;
