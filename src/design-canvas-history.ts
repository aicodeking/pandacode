/* Design Studio history and persistence: the undo/redo stack, the queued `canvas.json` placement writes (batched,
 * retried after a failure, replayed over a read that overlapped them, and checked against the placement they expect
 * so a conflicting undo refreshes instead of overwriting), and the edits that save through them (a placement change,
 * a new or duplicated artboard). design-canvas.ts owns the boards, the camera and the frames, and reaches all of it
 * through `StudioHistoryHost`. */
import { artboardWidth } from './design-tokens.ts';
import { errorText } from './error-text.ts';
import { canonicalBoardPlacements, matchesPlacement, placementFields, PLACEMENT_CONFLICT } from './design-studio-types.ts';
import type { Artboard, BoardPlacement, BoardPlacementPatch, CanvasRepackResult, CanvasState, DesignComment, StudioPanelTab } from './design-studio-types';
import type { CommentEditStep, CommentSaveResult, CommentsPanel } from './design-canvas-panels.ts';
import { applyPlacementPatch, canApplyHtmlSave, placementPatch, type Board, type CommentMutation, type Pick } from './design-canvas-frames.ts';
import type { BoardTheme } from './design-board-embed.ts';
import { isArtboardConflict, isBoardGone, isCanvasStale as isStaleMessage } from './design-errors.ts';

/** The checkout a Studio view reads and writes (design-canvas.ts `DesignContext`, plus the checkout id it last read). */
export type HistoryContext = { projectId: string; sessionId: string | null; checkoutKey?: string; checkoutId?: string };
/** A board theme step's view-only theme state (Full View's card themes, per-board overrides of the toolbar preview).
 *  The toolbar preview itself is view-only and never a step. */
export type PreviewThemeHistory = {
  beforeViewThemes?: ReadonlyMap<string, BoardTheme>; afterViewThemes?: ReadonlyMap<string, BoardTheme>;
  beforeBoardOverrides?: ReadonlySet<string>; afterBoardOverrides?: ReadonlySet<string>;
  fullViewOpenId?: number;
};
export type HistoryEntry = PreviewThemeHistory & {
  name: string; beforeHtml?: string; afterHtml?: string;
  /** When the step was recorded (set by `record`), and a label that overrides the derived one (`historyLabel`). */
  at?: number; label?: string;
  patchBefore?: Map<string, BoardPlacementPatch>; patchAfter?: Map<string, BoardPlacementPatch>;
  deletedComment?: DesignComment; commentIndex?: number; commentDraft?: { pick: Pick; text: string };
  /** The host's undo token for `deletedComment` (or for `addedComment` once undo removed it): the restore sends it back
   *  beside the comment, so the comment gets its provenance back. */
  restoreToken?: string;
  /** The board name signed into the current comment undo token, before any renames. */
  originalCommentArtboard?: string;
  /** A comment the Studio posted: undo deletes it, redo restores it (with any replies it had when undone). */
  addedComment?: DesignComment;
  /** A comment resolved or reopened in the Studio: undo sets `before` back, redo sets `after` again. */
  commentStatus?: CommentStatusStep;
  /** A board the Studio created (Duplicate): undo deletes it through the revision-guarded `design_delete` while it still
   *  holds `html`; redo restores the board, placement and comments from that delete. `revision` is the board's revision as
   *  the Studio last knew it (after its creation, a restore or a rename), so undo never deletes a board that was changed
   *  or replaced under the name since: the host refuses, and the step goes (`travelCreated`). */
  created?: { name: string; html: string; source?: string; removed?: DeletedBoard; revision?: number };
  /** A reply posted or a comment's text edited in the Studio: undo takes the reply away or puts the text back. */
  commentEdit?: CommentEditStep;
  /** A board the Studio deleted: undo writes `html` back under `name` (create-only), restores its placement and the
   *  comments deleted with it; redo deletes it again (revision-guarded) and keeps what it removed then. */
  deletedBoard?: DeletedBoard;
  /** A board the Studio renamed: undo renames `to` back to `from`, redo renames it again. `revision` is the board's
   *  revision under the name it has now (`to` once the rename or a redo applied, `from` once undone), as the rename
   *  returned it or the Studio's own saves moved it: Undo and Redo send it as `expectedModified`, so a board changed or
   *  replaced under that name since is refused by the host rather than renamed (`travelRenamed`). */
  renamedBoard?: { from: string; to: string; revision?: number; boardIdentity?: symbol };
};
/** A deleted board as its undo restores it. `commentIndexes[i]` is where `comments[i]` sat in comments.json, so the undo
 *  puts each back at its place (and number); `commentTokens[i]`, when the host gave one, is its undo token.
 *  `restoreToken` is the board's own undo token from `design_delete`: the create-only write that undoes the delete sends
 *  it, and the host puts back the board's placement and owning thread (never the undoing thread's).
 *  `deletedModified` is the revision the delete checked. `restored` follows the recreated board through History. */
export type DeletedBoard = {
  name: string; html: string; deletedModified: number; placement?: BoardPlacement; comments: DesignComment[];
  commentIndexes?: number[]; commentTokens?: (string | undefined)[]; restoreToken?: string;
  restored?: { name: string; modified: number };
};
/** `removed` with what a board `design_delete` reported, `{ restoreToken, comments: [{ ...comment, index, restoreToken }] }`:
 *  the board's undo token, and the comments the host removed (each with its index and own token) in place of the ones
 *  read before the call. An older host's `null`, or a malformed result, keeps `removed` as read. */
function withBoardDeleteResult(removed: DeletedBoard, raw: unknown): DeletedBoard {
  if (!raw || typeof raw !== 'object') return removed;
  const { restoreToken, comments } = raw as { restoreToken?: unknown; comments?: unknown };
  const token = typeof restoreToken === 'string' && restoreToken ? { restoreToken } : {};
  const reported = Array.isArray(comments) && comments.every(c => c && typeof c === 'object' && typeof (c as DesignComment).id === 'string' && (c as DesignComment).artboard === removed.name)
    ? (comments as DesignComment[]).map(restorableComment) : undefined;
  if (!reported) return { ...removed, ...token };
  return {
    ...removed, ...token,
    comments: reported.map(own => own.comment),
    commentIndexes: reported.map((own, i) => own.index ?? removed.commentIndexes?.[removed.comments.findIndex(c => c.id === own.comment.id)] ?? i),
    commentTokens: reported.map(own => own.restoreToken),
  };
}
/** A comment's status change, as one undo step. */
export type CommentStatusStep = { id: string; artboard: string; before: DesignComment['status']; after: DesignComment['status']; statusRestoreToken?: string };
/** The artboard a comment step names (deleted, posted, re-statused or drafted comment), else undefined. */
export function commentStepBoard(entry: HistoryEntry): string | undefined {
  return entry.deletedComment?.artboard ?? entry.addedComment?.artboard ?? entry.commentStatus?.artboard ?? entry.commentEdit?.artboard ?? entry.commentDraft?.pick.artboard;
}
/** A board's comments as a delete removes them, with where each sat in comments.json (`DeletedBoard`). */
function boardComments(all: readonly DesignComment[], name: string): { comments: DesignComment[]; commentIndexes: number[] } {
  const indexes = all.flatMap((c, i) => c.artboard === name ? [i] : []);
  return { comments: structuredClone(indexes.map(i => all[i])), commentIndexes: indexes };
}
/** A comment as a delete reported it: the host flattens `index` and `restoreToken` (its undo token) into the comment.
 *  Returns the comment without them, so the Studio stores and shows only the comment's own fields. */
export function restorableComment(raw: DesignComment): { comment: DesignComment; index?: number; restoreToken?: string } {
  const { index, restoreToken, ...comment } = raw as DesignComment & { index?: unknown; restoreToken?: unknown };
  return {
    comment: comment as DesignComment,
    ...(typeof index === 'number' && Number.isInteger(index) && index >= 0 ? { index } : {}),
    ...(typeof restoreToken === 'string' && restoreToken ? { restoreToken } : {}),
  };
}
/** The host verifies a renamed comment against the original board named in its undo token. */
export function restoreMutation(comment: DesignComment, index?: number, restoreToken?: string, originalArtboard?: string): Extract<CommentMutation, { kind: 'restore' }> & { originalArtboard?: string } {
  return { kind: 'restore', comment: restorableComment(comment).comment, ...(index !== undefined ? { index } : {}), ...(restoreToken ? { restoreToken } : {}), ...(originalArtboard && originalArtboard !== comment.artboard ? { originalArtboard } : {}) };
}
/** `entry` with any undo token or index the host flattened into its deleted or added comment moved onto the entry. */
function withRestoreToken(entry: HistoryEntry): HistoryEntry {
  const raw = entry.deletedComment ?? entry.addedComment;
  if (!raw) return entry;
  const { comment, index, restoreToken } = restorableComment(raw);
  return {
    ...entry,
    ...(entry.deletedComment ? { deletedComment: comment } : { addedComment: comment }),
    ...(entry.commentIndex === undefined && index !== undefined ? { commentIndex: index } : {}),
    ...(restoreToken ? { restoreToken } : {}),
  };
}
/** One queued `canvas.json` write: each board's patch with the sequence and snapshot revision it was queued against. */
export type CanvasWrite = {
  contextKey: string;
  checkoutId?: string;
  expectedModified?: number;
  snapshotGen: number;
  updates: Map<string, { patch: BoardPlacementPatch; seq: number }>;
};
/** A board's HTML another writer (an agent) changed while the Studio was open: the HTML it replaced is kept in memory
 *  only, so the History tab can write it back (`restoreAgentWrite`). */
export type AgentWrite = { id: number; name: string; beforeHtml: string; afterHtml: string; at: number };
/** The writes that overlapped a checkout read: replayed over the canvas it returns (`adoptCanvas`). */
export type CanvasReplay = { contextKey: string; writes: CanvasWrite[] };
const HISTORY_MAX = 100, AGENT_LOG_MAX = 50, CANVAS_SAVE_DELAY_MS = 250;
const NEW_BOARD_HTML = '<!doctype html><html><head><meta name="artboard-width" content="1280"><style>body{margin:0;padding:var(--space-10);background:var(--color-bg);color:var(--color-text);font-family:var(--font-body)}h1{font-size:var(--text-xl)}</style></head><body><h1>Your next idea.</h1><p>Make something worth making.</p></body></html>';

export type StudioHistoryHost = {
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  onCanvasSaved?(projectId: string, boards: string[]): void;
  tool(name: string): HTMLButtonElement;
  boards(): Board[];
  editContext(): HistoryContext | null;
  ipcArgs(context: HistoryContext): Record<string, unknown>;
  keyOf(context: HistoryContext | null): string;
  /** The key of the checkout the host targets now. */
  currentKey(): string;
  viewGen(): number;
  currentView(gen: number): boolean;
  stillTargets(context: HistoryContext): boolean;
  placementSaveChanged(): void;
  historyButtonsChanged?(): void;
  /** An undo or redo is starting, a new step is recorded, or the checkout changed: the Studio's Undo toast (a delete's
   *  notice) goes, since it no longer describes the newest step. */
  toastStale?(): void;
  fail(message: string, error: unknown): void;
  notify(text: string): void;
  announce(text: string): void;
  undoHint: string;
  notes: {
    restoreDraft(pick: Pick | null, text: string): void; render(): void; all(): DesignComment[];
    save: CommentsPanel['save'];
  };
  setTab(tab: StudioPanelTab): void;
  /** `b` now holds `html` as saved (`result`): redraw its frame. */
  rewrite(b: Board, html: string, result: Artboard): void;
  fullViewOpenId?(): number;
  setTheme(viewThemes?: ReadonlyMap<string, BoardTheme>, boardOverrides?: ReadonlySet<string>): void;
  syncTheme(): void;
  refresh(): Promise<void>;
  layout(): void;
  applyTokens(): void;
  measure(b: Board): void;
  syncFrameResidency(): void;
  focusBoard(b: Board): void;
  /** Renames board `from` to `to` on disk (`design_rename`), sending `expectedModified` (the revision the step recorded)
   *  when given, with the Studio's own bookkeeping, recording nothing; throws the host's refusal. Resolves to the stored
   *  new name and the board's revision under it, or null when the view changed. */
  renameBoard(from: string, to: string, expectedModified?: number): Promise<{ name: string; modified: number } | null>;
};

/** The canvas as a save sends it: native `CanvasState` accepts the read-only `corrupt` and `warning` notes but never
 *  stores them, so they are left out rather than echoed back. */
function wireCanvas({ corrupt: _corrupt, warning: _warning, ...canvas }: CanvasState): CanvasState { return canvas; }
type CanvasSaveResponse = string | null | undefined | { modified?: number; warning?: string | null };
function parseCanvasSaveResult(result: CanvasSaveResponse): { modified?: number; warning: string | null } {
  if (typeof result === 'string') return { warning: result || null };
  if (result && typeof result === 'object') {
    return {
      modified: typeof result.modified === 'number' && Number.isFinite(result.modified) ? result.modified : undefined,
      warning: typeof result.warning === 'string' && result.warning ? result.warning : null,
    };
  }
  return { warning: null };
}
/** A step refused because another writer changed a field it guards (thrown here or by the host). */
const isPlacementConflict = (error: unknown): boolean => String((error as { message?: unknown })?.message ?? error).includes(PLACEMENT_CONFLICT);
/** A save refused because `canvas.json` changed on disk (branch switch, external edit) or checkout changed. */
const isCanvasStale = (error: unknown): boolean => isStaleMessage(String((error as { message?: unknown })?.message ?? error));
/** A delta refused because canvas.json already holds the most placements it may (native `check_canvas`, `PLACEMENTS_FULL`). */
const isPlacementCap = (error: unknown): boolean => /Too many canvas placements|already has 100/i.test(String((error as { message?: unknown })?.message ?? error));
export const PLACEMENT_CAP_TEXT = 'Canvas already has 100 placed boards; delete an unused board to place another.';

export function createStudioHistory(host: StudioHistoryHost) {
  let undoStack: HistoryEntry[] = [], redoStack: HistoryEntry[] = [], busy = false, seq = 0;
  const pendingDeletes = new Set<string>();
  /** An edit on a board removed by History waits for that exact deletion to be undone. Then it follows the restore
   *  revision through local writes and renames. A different board taking the same filename never unlocks it. */
  const boardGuards = new WeakMap<HistoryEntry, DeletedBoard | number>();
  /** The rename step Undo or Redo is moving now: `renamed` leaves its two names alone. */
  let renaming: HistoryEntry | undefined;
  let agentLog: AgentWrite[] = [], agentSeq = 0;
  let canvas: CanvasState = { boards: {} };
  let saveTimer: ReturnType<typeof setTimeout> | undefined, canvasWrites = Promise.resolve();
  const inFlight: CanvasWrite[] = [];
  let activeWrite: { entry: CanvasWrite; expectedModified?: number } | undefined;
  let readReplay: CanvasReplay | null = null, canvasSequence = 0, snapshotGen = 0;
  let writeFailures = 0;
  let storedBoardNames = new Set<string>();
  const failedByCheckout = new Map<string, { updates: Map<string, BoardPlacementPatch>; expectedModified?: number }>();
  const knownModifiedByKey = new Map<string, number>();
  const placementKey = (context: HistoryContext) => context.checkoutId ? `id:${context.checkoutId}` : host.keyOf(context);
  /** Every exact name the last board list returned (a board whose listing or read failed included: its file
   *  still holds the name), and the last canvas warning shown, so each shows once. */
  let listedNames = new Set<string>(), canvasWarned = '';
  /** The batch of placement deltas waiting for its timer. A delta save sends only `updates` (the host merges them into
   *  the stored canvas), never the whole in-memory canvas. */
  let pendingCanvas: {
    context: HistoryContext;
    pendingBoardUpdates: Map<string, BoardPlacementPatch>;
    expectedModified?: number;
    snapshotGen: number;
  } | null = null;

  /* ---------- undo and redo ---------- */
  function buttons(): void {
    for (const [name, stack] of [['undo', undoStack], ['redo', redoStack]] as const) host.tool(name).disabled = busy || !!pendingDeletes.size || !stack.length;
    host.historyButtonsChanged?.();
  }
  function record(entry: HistoryEntry): void {
    seq++;
    host.toastStale?.();
    const rename = entry.renamedBoard;
    if (rename) {
      // `renamed` already moved earlier steps that guarded this board to its new name and revision.
      const prior = undoStack.find(({ renamedBoard }) => rename.revision !== undefined
        && renamedBoard?.to === rename.to && renamedBoard.revision === rename.revision)?.renamedBoard;
      rename.boardIdentity = prior?.boardIdentity ?? Symbol();
    }
    undoStack.push({ ...withRestoreToken(entry), at: entry.at ?? Date.now() });
    if (undoStack.length > HISTORY_MAX) undoStack.shift();
    redoStack = [];
    buttons();
  }
  /** Drops steps for missing boards unless History can bring them back. A transient read failure keeps listed steps. */
  function prune(keepListed = false): void {
    const names = new Set(host.boards().map(b => b.name));
    const known = (name: string): boolean => names.has(name) || (keepListed && listedNames.has(name));
    const available = (name: string): boolean => known(name) || pendingDeletes.has(name);
    const removals = new Set([...undoStack, ...redoStack].map(entry => entry.deletedBoard ?? entry.created?.removed));
    const keep = (entry: HistoryEntry): boolean => {
      // A created board's step outlives the board (undo removes it; redo brings it back): `travelCreated` checks it.
      if (entry.created || entry.deletedBoard || entry.renamedBoard) return true;
      const guard = boardGuards.get(entry);
      if (typeof guard === 'object') return removals.has(guard);
      const commentBoard = commentStepBoard(entry);
      if (commentBoard !== undefined) return available(commentBoard);
      if (entry.beforeHtml !== undefined || entry.afterHtml !== undefined) return available(entry.name);
      for (const patches of [entry.patchBefore, entry.patchAfter]) {
        for (const name of patches?.keys() ?? []) if (!available(name)) patches?.delete(name);
      }
      return !!(entry.patchBefore?.size || entry.patchAfter?.size
        || entry.beforeViewThemes?.size || entry.afterViewThemes?.size || entry.beforeBoardOverrides?.size || entry.afterBoardOverrides?.size);
    };
    undoStack = undoStack.filter(keep);
    redoStack = redoStack.filter(keep);
    agentLog = agentLog.filter(write => known(write.name));
    buttons();
  }
  /** A board's document changed under the Studio (an agent's write): its HTML steps no longer apply. Every other step
   *  that names the board (width, theme, position, the preview theme, a deleted comment) still does, so it stays. */
  function forget(name: string): void {
    const stale = (e: HistoryEntry): boolean => e.name === name && typeof boardGuards.get(e) !== 'object'
      && (e.beforeHtml !== undefined || e.afterHtml !== undefined);
    undoStack = undoStack.filter(e => !stale(e)); redoStack = redoStack.filter(e => !stale(e)); buttons();
  }
  /** An outside write replaced `beforeHtml` with `afterHtml` on `name`: one History entry that can restore it. */
  function observeAgentWrite(name: string, beforeHtml: string, afterHtml: string): void {
    agentLog = [...agentLog, { id: ++agentSeq, name, beforeHtml, afterHtml, at: Date.now() }].slice(-AGENT_LOG_MAX);
    buttons();
  }
  /** Undoes or redoes one step at a time until `entry` is the newest applied step. Stops at the first step that does
   *  not apply (a conflict, a busy stack, a board that is unavailable). */
  async function travelTo(entry: HistoryEntry): Promise<void> {
    for (let guard = HISTORY_MAX * 2; guard > 0; guard--) {
      const redo = redoStack.includes(entry);
      if (!redo && (!undoStack.includes(entry) || undoStack.at(-1) === entry)) return;
      const stack = () => (redo ? redoStack : undoStack), before = stack().length, top = stack().at(-1);
      await travel(redo);
      if (stack().length >= before && stack().at(-1) === top) return;
    }
  }
  /** Writes back the HTML an agent's write replaced, through the usual revision-guarded save, as one undoable step. */
  async function restoreAgentWrite(id: number): Promise<boolean> {
    const write = agentLog.find(item => item.id === id);
    if (!write || busy || pendingDeletes.size) return false;
    const b = host.boards().find(board => board.name === write.name), context = host.editContext(), gen = host.viewGen();
    if (!b) { host.notify(`${write.name} is temporarily unavailable; refresh before restoring.`); return false; }
    if (!context) return false;
    if (b.html === write.beforeHtml) { host.announce(`${b.name} already matches that version`); return false; }
    const { html: currentHtml, modified: expectedModified } = b;
    busy = true; buttons();
    try {
      const result = await host.call<Artboard>('design_write', { ...host.ipcArgs(context), name: b.name, html: write.beforeHtml, expectedModified });
      if (!host.currentView(gen)) return false;
      const live = host.boards().find(board => board.name === b.name);
      if (!canApplyHtmlSave(live, expectedModified, result.modified)) { host.notify(`${b.name} changed meanwhile; refresh before restoring.`); return false; }
      host.rewrite(live, write.beforeHtml, result);
      rewritten(live.name, expectedModified, result.modified);
      record({ name: b.name, beforeHtml: currentHtml, afterHtml: write.beforeHtml, label: `Restored ${b.name}` });
      host.announce(`Restored ${b.name} to before the agent's change`);
      return true;
    } catch (error) {
      if (!host.currentView(gen)) return false;
      host.fail('Could not restore the artboard; refreshing the latest version', error);
      await host.refresh();
      return false;
    } finally { if (host.currentView(gen)) { busy = false; buttons(); } }
  }
  async function travel(redo: boolean): Promise<void> {
    host.toastStale?.();
    if (busy || pendingDeletes.size) return;
    const startSeq = seq;
    // A board still listed whose read failed keeps its steps: a transient failure never erases its history.
    prune(true);
    const entry = (redo ? redoStack : undoStack).at(-1);
    if (!entry) return;
    const b = host.boards().find(b => b.name === entry.name), guard = boardGuards.get(entry);
    if (b && typeof guard === 'number' && b.modified !== guard) {
      drop(entry, redo);
      host.notify(`Board changed since — ${redo ? 'redo' : 'undo'} skipped`);
      buttons();
      return;
    }
    // The step names a board that is listed but not loaded right now: leave it in place for when the board loads.
    const missing = unloadedBoard(entry, redo);
    if (missing) { host.notify(`${missing} is temporarily unavailable; refresh before ${redo ? 'redoing' : 'undoing'}.`); return; }
    const context = host.editContext(), gen = host.viewGen();
    if (!context) return;
    busy = true; buttons();
    try {
      if (!await travelEntry(entry, redo, b, context, gen) || !host.currentView(gen)) return;
      const from = redo ? redoStack : undoStack, to = redo ? undoStack : redoStack;
      const idx = from.lastIndexOf(entry);
      if (idx !== -1) {
        from.splice(idx, 1);
        if (seq === startSeq) to.push(entry);
      }
    } catch (error) {
      if (!host.currentView(gen)) return;
      // Another writer changed a field this step guards: the step can never apply, so it goes (as `forget` drops HTML
      // steps an agent's write overtook) and the next press reaches the older steps instead of the same conflict.
      if (isPlacementConflict(error)) drop(entry, redo);
      host.fail('Could not restore edit; refreshing the latest artboard', error);
      await host.refresh();
    } finally { if (host.currentView(gen)) { busy = false; prune(true); } }
  }
  /** The first board `entry` names that is not loaded now (`prune(true)` kept it because it is still listed), else
   *  undefined. A theme-only step names no board. */
  function unloadedBoard(entry: HistoryEntry, redo: boolean): string | undefined {
    const loaded = new Set(host.boards().map(b => b.name));
    // Undoing a creation needs the board only while it is still listed (`travelCreated` drops a step whose board went).
    if (entry.created) return !redo && listedNames.has(entry.created.name) && !loaded.has(entry.created.name) ? entry.created.name : undefined;
    // A rename needs the board under its current name; redoing a delete needs the board (its revision and HTML).
    if (entry.renamedBoard) { const name = redo ? entry.renamedBoard.from : entry.renamedBoard.to; return listedNames.has(name) && !loaded.has(name) ? name : undefined; }
    if (entry.deletedBoard) return redo && listedNames.has(entry.deletedBoard.name) && !loaded.has(entry.deletedBoard.name) ? entry.deletedBoard.name : undefined;
    if (typeof boardGuards.get(entry) === 'object') return entry.name;
    const commentBoard = commentStepBoard(entry);
    const names = commentBoard !== undefined ? [commentBoard]
        : entry.beforeHtml !== undefined || entry.afterHtml !== undefined ? [entry.name]
          : [...entry.patchBefore?.keys() ?? [], ...entry.patchAfter?.keys() ?? []];
    return names.find(name => !loaded.has(name));
  }
  /** Removes `entry` from the stack it was taken from (undo, or redo when `redo`). */
  function drop(entry: HistoryEntry, redo: boolean): void {
    if (redo) redoStack = redoStack.filter(e => e !== entry); else undoStack = undoStack.filter(e => e !== entry);
  }
  /** One step: a comment draft, a deleted comment, a board's HTML, or a placement. False when the view changed. */
  async function travelEntry(entry: HistoryEntry, redo: boolean, b: Board | undefined, context: HistoryContext, gen: number): Promise<boolean> {
    const html = redo ? entry.afterHtml : entry.beforeHtml;
    if (entry.created) return travelCreated(entry, entry.created, redo, context, gen);
    if (entry.deletedBoard) return travelDeletedBoard(entry, entry.deletedBoard, redo, context, gen);
    if (entry.renamedBoard) return travelRenamed(entry, entry.renamedBoard, redo, gen);
    if (entry.commentEdit) return travelCommentEdit(entry, entry.commentEdit, redo, gen);
    if (entry.commentDraft) {
      host.notes.restoreDraft(redo ? null : structuredClone(entry.commentDraft.pick), redo ? '' : entry.commentDraft.text);
      if (!redo) host.setTab('comments'); host.notes.render();
      return true;
    }
    if (entry.deletedComment) {
      // Undo puts the comment back at the place it was deleted from (the host clamps it to the list), so every pin keeps
      // its number; redo deletes it again and keeps the place the host found it at then.
      // The host's undo token goes back beside the comment, so it gets its provenance back.
      const deleted = restorableComment(entry.deletedComment).comment, index = entry.commentIndex;
      const saved = await host.notes.save(redo ? { kind: 'delete', id: deleted.id } : restoreMutation(deleted, index, entry.restoreToken, entry.originalCommentArtboard));
      if (!saved || !host.currentView(gen)) return false;
      if (redo) keepDeleted(entry, 'deletedComment', saved);
      host.announce(redo ? `Comment deleted. Press ${host.undoHint} to undo` : 'Comment restored');
      return true;
    }
    if (entry.addedComment) return travelAddedComment(entry, entry.addedComment, redo, gen);
    if (entry.commentStatus) return travelCommentStatus(entry, entry.commentStatus, redo, gen);
    if (html !== undefined && b) {
      const expectedModified = b.modified;
      const result = await host.call<Artboard>('design_write', { ...host.ipcArgs(context), name: b.name, html, expectedModified });
      if (!host.currentView(gen)) return false;
      const live = host.boards().find(board => board.name === b.name);
      if (!canApplyHtmlSave(live, expectedModified, result.modified)) {
        drop(entry, redo);
        return false;
      }
      host.rewrite(live, html, result);
      rewritten(live.name, expectedModified, result.modified);
      return true;
    }
    return travelPlacement(entry, redo, context, gen);
  }
  /** Undo of a posted comment deletes it (the same `delete` mutation a Delete sends, keeping the comment as the host
   *  removed it, replies and all); redo restores it. A step whose comment went (or came back) meanwhile goes, with a notice. */
  async function travelAddedComment(entry: HistoryEntry, added: DesignComment, redo: boolean, gen: number): Promise<boolean> {
    const present = host.notes.all().some(c => c.id === added.id);
    if (redo === present) {
      drop(entry, redo);
      host.notify(redo ? 'That comment is already back; nothing to redo.' : 'That comment was already removed.');
      return false;
    }
    const saved = await host.notes.save(redo ? restoreMutation(structuredClone(added), entry.commentIndex, entry.restoreToken, entry.originalCommentArtboard) : { kind: 'delete', id: added.id });
    if (!saved || !host.currentView(gen)) return false;
    if (!redo) keepDeleted(entry, 'addedComment', saved);
    host.announce(redo ? `Comment restored on ${added.artboard}` : `Comment removed from ${added.artboard}`);
    return true;
  }
  /** A delete the host reported for `entry`: the comment it removed (without index or token), where it sat, and the
   *  undo token the next restore sends back. A delete with no token drops the old one, which no longer matches. */
  function keepDeleted(entry: HistoryEntry, field: 'deletedComment' | 'addedComment', saved: CommentSaveResult): void {
    const reported = saved.deleted ? restorableComment(saved.deleted) : undefined;
    if (reported) entry[field] = reported.comment;
    const index = saved.index ?? reported?.index;
    if (index !== undefined) entry.commentIndex = index;
    if (reported) {
      entry.restoreToken = reported.restoreToken;
      delete entry.originalCommentArtboard;
    }
  }
  /** Undo or redo of a resolve or reopen: a `setStatus` back to the step's other status. A comment deleted meanwhile
   *  drops the step; one already at the target status counts as applied. */
  async function travelCommentStatus(entry: HistoryEntry, step: CommentStatusStep, redo: boolean, gen: number): Promise<boolean> {
    const current = host.notes.all().find(c => c.id === step.id);
    if (!current) { drop(entry, redo); host.notify('That comment was deleted; nothing to change.'); return false; }
    const status = redo ? step.after : step.before;
    if (current.status !== status) {
      const saved = await host.notes.save({ kind: 'setStatus', id: step.id, status, statusRestoreToken: step.statusRestoreToken });
      if (!saved || !host.currentView(gen)) return false;
      step.statusRestoreToken = saved.statusRestoreToken;
    }
    host.announce(`Comment ${status === 'resolved' ? 'resolved' : 'reopened'} on ${step.artboard}`);
    return true;
  }
  /** Undo or redo of a reply (it goes, or comes back) or an edited text (the other text comes back). A comment deleted
   *  meanwhile, or changed so the step no longer matches, drops the step with a notice. */
  async function travelCommentEdit(entry: HistoryEntry, step: CommentEditStep, redo: boolean, gen: number): Promise<boolean> {
    const saved = await host.notes.save({ kind: 'replace', id: step.id, update(current) {
      if (!current) { drop(entry, redo); host.notify('That comment was deleted; nothing to change.'); return; }
      if (step.kind === 'reply') {
        const replies = current.replies ?? [];
        const has = replies.some(reply => reply.id === step.reply.id);
        if (has === redo) { drop(entry, redo); host.notify(redo ? 'That reply is already back; nothing to redo.' : 'That reply was already removed.'); return; }
        return { ...current, replies: redo ? [...replies, structuredClone(step.reply)] : replies.filter(reply => reply.id !== step.reply.id) };
      }
      if (current.text !== (redo ? step.before : step.after)) { drop(entry, redo); host.notify('That comment changed meanwhile; nothing to change.'); return; }
      return { ...current, text: redo ? step.after : step.before };
    } });
    if (!saved || !host.currentView(gen)) return false;
    host.announce(step.kind === 'reply' ? `Reply ${redo ? 'posted again' : 'removed'} on ${step.artboard}` : `Comment text ${redo ? 'changed again' : 'restored'} on ${step.artboard}`);
    return true;
  }
  /** Undo of a board delete writes its HTML back create-only (so a board made meanwhile under the name is never
   *  overwritten), puts its placement back and restores the comments deleted with it, each as the host read it. Redo
   *  deletes only the revision Undo restored, keeping what it removes this time. */
  async function travelDeletedBoard(entry: HistoryEntry, deleted: DeletedBoard, redo: boolean, context: HistoryContext, gen: number): Promise<boolean> {
    const live = host.boards().find(board => board.name === deleted.name);
    if (redo) {
      const changed = () => {
        drop(entry, redo);
        host.notify(`Artboard ${deleted.name} changed since undo. Redo was discarded.`);
        return false;
      };
      const restored = deleted.restored;
      if (!live || restored?.name !== live.name || restored.modified !== live.modified) return changed();
      try {
        if (!await deleteForHistory(live, restored.modified, context, gen, removed => { entry.deletedBoard = removed; })) return false;
      } catch (error) {
        const message = errorText(error);
        if (!isArtboardConflict(message) && !isBoardGone(message)) throw error;
        if (host.currentView(gen)) {
          changed();
          await host.refresh();
        }
        return false;
      }
      host.announce(`${live.name} deleted. Press ${host.undoHint} to undo`);
      await host.refresh();
      return host.currentView(gen);
    }
    return restoreBoard(entry, deleted, redo, context, gen);
  }
  function deleteBoard(board: Board, expectedModified: number, context: HistoryContext, gen: number): Promise<boolean> {
    return deleteForHistory(board, expectedModified, context, gen, removed => {
      record({ name: removed.name, deletedBoard: removed, label: `Deleted ${removed.name}` });
    });
  }
  async function deleteForHistory(live: Board, expectedModified: number, context: HistoryContext, gen: number, accept: (removed: DeletedBoard) => void): Promise<boolean> {
    const { name } = live;
    if (pendingDeletes.has(name)) return false;
    // Native can refresh the board list after committing the delete but before returning the undo data.
    pendingDeletes.add(name); buttons();
    try {
      await flushSave(context);
      if (!host.currentView(gen)) return false;
      const placement = canvas.boards[name];
      const snapshot: DeletedBoard = { name, html: live.html, deletedModified: expectedModified, placement: placement && { ...placement }, ...boardComments(host.notes.all(), name) };
      const result = await host.call<unknown>('design_delete', { ...host.ipcArgs(context), name, expectedModified });
      if (!host.currentView(gen)) return false;
      const removed = withBoardDeleteResult(snapshot, result);
      for (const entry of [...undoStack, ...redoStack]) {
        if (entry.name !== name || entry.created || entry.deletedBoard || entry.renamedBoard) continue;
        const guard = boardGuards.get(entry);
        if (guard === undefined || guard === expectedModified) boardGuards.set(entry, removed);
      }
      accept(removed);
      return true;
    } finally { if (host.currentView(gen)) { pendingDeletes.delete(name); prune(true); } }
  }
  async function restoreBoard(entry: HistoryEntry, deleted: DeletedBoard, redo: boolean, context: HistoryContext, gen: number): Promise<boolean> {
    const live = host.boards().find(board => board.name === deleted.name), action = redo ? 'redo' : 'undo';
    const restoredBoard = deleted.restored;
    if (!restoredBoard && (live || listedNames.has(deleted.name))) { drop(entry, redo); host.notify(`${deleted.name} already exists; nothing to ${action}.`); return false; }
    await flushSave(context);
    if (!host.currentView(gen)) return false;
    const token = deleted.restoreToken ? { restoreToken: deleted.restoreToken } : {};
    // A legacy host can create the board without placing it so the fallback is conditional on absence.
    const place = !!deleted.restoreToken || !deleted.placement;
    // A partial restore already created the board: retry only its remaining placement/comments.
    if (restoredBoard && (!live || live.name !== restoredBoard.name || live.modified !== restoredBoard.modified)) throw new Error(`The restored board changed; refresh before retrying ${action}.`);
    const result = restoredBoard ? { ...live!, placement: canvas.boards[deleted.name] } : await host.call<Artboard>('design_write', { ...host.ipcArgs(context), name: deleted.name, html: deleted.html, createOnly: true, place, ...(place && entry.created?.source ? { placeNear: entry.created.source } : {}), ...token });
    deleted.restored = { name: result.name, modified: result.modified };
    // A redone creation is the same board at a new revision: its next undo deletes that revision, never whichever board
    // sits under the name later.
    if (entry.created?.removed === deleted) entry.created.revision = result.modified;
    if (!host.currentView(gen)) return false;
    // The restore write creates a new file identity. Only steps guarding the deleted revision follow it.
    if (!restoredBoard) rewritten(deleted.name, deleted.deletedModified, result.modified);
    if (result.placement) {
      canvas.boards[result.name] = result.placement;
      storedBoardNames.add(result.name);
    } else if (!deleted.restoreToken && deleted.placement && !canvas.corrupt) {
      const patch = placementPatch(undefined, deleted.placement);
      try {
        const saved = parseCanvasSaveResult(await host.call<CanvasSaveResponse>('design_canvas_save', {
          ...host.ipcArgs(context), updates: { [result.name]: { ...patch, expectedAbsent: true } },
        }));
        if (!host.currentView(gen)) return false;
        if (saved.modified !== undefined) { knownModifiedByKey.set(placementKey(context), saved.modified); canvas.modified = saved.modified; }
        canvas.boards[result.name] = applyPlacementPatch(undefined, patch);
        storedBoardNames.add(result.name);
        host.onCanvasSaved?.(context.projectId, [result.name]);
      } catch (error) {
        // A placement appeared after the write returned. The final refresh reads it.
        if (!isPlacementConflict(error)) throw error;
      }
    }
    let restored = 0;
    // In comments.json order, each at the place it had (its own index and token beside it, never inside): the earlier
    // ones are back by the time a later one goes in.
    for (const [i, comment] of deleted.comments.entries()) {
      if (host.notes.all().some(c => c.id === comment.id)) continue;
      const own = restorableComment(comment), index = deleted.commentIndexes?.[i] ?? own.index;
      const saved = await host.notes.save({
        ...restoreMutation(structuredClone(own.comment), index, deleted.commentTokens?.[i] ?? own.restoreToken),
        expectedBoardModified: result.modified,
      });
      if (!host.currentView(gen)) return false;
      if (!saved) throw new Error(redo ? 'Comments are still waiting to restore. Redo again to retry.' : `Comments are still waiting to restore. Press ${host.undoHint} to retry undo.`);
      restored++;
    }
    host.announce(`${result.name} restored${restored ? ` with ${restored} comment${restored === 1 ? '' : 's'}` : ''}`);
    await host.refresh();
    if (!host.currentView(gen)) return false;
    for (const step of [...undoStack, ...redoStack]) {
      if (boardGuards.get(step) === deleted) boardGuards.set(step, result.modified);
    }
    const made = host.boards().find(board => board.name === result.name);
    if (made) host.focusBoard(made);
    return true;
  }
  /** Undo of a rename renames the board back; redo renames it again, each guarded by the revision the step recorded: the
   *  host refuses a board changed or replaced under the name since (`refusedBoard`), so Undo never renames another board
   *  that took the filename. A name taken meanwhile is the host's refusal too. */
  async function travelRenamed(entry: HistoryEntry, step: NonNullable<HistoryEntry['renamedBoard']>, redo: boolean, gen: number): Promise<boolean> {
    const [from, to] = redo ? [step.from, step.to] : [step.to, step.from];
    const live = host.boards().find(board => board.name === from);
    if (!live) { drop(entry, redo); host.notify(`${from} is no longer there; nothing to ${redo ? 'redo' : 'undo'}.`); return false; }
    if (nameTaken(to, from)) { drop(entry, redo); host.notify(`${to} already exists; nothing to ${redo ? 'redo' : 'undo'}.`); return false; }
    let moved: { name: string; modified: number } | null;
    renaming = entry;
    try {
      moved = await host.renameBoard(from, to, step.revision ?? live.modified);
    } catch (error) {
      return refusedBoard(entry, redo, error, gen, to);
    } finally { renaming = undefined; }
    if (!moved || !host.currentView(gen)) return false;
    step.revision = moved.modified;
    // A name freed by a delete can appear again in redo history attached to a different board.
    if (redo && step.boardIdentity) {
      for (const { renamedBoard: next } of redoStack) {
        if (next !== step && next?.from === to && next.boardIdentity === step.boardIdentity) next.revision = moved.modified;
      }
    }
    return true;
  }
  /** The host refused a rename or a delete that Undo or Redo sent for `entry`: the board changed, was replaced or went
   *  since the step recorded its revision (rename.rs `RENAME_CHANGED`, canvas/delete.rs `CHANGED`), so the step can never
   *  apply and goes with a notice, and the board list reloads. A name taken meanwhile (`wanted`) says so. Anything else
   *  (an unreadable comments.json, a missing checkout) is the caller's failure and is rethrown. */
  async function refusedBoard(entry: HistoryEntry, redo: boolean, error: unknown, gen: number, wanted?: string): Promise<boolean> {
    const message = errorText(error), action = redo ? 'redo' : 'undo';
    const taken = !!wanted && new RegExp(`an artboard named ${wanted.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')} already exists`, 'i').test(message);
    if (!taken && !isArtboardConflict(message) && !isBoardGone(message)) throw error;
    drop(entry, redo);
    if (host.currentView(gen)) {
      host.notify(taken ? `${wanted} already exists; nothing to ${action}.` : `Board changed since — ${action} skipped`);
      await host.refresh();
    }
    return false;
  }
  /** Undo of a created board deletes it (guarded by the revision the Studio last knew it at, and only while it still holds
   *  the HTML it was made with); redo restores the board and what the delete removed. A step that can no longer apply (the
   *  board was edited, replaced, deleted or its name taken meanwhile) goes, with a notice. False when it did not apply. */
  async function travelCreated(entry: HistoryEntry, created: NonNullable<HistoryEntry['created']>, redo: boolean, context: HistoryContext, gen: number): Promise<boolean> {
    const live = host.boards().find(board => board.name === created.name);
    if (redo) return !!created.removed && restoreBoard(entry, created.removed, redo, context, gen);
    if (!live) { drop(entry, redo); host.notify(`${created.name} was already removed.`); return false; }
    if (live.html !== created.html) { drop(entry, redo); host.notify(`${created.name} changed since it was made; delete it from the board list instead.`); return false; }
    try {
      // The recorded revision, not the board's current one: a replacement with the same HTML (new comments included) is
      // refused by the host, where the current revision would have let the delete through.
      if (!await deleteForHistory(live, created.revision ?? live.modified, context, gen, removed => { created.removed = removed; })) return false;
    } catch (error) {
      return refusedBoard(entry, redo, error, gen);
    }
    host.announce(`Removed ${created.name}`);
    await host.refresh();
    if (!host.currentView(gen)) return false;
    // The camera was on the copy: it goes back to the board the copy was made from, never left on empty canvas.
    const source = created.source ? host.boards().find(board => board.name === created.source) : undefined;
    if (source) host.focusBoard(source);
    return true;
  }
  /** A placement (theme, width, position) step of undo or redo: a conditional canvas write, then the theme. False when
   *  the view changed meanwhile. */
  async function travelPlacement(entry: HistoryEntry, redo: boolean, context: HistoryContext, gen: number): Promise<boolean> {
    const patches = redo ? entry.patchAfter : entry.patchBefore;
    const expectedPatches = redo ? entry.patchBefore : entry.patchAfter;
    if (patches?.size) {
      await flushSave(context);
      if (!host.currentView(gen)) return false;
      // An unreadable canvas.json refuses every delta: step locally and keep the patches unsaved for Reset layout.
      if (canvas.corrupt) return travelLocally(entry, redo, context, patches, expectedPatches);
      const step = savePlacementStep(context, gen, redo, patches, expectedPatches);
      // Keep later edits and refreshes ordered behind the read and conditional write.
      canvasWrites = step.then(() => {}, () => {});
      if (!await step || !host.currentView(gen)) return false;
    }
    restorePreviewTheme(entry, redo);
    host.syncTheme();
    if (patches?.size) await host.refresh();
    else { host.layout(); host.applyTokens(); }
    return true;
  }

  async function savePlacementStep(context: HistoryContext, gen: number, redo: boolean, patches: Map<string, BoardPlacementPatch>, expectedPatches?: Map<string, BoardPlacementPatch>): Promise<boolean> {
    const key = placementKey(context), failedEntry = failedByCheckout.get(key), failed = failedEntry?.updates;
    const touchesFailed = [...patches].some(([name, patch]) => placementFields.some(field => field in patch && field in (failed?.get(name) ?? {})));
    // An undo of the first unsaved change can leave the board at its default spot without a disk placement.
    const unplaced = redo && [...patches.keys()].some(name => !canvas.boards[name]);
    const args = host.ipcArgs(context);
    const disk = touchesFailed || unplaced ? await host.call<CanvasState>('design_canvas_read', args) : undefined;
    if (!host.currentView(gen) || !host.stillTargets(context)) return false;
    if (disk?.checkoutId && context.checkoutId && disk.checkoutId !== context.checkoutId) throw new Error('Checkout changed while restoring the edit.');

    const updates = new Map<string, BoardPlacementPatch & { expectedAbsent?: boolean }>(), local = new Map<string, BoardPlacementPatch>();
    const remainingFailed = new Map(failed);
    for (const [name, patch] of patches) {
      const expected = expectedPatches?.get(name);
      const current = canvas.boards[name];
      const board = unplaced && !current ? host.boards().find(board => board.name === name) : undefined;
      const origin = board && { x: board.x, y: board.y };
      if (expected && !matchesPlacement(current ?? origin, expected)) throw new Error(PLACEMENT_CONFLICT);
      const pending = { ...failed?.get(name) };
      const stored = disk?.boards[name];
      const reversed = placementFields.filter(field => {
        if (!disk || !(field in patch) || !(field in pending) || pending[field] !== expected?.[field]) return false;
        if (stored) return (stored[field] ?? null) === patch[field];
        // An unplaced board has no overrides. Its first unsaved move can return to its recorded default position.
        return !storedBoardNames.has(name) && (field === 'x' || field === 'y' || patch[field] === null);
      });
      const keys = placementFields.filter(field => field in patch && !reversed.includes(field));
      const pick = (source: BoardPlacementPatch, fields: typeof keys): BoardPlacementPatch =>
        Object.fromEntries(fields.map(field => [field, source[field]]));
      if (keys.length) {
        const guard = expected && pick(expected, keys);
        updates.set(name, {
          ...pick(patch, keys),
          ...(origin && !stored ? { defaultX: origin.x, defaultY: origin.y, expectedAbsent: true } : { expected: guard }),
        });
      }
      if (reversed.length) local.set(name, pick(patch, reversed));
      for (const field of placementFields) if (field in patch && pending[field] === expected?.[field]) delete pending[field];
      if (placementFields.some(field => field in pending)) remainingFailed.set(name, pending);
      else remainingFailed.delete(name);
    }
    if (updates.size) {
      const saved = parseCanvasSaveResult(await host.call<CanvasSaveResponse>('design_canvas_save', { ...args, updates: Object.fromEntries(updates) }));
      if (saved.modified !== undefined) {
        knownModifiedByKey.set(key, saved.modified);
        if (host.currentView(gen)) canvas.modified = saved.modified;
      }
      host.onCanvasSaved?.(context.projectId, [...updates.keys()]);
    }
    if (remainingFailed.size) failedByCheckout.set(key, { updates: remainingFailed, expectedModified: knownModifiedByKey.get(key) ?? failedEntry?.expectedModified });
    else failedByCheckout.delete(key);
    if (!host.currentView(gen)) return false;
    applyLocalPlacement(local);
    return true;
  }

  /** A placement step over an unreadable canvas.json: applied in memory and kept with the unsaved updates (a read lays
   *  them over the empty canvas it returns; Reset layout saves them), with no delta sent and so no failure toast. */
  function travelLocally(entry: HistoryEntry, redo: boolean, context: HistoryContext, patches: Map<string, BoardPlacementPatch>, expectedPatches?: Map<string, BoardPlacementPatch>): boolean {
    for (const [name, expected] of expectedPatches ?? []) {
      if (patches.has(name) && !matchesPlacement(canvas.boards[name], expected)) throw new Error(PLACEMENT_CONFLICT);
    }
    applyLocalPlacement(patches);
    keepFailed(placementKey(context), patches, canvas.modified);
    restorePreviewTheme(entry, redo);
    host.syncTheme();
    host.layout();
    host.applyTokens();
    for (const b of host.boards()) if (patches.has(b.name)) host.measure(b);
    host.syncFrameResidency();
    return true;
  }

  function restorePreviewTheme(entry: HistoryEntry, redo: boolean): void {
    const currentOpenId = host.fullViewOpenId?.();
    const sameOpening = entry.fullViewOpenId !== undefined && currentOpenId !== undefined && entry.fullViewOpenId === currentOpenId;
    const viewThemes = sameOpening ? (redo ? entry.afterViewThemes : entry.beforeViewThemes) : undefined;
    const boardOverrides = redo ? entry.afterBoardOverrides : entry.beforeBoardOverrides;
    if (viewThemes || boardOverrides) host.setTheme(viewThemes, boardOverrides);
  }

  function applyLocalPlacement(patches: Map<string, BoardPlacementPatch>): void {
    for (const [name, patch] of patches) {
      const placement = applyPlacementPatch(canvas.boards[name], patch);
      canvas.boards[name] = placement;
      const b = host.boards().find(board => board.name === name);
      if (b) {
        b.x = placement.x; b.y = placement.y;
        b.width = placement.width ?? artboardWidth(b.html);
      }
    }
  }

  /* ---------- canvas.json ---------- */
  function mergeBoardUpdates(into: Map<string, BoardPlacementPatch>, newer: Map<string, BoardPlacementPatch>): void {
    for (const [name, patch] of newer) into.set(name, { ...into.get(name), ...patch });
  }
  function keepFailed(key: string, updates: Map<string, BoardPlacementPatch>, expectedModified?: number): void {
    if (!updates.size) return;
    const existing = failedByCheckout.get(key);
    const failed = existing ? new Map(existing.updates) : new Map<string, BoardPlacementPatch>();
    mergeBoardUpdates(failed, updates);
    failedByCheckout.set(key, { updates: failed, expectedModified: expectedModified ?? existing?.expectedModified });
  }
  function unsaved(context: HistoryContext | null): Map<string, BoardPlacementPatch> {
    return new Map(context ? failedByCheckout.get(placementKey(context))?.updates : undefined);
  }
  function hasFailedSave(context: HistoryContext | null): boolean {
    return !!(context && failedByCheckout.get(placementKey(context))?.updates.size);
  }
  function flush(): void {
    clearTimeout(saveTimer); saveTimer = undefined;
    const pending = pendingCanvas, gen = host.viewGen(); pendingCanvas = null; if (!pending) return;
    const key = placementKey(pending.context), storedAtQueue = storedBoardNames;
    const writeSeq = ++canvasSequence;
    const entry: CanvasWrite = {
      contextKey: host.keyOf(pending.context),
      checkoutId: pending.context.checkoutId,
      expectedModified: pending.expectedModified,
      snapshotGen: pending.snapshotGen,
      updates: new Map([...pending.pendingBoardUpdates].map(([name, patch]) => [name, { patch, seq: writeSeq }])),
    };
    inFlight.push(entry);
    if (readReplay?.contextKey === entry.contextKey) readReplay.writes.push(entry);
    canvasWrites = canvasWrites.then(async () => {
      // If the snapshot was superseded (branch switch / external canvas change / discardPending), drop this stale batch.
      if (host.currentView(gen) && pending.snapshotGen !== snapshotGen) {
        inFlight.splice(inFlight.indexOf(entry), 1);
        host.placementSaveChanged();
        return;
      }
      const expectedModified = knownModifiedByKey.get(key) ?? pending.expectedModified;
      // An earlier write can fail after this batch was queued. Retry its unsaved fields only if they belong to this revision.
      const failedEntry = failedByCheckout.get(key);
      const sameRevisionFailed = failedEntry && (failedEntry.expectedModified === undefined || expectedModified === undefined || failedEntry.expectedModified === expectedModified);
      const updates = new Map(sameRevisionFailed ? failedEntry.updates : undefined);
      mergeBoardUpdates(updates, pending.pendingBoardUpdates);
      // An unreadable canvas.json refuses every delta: keep them (shown, unsaved) until Reset layout saves the whole
      // canvas, rather than failing, toasting and retrying on every later edit.
      try {
        if (canvas.corrupt && host.currentView(gen)) { keepFailed(key, updates, expectedModified); return; }
        // Native resolves the route at invocation time. An in-place attach can retarget it.
        if (!host.stillTargets(pending.context)) { keepFailed(key, updates, expectedModified); return; }
        activeWrite = { entry, expectedModified };
        const saved = parseCanvasSaveResult(await host.call<CanvasSaveResponse>('design_canvas_save', {
          ...host.ipcArgs(pending.context),
          updates: Object.fromEntries(updates),
          ...(expectedModified !== undefined ? { expectedModified } : {}),
        }));
        failedByCheckout.delete(key);
        if (saved.modified !== undefined) {
          knownModifiedByKey.set(key, saved.modified);
          if (host.currentView(gen)) canvas.modified = saved.modified;
        }
        if (host.currentView(gen)) for (const name of updates.keys()) storedBoardNames.add(name);
        // Only a theme or width change shows in a thread's board card; a moved board does not.
        const shown = [...updates].filter(([, patch]) => 'theme' in patch || 'width' in patch).map(([name]) => name);
        if (shown.length) host.onCanvasSaved?.(pending.context.projectId, shown);
      } catch (error) {
        if (host.currentView(gen)) writeFailures++;
        if (isCanvasStale(error)) {
          // Branch switch or external canvas edit superseded this snapshot: discard stale deltas cleanly and reload.
          failedByCheckout.delete(key);
          if (pendingCanvas && placementKey(pendingCanvas.context) === key && pendingCanvas.snapshotGen === pending.snapshotGen) {
            clearTimeout(saveTimer); saveTimer = undefined; pendingCanvas = null;
          }
          if (host.currentView(gen)) {
            snapshotGen++;
            host.notify('Canvas changed since your last edit; reloading the latest layout.');
            void host.refresh();
          }
        } else if (isPlacementCap(error)) {
          // Retrying a placement past the cap fails every later batch too: the boards it would add (never stored) are
          // dropped, so the rest still save; with none to blame, the whole batch goes.
          const stored = host.currentView(gen) ? storedBoardNames : storedAtQueue;
          const adding = [...updates.keys()].filter(name => !stored.has(name));
          for (const name of adding.length ? adding : [...updates.keys()]) updates.delete(name);
          failedByCheckout.delete(key);
          keepFailed(key, updates, expectedModified);
          if (host.currentView(gen)) host.notify(PLACEMENT_CAP_TEXT);
        } else {
          keepFailed(key, updates, expectedModified);
          if (host.currentView(gen)) host.fail('Could not save canvas positions', error);
        }
      } finally {
        if (activeWrite?.entry === entry) activeWrite = undefined;
        const at = inFlight.indexOf(entry);
        if (at !== -1) inFlight.splice(at, 1);
        if (host.currentView(gen)) host.placementSaveChanged();
      }
    });
  }
  function hasPendingSave(context: HistoryContext): boolean {
    const key = host.keyOf(context);
    return !!(pendingCanvas && host.keyOf(pendingCanvas.context) === key)
      || inFlight.some(entry => entry.contextKey === key);
  }
  async function flushSave(context: HistoryContext): Promise<boolean> {
    const key = host.keyOf(context), gen = host.viewGen(), snapshot = snapshotGen, failures = writeFailures;
    let writes: Promise<void>;
    do {
      flush();
      writes = canvasWrites;
      await writes;
    } while (host.currentKey() === key && (writes !== canvasWrites || pendingCanvas));
    return host.currentView(gen) && host.stillTargets(context) && snapshot === snapshotGen
      && failures === writeFailures && !canvas.corrupt && !hasFailedSave(context);
  }
  async function retryFailedSave(context: HistoryContext): Promise<void> {
    if (canvas.corrupt || !hasFailedSave(context)) return;
    const failedEntry = failedByCheckout.get(placementKey(context));
    pendingCanvas ??= {
      context,
      pendingBoardUpdates: new Map(),
      expectedModified: failedEntry?.expectedModified ?? canvas.modified,
      snapshotGen,
    };
    await flushSave(context);
  }
  function dismissFailedSave(context: HistoryContext): void {
    failedByCheckout.delete(placementKey(context));
  }
  function discardPending(context?: HistoryContext | null): void {
    clearTimeout(saveTimer); saveTimer = undefined;
    pendingCanvas = null;
    snapshotGen++;
    if (context) {
      const key = placementKey(context);
      failedByCheckout.delete(key);
      knownModifiedByKey.delete(key);
    } else {
      failedByCheckout.clear();
      knownModifiedByKey.clear();
    }
  }
  /** Queues `patch` for `name` (batched for CANVAS_SAVE_DELAY_MS). A board never saved before carries its default spot. */
  function persist(name: string, patch: BoardPlacementPatch): void {
    const context = host.editContext(); if (!context) return;
    const pendingBoardUpdates = pendingCanvas?.pendingBoardUpdates ?? new Map<string, BoardPlacementPatch>();
    const b = host.boards().find(board => board.name === name);
    const origin = b && !storedBoardNames.has(name) && !('x' in patch) && !('y' in patch) ? { defaultX: b.x, defaultY: b.y } : undefined;
    pendingBoardUpdates.set(name, { ...pendingBoardUpdates.get(name), ...origin, ...patch });
    const expectedModified = pendingCanvas?.expectedModified ?? canvas.modified;
    pendingCanvas = {
      context,
      pendingBoardUpdates,
      expectedModified,
      snapshotGen: pendingCanvas?.snapshotGen ?? snapshotGen,
    };
    clearTimeout(saveTimer); saveTimer = setTimeout(flush, CANVAS_SAVE_DELAY_MS);
  }
  /** A placement edit on `b` (moved, resized, themed): applied, queued for canvas.json and one undo step. */
  function remember(b: Board, patch: BoardPlacementPatch, origin = { x: b.x, y: b.y }, preview?: PreviewThemeHistory): void {
    if (!host.editContext() || !host.boards().includes(b)) return;
    const before = canvas.boards[b.name] ?? origin;
    const after = applyPlacementPatch(before, patch);
    const patchAfter = placementPatch(before, after);
    if (!Object.keys(patchAfter).length) {
      if (preview) { host.layout(); host.applyTokens(); record({ name: b.name, ...preview }); }
      return;
    }
    canvas.boards[b.name] = after;
    b.width = after.width ?? artboardWidth(b.html);
    host.layout();
    if ('theme' in patchAfter) host.applyTokens();
    else if ('width' in patchAfter) host.measure(b);
    persist(b.name, patch);
    host.syncFrameResidency();
    record({ name: b.name, patchBefore: new Map([[b.name, placementPatch(after, before)]]), patchAfter: new Map([[b.name, patchAfter]]), ...preview });
  }

  /** Reset layout over an unreadable canvas.json: one full save (never `updates`) of every board where it shows now,
   *  which the host takes as an explicit recovery (it backs the unreadable file up first). Resolves to the host's
   *  warning naming the backup, or null; throws when the save failed (the canvas stays paused). */
  async function resetLayout(context: HistoryContext): Promise<string | null> {
    const gen = host.viewGen(), key = host.keyOf(context);
    const failedKey = placementKey(context);
    const stillCurrent = () => host.currentView(gen) && host.stillTargets(context);
    clearTimeout(saveTimer); saveTimer = undefined;
    // A batch still waiting already shows in `canvas`, so the full save carries it; it comes back if the save fails.
    const waiting = pendingCanvas?.pendingBoardUpdates;
    const waitingExpected = pendingCanvas?.expectedModified ?? canvas.modified;
    pendingCanvas = null;
    await canvasWrites;
    if (!stillCurrent()) { if (waiting) keepFailed(failedKey, waiting, waitingExpected); return null; }
    const startSeq = canvasSequence;
    const boards = Object.fromEntries(host.boards().map(b => {
      const { width, group, theme } = canvas.boards[b.name] ?? {};
      return [b.name, { x: b.x, y: b.y, ...(width !== undefined ? { width } : {}), ...(group !== undefined ? { group } : {}), ...(theme !== undefined ? { theme } : {}) }];
    }));
    // Only `boards` goes (native `CanvasState` never stores the read-only `corrupt`/`warning` notes), with the unreadable
    // file's revision beside it.
    const save = host.call<CanvasSaveResponse>('design_canvas_save', { ...host.ipcArgs(context), canvas: { boards }, expectedModified: canvas.modified });
    const postSave = save.then(async rawResult => {
      const saved = parseCanvasSaveResult(rawResult);
      failedByCheckout.delete(failedKey);
      if (saved.modified !== undefined) knownModifiedByKey.set(failedKey, saved.modified);
      if (!stillCurrent()) return null;
      // Clear corrupt synchronously before any queued post-reset delta runs; placement edits made while the save ran
      // stay shown and save as deltas once `postSave` settles.
      const during = editsSince(startSeq, key);
      const shown = { ...boards };
      for (const [name, patch] of during) shown[name] = applyPlacementPatch(shown[name], patch);
      const nextCanvas = wireCanvas(canvas);
      if (saved.modified !== undefined) nextCanvas.modified = saved.modified;
      else delete nextCanvas.modified;
      canvas = { ...nextCanvas, boards: shown };
      storedBoardNames = new Set(Object.keys(boards));
      rebasePending();
      // Refresh `canvas.modified` from the saved file if the host did not return `{ modified }`.
      if (saved.modified === undefined) {
        try {
          const latest = await host.call<CanvasState>('design_canvas_read', host.ipcArgs(context));
          if (stillCurrent() && (!latest.checkoutId || !context.checkoutId || latest.checkoutId === context.checkoutId)) {
            canvas.modified = latest.modified;
            if (latest.modified !== undefined) knownModifiedByKey.set(failedKey, latest.modified);
          }
        } catch { /* Caller refresh() will resync modified. */ }
      }
      if (!stillCurrent()) return null;
      host.onCanvasSaved?.(context.projectId, Object.keys(boards));
      return saved.warning;
    });
    canvasWrites = postSave.then(() => {}, () => {});
    try { return await postSave; } catch (error) {
      if (waiting) keepFailed(failedKey, waiting, waitingExpected);
      throw error;
    }
  }
  /** The batch still waiting for its timer now goes over the recovered canvas (its timer still runs). */
  function rebasePending(): void {
    const waiting = pendingCanvas;
    if (waiting) pendingCanvas = { ...waiting, expectedModified: canvas.modified };
  }
  /** The placement updates queued for `key` after write `startSeq`: in-flight batches, then the batch still waiting. */
  function editsSince(startSeq: number, key: string): Map<string, BoardPlacementPatch> {
    const during = new Map<string, BoardPlacementPatch>();
    const queued = inFlight.filter(entry => entry.contextKey === key).flatMap(entry => [...entry.updates])
      .filter(([, update]) => update.seq > startSeq).sort((a, b) => a[1].seq - b[1].seq);
    for (const [name, { patch }] of queued) during.set(name, { ...during.get(name), ...patch });
    if (pendingCanvas && host.keyOf(pendingCanvas.context) === key) mergeBoardUpdates(during, pendingCanvas.pendingBoardUpdates);
    return during;
  }

  /* ---------- reads ---------- */
  /** A checkout read starts: writes still in flight for it, and any queued while it runs, are replayed over its canvas. */
  function beginRead(contextKey: string): CanvasReplay {
    readReplay = { contextKey, writes: inFlight.filter(entry => entry.contextKey === contextKey) };
    return readReplay;
  }
  function endRead(): void { readReplay = null; }
  /** The canvas a read returned, with every placement this Studio has not seen saved laid over it: failed updates
   *  (`unsaved`, taken when the read began), the writes that overlapped it, and the batch still waiting to be queued.
   *  Returns the read's warning (skipped placements, too many boards) when it is new to this checkout, else null; an
   *  unreadable canvas shows its recovery banner instead. */
  function adoptCanvas(read: CanvasState, replay: CanvasReplay, unsaved: Map<string, BoardPlacementPatch>, find: (name: string) => string | undefined): string | null {
    const key = read.checkoutId ? `id:${read.checkoutId}` : replay.contextKey;
    const failedEntry = failedByCheckout.get(key);
    const failedStale = !!(failedEntry && read.modified !== undefined && failedEntry.expectedModified !== undefined && failedEntry.expectedModified !== read.modified);
    if (failedStale) {
      failedByCheckout.delete(key);
      unsaved.clear();
    }
    const sameCheckout = (id: string | undefined) => read.checkoutId !== undefined && read.checkoutId === id;
    const queued = new Set(inFlight.filter(entry => sameCheckout(entry.checkoutId) && entry.snapshotGen === snapshotGen));
    const active = activeWrite && queued.has(activeWrite.entry) ? activeWrite : undefined;
    const activeAt = active ? replay.writes.indexOf(active.entry) : -1;
    const knownModified = knownModifiedByKey.get(key);
    const awaitingOwnWrite = activeAt >= 0 && active?.expectedModified !== undefined && read.modified !== undefined
      && active.expectedModified !== read.modified && knownModified !== read.modified;
    const matchingWrites = replay.writes.filter((entry, index) =>
      read.modified === undefined || entry.expectedModified === undefined || entry.expectedModified === read.modified
      || (queued.has(entry) && (knownModified === read.modified
        || (awaitingOwnWrite && index > activeAt && entry.expectedModified === active?.expectedModified))),
    );
    const pendingForKey = pendingCanvas && host.keyOf(pendingCanvas.context) === replay.contextKey ? pendingCanvas : null;
    let pendingStale = false;
    if (pendingForKey && read.modified !== undefined && pendingForKey.expectedModified !== undefined && pendingForKey.expectedModified !== read.modified) {
      const samePendingCheckout = sameCheckout(pendingForKey.context.checkoutId);
      if (samePendingCheckout && knownModified === read.modified) {
        pendingForKey.expectedModified = read.modified;
      } else {
        // The disk write can be visible to refresh before IPC returns its revision. Keep the next batch
        // on its original base until the acknowledgment confirms the chain or a conflict invalidates it.
        pendingStale = !(samePendingCheckout && awaitingOwnWrite && active?.expectedModified === pendingForKey.expectedModified);
      }
    }
    if (pendingStale) {
      clearTimeout(saveTimer); saveTimer = undefined;
      pendingCanvas = null;
      snapshotGen++;
    }
    canvas = { ...read, boards: canonicalBoardPlacements(read.boards, find) };
    // Preserve our newer chained modified revision when a stale read landed right after an overlapping local write committed.
    const chainedModified = matchingWrites.length ? knownModifiedByKey.get(key) : undefined;
    if (chainedModified !== undefined && read.modified !== undefined && chainedModified !== read.modified) {
      canvas.modified = chainedModified;
    } else if (read.modified !== undefined && !awaitingOwnWrite) {
      knownModifiedByKey.set(key, read.modified);
    }
    storedBoardNames = new Set(Object.keys(canvas.boards));
    const updates = matchingWrites.flatMap(entry => [...entry.updates]).sort((a, b) => a[1].seq - b[1].seq);
    for (const [name, { patch }] of updates) unsaved.set(name, { ...unsaved.get(name), ...patch });
    if (!pendingStale && pendingForKey) mergeBoardUpdates(unsaved, pendingForKey.pendingBoardUpdates);
    for (const [name, patch] of unsaved) {
      // Queued edits carry the exact filename of the board they changed.
      if (listedNames.has(name)) canvas.boards[name] = applyPlacementPatch(canvas.boards[name], patch);
    }
    const warning = canvas.corrupt ? '' : canvas.warning ?? '', fresh = warning && warning !== canvasWarned ? warning : null;
    canvasWarned = warning;
    return fresh;
  }

  /** A repack the host saved (`design_canvas_repack`): its placements and revision become the canvas. Never an undo
   *  step; a batch still waiting for its timer goes over the repacked canvas. */
  function adoptRepack(context: HistoryContext, result: { modified: CanvasRepackResult['modified']; boards: CanvasRepackResult['boards'] }, find: (name: string) => string | undefined): void {
    canvas = { ...canvas, boards: canonicalBoardPlacements(result.boards, find), modified: result.modified };
    knownModifiedByKey.set(placementKey(context), result.modified);
    storedBoardNames = new Set(Object.keys(canvas.boards));
    rebasePending();
  }

  /* ---------- edits that save ---------- */
  /** Native resolves names ignoring ASCII case (`Untitled.html` is `untitled.html`), so a free name must too, and a
   *  listed board the Studio could not load still owns its file name. */
  function nameTaken(name: string, except?: string): boolean {
    const wanted = name.toLowerCase(), skip = except?.toLowerCase();
    return [...host.boards().map(b => b.name), ...listedNames].some(taken => taken.toLowerCase() === wanted && taken.toLowerCase() !== skip);
  }
  /** The first free name for a new board (`untitled.html`, `untitled-2.html`, …) or a copy of `source`
   *  (`home-copy.html`, `home-copy-2.html`, …). */
  function freeName(source?: Board): string {
    const stem = source?.name.replace(/\.html$/i, '') ?? 'untitled';
    const candidate = (index: number): string => {
      const suffix = (source ? '-copy' : '') + (index === 1 ? '' : `-${index}`);
      return stem.slice(0, 64 - suffix.length).replace(/-+$/, '') + suffix + '.html';
    };
    let index = 1, name = candidate(index);
    while (nameTaken(name)) name = candidate(++index);
    return name;
  }
  /** A new artboard (named `requested`, else the first free name), or a copy of `source` placed beside it, then framed.
   *  Resolves to the refusal when `requested` is taken or the host refuses it (the name field shows it), else null. */
  async function createBoard(source?: Board, requested?: string): Promise<string | null> {
    const context = host.editContext(), gen = host.viewGen(); if (!context) return null;
    const boards = host.boards();
    if (source && !boards.includes(source)) return null;
    if (source) {
      await flushSave(context);
      if (!host.currentView(gen) || !host.boards().includes(source)) return null;
      if (failedByCheckout.get(placementKey(context))?.updates.has(source.name)) { host.fail('Could not duplicate artboard', 'The source artboard placement could not be saved.'); return null; }
    }
    if (requested && nameTaken(requested)) return `${requested} already exists. Choose another name.`;
    const name = requested ?? freeName(source), html = source?.html ?? NEW_BOARD_HTML;
    try {
      const created = await host.call<Artboard>('design_write', { ...host.ipcArgs(context), name, html, createOnly: true, place: true, placeNear: source?.name });
      if (!host.currentView(gen)) return null;
      if (created.placement) { canvas.boards[created.name] = created.placement; storedBoardNames.add(created.name); }
      // A duplicate is one undoable step: undo deletes the copy again (see `travelCreated`), by the revision it was made at.
      if (source) record({ name: created.name, created: { name: created.name, html, source: source.name, revision: created.modified }, label: `Duplicated ${source.name}` });
      await host.refresh();
      if (host.currentView(gen)) { const made = host.boards().find(b => b.name === created.name); if (made) host.focusBoard(made); }
      return null;
    } catch (error) {
      if (!host.currentView(gen)) return null;
      if (requested) return errorText(error);
      host.fail('Could not create artboard', error);
      return null;
    }
  }
  /** `from` is now `to` on disk (`design_rename` moved its placement and comments too): the placement moves with it,
   *  and every step that names `from` names `to` instead (in place, so the History rows keep their steps). Rename steps
   *  themselves keep their two names: they are what moves the board between them. `revision` is the board's revision as
   *  the rename left it and `previousRevision` the one it held under `from` (the revision the host checked): a creation
   *  step, or an applied rename step chained onto this one (its board sat at `from`), moves its guard along to the new
   *  name and revision, but only when it still names the board that was moved; a step whose board was replaced under the
   *  name first keeps its stale revision, so the host refuses it later. The step being undone or redone (`renaming`)
   *  keeps its names. */
  function renamed(from: string, to: string, placement?: CanvasState['boards'][string], revision?: number, previousRevision?: number): void {
    const { [from]: moved, ...rest } = canvas.boards;
    const next = placement ?? moved;
    canvas = { ...canvas, boards: next ? { ...rest, [to]: next } : rest };
    storedBoardNames = new Set([...storedBoardNames].filter(name => name !== from));
    if (next) storedBoardNames.add(to);
    listedNames = new Set([...listedNames].filter(name => name !== from).concat(to));
    for (const { deletedBoard } of redoStack) {
      const restored = deletedBoard?.restored;
      if (restored?.name === from && restored.modified === previousRevision && revision !== undefined) {
        restored.name = to;
        restored.modified = revision;
      }
    }
    const sameBoard = (recorded: number | undefined): boolean => revision !== undefined && (recorded === undefined || previousRevision === undefined || recorded === previousRevision);
    for (const entry of [...undoStack, ...redoStack]) {
      const step = entry.renamedBoard;
      if (step) {
        if (entry !== renaming && undoStack.includes(entry) && step.to === from && sameBoard(step.revision)) entry.renamedBoard = { ...step, to, revision };
        continue;
      }
      const guard = boardGuards.get(entry);
      if (entry.name === from && guard !== undefined) {
        if (guard !== previousRevision || revision === undefined) continue;
        boardGuards.set(entry, revision);
      }
      renameInEntry(entry, from, to);
      if (entry.created?.name === to && sameBoard(entry.created.revision)) entry.created = { ...entry.created, revision };
    }
    agentLog = agentLog.map(write => write.name === from ? { ...write, name: to } : write);
    buttons();
  }
  /** A local write carries a guard forward only from the revision it replaced. A write to a different file under the
   *  same name leaves the older step's guard in place. */
  function rewritten(name: string, previousRevision: number, modified: number): void {
    for (const entry of [...undoStack, ...redoStack]) {
      if (entry.name === name && boardGuards.get(entry) === previousRevision) boardGuards.set(entry, modified);
    }
    for (const { created, renamedBoard } of undoStack) {
      if (created?.name === name && created.revision === previousRevision) created.revision = modified;
      if (renamedBoard?.to === name && renamedBoard.revision === previousRevision) renamedBoard.revision = modified;
    }
    for (const { renamedBoard, deletedBoard } of redoStack) {
      if (renamedBoard?.from === name && renamedBoard.revision === previousRevision) renamedBoard.revision = modified;
      const restored = deletedBoard?.restored;
      if (restored?.name === name && restored.modified === previousRevision) restored.modified = modified;
    }
  }

  return {
    canvas: (): CanvasState => canvas,
    record, prune, forget, travel, travelTo, observeAgentWrite, restoreAgentWrite, remember, deleteBoard,
    /** The undo and redo stacks and the agent writes, for the History tab (read-only copies). */
    timeline: (): { undo: readonly HistoryEntry[]; redo: readonly HistoryEntry[]; agent: readonly AgentWrite[]; busy: boolean } =>
      ({ undo: [...undoStack], redo: [...redoStack], agent: [...agentLog], busy: busy || !!pendingDeletes.size }), persist, flush, flushSave, createBoard, freeName, nameTaken, renamed, rewritten, beginRead, endRead, adoptCanvas, adoptRepack, resetLayout,
    /** The names a board list returned (loaded or not): a new or duplicated board never takes one. */
    listed(names: string[]): void { listedNames = new Set(names); },
    /** canvas.json is unreadable: placement saves are paused until Reset layout. */
    corrupt: (): boolean => !!canvas.corrupt,
    /** All queued canvas writes, settled. */
    writes: (): Promise<void> => canvasWrites,
    unsaved, hasPendingSave, hasFailedSave, retryFailedSave, dismissFailedSave, discardPending,
    /** Flushes a batch still waiting for its timer (the Studio is hiding). */
    flushPending(): void { if (saveTimer) flush(); },
    /** Another checkout: clear the view's history and canvas. In-flight writes and failures belong to their checkout. */
    reset(): void {
      clearTimeout(saveTimer); saveTimer = undefined;
      pendingCanvas = null; snapshotGen++;
      undoStack = []; redoStack = []; agentLog = []; busy = false; pendingDeletes.clear(); seq++; buttons(); host.toastStale?.();
      canvas = { boards: {} }; storedBoardNames = new Set(); listedNames = new Set(); canvasWarned = '';
    },
  };
}
export type StudioHistory = ReturnType<typeof createStudioHistory>;

/** Points every board name `entry` holds that is `from` at `to` (a board was renamed under it). */
function renameInEntry(entry: HistoryEntry, from: string, to: string): void {
  const swap = (name: string) => (name === from ? to : name);
  const swapMap = <T>(map?: Map<string, T>) => (map?.has(from) ? new Map([...map].map(([name, value]) => [swap(name), value])) : map);
  entry.name = swap(entry.name);
  if (entry.created) entry.created = { ...entry.created, name: swap(entry.created.name), ...(entry.created.source !== undefined ? { source: swap(entry.created.source) } : {}) };
  entry.patchBefore = swapMap(entry.patchBefore); entry.patchAfter = swapMap(entry.patchAfter);
  if (entry.restoreToken && (entry.deletedComment?.artboard === from || entry.addedComment?.artboard === from)) {
    entry.originalCommentArtboard ??= from;
  }
  if (entry.deletedComment?.artboard === from) entry.deletedComment = { ...entry.deletedComment, artboard: to };
  if (entry.addedComment?.artboard === from) entry.addedComment = { ...entry.addedComment, artboard: to };
  if (entry.commentStatus?.artboard === from) entry.commentStatus = { ...entry.commentStatus, artboard: to };
  if (entry.commentEdit?.artboard === from) entry.commentEdit = { ...entry.commentEdit, artboard: to };
  if (entry.commentDraft?.pick.artboard === from) entry.commentDraft = { ...entry.commentDraft, pick: { ...entry.commentDraft.pick, artboard: to } };
}
