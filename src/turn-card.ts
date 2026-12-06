/** One card per agent turn: a header (the step sentence or the turn's summary, and the elapsed time)
 * that opens the trace, an inner card with the latest reply (clamped to REPLY_LINES with Read more),
 * and a footer with the turn's changes. Markup is composed in main.ts; this module owns the reply's
 * clamp, its live growth and the footer's arrival, all with the Web Animations API (the trace is the
 * one surface allowed richer choreography) and instant under reduced motion or before first paint. */
import { escape } from './dom.ts';
import { preserveTranscriptPosition } from './transcript-scroll.ts';
import { formatDuration } from './turn-activity.ts';
import { animateMotion, prefersReducedMotion } from './reduced-motion';
import './turn-card.css';

export const REPLY_LINES = 6;
/** The thread's line height (styles.css: `.after-trace>.message-content`), so the clamp lands on a line. */
const LINE_HEIGHT = 1.6;
const READ_MS = 180;
const GROW_MS = 160;
const FOLD_MS = 180;
const EASE_OUT = 'cubic-bezier(.22,1,.36,1)';
const EASE_IN_OUT = 'cubic-bezier(.45,0,.2,1)';
const BRIDGE_MAX_MS = 480;
/** The footer's arrival: its fade, and its row's height (with whatever the held live card gives back) on a longer ease-out. */
const FOOT_MS = 160;
const FOOT_GROW_MS = 220;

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
const resizeCleanup = new MutationObserver(() => {
  for (const content of pendingResizes.keys()) {
    if (!content.isConnected) pendingResizes.delete(content);
  }
  if (pendingResizes.size || resizeFrame === undefined) return;
  cancelAnimationFrame(resizeFrame);
  resizeFrame = undefined;
  resizeCleanup.disconnect();
});
const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(entries => {
  for (const entry of entries) {
    if (entry.target.isConnected) pendingResizes.set(entry.target, entry);
  }
  if (!pendingResizes.size || resizeFrame !== undefined) return;
  resizeCleanup.observe(document, { childList: true, subtree: true });
  // Changing the clamp or starting a growth animation during ResizeObserver delivery can trigger a loop warning.
  resizeFrame = requestAnimationFrame(applyReplyResizes);
});

function applyReplyResizes(): void {
  resizeFrame = undefined;
  resizeCleanup.disconnect();
  // All reads, then all writes: one write between two reads would recalculate the whole thread's style for each reply.
  const measured = [...pendingResizes.values()].flatMap(entry => {
    const content = entry.target as HTMLElement, reply = content.closest<HTMLElement>('.turn-card-reply');
    const body = content.parentElement;
    if (!reply || !body || !content.isConnected) return [];
    const live = reply.classList.contains('is-live');
    // The observer's own size: reading offsetHeight here would force a layout per batch of replies.
    const box = entry.borderBoxSize?.[0], height = box ? Math.round(box.blockSize) : content.offsetHeight;
    return [{ content, reply, body, live, height, limit: live ? 0 : clampHeight(body) }];
  });
  pendingResizes.clear();
  const restores = holdClampChanges(measured);
  for (const { content, reply, height, live, limit } of measured) {
    sizes.set(content, height);
    // A live reply's growth starts from liveGrowth, before layout. Writing a height here, during delivery, would resize
    // the transcript's observed rows after they were measured; anything else that resizes a live reply (width, an image)
    // is only recorded, so its body never steps back to an old height.
    if (!live) syncOverflow(reply, height, limit);
  }
  restores.forEach(restore => restore());
}
/** A live reply's text lands in a task or frame callback; this runs right after it, before style and layout, so its body
 *  starts growing from the painted height in the very frame the new text first lays out: the height only ever moves on. */
const liveGrowth = typeof MutationObserver === 'undefined' ? undefined : new MutationObserver(records => {
  const contents = new Set<HTMLElement>();
  for (const { target } of records) {
    const content = (target instanceof Element ? target : target.parentElement)?.closest<HTMLElement>(REPLY_CONTENT);
    if (content?.isConnected && content.parentElement && content.closest('.turn-card-reply.is-live')) contents.add(content);
  }
  if (!contents.size) return;
  // One layout for the batch, then the writes.
  const measured = [...contents].map(content => ({ content, body: content.parentElement!, height: Math.round(content.offsetHeight) }));
  for (const { content, body, height } of measured) {
    const before = sizes.get(content);
    if (before === undefined || before === height) continue;
    sizes.set(content, height);
    grow(body, before, height);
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
    if (scroller) scrollers.add(scroller);
  }
  return [...scrollers].map(scroller => preserveTranscriptPosition(scroller));
}

const REPLY_CONTENT = '.turn-card-reply-content';
/** What a visible Read more adds above the reply's row: turn-card.css `--reply-more-gap` (the row's margin-top, 0 without
 *  one), read from the styles rather than mirrored here. */
const moreGap = (reply: HTMLElement): number => parseFloat(getComputedStyle(reply).getPropertyValue('--reply-more-gap')) || 0;
/** Starts watching every reply under `root`, or under just the rows a redraw `added` (new ones only). Replies `defer`
 *  names (in rows far from the reader, out of layout) are left to the observer, which measures them as they lay out. */
export function watchReplies(root: ParentNode | readonly Node[], defer?: (content: Node) => boolean): void {
  measureReplies(root, defer).apply();
}
/** watchReplies in two halves, so a step lays out once: every read now, and `apply` for the writes, to run after the
 *  caller's own reads (the scroll it holds). `shift` is how much the writes change the replies' total height (px):
 *  a clamped reply gives up what runs past its clamp, and a shown Read more adds its row's gap. */
export function measureReplies(root: ParentNode | readonly Node[], defer?: (content: Node) => boolean): { apply(): void; shift: number } {
  const found = 'querySelectorAll' in root ? [...root.querySelectorAll<HTMLElement>(REPLY_CONTENT)] : root.flatMap(node => node instanceof Element ? [...node.querySelectorAll<HTMLElement>(REPLY_CONTENT)] : []);
  const fresh = found.filter(content => !sizes.has(content));
  // A saved reply is clamped in the task it is drawn, never one frame late from the observer: read every height, then write.
  const saved = (defer ? fresh.filter(content => !defer(content)) : fresh).flatMap(content => {
    const reply = content.closest<HTMLElement>('.turn-card-reply'), body = content.parentElement;
    return reply && body && !reply.classList.contains('is-live') ? [{ reply, height: content.offsetHeight, limit: clampHeight(body) }] : [];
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
      saved.forEach(({ reply, height, limit }) => syncOverflow(reply, height, limit));
      fresh.forEach(content => {
        sizes.set(content, -1);
        observer?.observe(content);
        if (content.closest('.turn-card-reply.is-live')) liveGrowth?.observe(content, LIVE_MUTATIONS);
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
  const height = content.offsetHeight;
  sizes.set(content, height);
  syncOverflow(reply, height, clampHeight(body));
}

/** Read more shows only when the reply runs past the clamp by more than half a line. */
const overflows = (height: number, limit: number): boolean => height > limit + limit / REPLY_LINES / 2;
function syncOverflow(reply: HTMLElement, height: number, limit: number): void {
  const overflow = overflows(height, limit);
  if (reply.hasAttribute('data-overflow') !== overflow) reply.toggleAttribute('data-overflow', overflow);
  const button = reply.querySelector<HTMLButtonElement>(':scope > .turn-card-reply-row > .turn-card-more');
  if (button && button.hidden === overflow) button.hidden = !overflow;
}

/** A streaming reply grows from where it is to its new height, so appended lines never jump in. */
function grow(body: HTMLElement, before: number, after: number): void {
  if (still() || before < 0) return;
  const running = body.getAnimations().length > 0, from = running ? body.getBoundingClientRect().height : before;
  body.getAnimations().forEach(animation => animation.cancel());
  body.style.overflow = 'hidden';
  const animation = animateMotion(body, [{ height: `${from}px` }, { height: `${after}px` }], { duration: GROW_MS, easing: EASE_OUT });
  animation.onfinish = () => { body.style.overflow = ''; };
  animation.oncancel = () => { if (prefersReducedMotion()) body.style.overflow = ''; };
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
  if (open) openReplies.add(key); else openReplies.delete(key);
  button.setAttribute('aria-expanded', String(open));
  button.textContent = open ? 'Show less' : 'Read more';
  // The transcript stops following the bottom on this click (main.ts), so the reply's top stays where it is;
  // the view moves only to keep a collapsed reply's button in sight.
  const settle = () => { body.style.overflow = ''; if (!open) button.scrollIntoView({ block: 'nearest' }); };
  if (quiet) { settle(); return; }
  body.style.overflow = 'hidden';
  const animation = animateMotion(body, [{ maxHeight: `${from}px` }, { maxHeight: `${to}px` }], { duration: READ_MS, easing: EASE_OUT });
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
  reply.setAttribute('data-open', '');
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
  // The footer alone grows in under its fade (FOOT_GROW_MS); a long fold (an open trace closing) takes a little longer on a
  // gentler curve, so it never lurches. The timing is returned so main.ts can ease the room under the card with it.
  const distance = Math.abs(to - from);
  // Either curve keeps the edge under ~16 px a frame: ease-out starts at ~4.5× its mean speed, the in-out peaks at ~2.2×.
  // Past ~40 px (a footer row) the edge ramps in on the in-out curve over at least 260 ms, so its first frame is a few px, not 8–14.
  const gentle = distance > 40;
  const duration = gentle ? Math.min(BRIDGE_MAX_MS, Math.max(260, distance * 2.2)) : Math.max(FOOT_GROW_MS, distance * 4.6);
  const timing = { duration, easing: gentle ? EASE_IN_OUT : EASE_OUT };
  const animation = animateMotion(card, [{ height: `${from}px` }, { height: `${to}px` }], timing);
  animation.onfinish = animation.oncancel = () => { card.style.overflow = ''; };
  return timing;
}

/** A saved card whose open trace folds at the handoff starts at the live card's height and closes with the fold
 * (`timing`), so its bottom never steps; anything taller than the card is clipped until the fold catches up. */
export function holdCard(card: HTMLElement, from: number, to: number, timing: EffectTiming): void {
  if (still() || from <= 0 || Math.abs(from - to) < 1) return;
  card.style.overflow = 'clip';
  const animation = animateMotion(card, [{ height: `${from}px` }, { height: `${to}px` }], { duration: timing.duration, easing: timing.easing });
  animation.onfinish = animation.oncancel = () => { card.style.overflow = ''; };
}

/** The footer arrives FOOT_DELAY_MS into the card's fold, so the two overlap rather than run one after the other. */
const FOOT_DELAY_MS = 60;
export function fadeInFoot(card: HTMLElement): void {
  if (still()) return;
  const foot = card.querySelector<HTMLElement>(':scope > .turn-card-foot');
  if (foot) animateMotion(foot, [{ opacity: 0 }, { opacity: 1 }], { duration: FOOT_MS, delay: FOOT_DELAY_MS, easing: 'ease-out', fill: 'backwards' });
}

/** The first text replaces the skeleton with a soft fade. */
export function fadeInReply(element: HTMLElement): void {
  if (!still()) animateMotion(element, [{ opacity: 0 }, { opacity: 1 }], { duration: GROW_MS, easing: 'ease-out' });
}
