import type { TeamSnapshot } from './architect-types';
import type { Message, MessagePage, Session } from './types';

/* Opening a thread draws its remembered page at once; its saved history then refreshes behind it and redraws only if
 * something changed. Bounded by size too: a thread scrolled far back keeps only its newest messages (older ones reload
 * on scroll), and the least recently opened threads are forgotten first.
 * Only a few threads keep a page (WebContent memory grows with every page held, and A10-style rests across many threads
 * kept megabytes each): the rest keep their sidebar row and reload in one get_messages when opened again. */
export const THREAD_PAGES = 3;
/** Team snapshots kept for threads with no page (running teams and the open thread's always stay). */
export const TEAM_SNAPSHOTS = 16;
/** The tail a thread opens with (`open_thread`, `bootstrap_state`): older rows load as the reader scrolls up. A bot's
 *  conversation draws whole (no window to step through), so it opens with get_messages' full page of short chat rows. */
export const OPEN_PAGE_LIMIT = 50, OPEN_PAGE_BYTES = 512 * 1024, BOT_PAGE_LIMIT = 100;
const THREAD_PAGES_CHARS = 512_000, THREAD_PAGE_CHARS = 256_000;
/** The most older pages read back looking for a tile's turn (`tileOpenPage`). */
const TILE_OPEN_PAGES = 4;

export type OpenThreadPayload = { page: MessagePage; task: Session; architect: TeamSnapshot | null; liveAssistant?: string };
export type CachedPage = MessagePage & { chars: number };

/** What the page cache reads from the workspace (src/main.ts). */
export interface ThreadPageDeps {
  call<T>(command: string, args: Record<string, unknown>): Promise<T>;
  /** The open thread's loaded messages and whether older ones exist. */
  shown(): { messages: Message[]; hasOlder: boolean };
  /** Whether the task is a bot's conversation (opens with a longer page). */
  isBotThread(id: string): boolean;
  /** The open thread and its generation (bumped by every switch). */
  openId(): string;
  generation(): number;
  /** Pages the thread tiles drew from. */
  tilePages: ReadonlyMap<string, MessagePage>;
  report(error: unknown): void;
}

export interface ThreadPageCache {
  readonly pages: Map<string, CachedPage>;
  shed(activeId?: string): void;
  /** The thread `bootstrap_state` read with the lists: boot's open of it draws from this, with no request of its own. */
  setBootThread(thread: OpenThreadPayload | undefined): void;
  takeBootThread(id: string): OpenThreadPayload | undefined;
  openThreadRead(id: string): Promise<OpenThreadPayload>;
  rememberThread(id: string): void;
  cacheThreadPage(id: string, page: MessagePage): void;
  seedEmptyThread(id: string): void;
  latestMessagePage(sessionId: string, first?: Promise<MessagePage>): Promise<MessagePage>;
  tileOpenPage(id: string, anchor: string): Promise<MessagePage | undefined>;
}

export function createThreadPageCache(deps: ThreadPageDeps): ThreadPageCache {
  const threadPages = new Map<string, CachedPage>();
  // These two pages fit the total character cap even at their individual limits. Background writes use the remaining space.
  let shownPages: string[] = [];
  let bootThread: OpenThreadPayload | undefined;
  function takeBootThread(id: string): OpenThreadPayload | undefined {
    const opened = bootThread; bootThread = undefined;
    return opened?.task.id === id ? opened : undefined;
  }
  /** One request for a thread's tail page, task and team (a task on another computer keeps its own reads, openThread). */
  function openThreadRead(id: string): Promise<OpenThreadPayload> {
    return deps.call<OpenThreadPayload>('open_thread', { sessionId: id, limit: deps.isBotThread(id) ? BOT_PAGE_LIMIT : OPEN_PAGE_LIMIT, maxBytes: OPEN_PAGE_BYTES });
  }
  function rememberThread(id: string): void {
    const shown = deps.shown();
    const messages = shown.messages.filter(message => message.id > 0);
    // Only a page that really is this thread's: other paths can switch tasks without a reload.
    if (!id || !messages.length || messages.some(message => message.sessionId !== id)) return;
    shownPages = [id, ...shownPages.filter(key => key !== id)].slice(0, 2);
    cacheThreadPage(id, { messages, hasOlder: shown.hasOlder });
  }
  function cacheThreadPage(id: string, { messages, hasOlder }: MessagePage): void {
    let start = messages.length, chars = 0;
    while (start > 0 && messages.length - start < OPEN_PAGE_LIMIT) {
      const message = messages[start - 1];
      const size = message.content.length + (message.turnChanges ? JSON.stringify(message.turnChanges).length : 0);
      if (chars + size > THREAD_PAGE_CHARS) break;
      chars += size;
      start--;
    }
    threadPages.delete(id);
    // An oversized last message needs a fresh read next time, rather than an empty cached transcript.
    if (start && start === messages.length) return;
    threadPages.set(id, { messages: start ? messages.slice(start) : messages, hasOlder: hasOlder || start > 0, chars });
    trimThreadPages();
  }
  /** Keep the recently displayed pair available for switching while trimming incidental pages oldest first. */
  function trimThreadPages(): void {
    let total = 0; for (const page of threadPages.values()) total += page.chars;
    for (const [key, page] of threadPages) {
      if (threadPages.size <= THREAD_PAGES && total <= THREAD_PAGES_CHARS) break;
      if (shownPages.includes(key)) continue;
      threadPages.delete(key); total -= page.chars;
    }
  }
  /** A thread known to have no saved messages yet (a draft just created): openThread draws it from this empty page. */
  function seedEmptyThread(id: string): void {
    if (threadPages.has(id)) return;
    cacheThreadPage(id, { messages: [], hasOlder: false });
  }
  /** `first`: the tail page a combined read (`open_thread`) already asked for, bridged to the loaded rows the same way. */
  async function latestMessagePage(sessionId: string, first?: Promise<MessagePage>): Promise<MessagePage> {
    const generation = deps.generation();
    const knownId = sessionId === deps.openId() ? [...deps.shown().messages].reverse().find(message => message.id > 0)?.id : undefined;
    const latest = first ? { ...await first } : await deps.call<MessagePage>('get_messages', { sessionId });
    // A tool-heavy turn can write more than a page. Bridge that range before
    // merging with loaded history; IDs are global, so adjacency is not meaningful.
    let firstId = latest.messages[0]?.id;
    while (knownId && firstId && firstId > knownId && latest.hasOlder && sessionId === deps.openId() && generation === deps.generation()) {
      const older = await deps.call<MessagePage>('get_messages', { sessionId, beforeId: firstId });
      const earlier = older.messages.filter(message => message.id < firstId);
      if (!earlier.length) break;
      latest.messages = [...earlier, ...latest.messages]; latest.hasOlder = older.hasOlder;
      firstId = latest.messages[0].id;
    }
    return latest;
  }
  /** The page a thread opened from its tile draws first: none when its remembered page holds the tile's oldest drawn
   *  turn (`anchor`), else the tile's own page, which does (the tile drew from it; a copy, as the open replaces
   *  messages). A run starting drops the tile's page (loadWakeExchange): its newest page is read then, and older ones
   *  until one holds the turn. None that does: the pane opens at its bottom, as any open. */
  async function tileOpenPage(id: string, anchor: string): Promise<MessagePage | undefined> {
    const holds = (page: MessagePage | undefined): boolean => Boolean(page?.messages.some(message => String(message.id) === anchor));
    if (holds(threadPages.get(id))) return undefined;
    const tilePage = deps.tilePages.get(id);
    if (tilePage && holds(tilePage)) return { messages: [...tilePage.messages], hasOlder: tilePage.hasOlder };
    try {
      let page = await deps.call<MessagePage>('get_messages', { sessionId: id });
      for (let read = 0; !holds(page) && page.hasOlder && read < TILE_OPEN_PAGES; read++) {
        const beforeId = page.messages.find(message => message.id > 0)?.id;
        if (!beforeId) break;
        const older = await deps.call<MessagePage>('get_messages', { sessionId: id, beforeId });
        const earlier = older.messages.filter(message => message.id < beforeId);
        if (!earlier.length) break;
        page = { messages: [...earlier, ...page.messages], hasOlder: older.hasOlder };
      }
      return holds(page) ? page : undefined;
    } catch (error) {
      // The open goes ahead from the pane's own page, at its bottom.
      deps.report(error);
      return undefined;
    }
  }
  return {
    latestMessagePage, tileOpenPage,
    pages: threadPages,
    shed(activeId): void {
      const active = activeId ? threadPages.get(activeId) : undefined;
      threadPages.clear();
      if (activeId && active) threadPages.set(activeId, active);
      shownPages = activeId && active ? [activeId] : [];
      if (bootThread?.task.id !== activeId) bootThread = undefined;
    },
    setBootThread: thread => { bootThread = thread; },
    takeBootThread, openThreadRead, rememberThread, cacheThreadPage, seedEmptyThread,
  };
}
