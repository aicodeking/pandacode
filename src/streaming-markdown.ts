import { CODE_SCROLL_ATTRIBUTES, isCodeScrollObserved, isImeKey, markdownCache, markdownHtml, markdownNodes, setCodeScrollStreaming, syncCodeScrollIn, unobserveCodeScrollIn } from './dom.ts';
import { captureFileLinkContext, decorateFileLinks, retainFileLink } from './file-links.ts';
import { hasFollowOwner, isFollowingTranscript, preserveTranscriptPosition, restoreScrollTop } from './transcript-scroll.ts';
import { afterTypingQuiet, cancelStreamWork, scheduleStreamWork, streamPaintGuard, typingRecently, typingSessionWait } from './stream-priority.ts';

// `source` is the settled prefix already painted as `nodes` leading children of the target (its HTML
// in `settledHtml`, one part per paint). `blocks` is the cursor through the scanner's block boundaries.
// While that cursor catches up, `tailAt` is the start of the readable open tail beyond the backlog.
type Paint = {
  target: HTMLElement; value: string; rendered: string; pending: boolean; cancelPaint?: () => void; formatted: boolean;
  source: string; settledHtml: string[]; nodes: number; blocks: number; backlog: boolean; tailAt: number; scan?: BlockScan;
  trustedAppend: boolean; code?: CodeTail; table?: TableTail; cost: number; deferred?: string; context?: object;
  scroll?: HTMLElement; card?: HTMLElement; lifecycle?: MutationObserver; head?: StreamHead; finished: boolean; disposed: boolean;
  headTimer?: ReturnType<typeof setTimeout>;
  codeScrollAt: number; codeScrollTimer?: ReturnType<typeof setTimeout>; streamCodeTargets: Set<Element>;
};
type StreamHead = { spacer: HTMLElement; fragment: DocumentFragment; listeners: AbortController; resize: ResizeObserver; width: number };
// An open code fence that is the whole tail (`at`, opened by the `opener` line): the code of its
// complete lines up to `end` in `source` sits in `settled` and is never parsed
// again; `open` holds the code of the line still streaming.
type CodeTail = { at: number; opener: string; end: number; source: string; pre?: Element; settled: Text; open: Text };
// `end` is the end of the complete rows inside the verified scanned prefix.
type TableTail = { at: number; header: string; end: number; tbody: HTMLTableSectionElement; openRow?: HTMLTableRowElement };
const paints = new WeakMap<HTMLElement, Paint>();
/** Window events between the page and the idle memory release (src-tauri/src/memory_release.rs, reported by
 *  transcript-view.ts): VISIBLE_PAINT says streaming text painted in the document; MEMORY_SHED asks each module to drop
 *  what it keeps for threads that are not on screen, just before WebKit releases memory. */
export const VISIBLE_PAINT = 'pandacode:visible-paint', MEMORY_SHED = 'pandacode:memory-shed';
/** At most one VISIBLE_PAINT per this long: the release only needs to know painting is still going on. */
const PAINT_SIGNAL_MS = 500;
let paintSignalAt = -Infinity;
/** Every stream's paint state, weakly: a shed walks them for replies out of the document. */
const streams = new Set<WeakRef<Paint>>();
/** Past this many entries the set is swept of states already collected. */
const STREAMS_SWEEP = 256;
// A hidden or occluded window gets no animation frames; text still paints after this long.
const FRAME_FALLBACK_MS = 100;
// A paint slower than this (a tail that is one giant block) waits as long again before the next one.
const SLOW_PAINT_MS = 8, MAX_WAIT_MS = 250;
const BLOCKS_PER_FRAME = 3, LIVE_KEEP_BLOCKS = 10, LIVE_HEAD_HEIGHT = 2400;
const TYPING_BLOCKS_PER_FRAME = 1;
const PLAIN_PREVIEW_LIMIT = 4096;
// Overflow checks on a streaming code block are throttled so code deltas never force per-frame layout reads.
const CODE_SCROLL_THROTTLE_MS = 250;
// The open tail of a link: `[label` or `[label](url…` (an image's `![…` is held until it closes).
const OPEN_LINK = /(!?)\[([^\][\n]*)(?:\]\([^)\s]*)?$/;
const FENCE = /^ {0,3}(```|~~~)/gm;
// Stands in for the URL still streaming; paint() swaps the anchor for an underlined, unclickable span.
const OPEN_HREF = '#pandacode-open-link';

/** What to show of a still-streaming value without ever holding text back: an open link shows as its
 * (underlined) label, an open code span as code. Inside an open fence the value is already code. */
export function settledMarkdown(value: string): string {
  if ((value.match(FENCE)?.length ?? 0) % 2) return value;
  const paragraph = value.slice(value.lastIndexOf('\n\n') + 1);
  const ticks = paragraph.match(/`+/g) ?? [];
  // ponytail: pairs backtick runs by count, not length; a ``span with ` inside`` may close a frame late.
  if (ticks.length % 2) return value + ticks[ticks.length - 1];
  return value.replace(OPEN_LINK, (match, image: string, label: string) =>
    image ? '' : !match.includes('](') && /^\s*x?\s*$/i.test(label) ? match : `[${label}](${OPEN_HREF})`);
}

// Syntax whose meaning reaches across blank lines: reference definitions and footnotes apply to the
// whole document, <details> is matched by the renderer across paragraphs, and these raw HTML blocks
// run past blank lines. These checks skip known fence bodies, where the syntax is just code.
const WHOLE_DOCUMENT = /^[ \t]*\[[^\n]*\]:|<details(?: open)?>|^ {0,3}<(?:!--|\?|![a-z]|!\[CDATA\[|(?:pre|script|style|textarea)[ \t/>\n])/i;
const OPEN_REFERENCE = /^[ \t]*\[(?:[^\\\]]|\\.)*\\?$/;
// A line that may still belong to the block above a blank line: indented (list item or code
// continuation) or a list item (a loose list goes on).
const CONTINUES = /^(?:[ \t]|[-*+](?:[ \t]|$)|\d{1,9}[.)](?:[ \t]|$))/;
const CONTAINER_PREFIX = /^(?:[ \t]*(?:>|(?:[-*+]|\d{1,9}[.)])(?=[ \t]|$)))+/;
const FENCE_RUN = /^[ \t]*(?:```|~~~)/;
const BLANK = /^[ \t]*$/;
const FENCE_OPEN = /^ {0,3}(`{3,}(?!.*`)|~{3,})/;
// Outside HTML and tables, a fence at the margin starts a new block even without a blank line above.
const MARGIN_FENCE = /^(?:`{3,}(?!.*`)|~{3,})/;
// An autolink has `:` or `@` after its initial name, where an HTML tag needs a delimiter.
const HTML_START = /^ {0,3}<\/?[a-zA-Z][a-zA-Z0-9-]*(?:[ \t/>]|$)/;
const NON_TABLE_HEADER = /^ {0,3}(?:#{1,6}(?:[ \t]|$)|(?:(?:\*[ \t]*){3,}|(?:-[ \t]*){3,}|(?:_[ \t]*){3,})$)/;
const INDENTED_CODE = /^(?: {0,3}\t| {4})/;
const SETEXT_EQUALS = /^ {0,3}=+[ \t]*$/;
// md4c requires a pipe in the delimiter row but accepts a paragraph header with zero pipes or a different column count.
const TABLE_DELIMITER = /^[ \t]*(?:\|[ \t\v\f]*)?:?-+:?[ \t\v\f]*(?:\|[ \t\v\f]*:?-+:?[ \t\v\f]*)*(?:\|[ \t\v\f]*)?$/;

/** `readLen` ends at a line start, and `read` supplies the prefix for callers that need to verify it. `container`
 * remembers a possible list/quote until a clear boundary. `whole`
 * disables splitting once a fence or other syntax needs the full parser's context. */
export type BlockScan = {
  readonly read: string; readonly readLen: number; readonly fence: string; readonly fenceAt: number; readonly blank: boolean;
  readonly inHtml: boolean; readonly tableHeader: boolean; readonly inTable: boolean; readonly tableAt: number;
  readonly container: boolean; readonly whole: boolean;
  readonly offsets: readonly number[]; readonly _buf: number[]; readonly count: number;
};
const UNREAD: BlockScan = { read: '', readLen: 0, fence: '', fenceAt: 0, blank: false, inHtml: false, tableHeader: false, inTable: false, tableAt: -1, container: false, whole: false, offsets: [], _buf: [], count: 0 };

function ambiguousFence(line: string, body: string, container: boolean, held: boolean): boolean {
  // A fence on a list/quote marker or continuation may stop when the container does, even on a
  // line that looks like a top-level opener. Four spaces or a tab can also make it indented code.
  return FENCE_RUN.test(body) && (body !== line || held || (container && /^[ \t]/.test(line)) || INDENTED_CODE.test(line));
}

/** blockBoundaries, carried on from an earlier scan of a prefix of `markdown` (else from the start),
 * so a stream reads each line once. */
export function scanBlocks(markdown: string, from: BlockScan = UNREAD): BlockScan {
  return scanFrom(markdown, markdown.startsWith(from.read) ? from : UNREAD);
}

/** The caller has established that the first `start.readLen` code units are unchanged. */
function scanFrom(markdown: string, start: BlockScan): BlockScan {
  if (start.whole || markdown.length === start.readLen) return start;
  const whole = (): BlockScan => ({ ...UNREAD, read: markdown, readLen: markdown.length, whole: true });
  // md4c reads bare CR as a line break too. A trailing CR can still become CRLF in the next chunk.
  // The WASM string interface terminates at NUL, so parsing a suffix past it would add text.
  if (/\0|\r[^\n]/.test(markdown.slice(start.readLen))) return whole();
  const added: number[] = [];
  let { fence, fenceAt, blank, inHtml, tableHeader, inTable, tableAt, container } = start, at = start.readLen;
  for (let end = markdown.indexOf('\n', at); end >= 0; at = end + 1, end = markdown.indexOf('\n', at)) {
    const line = markdown.slice(at, markdown[end - 1] === '\r' ? end - 1 : end);
    if (fence) {
      const close = line.match(FENCE_OPEN);
      if (close && close[1][0] === fence[0] && close[1].length >= fence.length && !/[^ \t]/.test(line.slice(close[0].length))) fence = '';
    } else if (BLANK.test(line)) {
      blank = at > 0;
      inHtml = tableHeader = inTable = false;
      tableAt = -1;
    } else {
      const body = line.replace(CONTAINER_PREFIX, '');
      // A completed line can terminate an HTML tag name. The unfinished tail could still add `:`.
      if (WHOLE_DOCUMENT.test(body + '\n') || OPEN_REFERENCE.test(body) || ambiguousFence(line, body, container, inHtml || inTable)) return whole();
      if (blank ? !CONTINUES.test(line) : at > 0 && MARGIN_FENCE.test(line)) {
        added.push(at);
        container = false;
      }
      blank = false;
      fence = line.match(FENCE_OPEN)?.[1] ?? '';
      if (fence) {
        fenceAt = at;
        tableHeader = false;
      } else {
        container ||= body !== line;
        inHtml ||= HTML_START.test(line);
        inTable ||= tableHeader && body.includes('|') && TABLE_DELIMITER.test(body);
        const paragraphLine = tableHeader ? !SETEXT_EQUALS.test(line) : !INDENTED_CODE.test(line);
        tableHeader = !inHtml && !inTable && body === line && paragraphLine && !NON_TABLE_HEADER.test(line);
        if (!inTable) tableAt = tableHeader ? at : -1;
      }
    }
  }
  // The line still streaming counts too once it is outside a fence (a reply may end without a newline).
  if (!fence) {
    const line = markdown.slice(at), body = line.replace(CONTAINER_PREFIX, '');
    if (WHOLE_DOCUMENT.test(body) || ambiguousFence(line, body, container, inHtml || inTable)) return whole();
  }
  if (at === start.readLen) return start;
  let _buf = start === UNREAD ? added : start._buf;
  if (start !== UNREAD && added.length) {
    // The latest scan can append in place. A branch must leave the offsets of later snapshots intact.
    if (start === UNREAD || start.count < _buf.length) _buf = _buf.slice(0, start.count);
    for (const offset of added) _buf.push(offset);
  }
  return {
    get read() { return markdown.slice(0, at); },
    readLen: at, fence, fenceAt, blank, inHtml, tableHeader, inTable, tableAt, container, whole: false,
    _buf, count: start.count + added.length,
    get offsets() { return this._buf.slice(0, this.count); },
  };
}

/** Offsets where a settled top-level block ends and the next begins: after a blank line outside
 * any open fence, before a complete line that cannot continue the block above. Rendering the parts
 * separately and joining the HTML equals rendering the whole, so a stream re-parses only the part
 * after the last offset. Offsets never move as text is appended (unless syntax that spans the whole
 * document arrives, which returns none). */
export function blockBoundaries(markdown: string, scan = scanBlocks(markdown)): readonly number[] {
  return scan.whole ? [] : scan.offsets;
}

function hasBoundary(scan: BlockScan, at: number): boolean {
  const index = scan._buf.indexOf(at);
  return index >= 0 && index < scan.count;
}

/** Keep finished blocks and text nodes in place as the open Markdown block grows; children before
 * `from` are left alone. Exported for tests. */
export function reconcile(parent: Node, children: Node[], from = 0): void {
  children.forEach((child, index) => {
    const old = parent.childNodes[from + index];
    if (!old) { parent.appendChild(child); return; }
    if (old.nodeType !== child.nodeType || old.nodeName !== child.nodeName) {
      if (old instanceof Element) unobserveCodeScrollIn(old);
      parent.replaceChild(child, old);
      return;
    }
    // A finished block or row is left alone: no records, no walk through its attributes.
    if (old.isEqualNode(child)) return;
    if (old instanceof Text && child instanceof Text) {
      if (child.data.startsWith(old.data)) { if (child.data.length > old.length) old.appendData(child.data.slice(old.length)); }
      else if (old.data !== child.data) old.data = child.data;
    } else if (old instanceof Element && child instanceof Element) {
      retainFileLink(old, child);
      for (const { name, value } of [...old.attributes]) {
        if (old.nodeName === 'PRE' && CODE_SCROLL_ATTRIBUTES[name] === value) continue;
        if (!child.hasAttribute(name)) old.removeAttribute(name);
      }
      for (const attribute of [...child.attributes]) if (old.getAttribute(attribute.name) !== attribute.value) old.setAttribute(attribute.name, attribute.value);
      reconcile(old, [...child.childNodes]);
    } else if (old.nodeValue !== child.nodeValue) old.nodeValue = child.nodeValue;
  });
  while (parent.childNodes.length > from + children.length) {
    const removed = parent.lastChild!;
    if (removed instanceof Element) unobserveCodeScrollIn(removed);
    removed.remove();
  }
}

// An outgoing thread can stay connected briefly while its replacement loads.
function canPaint(state: Paint): boolean { return !state.disposed && state.target.isConnected && !state.scroll?.inert; }

function clearHead(state: Paint): StreamHead | undefined {
  const head = state.head;
  if (!head) return;
  state.head = undefined;
  head.listeners.abort();
  head.resize.disconnect();
  return head;
}

/** Restore existing nodes, including local link bindings and any state in interactive blocks. */
export function revealStreamMarkdown(target: HTMLElement): void {
  const state = paints.get(target);
  if (!state?.head || !canPaint(state)) return;
  const { spacer, fragment } = clearHead(state)!;
  const restore = state.scroll ? preserveTranscriptPosition(state.scroll, target) : undefined;
  // A file may have resolved while its block was absent from the live reply.
  decorateFileLinks(fragment, target);
  state.nodes += fragment.childNodes.length - 1;
  spacer.replaceWith(fragment);
  syncCodeScrollIn(target, true);
  restore?.();
}

function selected(target: HTMLElement): boolean {
  const selection = document.getSelection();
  if (selection?.isCollapsed !== false) return false;
  for (let i = 0; i < selection.rangeCount; i++) if (selection.getRangeAt(i).intersectsNode(target)) return true;
  return false;
}

function watchHead(state: Paint, scroll: HTMLElement, width: number): StreamHead {
  const { target } = state;
  const spacer = document.createElement('div');
  spacer.className = 'stream-head-spacer';
  spacer.setAttribute('aria-hidden', 'true');
  const reveal = (): void => revealStreamMarkdown(target);
  const listeners = new AbortController(), signal = listeners.signal;
  scroll.addEventListener('scroll', () => {
    const viewport = scroll.getBoundingClientRect();
    if (spacer.getBoundingClientRect().bottom >= viewport.top - viewport.height / 2) reveal();
  }, { passive: true, signal });
  target.addEventListener('pointerdown', reveal, { capture: true, signal });
  target.addEventListener('focusin', reveal, { signal });
  document.addEventListener('selectionchange', () => { if (selected(target)) reveal(); }, { signal });
  const pane = target.closest('.conversation-pane');
  const findInput = (event: Event): boolean =>
    event.target instanceof Element && Boolean(pane?.contains(event.target)) && event.target.matches('.thread-find input');
  for (const type of ['input', 'find-refresh']) {
    document.addEventListener(type, event => { if (findInput(event)) reveal(); }, { capture: true, signal });
  }
  document.addEventListener('keydown', event => {
    if (!(event.metaKey || event.ctrlKey) || event.altKey || event.defaultPrevented || isImeKey(event)) return;
    const key = event.code;
    if (pane && (key === 'KeyF' || key === 'KeyG')) reveal();
    if (key === 'KeyA' && !(event.target instanceof HTMLElement && (event.target.matches('input, textarea') || event.target.isContentEditable))) reveal();
  }, { capture: true, signal });
  const resize = new ResizeObserver(() => {
    if (target.clientWidth !== state.head?.width) reveal();
  });
  const head = state.head = { spacer, fragment: document.createDocumentFragment(), listeners, resize, width };
  resize.observe(target);
  return head;
}

function scheduleStreamHeadCollapse(state: Paint): void {
  if (!state.card || state.finished || state.nodes < 2) return;
  const wait = typingSessionWait();
  if (wait) {
    state.headTimer ??= setTimeout(() => {
      state.headTimer = undefined;
      if (canPaint(state)) scheduleStreamHeadCollapse(state);
    }, wait);
    return;
  }
  clearTimeout(state.headTimer);
  state.headTimer = undefined;
  collapseStreamHead(state);
}

/** Replace only the offscreen settled prefix. The kept block's offset includes collapsed margins
 *  and is measured relative to the reply so both the scrollbar and the reading line stay put. */
function collapseStreamHead(state: Paint): void {
  const { scroll, target, card, head } = state;
  if (!scroll || !card || state.finished || state.nodes < 2 || selected(target) ||
    target.contains(document.activeElement) || card.closest('.conversation-pane')?.querySelector('.thread-find')) return;
  const owned = hasFollowOwner(scroll);
  if (owned && !isFollowingTranscript(scroll)) return;
  const savedTop = scroll.scrollTop;
  const gap = Math.max(0, scroll.scrollHeight - scroll.clientHeight - savedTop);
  if (!owned && gap > 2) return;
  const viewport = scroll.getBoundingClientRect(), rect = target.getBoundingClientRect();
  if (viewport.height <= 0 || rect.height <= viewport.height) return;

  const cutoff = viewport.top + gap - viewport.height * .75;
  let index = state.nodes, recent = 0;
  const start = head ? 1 : 0;
  const tail = target.childNodes[index];
  const tailTop = tail instanceof Element ? tail.getBoundingClientRect().top : rect.bottom;
  while (index > start) {
    const node = target.childNodes[--index];
    if (!(node instanceof Element)) continue;
    const top = node.getBoundingClientRect().top;
    recent++;
    if (top > cutoff || (recent <= LIVE_KEEP_BLOCKS && tailTop - top < LIVE_HEAD_HEIGHT)) continue;
    if (index === start) return;
    const { spacer, fragment } = head ?? watchHead(state, scroll, target.clientWidth);
    // Keep the scroll extent in place during measurement, including when the spacer already holds older blocks.
    const estimate = Math.max(1, top - rect.top);
    spacer.style.height = `${estimate}px`;
    if (!head) target.prepend(spacer);
    for (let i = start; i < index; i++) fragment.append(spacer.nextSibling!);
    state.nodes -= index - 1;
    unobserveCodeScrollIn(fragment);
    for (const pre of state.streamCodeTargets) if (!pre.isConnected) state.streamCodeTargets.delete(pre);
    const moved = node.getBoundingClientRect().top - target.getBoundingClientRect().top;
    spacer.style.height = `${Math.max(1, estimate + top - rect.top - moved)}px`;
    restoreScrollTop(scroll, savedTop);
    return;
  }
}

/** No pending callback may write to a retired reply, even if it was already awaiting the parser. */
export function disposeStreamMarkdown(target: HTMLElement): void {
  const state = paints.get(target);
  if (!state) return;
  paints.delete(target);
  state.disposed = true;
  state.cancelPaint?.();
  state.lifecycle?.disconnect();
  state.cancelPaint = state.lifecycle = undefined;
  clearTimeout(state.headTimer);
  clearTimeout(state.codeScrollTimer);
  clearHead(state);
  unobserveCodeScrollIn(target);
  for (const pre of state.streamCodeTargets) setCodeScrollStreaming(pre, false);
  state.streamCodeTargets.clear();
  state.scroll = state.card = undefined;
  state.context = state.scan = state.code = state.table = undefined;
  state.value = state.rendered = state.source = '';
  state.settledHtml = [];
}

function finishStream(state: Paint): void {
  if (state.finished) return;
  state.finished = true;
  clearTimeout(state.headTimer);
  state.headTimer = undefined;
  revealStreamMarkdown(state.target);
  // The final render uses the literal tail, including unfinished inline Markdown.
  state.rendered = '';
  schedule(state);
}

function observeStream(state: Paint, scroll: HTMLElement): void {
  const { target } = state;
  const card = state.card = target.closest<HTMLElement>('.turn-card.is-live') ?? undefined;
  // Observe removals along this reply's ancestor path, without subscribing to Markdown or transcript subtree writes.
  const lifecycle = state.lifecycle = new MutationObserver(() => {
    if (!canPaint(state)) disposeStreamMarkdown(target);
    else if (card?.hasAttribute('data-done')) finishStream(state);
    else state.finished = false;
  });
  for (let parent = target.parentNode; parent; parent = parent.parentNode) {
    if (parent === scroll) lifecycle.observe(parent, { childList: true, attributes: true, attributeFilter: ['inert'] });
    else if (parent === card) lifecycle.observe(parent, { childList: true, attributes: true, attributeFilter: ['data-done'] });
    else lifecycle.observe(parent, { childList: true });
  }
  if (card?.hasAttribute('data-done')) finishStream(state);
}

function flushStreamCode(state: Paint): void {
  if (state.codeScrollTimer !== undefined) { clearTimeout(state.codeScrollTimer); state.codeScrollTimer = undefined; }
  if (!state.streamCodeTargets.size) return;
  const visible = canPaint(state);
  const wait = visible ? typingSessionWait() : 0;
  if (wait > 0) { state.codeScrollTimer = setTimeout(() => flushStreamCode(state), wait); return; }
  state.codeScrollAt = performance.now();
  for (const pre of state.streamCodeTargets) {
    setCodeScrollStreaming(pre, false);
    if (visible && pre.isConnected) syncCodeScrollIn(pre); else unobserveCodeScrollIn(pre);
  }
  state.streamCodeTargets.clear();
}

function syncStreamCode(state: Paint, pre: Element): void {
  if (typingRecently()) { throttleStreamCode(state, pre); return; }
  state.streamCodeTargets.add(pre);
  flushStreamCode(state);
}

function throttleStreamCode(state: Paint, pre: Element): void {
  state.streamCodeTargets.add(pre);
  setCodeScrollStreaming(pre, true);
  if (state.codeScrollTimer !== undefined) return;
  const elapsed = performance.now() - state.codeScrollAt;
  if (elapsed >= CODE_SCROLL_THROTTLE_MS) {
    flushStreamCode(state);
    return;
  }
  state.codeScrollTimer = setTimeout(() => flushStreamCode(state), CODE_SCROLL_THROTTLE_MS - elapsed);
}

function codeBlocks(node: Element): Element[] {
  return node.localName === 'pre' ? [node] : [...node.querySelectorAll('pre')];
}

function signalPaint(): void {
  const now = performance.now();
  if (now - paintSignalAt < PAINT_SIGNAL_MS) return;
  paintSignalAt = now;
  window.dispatchEvent(new Event(VISIBLE_PAINT));
}

function sweepStreams(): void {
  for (const ref of streams) if (!ref.deref()) streams.delete(ref);
}

/** Drops the incremental-parse state (settled HTML, block scan, code and table tails) of replies out of the document:
 *  it duplicates their DOM as strings and exists only to paint the next delta cheaply. A reply drawn again parses
 *  whole once (finalHtml with no settled prefix; paint() reconciles from its first block), so nothing it shows changes.
 *  A paint in flight or waiting for its frame keeps its state. Returns how many were dropped. Exported for tests. */
export function shedDetachedStreams(): number {
  let shed = 0;
  for (const ref of streams) {
    const state = ref.deref();
    if (!state) { streams.delete(ref); continue; }
    if (state.target.isConnected || state.pending || state.cancelPaint || (!state.source && !state.scan && !state.settledHtml.length)) continue;
    restart(state);
    state.scan = undefined;
    shed++;
  }
  return shed;
}

if (typeof window !== 'undefined') window.addEventListener(MEMORY_SHED, () => { shedDetachedStreams(); });

function restart(state: Paint): void {
  revealStreamMarkdown(state.target);
  flushStreamCode(state);
  state.source = state.rendered = ''; state.settledHtml = []; state.nodes = 0; state.code = undefined; state.table = undefined;
  state.blocks = state.tailAt = 0; state.backlog = false;
  state.trustedAppend = false;
}

function parsed(html: string): HTMLTemplateElement {
  const template = document.createElement('template');
  template.innerHTML = html;
  return template;
}

// Only the nodes this paint adds (new settled blocks and the tail) are prepared. Only a `patched`
// tail (settledMarkdown closed an open link) can hold OPEN_HREF.
function prepare(nodes: ParentNode, target: HTMLElement, patched = false): void {
  if (patched) for (const open of nodes.querySelectorAll(`a[href="${OPEN_HREF}"]`)) {
    const label = document.createElement('span'); label.className = 'md-open-link'; label.append(...open.childNodes);
    open.replaceWith(label);
  }
  decorateFileLinks(nodes, target);
}

function needsPaint(state: Paint): boolean {
  return !state.pending && !state.cancelPaint && canPaint(state) &&
    (state.backlog || state.rendered !== state.value || (!state.value && Boolean(state.target.firstChild)));
}

// Debounce a costly open tail while letting a bounded backlog or typing-paced stream use the stream slots.
function paintDelay(state: Paint): number {
  return !state.backlog && !typingRecently() && state.cost > SLOW_PAINT_MS ? Math.min(state.cost, MAX_WAIT_MS) : 0;
}

function schedule(state: Paint, presenting = false): void {
  if (!needsPaint(state)) return;
  const delay = paintDelay(state);
  if (presenting) {
    const mayCommit = streamPaintGuard();
    if (mayCommit) {
      if (!state.value) { clearPaint(state); return; }
      if (!state.formatted) showPlain(state);
      // The presenter can start this block in its own frame. Backlog from finally needs a new slot.
      if (!delay) { void paint(state, mayCommit, TYPING_BLOCKS_PER_FRAME); return; }
    }
  }
  const run = (mayCommit = streamPaintGuard()): void => {
    state.cancelPaint?.();
    state.cancelPaint = undefined;
    if (!needsPaint(state)) return;
    if (!mayCommit?.()) { schedule(state); return; }
    if (state.value) void paint(state, mayCommit);
    else clearPaint(state);
  };
  if (delay > 0) {
    state.cancelPaint = afterTypingQuiet(run, delay);
    return;
  }
  if (state.backlog || typingRecently()) {
    scheduleStreamWork(state, run);
    state.cancelPaint = () => cancelStreamWork(state);
    return;
  }
  const runFrame = (): void => {
    if (!typingRecently()) { run(); return; }
    state.cancelPaint?.();
    state.cancelPaint = undefined;
    schedule(state);
  };
  const frame = requestAnimationFrame(runFrame), timer = setTimeout(runFrame, FRAME_FALLBACK_MS);
  state.cancelPaint = () => { cancelAnimationFrame(frame); clearTimeout(timer); };
}

const lineCount = (text: string): number => text.split('\n').length - 1;
// Where the code of a fence's first `lines` lines ends: each line inside a fence is one line of code.
function afterLines(code: string, lines: number): number {
  let at = 0;
  for (let line = 0; line < lines; line++) if (!(at = code.indexOf('\n', at) + 1)) return -1;
  return at;
}

// The code of a rendered fence that is the whole fragment (not a generative view), if it is one.
function fenceCode(parent: ParentNode, block = parent.firstChild): HTMLElement | undefined {
  const code = block?.nodeName === 'PANDACODE-CODE' ? block.firstChild?.firstChild : undefined;
  return code instanceof HTMLElement && code.nodeName === 'CODE' && !block!.nextSibling?.textContent?.trim() ? code : undefined;
}

/** After a paint that drew `value`'s tail as one open code fence: split its code into the complete
 * lines and the line still streaming, so later paints parse only the lines added since. */
function codeTail(state: Paint, value: string, tailAt: number): CodeTail | undefined {
  const code = fenceCode(state.target, state.target.childNodes[state.nodes]);
  const opened = value.indexOf('\n', tailAt) + 1, end = value.lastIndexOf('\n') + 1;
  if (!code || !opened) return undefined;
  const text = code.textContent ?? '', cut = afterLines(text, lineCount(value.slice(opened, end)));
  if (cut < 0) return undefined;
  const settled = new Text(text.slice(0, cut)), open = new Text(text.slice(cut));
  code.replaceChildren(settled, open);
  return { at: tailAt, opener: value.slice(tailAt, opened), end, source: value, pre: code.parentElement ?? undefined, settled, open };
}

/** Paints a tail that is still one open code fence from only the lines added since the last paint,
 * each rendered under the fence's own opening line (a fence's lines render independently, so the
 * joined code equals the whole render). False when the tail is no longer that fence. */
async function paintCode(state: Paint, value: string, tailAt: number, verifiedPrefix: boolean, mayCommit: () => boolean): Promise<boolean> {
  const code = state.code!, end = value.lastIndexOf('\n') + 1, added = value.slice(code.end);
  // The scan has already ruled out bare CR in completed lines. NUL may change the rendered code.
  if (code.at !== tailAt || !state.scan?.fence || state.scan.fenceAt !== tailAt || !code.settled.isConnected || (!verifiedPrefix && !value.startsWith(code.source.slice(0, code.end))) || added.includes('\0')) return false;
  const rendered = fenceCode((await markdownNodes(code.opener + added)).content);
  if (!canPaint(state) || state.finished || state.value !== value) return true;
  const text = rendered?.textContent ?? '', cut = rendered ? afterLines(text, lineCount(value.slice(code.end, end))) : -1;
  if (cut < 0) return false;
  if (!mayCommit()) return true;
  const restore = state.scroll ? preserveTranscriptPosition(state.scroll, state.target) : undefined;
  if (cut) code.settled.appendData(text.slice(0, cut));
  const open = text.slice(cut);
  if (open.startsWith(code.open.data)) { if (open.length > code.open.length) code.open.appendData(open.slice(code.open.length)); }
  else code.open.data = open;
  code.end = end; code.source = value; state.rendered = value;
  restore?.();
  scheduleStreamHeadCollapse(state);
  signalPaint();
  if (code.pre) throttleStreamCode(state, code.pre);
  return true;
}

/** A lone md4c table with body rows and the renderer's newline before and after each row. */
function tableBody(block: Node | undefined | null): HTMLTableSectionElement | undefined {
  if (!(block instanceof HTMLTableElement) || !block.tHead || block.children.length !== 2) return;
  const after = block.nextSibling;
  if (after && (!(after instanceof Text) || after.data.trim() || after.nextSibling)) return;
  const body = block.tBodies[0];
  if (body?.firstChild instanceof Text && body.firstChild.data === '\n' && body.lastChild instanceof Text && body.lastChild.data === '\n'
    && body.childNodes.length === 2 * body.rows.length + 1) return body;
}

function tableTail(state: Paint, value: string, at: number, end: number): TableTail | undefined {
  const tbody = tableBody(state.target.childNodes[state.nodes]);
  if (!tbody) return;
  const headerEnd = value.indexOf('\n', value.indexOf('\n', at) + 1) + 1;
  const hasOpen = end < value.length;
  if (tbody.rows.length !== lineCount(value.slice(headerEnd, end)) + Number(hasOpen)) return;
  return { at, header: value.slice(at, headerEnd), end, tbody, openRow: hasOpen ? tbody.rows[tbody.rows.length - 1] : undefined };
}

/** md4c renders each table body line independently. Reuse its header to parse a bounded table,
 * then insert only the new rows, keeping the last partial row separate until its newline arrives. */
async function paintTable(state: Paint, table: TableTail, value: string, end: number, mayCommit: () => boolean): Promise<boolean> {
  const line = value.slice(end), shown = settledMarkdown(line);
  const complete = value.slice(table.end, end);
  const count = lineCount(complete) + Number(Boolean(line));
  const rendered = count ? await markdownNodes(table.header + complete + shown) : undefined;
  if (!canPaint(state) || state.finished || state.value !== value || state.table !== table) return true;
  const body = tableBody(rendered?.content.firstChild);
  if (count && body?.rows.length !== count) return false;
  if (!count && table.openRow && table.tbody.childElementCount === 1) return false;
  const rows = body ? [...body.rows] : [];
  const open = line ? rows.pop() : undefined;
  const added = document.createDocumentFragment();
  for (const row of rows) {
    prepare(row, state.target);
    added.append(row, row.nextSibling!);
  }
  if (open) prepare(open, state.target, shown !== line);
  if (!mayCommit()) return true;
  const restore = state.scroll ? preserveTranscriptPosition(state.scroll, state.target) : undefined;
  table.tbody.insertBefore(added, table.openRow ?? null);
  if (open) {
    if (table.openRow) table.openRow.replaceWith(open);
    else table.tbody.append(open, open.nextSibling!);
  } else if (table.openRow) {
    table.openRow.nextSibling?.remove();
    table.openRow.remove();
  }
  table.end = end; table.openRow = open; state.rendered = value;
  restore?.();
  scheduleStreamHeadCollapse(state);
  signalPaint();
  return true;
}

/** The finished reply's HTML: the settled blocks' HTML plus one render of the rest (blockBoundaries
 * makes the join equal the whole). Read only when the reply is drawn again. Exported for tests. */
export async function finalHtml(state: Pick<Paint, 'source' | 'settledHtml' | 'scan'>, value: string, render = (text: string) => markdownHtml(text, false)): Promise<string> {
  // A trailing CR in a finished reply is a line break of its own.
  if (value.endsWith('\r')) return render(value);
  const scan = scanBlocks(value, state.scan);
  const kept = state.source && value.startsWith(state.source) && hasBoundary(scan, state.source.length) ? state.source : '';
  const parts = kept ? state.settledHtml.join('') : '';
  return parts + await render(value.slice(kept.length));
}

async function paint(state: Paint, mayCommit: () => boolean, blockCap = typingRecently() ? TYPING_BLOCKS_PER_FRAME : BLOCKS_PER_FRAME): Promise<void> {
  if (!canPaint(state)) return;
  const value = state.value, finished = state.finished, started = performance.now();
  state.pending = true;
  try {
    const previous = state.scan, hadOpenFence = Boolean(previous?.fence);
    const trustedPrefix = state.trustedAppend && previous !== undefined && value.length >= previous.readLen;
    const prefix = previous && (trustedPrefix || value.startsWith(previous.read)) ? previous : undefined;
    const scan = state.scan = finished && value.endsWith('\r') ? { ...UNREAD, whole: true } : scanFrom(value, prefix ?? UNREAD);
    const tailAt = scan._buf[scan.count - 1] ?? 0;
    // A verified scan covers the painted prefix. On an edit, keep it only if it still ends at a boundary.
    if (state.source && (scan.whole || (!prefix && (!value.startsWith(state.source) || !hasBoundary(scan, state.source.length))))) restart(state);
    // The scan now belongs to this value. Calls arriving during an asynchronous render extend this chain.
    state.trustedAppend = true;
    // A checked replacement can keep the settled source with a different scanner snapshot.
    if (!prefix && state.source) state.blocks = scan._buf.indexOf(state.source.length) + 1;
    const blocks = finished && !typingRecently() ? scan.count : Math.min(scan.count, state.blocks + blockCap);
    const commitAt = scan._buf[blocks - 1] ?? 0;
    const fresh = value.slice(state.source.length, commitAt), tail = value.slice(tailAt);
    const keepTail = state.rendered === value && state.formatted && state.tailAt === tailAt;
    const reuseGrowth = !finished && !fresh && !keepTail;
    if (state.code) {
      if (reuseGrowth && !scan.whole && await paintCode(state, value, tailAt, Boolean(prefix), mayCommit)) return;
      if (!keepTail) { flushStreamCode(state); state.code = undefined; }
    }
    const end = scan.readLen;
    const tableAtTail = scan.inTable && scan.tableAt === tailAt && !value.endsWith('\r');
    if (state.table) {
      if (reuseGrowth && prefix && tableAtTail && state.table.at === tailAt && state.table.tbody.isConnected && await paintTable(state, state.table, value, end, mayCommit)) return;
      if (!keepTail) state.table = undefined;
    }
    const shown = finished || scan.whole || scan.fence ? tail : tableAtTail
      ? value.slice(tailAt, end) + settledMarkdown(value.slice(end)) : settledMarkdown(tail);
    // A reply opened whole (a thread reopened) draws from the cache; the next change settles its blocks.
    const known = state.source || state.card || commitAt < tailAt ? undefined : markdownCache.get(value);
    const [fresher, open] = known !== undefined ? [undefined, parsed(known)]
      : await Promise.all([fresh ? markdownNodes(fresh) : undefined, keepTail ? undefined : markdownNodes(shown)]);
    if (!canPaint(state) || state.value !== value || state.finished !== finished) return;
    // Settled blocks are serialized once, before decorating, for finalHtml; the tail never is.
    const settledHtml = fresher?.innerHTML;
    if (fresher) prepare(fresher.content, state.target);
    if (open) prepare(open.content, state.target, shown !== tail);
    const settled = fresher ? [...fresher.content.childNodes] : [];
    const from = state.nodes;
    if (!mayCommit()) return;
    const restore = state.scroll ? preserveTranscriptPosition(state.scroll, state.target) : undefined;
    if (open && state.tailAt === state.source.length) {
      // The earlier tail may be becoming the first settled block. Keep its nodes where possible.
      reconcile(state.target, [...settled, ...open.content.childNodes], from);
    } else {
      // A burst can leave a gap between the committed prefix and the open tail. Fill the gap
      // ahead of the tail without reconciling it into an unrelated block.
      if (fresher) state.target.insertBefore(fresher.content, state.target.childNodes[from] ?? null);
      if (open) reconcile(state.target, [...open.content.childNodes], from + settled.length);
    }
    if (known === undefined) {
      state.nodes += settled.length;
      if (commitAt !== state.source.length) state.source = value.slice(0, commitAt);
      state.blocks = blocks; state.tailAt = tailAt; state.backlog = commitAt < tailAt;
      if (settledHtml !== undefined) state.settledHtml.push(settledHtml);
      if (open && !finished) {
        if (tableAtTail) state.table = tableTail(state, value, tailAt, end);
        if (!scan.whole && shown === tail && scan.fence && scan.fenceAt === tailAt) state.code = codeTail(state, value, tailAt);
      }
    }
    // Toggling a class that is already set still queues a mutation record.
    if (!state.formatted) state.target.classList.add('markdown');
    state.formatted = true; state.rendered = value;
    restore?.();
    signalPaint();
    const deferCodeScroll = typingRecently();
    for (let i = from; i < state.nodes; i++) {
      const node = state.target.childNodes[i];
      if (!(node instanceof Element)) continue;
      if (deferCodeScroll) {
        for (const pre of codeBlocks(node)) throttleStreamCode(state, pre);
      } else syncCodeScrollIn(node);
    }
    if (state.code?.pre) {
      syncStreamCode(state, state.code.pre);
    } else {
      for (let i = state.nodes; i < state.target.childNodes.length; i++) {
        const node = state.target.childNodes[i];
        if (!(node instanceof Element)) continue;
        for (const pre of codeBlocks(node)) {
          if (!isCodeScrollObserved(pre) || (hadOpenFence && !state.scan.fence)) syncStreamCode(state, pre);
          else throttleStreamCode(state, pre);
        }
      }
    }
    scheduleStreamHeadCollapse(state);
  } catch {
    // Keep the response readable if a lazy renderer cannot be loaded.
    if (canPaint(state) && state.value === value && mayCommit()) {
      restart(state);
      unobserveCodeScrollIn(state.target);
      state.target.classList.remove('markdown'); state.target.textContent = value;
      state.formatted = false; state.rendered = value;
    }
  } finally { state.cost = performance.now() - started; state.pending = false; schedule(state); }
}

/** One bounded paint per visible response. Pass `append` only when `value` extends the last value sent to this target. */
export function streamMarkdown(target: HTMLElement, value: string, scroll?: HTMLElement, options?: { append?: boolean }): void {
  const context = captureFileLinkContext(target);
  let state = paints.get(target);
  if (!state) {
    state = { target, value: '', rendered: '', pending: false, formatted: false, source: '', settledHtml: [], nodes: 0, blocks: 0,
      tailAt: 0, backlog: false, trustedAppend: false, cost: 0, context, finished: false, disposed: false,
      codeScrollAt: 0, streamCodeTargets: new Set() };
    paints.set(target, state);
    if (streams.size >= STREAMS_SWEEP) sweepStreams();
    streams.add(new WeakRef(state));
  }
  if (state.context !== context) {
    state.context = context; state.rendered = ''; state.formatted = false; restart(state);
  }
  state.trustedAppend &&= state.scan !== undefined && options?.append === true && value.length >= state.value.length;
  state.value = value; state.scroll = scroll;
  if (scroll && target.isConnected && target.matches('.live-text') && !state.lifecycle) observeStream(state, scroll);
  if (state.deferred !== value) {
    // The cache holds this entry until the reply is drawn again, which may be never (a thread not reopened). A strong
    // reference would pin the stream's whole live card (its target, trace rows, code tails) in WebContent after the
    // stream ended; held weakly, a finished card that left the document is let go and its entry renders whole instead.
    const paint = new WeakRef(state);
    if (state.deferred !== undefined) markdownCache.forgo(state.deferred);
    if (value) markdownCache.defer(value, () => {
      const live = paint.deref();
      if (!live || live.disposed) return finalHtml({ source: '', settledHtml: [] }, value);
      if (live.value === value) flushStreamCode(live);
      return finalHtml(live, value);
    });
    state.deferred = value || undefined;
  }
  schedule(state, true);
}

function clearPaint(state: Paint): void {
  const { target } = state;
  state.rendered = ''; state.formatted = false; restart(state);
  unobserveCodeScrollIn(target);
  if (target.firstChild) target.replaceChildren();
  if (target.classList.contains('markdown')) target.classList.remove('markdown');
}

/** Give an idle reply immediate text while the Markdown renderer loads. */
function showPlain(state: Paint): void {
  const { target, value } = state;
  if (!canPaint(state)) return;
  // The first formatted frame shows the real open tail. A large raw burst would mount the whole reply first.
  if (state.card && value.length > PLAIN_PREVIEW_LIMIT) return;
  const shown = settledMarkdown(value);
  const text = target.firstChild;
  if (text instanceof Text && shown.startsWith(text.data)) {
    if (shown.length > text.length) text.appendData(shown.slice(text.length));
  } else target.textContent = shown;
}
