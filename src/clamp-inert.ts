/** Code-block scrolling and the clamped-reply inert rules. A reply clamped under Read more makes the links, buttons
 *  and Shadow DOM code that lie past its clamp inert; an overflowing `<pre>` becomes a keyboard-focusable scroll region
 *  (arrow keys scroll it). Imported through dom.ts, which re-exports the public names. */
import { isImeKey } from './ime-key.ts';

export const CODE_SCROLL_ATTRIBUTES: Readonly<Record<string, string>> = { tabindex: '0', role: 'region', 'aria-label': 'Code block' };
const CODE_SCROLL_ENTRIES = Object.entries(CODE_SCROLL_ATTRIBUTES);
const ownedCodeScrollAttributes = new WeakMap<Element, Set<string>>();
const ownedReplyInert = new WeakSet<Element>();
const inertClippedCode = new WeakSet<Element>();
const inertClippedControls = new WeakSet<Element>();
const clippedControlsByBody = new WeakMap<Element, Set<Element>>();
const clampScroll = new WeakMap<Element, AbortController>();
const pendingReplyInert = new Set<Element>();
const detachedReplyInert = new Set<WeakRef<Element>>();
const detachedReplyInertSet = new WeakSet<Element>();
const REPLY_BODY = '.turn-card-reply-body';
const REPLY_BODY_IN_REPLY = `.turn-card-reply > ${REPLY_BODY}`;
const CLAMPED_REPLY = '.turn-card-reply[data-overflow]:not([data-open])';
const CLAMPED_REPLY_BODY = `${CLAMPED_REPLY} > ${REPLY_BODY}`;
const REPLY_ACTION = 'a[href], button, summary, input, select, textarea';
const REPLY_INTERACTIVE = `${REPLY_ACTION}, [tabindex]:not([tabindex="-1"]), [contenteditable]`;
const REPLY_INERT = 'data-reply-inert';
const VIEW_SHADOW_HOSTS = 'pandacode-ui, .gu-custom-host, pandacode-rich-html';
const REPLY_SHADOW_HOSTS = `pandacode-code, ${VIEW_SHADOW_HOSTS}`;
const REPLY_CANDIDATES = `${REPLY_INTERACTIVE}, ${REPLY_SHADOW_HOSTS}`;
const codeScrollShadows = new WeakSet<ShadowRoot>();
let codeScrollResize: ResizeObserver | undefined;
const observedCodeScroll = new Set<Element>();
const streamingCodeScroll = new WeakSet<Element>();
const codeScrollWidth = new WeakMap<Element, number>();
const pendingCodeScroll = new Set<Element>();
const pendingCodeScrollUnobserves = new Set<ParentNode>();
let codeScrollFrame = 0;

function isCodeScrollTarget(el: Element): boolean {
  return el.localName === 'pre' && (el.matches('.markdown pre, .gu-code pre, .gu-failed pre, pre.doc-raw')
    || (typeof ShadowRoot === 'function' && el.getRootNode() instanceof ShadowRoot));
}

/** Marks a `<pre>` as actively streaming so height-only ResizeObserver ticks defer to the
 *  streamer's throttled sync instead of forcing layout reads on every streamed line. */
export function setCodeScrollStreaming(pre: Element, streaming: boolean): void {
  if (streaming) streamingCodeScroll.add(pre);
  else streamingCodeScroll.delete(pre);
}

function unobserveCodeScroll(pre: Element): void {
  if (observedCodeScroll.delete(pre)) codeScrollResize?.unobserve(pre);
  pendingCodeScroll.delete(pre);
  streamingCodeScroll.delete(pre);
  codeScrollWidth.delete(pre);
}

function cancelEmptyCodeScrollFrame(): void {
  if (!pendingCodeScroll.size && !pendingReplyInert.size && codeScrollFrame && typeof cancelAnimationFrame === 'function') {
    cancelAnimationFrame(codeScrollFrame);
    codeScrollFrame = 0;
  }
}

function composedParent(node: Node): Node | null {
  return node.parentNode ?? (typeof ShadowRoot === 'function' && node instanceof ShadowRoot ? node.host : null);
}

function isInsideAnyRoot(roots: ReadonlySet<Node>, node: Node): boolean {
  for (let current: Node | null = node; current; current = composedParent(current)) {
    if (roots.has(current)) return true;
  }
  return false;
}

/** Drops disconnected tracking entries and tracked `<pre>` elements under any root, including across shadow roots. */
export function unobserveCodeScrollInAll(roots: Iterable<ParentNode | Element | ShadowRoot | null | undefined>): void {
  if (!observedCodeScroll.size && !pendingCodeScroll.size) return;
  const rootSet = new Set<Node>();
  for (const root of roots) if (root) rootSet.add(root);
  if (!rootSet.size) return;
  for (const pre of observedCodeScroll) {
    if (!pre.isConnected || isInsideAnyRoot(rootSet, pre)) unobserveCodeScroll(pre);
  }
  for (const pre of pendingCodeScroll) {
    if (!observedCodeScroll.has(pre) && (!pre.isConnected || isInsideAnyRoot(rootSet, pre))) unobserveCodeScroll(pre);
  }
  cancelEmptyCodeScrollFrame();
}

/** Drops disconnected tracking entries and any tracked `<pre>` at or below `root`, including across shadow roots. */
export function unobserveCodeScrollIn(root: ParentNode | null | undefined): void {
  unobserveCodeScrollInAll([root]);
}

function flushCodeScrollUnobserves(): void {
  if (!pendingCodeScrollUnobserves.size) return;
  // A view moved within the document may already be connected again.
  const detached = [...pendingCodeScrollUnobserves].filter(root => !root.isConnected);
  pendingCodeScrollUnobserves.clear();
  unobserveCodeScrollInAll(detached);
}

/** Batches custom-element disconnects so they share one pass over tracked code blocks. */
export function scheduleUnobserveCodeScrollIn(root: ParentNode | null | undefined): void {
  if (!root) return;
  const first = !pendingCodeScrollUnobserves.size;
  pendingCodeScrollUnobserves.add(root);
  if (first) queueMicrotask(flushCodeScrollUnobserves);
}

/** Unobserves and drops any disconnected or non-matching `<pre>` entries from tracking sets. */
export function pruneCodeScroll(): void {
  for (const pre of observedCodeScroll) {
    if (!pre.isConnected || !isCodeScrollTarget(pre)) unobserveCodeScroll(pre);
  }
  for (const pre of pendingCodeScroll) {
    if (!pre.isConnected || !isCodeScrollTarget(pre)) {
      pendingCodeScroll.delete(pre);
      streamingCodeScroll.delete(pre);
    }
  }
  for (const ref of detachedReplyInert) {
    if (!ref.deref()) detachedReplyInert.delete(ref);
  }
  cancelEmptyCodeScrollFrame();
}

function allowsCodeScroll(overflow: string): boolean {
  return overflow === 'auto' || overflow === 'scroll';
}

function codeBlockFor(pre: Element): Element {
  return pre.closest?.('.gu-code') ?? (pre.parentElement?.localName === 'pandacode-code' ? pre.parentElement : pre);
}

type CodeClip = 'none' | 'partial' | 'pre' | 'block';

function codeClipByReply(pre: Element): CodeClip {
  let clip: CodeClip = 'none';
  const block = codeBlockFor(pre);
  let preRect: DOMRect | undefined;
  let blockRect: DOMRect | undefined;
  for (let parent = composedParent(pre); parent; parent = composedParent(parent)) {
    if (!(parent instanceof Element) || !parent.matches(CLAMPED_REPLY_BODY)) continue;
    const { top, bottom } = parent.getBoundingClientRect();
    preRect ??= pre.getBoundingClientRect();
    blockRect ??= block === pre ? preRect : block.getBoundingClientRect();
    if (blockRect.bottom <= top || blockRect.top >= bottom - 1) return 'block';
    if (preRect.bottom <= top || preRect.top >= bottom - 1) clip = 'pre';
    else if (preRect.bottom > bottom + 1 && clip === 'none') clip = 'partial';
  }
  return clip;
}

function applyReplyInert(element: Element, clipped: boolean, reason: WeakSet<Element>): void {
  if (clipped) reason.add(element); else reason.delete(element);
  if (inertClippedCode.has(element) || inertClippedControls.has(element)) {
    if (!element.hasAttribute('inert')) {
      element.setAttribute('inert', '');
      element.setAttribute(REPLY_INERT, '');
      ownedReplyInert.add(element);
    }
  } else if (ownedReplyInert.delete(element)) {
    element.removeAttribute(REPLY_INERT);
    element.removeAttribute('inert');
  }
}

function replyBodiesFor(root: ParentNode): Element[] {
  if (typeof Element !== 'function') return [];
  if (root instanceof Element && root.matches('.turn-card-reply')) {
    const body = root.querySelector(`:scope > ${REPLY_BODY}`);
    return body ? [body] : [];
  }
  for (let node: Node | null = root; node; node = composedParent(node)) {
    if (node instanceof Element && node.matches(REPLY_BODY)) return [node];
  }
  if ((typeof ShadowRoot === 'function' && root instanceof ShadowRoot)
    || (root instanceof Element && root.localName === 'pre')) return [];
  return [...root.querySelectorAll(REPLY_BODY_IN_REPLY)];
}

function queueReplyInert(root: ParentNode): void {
  let queued = false;
  for (const body of replyBodiesFor(root)) {
    if (!clampScroll.has(body) && !body.matches(CLAMPED_REPLY_BODY)) continue;
    pendingReplyInert.add(body);
    queued = true;
  }
  if (queued && !codeScrollFrame) codeScrollFrame = requestAnimationFrame(flushCodeScroll);
}

function onClampScroll(event: Event): void {
  const root = event.currentTarget as ParentNode;
  if (!replyBodiesFor(root).some(body => body.matches(CLAMPED_REPLY_BODY))) return;
  queueReplyInert(root);
  const roots = new Set<Node>([root]);
  for (const pre of observedCodeScroll) {
    if (isInsideAnyRoot(roots, pre)) pendingCodeScroll.add(pre);
  }
}

function measureReplyControls(root: ParentNode, clip: DOMRect, clipped: Set<Element>, signal: AbortSignal): void {
  // Scroll doesn't cross a shadow boundary. The same listener is deduplicated by EventTarget.
  root.addEventListener?.('scroll', onClampScroll, { capture: true, passive: true, signal });
  for (const control of root.querySelectorAll(REPLY_CANDIDATES)) {
    if (control.shadowRoot) measureReplyControls(control.shadowRoot, clip, clipped, signal);
    // Code scrollers manage their own focus so partially clipped code stays readable and selectable.
    if (!control.matches(REPLY_INTERACTIVE) || !control.getClientRects().length) continue;
    if (isCodeScrollTarget(control)) continue;
    const rect = control.getBoundingClientRect();
    const outside = rect.bottom <= clip.top || rect.top >= clip.bottom || rect.right <= clip.left || rect.left >= clip.right;
    const crossesEdge = rect.top < clip.top - 1 || rect.bottom > clip.bottom + 1 || rect.left < clip.left - 1 || rect.right > clip.right + 1;
    // A tabpanel can cross the edge with links still in view. Measure those separately.
    // Standalone actions (including a sliver of a Copy button) need their whole hit target.
    if (outside || (crossesEdge && control.matches(REPLY_ACTION) && !control.shadowRoot && !control.querySelector(REPLY_CANDIDATES))) clipped.add(control);
  }
}

type CodeScroll = { pre: Element; scrollable: boolean; clip: CodeClip };
function measureCodeScroll(pre: Element): CodeScroll {
  const { clientWidth, clientHeight } = pre;
  if (clientWidth <= 0 || clientHeight <= 0) return { pre, scrollable: false, clip: 'none' };
  const clip = codeClipByReply(pre);
  if (clip === 'block' || clip === 'pre') return { pre, scrollable: false, clip };
  const { overflowX, overflowY } = getComputedStyle(pre);
  const tooWide = pre.scrollWidth > clientWidth + 1, tooTall = pre.scrollHeight > clientHeight + 1;
  const live = pre.matches('.turn-card-reply.is-live .live-text pre');
  // A live pre that starts overflowing needs its scroller back even though its current style clips.
  // Code hidden under Read more clips as well (turn-card.css): it scrolls again as soon as it is back in view.
  const clippedWhileFit = (live && !pre.hasAttribute('tabindex')) || (overflowX === 'clip' && pre.closest('[inert]') !== null);
  const scrollable = (tooWide && (clippedWhileFit || allowsCodeScroll(overflowX)))
    || (tooTall && (clippedWhileFit || allowsCodeScroll(overflowY)));
  return { pre, scrollable, clip };
}

function setOwnedCodeScrollAttrs(pre: Element, entries: readonly [string, string][]): void {
  let owned = ownedCodeScrollAttributes.get(pre);
  const wanted = new Set(entries.map(([name]) => name));
  if (owned) {
    for (const name of [...owned]) {
      if (wanted.has(name)) continue;
      pre.removeAttribute(name);
      owned.delete(name);
    }
    if (!owned.size) {
      ownedCodeScrollAttributes.delete(pre);
      owned = undefined;
    }
  }
  for (const [name, value] of entries) {
    if (pre.hasAttribute(name) && !owned?.has(name)) continue;
    if (pre.getAttribute(name) !== value) pre.setAttribute(name, value);
    if (!owned) ownedCodeScrollAttributes.set(pre, owned = new Set());
    owned.add(name);
  }
}

function applyCodeScroll({ pre, scrollable, clip }: CodeScroll): void {
  // Only mark the code wrapper inert when the entire block lies past the reply clamp so a visible
  // Copy button at the top of a tall fenced block stays focusable and clickable. A partially
  // clipped scrollable <pre> stays non-inert (readable and selectable) and receives tabindex="-1"
  // so Chromium's keyboard-focusable scrollers cannot Tab into a cut-off scroll container.
  const block = codeBlockFor(pre);
  applyReplyInert(block, clip === 'block', inertClippedCode);
  if (block !== pre) applyReplyInert(pre, clip === 'pre', inertClippedCode);
  if (clip === 'partial') {
    setOwnedCodeScrollAttrs(pre, scrollable ? [['tabindex', '-1']] : []);
    return;
  }
  setOwnedCodeScrollAttrs(pre, scrollable ? CODE_SCROLL_ENTRIES : []);
}

function ensureCodeScrollResize(): ResizeObserver | undefined {
  if (!codeScrollResize && typeof ResizeObserver === 'function') {
    codeScrollResize = new ResizeObserver(entries => {
      const updates: CodeScroll[] = [];
      for (const entry of entries) {
        const { target } = entry;
        if (!target.isConnected || !isCodeScrollTarget(target)) {
          unobserveCodeScroll(target);
          continue;
        }
        const width = entry.contentRect.width;
        const previousWidth = codeScrollWidth.get(target);
        codeScrollWidth.set(target, width);
        if (streamingCodeScroll.has(target) && previousWidth === width) continue;
        updates.push(measureCodeScroll(target));
      }
      for (const update of updates) applyCodeScroll(update);
    });
  }
  return codeScrollResize;
}

export function syncCodeScroll(pre: Element): void {
  if (!pre.isConnected || !isCodeScrollTarget(pre)) return;
  applyCodeScroll(measureCodeScroll(pre));
}

export function isCodeScrollObserved(pre: Element): boolean {
  return observedCodeScroll.has(pre);
}

/** Number of `<pre>` elements currently observed for overflow-only focusability (for tests/diagnostics). */
export function observedCodeScrollCount(): number {
  return observedCodeScroll.size;
}

function flushCodeScroll(): void {
  codeScrollFrame = 0;
  flushCodeScrollUnobserves();
  pruneCodeScroll();
  const batch = [...pendingCodeScroll];
  pendingCodeScroll.clear();
  // Phase 1 (pure READ pass): validate and measure overflow without writing any DOM attributes.
  const updates: CodeScroll[] = [];
  for (const pre of batch) {
    if (!pre.isConnected || !isCodeScrollTarget(pre)) {
      unobserveCodeScroll(pre);
      continue;
    }
    updates.push(measureCodeScroll(pre));
  }
  for (const ref of [...detachedReplyInert]) {
    const body = ref.deref();
    if (!body) {
      detachedReplyInert.delete(ref);
      continue;
    }
    if (body.isConnected) {
      detachedReplyInert.delete(ref);
      detachedReplyInertSet.delete(body);
      pendingReplyInert.add(body);
    }
  }
  const replyBatch = [...pendingReplyInert];
  pendingReplyInert.clear();
  const controls = new Map<Element, boolean>();
  for (const body of replyBatch) {
    if (!body.isConnected) {
      if (typeof WeakRef === 'function') {
        if (!detachedReplyInertSet.has(body)) {
          detachedReplyInertSet.add(body);
          detachedReplyInert.add(new WeakRef(body));
        }
      } else {
        pendingReplyInert.add(body);
      }
      continue;
    }
    const clipped = new Set<Element>();
    if (body.matches(CLAMPED_REPLY_BODY)) {
      let scroll = clampScroll.get(body);
      if (!scroll) clampScroll.set(body, scroll = new AbortController());
      measureReplyControls(body, body.getBoundingClientRect(), clipped, scroll.signal);
    } else {
      clampScroll.get(body)?.abort();
      clampScroll.delete(body);
    }
    for (const control of clippedControlsByBody.get(body) ?? []) {
      if (!controls.has(control)) controls.set(control, false);
    }
    for (const control of clipped) controls.set(control, true);
    if (clipped.size) clippedControlsByBody.set(body, clipped); else clippedControlsByBody.delete(body);
  }
  // Phase 2 (pure WRITE pass): register with ResizeObserver and apply attribute changes after all reads complete.
  const resize = updates.length ? ensureCodeScrollResize() : undefined;
  for (const update of updates) {
    const { pre } = update;
    if (resize && !observedCodeScroll.has(pre)) {
      observedCodeScroll.add(pre);
      resize.observe(pre);
    }
    applyCodeScroll(update);
  }
  for (const [control, clipped] of controls) applyReplyInert(control, clipped, inertClippedControls);
}

function queueCodeScroll(pre: Element): void {
  if (typeof document === 'undefined' || typeof requestAnimationFrame !== 'function') return;
  pendingCodeScroll.add(pre);
  if (!codeScrollFrame) codeScrollFrame = requestAnimationFrame(flushCodeScroll);
}

/** Schedules code overflow checks and synchronizes inert controls in a containing reply clamp.
 *  Include view shadows when the whole reply changes. Safe in non-DOM test environments. */
export function syncCodeScrollIn(root: ParentNode, includeViewShadows = false): void {
  if (typeof document === 'undefined' || typeof requestAnimationFrame !== 'function') return;
  queueReplyInert(root);
  queueCodeScrollIn(root, includeViewShadows);
}

function queueCodeScrollIn(root: ParentNode, includeViewShadows: boolean): void {
  if ('localName' in root && root.localName === 'pre') {
    queueCodeScroll(root as Element);
    return;
  }
  if (typeof ShadowRoot === 'function' && root instanceof ShadowRoot && !codeScrollShadows.has(root)) {
    codeScrollShadows.add(root);
    // A details toggle stays inside its shadow root and can move controls without resizing the reply.
    root.addEventListener('toggle', event => {
      if (!(event.target instanceof HTMLDetailsElement)) return;
      for (let parent: Node | null = root.host; parent; parent = composedParent(parent)) {
        if (!(parent instanceof Element) || !parent.matches(CLAMPED_REPLY)) continue;
        syncCodeScrollIn(parent, true);
        break;
      }
    }, true);
  }
  const selector = includeViewShadows ? `pre, ${VIEW_SHADOW_HOSTS}` : 'pre';
  for (const node of root.querySelectorAll(selector)) {
    if (node.localName === 'pre') queueCodeScroll(node);
    else if (node.shadowRoot) queueCodeScrollIn(node.shadowRoot, true);
  }
}

// WebKit can leave a focused nested scroller in place on the first arrow press.
if (typeof document !== 'undefined') document.addEventListener?.('keydown', event => {
  const scroller = (event.composedPath?.()[0] as EventTarget | undefined) ?? event.target;
  if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || isImeKey(event)
    || !(scroller instanceof HTMLElement) || scroller.getAttribute('tabindex') !== '0'
    || !(isCodeScrollTarget(scroller) || scroller.matches('.thinking-text'))) return;
  const horizontal = event.key === 'ArrowLeft' || event.key === 'ArrowRight';
  const vertical = event.key === 'ArrowUp' || event.key === 'ArrowDown';
  if (!horizontal && !vertical) return;
  const { overflowX, overflowY } = getComputedStyle(scroller);
  if (horizontal && allowsCodeScroll(overflowX) && scroller.scrollWidth > scroller.clientWidth + 1) {
    event.preventDefault();
    scroller.scrollBy({ left: event.key === 'ArrowLeft' ? -40 : 40, behavior: 'instant' });
  } else if (vertical && allowsCodeScroll(overflowY) && scroller.scrollHeight > scroller.clientHeight + 1) {
    event.preventDefault();
    scroller.scrollBy({ top: event.key === 'ArrowUp' ? -40 : 40, behavior: 'instant' });
  }
});
