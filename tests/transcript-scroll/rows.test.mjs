import test from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { MIN_SLICE_WEIGHT, MORE_TURNS, PREFETCH_TURNS, PREFETCH_VIEWPORTS, ROWS_MARGIN, ROW_BUDGET, SLICE_MS_PER_WEIGHT, STEP_SLICE_MS, TRIM_SLACK, learnSliceCost, olderMargin, sliceWeight, trimCount } from '../../src/transcript-rows.ts';
import { loadCodeScrollModules } from '../helpers/transcript-scroll.mjs';

/* Older turns join ahead of the reader (A11 long-thread scrolling): the margin grows with the viewport. */

test('older turns join at least ROWS_MARGIN, or three viewports, above the reader', () => {
  assert.equal(PREFETCH_VIEWPORTS, 3);
  assert.equal(olderMargin(400), ROWS_MARGIN, 'a short viewport keeps the fixed margin');
  assert.equal(olderMargin(900), 2700, 'a tall one reaches three viewport heights ahead');
  assert.equal(olderMargin(0), ROWS_MARGIN, 'a pane not laid out falls back to the fixed margin');
  assert.equal(olderMargin(Number.NaN), ROWS_MARGIN);
  assert.equal(PREFETCH_TURNS, MORE_TURNS * 2, 'the next page is fetched while two steps are still in memory');
});

test('a trim keeps the reader beyond the margin a step would draw back at once', () => {
  // Rows 200px apart, the reader 4000px down: the default margin keeps rows within ROWS_MARGIN + TRIM_SLACK.
  const tops = Array.from({ length: 21 }, (_, index) => index * 200);
  const near = trimCount(tops, 20, 4000);
  const wide = trimCount(tops, 20, 4000, undefined, olderMargin(900));
  assert.ok(4000 - tops[near] > ROWS_MARGIN + TRIM_SLACK, 'the default margin');
  assert.ok(4000 - tops[wide] > olderMargin(900) + TRIM_SLACK, 'a viewport-sized margin keeps more above the reader');
  assert.ok(wide < near);
});

test('detached transcript rows stay within the shared row budget', async () => {
  // Match Vite's local TypeScript resolution and ignore Find's stylesheet in Node.
  const hooks = registerHooks({
    resolve: (name, context, next) => next(/^\.\/[\w-]+$/.test(name) ? `${name}.ts` : name, context),
    load: (url, context, next) => url.endsWith('.css') ? { format: 'module', source: '', shortCircuit: true } : next(url, context),
  });
  const { leftRowsCache } = await import('../../src/transcript-view.ts').finally(() => hooks.deregister());
  const cache = leftRowsCache();
  const thread = (size) => ({
    rows: Array.from({ length: size }, () => ({ html: '', nodes: [{ parentNode: null }] })),
    trimmed: new Map(), keys: [],
  });
  const older = thread(70), middle = thread(50), latest = thread(70);
  cache.keep('older', older);
  cache.keep('middle', middle);
  cache.keep('oversized', thread(121));
  assert.equal(cache.take('oversized'), undefined);
  assert.equal(cache.take('older'), older, 'an oversized entry leaves existing entries intact');
  cache.keep('older', older);
  cache.keep('latest', latest);
  assert.equal(cache.take('middle'), undefined, 'the oldest thread is evicted when the shared budget is exceeded');
  assert.equal(cache.take('older'), undefined, 'eviction continues until the total fits');
  assert.equal(cache.take('latest'), latest);
  cache.keep('latest', latest);
  cache.keep('middle', middle);
  assert.equal(cache.take('latest'), latest, 'threads can use the entire shared budget');
  assert.equal(cache.take('middle'), middle);
});

/* A reader's step up lands a slice per frame (A11: no frame of a scroll carries a whole step). */

test('a slice takes what STEP_SLICE_MS buys at the measured cost, within the step budget and never below the floor', () => {
  assert.ok(STEP_SLICE_MS <= 8, 'a slice leaves most of a 16.7 ms frame to the scroll itself');
  assert.equal(sliceWeight(SLICE_MS_PER_WEIGHT), Math.floor(STEP_SLICE_MS / SLICE_MS_PER_WEIGHT), 'the first slice uses the default estimate');
  assert.equal(sliceWeight(0.01), ROW_BUDGET, 'a fast machine draws the whole step in one slice');
  assert.equal(sliceWeight(50), MIN_SLICE_WEIGHT, 'a slow one still makes progress every frame');
  assert.equal(sliceWeight(0), ROW_BUDGET, 'no measurement yet: the step budget');
  assert.equal(sliceWeight(Number.NaN), ROW_BUDGET);
  assert.equal(sliceWeight(50, 2), 2, 'the floor never exceeds the step budget');
});

test('the slice cost follows what slices measured, ignoring readings that cannot be costs', () => {
  assert.equal(learnSliceCost(0.4, 20, 10), (0.4 + 2) / 2, 'a slow slice raises the estimate');
  assert.equal(learnSliceCost(2, 1, 10), (2 + 0.1) / 2, 'a fast one lowers it');
  assert.equal(learnSliceCost(0.4, 6, 0), (0.4 + 6) / 2, 'a weightless slice counts as one unit');
  assert.equal(learnSliceCost(0.4, Number.NaN, 4), 0.4);
  assert.equal(learnSliceCost(0.4, -1, 4), 0.4, 'a clock that went back is not a cost');
  // A run of 30 ms slices of weight 10 (3 ms a unit) shrinks the next slices to the floor; 1 ms slices grow them back.
  let cost = SLICE_MS_PER_WEIGHT;
  for (let slice = 0; slice < 8; slice++) cost = learnSliceCost(cost, 30, 10);
  assert.equal(sliceWeight(cost), MIN_SLICE_WEIGHT);
  for (let slice = 0; slice < 8; slice++) cost = learnSliceCost(cost, 1, 10);
  assert.equal(sliceWeight(cost), ROW_BUDGET, 'slices grow back to the whole step');
});

test('showOlder flushes a parked pendingStep immediately when deferCommit turns false (during slicing and before slicing)', async t => {
  const frames = [];
  let nextFrame = 1;
  class FakeNode {
    constructor(html) {
      this.html = html;
      this.parentNode = null;
      this.isConnected = false;
    }
    contains() { return false; }
  }
  const saved = {
    document: globalThis.document,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
    IntersectionObserver: globalThis.IntersectionObserver,
  };
  delete globalThis.IntersectionObserver;
  globalThis.requestAnimationFrame = cb => { const id = nextFrame++; frames.push({ id, cb }); return id; };
  globalThis.cancelAnimationFrame = id => {
    const idx = frames.findIndex(entry => entry.id === id);
    if (idx >= 0) frames.splice(idx, 1);
  };
  globalThis.document = {
    createElement(tag) {
      assert.equal(tag, 'template');
      let raw = '';
      return {
        set innerHTML(value) { raw = value; },
        get innerHTML() { return raw; },
        get content() { return { childNodes: [new FakeNode(raw)] }; },
      };
    },
    createDocumentFragment() {
      const nodes = [];
      return {
        childNodes: nodes,
        append(...items) { nodes.push(...items); },
      };
    },
  };

  const { view } = await loadCodeScrollModules();
  t.after(() => {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  });

  const flushPaint = async () => {
    const batch = frames.splice(0);
    for (const { cb } of batch) cb(performance.now());
    await new Promise(resolve => setTimeout(resolve, 0));
  };

  const makeScroller = () => {
    const children = [];
    const scroller = {
      scrollTop: 400,
      clientHeight: 600,
      get scrollHeight() { return children.length * 200; },
      get firstChild() { return children[0] ?? null; },
      insertBefore(fragment, anchor) {
        const at = anchor ? children.indexOf(anchor) : children.length;
        const idx = at < 0 ? children.length : at;
        for (const node of fragment.childNodes) { node.parentNode = scroller; node.isConnected = true; }
        children.splice(idx, 0, ...fragment.childNodes);
      },
      children,
    };
    return scroller;
  };

  // Case 1: parked mid-slice during prependInSlices.
  {
    const scroller = makeScroller();
    const turns = Array.from({ length: 30 }, (_, i) => ({ id: `m${i}` }));
    const ids = turns.map(turn => [turn.id]);
    let defer = false;
    const errors = [];
    const tv = view.mountTranscriptView({
      scroller,
      openId: () => 's1',
      drawsWhole: () => false,
      elsewhere: () => false,
      visible: () => true,
      savedTurns: () => turns,
      turnIds: turn => [turn.id],
      messagesOf: () => [],
      markup: () => turn => `<article>${turn.id}</article>`,
      captureViews: () => undefined,
      restoreViews: () => {},
      prepare: () => new Map(),
      redrawRow: row => row,
      rowsChanged: () => {},
      watch: () => ({ apply() {}, shift: 0 }),
      placed: () => {},
      trimBlocked: () => true,
      findInput: () => null,
      findCount: () => 0,
      prepareCounts: () => undefined,
      deferredReplies: () => [],
      paintDeferred: () => {},
      deferCommit: () => defer,
      fetchOlder: () => {},
      report: error => errors.push(error),
    });

    const initialRows = turns.slice(20).map(turn => {
      const node = new FakeNode(`<article>${turn.id}</article>`);
      node.parentNode = scroller;
      node.isConnected = true;
      scroller.children.push(node);
      return { html: node.html, nodes: [node] };
    });
    tv.view = { sessionId: 's1', first: 'm20', ids, turns, rows: initialRows, trimmed: new Map() };

    // Start slicing (20 undrawn turns > first slice weight 15, so slice 1 lands 15 turns and schedules slice 2).
    assert.equal(tv.showOlder(), true);
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.equal(tv.view.first, 'm5', 'first slice drew turns 5..19');

    // Gesture activates before slice 2 runs: slice 2 parks into pendingStep while slicing stays active.
    defer = true;
    await flushPaint();
    assert.equal(tv.view.first, 'm5', 'slice 2 stayed parked while deferCommit is true');

    // Reader enters top runway (deferCommit turns false) and scroll handler calls showOlder().
    defer = false;
    scroller.scrollTop = 100;
    assert.equal(tv.showOlder(), true);
    assert.equal(tv.view.first, null, 'showOlder flushed parked slicing pendingStep immediately without waiting for idle');
    assert.equal(tv.view.rows.length, 30);
    assert.deepEqual(errors, []);
  }

  // Case 2: parked before slicing begins (after stepWhenFormatted), must flush without re-entering stepWhenFormatted.
  await t.test('repeated showOlder calls reuse the parked step until the gesture ends', async () => {
    const scroller = makeScroller();
    const turns = Array.from({ length: 16 }, (_, i) => ({ id: `t${i}` }));
    const ids = turns.map(turn => [turn.id]);
    let defer = true, messagesCalls = 0;
    const errors = [];
    const tv = view.mountTranscriptView({
      scroller,
      openId: () => 's2',
      drawsWhole: () => false,
      elsewhere: () => false,
      visible: () => true,
      savedTurns: () => turns,
      turnIds: turn => [turn.id],
      messagesOf: () => { messagesCalls++; return []; },
      markup: () => turn => `<article>${turn.id}</article>`,
      captureViews: () => undefined,
      restoreViews: () => {},
      prepare: () => new Map(),
      redrawRow: row => row,
      rowsChanged: () => {},
      watch: () => ({ apply() {}, shift: 0 }),
      placed: () => {},
      trimBlocked: () => true,
      findInput: () => null,
      findCount: () => 0,
      prepareCounts: () => undefined,
      deferredReplies: () => [],
      paintDeferred: () => {},
      deferCommit: () => defer,
      fetchOlder: () => {},
      report: error => errors.push(error),
    });

    const initialRows = turns.slice(10).map(turn => {
      const node = new FakeNode(`<article>${turn.id}</article>`);
      node.parentNode = scroller;
      node.isConnected = true;
      scroller.children.push(node);
      return { html: node.html, nodes: [node] };
    });
    tv.view = { sessionId: 's2', first: 't10', ids, turns, rows: initialRows, trimmed: new Map() };

    assert.equal(tv.showOlder(), true);
    await new Promise(resolve => setTimeout(resolve, 0));
    assert.equal(messagesCalls, 1);
    assert.equal(tv.view.first, 't10', 'step stayed parked while deferCommit is true');

    for (let frame = 0; frame < 3; frame++) {
      assert.equal(tv.showOlder(), true);
      await new Promise(resolve => setTimeout(resolve, 0));
    }
    assert.equal(messagesCalls, 1, 'a parked step did not request another formatting pass');
    assert.equal(tv.view.first, 't10', 'no rows were drawn while the gesture was active');

    defer = false;
    scroller.scrollTop = 120;
    assert.equal(tv.showOlder(), true);
    assert.equal(messagesCalls, 1, 'showOlder flushed parked pendingStep without re-entering stepWhenFormatted');
    assert.equal(tv.view.first, null, 'parked step committed immediately');
    assert.equal(tv.view.rows.length, 16);
    assert.deepEqual(errors, []);
  });
});

test('skipFarRows defers off-screen above-viewport reveals during deferAboveReveal, reveals near/below rows immediately, and commits on flush', async t => {
  const frames = new Map();
  let nextFrame = 1;
  let ioCallback = null;
  let onScroll;
  let rowReads = 0;
  class FakeStyle {
    constructor() { this._props = new Map(); }
    getPropertyValue(name) { return this._props.get(name)?.value ?? ''; }
    getPropertyPriority(name) { return this._props.get(name)?.priority ?? ''; }
    setProperty(name, value, priority = '') { this._props.set(name, { value: String(value), priority }); }
    removeProperty(name) { this._props.delete(name); }
  }
  class FakeRow {
    constructor(id, { bottom, heldHeight = 100, trueHeight = 160, parentNode }) {
      this.id = id;
      this._bottom = bottom;
      this._heldHeight = heldHeight;
      this._trueHeight = trueHeight;
      this.parentNode = parentNode;
      this.isConnected = true;
      this.style = new FakeStyle();
    }
    getBoundingClientRect() {
      rowReads++;
      const aside = this.style.getPropertyValue('content-visibility') === 'auto';
      const height = aside ? this._heldHeight : this._trueHeight;
      return { top: this._bottom - height, bottom: this._bottom, height };
    }
  }
  class FakeIntersectionObserver {
    constructor(cb) { ioCallback = cb; }
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  const saved = {
    HTMLElement: globalThis.HTMLElement,
    IntersectionObserver: globalThis.IntersectionObserver,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
  };
  globalThis.HTMLElement = FakeRow;
  globalThis.IntersectionObserver = FakeIntersectionObserver;
  globalThis.requestAnimationFrame = cb => { const id = nextFrame++; frames.set(id, cb); return id; };
  globalThis.cancelAnimationFrame = id => { frames.delete(id); };

  const { win } = await loadCodeScrollModules();
  t.after(() => {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  });

  let scrollTop = 3000, scrollTopWrites = 0, shifts = 0, deferAbove = true;
  const scroller = {
    scrollHeight: 10000,
    clientHeight: 600,
    get scrollTop() { return scrollTop; },
    set scrollTop(value) { scrollTopWrites++; scrollTop = value; },
    getBoundingClientRect: () => ({ top: 100, bottom: 700, height: 600 }),
    addEventListener(type, callback) { if (type === 'scroll') onScroll = callback; },
  };

  // readerTop = 100; threshold = readerTop - 400 = -300.
  const farAbove = new FakeRow('farAbove', { bottom: -350, heldHeight: 100, trueHeight: 160, parentNode: scroller });
  const nearAbove = new FakeRow('nearAbove', { bottom: -50, heldHeight: 100, trueHeight: 140, parentNode: scroller });
  const below = new FakeRow('below', { bottom: 900, heldHeight: 100, trueHeight: 180, parentNode: scroller });

  const far = win.skipFarRows(scroller, () => { shifts++; }, () => deferAbove);
  far.sync([farAbove, nearAbove, below]);

  // All 3 leave the margin and are set aside.
  const rootBounds = { top: 100, bottom: 700, height: 600 };
  ioCallback([
    { target: farAbove, isIntersecting: false, boundingClientRect: { top: -450, bottom: -350, height: 100 }, rootBounds },
    { target: nearAbove, isIntersecting: false, boundingClientRect: { top: -150, bottom: -50, height: 100 }, rootBounds },
    { target: below, isIntersecting: false, boundingClientRect: { top: 800, bottom: 900, height: 100 }, rootBounds },
  ]);
  assert.equal(far.isAside(farAbove), true);
  assert.equal(far.isAside(nearAbove), true);
  assert.equal(far.isAside(below), true);

  const runFrame = () => {
    const batch = [...frames.values()];
    frames.clear();
    for (const cb of batch) cb(performance.now());
  };
  const runFrames = () => {
    for (let guard = 0; frames.size && guard < 20; guard++) runFrame();
  };

  // 1. Far-above + below enter while deferAbove is true: below reveals immediately, farAbove defers with zero scrollTop writes.
  ioCallback([
    { target: farAbove, isIntersecting: true, boundingClientRect: { top: -450, bottom: -350, height: 100 }, rootBounds },
    { target: below, isIntersecting: true, boundingClientRect: { top: 800, bottom: 900, height: 100 }, rootBounds },
  ]);
  runFrames();
  assert.equal(far.isAside(below), false, 'below-viewport row reveals immediately');
  assert.equal(far.isAside(farAbove), true, 'off-screen above row (bottom <= readerTop - 400) stays deferred');
  assert.equal(scrollTopWrites, 0, 'no scrollTop write occurred during momentum');
  assert.equal(shifts, 0);

  // 2. Near-viewport above row (bottom = -50 > readerTop - 400) reveals immediately so no blank row appears.
  ioCallback([
    { target: nearAbove, isIntersecting: true, boundingClientRect: { top: -150, bottom: -50, height: 100 }, rootBounds },
  ]);
  runFrames();
  assert.equal(far.isAside(nearAbove), false, 'near-viewport row reveals immediately even while deferAbove is true');
  assert.equal(far.isAside(farAbove), true, 'far-above row remains deferred');
  assert.equal(scrollTopWrites, 1);
  assert.equal(scrollTop, 3040, 'scrollTop adjusted by +40 for nearAbove');

  // 3. Momentum settles: deferAbove turns false and flush() commits farAbove.
  deferAbove = false;
  far.flush();
  runFrames();
  assert.equal(far.isAside(farAbove), false, 'flush() commits deferred above-viewport row');
  assert.equal(scrollTopWrites, 2);
  assert.equal(scrollTop, 3100, 'scrollTop adjusted by +60 for farAbove');
  assert.equal(shifts, 2);

  await t.test('a growing deferred row reveals on a frame when near and on scroll when visible', () => {
    deferAbove = true;
    const from = new FakeRow('from', { bottom: -500, trueHeight: 100, parentNode: scroller });
    const to = new FakeRow('to', { bottom: -600, trueHeight: 100, parentNode: scroller });
    const rows = [to, from];
    far.sync(rows);
    for (const isIntersecting of [false, true]) {
      ioCallback(rows.map(target => ({ target, isIntersecting, boundingClientRect: target.getBoundingClientRect(), rootBounds })));
      runFrames();
    }
    assert.ok(rows.every(row => far.isAside(row)));
    from._trueHeight = to._trueHeight = 500;

    from._bottom = -250;
    scrollTop++;
    onScroll();
    assert.equal(frames.size, 0, 'downward scroll leaves an off-screen row in the pre-margin deferred');
    far.sync(rows);
    assert.equal(far.isAside(from), true, 'sync queues the off-screen row within 400px of the viewport');
    runFrame();
    assert.equal(far.isAside(from), false, 'the queued row reveals on the next frame');
    assert.equal(far.isAside(to), true, 'the row still far above remains deferred');

    to._bottom = 120;
    scrollTop++;
    onScroll();
    assert.equal(far.isAside(to), false, 'scroll alone reveals the row without another intersection or sync');
    assert.equal(to.getBoundingClientRect().height, 500);
  });

  await t.test('a 12-row momentum burst yields after a costly reveal and drains visible rows first', t => {
    const rows = Array.from({ length: 12 }, (_, index) => new FakeRow(`burst-${index}`, {
      bottom: -600 - (11 - index) * 40, heldHeight: 40, trueHeight: 40, parentNode: scroller,
    }));
    far.sync(rows);
    for (const isIntersecting of [false, true]) {
      ioCallback(rows.map(target => ({ target, isIntersecting, boundingClientRect: target.getBoundingClientRect(), rootBounds })));
      runFrames();
    }
    assert.ok(rows.every(row => far.isAside(row)));
    // Six off-screen rows, including one pixel inside the pre-margin and one flush with the viewport.
    rows.slice(0, 6).forEach((row, index) => { row._bottom = index === 5 ? 100 : -299 + index * 40; });
    rows.slice(6).forEach((row, index) => { row._bottom = 140 + index * 40; });

    let now = 0;
    t.mock.method(performance, 'now', () => now);
    for (const row of rows) {
      const remove = row.style.removeProperty.bind(row.style);
      t.mock.method(row.style, 'removeProperty', name => {
        if (name === 'content-visibility') now += 6;
        remove(name);
      });
    }
    onScroll();
    const revealed = () => rows.filter(row => !far.isAside(row)).length;
    assert.equal(now, 6, 'the scroll handler yields after the first layout exceeds the 4 ms budget');
    assert.equal(revealed(), 1);

    let frameCount = 0;
    for (; frames.size && frameCount < rows.length; frameCount++) {
      const before = revealed();
      runFrame();
      assert.equal(revealed() - before, 1, 'each frame respects the learned layout cost');
      if (before < 6) assert.ok(rows.slice(0, 6).every(row => far.isAside(row)), 'visible rows drain before any pre-margin rows');
    }
    assert.ok(frameCount >= 2);
    assert.equal(revealed(), 12, 'all queued rows drain while momentum is still active');
    assert.equal(frames.size, 0);
  });

  await t.test('100 deferred rows use bounded geometry reads even when queued out of DOM order', t => {
    let now = 0;
    t.mock.method(performance, 'now', () => now);
    scroller.scrollHeight = 100_000;
    const initialTop = scrollTop = 60_000;
    const rows = Array.from({ length: 100 }, (_, index) => {
      const origin = -500 - (99 - index) * 500;
      const row = new FakeRow(`ordered-${index}`, { bottom: origin, heldHeight: 500, trueHeight: 500, parentNode: scroller });
      Object.defineProperty(row, '_bottom', { get: () => origin + initialTop - scrollTop });
      return row;
    });
    far.sync(rows);
    const shuffled = [...rows.filter((_, i) => i % 2), ...rows.filter((_, i) => !(i % 2))].reverse();
    // Equal IO distances preserve this shuffled delivery order through the pending reveal queue.
    const expandedRoot = { top: -100_000, bottom: 100_000, height: 200_000 };
    for (const isIntersecting of [false, true]) {
      ioCallback(shuffled.map(target => ({ target, isIntersecting, boundingClientRect: target.getBoundingClientRect(), rootBounds: expandedRoot })));
      runFrames();
    }
    assert.ok(rows.every(row => far.isAside(row)));

    rowReads = 0;
    for (let event = 0; event < 60; event++) {
      scrollTop++;
      onScroll();
    }
    t.diagnostic(`${rowReads} row geometry reads across 60 downward scroll events with zero reveals`);
    assert.ok(rowReads <= 60);
    assert.ok(rows.every(row => far.isAside(row)));

    rowReads = 0;
    scrollTop = initialTop;
    for (let event = 0; event < 60; event++) {
      scrollTop--;
      onScroll();
    }
    t.diagnostic(`${rowReads} row geometry reads across 60 upward scroll events with zero reveals`);
    assert.ok(rowReads <= 60);
    assert.ok(rows.every(row => far.isAside(row)));

    rowReads = 0;
    for (let event = 0; event < 60; event++) {
      scrollTop = initialTop - 601 - event * 500;
      onScroll();
      assert.equal(far.isAside(rows[99 - event]), false, `visible row ${99 - event} revealed in its scroll event`);
      assert.equal(far.isAside(rows[98 - event]), true, 'the next row is outside the reveal margin');
    }
    t.diagnostic(`${rowReads} row geometry reads across 60 upward scroll events with 60 immediate reveals`);
    assert.ok(rowReads <= 180);

    const closest = rows[39];
    const rect = closest.getBoundingClientRect.bind(closest);
    t.mock.method(closest, 'getBoundingClientRect', () => { now += 4; return rect(); });
    rowReads = 0;
    scrollTop -= 300;
    onScroll();
    assert.equal(rowReads, 1, 'the geometry scan yields after a read consumes the 4 ms budget');
    assert.equal(far.isAside(closest), true, 'off-screen layout waits for a frame after an expensive scan');
  });
});
