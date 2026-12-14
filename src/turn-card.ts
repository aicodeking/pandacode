/** One card per agent turn: a header (the step sentence or the turn's summary, and the elapsed time)
 * that opens the trace, an inner card with the latest reply (clamped to REPLY_LINES with Read more),
 * and a footer with the turn's changes. Markup is composed in main.ts; this module owns the reply's
 * clamp, its live growth and the footer's arrival, all with the Web Animations API (the trace is the
 * one surface allowed richer choreography) and instant under reduced motion or before first paint. */
import { escape, syncCodeScrollIn } from './dom.ts';
import { releaseOnEnd } from './motion.ts';
import { isFollowingTranscript, preserveTranscriptPosition } from './transcript-scroll.ts';
import { formatDuration } from './turn-activity.ts';
import { MEMORY_SHED } from './streaming-markdown.ts';
import { onTypingStart, typingRecently } from './stream-priority.ts';
import { isOpeningTranscript } from './transcript-window.ts';
import { animateMotion, prefersReducedMotion } from './reduced-motion';
import './turn-card.css';

export const REPLY_LINES = 6;
/** The thread's line height (styles.css: `.after-trace>.message-content`), so the clamp lands on a line. */
const LINE_HEIGHT = 1.6;
const READ_MS = 180;
const GROW_MS = 160;
const LIVE_GROWTH_LIMIT = 1200;
const FOLD_MS = 180;
const EASE_OUT = 'cubic-bezier(.22,1,.36,1)';
const EASE_IN_OUT = 'cubic-bezier(.4,0,.6,1)';
const BRIDGE_MAX_MS = 480;
/** The footer's arrival fades in while its row grows into place. */
const FOOT_MS = 160;

const still = (): boolean => document.hidden || !document.documentElement.hasAttribute('data-ready') || prefersReducedMotion();

/** Replies the reader opened (or watched stream in), by turn key (stable when saved ids replace live ones); they stay open across redraws. */
const openReplies = new Set<string>();
export const openReply = (key: string): void => { openReplies.add(key); };
/** Whether a saved reply is drawn open: part of what its markup depends on. */
export const replyOpen = (key: string): boolean => openReplies.has(key);

/** The header's elapsed time. Live times carry `data-live` and tick from main.ts's work timer. */
export function timeHtml(ms: number | null, live = false): string {
  if (ms === null) return '';
  // Read as `… took 4s` (live: `working for 4s`); the prefix sits beside the time, so its text stays the number.
  return `<span class="sr-only turn-card-time-lead">${live ? 'working for' : 'took'} </span><span class="turn-card-time"${live ? ' data-live' : ''}>${escape(formatDuration(ms))}</span>`;
}

/** Three breathing lines hold the reply's place until the first token. */
export const SKELETON_HTML = '<div class="turn-card-skeleton" aria-hidden="true"><i></i><i></i><i></i></div>';

/** The inner card. Its turn key anchors a reader inside a long live reply while more text arrives below.
 *  `unique` (the reply's message id) keeps the element id unique where turn keys repeat. */
export function replyHtml(content: string, key: string, actions = '', live = false, unique = ''): string {
  // From the key and message, so a redraw produces the same markup and the row can be kept.
  const id = escape(`turn-reply-${key.replace(/\s/g, '_')}${unique ? `-${unique}` : ''}${live ? '-live' : ''}`), open = live || openReplies.has(key);
  return `<div class="turn-card-reply ds-card-inner${live ? ' is-live' : ''}"${open ? ' data-open' : ''} data-reply-key="${escape(key)}" data-turn-key="reply:${escape(key)}"><div class="turn-card-reply-body" id="${id}"><div class="turn-card-reply-content">${content}</div></div>${live ? '' : `<div class="turn-card-reply-row"><button type="button" class="turn-card-more" aria-controls="${id}" aria-expanded="${open}" hidden>${open ? 'Show less' : 'Read more'}</button>${actions}</div>`}</div>`;
}

const clampHeight = (body: HTMLElement): number => parseFloat(getComputedStyle(body).fontSize) * LINE_HEIGHT * REPLY_LINES;
const sizes = new WeakMap<Element, number>();
const pendingResizes = new Map<Element, ResizeObserverEntry>();
let resizeFrame: number | undefined;
// Replies can leave the DOM between observer delivery and the next frame, such as on a thread switch.
const resizeCleanup = typeof MutationObserver === 'undefined' ? undefined : new MutationObserver(() => {
  for (const content of pendingResizes.keys()) {
    if (!content.isConnected) pendingResizes.delete(content);
  }
  if (pendingResizes.size || resizeFrame === undefined) return;
  cancelAnimationFrame(resizeFrame);
  resizeFrame = undefined;
  resizeCleanup?.disconnect();
});
const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(entries => {
  for (const entry of entries) {
    if (entry.target.isConnected) pendingResizes.set(entry.target, entry);
  }
  if (!pendingResizes.size || resizeFrame !== undefined) return;
  resizeCleanup?.observe(document, { childList: true, subtree: true });
  // Changing the clamp or starting a growth animation during ResizeObserver delivery can trigger a loop warning.
  resizeFrame = requestAnimationFrame(applyReplyResizes);
});

function applyReplyResizes(): void {
  resizeFrame = undefined;
  resizeCleanup?.disconnect();
  // All reads, then all writes: one write between two reads would recalculate the whole thread's style for each reply.
  const measured = [...pendingResizes.values()].flatMap(entry => {
    const content = entry.target as HTMLElement, reply = content.closest<HTMLElement>('.turn-card-reply');
    const body = content.parentElement;
    if (!reply || !body || !content.isConnected) return [];
    const live = reply.classList.contains('is-live');
    // The observer's own size: reading offsetHeight here would force a layout per batch of replies.
    const box = entry.borderBoxSize?.[0], height = Math.round(box ? box.blockSize : entry.contentRect.height);
    // A folded or hidden body has no box to measure. Its next visible size will report again.
    if (!live && height === 0 && entry.contentRect.width === 0) return [];
    return [{ content, reply, body, live, height, limit: live ? 0 : clampHeight(body) }];
  });
  pendingResizes.clear();
  const restores = holdClampChanges(measured);
  const grown: { body: HTMLElement; height: number }[] = [];
  for (const { content, reply, body, height, live, limit } of measured) {
    if (!live) { syncOverflow(reply, content, height, limit); continue; }
    // A live reply's new text is held at its old height (liveGrowth, before layout), so its row has not moved yet: its
    // body grows from there, once per frame with the size this delivery already measured. Anything else that resizes a
    // live reply (width, an image) is only recorded, so its body never steps back to an old height.
    const before = sizes.get(content);
    sizes.set(content, height);
    if (height >= LIVE_GROWTH_LIMIT || typingRecently()) cancelGrowth(body);
    else if (before !== undefined && before !== height && growths.has(body)) grown.push({ body, height });
  }
  restores.forEach(restore => restore());
  // After the transcript's reads: a growth starts where the body is painted, so this frame's layout stays the same.
  grown.forEach(({ body, height }) => grow(body, height));
}
/** A live reply's text lands in a task or frame callback; this runs right after it, before style and layout, and only
 *  writes: the body holds the height it was last measured at (no layout read), so the new text lays out inside the old
 *  height and the observer above grows it from there in the very frame the text first lays out. */
const liveGrowth = typeof MutationObserver === 'undefined' ? undefined : new MutationObserver(records => {
  if (typingRecently()) { cancelActiveGrowths(); return; }
  if (still()) return;
  const contents = new Set<HTMLElement>();
  for (const { target } of records) {
    const content = (target instanceof Element ? target : target.parentElement)?.closest<HTMLElement>(REPLY_CONTENT);
    if (content?.isConnected && content.parentElement && content.closest('.turn-card-reply.is-live')) contents.add(content);
  }
  for (const content of contents) {
    const before = sizes.get(content), body = content.parentElement!, growth = growths.get(body);
    // A running growth already sets the body's height; it hands over to a hold if it ends before this text lays out.
    if (growth) growth.dirty = true;
    else if (before !== undefined && before >= 0 && before < LIVE_GROWTH_LIMIT) hold(body, before);
  }
});
const LIVE_MUTATIONS: MutationObserverInit = { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ['hidden'] };

/** Saved replies (far rows laying out after a jump) that are about to gain or lose their clamp change height above the
 *  reader. WebKit has no scroll anchoring, so hold the reader's place in each affected transcript: captured once per
 *  transcript before any write, restored after them all. Free while the transcript follows its bottom. */
function holdClampChanges(measured: readonly { reply: HTMLElement; live: boolean; height: number; limit: number }[]): (() => void)[] {
  const scrollers = new Set<HTMLElement>();
  for (const { reply, live, height, limit } of measured) {
    if (live || overflows(height, limit) === reply.hasAttribute('data-overflow')) continue;
    const scroller = reply.closest<HTMLElement>('#transcript');
    if (scroller && !isFollowingTranscript(scroller)) scrollers.add(scroller);
  }
  return [...scrollers].map(scroller => preserveTranscriptPosition(scroller));
}

const REPLY_CONTENT = '.turn-card-reply-content';
let watchedReplies = new WeakSet<HTMLElement>();

function observeReply(content: HTMLElement): void {
  watchedReplies.add(content);
  observer?.observe(content);
  if (content.closest('.turn-card-reply.is-live')) liveGrowth?.observe(content, LIVE_MUTATIONS);
}

window.addEventListener(MEMORY_SHED, () => {
  const mountedKeys = new Set(
    [...document.querySelectorAll<HTMLElement>('.turn-card-reply[data-reply-key]')].map(reply => reply.dataset.replyKey),
  );
  for (const key of openReplies) if (!mountedKeys.has(key)) openReplies.delete(key);
  for (const body of [...activeGrowths]) if (!body.isConnected) cancelGrowth(body);

  // Observer targets are owned by the mounted replies. Detached rows can register again on mount.
  const mounted = [...document.querySelectorAll<HTMLElement>(REPLY_CONTENT)].filter(content => watchedReplies.has(content));
  observer?.disconnect();
  liveGrowth?.disconnect();
  watchedReplies = new WeakSet();
  mounted.forEach(observeReply);
});

/** What a visible Read more adds above the reply's row: turn-card.css `--reply-more-gap` (the row's margin-top, 0 without
 *  one), read from the styles rather than mirrored here. */
const moreGap = (reply: HTMLElement): number => parseFloat(getComputedStyle(reply).getPropertyValue('--reply-more-gap')) || 0;
/** Starts watching every reply under `root`, or under just the rows a redraw `added` (new ones only). Replies `defer`
 *  names (in rows far from the reader, out of layout) are left to the observer, which measures them as they lay out. */
export function watchReplies(root: ParentNode | readonly Node[], defer?: (content: Node) => boolean): void {
  measureReplies(root, defer, true).apply();
}
/** watchReplies in two halves, so a step lays out once: every read now, and `apply` for the writes, to run after the
 *  caller's own reads (the scroll it holds). `shift` is how much the writes change the replies' total height (px):
 *  a clamped reply gives up what runs past its clamp, and a shown Read more adds its row's gap. */
export function measureReplies(root: ParentNode | readonly Node[], defer?: (content: Node) => boolean, opening = false): { apply(): void; shift: number } {
  const found = 'querySelectorAll' in root ? [...root.querySelectorAll<HTMLElement>(REPLY_CONTENT)] : root.flatMap(node => node instanceof Element ? [...node.querySelectorAll<HTMLElement>(REPLY_CONTENT)] : []);
  const fresh = found.filter(content => !watchedReplies.has(content)), opened: HTMLElement[] = [];
  // Measure replies that affect an in-task scroll restore or card handoff. Read every height before writing a clamp.
  const saved = (defer ? fresh.filter(content => !defer(content)) : fresh).flatMap(content => {
    const reply = content.closest<HTMLElement>('.turn-card-reply'), body = content.parentElement;
    if (!reply || !body || reply.classList.contains('is-live') || !content.firstChild) return [];
    const transcript = observer && opening && !reply.hasAttribute('data-open') ? reply.closest<HTMLElement>('#transcript') : null;
    // A folded reply is measured once the open's own writes are done (a microtask, still before the frame), so its clamp
    // lands in the first layout. From the observer, it would resize rows the transcript's observer already measured in
    // that delivery (WebKit's "ResizeObserver loop" error). The host follows the new extent.
    if (transcript && isOpeningTranscript(transcript) && isFollowingTranscript(transcript)) { opened.push(content); return []; }
    return [{ reply, content, height: content.offsetHeight, limit: clampHeight(body) }];
  });
  // One style read for the batch, already resolved by the heights read above.
  let gap: number | undefined;
  const shift = saved.reduce((total, { reply, height, limit }) => {
    const overflow = overflows(height, limit), was = reply.hasAttribute('data-overflow');
    if (overflow === was) return total;
    const clamp = reply.hasAttribute('data-open') ? 0 : limit - height, more = gap ??= moreGap(reply);
    return total + (overflow ? clamp + more : -clamp - more);
  }, 0);
  return {
    shift,
    apply() {
      saved.forEach(({ reply, content, height, limit }) => syncOverflow(reply, content, height, limit));
      fresh.forEach(content => {
        if (!sizes.has(content)) sizes.set(content, -1);
        observeReply(content);
      });
      if (opened.length) queueMicrotask(() => {
        const read = opened.filter(content => content.isConnected).map(content => [content, content.offsetHeight, clampHeight(content.parentElement!)] as const);
        for (const [content, height, limit] of read) syncOverflow(content.closest<HTMLElement>('.turn-card-reply')!, content, height, limit);
      });
    },
  };
}

/** Clamps the saved reply holding `target` now, in the task its text was written (a long folded reply formatted as it
 *  nears the reader), rather than a frame later from the observer: the reply never lays out unclamped above the reader. */
export function syncReplyClamp(target: Element): void {
  const reply = target.closest<HTMLElement>('.turn-card-reply');
  const content = target.closest<HTMLElement>(REPLY_CONTENT) ?? reply?.querySelector<HTMLElement>(REPLY_CONTENT);
  const body = content?.parentElement;
  if (!reply || !content || !body || !content.isConnected || reply.classList.contains('is-live')) return;
  syncOverflow(reply, content, content.offsetHeight, clampHeight(body), true);
}

/** Read more shows only when the reply runs past the clamp by more than half a line. */
const overflows = (height: number, limit: number): boolean => height > limit + limit / REPLY_LINES / 2;
function syncOverflow(reply: HTMLElement, content: HTMLElement, height: number, limit: number, repainted = false): void {
  const resized = sizes.get(content) !== height;
  sizes.set(content, height);
  const overflow = overflows(height, limit);
  const changed = reply.hasAttribute('data-overflow') !== overflow;
  if (changed) reply.toggleAttribute('data-overflow', overflow);
  if (changed || ((resized || repainted) && overflow && !reply.hasAttribute('data-open'))) {
    syncCodeScrollIn(reply, true);
  }
  if (changed) {
    const button = reply.querySelector<HTMLButtonElement>(':scope > .turn-card-reply-row > .turn-card-more');
    if (button) button.hidden = !overflow;
  }
}

// A disclosure can move controls across the clamp even when the reply's measured height stays the same.
document.addEventListener('toggle', event => {
  if (!(event.target instanceof HTMLDetailsElement)) return;
  const reply = event.target.closest('.turn-card-reply[data-overflow]:not([data-open])');
  if (reply) syncCodeScrollIn(reply, true);
}, true);

/** A live body's hold or growth: the heights it runs between, and whether new text landed while it ran. */
type Growth = { animation: Animation; from: number; to: number; dirty: boolean };
const growths = new WeakMap<HTMLElement, Growth>();
const activeGrowths = new Set<HTMLElement>();
/** Long enough to cover the frame the held text lays out in (a pending animation sits at its start until that frame). */
const HOLD_MS = 100;

function cancelGrowth(body: HTMLElement): void {
  const growth = growths.get(body);
  activeGrowths.delete(body);
  if (!growth) return;
  growths.delete(body);
  growth.animation.cancel();
}

function cancelActiveGrowths(): void {
  for (const body of [...activeGrowths]) cancelGrowth(body);
}

onTypingStart(cancelActiveGrowths);

/** Animates a live body's height from `from` to `to` as its one growth, replacing the previous one. The live body clips
 *  vertically at all times (turn-card.css `overflow-y:clip`), so a growth toggles no overflow: writing `overflow:hidden`
 *  per hold made and dropped a scroll container, and so a layer, with every streamed chunk. */
function startGrowth(body: HTMLElement, from: number, to: number, duration: number, easing: string): void {
  const previous = growths.get(body);
  const animation = releaseOnEnd(animateMotion(body, [{ height: `${from}px` }, { height: `${to}px` }], { duration, easing }));
  const growth: Growth = { animation, from, to, dirty: false };
  growths.set(body, growth);
  activeGrowths.add(body);
  previous?.animation.cancel();
  const end = (event: Event): void => {
    if (growths.get(body) !== growth) return;
    // Text that landed while it ran and has not laid out yet keeps the body where this growth ended.
    if (event.type === 'finish' && growth.dirty && body.isConnected && !still() && !typingRecently()) { startGrowth(body, to, to, HOLD_MS, 'linear'); return; }
    growths.delete(body);
    activeGrowths.delete(body);
  };
  animation.addEventListener('finish', end);
  animation.addEventListener('cancel', end);
}
/** Holds a live body at the height it was last measured at while new text lays out inside it. */
function hold(body: HTMLElement, height: number): void { startGrowth(body, height, height, HOLD_MS, 'linear'); }
/** A streaming reply grows from where it is painted to its new height, so appended lines never jump in. Where it is
 *  comes from the running hold or growth's own timing, never from layout. */
function grow(body: HTMLElement, after: number): void {
  const growth = growths.get(body);
  if (!growth) return;
  const progress = growth.animation.effect?.getComputedTiming().progress;
  const from = progress === null || progress === undefined ? growth.to : growth.from + (growth.to - growth.from) * progress;
  startGrowth(body, from, after, GROW_MS, EASE_OUT);
}

let collapsed: ((shrink: number, timing?: EffectTiming) => void) | undefined;
/** main.ts keeps a closing reply's top in place near the end of the thread (`shrink` px, on `timing`; none when instant). */
export function onReplyCollapse(handler: typeof collapsed): void { collapsed = handler; }

function toggleReply(reply: HTMLElement): void {
  const body = reply.querySelector<HTMLElement>('.turn-card-reply-body'), button = reply.querySelector<HTMLButtonElement>('.turn-card-more');
  if (!body || !button) return;
  const key = reply.dataset.replyKey ?? '', open = !reply.hasAttribute('data-open');
  const from = body.getBoundingClientRect().height;
  body.getAnimations().forEach(animation => animation.cancel());
  // Measured and handed to main.ts before the attribute changes, so no layout read sees the clamped reply without its room.
  const to = open ? body.scrollHeight : clampHeight(body), quiet = still();
  if (!open) collapsed?.(from - to, quiet ? undefined : { duration: READ_MS, easing: EASE_OUT });
  reply.toggleAttribute('data-open', open);
  syncCodeScrollIn(reply, true);
  if (open) openReplies.add(key); else openReplies.delete(key);
  button.setAttribute('aria-expanded', String(open));
  button.textContent = open ? 'Show less' : 'Read more';
  // The transcript stops following the bottom on this click (main.ts), so the reply's top stays where it is;
  // the view moves only to keep a collapsed reply's button in sight.
  const settle = () => {
    body.style.overflow = '';
    if (!open) {
      if (!quiet) syncCodeScrollIn(reply, true);
      button.scrollIntoView({ block: 'nearest' });
    }
  };
  if (quiet) { settle(); return; }
  body.style.overflow = 'hidden';
  const animation = releaseOnEnd(animateMotion(body, [{ maxHeight: `${from}px` }, { maxHeight: `${to}px` }], { duration: READ_MS, easing: EASE_OUT }));
  animation.onfinish = settle;
  animation.oncancel = () => { if (prefersReducedMotion()) settle(); };
}

document.addEventListener('click', event => {
  const button = (event.target as Element | null)?.closest?.('.turn-card-more');
  const reply = button?.closest<HTMLElement>('.turn-card-reply');
  if (reply) toggleReply(reply);
});

/** The reply the reader just watched stream stays at its full height when the saved card takes over. */
export function keepReplyOpen(reply: HTMLElement): void {
  openReplies.add(reply.dataset.replyKey ?? '');
  if (!reply.hasAttribute('data-open')) {
    reply.setAttribute('data-open', '');
    syncCodeScrollIn(reply, true);
  }
  const button = reply.querySelector<HTMLButtonElement>('.turn-card-more');
  if (button) { button.setAttribute('aria-expanded', 'true'); button.textContent = 'Show less'; }
}

/** At the end of a run the saved card replaces the live one in the same task: it eases from the live card's
 * height (`from`) to its own, so the footer folds in under the reply and nothing above it jumps. */
export function bridgeCard(card: HTMLElement, from: number): EffectTiming | undefined {
  if (still() || from <= 0) return;
  const to = card.getBoundingClientRect().height;
  fadeInFoot(card);
  if (Math.abs(to - from) < 1) return;
  card.style.overflow = 'clip';
  // Ramp the footer in gently across uneven frame intervals. The room follows the same curve.
  const duration = Math.min(BRIDGE_MAX_MS, Math.max(400, Math.abs(to - from) * 3.6));
  const timing = { duration, easing: EASE_IN_OUT };
  const animation = releaseOnEnd(animateMotion(card, [{ height: `${from}px` }, { height: `${to}px` }], timing));
  animation.onfinish = animation.oncancel = () => { card.style.overflow = ''; };
  return timing;
}

/** A saved card whose open trace folds at the handoff starts at the live card's height and closes with the fold
 * (`timing`), so its bottom never steps; anything taller than the card is clipped until the fold catches up. */
export function holdCard(card: HTMLElement, from: number, to: number, timing: EffectTiming): void {
  if (still() || from <= 0 || Math.abs(from - to) < 1) return;
  card.style.overflow = 'clip';
  const animation = releaseOnEnd(animateMotion(card, [{ height: `${from}px` }, { height: `${to}px` }], { duration: timing.duration, easing: timing.easing }));
  animation.onfinish = animation.oncancel = () => { card.style.overflow = ''; };
}

/** The footer arrives FOOT_DELAY_MS into the card's fold, so the two overlap rather than run one after the other. */
const FOOT_DELAY_MS = 60;
export function fadeInFoot(card: HTMLElement): void {
  if (still()) return;
  const foot = card.querySelector<HTMLElement>(':scope > .turn-card-foot');
  if (foot) releaseOnEnd(animateMotion(foot, [{ opacity: 0 }, { opacity: 1 }], { duration: FOOT_MS, delay: FOOT_DELAY_MS, easing: 'ease-out', fill: 'backwards' }));
}

/** Fade the byline as the skeleton retires. The streaming text itself can grow very tall in that frame. */
export function fadeInReply(element: HTMLElement): void {
  const meta = element.querySelector('.message-meta');
  if (!still() && meta) releaseOnEnd(animateMotion(meta, [{ opacity: 0 }, { opacity: 1 }], { duration: GROW_MS, easing: 'ease-out' }));
}
