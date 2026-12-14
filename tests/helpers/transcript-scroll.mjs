import { registerHooks } from 'node:module';
import { parseMarkdown, renderMarkdown } from '../../src/enriched-markdown.ts';

/* decideScrollTransition */

/** A transcript 1000px tall in a 400px viewport (maxTop 600), pinned at the bottom unless overridden. */
export const at = overrides => ({ top: 600, lastTop: 600, scrollHeight: 1000, clientHeight: 400, stickToBottom: true, resumeFollow: true, programmatic: false, ...overrides });

/* shouldWheelRestick */

/** A released reader at the end (gap 0), 1s after their last upward wheel, with nothing accumulated. */
export const wheel = overrides => ({ deltaY: 40, now: 2000, lastUpwardWheelAt: 1000, downAccum: 0, gap: 0, stickToBottom: false, ...overrides });

/* restoreScrollTop */

/** A scroller that clamps scrollTop to its extent and, with `round`, to whole pixels (as WKWebView does). */
export function fakeScroller({ scrollHeight = 10000, clientHeight = 500, top = 0, round = false } = {}) {
  let scrollTop = top;
  return {
    scrollHeight, clientHeight,
    get scrollTop() { return scrollTop; },
    set scrollTop(value) {
      const clamped = Math.max(0, Math.min(this.scrollHeight - this.clientHeight, value));
      scrollTop = round ? Math.round(clamped) : clamped;
    },
  };
}

/* captureTranscriptAnchor, in an engine that claims overflow-anchor but does not anchor (WebKit 26) */

/** A transcript of stacked rows (heights in px) in a 500px viewport at y=0; scrollTop never moves by itself. */
export function fakeTranscript(heights, top = 0) {
  let scrollTop = top;
  const rows = [];
  const rowOf = (id, height) => {
    const row = {
      id, height,
      matches: () => true,
      querySelectorAll: () => [],
      querySelector: () => null,
      hasAttribute: name => name === 'data-message-id',
      getAttribute: () => id,
      getClientRects: () => [1],
      getBoundingClientRect() {
        const y = rows.slice(0, rows.indexOf(row)).reduce((sum, r) => sum + r.height, 0) - scrollTop;
        return { top: y, bottom: y + row.height, height: row.height };
      },
    };
    return row;
  };
  heights.forEach((height, index) => rows.push(rowOf(`m${index}`, height)));
  const transcript = {
    rows, rowOf,
    get children() { return rows; },
    get scrollHeight() { return rows.reduce((sum, r) => sum + r.height, 0); },
    clientHeight: 500,
    get scrollTop() { return scrollTop; },
    set scrollTop(value) { scrollTop = Math.max(0, Math.min(this.scrollHeight - this.clientHeight, value)); },
    getBoundingClientRect: () => ({ top: 0, bottom: 500, height: 500 }),
    querySelector: selector => rows.find(row => selector === `[data-message-id="${row.id}"]`) ?? null,
  };
  return transcript;
}

export function withLyingWebKit(run) {
  const saved = { CSS: globalThis.CSS, getComputedStyle: globalThis.getComputedStyle };
  globalThis.CSS = { supports: () => true, escape: value => value };
  globalThis.getComputedStyle = () => ({ height: '500px', scrollPaddingTop: '0px' });
  try { run(); } finally { Object.assign(globalThis, saved); }
}

/* canNestedScrollerConsume */

export const element = (props = {}) => ({ nodeType: 1, parentNode: null, overflowY: 'visible', scrollTop: 0, scrollHeight: 100, clientHeight: 100, ...props });

export function withComputedStyle(run) {
  const previous = globalThis.getComputedStyle;
  globalThis.getComputedStyle = node => ({ overflowY: node.overflowY });
  try { return run(); } finally { if (previous) globalThis.getComputedStyle = previous; else delete globalThis.getComputedStyle; }
}

/** boundary > block (a scrolling code block: 1000 tall in 200) > line > text. */
export function nested(blockProps = {}) {
  const boundary = element({ overflowY: 'auto', scrollHeight: 5000, clientHeight: 500, scrollTop: 300 });
  const block = element({ parentNode: boundary, overflowY: 'auto', scrollHeight: 1000, clientHeight: 200, ...blockProps });
  const line = element({ parentNode: block });
  const text = { nodeType: 3, parentNode: line };
  return { boundary, block, line, text };
}

/* createSmoothScroller */

/** A controllable clock and animation frame queue; `frame(ms)` advances the clock and runs one frame. */
export function animationHarness(t, { reduced = false } = {}) {
  let clock = 1000, nextId = 1;
  const frames = new Map();
  const saved = {
    raf: globalThis.requestAnimationFrame, caf: globalThis.cancelAnimationFrame, matchMedia: globalThis.matchMedia,
    now: Object.getOwnPropertyDescriptor(performance, 'now'),
  };
  globalThis.requestAnimationFrame = callback => { const id = nextId++; frames.set(id, callback); return id; };
  globalThis.cancelAnimationFrame = id => { frames.delete(id); };
  globalThis.matchMedia = query => ({ matches: reduced && query.includes('reduce') });
  performance.now = () => clock;
  t.after(() => {
    for (const [name, value] of [['requestAnimationFrame', saved.raf], ['cancelAnimationFrame', saved.caf], ['matchMedia', saved.matchMedia]]) {
      if (value) globalThis[name] = value; else delete globalThis[name];
    }
    if (saved.now) Object.defineProperty(performance, 'now', saved.now); else delete performance.now;
  });
  return {
    pending: () => frames.size,
    frame(ms = 16) {
      clock += ms;
      const queued = [...frames.entries()];
      frames.clear();
      for (const [, callback] of queued) callback(clock);
    },
    /** Runs frames until none is queued (or `limit`), answering how many ran. */
    run(ms = 16, limit = 200) { let count = 0; while (frames.size && count < limit) { this.frame(ms); count++; } return count; },
  };
}

export function recorder() {
  const steps = [], active = [], done = [];
  return { steps, active, done, options: { onStep: top => steps.push(top), onActiveChange: value => active.push(value) }, onDone: landed => done.push(landed) };
}

/* Code-scroll sync: batched read/write phases and immediate detached-node unobserve */

export async function loadCodeScrollModules() {
  const hooks = registerHooks({
    resolve: (name, context, next) => next(/^\.\/[\w-]+$/.test(name) ? `${name}.ts` : name, context),
    load: (url, context, next) => url.endsWith('.css') ? { format: 'module', source: '', shortCircuit: true } : next(url, context),
  });
  try {
    const [dom, win, view] = await Promise.all([
      import('../../src/dom.ts'),
      import('../../src/transcript-window.ts'),
      import('../../src/transcript-view.ts'),
    ]);
    return { dom, win, view };
  } finally {
    hooks.deregister();
  }
}

export const renderMd4c = async value => renderMarkdown(await parseMarkdown(value));
