/* The main transcript's window (transcript-rows.ts, transcript-window.ts), and the tiles' (mountTileWindows): what it has drawn, and the steps that widen
 * it (the reader nearing the top, Find, a fetched page joining) and narrow it (a return to the bottom). What a row holds
 * (turn cards, folds, notes, workers) stays with main.ts, which supplies it through TranscriptViewHost. */
import { captureTranscriptAnchor } from './transcript-scroll';
import { MIN_TRIM_MESSAGES, MIN_TRIM_TURNS, MORE_TURNS, ROW_BUDGET, SLICE_MS_PER_WEIGHT, learnSliceCost, olderMargin, sliceWeight, drawRows, joinIndex, parseRow, rowsIntact, shedMarkup, swapRowNodes, trimCount, turnWeight, windowAnchor, windowShort, windowStart, type DrawnRow, type TurnIds } from './transcript-rows';
import { markdownCache, prepareFindMarkdown, pruneCodeScroll, withPreparedMarkdown } from './dom';
import { exactCount, FIND_CLOSE, FIND_REFRESH, replyCount } from './thread-find';
import { exactFindReplyCount, forgetFindRendered, rememberFindRendered, setFindQuery } from './transcript-host';
import { notePaneSession, reportForeground, unobserveDetachedRows, visibleThreads } from './transcript-view-memory';
import { drawnFrom, emptyWindow, firstRowNode, holdPlace, insertRowsAbove, noteOpeningTranscript, rowTops, skipFarRows, stepFrom, stepWhenFormatted, takeTrimmed, trimWindow, type RowsWindow } from './transcript-window';

type Formattable = { role: string; content: string } | undefined;

export interface TranscriptViewHost<Turn, Views> {
  scroller: HTMLElement;
  /** The open thread. */
  openId(): string;
  /** Whether the open thread draws whole (a bot thread: bot-thread.ts decorates across all of its rows). */
  drawsWhole(): boolean;
  /** Whether the transcript shows something other than its thread (a shared channel keeps the thread open). */
  elsewhere(): boolean;
  visible(): boolean;
  /** A thread's saved turns as drawn (a live card's exchange left out). */
  savedTurns(sessionId: string): Turn[];
  turnIds(turn: Turn): string[];
  /** The messages of `turns` whose Markdown is formatted before they draw (`all`: long folded replies too). */
  messagesOf(turns: readonly Turn[], all?: boolean): readonly Formattable[];
  /** A saved turn's markup for `sessionId`, from the markup cache when it holds (computes its inputs once). */
  markup(sessionId: string): (turn: Turn) => string;
  /** What the reader set in a row, or undefined when they never touched it. */
  captureViews(row: DrawnRow): Views | undefined;
  restoreViews(row: DrawnRow, views: Views): void;
  /** Formats rows parsed into `fragment` and puts back the open notes in `back`; answers which nodes replaced which. */
  prepare(fragment: DocumentFragment, back: readonly (Views | undefined)[], turns: readonly Turn[]): Map<ChildNode, ChildNode>;
  /** Redraws one row in place, keeping its folds and formatted text; its replies are left for `watch`. */
  redrawRow(row: DrawnRow, html: string, turn: Turn): DrawnRow;
  /** Rows came or went: workers (and, unless `workersOnly`, threads cards) drawn into rows after the fact catch up. */
  rowsChanged(workersOnly?: boolean): void;
  /** Measures new replies (ones `defer` names are left to their observer) and answers the writes that clamp them, to
   *  run after the step's own reads, and how much those writes change the rows' height (turn-card.ts measureReplies). */
  watch(nodes: readonly Node[], defer: (node: Node) => boolean): { apply(): void; shift: number };
  /** The reader's scroll position after a step held their place. */
  placed(top: number): void;
  /** Whatever keeps a trim off right now (not at the bottom, a tail bridging, Find open). */
  trimBlocked(): boolean;
  findInput(): HTMLInputElement | null;
  /** How many matches Find would find in a turn once drawn, counted in memory (main.ts findCount, thread-find.ts drawnText). */
  findCount(turn: Turn, query: string): number;
  /** Works out in the background what findCount cannot count yet in `turns` (transcript-host.ts findCounter); undefined when nothing. */
  prepareCounts(turns: readonly Turn[], signal?: AbortSignal): Promise<void> | undefined;
  /** The drawn replies left to format as they near the reader (main.ts lazyReplies), and painting those now formatted. */
  deferredReplies(): readonly Formattable[];
  paintDeferred(source?: string): void;
  /** Whether a step up should wait (a wheel or touch momentum gesture under way, well clear of the top): drawing rows
   *  above the reader writes scrollTop, which ends WKWebView's momentum mid-swipe. The step waits for flushPendingStep. */
  deferCommit?(): boolean;
  /** Whether off-screen above-viewport far-row reveals should wait until the reader's scroll gesture settles.
   *  Falls back to `deferCommit` when omitted. */
  deferAboveReveal?(): boolean;
  /** Every loaded turn is drawn and the window is still too short to scroll: the host fetches an older page. */
  fetchOlder(): void;
  report(error: unknown): void;
}

/** How long the reader stays at the bottom before a widened window narrows, so a scroll passing through is left alone. */
const TRIM_SETTLE_MS = 400;
/** Match the native memory release's quiet window without waiting for its event to reclaim markup. */
const INACTIVE_MARKUP_KEEP_MS = 5_000;
/** The idle time a trim's slice of rows may take before the rest waits for the next idle period. */
const TRIM_SLICE_MS = 4;
/** Runs `run` when the page is idle, never forced by a timeout: a trim is never worth delaying the reader's input. */
const idle = (run: (deadline?: IdleDeadline) => void): void => {
  if (typeof requestIdleCallback === 'function') requestIdleCallback(run);
  else setTimeout(run);
};


/** Where turn grouping (turn-activity.ts groupTurns) restarts whatever came before: a user or coordination message
 *  opens a turn, a handoff stands alone and a Changes row closes its turn. */
type Grouped = { role: string };
const opensTurn = (message: Grouped): boolean => message.role === 'user' || message.role === 'coordination';
const resetsTurns = (message: Grouped): boolean => opensTurn(message) || message.role === 'handoff' || message.role === 'changes';

/** An older page joined above messages already grouped into `turns`: only the page and the seam (the history's head up
 *  to its first boundary, past which grouping it alone or under the page agrees) are grouped, never the whole history. */
export function prependTurns<M extends Grouped, T>(group: (messages: M[]) => T[], older: readonly M[], existing: readonly M[], turns: readonly T[]): T[] {
  let end = 0;
  while (end < existing.length && !resetsTurns(existing[end])) end++;
  const head = existing.slice(0, end < existing.length && !opensTurn(existing[end]) ? end + 1 : end);
  return group([...older, ...head]).concat(turns.slice(head.length ? group(head).length : 0));
}

/** The turns of `messages.slice(0, length)` from `turns`, those of all of `messages`. A slice ending on a boundary (a
 *  live run's saved part ends on its newest user, coordination or Changes row) groups only the turns past it again. */
export function prefixTurns<M extends Grouped, T>(group: (messages: M[]) => T[], messages: readonly M[], length: number, turns: readonly T[]): T[] {
  const last = messages[length - 1];
  if (!last) return [];
  if (!resetsTurns(last)) return group(messages.slice(0, length));
  const opens = opensTurn(last), kept = turns.slice(0, turns.length - group(messages.slice(opens ? length - 1 : length)).length);
  return opens ? kept.concat(group([last])) : kept;
}

/** A thread's saved turns, grouped once and kept while its messages are the same array; an older page joining above
 *  them (`prepend`) groups just that page and the seam. Messages and turns are never changed in place. */
export function turnGrouping<M extends Grouped, T>(group: (messages: M[]) => T[]) {
  let source: readonly M[] | undefined, turns: T[] = [];
  const of = (messages: readonly M[]): T[] => {
    if (messages !== source) { turns = group(messages.slice()); source = messages; }
    return turns;
  };
  return {
    of,
    /** The turns of `messages`' first `length`, a live run's saved part (prefixTurns). */
    prefix: (messages: readonly M[], length: number): T[] => length === messages.length ? of(messages) : prefixTurns(group, messages, length, of(messages)),
    /** `messages` is `older` joined above `previous`; when `previous` is what was grouped last, its turns carry over. */
    prepend(older: readonly M[], previous: readonly M[], messages: readonly M[]): void {
      if (previous !== source) return;
      turns = prependTurns(group, older, previous, turns);
      source = messages;
    },
  };
}

/** `ids` remembered per turn: a turn that carried over (an older page joined, a redraw) keeps its ids, so only the
 *  page's turns and the seam are worked out again. Turns are never changed in place. */
export function cachedTurnIds<Turn, Ids>(ids: (turn: Turn) => Ids): (turn: Turn) => Ids {
  const known = new WeakMap<object, Ids>();
  return turn => {
    let found = known.get(turn as object);
    if (found === undefined) known.set(turn as object, found = ids(turn));
    return found;
  };
}

export function mountTranscriptView<Turn, Views>(host: TranscriptViewHost<Turn, Views>) {
  const scroller = host.scroller, idsOf = cachedTurnIds(host.turnIds);
  let view: RowsWindow<Turn, Views> = emptyWindow();
  /** Threads whose next step up is being formatted: one thread's wait must not hold up the next one opened. */
  const preparing = new Map<string, (() => void) | null>();
  /** Which thread the reader last searched: a Find bar left open draws nothing in a thread it merely arrived at. */
  let findAsked = '', findStepping = '';
  let findQuery = '', findWork = new AbortController(), formatting: Promise<void> | undefined;
  /** Deferred replies still pending after a paint attempt. A failed paint must not restart Find's formatting loop. */
  const findUnpainted = new Set<string>();
  /** The window last measured with nothing worth trimming: unchanged, it is not measured again. */
  let settled = '';
  let trimTimer = 0;
  let markupShedTimer = 0;
  const scheduleMarkupShed = (): void => {
    if (typeof window === 'undefined' || markupShedTimer) return;
    markupShedTimer = window.setTimeout(() => {
      markupShedTimer = 0;
      shedMarkup(new Set(visibleThreads()));
    }, INACTIVE_MARKUP_KEEP_MS);
  };
  /** Rows far from the reader skip layout; a bot thread's rows never do. */
  const farRows = skipFarRows(scroller, () => host.placed(scroller.scrollTop), () => Boolean(host.deferAboveReveal ? host.deferAboveReveal() : host.deferCommit?.()));
  const syncFarRows = (): void => farRows.sync(view.sessionId === host.openId() && !host.drawsWhole() ? view.rows.flatMap(row => row.nodes) : []);

  /** Whether the transcript still shows `shown`: a shared channel, an error page, a loading line or a thread switch replaces the rows. */
  const onScreen = (shown: RowsWindow<Turn, Views>): boolean => shown.sessionId === host.openId() && !host.elsewhere() && rowsIntact(scroller, shown.rows);
  /** Whether the transcript still shows `shown` with older turns to add. */
  const canShowOlder = (shown: RowsWindow<Turn, Views>): boolean => shown.first !== null && !host.drawsWhole() && onScreen(shown);

  /** Runs `run` in a task after the next paint (its errors reported, as a step's are). An animation frame callback
   *  alone runs before that paint, in the same frame as the step that asked for it. */
  const afterPaint = (run: () => void): void => {
    requestAnimationFrame(() => setTimeout(() => { try { run(); } catch (error) { host.report(error); } }));
  };
  /** Whether a step already drew in this frame: a step costs about a frame's budget, so a second one waits for the next. */
  let steppedThisFrame = false;
  const noteStep = (): void => { if (!steppedThisFrame) { steppedThisFrame = true; afterPaint(() => { steppedThisFrame = false; }); } };
  /** Runs `step` now, or after the next paint if a step already drew in this frame. */
  const inFrame = (step: () => void): void => {
    if (!steppedThisFrame) { try { step(); } catch (error) { host.report(error); } return; }
    afterPaint(step);
  };

  /** Draws the turns from `from` above the ones shown, without touching those or the live card. */
  function prepend(from: number): void {
    noteStep();
    const shown = view, markup = host.markup(shown.sessionId);
    const turns = shown.turns.slice(from, drawnFrom(shown));
    const drawn = turns.map(turn => parseRow(markup(turn)));
    // Turns a trim took down come back as the reader left them.
    const { back, trimmed } = takeTrimmed(shown, from);
    drawn.forEach((row, index) => { const views = back[index]; if (views) host.restoreViews(row, views); });
    const restore = holdPlace(scroller);
    let fresh = drawn;
    insertRowsAbove(scroller, firstRowNode(shown.rows, scroller), drawn, fragment => {
      fresh = swapRowNodes(drawn, host.prepare(fragment, back, turns));
    });
    view = { ...shown, first: windowAnchor(shown.ids, from), rows: [...fresh, ...shown.rows], trimmed };
    // Every write first (workers, threads cards), then the new replies' heights and their clamps, and only then the
    // scroll, read at the final extent: an estimate of the clamps left to the engine's anchoring lands thousands of
    // pixels off in WebKit, which claims `overflow-anchor` yet does not anchor the transcript.
    host.rowsChanged();
    host.watch(fresh.flatMap(row => row.nodes), farRows.isAside).apply();
    host.placed(restore());
    syncFarRows();
    fill();
  }

  /** A reader's step being drawn a slice per frame: its thread, the anchor of the oldest turn it draws to, and the latest
   *  request made meanwhile (asked once the step is drawn, as stepWhenFormatted does). */
  let slicing: { sessionId: string; anchor: string; again?: () => void } | undefined;
  /** What a slice costs per unit of turnWeight, as measured on this machine. */
  let msPerWeight = SLICE_MS_PER_WEIGHT;
  const endSlices = (): void => {
    const again = slicing?.again;
    slicing = undefined;
    if (again) { try { again(); } catch (error) { host.report(error); } }
  };
  /** Draws the turns from `from` up to the window a slice per frame, each slice sized to STEP_SLICE_MS, so no frame of
   *  the reader's scroll carries a whole step. Every slice holds the reader's place (prepend), and one waits while their
   *  gesture is under way (host.deferCommit) as a whole step does. The target is a message id, so a page joining
   *  meanwhile (which shifts every index) still ends the step where it was asked to. */
  function prependInSlices(from: number): void {
    const sessionId = view.sessionId, anchor = view.ids[from]?.[0];
    if (anchor === undefined) return;
    slicing = { sessionId, anchor };
    const next = (): void => {
      if (slicing?.sessionId !== sessionId || slicing.anchor !== anchor) return;
      const target = view.ids.findIndex(ids => ids.includes(anchor)), until = drawnFrom(view);
      if (view.sessionId !== sessionId || target < 0 || until <= target || !canShowOlder(view)) { endSlices(); return; }
      if (host.deferCommit?.()) { pendingStep = { sessionId, run: next }; return; }
      const start = Math.max(target, stepFrom(view, MORE_TURNS, sliceWeight(msPerWeight)));
      const weight = view.ids.slice(start, until).reduce((total, ids) => total + turnWeight(ids), 0), began = performance.now();
      prepend(start);
      msPerWeight = learnSliceCost(msPerWeight, performance.now() - began, weight);
      if (drawnFrom(view) > target && canShowOlder(view)) afterPaint(next); else endSlices();
    };
    next();
  }

  /** Draws older turns above the ones shown, formatted first so they arrive in their final height. False when there are none.
   *  `again` asks afresh if the reader asked while a step was formatting (stepWhenFormatted). A reader's step (the
   *  usual size) lands a slice per frame (prependInSlices); a larger one (a host's backfill) lands at once. */
  function showOlder(more = MORE_TURNS, budget = ROW_BUDGET, again?: () => void): boolean {
    const shown = view;
    if (!canShowOlder(shown)) return false;
    // A step still landing its slices covers this request; asked again once it is drawn. One left in another thread
    // (held for a gesture when the reader switched) is dropped: its next slice sees the change and stops.
    if (slicing && slicing.sessionId !== shown.sessionId) slicing = undefined;
    if (pendingStep && pendingStep.sessionId !== shown.sessionId) pendingStep = undefined;
    if (slicing) {
      if (again) slicing.again = again;
      if (pendingStep && !host.deferCommit?.()) flushPendingStep();
      return true;
    }
    if (pendingStep) {
      if (!host.deferCommit?.()) flushPendingStep();
      return true;
    }
    const sliced = more <= MORE_TURNS && budget <= ROW_BUDGET;
    // A step whose text was already formatted lands in the same task, so a reader asking again (`again`) could chain
    // several in one frame: each waits for a frame of its own.
    stepWhenFormatted(preparing, shown.sessionId, host.messagesOf(shown.turns.slice(stepFrom(shown, more, budget), drawnFrom(shown))), () => inFrame(() => {
      const commit = (): void => {
        if (view.sessionId !== shown.sessionId || view.first !== shown.first || !canShowOlder(view)) return;
        if (sliced) prependInSlices(stepFrom(view, more, budget)); else prepend(stepFrom(view, more, budget));
      };
      // Formatted already; only the drawing waits for the reader's gesture to settle.
      if (host.deferCommit?.()) { pendingStep = { sessionId: shown.sessionId, run: commit }; return; }
      pendingStep = undefined;
      commit();
    }), host.report, again);
    return true;
  }

  /** A step up formatted while the reader's gesture was under way (host.deferCommit), drawn once it settles. */
  let pendingStep: { sessionId: string; run: () => void } | undefined;
  /** Draws the step held back during a gesture, if the window still wants it (the reader still near the top). */
  function flushPendingStep(): void {
    farRows.flush();
    const step = pendingStep;
    pendingStep = undefined;
    if (!step || step.sessionId !== view.sessionId || !canShowOlder(view) || scroller.scrollTop > olderMargin(scroller.clientHeight)) {
      // A step held mid-slice that the reader no longer wants ends here, so the next one is not kept waiting on it.
      if (step && slicing) endSlices();
      return;
    }
    inFrame(step.run);
  }

  const findWanted = (sessionId: string): HTMLInputElement | undefined => {
    const input = host.findInput();
    return view.sessionId === sessionId && findAsked === sessionId && input?.value && canShowOlder(view) ? input : undefined;
  };
  /* Find searches the turns not drawn yet in memory, and draws only down to the match it needs: the newest one above
   * the window when a query is typed, the next one when the reader steps past the oldest drawn (thread-find.ts
   * `extend`). Drawing every loaded turn instead cost seconds and tens of thousands of nodes in a deep thread. */
  /** A turn's count, asked afresh each time: the host keeps each message's text, so a count is only string searches, and
   *  a reply formatted since (by Find or by a step) is counted by its formatted text at once. */
  const countIn = (turn: Turn, query: string): number => host.findCount(turn, query);
  /** Asks the bar to count and search `sessionId` again, keeping its current match, while the reader still searches it. */
  const refreshFind = (sessionId: string): void => {
    const input = host.findInput();
    if (input?.value && view.sessionId === sessionId && findAsked === sessionId) input.dispatchEvent(new Event(FIND_REFRESH));
  };
  /** The query (and thread) whose newest match was last drawn: a search asking again draws nothing more. */
  let findDrawn = '';
  /** The index of the newest turn above the window that matches (`oldest`: the oldest), or -1. */
  function matchAbove(query: string, oldest: boolean): number {
    const before = drawnFrom(view);
    if (oldest) { for (let index = 0; index < before; index++) if (countIn(view.turns[index], query)) return index; return -1; }
    for (let index = before - 1; index >= 0; index--) if (countIn(view.turns[index], query)) return index;
    return -1;
  }
  /** Matches in one unpainted deferred reply (already inside the drawn window, invisible to DOM search). */
  function deferredReplyMatches(source: string, query: string): number {
    const exact = exactFindReplyCount(source, query);
    if (exact !== undefined) return exact;
    const html = markdownCache.get(source);
    if (html !== undefined) {
      const text = rememberFindRendered(source, html);
      return exactFindReplyCount(source, query) ?? exactCount(text, query);
    }
    return replyCount({}, source, query);
  }
  /** Whether an unpainted deferred reply still needs Find formatting/painting for the active query. */
  const hasPendingDeferred = (): boolean => Boolean(findQuery) && host.deferredReplies().some(message =>
    message?.role === 'assistant' && !findUnpainted.has(message.content) && exactFindReplyCount(message.content, findQuery) !== 0);
  /** Matches above the window plus unpainted deferred replies inside the window, for the bar's count. */
  function olderMatches(query: string): number {
    if (!query || !onScreen(view)) return 0;
    let total = canShowOlder(view)
      ? view.turns.slice(0, drawnFrom(view)).reduce((sum, turn) => sum + countIn(turn, query), 0)
      : 0;
    for (const message of host.deferredReplies())
      if (message?.role === 'assistant') total += deferredReplyMatches(message.content, query);
    return total;
  }
  /** Draws down to turn `target`, formatted first so a match spanning formatting is found, one step a frame so a long
   *  way down never freezes; then `done`. The rows lay out at their true height before the observer sets far ones aside,
   *  so the match the bar scrolls to does not move. */
  /** A step the reader asked for (Enter past the oldest drawn match) while a draw-down was still on its way: it runs once that lands. */
  let queuedExtend: { sessionId: string; run: () => void } | undefined;
  const runQueuedExtend = (sessionId: string): void => {
    const queued = queuedExtend;
    if (queued?.sessionId !== sessionId) return;
    queuedExtend = undefined;
    queued.run();
  };
  function drawDownTo(sessionId: string, query: string, target: number, done: () => void): boolean {
    if (findStepping === sessionId) return false;
    findStepping = sessionId;
    const { signal } = findWork;
    const current = (): boolean => !signal.aborted && view.sessionId === sessionId && host.openId() === sessionId;
    const end = (): void => {
      if (signal.aborted) return;
      findStepping = '';
      if (current()) done();
      runQueuedExtend(sessionId);
      if (current() && findStepping !== sessionId) refreshFind(sessionId);
    };
    const finish = (): void => {
      if (!current() || host.elsewhere()) { end(); return; }
      // A matching reply may have been deferred when it drew after HTML eviction. Let it paint before
      // the bar tries to select its range, including a step queued while we were drawing down.
      formatForFind(sessionId, query);
      if (formatting) void formatting.then(finish, end); else end();
    };
    const step = (): void => {
      if (!current() || !findWanted(sessionId) || drawnFrom(view) <= target) { finish(); return; }
      const from = Math.max(stepFrom(view), target);
      // Prepare each step's replies right before prepending so every step stays hot in the 1 MiB HTML cache
      // (preventing earlier steps from evicting `target` and avoiding raw-text layout on deferred oversized turns),
      // with `from` prepared last so `target` is most recently cached.
      const sources = new Set<string>();
      for (const message of host.messagesOf(view.turns.slice(from, drawnFrom(view)).reverse(), true)) {
        if (message?.role !== 'assistant' || message.content.length * 2 > markdownCache.limit) continue;
        sources.delete(message.content);
        sources.add(message.content);
      }
      const commit = (): void => {
        if (!current() || !findWanted(sessionId) || drawnFrom(view) <= target) { finish(); return; }
        // A step that throws must not leave Find stepping for good, which would keep every later draw-down (and trim) off.
        try { prepend(Math.max(stepFrom(view), target)); } catch (error) { findStepping = ''; findDrawn = ''; queuedExtend = undefined; host.report(error); refreshFind(sessionId); return; }
        inFrame(step);
      };
      if (!sources.size) { inFrame(commit); return; }
      void prepareFindMarkdown(sources, undefined, () => !current()).catch(host.report).then(() => inFrame(commit));
    };
    step();
    return true;
  }
  /** Threads whose tools above the window are being worked out for Find's count. */
  const counting = new Map<string, Promise<void>>();
  /** Find approximates undrawn reply counts from the source until their rendered text is known. Tools above the window
   *  count once prepared. A search does both in the background, and paints each deferred reply while its HTML is cached. */
  function formatForFind(sessionId: string, query: string): void {
    const older = canShowOlder(view) ? view.turns.slice(0, drawnFrom(view)) : [];
    const { signal } = findWork;
    const counts = counting.has(sessionId) ? undefined : host.prepareCounts(older, signal);
    if (counts) {
      counting.set(sessionId, counts);
      const clearCounting = (): void => { if (counting.get(sessionId) === counts) counting.delete(sessionId); };
      void counts.then(() => {
        clearCounting();
        if (!signal.aborted && view.sessionId === sessionId && host.openId() === sessionId && findAsked === sessionId) {
          findDrawn = '';
          refreshFind(sessionId);
        }
      }, error => {
        clearCounting();
        host.report(error);
      }).finally(clearCounting);
    }
    if (formatting) return;
    const pending = new Set<string>(), deferred = new Set<string>();
    for (const message of host.messagesOf(older, true))
      if (message?.role === 'assistant' && exactFindReplyCount(message.content, query) === undefined) pending.add(message.content);
    // A reply already counted above the window can become deferred once its turn draws after eviction.
    // If its exact count is zero, it can stay deferred until the reader reaches it.
    for (const message of host.deferredReplies()) {
      if (message?.role !== 'assistant' || findUnpainted.has(message.content)) continue;
      if (exactFindReplyCount(message.content, query) === 0) continue;
      deferred.add(message.content);
      pending.add(message.content);
    }
    if (!pending.size) return;
    const cancelled = (): boolean => signal.aborted || view.sessionId !== sessionId || host.openId() !== sessionId;
    const clearFormatting = (): void => { if (formatting === batch) formatting = undefined; };
    const batch = prepareFindMarkdown(pending, (source, html) => {
      rememberFindRendered(source, html);
      if (deferred.has(source)) withPreparedMarkdown(source, html, () => host.paintDeferred(source));
    }, cancelled).then(() => {
      clearFormatting();
      if (cancelled()) return;
      if (deferred.size) for (const message of host.deferredReplies())
        if (message?.role === 'assistant' && deferred.has(message.content)) findUnpainted.add(message.content);
      findDrawn = '';
      refreshFind(sessionId);
    });
    formatting = batch;
    void batch.catch(error => { clearFormatting(); host.report(error); }).finally(clearFormatting);
  }
  function changeFindQuery(query: string): void {
    if (query === findQuery) return;
    findQuery = query;
    findWork.abort();
    findWork = new AbortController();
    formatting = undefined;
    counting.clear();
    findDrawn = '';
    findStepping = '';
    queuedExtend = undefined;
    findUnpainted.clear();
    setFindQuery(query);
  }
  function onFindInput(event: Event): void {
    changeFindQuery((event.currentTarget as HTMLInputElement).value);
  }
  function forgetFind(): void {
    changeFindQuery('');
    findAsked = '';
    forgetFindRendered();
  }
  /** A search with a query draws down to its newest match above the window, once per query; the bar searches again when it lands. */
  function showForFind(query: string): void {
    const shown = view, key = `${shown.sessionId}\n${query}`;
    const input = host.findInput();
    input?.addEventListener(FIND_CLOSE, forgetFind, { once: true });
    input?.addEventListener('input', onFindInput);
    if (query && findAsked === shown.sessionId && shown.sessionId === host.openId() && !host.elsewhere()) {
      changeFindQuery(query);
      formatForFind(shown.sessionId, query);
    }
    if (!query || findDrawn === key || findStepping === shown.sessionId || !findWanted(shown.sessionId)) return;
    const target = matchAbove(query, false);
    findDrawn = key;
    // Landing searches afresh, even when the draw reached the top (the window is whole and no longer `findWanted`).
    const landed = (): void => { if (view.sessionId === shown.sessionId) host.findInput()?.dispatchEvent(new Event('input')); };
    if (target >= 0 && !drawDownTo(shown.sessionId, query, target, landed)) findDrawn = '';
  }
  /** The reader stepped past the oldest drawn match: draws down to the next one above (`all`: the oldest), then `done`. */
  function extendFind(query: string, all: boolean, done: () => void): boolean {
    const shown = view;
    if (!query || shown.sessionId !== host.openId() || findAsked !== shown.sessionId || host.elsewhere()) return false;
    changeFindQuery(query);
    // A draw-down still on its way: this step runs once it lands, and lands where the reader asked even if that one drew it.
    if (findStepping === shown.sessionId) {
      queuedExtend = { sessionId: shown.sessionId, run: () => { if (!extendFind(query, all, done) && view.sessionId === shown.sessionId) done(); } };
      return true;
    }
    if (!findWanted(shown.sessionId)) return false;
    const target = matchAbove(query, all);
    return target >= 0 && drawDownTo(shown.sessionId, query, target, done);
  }

  /** A window too short to scroll (a few long agent turns folded to their headers) takes older turns until it can, a
   *  step after each paint (each step asks again), so an open paints its newest turns first; with every loaded turn
   *  drawn, the host fetches an older page, which joins and steps the same way. The window is measured only then,
   *  once the paint has laid it out: measured in the step's own task it would lay out again after the clamps' writes. */
  let filling = false;
  const short = (): boolean => host.visible() && windowShort(scroller.scrollHeight, scroller.clientHeight);
  function fill(): void {
    if (filling) return;
    filling = true;
    afterPaint(() => {
      filling = false;
      if (!short()) return;
      if (canShowOlder(view)) inFrame(() => { if (canShowOlder(view) && short()) prepend(stepFrom(view)); });
      else if (view.first === null && !host.drawsWhole() && onScreen(view)) host.fetchOlder();
    });
  }

  /** A window and how tall the thread is: new rows, or a reply growing at the end, make a trim worth measuring again. */
  const windowKey = (shown: RowsWindow<Turn, Views>): string => `${shown.sessionId}\n${shown.first}\n${shown.rows.length}\n${scroller.scrollHeight}`;
  /** Whether a trim could cut anything, from the turn list alone: fewer widened turns than a trim needs, holding fewer
   *  messages than make one worth it, can never be cut (trimCount), so nothing is measured. */
  function worthTrimming(shown: RowsWindow<Turn, Views>): boolean {
    const start = drawnFrom(shown), limit = windowStart(shown.ids, undefined) - start;
    if (limit < 1) return false;
    const wide = limit >= MIN_TRIM_TURNS || shown.ids.slice(start, start + limit).reduce((total, ids) => total + turnWeight(ids), 0) >= MIN_TRIM_MESSAGES;
    return wide && (!settled || settled !== windowKey(shown));
  }
  /** The reader reached the bottom: once they stay there, a widened window narrows, in idle time. */
  function scheduleTrim(): void {
    if (trimTimer || trimming || !worthTrimming(view)) return;
    trimTimer = window.setTimeout(() => idle(deadline => { trimTimer = 0; trim(deadline); }), TRIM_SETTLE_MS);
  }
  /** Whether nothing keeps a trim of `shown` off right now. */
  const mayTrim = (shown: RowsWindow<Turn, Views>): boolean =>
    !host.drawsWhole() && onScreen(shown) && host.visible() && !host.trimBlocked() && !preparing.has(shown.sessionId) && !findStepping && !revealing && !slicing;
  /** A trim still taking its rows down, a slice per idle period. */
  let trimming = false;
  /** A reader back at the bottom of a widened thread gives the older turns back, keeping enough above them that the next
   *  scroll does not redraw them at once; turns heavy in messages go even when short (trimCount). They come back as any older ones do. */
  function trim(deadline?: IdleDeadline): void {
    const shown = view;
    if (!mayTrim(shown) || !worthTrimming(shown)) return;
    const start = drawnFrom(shown), limit = windowStart(shown.ids, undefined) - start;
    // One pass of reads over the widened rows only; the far ones among them are out of layout, so it stays cheap.
    const tops = rowTops(shown.rows, limit + 1);
    if (!tops) return;
    const cut = trimCount(tops, limit, scroller.scrollTop, shown.ids.slice(start, start + tops.length).map(turnWeight), olderMargin(scroller.clientHeight));
    if (!cut) { settled = windowKey(shown); return; }
    if (shown.rows.slice(0, cut).some(row => row.nodes.some(node => node.contains(document.activeElement)))) return;
    trimming = true;
    cutRows(cut, shown.first, deadline);
  }
  /** Takes the oldest `left` rows down, a slice of about a step's weight per idle period; anything changing meanwhile
   *  (a step drew above, the reader left the bottom, the thread changed) ends it where it is, which leaves a window as
   *  valid as a full cut does. `first` is the window's anchor the count was taken against. */
  function cutRows(left: number, first: string | null, deadline?: IdleDeadline): void {
    const shown = view;
    if (!left || shown.first !== first || !mayTrim(shown)) { trimming = false; return; }
    if (deadline && deadline.timeRemaining() < TRIM_SLICE_MS) { idle(next => cutRows(left, first, next)); return; }
    const start = drawnFrom(shown);
    let cut = 1, weight = turnWeight(shown.ids[start]);
    while (cut < left && weight + turnWeight(shown.ids[start + cut]) <= ROW_BUDGET) weight += turnWeight(shown.ids[start + cut++]);
    const restore = holdPlace(scroller);
    view = trimWindow(shown, cut, host.captureViews);
    host.rowsChanged(true);
    host.placed(restore());
    syncFarRows();
    if (left > cut) idle(next => cutRows(left - cut, view.first, next)); else trimming = false;
  }

  /** Takes a fetched page into the rows on screen without a redraw: only the oldest drawn turn can have changed, by
   *  joining the page's last messages. False when that does not hold and the transcript must draw afresh. */
  function joinPage(): boolean {
    const shown = view;
    if (!onScreen(shown) || host.drawsWhole()) return false;
    const saved = host.savedTurns(shown.sessionId);
    const ids = saved.map(idsOf), at = joinIndex(shown.ids.slice(drawnFrom(shown)), ids);
    if (at === undefined) return false;
    const html = host.markup(shown.sessionId)(saved[at]), [oldest, ...rest] = shown.rows;
    if (html !== oldest.html && !oldest.nodes.length) return false;
    // Rows set aside skip layout and lie far from the reader: the anchor search steps over them rather than lay them out.
    const restore = captureTranscriptAnchor(scroller, farRows.isAside);
    // The new extent first: where a worker goes depends on whether older turns are still to come.
    view = { ...shown, first: windowAnchor(ids, at), ids, turns: saved };
    const redrawn = html !== oldest.html ? host.redrawRow(oldest, html, saved[at]) : undefined;
    if (redrawn) view = { ...view, rows: [redrawn, ...rest] };
    // The redrawn row lost what is drawn into it after the fact: its workers and any threads card. Then, as a step
    // does, the replies' clamps, and the reader's place last, measured at the final layout.
    host.rowsChanged();
    if (redrawn) host.watch(redrawn.nodes, farRows.isAside).apply();
    restore();
    host.placed(scroller.scrollTop);
    return true;
  }

  /* Jumps to a turn (the scroll indicator, a link to a message): the window draws down to it first, a step a frame,
   * and the target row and its neighbours lay out at once, so the position the caller scrolls to is exact. */
  /** Threads whose reveal is being formatted, kept apart from the reader's own steps (`preparing`) and Find's. */
  const forReveal = new Map<string, (() => void) | null>();
  /** Reveals in flight: a trim would take down the rows they draw. */
  let revealing = 0;
  /** The latest reveal: a newer one supersedes it. */
  let revealToken = 0;
  const turnIndexOf = (messageId: string): number => view.ids.findIndex(ids => ids.includes(messageId));
  const rowElement = (row: DrawnRow | undefined): HTMLElement | null => row?.nodes.find((node): node is HTMLElement => node instanceof HTMLElement) ?? null;
  /** Lays out drawn turn `index` (and its neighbours) now; its first element, or null. */
  function revealDrawn(index: number): HTMLElement | null {
    const element = rowElement(view.rows[index - drawnFrom(view)]);
    farRows.reveal(element);
    return element;
  }
  /** Draws down to the turn holding `messageId` and lays it out; true once it is drawn, false if it cannot be
   *  (not in the thread, the thread left, `signal` aborted, a newer reveal). */
  function revealTurn(messageId: string, signal?: AbortSignal): Promise<boolean> {
    const shown = view, sessionId = shown.sessionId, target = turnIndexOf(messageId);
    if (target < 0 || !onScreen(shown) || signal?.aborted) return Promise.resolve(false);
    if (target >= drawnFrom(shown)) { revealDrawn(target); return Promise.resolve(true); }
    const token = ++revealToken;
    revealing++;
    return new Promise<boolean>(resolve => {
      let done = false;
      const finish = (landed: boolean): void => {
        if (done) return;
        done = true; revealing--;
        signal?.removeEventListener('abort', aborted);
        resolve(landed);
      };
      const aborted = (): void => finish(false);
      signal?.addEventListener('abort', aborted, { once: true });
      const live = (): boolean => !done && token === revealToken && !signal?.aborted && view.sessionId === sessionId && onScreen(view);
      const next = (): void => {
        if (!live()) { finish(false); return; }
        // Asked afresh each step: a page joining meanwhile shifts every index.
        const at = turnIndexOf(messageId);
        if (at < 0) { finish(false); return; }
        if (drawnFrom(view) <= at) { revealDrawn(at); finish(true); return; }
        if (!canShowOlder(view)) { finish(false); return; }
        try { prepend(Math.max(stepFrom(view), at)); } catch (error) { host.report(error); finish(false); return; }
        inFrame(next);
      };
      const begin = (): void => {
        if (!live()) { finish(false); return; }
        const at = turnIndexOf(messageId);
        if (at < 0) { finish(false); return; }
        // Busy with an earlier reveal: `begin` runs again once that step is done. A formatting error is only reported:
        // the step still runs and draws the rows unformatted.
        stepWhenFormatted(forReveal, sessionId, host.messagesOf(view.turns.slice(Math.min(at, drawnFrom(view)), drawnFrom(view))), () => inFrame(next), host.report, begin);
      };
      begin();
    });
  }
  /** The drawn row holding `messageId`, laid out now; null when it is not drawn. */
  function rowElementForMessage(messageId: string): HTMLElement | null {
    const index = turnIndexOf(messageId);
    return index < 0 || index < drawnFrom(view) ? null : revealDrawn(index);
  }
  /** Every drawn turn with its first element, in order, while the transcript shows the window. */
  function drawnRowElements(): { index: number; ids: TurnIds; element: HTMLElement }[] {
    if (!onScreen(view)) return [];
    const start = drawnFrom(view);
    return view.rows.flatMap((row, offset) => {
      const element = rowElement(row);
      return element ? [{ index: start + offset, ids: view.ids[start + offset], element }] : [];
    });
  }

  const reset = (): void => {
    clearTimeout(trimTimer);
    trimTimer = 0;
    trimming = false;
    slicing = undefined;
    pendingStep = undefined;
    forgetFind();
    const previous = view;
    view = emptyWindow();
    if (previous.rows.length) unobserveDetachedRows(previous.rows);
    if (previous.sessionId) scheduleMarkupShed();
    farRows.sync([]);
    pruneCodeScroll();
  };

  return {
    get view(): RowsWindow<Turn, Views> { return view; },
    set view(next: RowsWindow<Turn, Views>) {
      const previous = view;
      view = next;
      if (previous.rows.length && previous.rows !== next.rows) unobserveDetachedRows(previous.rows);
      if (previous.sessionId !== next.sessionId) {
        if (next.sessionId) noteOpeningTranscript(scroller);
        if (previous.sessionId) { pruneCodeScroll(); scheduleMarkupShed(); }
      }
      notePaneSession(next.sessionId);
    },
    /** A saved turn's ids, remembered per turn (cachedTurnIds). */
    idsOf,
    onScreen, canShowOlder, showOlder, flushPendingStep, flushFarRows: farRows.flush, showForFind, extendFind, olderMatches, fill, scheduleTrim, joinPage, syncFarRows,
    revealTurn, rowElementForMessage, drawnRowElements, reset,
    /** Whether a step for the open thread is being formatted. */
    preparing: (sessionId: string): boolean => preparing.has(sessionId),
    /** The reader searched this thread: a query now draws its older turns too. */
    noteFind(sessionId: string): void {
      if (findAsked !== sessionId) forgetFind();
      findAsked = sessionId;
    },
    forgetFind,
    /** Whether Find has finished its background count, draw-down and deferred-reply formatting work for the open thread. */
    countsSettled: (): boolean => findAsked === view.sessionId && !counting.has(view.sessionId) && !formatting && findStepping !== view.sessionId && !hasPendingDeferred(),
  };
}
export type TranscriptView<Turn, Views> = ReturnType<typeof mountTranscriptView<Turn, Views>>;
export { LEFT_ROWS_KEEP_MS, leftRowsCache, leftViews, shedHiddenThreads, visibleThreads } from './transcript-view-memory';

/** What a tile view has drawn: the anchor of its oldest drawn turn (null: all of them), every saved turn, and the rows. */
export type TileWindow<Turn> = { first: string | null; ids: TurnIds[]; turns: Turn[]; rows: DrawnRow[] };

export interface TileWindowsHost<Turn> {
  /** Redraws a tile's rows (main.ts drawTile, which calls `draw` below for its saved turns). */
  redraw(id: string, rows: HTMLElement, scroller: HTMLElement): void;
  turnIds(turn: Turn): TurnIds;
  messagesOf(turns: readonly Turn[]): readonly Formattable[];
  /** Draws a saved tool's lazy body (a tile's folds open focused or not). */
  fillToolBody(tool: HTMLDetailsElement): void;
  report(error: unknown): void;
}

/** The tiles' windows: each tile view draws its newest turns, as the pane does, and older ones as its reader nears the top. */
export function mountTileWindows<Turn>(host: TileWindowsHost<Turn>) {
  const views = new WeakMap<HTMLElement, TileWindow<Turn>>(), preparing = new WeakMap<HTMLElement, (() => void) | null>();
  /** Whether a tile's reader is within reach of its top (thread-tiles.ts asks for more there). */
  const nearTop = (scroller: HTMLElement): boolean => scroller.scrollTop < olderMargin(scroller.clientHeight) && scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight >= 48;

  /** Draws `saved` into a tile's rows from its window, keeping every row whose markup did not change, then `trailing`.
   *  `restore` puts back what the reader had open and answers which nodes replaced which. */
  function draw(rows: HTMLElement, saved: Turn[], markup: (turn: Turn) => string, trailing: string, restore: () => Map<ChildNode, ChildNode>): { from: number; added: ChildNode[] } {
    const view = views.get(rows), ids = saved.map(host.turnIds), from = windowStart(ids, view && rowsIntact(rows, view.rows) ? view.first : undefined);
    const { rows: drawn, added } = drawRows(rows, view?.rows ?? [], saved.slice(from).map(markup), trailing);
    if (view?.rows.length) unobserveDetachedRows(view.rows);
    // A note the reader had open goes back in place of the redrawn one, so the row lists the node that is on screen.
    views.set(rows, { first: windowAnchor(ids, from), ids, turns: saved, rows: swapRowNodes(drawn, restore()) });
    // A tile shown or redrawn: the memory release learns the threads on screen if they changed.
    reportForeground(false);
    return { from, added };
  }

  /** Formats older turns first, as the pane does, so they arrive in their final height. A step gone stale while it
   *  formatted (the tile redrew, another step landed) asks once more if the reader is still near the top: no scroll may follow. */
  function showMore(id: string, rows: HTMLElement, scroller: HTMLElement, retry = true): void {
    const view = views.get(rows);
    if (!view || view.first === null) return;
    const askAgain = (): void => { if (rows.isConnected && nearTop(scroller)) showMore(id, rows, scroller, false); };
    stepWhenFormatted(preparing, rows, host.messagesOf(view.turns.slice(stepFrom(view), drawnFrom(view))), () => {
      const current = views.get(rows);
      if (!rows.isConnected || !current || current.first !== view.first || !rowsIntact(rows, current.rows)) { if (retry) askAgain(); return; }
      const restore = holdPlace(scroller);
      views.set(rows, { ...current, first: windowAnchor(current.ids, stepFrom(current)) });
      delete rows.dataset.key;
      host.redraw(id, rows, scroller);
      restore();
    }, host.report, askAgain);
  }

  // A tile's folds fill their bodies as the transcript's do, focused or not; any other way one opens (a script) too.
  document.addEventListener('click', event => { const tool = (event.target as Element).closest?.('.thread-mirror-rows details[data-tool-key] > summary')?.parentElement; if (tool) host.fillToolBody(tool as HTMLDetailsElement); }, true);
  document.addEventListener('toggle', event => { const tool = event.target as HTMLDetailsElement; if (tool.open && tool.matches?.('.thread-mirror-rows details[data-tool-key]')) host.fillToolBody(tool); }, true);

  return {
    draw, showMore,
    /** What the tile view holding `rows` has drawn. */
    of: (rows: HTMLElement): TileWindow<Turn> | undefined => views.get(rows),
    /** What `id`'s tile has drawn, for the pane opening it at the tile's place (main.ts openFromTile). */
    ofThread: (id: string): TileWindow<Turn> | undefined => {
      const rows = document.querySelector<HTMLElement>(`.thread-tile[data-tile="${CSS.escape(id)}"] .thread-mirror-rows`);
      return rows ? views.get(rows) : undefined;
    },
  };
}
