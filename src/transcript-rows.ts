/* A long thread is drawn from its newest turns, and redrawn by touching only the turns that changed.
 * Parsing and laying out every turn is what makes a thread slow to open: a tail within TAIL_TURNS and
 * OPEN_BUDGET usually fills the window, older turns join when it does not or as the reader nears the top,
 * or all at once for a find that has a query.
 *
 * A window is anchored on a message id, never a turn key or a position: ids are unique where turn keys can
 * repeat, and a message stays findable when an older page joins the turn it is in and changes that turn's key. */

/** How many of the newest turns a thread opens with, and how many more each step up adds. */
export const TAIL_TURNS = 24;
export const MORE_TURNS = 24;
/** The most weight (turnWeight: messages, plus long text) a thread opens with: an agent's turn holds several messages and a
 *  reply can run to tens of kilobytes, so a turn count alone would not bound it. Kept small so an open parses and lays out
 *  little on a slow machine: `fill` adds a step after the paint when the window does not overflow, and older turns join
 *  as the reader nears the top. */
export const OPEN_BUDGET = 20;
/** The most weight one step up takes on: few enough that a step costs about one frame's budget on a slow machine. */
export const ROW_BUDGET = 40;
/** Drawn text this long weighs as much as one more message: formatting and laying out a 30 KB reply costs what about
 *  fifteen short messages do. A tool's record is not counted: its body draws only when opened. */
export const WEIGHT_CHARS = 2000;
/** A thread always opens with this many turns, so a wake taking the last one into its live card leaves the anchor listed. */
export const MIN_TAIL_TURNS = 2;
/** Older turns join this far (px) before the reader reaches the top, so the scroll rarely meets the edge. */
export const ROWS_MARGIN = 1600;
/** Older turns join (and an older page is fetched) this many viewport heights before the reader reaches the top: a
 *  fast upward scroll on a tall window covers ROWS_MARGIN in a few frames, so the margin grows with the viewport. */
export const PREFETCH_VIEWPORTS = 3;
/** How far (px) above the reader older turns start joining: ROWS_MARGIN, or PREFETCH_VIEWPORTS viewports when taller. */
export function olderMargin(clientHeight: number): number {
  return Math.max(ROWS_MARGIN, Number.isFinite(clientHeight) && clientHeight > 0 ? clientHeight * PREFETCH_VIEWPORTS : 0);
}
/** Fewer loaded-but-undrawn turns than this left above the window: the next older page is fetched in the background,
 *  so a step up never waits on get_messages. */
export const PREFETCH_TURNS = MORE_TURNS * 2;
/** What one slice of a reader's step up may cost: a step drawn in one go (parse, format, lay out, measure the replies)
 *  ran to 50–80 ms and showed as a hitch mid-scroll, so it lands a slice per frame, each sized to fit this. */
export const STEP_SLICE_MS = 6;
/** The lightest slice: a slice also pays a fixed cost (the reader's place read at the final layout), so slices this
 *  small would spend more frames than they save. */
export const MIN_SLICE_WEIGHT = 4;
/** The cost (ms per unit of turnWeight) a slice is sized by before any has been measured. */
export const SLICE_MS_PER_WEIGHT = 0.4;

/** How much turnWeight the next slice may take: what STEP_SLICE_MS buys at the measured cost, within the step's budget. */
export function sliceWeight(msPerWeight: number, budget = ROW_BUDGET): number {
  const affordable = msPerWeight > 0 && Number.isFinite(msPerWeight) ? Math.floor(STEP_SLICE_MS / msPerWeight) : budget;
  return Math.max(Math.min(MIN_SLICE_WEIGHT, budget), Math.min(budget, affordable));
}
/** The cost estimate after a slice of `weight` took `ms`: a running mean that follows a machine getting busier or idler. */
export function learnSliceCost(previous: number, ms: number, weight: number): number {
  const sample = ms / Math.max(1, weight);
  return Number.isFinite(sample) && sample >= 0 ? (previous + sample) / 2 : previous;
}
/** A window this much taller than its viewport is full: shorter, and older turns join until it can scroll. */
export const FILL_MARGIN = 240;
/** A trim leaves at least this much more than ROWS_MARGIN above the reader, so the next scroll does not draw it all back. */
export const TRIM_SLACK = 400;
/** A trim is not worth a layout for fewer turns than this, unless they hold MIN_TRIM_MESSAGES. */
export const MIN_TRIM_TURNS = 4;
/** Messages that make a trim worth it however short their rows are: a folded agent turn is a line tall but thousands of nodes. */
export const MIN_TRIM_MESSAGES = ROW_BUDGET;

/** A turn as the window sees it: the ids of its messages (its key if it lists none), never empty, and what drawing it
 *  weighs (turnWeight). */
export type TurnIds = readonly string[] & { readonly weight?: number };
/** What a turn costs to draw, in messages: its message count, plus one per WEIGHT_CHARS of drawn text. */
export const turnWeight = (ids: TurnIds): number => ids.weight ?? ids.length;
/** A drawn turn: the markup it came from and the transcript children it became. */
export type DrawnRow = { html: string; nodes: ChildNode[] };

type TurnMessage = { id: number; role?: string; content?: string };
type TurnMessages = {
  key: string;
  handoff?: TurnMessage; user?: TurnMessage; coordination?: TurnMessage; final?: TurnMessage;
  activity: readonly TurnMessage[]; errors: readonly TurnMessage[]; notes: readonly TurnMessage[];
};

export function turnIds(turn: TurnMessages): string[] & { weight: number } {
  const messages = [turn.handoff, turn.user, turn.coordination, ...turn.activity, turn.final, ...turn.errors, ...turn.notes].filter((message): message is TurnMessage => Boolean(message));
  const ids = messages.map(message => String(message.id));
  const chars = messages.reduce((total, message) => message.role === 'tool' ? total : total + (message.content?.length ?? 0), 0);
  // Not enumerable: the list still reads (and compares) as its ids.
  return Object.defineProperty(ids.length ? ids : [turn.key], 'weight', { value: Math.max(1, ids.length) + Math.floor(chars / WEIGHT_CHARS) }) as string[] & { weight: number };
}

/** The oldest index whose turns up to `until` stay within `turns` turns and `budget` weight; always at least one turn. */
function stepStart(list: readonly TurnIds[], until: number, turns: number, budget: number): number {
  let from = until, used = 0;
  while (from > 0 && until - from < turns) {
    used += turnWeight(list[from - 1]);
    if (used > budget && from < until) break;
    from--;
  }
  return from;
}

/** The index of the first turn to draw. `first` is the anchor of the oldest drawn turn: null means every turn is
 *  drawn, undefined a thread being opened, and an anchor no longer listed draws everything rather than hide what was shown. */
export function windowStart(list: readonly TurnIds[], first: string | null | undefined, tail = TAIL_TURNS, budget = OPEN_BUDGET): number {
  if (first === undefined) return Math.min(stepStart(list, list.length, tail, budget), Math.max(0, list.length - MIN_TAIL_TURNS));
  if (first === null) return 0;
  return Math.max(0, list.findIndex(ids => ids.includes(first)));
}

/** The index to draw from after one more step above `from`, or 0 once that reaches the start of the thread. */
export function widerWindow(list: readonly TurnIds[], from: number, more = MORE_TURNS, budget = ROW_BUDGET): number {
  return stepStart(list, from, more, budget);
}

/** The anchor for a window starting at `from`: null when that is the whole thread. */
export function windowAnchor(list: readonly TurnIds[], from: number): string | null {
  return from > 0 ? list[from][0] : null;
}

/** Whether a window `content` px tall leaves a `viewport` px scroller short of content. A hidden scroller measures 0 and never is. */
export function windowShort(content: number, viewport: number): boolean {
  return viewport > 0 && content < viewport + FILL_MARGIN;
}

/** Where `drawn`, the turns on screen, sit in `list` once an older page has joined: the index of its first turn,
 *  which may have gained messages at its head. Undefined if any other turn changed, so the caller draws afresh. */
export function joinIndex(drawn: readonly TurnIds[], list: readonly TurnIds[]): number | undefined {
  if (!drawn.length) return undefined;
  const at = list.length - drawn.length;
  if (at < 0 || !drawn[0].every(id => list[at].includes(id))) return undefined;
  return drawn.slice(1).every((ids, index) => ids.length === list[at + 1 + index].length && ids.every((id, position) => id === list[at + 1 + index][position])) ? at : undefined;
}

/** How many leading rows a return to the bottom can drop: as far as `limit`, less any row that would leave the
 *  reader within reach of the top. `rowTops[i]` is row i's distance below the first row, `scrollTop` the reader's,
 *  `weights[i]` the messages row i holds. Rows heavy in messages but short in pixels (folded agent turns) go by weight:
 *  as many as leave the window able to scroll, since keeping them costs far more than one step drawing them back. */
export function trimCount(rowTops: readonly number[], limit: number, scrollTop: number, weights: readonly number[] = rowTops.map(() => 1), margin = ROWS_MARGIN): number {
  const cap = Math.min(limit, rowTops.length - 1);
  const weight = (cut: number): number => weights.slice(0, cut).reduce((total, value) => total + value, 0);
  let cut = cap;
  while (cut > 0 && scrollTop - rowTops[cut] <= margin + TRIM_SLACK) cut--;
  if (cut >= MIN_TRIM_TURNS || (cut > 0 && weight(cut) >= MIN_TRIM_MESSAGES)) return cut;
  let heavy = cap;
  while (heavy > 0 && scrollTop - rowTops[heavy] < FILL_MARGIN) heavy--;
  return heavy > 0 && weight(heavy) >= MIN_TRIM_MESSAGES ? heavy : 0;
}

/** How many entries two lists share at their start and, not overlapping that, at their end. */
export function sharedEnds(before: readonly string[], after: readonly string[]): { start: number; end: number } {
  const limit = Math.min(before.length, after.length);
  let start = 0;
  while (start < limit && before[start] === after[start]) start++;
  let end = 0;
  while (end < limit - start && before[before.length - 1 - end] === after[after.length - 1 - end]) end++;
  return { start, end };
}

/** Finds, in one pass per turn, the first saved view matching a turn's key or any of its tools. */
export function viewIndex<View extends { key: string; toolKeys: string[] }>(views: readonly View[]): (key: string | undefined, toolKeys: Iterable<string | undefined>) => View | undefined {
  const byKey = new Map<string, number>(), byTool = new Map<string, number>();
  views.forEach((view, index) => {
    if (!byKey.has(view.key)) byKey.set(view.key, index);
    for (const tool of view.toolKeys) if (!byTool.has(tool)) byTool.set(tool, index);
  });
  return (key, toolKeys) => {
    let found = key === undefined ? undefined : byKey.get(key);
    for (const tool of toolKeys) {
      const at = tool === undefined ? undefined : byTool.get(tool);
      if (at !== undefined && (found === undefined || at < found)) found = at;
    }
    return found === undefined ? undefined : views[found];
  };
}

/** Whether rows drawn earlier are all still where they were (a placeholder or welcome page replaces them).
 *  No rows at all is not intact: nothing was windowed yet, so the next draw opens the thread afresh. */
export function rowsIntact(host: Node, rows: readonly DrawnRow[]): boolean {
  return rows.length > 0 && rows.every(row => row.nodes.every(node => node.parentNode === host));
}

/** The same rows after `swaps` put older nodes back in place of freshly drawn ones (a reader's open account note). */
export function swapRowNodes(rows: readonly DrawnRow[], swaps: ReadonlyMap<ChildNode, ChildNode>): DrawnRow[] {
  if (!swaps.size) return [...rows];
  return rows.map(row => row.nodes.some(node => swaps.has(node)) ? { ...row, nodes: row.nodes.map(node => swaps.get(node) ?? node) } : row);
}

export function parseRow(html: string): DrawnRow {
  const template = document.createElement('template');
  template.innerHTML = html;
  return { html, nodes: [...template.content.childNodes] };
}

/** Makes `host` show `next` then `trailing`, keeping the nodes of turns whose markup did not change at either
 *  end, so their Markdown, open folds, focus and measured sizes stay. `added` is what was newly drawn, trailing included. */
export function drawRows(host: HTMLElement, drawn: readonly DrawnRow[], next: readonly string[], trailing: string): { rows: DrawnRow[]; added: ChildNode[] } {
  const usable = rowsIntact(host, drawn) ? drawn : [];
  const { start, end } = sharedEnds(usable.map(row => row.html), next);
  const head = usable.slice(0, start), tail = usable.slice(usable.length - end);
  const kept = new Set([...head, ...tail].flatMap(row => row.nodes));
  if (kept.size) { for (const node of [...host.childNodes]) if (!kept.has(node)) node.remove(); }
  else host.replaceChildren();
  const fresh = next.slice(start, next.length - end).map(parseRow);
  const added = fresh.flatMap(row => row.nodes);
  const firstKept = tail.flatMap(row => row.nodes)[0] ?? null;
  const inserted = document.createDocumentFragment();
  inserted.append(...added);
  host.insertBefore(inserted, firstKept);
  const after = parseRow(trailing).nodes;
  host.append(...after);
  return { rows: [...head, ...fresh, ...tail], added: [...added, ...after] };
}

/** A cache of rendered turn markup, keyed by each turn's first message. An entry holds while every one of `parts` (the
 *  turn's own messages and fields) is identical and `env` (everything else the markup reads, as one string) is equal.
 *  RULE: any new input to turnHtml must go into the parts or the env, or a redraw serves a stale row
 *  (tests/transcript-markup.test.mjs fails when turnHtml's code changes, to make that check).
 *  One entry per turn, whatever its env (a changed env replaces it), held weakly by the turn's first message, so the HTML
 *  goes with its messages. On top of that the cache is bounded by the total size of its HTML across every thread
 *  (MARKUP_CHARS, least recently used first out), and a memory release drops the entries of threads neither on screen
 *  nor left last (shedMarkup): their messages may stay alive in a page cache, and with them every row's HTML. Dropping an
 *  entry only costs a render on that turn's next draw. */
export function markupCache<Head extends object>(sessionOf: (env: string) => string = envSession) {
  /** What the size bound tracks per entry: a weak handle on the head (never pinning the turn's messages), not the HTML. */
  type Slot = { head: WeakRef<Head>; chars: number; session: string };
  type Entry = { parts: readonly unknown[]; env: string; html: string; slot: Slot };
  const kept = new WeakMap<Head, Entry>();
  /** Every live entry's slot, least recently used first. */
  const order = new Set<Slot>();
  let chars = 0, lastEnv = '', lastSession = '';
  const forget = (slot: Slot): void => {
    if (!order.delete(slot)) return;
    chars -= slot.chars;
    const head = slot.head.deref();
    if (head && kept.get(head)?.slot === slot) kept.delete(head);
  };
  const fit = (): void => {
    if (chars <= MARKUP_CHARS) return;
    // Slots whose head was collected hold no HTML any more: they go first, then the least recently used.
    for (const slot of order) if (!slot.head.deref()) forget(slot);
    for (const slot of order) { if (chars <= MARKUP_CHARS) break; forget(slot); }
  };
  markupSheds.add(keep => { for (const slot of order) if (!keep.has(slot.session) || !slot.head.deref()) forget(slot); });
  return (head: Head, parts: readonly unknown[], env: string, render: () => string): string => {
    const entry = kept.get(head);
    if (entry && entry.env === env && entry.parts.length === parts.length && entry.parts.every((part, index) => part === parts[index])) {
      order.delete(entry.slot);
      order.add(entry.slot);
      return entry.html;
    }
    if (entry) forget(entry.slot);
    const html = render();
    // A turn bigger than the whole bound is drawn, not kept: keeping it would empty the cache for one entry.
    if (html.length > MARKUP_CHARS) return html;
    if (env !== lastEnv) { lastEnv = env; lastSession = sessionOf(env); }
    const slot: Slot = { head: new WeakRef(head), chars: html.length, session: lastSession };
    kept.set(head, { parts, env, html, slot });
    order.add(slot);
    chars += slot.chars;
    fit();
    return html;
  };
}

/** The most HTML (UTF-16 code units, so at most twice this in bytes) a markup cache keeps across all threads: about the
 *  open window of a heavy thread. */
export const MARKUP_CHARS = 512 * 1024;
/** Every markup cache's shed, by the threads whose entries it keeps. */
const markupSheds = new Set<(keep: ReadonlySet<string>) => void>();
/** The thread an env names: main.ts markupEnv is a JSON array led by the thread id. Anything else names no thread, so a shed drops it. */
function envSession(env: string): string {
  try {
    const parsed: unknown = JSON.parse(env);
    return Array.isArray(parsed) && typeof parsed[0] === 'string' ? parsed[0] : '';
  } catch {
    return '';
  }
}
/** Before a memory release: every markup cache drops the entries of threads not in `keep` (those on screen and the one
 *  left last, which a switch straight back redraws from its markup). */
export function shedMarkup(keep: ReadonlySet<string>): void {
  for (const shed of markupSheds) shed(keep);
}

/** The fields of `details` (fetched for a record that was `asked` when the request went out) that `current` has not
 *  changed since, compared by value, less `held`: what changed here meanwhile (a rename, a model picked, a run
 *  starting) is newer than the fetch. Without `asked` (the record was not known then) every field but `held` applies. */
export function untouchedFields<T extends object>(details: T, current: T, asked: T | undefined, held: readonly string[]): Partial<T> {
  const same = (key: string): boolean => !asked || JSON.stringify(current[key as keyof T]) === JSON.stringify(asked[key as keyof T]);
  return Object.fromEntries(Object.entries(details).filter(([key]) => !held.includes(key) && same(key))) as Partial<T>;
}
