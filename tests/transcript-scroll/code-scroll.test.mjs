import test from 'node:test';
import assert from 'node:assert/strict';
import { loadCodeScrollModules } from '../helpers/transcript-scroll.mjs';

test('flushCodeScroll batches all layout reads before any attribute writes and unobserves detached <pre> nodes', async t => {
  const frames = new Map();
  let nextFrame = 1;
  const events = [];
  const observed = new Set();
  const unobserved = [];
  class FakeElement {
    constructor(localName, opts = {}) {
      this.localName = localName;
      this.isConnected = opts.isConnected ?? true;
      this.parentNode = opts.parentNode ?? null;
      this._matches = opts.matches ?? (localName === 'pre');
      this._attrs = new Map(Object.entries(opts.attrs ?? {}));
      this._children = opts.children ?? [];
      for (const child of this._children) child.parentNode = this;
      this._id = opts.id ?? '';
      this._clientWidth = opts.clientWidth ?? 200;
      this._clientHeight = opts.clientHeight ?? 80;
      this._scrollWidth = opts.scrollWidth ?? 200;
      this._scrollHeight = opts.scrollHeight ?? 80;
    }
    matches(selector) { return this._matches && selector.split(', ').includes('.markdown pre'); }
    querySelectorAll(selector) {
      if (selector !== 'pre') return [];
      const found = [];
      const walk = node => {
        for (const child of node._children ?? []) {
          if (child.localName === 'pre') found.push(child);
          walk(child);
        }
      };
      walk(this);
      return found;
    }
    get clientWidth() { events.push(`read:${this._id}`); return this._clientWidth; }
    get clientHeight() { events.push(`read:${this._id}`); return this._clientHeight; }
    get scrollWidth() { events.push(`read:${this._id}`); return this._scrollWidth; }
    get scrollHeight() { events.push(`read:${this._id}`); return this._scrollHeight; }
    getAttribute(name) { return this._attrs.has(name) ? this._attrs.get(name) : null; }
    hasAttribute(name) { return this._attrs.has(name); }
    setAttribute(name, value) { events.push(`write:${this._id}:${name}=${value}`); this._attrs.set(name, String(value)); }
    removeAttribute(name) { events.push(`write:${this._id}:-${name}`); this._attrs.delete(name); }
    remove() { this.isConnected = false; this.parentNode = null; for (const child of this._children) child.isConnected = false; }
  }
  class FakeResizeObserver {
    constructor(cb) { this._cb = cb; }
    observe(el) { events.push(`observe:${el._id}`); observed.add(el); }
    unobserve(el) { unobserved.push(el._id); observed.delete(el); }
    disconnect() { observed.clear(); }
  }
  const saved = {
    document: globalThis.document,
    Element: globalThis.Element,
    getComputedStyle: globalThis.getComputedStyle,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
    ResizeObserver: globalThis.ResizeObserver,
  };
  let documentScans = 0;
  globalThis.Element = FakeElement;
  globalThis.getComputedStyle = el => {
    events.push(`read:${el._id}:overflow`);
    return { overflowX: 'auto', overflowY: 'auto' };
  };
  globalThis.document = {
    querySelectorAll() { documentScans++; return []; },
    createRange() {
      let start = null, end = null;
      return {
        setStartBefore(node) { start = node; },
        setEndAfter(node) { end = node; },
        deleteContents() { if (start) start.remove(); if (end && end !== start) end.remove(); },
      };
    },
  };
  globalThis.requestAnimationFrame = cb => { const id = nextFrame++; frames.set(id, cb); return id; };
  globalThis.cancelAnimationFrame = id => { frames.delete(id); };
  globalThis.ResizeObserver = FakeResizeObserver;

  const { dom, win, view } = await loadCodeScrollModules();
  t.after(() => {
    dom.pruneCodeScroll();
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  });

  const flush = () => {
    const queued = [...frames.values()];
    frames.clear();
    for (const cb of queued) cb(performance.now());
  };

  // Phase 1/2 batching: 2 overflowing and 2 previously-overflowing (now non-overflowing) queued together,
  // plus an authored short <pre> whose own role/aria-label must be preserved.
  const pres = [
    new FakeElement('pre', { id: 'p0', clientWidth: 200, scrollWidth: 500 }),
    new FakeElement('pre', { id: 'p1', clientWidth: 200, scrollWidth: 500 }),
    new FakeElement('pre', { id: 'p2', clientWidth: 200, clientHeight: 80, scrollHeight: 240 }),
    new FakeElement('pre', { id: 'p3', clientWidth: 200, scrollWidth: 500 }),
  ];
  const authored = new FakeElement('pre', { id: 'p4', clientWidth: 200, scrollWidth: 200, attrs: { role: 'log', 'aria-label': 'Build output' } });
  // Enroll p1 and p3 while overflowing so their overflow attributes are owned by syncCodeScroll, then shrink them.
  dom.syncCodeScroll(pres[1]);
  dom.syncCodeScroll(pres[3]);
  pres[1]._scrollWidth = 200;
  pres[3]._scrollWidth = 201;
  events.length = 0;

  const container = new FakeElement('div', { id: 'c', children: [...pres, authored] });
  t.after(() => { dom.unobserveCodeScrollIn(container); });
  dom.syncCodeScrollIn(container);
  assert.equal(frames.size, 1, 'all <pre> elements coalesce into one animation frame');
  flush();

  const lastRead = events.findLastIndex(e => e.startsWith('read:'));
  const firstWrite = events.findIndex(e => e.startsWith('write:') || e.startsWith('observe:'));
  assert.ok(lastRead >= 0 && firstWrite > lastRead, `expected all reads before any writes/observes, got: ${events.join(', ')}`);
  assert.equal(pres[0].getAttribute('tabindex'), '0');
  assert.equal(pres[0].getAttribute('role'), 'region');
  assert.equal(pres[0].getAttribute('aria-label'), 'Code block');
  assert.equal(pres[1].hasAttribute('tabindex'), false);
  assert.equal(pres[1].hasAttribute('role'), false);
  assert.equal(pres[1].hasAttribute('aria-label'), false);
  assert.equal(pres[2].getAttribute('tabindex'), '0');
  assert.equal(pres[3].hasAttribute('tabindex'), false, '1px subpixel tolerance is not overflow');
  assert.equal(authored.getAttribute('role'), 'log', 'authored role is preserved on non-overflowing pre');
  assert.equal(authored.getAttribute('aria-label'), 'Build output', 'authored aria-label is preserved on non-overflowing pre');
  dom.unobserveCodeScrollIn(authored);
  assert.equal(dom.observedCodeScrollCount(), 4);
  assert.equal(observed.size, 4);
  assert.equal(documentScans, 0);

  // removeRows immediately unobserves detached <pre> nodes without waiting for another paint.
  const row0 = new FakeElement('article', { id: 'r0', children: [pres[0], pres[1]] });
  win.removeRows([{ html: '', nodes: [row0] }]);
  assert.equal(dom.observedCodeScrollCount(), 2);
  assert.equal(observed.size, 2);
  assert.deepEqual(unobserved.slice(-2), ['p0', 'p1']);

  // leftRowsCache eviction / clear immediately unobserves disconnected <pre> nodes.
  const row1 = new FakeElement('article', { id: 'r1', children: [pres[2]] });
  const cache = view.leftRowsCache(1, 10);
  row1.remove();
  cache.keep('t1', { rows: [{ html: '', nodes: [row1] }], trimmed: new Map(), keys: [] });
  assert.equal(dom.observedCodeScrollCount(), 1);
  assert.equal(observed.size, 1);

  // pruneCodeScroll drops remaining disconnected <pre> nodes to 0.
  pres[3].isConnected = false;
  dom.pruneCodeScroll();
  assert.equal(dom.observedCodeScrollCount(), 0);
  assert.equal(observed.size, 0);
  cache.clear();

  await t.test('removeRows visits each tracked <pre> once when removing 200 rows', t => {
    const pres = Array.from({ length: 200 }, () => new FakeElement('pre'));
    const rows = pres.map(pre => ({ html: '', nodes: [new FakeElement('article', { children: [pre] })] }));
    const kept = new FakeElement('pre');
    const tracked = [...pres, kept];
    for (const pre of tracked) dom.syncCodeScrollIn(pre);
    flush();
    assert.equal(dom.observedCodeScrollCount(), tracked.length);
    dom.syncCodeScrollIn(kept); // Already observed and also queued for measurement.
    t.after(() => { kept.isConnected = false; dom.pruneCodeScroll(); });

    const visits = tracked.map(pre => {
      let connected = true;
      const count = { reads: 0 };
      Object.defineProperty(pre, 'isConnected', {
        get() { count.reads++; return connected; },
        set(value) { connected = value; },
      });
      return count;
    });
    win.removeRows(rows);
    assert.equal(Math.max(...visits.map(count => count.reads)), 1, 'maximum visits per tracked <pre>');
    assert.equal(Math.min(...visits.map(count => count.reads)), 1, 'minimum visits per tracked <pre>');
    assert.equal(dom.observedCodeScrollCount(), 1);
    assert.equal(dom.isCodeScrollObserved(kept), true);
  });

  await t.test('400 disconnected custom-element roots visit each of 400 retained code blocks only once', async t => {
    const makeRoots = () => Array.from({ length: 400 }, () => new FakeElement('shadow-root', { children: [new FakeElement('pre')] }));
    const removed = makeRoots(), retained = makeRoots();
    for (const root of [...removed, ...retained]) dom.syncCodeScrollIn(root);
    flush();
    assert.equal(dom.observedCodeScrollCount(), 800);
    t.after(() => {
      for (const root of [...removed, ...retained]) root.remove();
      dom.pruneCodeScroll();
    });

    let visits = 0;
    for (const root of retained) {
      const [pre] = root._children;
      let connected = true;
      Object.defineProperty(pre, 'isConnected', {
        get() { visits++; return connected; },
        set(value) { connected = value; },
      });
    }
    for (const root of removed) {
      root.remove();
      dom.scheduleUnobserveCodeScrollIn(root);
    }
    assert.equal(visits, 0, 'disconnects defer their scans');
    await Promise.resolve();
    assert.equal(visits, 400, 'the microtask scans the retained transcript once');
    assert.equal(dom.observedCodeScrollCount(), 400);

    const reconnected = retained[0], [pre] = reconnected._children;
    reconnected.remove();
    dom.scheduleUnobserveCodeScrollIn(reconnected);
    reconnected.isConnected = pre.isConnected = true;
    dom.syncCodeScrollIn(reconnected);
    await Promise.resolve();
    assert.equal(dom.isCodeScrollObserved(pre), true, 'a root reconnected in the same turn keeps its observation');
  });
});

test('unobserveCodeScrollIn follows tracked ancestors across shadow roots', async t => {
  const frames = new Map();
  let nextFrame = 1;
  const observed = new Set();
  class FakeShadowElement {
    constructor(localName, opts = {}) {
      this.localName = localName;
      this.isConnected = opts.isConnected ?? true;
      this.parentNode = null;
      this._attrs = new Map();
      this._children = opts.children ?? [];
      for (const child of this._children) child.parentNode = this;
      this.clientWidth = opts.clientWidth ?? 200;
      this.clientHeight = opts.clientHeight ?? 80;
      this.scrollWidth = opts.scrollWidth ?? 500;
      this.scrollHeight = opts.scrollHeight ?? 80;
    }
    matches() { return false; }
    getRootNode() { return this.parentNode?.getRootNode() ?? this; }
    querySelectorAll(selector) {
      assert.equal(selector, 'pre', 'cleanup must not scan descendants for shadow hosts');
      const found = [];
      const walk = node => {
        for (const child of node._children ?? []) {
          if (child.localName === selector) found.push(child);
          walk(child);
        }
      };
      walk(this);
      return found;
    }
    getAttribute(name) { return this._attrs.get(name) ?? null; }
    hasAttribute(name) { return this._attrs.has(name); }
    setAttribute(name, value) { this._attrs.set(name, String(value)); }
    removeAttribute(name) { this._attrs.delete(name); }
  }
  class FakeShadowRoot extends FakeShadowElement { addEventListener() {} }
  class FakeResizeObserver {
    observe(el) { observed.add(el); }
    unobserve(el) { observed.delete(el); }
    disconnect() { observed.clear(); }
  }
  const saved = {
    document: globalThis.document,
    Element: globalThis.Element,
    ShadowRoot: globalThis.ShadowRoot,
    getComputedStyle: globalThis.getComputedStyle,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
    ResizeObserver: globalThis.ResizeObserver,
  };
  globalThis.Element = FakeShadowElement;
  globalThis.ShadowRoot = FakeShadowRoot;
  globalThis.getComputedStyle = () => ({ overflowX: 'auto', overflowY: 'auto' });
  globalThis.document = { querySelectorAll: () => [] };
  globalThis.requestAnimationFrame = cb => { const id = nextFrame++; frames.set(id, cb); return id; };
  globalThis.cancelAnimationFrame = id => { frames.delete(id); };
  globalThis.ResizeObserver = FakeResizeObserver;

  const { dom } = await loadCodeScrollModules();
  t.after(() => {
    dom.pruneCodeScroll();
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  });

  const shadowPre = new FakeShadowElement('pre');
  const shadowRoot = new FakeShadowRoot('#shadow-root', { children: [shadowPre] });
  const uiHost = new FakeShadowElement('pandacode-ui');
  shadowRoot.host = uiHost;
  const row = new FakeShadowElement('article', { children: [uiHost] });

  dom.syncCodeScrollIn(shadowRoot);
  for (const cb of frames.values()) cb(performance.now());
  frames.clear();
  assert.equal(dom.observedCodeScrollCount(), 1);
  assert.equal(dom.isCodeScrollObserved(shadowPre), true);

  dom.syncCodeScrollIn(shadowRoot);
  dom.unobserveCodeScrollIn(row);
  assert.equal(frames.size, 0, 'the removed subtree no longer has pending measurements');
  assert.equal(dom.observedCodeScrollCount(), 0);
  assert.equal(dom.isCodeScrollObserved(shadowPre), false);
});

test('clamped reply keeps a partially visible code wrapper non-inert while evaluating its shadow Copy button individually', async t => {
  const frames = new Map();
  let nextFrame = 1;
  class FakeClampElement {
    constructor(localName, opts = {}) {
      this.localName = localName;
      this.isConnected = opts.isConnected ?? true;
      this.parentNode = null;
      this.parentElement = null;
      this._attrs = new Map(Object.entries(opts.attrs ?? {}));
      this._classes = new Set(opts.classes ?? []);
      this._children = opts.children ?? [];
      this._rect = opts.rect ?? { top: 0, bottom: 100, left: 0, right: 300, width: 300, height: 100 };
      this.clientWidth = opts.clientWidth ?? 200;
      this.clientHeight = opts.clientHeight ?? 80;
      this.scrollWidth = opts.scrollWidth ?? 500;
      this.scrollHeight = opts.scrollHeight ?? 80;
      this.shadowRoot = opts.shadowRoot ?? null;
      if (this.shadowRoot) this.shadowRoot.host = this;
      for (const child of this._children) {
        child.parentNode = this;
        child.parentElement = this instanceof FakeShadowRoot ? null : this;
      }
    }
    matches(selector) {
      return selector.split(',').map(s => s.trim()).some(part => {
        if (part === '.turn-card-reply-body') return this._classes.has('turn-card-reply-body');
        if (part === '.turn-card-reply[data-overflow]:not([data-open]) > .turn-card-reply-body') {
          return this._classes.has('turn-card-reply-body') && this.parentElement?._classes.has('turn-card-reply')
            && this.parentElement.hasAttribute('data-overflow') && !this.parentElement.hasAttribute('data-open');
        }
        if (part === '.markdown pre') return this.localName === 'pre';
        if (part === 'button') return this.localName === 'button';
        if (part === 'a[href]') return this.localName === 'a' && this.hasAttribute('href');
        if (part === 'pandacode-code') return this.localName === 'pandacode-code';
        return false;
      });
    }
    closest(selector) {
      for (let cur = this; cur; cur = cur.parentElement) if (cur.matches(selector)) return cur;
      return null;
    }
    getRootNode() { return this.parentNode?.getRootNode() ?? this; }
    getClientRects() { return [this._rect]; }
    getBoundingClientRect() { return this._rect; }
    querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
    querySelectorAll(selector) {
      const found = [];
      const walk = node => {
        for (const child of node._children ?? []) {
          if (child.matches(selector) || (selector === 'pre' && child.localName === 'pre') || (selector.includes('pre') && child.localName === 'pre')) found.push(child);
          walk(child);
        }
      };
      walk(this);
      return found;
    }
    getAttribute(name) { return this._attrs.get(name) ?? null; }
    hasAttribute(name) { return this._attrs.has(name); }
    setAttribute(name, value) { this._attrs.set(name, String(value)); }
    removeAttribute(name) { this._attrs.delete(name); }
  }
  class FakeShadowRoot extends FakeClampElement { addEventListener() {} }
  const saved = {
    document: globalThis.document,
    Element: globalThis.Element,
    ShadowRoot: globalThis.ShadowRoot,
    getComputedStyle: globalThis.getComputedStyle,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
    ResizeObserver: globalThis.ResizeObserver,
  };
  globalThis.Element = FakeClampElement;
  globalThis.ShadowRoot = FakeShadowRoot;
  globalThis.getComputedStyle = () => ({ overflowX: 'auto', overflowY: 'auto' });
  globalThis.document = { querySelectorAll: () => [] };
  globalThis.requestAnimationFrame = cb => { const id = nextFrame++; frames.set(id, cb); return id; };
  globalThis.cancelAnimationFrame = id => { frames.delete(id); };
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };

  const { dom } = await loadCodeScrollModules();
  t.after(() => {
    dom.pruneCodeScroll();
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete globalThis[key];
      else globalThis[key] = value;
    }
  });
  const flush = () => {
    const queued = [...frames.values()];
    frames.clear();
    for (const cb of queued) cb(performance.now());
  };

  // Top fenced block starts at y=0 and extends past clamp bottom (y=120); its shadow Copy button sits at y=6..30.
  const topCopy = new FakeClampElement('button', { rect: { top: 6, bottom: 30, left: 260, right: 284 } });
  const topShadow = new FakeShadowRoot('#shadow', { children: [topCopy] });
  const topPre = new FakeClampElement('pre', { rect: { top: 0, bottom: 300, left: 0, right: 290 }, clientWidth: 290, scrollWidth: 600 });
  const topBlock = new FakeClampElement('pandacode-code', { rect: { top: 0, bottom: 300, left: 0, right: 290 }, children: [topPre], shadowRoot: topShadow });

  // Bottom fenced block sits at y=118..220 (2px sliver visible), with its shadow Copy button at y=124..148 (below clamp).
  const sliverCopy = new FakeClampElement('button', { rect: { top: 124, bottom: 148, left: 260, right: 284 } });
  const sliverShadow = new FakeShadowRoot('#shadow', { children: [sliverCopy] });
  const sliverPre = new FakeClampElement('pre', { rect: { top: 118, bottom: 220, left: 0, right: 290 }, clientWidth: 290, scrollWidth: 600 });
  const sliverBlock = new FakeClampElement('pandacode-code', { rect: { top: 118, bottom: 220, left: 0, right: 290 }, children: [sliverPre], shadowRoot: sliverShadow });

  // Fully below fenced block sits at y=240..320.
  const belowCopy = new FakeClampElement('button', { rect: { top: 246, bottom: 270, left: 260, right: 284 } });
  const belowShadow = new FakeShadowRoot('#shadow', { children: [belowCopy] });
  const belowPre = new FakeClampElement('pre', { rect: { top: 240, bottom: 320, left: 0, right: 290 }, clientWidth: 290, scrollWidth: 600 });
  const belowBlock = new FakeClampElement('pandacode-code', { rect: { top: 240, bottom: 320, left: 0, right: 290 }, children: [belowPre], shadowRoot: belowShadow });

  const body = new FakeClampElement('div', {
    classes: ['turn-card-reply-body'],
    rect: { top: 0, bottom: 120, left: 0, right: 300 },
    children: [topBlock, sliverBlock, belowBlock],
  });
  const reply = new FakeClampElement('div', {
    classes: ['turn-card-reply'],
    attrs: { 'data-overflow': '' },
    children: [body],
  });
  t.after(() => { dom.unobserveCodeScrollIn(reply); });

  dom.syncCodeScrollIn(body, true);
  flush();

  assert.equal(topBlock.hasAttribute('inert'), false, 'top partially clipped wrapper stays non-inert');
  assert.equal(topPre.hasAttribute('inert'), false, 'top partially clipped pre stays readable and selectable');
  assert.equal(topPre.getAttribute('tabindex'), '-1', 'top partially clipped scrollable pre stays out of Tab order');
  assert.equal(topCopy.hasAttribute('inert'), false, 'visible Copy button inside clamp stays focusable');

  assert.equal(sliverBlock.hasAttribute('inert'), false, 'sliver wrapper does not mark itself inert');
  assert.equal(sliverPre.getAttribute('tabindex'), '-1', 'sliver scrollable pre stays out of Tab order');
  assert.equal(sliverCopy.hasAttribute('inert'), true, 'sliver Copy button below clamp is inert');

  assert.equal(belowBlock.hasAttribute('inert'), true, 'fully below code wrapper is inert');
  assert.equal(belowPre.hasAttribute('tabindex'), false, 'fully below pre has no tabindex');

  // Opening the reply restores focusable scrollability and clears all reply-owned inert attributes.
  reply.setAttribute('data-open', '');
  dom.syncCodeScrollIn(body, true);
  flush();

  for (const pre of [topPre, sliverPre, belowPre]) assert.equal(pre.getAttribute('tabindex'), '0');
  for (const el of [topBlock, sliverBlock, belowBlock, topCopy, sliverCopy, belowCopy]) assert.equal(el.hasAttribute('inert'), false);
});
