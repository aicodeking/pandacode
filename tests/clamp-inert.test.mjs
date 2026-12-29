import test from 'node:test';
import assert from 'node:assert/strict';
import { syncCodeScrollIn, unobserveCodeScrollIn } from '../src/clamp-inert.ts';

test('inner scrolls in a reply and its custom view share one clamp measurement until expanded', t => {
  const frames = [];
  let clamped = true, top = 150, reads = 0;
  class Root extends EventTarget {
    querySelector() { return null; }
    querySelectorAll(selector) { return selector.includes('button') ? this.controls : []; }
    addEventListener(type, listener, options) {
      if (type === 'scroll') assert.ok(options.capture && options.passive);
      super.addEventListener(type, listener, options);
    }
  }
  class Element extends Root {
    isConnected = true;
    attrs = new Map();
    matches(selector) {
      if (this === body) return selector === '.turn-card-reply-body' || (selector.includes('data-overflow') && clamped);
      return this === button && selector.includes('button');
    }
    getClientRects() { return [{}]; }
    getBoundingClientRect() {
      if (this === button) reads++;
      if (this === body) return { top: 0, bottom: 100, left: 0, right: 200 };
      return { top, bottom: top + 20, left: 0, right: 40 };
    }
    hasAttribute(key) { return this.attrs.has(key); }
    getAttribute(key) { return this.attrs.get(key) ?? null; }
    setAttribute(key, value) { this.attrs.set(key, value); }
    removeAttribute(key) { this.attrs.delete(key); }
  }
  const body = new Element(), host = new Element(), shadow = new Root(), button = new Element();
  body.controls = [host]; host.parentNode = body; host.shadowRoot = shadow;
  shadow.host = host; shadow.controls = [button]; button.parentNode = shadow;
  const pre = Object.assign(new Element(), {
    localName: 'pre', parentNode: shadow, clientWidth: 100, scrollWidth: 250, clientHeight: 20,
    getRootNode: () => shadow,
  });
  class ResizeObserver { observe() {} unobserve() {} }
  const getComputedStyle = () => ({ overflowX: 'auto' });
  for (const [key, value] of Object.entries({ Element, ResizeObserver, getComputedStyle, ShadowRoot: Root, document: {}, requestAnimationFrame: cb => frames.push(cb) })) {
    const previous = globalThis[key];
    globalThis[key] = value;
    t.after(() => { if (previous === undefined) delete globalThis[key]; else globalThis[key] = previous; });
  }
  const frame = () => { assert.equal(frames.length, 1); frames.shift()(); };
  t.after(() => unobserveCodeScrollIn(pre));
  syncCodeScrollIn(pre); frame();
  assert.ok(pre.hasAttribute('inert'));
  assert.ok(button.hasAttribute('inert'));
  top = 30;
  shadow.dispatchEvent(new Event('scroll'));
  shadow.dispatchEvent(new Event('scroll'));
  frame();
  assert.equal(reads, 2);
  assert.ok(!button.hasAttribute('inert'));
  assert.equal(pre.getAttribute('tabindex'), '0');
  assert.ok(!pre.hasAttribute('inert'));
  top = 150;
  shadow.dispatchEvent(new Event('scroll'));
  frame();
  assert.ok(button.hasAttribute('inert'));
  assert.ok(pre.hasAttribute('inert'));
  assert.equal(pre.getAttribute('tabindex'), null);
  top = 30;
  body.dispatchEvent(new Event('scroll'));
  frame();
  assert.ok(!button.hasAttribute('inert'));
  assert.equal(pre.getAttribute('tabindex'), '0');
  // A nested clamp inside the shadow still contains the code as the outer reply scrolls.
  const inner = new Element();
  inner.matches = selector => clamped && selector.includes('data-overflow');
  inner.getBoundingClientRect = () => ({ top: -100, bottom: 80 });
  inner.parentNode = shadow;
  pre.parentNode = inner;
  for (const y of [-20, -10, 0]) {
    top = y;
    body.dispatchEvent(new Event('scroll'));
    frame();
    assert.equal(pre.hasAttribute('inert'), y === -20);
    assert.equal(pre.getAttribute('tabindex'), y === -20 ? null : '0');
  }
  clamped = false;
  syncCodeScrollIn(body, true); frame();
  assert.ok(!button.hasAttribute('inert'));
  for (const root of [body, shadow]) root.dispatchEvent(new Event('scroll'));
  assert.equal(frames.length, 0);
});
