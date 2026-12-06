/* Line comments (docs/line-comments.md): notes on a line or range of a Changes diff or a turn's saved
 * diff, kept per thread in local storage like composer drafts until Send puts them in the composer.
 * This part is the store, the only part in the main chunk; the Add button is review-send.ts, with the
 * prompt (review-prompt.ts), the inline UI review-comments-diff.ts (loaded with the diff engine) and
 * anchoring review-anchor.ts. Its only runtime import is launch-restore.ts, so `node --test` loads it. */
import { DRAFT_FUTURE_SLACK, DRAFT_MAX_AGE, safeRead, safeRemove, type Store } from './launch-restore.ts';

export type ReviewSide = 'old' | 'new';
/** `outdated`: its lines are no longer in the diff as written (it comes back to `open` if they return). */
type ReviewStatus = 'open' | 'outdated';
/** The text of a comment's lines (joined with `\n`) and up to three lines of context each side. */
export type ReviewAnchor = { text: string; before: string[]; after: string[] };
/** `change`: the diff a comment was made on when that is not the working tree's: the id of a turn's
 * saved snapshot (`turn` names that turn for the prompt), `compare:<base>` (Branch vs base) or
 * `commit:<hash>` (one commit). `note` is what the prompt says of it, when it is not a saved turn. */
export type ReviewComment = {
  id: string; file: string; side: ReviewSide;
  startLine: number; endLine: number; anchor: ReviewAnchor; text: string;
  status: ReviewStatus; change?: string; turn?: string; note?: string;
};
export type ReviewUpdate = { id: string; text?: string; status?: ReviewStatus; startLine?: number; endLine?: number };
/** A comment being written on one file's diff (`change`: a saved one). It stays on the lines it was started on. */
export type Draft = Pick<ReviewComment, 'file' | 'side' | 'startLine' | 'endLine' | 'anchor' | 'text' | 'change' | 'turn' | 'note'>;
/** Which comments a Send button counts and sends. */
export type ReviewScope = (comment: Pick<ReviewComment, 'change' | 'file'>) => boolean;

export const MAX_COMMENT_LENGTH = 4000;
export const rangeLabel = (start: number, end: number): string => start === end ? `line ${start}` : `lines ${start}–${end}`;

/** How many lines of its code a comment keeps (its anchor's text) and the prompt quotes. */
const QUOTE_MAX_LINES = 12;

/* ---------- Store: comments per thread, kept until sent ---------- */

/** One key per thread: `pandacode.lineComments:<thread id>` → `{"t":savedAt,"comments":[…]}`. */
export const STORED_PREFIX = 'pandacode.lineComments:';

type ReviewHost = {
  /** Puts a prompt into `thread`'s composer without sending; false when that composer is not shown. */
  compose(prompt: string, thread: string): boolean;
  /** Local storage. */
  storage: Store;
  /** Settings' Keep unsent drafts. */
  keep?(): boolean;
  now?(): number;
};

export type ReviewStore = ReturnType<typeof createReviewStore>;
export const draftKey = (thread: string, file: string, change?: string): string => `${thread}\0${change ?? ''}\0${file}`;

/** Whether a stored comment has what the diff code reads (anything else is skipped, not repaired). */
const usable = (c: ReviewComment | null): c is ReviewComment => typeof c?.id === 'string' && typeof c.text === 'string' && (c.side === 'old' || c.side === 'new')
  && Number.isInteger(c.startLine) && Number.isInteger(c.endLine) && c.startLine >= 1 && c.startLine <= c.endLine
  && typeof c.anchor?.text === 'string' && Array.isArray(c.anchor.before) && Array.isArray(c.anchor.after);

/**
 * The comments of each thread until sent. Every change is written to local storage, one key per
 * thread; text still in a field (`drafts`, `texts`) is written as the page goes (`flush`) and comes
 * back saved. Entries go when sent or emptied, with their thread, when malformed, or when they
 * expire as drafts do. Reads and writes take the thread a view was drawn for.
 */
export function createReviewStore(host: ReviewHost) {
  const { storage } = host;
  const threads = new Map<string, ReviewComment[]>(), savedAt = new Map<string, number>();
  /** New comments being written, by `draftKey`, and unsaved edits by comment id: a diff drawn again
   * (refetched while the agent edits the file) takes them back. */
  const drafts = new Map<string, Draft>(), texts = new Map<string, string>();
  /** Threads deleted this launch: nothing is written for them again. */
  const gone = new Set<string>();
  const listeners = new Set<() => void>();
  const newId = () => `rc-${crypto.randomUUID()}`;
  const now = () => host.now?.() ?? Date.now();
  const emit = () => listeners.forEach(fn => fn());
  const expired = (at: number) => at < now() - DRAFT_MAX_AGE || at > now() + DRAFT_FUTURE_SLACK;
  const unstore = (id: string) => safeRemove(storage, STORED_PREFIX + id);
  const storedIds = (): string[] => {
    try {
      const keys = Array.from({ length: storage.length }, (_, i) => storage.key(i));
      return keys.filter((key): key is string => Boolean(key?.startsWith(STORED_PREFIX))).map(key => key.slice(STORED_PREFIX.length));
    } catch { return []; }
  };

  /** A thread's stored comments; a malformed, expired or unwanted entry is removed. */
  function read(id: string): ReviewComment[] {
    const raw = safeRead(storage, STORED_PREFIX + id);
    if (!raw) return [];
    try {
      const saved = JSON.parse(raw) as { t?: unknown; comments?: unknown };
      if ((host.keep?.() ?? true) && typeof saved.t === 'number' && !expired(saved.t) && Array.isArray(saved.comments)) {
        const comments = (saved.comments as ReviewComment[]).filter(usable);
        if (comments.length) { savedAt.set(id, saved.t); return comments; }
      }
    } catch { /* malformed */ }
    unstore(id);
    return [];
  }
  function list(id: string): ReviewComment[] {
    if (id && !gone.has(id) && !threads.has(id)) threads.set(id, read(id));
    return threads.get(id) ?? [];
  }
  /** Every comment enters the store here, its anchor cut to QUOTE_MAX_LINES lines (its text comes
   * from a field, which holds at most MAX_COMMENT_LENGTH). */
  function make(comment: Draft): ReviewComment {
    const anchor = { ...comment.anchor, text: comment.anchor.text.split('\n').slice(0, QUOTE_MAX_LINES).join('\n') };
    return { ...comment, anchor, text: comment.text.trim(), id: newId(), status: 'open' };
  }
  const ofThread = (key: string, thread: string) => key.startsWith(`${thread}\0`);
  const draftsOf = (thread: string) => [...drafts].filter(([key, draft]) => ofThread(key, thread) && draft.text.trim());
  /** Whether a thread has text in fields that is not saved yet (written as the page goes). */
  const typing = (id: string) => draftsOf(id).length > 0 || (threads.get(id) ?? []).some(c => texts.has(c.id));
  /** A comment with the text left in its field, if any; null when the field was emptied (left, that deletes it). */
  const withText = (c: ReviewComment): ReviewComment | null => {
    const text = texts.get(c.id);
    if (text === undefined) return c;
    return text.trim() ? { ...c, text: text.trim() } : null;
  };
  /** The thread's comments as if every field were left now: what storage keeps. */
  const withFields = (id: string) => [...list(id).flatMap(c => withText(c) ?? []), ...draftsOf(id).map(([, draft]) => make(draft))];
  function write(id: string): void {
    if (!id || gone.has(id)) return;
    const comments = withFields(id), t = now();
    savedAt.set(id, t);
    if (!comments.length || !(host.keep?.() ?? true)) { unstore(id); return; }
    const json = JSON.stringify({ t, comments });
    // A full store keeps what it last held.
    try { storage.setItem(STORED_PREFIX + id, json); }
    catch (error) { console.warn('Could not save line comments:', error); }
  }
  const set = (id: string, comments: ReviewComment[]) => { if (!id || gone.has(id)) return; threads.set(id, comments); write(id); };
  const patch = (id: string, { id: commentId, ...change }: ReviewUpdate) => {
    const defined = Object.fromEntries(Object.entries({ ...change, text: change.text?.trim() }).filter(([, value]) => value !== undefined));
    set(id, list(id).map(c => c.id === commentId ? { ...c, ...defined } : c));
  };

  function discard(key: string, thread: string): void { drafts.delete(key); texts.delete(key); write(thread); }
  function add(comment: Draft, thread: string): ReviewComment | null {
    if (!thread || gone.has(thread)) return null;
    const saved = make(comment);
    set(thread, [...list(thread), saved]);
    emit();
    return saved;
  }

  return {
    /** Deleted threads take their comments with them, stored ones and text in fields included. */
    forget(ids: readonly string[]): void {
      for (const id of ids) {
        for (const c of threads.get(id) ?? []) texts.delete(c.id);
        gone.add(id); threads.delete(id); savedAt.delete(id); unstore(id);
        for (const key of [...drafts.keys()]) if (ofThread(key, id)) drafts.delete(key);
      }
      emit();
    },
    /** Thread ids with stored comments, for dropping those of threads deleted while the app was closed. */
    storedThreads: storedIds,
    /**
     * Clear saved drafts (as composer drafts): storage is emptied, and so is memory but for the
     * threads `keep` names (the one on screen), unstored until their next change. Keep unsent drafts
     * turned off keeps them all for this launch.
     */
    clearStored(keep: (id: string) => boolean): void {
      storedIds().forEach(unstore);
      for (const id of [...threads.keys()]) if (!keep(id)) { for (const c of threads.get(id)!) texts.delete(c.id); threads.delete(id); savedAt.delete(id); }
      for (const key of [...drafts.keys()]) if (!keep(key.split('\0')[0])) drafts.delete(key);
    },
    /** Drops expired and malformed entries (all of them with Keep unsent drafts off), stored or in memory. */
    expire(): void {
      for (const id of storedIds()) if (!threads.has(id)) read(id);
      let dropped = false;
      for (const [id, at] of [...savedAt]) if (expired(at)) { threads.delete(id); savedAt.delete(id); unstore(id); dropped = true; }
      if (dropped) emit();
    },
    /** What send() would add now: the comments in `scope` and its new comments' fields that hold text. */
    count: (scope: ReviewScope, thread: string): number => list(thread).filter(scope).length + draftsOf(thread).filter(([, draft]) => scope(draft)).length,
    forFile: (file: string, change: string | undefined, thread: string): ReviewComment[] => list(thread).filter(c => c.file === file && c.change === change),
    subscribe(fn: () => void): () => void { listeners.add(fn); return () => { listeners.delete(fn); }; },
    /** A new comment being written, by its draftKey. */
    draft: (key: string): Readonly<Draft> | undefined => drafts.get(key),
    setDraft(key: string, draft: Draft): void { drafts.set(key, { ...draft }); },
    /** Text left in a saved comment's field, not saved yet. */
    text: (id: string): string | undefined => texts.get(id),
    /** Text typed in a field: a new comment's (by its draftKey) or a saved one's (by its id). */
    setText(key: string, text: string): void {
      const draft = drafts.get(key);
      if (draft) drafts.set(key, { ...draft, text }); else texts.set(key, text);
    },
    /** Saves a draft as a comment (`key`: its draftKey) with `text`; with none, it goes. */
    commit(key: string, thread: string, text: string): ReviewComment | null {
      const draft = drafts.get(key);
      if (!draft || !text.trim()) { discard(key, thread); return null; }
      drafts.delete(key);
      return add({ ...draft, text }, thread);
    },
    /** Drops a draft (by its draftKey) or an edit's unsaved text (by comment id), here and in storage. */
    discard,
    update(update: ReviewUpdate, thread: string): void { texts.delete(update.id); patch(thread, update); emit(); },
    remove(id: string, thread: string): void { texts.delete(id); set(thread, list(thread).filter(c => c.id !== id)); emit(); },
    /** Relocations found while painting, remembered without a repaint. */
    persist(updates: readonly ReviewUpdate[], thread: string): void { updates.forEach(update => patch(thread, update)); },
    /** Writes text still in fields (the page is going away). */
    flush(): void {
      const ids = new Set([...threads.keys(), ...[...drafts.keys()].map(key => key.split('\0')[0])]);
      for (const id of ids) if (typing(id)) write(id);
    },
    /**
     * Puts the thread's comments in `scope` in its composer, as `prompt` words them, and clears them;
     * they stay when that composer is not shown. Text left in a field that went without the blur that saves it (WebKit fires none
     * on removal) is saved first, an emptied one deleted. Returns how many were sent.
     */
    send(scope: ReviewScope, thread: string, prompt: (comments: ReviewComment[]) => string): number {
      if (!thread) return 0;
      // Text left in fields in scope becomes the comments it would save.
      const saved = list(thread).flatMap(c => { if (!scope(c)) return [c]; const kept = withText(c); texts.delete(c.id); return kept ?? []; });
      for (const [key, draft] of drafts) if (ofThread(key, thread) && scope(draft)) { drafts.delete(key); if (draft.text.trim()) saved.push(make(draft)); }
      const sending = saved.filter(scope);
      const sent = sending.length > 0 && host.compose(prompt(sending), thread);
      set(thread, sent ? saved.filter(c => !scope(c)) : saved);
      emit();
      return sent ? sending.length : 0;
    },
  };
}
